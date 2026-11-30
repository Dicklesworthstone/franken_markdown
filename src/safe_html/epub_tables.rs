//! Preserve supported HTML table structure for reflowable EPUB publication.
//!
//! The native table AST intentionally projects spans onto a rectangular grid.
//! An EPUB reader can retain real cells, groups, captions and rich cell blocks.
//! This preparation still uses the ordinary allowlist and leaves final URL
//! admission and image binding to the HTML renderer. It never enables raw HTML.

use super::{
    Block, BlockBuilder, MAX_HTML_NESTING, MAX_TABLE_PADDING_CELLS, Piece, Sanitizer, Tag,
    allowed_element, decode_entities, dropped_element, pieces, push_escaped, push_escaped_text,
    table_spans,
};

/// Lower everything outside complete table islands through the existing
/// builder. A rejected island follows that same complete native fallback.
pub(super) fn lower(html: &str) -> Vec<Block> {
    let tokens = pieces(html);
    let mut builder = BlockBuilder::new(None);
    let mut cursor = 0;
    while cursor < tokens.len() {
        let starts_table = builder.pre.is_none()
            && matches!(&tokens[cursor], Piece::Tag(tag, _) if tag.name == "table" && !tag.closing);
        if starts_table {
            let end = table_end(&tokens, cursor);
            if let Some(table) = canonical_table(&tokens[cursor..end]) {
                builder.flush();
                builder.push_block(Block::HtmlBlock(table));
            } else {
                for piece in &tokens[cursor..end] {
                    feed_builder(&mut builder, piece);
                }
            }
            cursor = end;
        } else {
            feed_builder(&mut builder, &tokens[cursor]);
            cursor += 1;
        }
    }
    builder.finish()
}

fn feed_builder(builder: &mut BlockBuilder<'_>, piece: &Piece<'_>) {
    match piece {
        Piece::Ignorable => {}
        Piece::Text(text) => builder.text(text),
        Piece::Tag(tag, source) => builder.tag(tag, source),
    }
}

