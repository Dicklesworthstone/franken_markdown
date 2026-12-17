//! Bounded Mermaid entity-relationship diagrams with native crow-foot geometry.
//!
//! Parse the whole source before producing a scene. Entity attributes and
//! aliases retain source ownership; unsupported directives never disappear
//! behind a partially rendered diagram.

use super::diagnostic::Admission;
use super::{DiagramError, DiagramErrorKind};
use super::{
    FlowDirection, FlowEdge, FlowNode, NodeShape, SvgInt, SvgNum, escape_svg_attr, escape_svg_text,
};
use std::collections::BTreeMap;

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_ENTITIES: usize = 256;
const MAX_RELATIONSHIPS: usize = 1024;
const MAX_ATTRIBUTES: usize = 2048;
const MAX_ENTITY_ATTRIBUTES: usize = 128;
const MAX_ID_BYTES: usize = 128;
const MAX_LABEL_BYTES: usize = 512;
// Virtual node padding keeps endpoint symbols clear of routing corners,
// captions, adjacent entities and the actual table's painted bounds.
const PORT_SPACE: f32 = 26.0;
const CELL_PAD: f32 = 10.0;
const LINE_HEIGHT: f32 = 18.0;

#[derive(Clone, Copy)]
enum Cardinality {
    ZeroOrOne,
    One,
    ZeroOrMany,
    OneOrMany,
}

impl Cardinality {
    fn optional(self) -> bool {
        matches!(self, Self::ZeroOrOne | Self::ZeroOrMany)
    }

    fn many(self) -> bool {
        matches!(self, Self::ZeroOrMany | Self::OneOrMany)
    }

    fn name(self) -> &'static str {
        match self {
            Self::ZeroOrOne => "zero or one",
            Self::One => "exactly one",
            Self::ZeroOrMany => "zero or more",
            Self::OneOrMany => "one or more",
        }
    }
}

struct Attribute {
    kind: String,
    name: String,
    keys: Vec<&'static str>,
    comment: String,
}

struct Entity {
    label: String,
    alias: Option<String>,
    attributes: Vec<Attribute>,
}

struct Relationship {
    edge: FlowEdge,
    from_card: Cardinality,
    to_card: Cardinality,
}

struct Diagram<'d> {
    admission: &'d Admission,
    entities: BTreeMap<String, Entity>,
    order: Vec<String>,
    relationships: Vec<Relationship>,
    dir: FlowDirection,
    direction_seen: bool,
    attributes: usize,
}

impl Diagram<'_> {
    fn entity(&mut self, id: &str, alias: Option<String>) -> Option<()> {
        if !self.entities.contains_key(id) {
            if self.entities.len() >= MAX_ENTITIES {
                return self
                    .admission
                    .limit("entity diagram exceeds the 256 entity limit");
            }
            self.order.push(id.to_owned());
            self.entities.insert(
                id.to_owned(),
                Entity {
                    label: id.to_owned(),
                    alias: None,
                    attributes: Vec::new(),
                },
            );
        }
        if let Some(alias) = alias {
            let entity = self.entities.get_mut(id)?;
            if entity.alias.as_ref().is_some_and(|old| old != &alias) {
                return None;
            }
            entity.label.clone_from(&alias);
            entity.alias = Some(alias);
        }
        Some(())
    }
}

pub(super) fn is_header(line: &str) -> bool {
    matches!(line.split_whitespace().next(), Some("erDiagram"))
}

