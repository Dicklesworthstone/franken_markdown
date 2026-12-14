//! Bounded, cursor-based admission for the native flowchart subset.
//!
//! Consume node labels before looking for edges: arrows, brackets, comments,
//! and semicolons in quoted text are content, not graph structure. A rejected
//! statement rejects the whole graph so callers can retain its source.

use super::DiagramError;
use super::diagnostic::Admission;
use super::flowchart_style::{Style, StyleSheet};
use super::{FlowDirection, FlowEdge, FlowNode, NodeShape};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_NODES: usize = 256;
const MAX_EDGES: usize = 1024;
const MAX_ID_BYTES: usize = 128;
const MAX_LABEL_BYTES: usize = 512;
const MAX_SUBGRAPHS: usize = 64;
const MAX_SUBGRAPH_DEPTH: usize = 16;

pub(super) struct Graph {
    pub dir: FlowDirection,
    pub nodes: BTreeMap<String, FlowNode>,
    pub order: Vec<String>,
    pub edges: Vec<FlowEdge>,
}

pub(super) struct Subgraph {
    pub id: String,
    pub label: String,
    pub parent: Option<usize>,
    pub direction: Option<FlowDirection>,
}

pub(super) struct ParsedGraph {
    pub graph: Graph,
    pub metadata: AccessibleText,
    pub subgraphs: Vec<Subgraph>,
    pub owners: BTreeMap<String, usize>,
    pub styles: BTreeMap<String, Style>,
}

#[derive(Default)]
pub(super) struct AccessibleText {
    pub title: Option<String>,
    pub description: Option<String>,
}

impl AccessibleText {
    pub fn write_svg(&self, svg: &mut String, default_title: Option<&str>) {
        if let Some(title) = self.title.as_deref().or(default_title) {
            svg.push_str("<title>");
            super::push_escaped_svg_text(title, svg);
            svg.push_str("</title>\n");
        }
        if let Some(description) = &self.description {
            svg.push_str("<desc>");
            super::push_escaped_svg_text(description, svg);
            svg.push_str("</desc>\n");
        }
    }
}

pub(super) fn parse_checked(source: &str) -> Result<ParsedGraph, DiagramError> {
    let admission = Admission::default();
    admission.finish(
        parse(source, &admission),
        "malformed flowchart syntax or unresolved graph reference",
    )
}