fn table_end(tokens: &[Piece<'_>], start: usize) -> usize {
    let mut depth = 0usize;
    for (offset, piece) in tokens[start..].iter().enumerate() {
        if let Piece::Tag(tag, _) = piece
            && tag.name == "table"
        {
            if tag.closing {
                depth = depth.saturating_sub(1);
            } else if !tag.self_closing {
                depth += 1;
            }
            if depth == 0 {
                return start + offset + 1;
            }
        }
    }
    // XML needs explicit ends even when the source's final table is unclosed.
    tokens.len()
}

enum Kind<'a> {
    Element {
        name: &'static str,
        tag: Option<&'a Tag>,
        void: bool,
    },
    Text(&'a str),
    Escaped(&'a str),
}

struct Node<'a> {
    kind: Kind<'a>,
    children: Vec<usize>,
}

impl Node<'_> {
    fn name(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Element { name, .. } => Some(name),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Tree<'a> {
    nodes: Vec<Node<'a>>,
    open: Vec<usize>,
}

impl<'a> Tree<'a> {
    fn name_at(&self, position: usize) -> Option<&'static str> {
        self.open
            .get(position)
            .and_then(|&node| self.nodes[node].name())
    }

    fn position(&self, floor: usize, names: &[&str]) -> Option<usize> {
        self.open
            .get(floor..)?
            .iter()
            .rposition(|&node| {
                self.nodes[node]
                    .name()
                    .is_some_and(|name| names.contains(&name))
            })
            .map(|position| floor + position)
    }

    fn append(&mut self, kind: Kind<'a>) -> Option<usize> {
        let index = self.nodes.len();
        if let Some(&parent) = self.open.last() {
            self.nodes[parent].children.push(index);
        } else if index != 0 {
            return None;
        }
        self.nodes.push(Node {
            kind,
            children: Vec::new(),
        });
        Some(index)
    }

    fn element(&mut self, name: &'static str, tag: Option<&'a Tag>, void: bool) -> Option<()> {
        if self.open.len() >= MAX_HTML_NESTING {
            return None;
        }
        let node = self.append(Kind::Element { name, tag, void })?;
        if !void && !tag.is_some_and(|tag| tag.self_closing) {
            self.open.push(node);
        }
        Some(())
    }

    fn close(&mut self, floor: usize, names: &[&str]) {
        if let Some(position) = self.position(floor, names) {
            self.open.truncate(position);
        }
    }

    fn group(&mut self, table: usize) -> Option<usize> {
        if matches!(self.name_at(table + 1), Some("thead" | "tbody" | "tfoot")) {
            return Some(table + 1);
        }
        self.open.truncate(table + 1);
        self.element("tbody", None, false)?;
        Some(table + 1)
    }

    fn row(&mut self, table: usize) -> Option<usize> {
        let group = self.group(table)?;
        if self.name_at(group + 1) == Some("tr") {
            return Some(group + 1);
        }
        self.open.truncate(group + 1);
        self.element("tr", None, false)?;
        Some(group + 1)
    }

    fn content(&self, table: usize) -> Option<usize> {
        self.position(table + 1, &["td", "th", "caption"])
    }

    fn tag(&mut self, tag: &'a Tag, source: &'a str) -> Option<()> {
        if dropped_element(&tag.name) {
            return Some(());
        }
        let table = self.position(0, &["table"]);
        if matches!(
            tag.name.as_str(),
            "table" | "caption" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
        ) && table.is_some_and(|table| {
            self.position(table + 1, &["pre", "code", "kbd", "samp", "tt"])
                .is_some()
        }) {
            // Literal-looking structure in code must never consume a later
            // table boundary. The complete island keeps the native fallback.
            return None;
        }
        if tag.name == "table" {
            if tag.closing {
                if let Some(table) = table {
                    self.open.truncate(table);
                }
                return Some(());
            }
            if let Some(table) = table {
                // A nested table belongs to one cell, never its row/group.
                let cell = self.position(table + 1, &["td", "th"])?;
                self.close(cell + 1, &["p"]);
            } else if !self.nodes.is_empty() {
                return None;
            }
            return self.element("table", Some(tag), false);
        }
        let table = table?;
        match tag.name.as_str() {
            "thead" | "tbody" | "tfoot" => {
                if tag.closing {
                    self.close(table + 1, &[tag.name.as_str()]);
                } else {
                    self.open.truncate(table + 1);
                    let name = match tag.name.as_str() {
                        "thead" => "thead",
                        "tfoot" => "tfoot",
                        _ => "tbody",
                    };
                    self.element(name, Some(tag), false)?;
                }
            }
            "tr" => {
                if tag.closing {
                    self.close(table + 1, &["tr"]);
                } else {
                    let group = self.group(table)?;
                    self.open.truncate(group + 1);
                    self.element("tr", Some(tag), false)?;
                }
            }
            "td" | "th" => {
                if tag.closing {
                    self.close(table + 1, &[tag.name.as_str()]);
                } else {
                    let row = self.row(table)?;
                    self.open.truncate(row + 1);
                    self.element(if tag.name == "th" { "th" } else { "td" }, Some(tag), false)?;
                }
            }
            "caption" => {
                if tag.closing {
                    self.close(table + 1, &["caption"]);
                } else {
                    self.open.truncate(table + 1);
                    self.element("caption", Some(tag), false)?;
                }
            }
            _ => {
                let content = self.content(table)?;
                let Some((name, void)) = allowed_element(&tag.name) else {
                    self.append(Kind::Escaped(source))?;
                    return Some(());
                };
                if tag.closing {
                    if !void {
                        self.close(content + 1, &[name]);
                    }
                } else {
                    // Optional ends within rich cells must become sibling
                    // blocks, not balanced but incorrectly nested XHTML.
                    if matches!(
                        name,
                        "p" | "div"
                            | "blockquote"
                            | "dl"
                            | "ol"
                            | "ul"
                            | "pre"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "hr"
                    ) {
                        self.close(content + 1, &["p"]);
                    }
                    if name == "li"
                        && let Some(list) = self.position(content + 1, &["ul", "ol"])
                    {
                        self.close(list + 1, &["li"]);
                    }
                    if matches!(name, "dt" | "dd")
                        && let Some(list) = self.position(content + 1, &["dl"])
                    {
                        self.close(list + 1, &["dt", "dd"]);
                    }
                    self.element(name, Some(tag), void)?;
                }
            }
        }
        Some(())
    }

    fn validate_tables(&self) -> Option<()> {
        for table in self
            .nodes
            .iter()
            .filter(|node| node.name() == Some("table"))
        {
            let mut seen_caption = false;
            let mut seen_head = false;
            let mut seen_foot = false;
            let mut rows = Vec::new();
            for (group, &child) in table.children.iter().enumerate() {
                let section = &self.nodes[child];
                let name = match section.kind {
                    Kind::Text(text) if text.trim().is_empty() => continue,
                    Kind::Element { name, .. } => name,
                    _ => return None,
                };
                let seen = match name {
                    "caption" => Some(&mut seen_caption),
                    "thead" => Some(&mut seen_head),
                    "tfoot" => Some(&mut seen_foot),
                    "tbody" => None,
                    _ => return None,
                };
                if let Some(seen) = seen {
                    if *seen {
                        return None;
                    }
                    *seen = true;
                }
                if name == "caption" {
                    continue;
                }
                for &row in &section.children {
                    let row = &self.nodes[row];
                    if matches!(row.kind, Kind::Text(text) if text.trim().is_empty()) {
                        continue;
                    }
                    if row.name() != Some("tr") {
                        return None;
                    }
                    let mut projected = table_spans::Row::new(group, name == "tfoot");
                    for &cell in &row.children {
                        match &self.nodes[cell].kind {
                            Kind::Text(text) if text.trim().is_empty() => {}
                            Kind::Element {
                                name: "td" | "th",
                                tag,
                                ..
                            } => projected.cells.push(table_spans::Cell::new(
                                tag.map_or(&[], |tag| tag.attrs.as_slice()),
                            )),
                            _ => return None,
                        }
                    }
                    rows.push(projected);
                }
            }
            // Reuse the existing bounded occupation planner to reject overlap,
            // cross-group spans and fabricated rows, without creating its grid.
            table_spans::plan(&rows, MAX_TABLE_PADDING_CELLS)?;
        }
        Some(())
    }

    fn render(&self, index: usize, sanitizer: &mut Sanitizer, out: &mut String) {
        let node = &self.nodes[index];
        match &node.kind {
            Kind::Text(text) => push_escaped_text(&decode_entities(text), out),
            Kind::Escaped(source) => push_escaped_text(source, out),
            Kind::Element { name, tag, void } => {
                let base = sanitizer.depth();
                let generated;
                let tag = match tag {
                    Some(tag) => *tag,
                    None => {
                        generated = Tag {
                            name: (*name).to_string(),
                            closing: false,
                            self_closing: false,
                            attrs: Vec::new(),
                        };
                        &generated
                    }
                };
                sanitizer.tag(tag, "", base, false, out, &mut |value, _, out| {
                    // Preserve the destination spelling through this structural
                    // pass. Final HTML rendering still vets the URL and applies
                    // explicitly supplied image bytes, exactly once.
                    push_escaped(value, out);
                    true
                });
                if *name == "table" {
                    // HTML's displayed header/footer order becomes explicit
                    // XHTML order, including source with an early tfoot.
                    for section in ["caption", "thead", "tbody", "tfoot"] {
                        for &child in &node.children {
                            if self.nodes[child].name() == Some(section) {
                                self.render(child, sanitizer, out);
                            }
                        }
                    }
                } else {
                    for &child in &node.children {
                        self.render(child, sanitizer, out);
                    }
                }
                if !*void {
                    sanitizer.close_to(base, out);
                }
            }
        }
    }
}