fn parse<'d>(source: &str, admission: &'d Admission) -> Option<Diagram<'d>> {
    if source.len() > MAX_SOURCE_BYTES {
        return admission.limit("entity diagram exceeds the 64 KiB source limit");
    }
    if source.chars().any(|ch| {
        (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            || matches!(ch, '\u{fffe}' | '\u{ffff}')
    }) {
        return None;
    }
    let mut cursor = Cursor {
        source,
        pos: 0,
        admission,
    };
    cursor.blank()?;
    if !cursor.keyword("erDiagram") {
        return None;
    }
    cursor.line_end()?;
    let mut diagram = Diagram {
        admission,
        entities: BTreeMap::new(),
        order: Vec::new(),
        relationships: Vec::new(),
        dir: FlowDirection::TopToBottom,
        direction_seen: false,
        attributes: 0,
    };
    loop {
        cursor.blank()?;
        if cursor.rest().is_empty() {
            break;
        }
        if cursor.keyword("direction") {
            if diagram.direction_seen {
                return None;
            }
            cursor.spaces();
            diagram.dir = match cursor.name(MAX_ID_BYTES, false)?.as_str() {
                "TB" => FlowDirection::TopToBottom,
                "BT" => FlowDirection::BottomToTop,
                "LR" => FlowDirection::LeftToRight,
                "RL" => FlowDirection::RightToLeft,
                _ => return None,
            };
            diagram.direction_seen = true;
            cursor.line_end()?;
            continue;
        }
        let from = cursor.name(MAX_ID_BYTES, true)?;
        cursor.spaces();
        let alias = if cursor.take("[") {
            cursor.spaces();
            let alias = cursor.name(MAX_LABEL_BYTES, false)?;
            cursor.spaces();
            if !cursor.take("]") {
                return None;
            }
            cursor.spaces();
            Some(alias)
        } else {
            None
        };
        let has_alias = alias.is_some();
        diagram.entity(&from, alias)?;
        if cursor.take("{") {
            attributes(&mut cursor, &mut diagram, &from)?;
            cursor.line_end()?;
            continue;
        }
        if cursor.at_line_end() {
            cursor.line_end()?;
            continue;
        }
        // Aliases belong to declarations, not relationship endpoints.
        if diagram.relationships.len() >= MAX_RELATIONSHIPS {
            return admission.limit("entity diagram exceeds the 1024 relationship limit");
        }
        if has_alias {
            return None;
        }
        let from_card = cursor.cardinality(true)?;
        cursor.spaces();
        let dashed = if cursor.take("--") {
            false
        } else if cursor.take("..") {
            true
        } else {
            return None;
        };
        cursor.spaces();
        let to_card = cursor.cardinality(false)?;
        cursor.spaces();
        let to = cursor.name(MAX_ID_BYTES, true)?;
        cursor.spaces();
        if !cursor.take(":") {
            return None;
        }
        cursor.spaces();
        let label = if cursor.rest().starts_with('"') {
            cursor.quoted(MAX_LABEL_BYTES)?
        } else {
            cursor.name(MAX_LABEL_BYTES, false)?
        };
        cursor.line_end()?;
        diagram.entity(&to, None)?;
        diagram.relationships.push(Relationship {
            edge: FlowEdge {
                from,
                to,
                label: Some(label.replace('\t', "    ")),
                dashed,
                thick: false,
                arrow: false,
            },
            from_card,
            to_card,
        });
    }
    (!diagram.entities.is_empty()).then_some(diagram)
}

fn attributes(cursor: &mut Cursor<'_, '_>, diagram: &mut Diagram<'_>, id: &str) -> Option<()> {
    loop {
        cursor.blank()?;
        if cursor.take("}") {
            return Some(());
        }
        if diagram.attributes >= MAX_ATTRIBUTES {
            return cursor
                .admission
                .limit("entity diagram exceeds the 2048 attribute limit");
        }
        if diagram.entities.get(id)?.attributes.len() >= MAX_ENTITY_ATTRIBUTES {
            return cursor
                .admission
                .limit("entity exceeds the 128 attribute limit");
        }
        let kind = cursor.attribute_word(true)?;
        cursor.blank()?;
        let mut name = cursor.attribute_word(false)?;
        let primary = name.starts_with('*');
        if primary {
            name.remove(0);
        }
        cursor.blank()?;
        let mut keys = Vec::new();
        if let Some(key) = cursor.key() {
            keys.push(key);
            loop {
                cursor.blank()?;
                if !cursor.take(",") {
                    break;
                }
                cursor.blank()?;
                let key = cursor.key()?;
                if keys.contains(&key) {
                    return None;
                }
                keys.push(key);
            }
        }
        if primary && !keys.contains(&"PK") {
            keys.insert(0, "PK");
        }
        cursor.blank()?;
        let comment = if cursor.rest().starts_with('"') {
            cursor.quoted(MAX_LABEL_BYTES)?
        } else {
            String::new()
        };
        diagram.entities.get_mut(id)?.attributes.push(Attribute {
            kind,
            name,
            keys,
            comment,
        });
        diagram.attributes += 1;
    }
}