fn parse(source: &str, admission: &Admission) -> Option<ParsedGraph> {
    if source.len() > MAX_SOURCE_BYTES {
        return admission.limit("flowchart exceeds the 64 KiB source limit");
    }
    if source
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return None;
    }
    let mut parser = Parser {
        source,
        pos: 0,
        explicit_nodes: BTreeSet::new(),
        styles: StyleSheet::default(),
        admission,
    };
    let mut graph = Graph {
        dir: FlowDirection::TopToBottom,
        nodes: BTreeMap::new(),
        order: Vec::new(),
        edges: Vec::new(),
    };
    let mut metadata = AccessibleText::default();
    let mut subgraphs = Vec::new();
    let mut group_ids = BTreeSet::new();
    let mut members: Vec<BTreeSet<String>> = Vec::new();
    let mut stack = Vec::new();
    let mut owners = BTreeMap::new();
    parser.separators()?;
    if super::names_flowchart(parser.rest()) {
        parser.word()?;
        parser.spaces();
        if !parser.at_end_of_statement() {
            graph.dir = parser.direction()?;
            parser.spaces();
        }
        if !parser.at_end_of_statement() {
            return None;
        }
        parser.separators()?;
    }
    while !parser.rest().is_empty() {
        if parser.accessible_text(&mut metadata)? {
            parser.separators()?;
            continue;
        }
        if parser.styling()? {
            parser.separators()?;
            continue;
        }
        if parser.keyword("subgraph") {
            if subgraphs.len() == MAX_SUBGRAPHS {
                return admission.limit("flowchart exceeds the 64 subgraph limit");
            }
            if stack.len() == MAX_SUBGRAPH_DEPTH {
                return admission.limit("flowchart exceeds the 16 nested subgraph limit");
            }
            let id = parser.identifier()?.to_owned();
            parser.spaces();
            let label = if parser.take("[") {
                parser.label("]", true)?
            } else {
                id.clone()
            };
            parser.spaces();
            if label.trim().is_empty()
                || !parser.at_end_of_statement()
                || !group_ids.insert(id.clone())
            {
                return None;
            }
            subgraphs.push(Subgraph {
                id,
                label,
                parent: stack.last().copied(),
                direction: None,
            });
            members.push(BTreeSet::new());
            stack.push(subgraphs.len() - 1);
            parser.separators()?;
            continue;
        }
        if parser.keyword("end") {
            if !parser.at_end_of_statement() {
                return None;
            }
            let group = stack.pop()?;
            // Mermaid closes inner groups first and keeps an earlier group's
            // membership when a later group references the same node. Root
            // references never remove a node from its owning subgraph.
            for node in &members[group] {
                owners.entry(node.clone()).or_insert(group);
            }
            parser.separators()?;
            continue;
        }
        if parser.keyword("direction") {
            let group = *stack.last()?;
            let direction = parser.direction()?;
            parser.spaces();
            if !parser.at_end_of_statement() {
                return None;
            }
            subgraphs[group].direction = Some(direction);
            parser.separators()?;
            continue;
        }
        let mut from = parser.group(&mut graph)?;
        if let Some(&group) = stack.last() {
            members[group].extend(from.iter().cloned());
        }
        parser.spaces();
        while !parser.at_end_of_statement() {
            let (dashed, thick, arrow, label) = parser.edge()?;
            let to = parser.group(&mut graph)?;
            if let Some(&group) = stack.last() {
                members[group].extend(to.iter().cloned());
            }
            let count = from.len().checked_mul(to.len())?;
            if graph.edges.len().checked_add(count)? > MAX_EDGES {
                return admission.limit("flowchart exceeds the 1024 edge limit");
            }
            for from in &from {
                for to in &to {
                    graph.edges.push(FlowEdge {
                        from: from.clone(),
                        to: to.clone(),
                        label: label.clone(),
                        dashed,
                        thick,
                        arrow,
                    });
                }
            }
            from = to;
            parser.spaces();
        }
        parser.separators()?;
    }
    if !stack.is_empty()
        // A bare identifier can refer to a group declared later. A shaped or
        // labeled node is an explicit declaration and cannot share its ID.
        || group_ids
            .iter()
            .any(|id| parser.explicit_nodes.contains(id))
    {
        return None;
    }
    // Resolve the namespace only after all declarations and memberships are
    // known. Group endpoints never create phantom nodes or claim membership
    // in the group containing the relationship statement.
    for id in &group_ids {
        graph.nodes.remove(id);
        owners.remove(id);
    }
    graph.order.retain(|id| !group_ids.contains(id));
    if graph.nodes.len() > MAX_NODES {
        return admission.limit("flowchart exceeds the 256 node limit");
    }
    if graph.nodes.is_empty() {
        return None;
    }
    let mut populated = vec![false; subgraphs.len()];
    for &owner in owners.values() {
        let mut group = Some(owner);
        while let Some(index) = group {
            populated[index] = true;
            group = subgraphs[index].parent;
        }
    }
    if populated.iter().any(|populated| !populated) {
        return None;
    }
    let styles = parser.styles.resolve(
        graph
            .order
            .iter()
            .map(String::as_str)
            .chain(subgraphs.iter().map(|group| group.id.as_str())),
        admission,
    )?;
    Some(ParsedGraph {
        graph,
        metadata,
        subgraphs,
        owners,
        styles,
    })
}

struct Parser<'a, 'd> {
    source: &'a str,
    pos: usize,
    explicit_nodes: BTreeSet<String>,
    styles: StyleSheet,
    admission: &'d Admission,
}