fn canonical_table(tokens: &[Piece<'_>]) -> Option<String> {
    let mut tree = Tree::default();
    for piece in tokens {
        match piece {
            Piece::Ignorable => {}
            Piece::Text(text) => {
                let table = tree.position(0, &["table"])?;
                if tree.content(table).is_none() && !decode_entities(text).trim().is_empty() {
                    return None;
                }
                tree.append(Kind::Text(text))?;
            }
            Piece::Tag(tag, source) => tree.tag(tag, source)?,
        }
    }
    if tree.nodes.first()?.name() != Some("table") {
        return None;
    }
    tree.validate_tables()?;
    let mut out = String::new();
    tree.render(0, &mut Sanitizer::default(), &mut out);
    Some(unique_attributes(&out))
}

/// XML forbids duplicate attributes. Deduplicate after allowlist admission,
/// preserving the first retained value (including the sanitizer's span rules).
fn unique_attributes(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    for piece in pieces(html) {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Ignorable => {}
            Piece::Tag(tag, _) => {
                out.push('<');
                if tag.closing {
                    out.push('/');
                }
                out.push_str(&tag.name);
                let mut seen = Vec::new();
                for (name, value) in &tag.attrs {
                    if seen.contains(&name.as_str()) {
                        continue;
                    }
                    seen.push(name.as_str());
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    if matches!(tag.name.as_str(), "td" | "th")
                        && matches!(name.as_str(), "colspan" | "rowspan")
                    {
                        let numeric = value.parse::<u32>().unwrap_or(1);
                        let numeric = if name == "colspan" {
                            numeric.clamp(1, 1000)
                        } else {
                            numeric.min(65534)
                        };
                        out.push_str(&numeric.to_string());
                    } else {
                        push_escaped(value, &mut out);
                    }
                    out.push('"');
                }
                out.push('>');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