struct Cursor<'a, 'd> {
    source: &'a str,
    pos: usize,
    admission: &'d Admission,
}

impl Cursor<'_, '_> {
    fn rest(&self) -> &str {
        &self.source[self.pos..]
    }

    fn take(&mut self, value: &str) -> bool {
        if self.rest().starts_with(value) {
            self.pos += value.len();
            true
        } else {
            false
        }
    }

    fn keyword(&mut self, value: &str) -> bool {
        if self.rest().strip_prefix(value).is_some_and(|tail| {
            tail.is_empty() || tail.starts_with(char::is_whitespace) || tail.starts_with("%%")
        }) {
            self.pos += value.len();
            true
        } else {
            false
        }
    }

    fn spaces(&mut self) {
        while let Some(ch @ (' ' | '\t')) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
        }
    }

    fn comment(&mut self) -> Option<()> {
        if self.rest().starts_with("%%") {
            if self.rest()[2..].trim_start().starts_with('{') {
                return self.admission.unsupported(
                    "Mermaid configuration directives are outside the native entity profile",
                );
            }
            self.pos += self.rest().find(['\r', '\n']).unwrap_or(self.rest().len());
        }
        Some(())
    }

    fn blank(&mut self) -> Option<()> {
        loop {
            while let Some(ch @ (' ' | '\t' | '\r' | '\n')) = self.rest().chars().next() {
                self.pos += ch.len_utf8();
            }
            if !self.rest().starts_with("%%") {
                return Some(());
            }
            self.comment()?;
        }
    }

    fn at_line_end(&self) -> bool {
        self.rest().is_empty()
            || self.rest().starts_with(['\r', '\n'])
            || self.rest().starts_with("%%")
    }

    fn line_end(&mut self) -> Option<()> {
        self.spaces();
        self.comment()?;
        self.at_line_end().then_some(())
    }

    fn quoted(&mut self, limit: usize) -> Option<String> {
        if !self.take("\"") {
            return None;
        }
        let end = self.rest().find('"')?;
        let value = self.rest().get(..end)?;
        if value.len() > limit {
            return self
                .admission
                .limit("entity diagram text exceeds its byte limit");
        }
        if value.contains(['\r', '\n']) {
            return None;
        }
        let value = value.to_owned();
        self.pos += end + 1;
        Some(value)
    }

    fn name(&mut self, limit: usize, identity: bool) -> Option<String> {
        if self.rest().starts_with('"') {
            let value = self.quoted(limit)?;
            return (!value.trim().is_empty()).then_some(value);
        }
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '*')) {
                break;
            }
            self.pos += ch.len_utf8();
        }
        let value = &self.source[start..self.pos];
        if value.len() > limit {
            return self
                .admission
                .limit("entity diagram name exceeds its byte limit");
        }
        if identity
            && matches!(
                value,
                "erDiagram"
                    | "direction"
                    | "style"
                    | "classDef"
                    | "class"
                    | "click"
                    | "subgraph"
                    | "end"
                    | "accTitle"
                    | "accDescr"
                    | "title"
            )
        {
            return self
                .admission
                .unsupported("entity diagram directive is outside the native profile");
        }
        if value.is_empty() {
            return None;
        }
        Some(value.to_owned())
    }

    fn cardinality(&mut self, left: bool) -> Option<Cardinality> {
        let spellings = if left {
            ["|o", "||", "}o", "}|"]
        } else {
            ["o|", "||", "o{", "|{"]
        };
        for (spelling, cardinality) in spellings.into_iter().zip([
            Cardinality::ZeroOrOne,
            Cardinality::One,
            Cardinality::ZeroOrMany,
            Cardinality::OneOrMany,
        ]) {
            if self.take(spelling) {
                return Some(cardinality);
            }
        }
        None
    }

    fn attribute_word(&mut self, kind: bool) -> Option<String> {
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() || matches!(ch, '"' | '}' | '%') {
                break;
            }
            self.pos += ch.len_utf8();
        }
        let value = &self.source[start..self.pos];
        let stem = if kind {
            value.strip_suffix('?').unwrap_or(value)
        } else {
            value.strip_prefix('*').unwrap_or(value)
        };
        if value.len() > MAX_ID_BYTES {
            return self
                .admission
                .limit("entity attribute exceeds the 128 byte limit");
        }
        if stem
            .chars()
            .next()
            .is_none_or(|ch| !(ch.is_alphabetic() || ch == '_'))
            || !stem.chars().all(|ch| {
                ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ',' | '[' | ']' | '(' | ')')
            })
        {
            return None;
        }
        Some(value.to_owned())
    }

    fn key(&mut self) -> Option<&'static str> {
        for key in ["PK", "FK", "UK"] {
            if self.rest().strip_prefix(key).is_some_and(|tail| {
                tail.is_empty()
                    || tail.starts_with(char::is_whitespace)
                    || tail.starts_with([',', '"', '}'])
                    || tail.starts_with("%%")
            }) {
                self.pos += key.len();
                return Some(key);
            }
        }
        None
    }
}