impl<'a> Parser<'a, '_> {
    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }

    fn take(&mut self, token: &str) -> bool {
        if self.rest().starts_with(token) {
            self.pos += token.len();
            true
        } else {
            false
        }
    }

    fn keyword(&mut self, token: &str) -> bool {
        if let Some(rest) = self.rest().strip_prefix(token)
            && (rest.is_empty()
                || rest.starts_with(char::is_whitespace)
                || rest.starts_with(';')
                || rest.starts_with("%%"))
        {
            self.pos += token.len();
            self.spaces();
            true
        } else {
            false
        }
    }

    fn spaces(&mut self) {
        while let Some(c @ (' ' | '\t' | '\r')) = self.rest().chars().next() {
            self.pos += c.len_utf8();
        }
    }

    fn at_end_of_statement(&self) -> bool {
        self.rest().is_empty()
            || self.rest().starts_with(['\n', ';'])
            || self.rest().starts_with("%%")
    }

    /// Read directives only at a statement boundary. Labels and comments
    /// containing the same words remain owned by their normal grammar.
    fn accessible_text(&mut self, metadata: &mut AccessibleText) -> Option<bool> {
        let (keyword, slot, limit) = if self.rest().starts_with("accTitle") {
            ("accTitle", &mut metadata.title, 1024)
        } else if self.rest().starts_with("accDescr") {
            ("accDescr", &mut metadata.description, 4096)
        } else {
            return Some(false);
        };
        let after = self.rest()[keyword.len()..].trim_start_matches([' ', '\t']);
        let (value, end) = if let Some(line) = after.strip_prefix(':') {
            let len = line.find(['\r', '\n']).unwrap_or(line.len());
            (line[..len].trim(), &line[len..])
        } else if keyword == "accDescr"
            && let Some(block) = after.strip_prefix('{')
        {
            let (value, end) = block.split_once('}')?;
            (value.trim(), end)
        } else {
            // A node identifier can start with the same letters.
            return Some(false);
        };
        if value.is_empty() || slot.is_some() || value.contains(['\u{fffe}', '\u{ffff}']) {
            return None;
        }
        self.pos = self.source.len() - end.len();
        self.spaces();
        if !self.at_end_of_statement() {
            return None;
        }
        if value.len() > limit {
            return self
                .admission
                .limit("flowchart accessible text exceeds its byte limit");
        }
        let decoded = super::decode_mermaid_label(value, limit)?;
        let text = decoded
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            return None;
        }
        *slot = Some(text);
        Some(true)
    }

    fn styling(&mut self) -> Option<bool> {
        if self.keyword("classDef") {
            let names = self.identifiers()?;
            let style = Style::parse(self.style_text(), self.admission)?;
            self.styles.define(&names, &style, self.admission)?;
        } else if self.keyword("class") {
            let targets = self.identifiers()?;
            let names = self.identifiers()?;
            if !self.at_end_of_statement() {
                return None;
            }
            self.styles.assign(&targets, &names, self.admission)?;
        } else if self.keyword("style") {
            let targets = self.identifiers()?;
            let style = Style::parse(self.style_text(), self.admission)?;
            self.styles.direct(&targets, &style, self.admission)?;
        } else {
            return Some(false);
        }
        Some(true)
    }

    fn style_text(&mut self) -> &'a str {
        let rest = self.rest();
        let end = rest.find(['\n', ';']).unwrap_or(rest.len());
        let end = rest[..end].find("%%").unwrap_or(end);
        self.pos += end;
        &rest[..end]
    }

    fn identifiers(&mut self) -> Option<Vec<String>> {
        let mut ids = vec![self.identifier()?.to_owned()];
        self.spaces();
        while self.take(",") {
            ids.push(self.identifier()?.to_owned());
            if ids.len() > MAX_NODES + MAX_SUBGRAPHS {
                return self
                    .admission
                    .limit("flowchart exceeds the 320 style-target limit");
            }
            self.spaces();
        }
        Some(ids)
    }

    fn separators(&mut self) -> Option<()> {
        loop {
            self.spaces();
            if self.take(";") || self.take("\n") {
                continue;
            }
            if self.rest().starts_with("%%") {
                // Mermaid configuration is not an ordinary comment. Retain
                // it as source instead of silently drawing a different graph.
                if self.rest()[2..].trim_start().starts_with('{') {
                    return self.admission.unsupported(
                        "Mermaid configuration directives are outside the native flowchart profile",
                    );
                }
                self.pos += self.rest().find('\n').unwrap_or(self.rest().len());
                continue;
            }
            return Some(());
        }
    }

    fn word(&mut self) -> Option<&'a str> {
        let start = self.pos;
        while let Some(c) = self.rest().chars().next() {
            if c.is_whitespace() || c == ';' || self.rest().starts_with("%%") {
                break;
            }
            self.pos += c.len_utf8();
        }
        (self.pos != start).then_some(&self.source[start..self.pos])
    }

    fn direction(&mut self) -> Option<FlowDirection> {
        Some(match self.word()? {
            "TD" | "TB" => FlowDirection::TopToBottom,
            "BT" => FlowDirection::BottomToTop,
            "LR" => FlowDirection::LeftToRight,
            "RL" => FlowDirection::RightToLeft,
            _ => return None,
        })
    }

    fn group(&mut self, graph: &mut Graph) -> Option<Vec<String>> {
        let mut nodes = vec![self.node(graph)?];
        self.spaces();
        while self.take("&") {
            let id = self.node(graph)?;
            if !nodes.contains(&id) {
                nodes.push(id);
            }
            self.spaces();
        }
        Some(nodes)
    }

    fn identifier(&mut self) -> Option<&'a str> {
        self.spaces();
        let start = self.pos;
        while let Some(c) = self.rest().chars().next() {
            if !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
                || self.rest().starts_with("--")
                || self.rest().starts_with("-.")
            {
                break;
            }
            self.pos += c.len_utf8();
        }
        let id = &self.source[start..self.pos];
        if id.len() > MAX_ID_BYTES {
            return self
                .admission
                .limit("flowchart identifier exceeds the 128 byte limit");
        }
        if matches!(id, "click" | "linkStyle") {
            return self
                .admission
                .unsupported("flowchart interaction or link-style directives are unsupported");
        }
        if id.is_empty()
            || matches!(
                id,
                "graph"
                    | "flowchart"
                    | "subgraph"
                    | "end"
                    | "direction"
                    | "style"
                    | "classDef"
                    | "class"
                    | "click"
                    | "linkStyle"
                    | "accTitle"
                    | "accDescr"
            )
        {
            return None;
        }
        Some(id)
    }

    fn node(&mut self, graph: &mut Graph) -> Option<String> {
        let id = self.identifier()?;
        self.spaces();
        if ["[[", "[(", "[/", "[\\", "{{", "((("]
            .iter()
            .any(|open| self.rest().starts_with(open))
        {
            return self
                .admission
                .unsupported("flowchart node shape is outside the native profile");
        }
        let shape = if self.take("([") {
            Some((NodeShape::Stadium, "])"))
        } else if self.take("((") {
            Some((NodeShape::Circle, "))"))
        } else if self.take("[") {
            Some((NodeShape::Rectangle, "]"))
        } else if self.take("(") {
            Some((NodeShape::Rounded, ")"))
        } else if self.take("{") {
            Some((NodeShape::Diamond, "}"))
        } else {
            None
        };
        let explicit = shape.is_some();
        let (shape, label) = if let Some((shape, close)) = shape {
            (shape, self.label(close, true)?)
        } else {
            (NodeShape::Rectangle, id.to_owned())
        };
        // Class attachments belong to this occurrence even when a bare ID
        // already exists. Styles never create nodes or change group ownership.
        self.spaces();
        if self.take(":::") {
            let names = self.identifiers()?;
            self.styles
                .assign(&[id.to_owned()], &names, self.admission)?;
        }
        if explicit {
            self.explicit_nodes.insert(id.to_owned());
        }
        if !graph.nodes.contains_key(id) {
            // Up to one bare forward reference per group can temporarily
            // occupy this map. Enforce the real node limit after resolution.
            if graph.nodes.len() >= MAX_NODES + MAX_SUBGRAPHS {
                return self
                    .admission
                    .limit("flowchart exceeds the 320 node and group-reference limit");
            }
            graph.order.push(id.to_owned());
        } else if !explicit {
            return Some(id.to_owned());
        }
        let width = (label.len() as f32 * 8.5 + 32.0).max(80.0);
        let height = match shape {
            NodeShape::Diamond => 54.0,
            NodeShape::Circle => width,
            _ => 38.0,
        };
        graph.nodes.insert(
            id.to_owned(),
            FlowNode {
                label,
                shape,
                layer: 0,
                x: 0.0,
                y: 0.0,
                width,
                height,
            },
        );
        Some(id.to_owned())
    }

    fn label(&mut self, close: &str, node: bool) -> Option<String> {
        self.spaces();
        let quoted = self.take("\"");
        let start = self.pos;
        while !self.rest().is_empty() {
            if quoted && self.take("\"") {
                let label = self.source[start..self.pos - 1].to_owned();
                self.spaces();
                if label.len() > MAX_LABEL_BYTES {
                    return self
                        .admission
                        .limit("flowchart label exceeds the 512 byte limit");
                }
                return self.take(close).then_some(label);
            }
            if !quoted && self.rest().starts_with(close) {
                let label = self.source[start..self.pos].trim().to_owned();
                self.pos += close.len();
                if label.len() > MAX_LABEL_BYTES {
                    return self
                        .admission
                        .limit("flowchart label exceeds the 512 byte limit");
                }
                return Some(label);
            }
            let c = self.rest().chars().next()?;
            if self.pos - start >= MAX_LABEL_BYTES {
                return self
                    .admission
                    .limit("flowchart label exceeds the 512 byte limit");
            }
            if c == '\n'
                || (!quoted
                    && (c == '"' || (node && matches!(c, '[' | ']' | '(' | ')' | '{' | '}'))))
            {
                return None;
            }
            self.pos += c.len_utf8();
        }
        None
    }

    fn edge(&mut self) -> Option<(bool, bool, bool, Option<String>)> {
        self.spaces();
        for (token, dashed, thick, arrow) in [
            ("-.->", true, false, true),
            ("-.-", true, false, false),
            ("-->", false, false, true),
            ("---", false, false, false),
            ("==>", false, true, true),
            ("===", false, true, false),
        ] {
            if self.take(token) {
                self.spaces();
                let label = if self.take("|") {
                    Some(self.label("|", false)?)
                } else {
                    None
                };
                return Some((dashed, thick, arrow, label));
            }
        }
        let (dashed, thick, closers) = if self.take("--") {
            (false, false, ["-->", "---"])
        } else if self.take("-.") {
            (true, false, [".->", ".-"])
        } else if self.take("==") {
            (false, true, ["==>", "==="])
        } else {
            return None;
        };
        self.spaces();
        let quoted = self.take("\"");
        let start = self.pos;
        let (label, arrow) = loop {
            if quoted && self.take("\"") {
                let label = self.source[start..self.pos - 1].to_owned();
                self.spaces();
                if self.take(closers[0]) {
                    break (label, true);
                }
                if self.take(closers[1]) {
                    break (label, false);
                }
                return None;
            }
            if !quoted {
                let end = self.pos;
                if self.take(closers[0]) {
                    break (self.source[start..end].trim().to_owned(), true);
                }
                if self.take(closers[1]) {
                    break (self.source[start..end].trim().to_owned(), false);
                }
            }
            let c = self.rest().chars().next()?;
            if self.pos - start >= MAX_LABEL_BYTES {
                return self
                    .admission
                    .limit("flowchart label exceeds the 512 byte limit");
            }
            if c == '\n' || (!quoted && matches!(c, ';' | '"' | '|')) {
                return None;
            }
            self.pos += c.len_utf8();
        };
        if label.len() > MAX_LABEL_BYTES {
            return self
                .admission
                .limit("flowchart edge label exceeds the 512 byte limit");
        }
        if label.is_empty() {
            return None;
        }
        Some((dashed, thick, arrow, Some(label)))
    }
}