// Each ASCII character reserves a full em, and non-ASCII characters reserve
// two ems, including wide W/M glyphs in the fixed SVG font family. Wrapped lines
// are source slices: no text is omitted, ellipsized or reinterpreted as markup.
fn units(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

fn wrap(text: &str, columns: usize) -> Vec<String> {
    // XML/browser tab stops vary; four explicit spaces keep native geometry
    // and browser text identical without changing the entity lookup identity.
    let text = text.replace('\t', "    ");
    let mut result = Vec::new();
    let (mut start, mut used) = (0, 0);
    for (offset, ch) in text.char_indices() {
        let width = if ch.is_ascii() { 1 } else { 2 };
        if used + width > columns {
            result.push(text[start..offset].to_owned());
            start = offset;
            used = 0;
        }
        used += width;
    }
    result.push(text[start..].to_owned());
    result
}

struct EntityBox {
    title: Vec<String>,
    rows: Vec<[Vec<String>; 4]>,
    columns: [f32; 4],
    row_heights: Vec<f32>,
    header_height: f32,
    width: f32,
    height: f32,
}

impl EntityBox {
    fn new(entity: &Entity) -> Self {
        let title = wrap(&entity.label, 48);
        let mut columns = [0.0_f32; 4];
        let keys = entity
            .attributes
            .iter()
            .any(|attribute| !attribute.keys.is_empty());
        let comments = entity
            .attributes
            .iter()
            .any(|attribute| !attribute.comment.is_empty());
        let mut rows = Vec::new();
        let mut row_heights = Vec::new();
        for attribute in &entity.attributes {
            let row = [
                wrap(&attribute.kind, 24),
                wrap(&attribute.name, 32),
                vec![attribute.keys.join(", ")],
                wrap(&attribute.comment, 40),
            ];
            for (index, lines) in row.iter().enumerate() {
                if index < 2 || (index == 2 && keys) || (index == 3 && comments) {
                    let width = lines.iter().map(|line| units(line)).max().unwrap_or(0);
                    columns[index] = columns[index].max(width as f32 * 12.0 + CELL_PAD * 2.0);
                }
            }
            let lines = row.iter().map(Vec::len).max().unwrap_or(1);
            row_heights.push(lines as f32 * LINE_HEIGHT + 12.0);
            rows.push(row);
        }
        let title_width =
            title.iter().map(|line| units(line)).max().unwrap_or(0) as f32 * 13.0 + 24.0;
        let width = title_width.max(columns.iter().sum()).max(120.0);
        if !rows.is_empty() {
            columns[1] += width - columns.iter().sum::<f32>();
        }
        let header_height = title.len() as f32 * LINE_HEIGHT + 16.0;
        let height = header_height + row_heights.iter().sum::<f32>();
        Self {
            title,
            rows,
            columns,
            row_heights,
            header_height,
            width,
            height,
        }
    }
}

pub(super) fn render_checked(source: &str) -> Result<String, DiagramError> {
    let admission = Admission::default();
    let diagram = admission.finish(
        parse(source, &admission),
        "malformed entity diagram syntax or entity reference",
    )?;
    draw(diagram).ok_or_else(|| {
        DiagramError::new(
            DiagramErrorKind::Geometry,
            "entity diagram cannot be laid out within the bounded geometry profile",
        )
    })
}

fn draw(diagram: Diagram<'_>) -> Option<String> {
    let mut boxes = BTreeMap::new();
    let mut nodes = BTreeMap::new();
    for id in &diagram.order {
        let entity = diagram.entities.get(id)?;
        let measured = EntityBox::new(entity);
        nodes.insert(
            id.clone(),
            FlowNode {
                label: entity.label.clone(),
                shape: NodeShape::Rectangle,
                layer: 0,
                x: 0.0,
                y: 0.0,
                width: measured.width + PORT_SPACE * 2.0,
                height: measured.height + PORT_SPACE * 2.0,
            },
        );
        boxes.insert(id.clone(), measured);
    }
    let edges: Vec<_> = diagram
        .relationships
        .iter()
        .map(|relation| relation.edge.clone())
        .collect();
    super::assign_flowchart_layers(&mut nodes, &diagram.order, &edges);
    let (mut width, mut height) =
        super::layout_flowchart_nodes(&mut nodes, &diagram.order, &edges, diagram.dir);
    let routes =
        super::layout_flowchart_returns(&mut nodes, &edges, diagram.dir, &mut width, &mut height);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\" class=\"fmd-diagram fmd-er\" role=\"img\" font-family=\"Arial,Helvetica,sans-serif\" xml:space=\"preserve\">\n<title>Entity relationship diagram</title>\n<desc>",
        SvgInt(width),
        SvgInt(height),
        SvgInt(width),
        SvgInt(height)
    );
    for relationship in &diagram.relationships {
        let from = &diagram.entities.get(&relationship.edge.from)?.label;
        let to = &diagram.entities.get(&relationship.edge.to)?.label;
        svg.push_str(&escape_svg_text(&format!(
            "{from} ({}) to {to} ({}), {}: {}. ",
            relationship.from_card.name(),
            relationship.to_card.name(),
            if relationship.edge.dashed {
                "non-identifying"
            } else {
                "identifying"
            },
            relationship.edge.label.as_deref().unwrap_or("")
        )));
    }
    svg.push_str("</desc>\n");
    svg.push_str(r#"<style>
.fmd-er-entity-bg { fill: var(--bg-canvas, #ffffff); }
.fmd-er-entity-header { fill: var(--bg-subtle, #f6f8fa); }
.fmd-er-entity-stripe { fill: var(--bg-subtle, #f6f8fa); }
.fmd-er-entity-border, .fmd-er-cell-rule { fill: none; stroke: var(--border-default, #d0d7de); stroke-width: 1; }
.fmd-er-title { fill: var(--fg-default, #1f2328); font-size: 13px; font-weight: 600; text-anchor: middle; }
.fmd-er-attribute { fill: var(--fg-default, #1f2328); font-size: 12px; }
.fmd-er-edge, .fmd-er-cardinality { fill: none; stroke: var(--fg-muted, #57606a); stroke-width: 1.5; }
.fmd-er-cardinality-circle { fill: var(--bg-canvas, #ffffff); stroke: var(--fg-muted, #57606a); stroke-width: 1.5; }
.fmd-er-label-bg { fill: var(--bg-canvas, #ffffff); }
.fmd-er-label { fill: var(--fg-muted, #57606a); font-size: 11px; text-anchor: middle; }
@media (prefers-color-scheme: dark) {
.fmd-er-entity-bg, .fmd-er-cardinality-circle, .fmd-er-label-bg { fill: #161b22; }
.fmd-er-entity-header, .fmd-er-entity-stripe { fill: #21262d; }
.fmd-er-entity-border, .fmd-er-cell-rule { stroke: #30363d; }
.fmd-er-title, .fmd-er-attribute { fill: #e6edf3; }
.fmd-er-edge, .fmd-er-cardinality, .fmd-er-cardinality-circle { stroke: #8b949e; }
.fmd-er-label { fill: #8b949e; }
}
</style>
"#);
    let axis = match diagram.dir {
        FlowDirection::TopToBottom => (0.0, 1.0),
        FlowDirection::BottomToTop => (0.0, -1.0),
        FlowDirection::LeftToRight => (1.0, 0.0),
        FlowDirection::RightToLeft => (-1.0, 0.0),
    };
    let horizontal = axis.0 != 0.0;
    let mut from_offsets = vec![0.0_f32; diagram.relationships.len()];
    let mut to_offsets = vec![0.0_f32; diagram.relationships.len()];
    let mut face_groups: BTreeMap<(&str, bool), Vec<(usize, f32)>> = BTreeMap::new();
    for (index, (relationship, route)) in diagram.relationships.iter().zip(&routes).enumerate() {
        let from = nodes.get(&relationship.edge.from)?;
        let to = nodes.get(&relationship.edge.to)?;
        let (peer_for_from, peer_for_to) = if let Some(route) = route {
            let rail_cross = if horizontal {
                route.points[2].1
            } else {
                route.points[2].0
            };
            (rail_cross, rail_cross)
        } else if horizontal {
            (to.y + to.height / 2.0, from.y + from.height / 2.0)
        } else {
            (to.x + to.width / 2.0, from.x + from.width / 2.0)
        };
        face_groups
            .entry((relationship.edge.from.as_str(), true))
            .or_default()
            .push((index, peer_for_from));
        face_groups
            .entry((relationship.edge.to.as_str(), false))
            .or_default()
            .push((index, peer_for_to));
    }
    for ((entity_id, outgoing), mut group) in face_groups {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let measured = boxes.get(entity_id)?;
        let face = if horizontal {
            measured.height
        } else {
            measured.width
        };
        let count = group.len();
        let step = ((face - 16.0).max(0.0) / (count - 1) as f32).min(24.0);
        let start = -step * (count - 1) as f32 / 2.0;
        for (slot, (edge_index, _)) in group.into_iter().enumerate() {
            let offset = start + slot as f32 * step;
            if outgoing {
                from_offsets[edge_index] = offset;
            } else {
                to_offsets[edge_index] = offset;
            }
        }
    }
    for (index, (relationship, route)) in diagram.relationships.iter().zip(routes).enumerate() {
        let edge = &relationship.edge;
        let from = nodes.get(&edge.from)?;
        let to = nodes.get(&edge.to)?;
        let (mut x1, mut y1, mut x2, mut y2) = super::get_edge_endpoints(from, to, diagram.dir);
        let (dfx, dfy) = if horizontal {
            (0.0, from_offsets[index])
        } else {
            (from_offsets[index], 0.0)
        };
        let (dtx, dty) = if horizontal {
            (0.0, to_offsets[index])
        } else {
            (to_offsets[index], 0.0)
        };
        x1 += dfx;
        y1 += dfy;
        x2 += dtx;
        y2 += dty;
        let dash = if edge.dashed {
            " stroke-dasharray=\"4,4\""
        } else {
            ""
        };
        let edge_meta = format!(
            " data-edge-from=\"{}\" data-edge-to=\"{}\"",
            escape_svg_attr(&edge.from),
            escape_svg_attr(&edge.to)
        );
        let (label_x, label_y, label_width) = if let Some(route) = route {
            let [mut a, mut b, c, d, mut e, mut f] = route.points;
            a.0 += dfx;
            a.1 += dfy;
            b.0 += dfx;
            b.1 += dfy;
            e.0 += dtx;
            e.1 += dty;
            f.0 += dtx;
            f.1 += dty;
            svg.push_str(&format!(
                "<path d=\"M {} {} L {} {} L {} {} L {} {} L {} {} L {} {}\" class=\"fmd-er-edge\"{edge_meta}{dash} />\n",
                SvgNum(a.0), SvgNum(a.1), SvgNum(b.0), SvgNum(b.1),
                SvgNum(c.0), SvgNum(c.1), SvgNum(d.0), SvgNum(d.1),
                SvgNum(e.0), SvgNum(e.1), SvgNum(f.0), SvgNum(f.1)
            ));
            (route.label.0, route.label.1, route.label_width)
        } else {
            let (cx1, cy1, cx2, cy2) = if axis.0 == 0.0 {
                (x1, (y1 + y2) / 2.0, x2, (y1 + y2) / 2.0)
            } else {
                ((x1 + x2) / 2.0, y1, (x1 + x2) / 2.0, y2)
            };
            svg.push_str(&format!(
                "<path d=\"M {} {} C {} {}, {} {}, {} {}\" class=\"fmd-er-edge\"{edge_meta}{dash} />\n",
                SvgNum(x1),
                SvgNum(y1),
                SvgNum(cx1),
                SvgNum(cy1),
                SvgNum(cx2),
                SvgNum(cy2),
                SvgNum(x2),
                SvgNum(y2)
            ));
            (
                (x1 + x2) / 2.0,
                (y1 + y2) / 2.0,
                super::flowchart_label_width(edge.label.as_deref().unwrap_or("")),
            )
        };
        endpoint(
            &mut svg,
            (x1 - axis.0 * PORT_SPACE, y1 - axis.1 * PORT_SPACE),
            axis,
            relationship.from_card,
            dash,
        );
        endpoint(
            &mut svg,
            (x2 + axis.0 * PORT_SPACE, y2 + axis.1 * PORT_SPACE),
            (-axis.0, -axis.1),
            relationship.to_card,
            dash,
        );
        if let Some(label) = edge.label.as_deref().filter(|label| !label.is_empty()) {
            svg.push_str(&format!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"16\" class=\"fmd-er-label-bg\" />\n<text x=\"{}\" y=\"{}\" class=\"fmd-er-label\">{}</text>\n",
                SvgNum(label_x - label_width / 2.0), SvgNum(label_y - 8.0),
                SvgNum(label_width), SvgNum(label_x), SvgNum(label_y + 4.0),
                escape_svg_text(label)
            ));
        }
    }
    for id in &diagram.order {
        draw_entity(&mut svg, id, nodes.get(id)?, boxes.get(id)?);
    }
    svg.push_str("</svg>\n");
    Some(svg)
}

fn endpoint(svg: &mut String, origin: (f32, f32), axis: (f32, f32), card: Cardinality, dash: &str) {
    let point = |distance: f32, cross: f32| {
        (
            origin.0 + axis.0 * distance - axis.1 * cross,
            origin.1 + axis.1 * distance + axis.0 * cross,
        )
    };
    let line = |svg: &mut String, from: (f32, f32), to: (f32, f32), extra: &str| {
        svg.push_str(&format!(
            "<path d=\"M {} {} L {} {}\" class=\"fmd-er-cardinality\"{extra} />\n",
            SvgNum(from.0),
            SvgNum(from.1),
            SvgNum(to.0),
            SvgNum(to.1)
        ));
    };
    let metadata = format!("{dash} data-cardinality=\"{}\"", card.name());
    line(svg, point(0.0, 0.0), point(PORT_SPACE, 0.0), &metadata);
    if card.many() {
        let a = point(2.0, -6.0);
        let b = point(12.0, 0.0);
        let c = point(2.0, 6.0);
        svg.push_str(&format!(
            "<path d=\"M {} {} L {} {} L {} {}\" class=\"fmd-er-cardinality\" />\n",
            SvgNum(a.0),
            SvgNum(a.1),
            SvgNum(b.0),
            SvgNum(b.1),
            SvgNum(c.0),
            SvgNum(c.1)
        ));
    } else {
        line(svg, point(6.0, -6.0), point(6.0, 6.0), "");
    }
    if card.optional() {
        let center = point(20.0, 0.0);
        svg.push_str(&format!(
            "<circle cx=\"{}\" cy=\"{}\" r=\"4\" class=\"fmd-er-cardinality-circle\" />\n",
            SvgNum(center.0),
            SvgNum(center.1)
        ));
    } else {
        line(svg, point(19.0, -6.0), point(19.0, 6.0), "");
    }
}

fn draw_entity(svg: &mut String, id: &str, node: &FlowNode, measured: &EntityBox) {
    let (x, y) = (node.x + PORT_SPACE, node.y + PORT_SPACE);
    rect(
        svg,
        x,
        y,
        measured.width,
        measured.height,
        "fmd-er-entity-bg",
    );
    rect(
        svg,
        x,
        y,
        measured.width,
        measured.header_height,
        "fmd-er-entity-header",
    );
    for (line, text) in measured.title.iter().enumerate() {
        svg.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" class=\"fmd-er-title\">{}</text>\n",
            SvgNum(x + measured.width / 2.0),
            SvgNum(y + 22.0 + line as f32 * LINE_HEIGHT),
            escape_svg_text(text)
        ));
    }
    let mut row_y = y + measured.header_height;
    for (index, (row, height)) in measured.rows.iter().zip(&measured.row_heights).enumerate() {
        if index % 2 == 1 {
            rect(
                svg,
                x,
                row_y,
                measured.width,
                *height,
                "fmd-er-entity-stripe",
            );
        }
        rule(svg, (x, row_y), (x + measured.width, row_y));
        let mut cell_x = x;
        for (lines, width) in row.iter().zip(measured.columns) {
            if width == 0.0 {
                continue;
            }
            for (line, text) in lines.iter().enumerate() {
                if !text.is_empty() {
                    svg.push_str(&format!(
                        "<text x=\"{}\" y=\"{}\" class=\"fmd-er-attribute\">{}</text>\n",
                        SvgNum(cell_x + CELL_PAD),
                        SvgNum(row_y + 20.0 + line as f32 * LINE_HEIGHT),
                        escape_svg_text(text)
                    ));
                }
            }
            cell_x += width;
        }
        row_y += height;
    }
    let mut cell_x = x;
    for width in measured.columns.into_iter().filter(|width| *width > 0.0) {
        if cell_x > x {
            rule(
                svg,
                (cell_x, y + measured.header_height),
                (cell_x, y + measured.height),
            );
        }
        cell_x += width;
    }
    svg.push_str(&format!(
        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" class=\"fmd-er-entity-border\" data-node-id=\"{}\" />\n",
        SvgNum(x),
        SvgNum(y),
        SvgNum(measured.width),
        SvgNum(measured.height),
        escape_svg_attr(id)
    ));
}

fn rect(svg: &mut String, x: f32, y: f32, width: f32, height: f32, class: &str) {
    svg.push_str(&format!(
        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" class=\"{class}\" />\n",
        SvgNum(x),
        SvgNum(y),
        SvgNum(width),
        SvgNum(height)
    ));
}

fn rule(svg: &mut String, start: (f32, f32), end: (f32, f32)) {
    svg.push_str(&format!(
        "<path d=\"M {} {} L {} {}\" class=\"fmd-er-cell-rule\" />\n",
        SvgNum(start.0),
        SvgNum(start.1),
        SvgNum(end.0),
        SvgNum(end.1)
    ));
}
