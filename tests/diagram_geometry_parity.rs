//! Canonical external Mermaid geometry parity and multi-output determinism
//! across flowchart groups, class diagrams, and entity-relationship diagrams.
//!
//! Shared `.mmd` fixtures and pinned canonical reference geometry (extracted
//! from `frankenmermaid` v0.7.0, rev `d174a9bb`: `fm-core`, `fm-parser`,
//! `fm-layout`) are consumed purely as static test data with zero parser or
//! third-party runtime dependencies.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::dep_invalidation::FlowSession;
use franken_markdown::diagrams::{
    DiagramErrorKind, DiagramProviderFailure, DiagramRenderer, render_diagram_checked,
    render_diagram_fallback,
};
use franken_markdown::display::{AccessibleReadingRole, DisplayItem};
use franken_markdown::flow_display::{FlowDisplayLimits, FlowLayoutOptions};
use franken_markdown::fonts::BundledFlowFonts;
use franken_markdown::pdf::verification_text_layer;
use franken_markdown::svg::{SvgOptions, render_svg_with_diagnostics};
use franken_markdown::{
    FontFamily, HtmlOptions, PdfOptions, RenderWarning, parse_markdown, render_epub,
    render_html_document, render_html_document_to_writer, render_pdf_with_diagnostics,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

const FIXTURE_DIR: &str = "tests/fixtures/diagram_geometry_parity";
const ER_PORT_SPACE: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Flowchart,
    Class,
    Er,
}

#[derive(Clone, Copy, Debug)]
struct NormBox {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl NormBox {
    fn cx(self) -> f32 {
        self.x + self.w / 2.0
    }

    fn cy(self) -> f32 {
        self.y + self.h / 2.0
    }

    fn contains(self, inner: Self, tol: f32) -> bool {
        self.x <= inner.x + tol
            && self.y <= inner.y + tol
            && self.x + self.w + tol >= inner.x + inner.w
            && self.y + self.h + tol >= inner.y + inner.h
    }

    fn overlaps(self, other: Self, tol: f32) -> bool {
        self.x + self.w > other.x + tol
            && other.x + other.w > self.x + tol
            && self.y + self.h > other.y + tol
            && other.y + other.h > self.y + tol
    }
}

#[derive(Clone, Copy, Debug)]
struct PixelBox {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl PixelBox {
    fn normalize(self, canvas_w: f32, canvas_h: f32) -> NormBox {
        NormBox {
            x: self.x / canvas_w,
            y: self.y / canvas_h,
            w: self.w / canvas_w,
            h: self.h / canvas_h,
        }
    }

    fn point_on_boundary(self, pt: (f32, f32), tol: f32) -> bool {
        let on_x_span = pt.0 >= self.x - tol && pt.0 <= self.x + self.w + tol;
        let on_y_span = pt.1 >= self.y - tol && pt.1 <= self.y + self.h + tol;
        let on_left_or_right =
            on_y_span && ((pt.0 - self.x).abs() <= tol || (pt.0 - (self.x + self.w)).abs() <= tol);
        let on_top_or_bottom =
            on_x_span && ((pt.1 - self.y).abs() <= tol || (pt.1 - (self.y + self.h)).abs() <= tol);
        on_left_or_right || on_top_or_bottom
    }
}

#[derive(Debug)]
struct CanonicalNode {
    id: String,
    label: String,
    bounds: NormBox,
    member_tokens: Vec<String>,
}

#[derive(Debug)]
struct CanonicalCluster {
    id: String,
    title: String,
    members: Vec<String>,
    bounds: NormBox,
}

#[derive(Debug)]
struct CanonicalEdge {
    authored_from: String,
    authored_to: String,
    label: String,
}

#[derive(Debug)]
struct CanonicalCase {
    name: String,
    family: Family,
    direction: String,
    nodes: Vec<CanonicalNode>,
    clusters: Vec<CanonicalCluster>,
    edges: Vec<CanonicalEdge>,
}

#[derive(Clone, Copy, Debug)]
struct PinnedMetrics {
    max_flowchart_primary_center_delta: f32,
    max_flowchart_cross_center_delta: f32,
    max_flowchart_cluster_center_delta: f32,
    max_class_center_delta: f32,
    max_er_primary_center_delta: f32,
    max_er_cross_center_delta: f32,
    min_multi_port_separation_px: f32,
    anchor_tol_px: f32,
    order_margin_norm: f32,
}

const PINNED_METRICS: PinnedMetrics = PinnedMetrics {
    max_flowchart_primary_center_delta: 0.08,
    max_flowchart_cross_center_delta: 0.15,
    max_flowchart_cluster_center_delta: 0.17,
    max_class_center_delta: 0.06,
    max_er_primary_center_delta: 0.07,
    max_er_cross_center_delta: 0.14,
    min_multi_port_separation_px: 12.0,
    anchor_tol_px: 0.2,
    order_margin_norm: 0.15,
};

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_DIR)
}

fn load_canonical_cases() -> Vec<CanonicalCase> {
    let manifest_path = fixture_root().join("canonical_reference.tsv");
    let raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let mut order = Vec::new();
    let mut cases: BTreeMap<String, CanonicalCase> = BTreeMap::new();

    for (line_no, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        match cols.first().copied() {
            Some("CASE") => {
                assert_eq!(cols.len(), 6, "bad CASE row at line {}", line_no + 1);
                let name = cols[1].to_owned();
                let family = match cols[2] {
                    "flowchart" => Family::Flowchart,
                    "class" => Family::Class,
                    "er" => Family::Er,
                    other => panic!("unknown family {other:?} at line {}", line_no + 1),
                };
                order.push(name.clone());
                cases.insert(
                    name.clone(),
                    CanonicalCase {
                        name,
                        family,
                        direction: cols[3].to_owned(),
                        nodes: Vec::new(),
                        clusters: Vec::new(),
                        edges: Vec::new(),
                    },
                );
            }
            Some("NODE") => {
                assert_eq!(cols.len(), 11, "bad NODE row at line {}", line_no + 1);
                let case = cases.get_mut(cols[1]).expect("CASE must precede NODE");
                let member_tokens = if cols[10].is_empty() {
                    Vec::new()
                } else {
                    cols[10].split('|').map(str::to_owned).collect()
                };
                case.nodes.push(CanonicalNode {
                    id: cols[2].to_owned(),
                    label: cols[3].to_owned(),
                    bounds: NormBox {
                        x: cols[6].parse().unwrap(),
                        y: cols[7].parse().unwrap(),
                        w: cols[8].parse().unwrap(),
                        h: cols[9].parse().unwrap(),
                    },
                    member_tokens,
                });
            }
            Some("CLUSTER") => {
                assert_eq!(cols.len(), 9, "bad CLUSTER row at line {}", line_no + 1);
                let case = cases.get_mut(cols[1]).expect("CASE must precede CLUSTER");
                let members = if cols[4].is_empty() {
                    Vec::new()
                } else {
                    cols[4].split(',').map(str::to_owned).collect()
                };
                case.clusters.push(CanonicalCluster {
                    id: cols[2].to_owned(),
                    title: cols[3].to_owned(),
                    members,
                    bounds: NormBox {
                        x: cols[5].parse().unwrap(),
                        y: cols[6].parse().unwrap(),
                        w: cols[7].parse().unwrap(),
                        h: cols[8].parse().unwrap(),
                    },
                });
            }
            Some("EDGE") => {
                assert_eq!(cols.len(), 11, "bad EDGE row at line {}", line_no + 1);
                let case = cases.get_mut(cols[1]).expect("CASE must precede EDGE");
                case.edges.push(CanonicalEdge {
                    authored_from: cols[4].to_owned(),
                    authored_to: cols[5].to_owned(),
                    label: cols[6].to_owned(),
                });
            }
            other => panic!("unexpected record {other:?} at line {}", line_no + 1),
        }
    }

    order
        .into_iter()
        .map(|name| cases.remove(&name).unwrap())
        .collect()
}

fn load_fixture_source(name: &str) -> String {
    let path = fixture_root().join(format!("{name}.mmd"));
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

fn unescape_xml(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#9;", "\t")
        .replace("&#10;", "\n")
        .replace("&#13;", "\r")
        .replace("&amp;", "&")
}

fn attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let (_, rest) = tag.split_once(&needle)?;
    let (val, _) = rest.split_once('"')?;
    Some(val)
}

fn attr_f32(tag: &str, key: &str) -> Result<f32, String> {
    let raw = attr(tag, key).ok_or_else(|| format!("missing attribute {key:?} in {tag}"))?;
    raw.parse::<f32>()
        .map_err(|err| format!("invalid float {key}={raw:?}: {err}"))
}

type Point = (f32, f32);

fn parse_path_endpoints(tag: &str) -> Result<(Point, Point), String> {
    if tag.starts_with("<line ") {
        return Ok((
            (attr_f32(tag, "x1")?, attr_f32(tag, "y1")?),
            (attr_f32(tag, "x2")?, attr_f32(tag, "y2")?),
        ));
    }
    let d = attr(tag, "d").ok_or_else(|| format!("missing path d in {tag}"))?;
    let nums: Vec<f32> = d
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter_map(|tok| tok.parse::<f32>().ok())
        .collect();
    if nums.len() < 4 || !nums.len().is_multiple_of(2) {
        return Err(format!("malformed path coordinates in {tag}"));
    }
    let first = (nums[0], nums[1]);
    let last = (nums[nums.len() - 2], nums[nums.len() - 1]);
    Ok((first, last))
}

fn parse_shape_box(tag: &str) -> Result<PixelBox, String> {
    if tag.starts_with("<rect ") {
        Ok(PixelBox {
            x: attr_f32(tag, "x")?,
            y: attr_f32(tag, "y")?,
            w: attr_f32(tag, "width")?,
            h: attr_f32(tag, "height")?,
        })
    } else if tag.starts_with("<circle ") {
        let cx = attr_f32(tag, "cx")?;
        let cy = attr_f32(tag, "cy")?;
        let r = attr_f32(tag, "r")?;
        Ok(PixelBox {
            x: cx - r,
            y: cy - r,
            w: r * 2.0,
            h: r * 2.0,
        })
    } else if tag.starts_with("<polygon ") {
        let pts = attr(tag, "points").ok_or_else(|| format!("missing points in {tag}"))?;
        let coords: Vec<f32> = pts
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<f32>().map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        if coords.len() < 4 || !coords.len().is_multiple_of(2) {
            return Err(format!("invalid polygon points in {tag}"));
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &[x, y] in coords.as_chunks::<2>().0 {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        Ok(PixelBox {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        })
    } else {
        Err(format!("unsupported shape tag: {tag}"))
    }
}

struct RenderedEdge {
    from: String,
    to: String,
    start: (f32, f32),
    end: (f32, f32),
}

struct RenderedScene {
    canvas_w: f32,
    canvas_h: f32,
    nodes: BTreeMap<String, PixelBox>,
    clusters: BTreeMap<String, PixelBox>,
    edges: Vec<RenderedEdge>,
    texts: Vec<String>,
}

fn parse_rendered_scene(svg: &str, family: Family) -> Result<RenderedScene, String> {
    let root = svg
        .lines()
        .next()
        .ok_or_else(|| "empty SVG output".to_owned())?;
    let canvas_w = attr_f32(root, "width")?;
    let canvas_h = attr_f32(root, "height")?;
    if !canvas_w.is_finite() || !canvas_h.is_finite() || canvas_w <= 0.0 || canvas_h <= 0.0 {
        return Err(format!("non-positive canvas {canvas_w}x{canvas_h}"));
    }

    let edge_class = match family {
        Family::Flowchart => "class=\"fmd-edge-path\"",
        Family::Class => "class=\"fmd-class-relation\"",
        Family::Er => "class=\"fmd-er-edge\"",
    };

    let mut nodes = BTreeMap::new();
    let mut clusters = BTreeMap::new();
    let mut edges = Vec::new();
    let mut texts = Vec::new();

    for line in svg.lines() {
        let trimmed = line.trim();
        if let Some(raw_id) = attr(trimmed, "data-subgraph-id") {
            let id = unescape_xml(raw_id);
            let bounds = parse_shape_box(trimmed)?;
            if clusters.insert(id.clone(), bounds).is_some() {
                return Err(format!("duplicate subgraph id {id:?}"));
            }
        } else if let Some(raw_id) = attr(trimmed, "data-node-id") {
            let id = unescape_xml(raw_id);
            let bounds = parse_shape_box(trimmed)?;
            if nodes.insert(id.clone(), bounds).is_some() {
                return Err(format!("duplicate node id {id:?}"));
            }
        } else if trimmed.contains(edge_class) {
            let from = unescape_xml(
                attr(trimmed, "data-edge-from")
                    .ok_or_else(|| format!("edge missing data-edge-from: {trimmed}"))?,
            );
            let to = unescape_xml(
                attr(trimmed, "data-edge-to")
                    .ok_or_else(|| format!("edge missing data-edge-to: {trimmed}"))?,
            );
            let (start, end) = parse_path_endpoints(trimmed)?;
            edges.push(RenderedEdge {
                from,
                to,
                start,
                end,
            });
        } else if trimmed.starts_with("<text ")
            && let Some((_, tail)) = trimmed.split_once('>')
            && let Some((body, _)) = tail.split_once("</text>")
        {
            texts.push(unescape_xml(body));
        }
    }

    Ok(RenderedScene {
        canvas_w,
        canvas_h,
        nodes,
        clusters,
        edges,
        texts,
    })
}

fn verify_scene_against_canonical(
    svg: &str,
    case: &CanonicalCase,
    metrics: &PinnedMetrics,
) -> Result<(), String> {
    let scene = parse_rendered_scene(svg, case.family)?;
    let horizontal = matches!(case.direction.as_str(), "LR" | "RL");

    // 1. Canonical node & cluster identity parity.
    let expected_node_ids: BTreeSet<&str> = case.nodes.iter().map(|n| n.id.as_str()).collect();
    let actual_node_ids: BTreeSet<&str> = scene.nodes.keys().map(String::as_str).collect();
    if actual_node_ids != expected_node_ids {
        return Err(format!(
            "{}: node identity mismatch: actual={actual_node_ids:?} expected={expected_node_ids:?}",
            case.name
        ));
    }

    let expected_cluster_ids: BTreeSet<&str> =
        case.clusters.iter().map(|c| c.id.as_str()).collect();
    let actual_cluster_ids: BTreeSet<&str> = scene.clusters.keys().map(String::as_str).collect();
    if actual_cluster_ids != expected_cluster_ids {
        return Err(format!(
            "{}: subgraph identity mismatch: actual={actual_cluster_ids:?} expected={expected_cluster_ids:?}",
            case.name
        ));
    }

    // 2. Canonical edge endpoint parity & boundary anchoring.
    let mut expected_edges: Vec<(&str, &str)> = case
        .edges
        .iter()
        .map(|e| (e.authored_from.as_str(), e.authored_to.as_str()))
        .collect();
    let mut actual_edges: Vec<(&str, &str)> = scene
        .edges
        .iter()
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();
    expected_edges.sort_unstable();
    actual_edges.sort_unstable();
    if actual_edges != expected_edges {
        return Err(format!(
            "{}: edge endpoint mismatch: actual={actual_edges:?} expected={expected_edges:?}",
            case.name
        ));
    }

    let er_axis = match case.direction.as_str() {
        "TB" | "TD" => (0.0_f32, 1.0_f32),
        "BT" => (0.0, -1.0),
        "LR" => (1.0, 0.0),
        "RL" => (-1.0, 0.0),
        other => return Err(format!("{}: unexpected direction {other:?}", case.name)),
    };

    let mut outgoing_ports: BTreeMap<&str, Vec<(f32, f32)>> = BTreeMap::new();
    let mut incoming_ports: BTreeMap<&str, Vec<(f32, f32)>> = BTreeMap::new();

    for edge in &scene.edges {
        let from_box = scene
            .nodes
            .get(&edge.from)
            .or_else(|| scene.clusters.get(&edge.from))
            .copied()
            .ok_or_else(|| format!("{}: unresolved edge source {:?}", case.name, edge.from))?;
        let to_box = scene
            .nodes
            .get(&edge.to)
            .or_else(|| scene.clusters.get(&edge.to))
            .copied()
            .ok_or_else(|| format!("{}: unresolved edge target {:?}", case.name, edge.to))?;

        let (start_contact, end_contact) = if case.family == Family::Er {
            (
                (
                    edge.start.0 - er_axis.0 * ER_PORT_SPACE,
                    edge.start.1 - er_axis.1 * ER_PORT_SPACE,
                ),
                (
                    edge.end.0 + er_axis.0 * ER_PORT_SPACE,
                    edge.end.1 + er_axis.1 * ER_PORT_SPACE,
                ),
            )
        } else {
            (edge.start, edge.end)
        };

        if !from_box.point_on_boundary(start_contact, metrics.anchor_tol_px) {
            return Err(format!(
                "{}: edge {}->{} start {start_contact:?} not anchored on source box {from_box:?}",
                case.name, edge.from, edge.to
            ));
        }
        if !to_box.point_on_boundary(end_contact, metrics.anchor_tol_px) {
            return Err(format!(
                "{}: edge {}->{} end {end_contact:?} not anchored on target box {to_box:?}",
                case.name, edge.from, edge.to
            ));
        }
        outgoing_ports
            .entry(edge.from.as_str())
            .or_default()
            .push(start_contact);
        incoming_ports
            .entry(edge.to.as_str())
            .or_default()
            .push(end_contact);
    }

    // Multi-edge shared-face port separation for class and ER diagrams.
    if matches!(case.family, Family::Class | Family::Er) {
        for (side, groups) in [("outgoing", &outgoing_ports), ("incoming", &incoming_ports)] {
            for (&node_id, ports) in groups {
                for (i, &a) in ports.iter().enumerate() {
                    for &b in &ports[i + 1..] {
                        let dist = (a.0 - b.0).hypot(a.1 - b.1);
                        if dist < metrics.min_multi_port_separation_px {
                            return Err(format!(
                                "{}: port separation violation on {side} face of {node_id}: {a:?} vs {b:?} (dist={dist:.2} < {})",
                                case.name, metrics.min_multi_port_separation_px
                            ));
                        }
                    }
                }
            }
        }
    }

    // 3. Labels: node display labels, cluster titles, members/attributes, edge labels.
    let joined_text = scene.texts.join("\n");
    for node in &case.nodes {
        if !scene.texts.iter().any(|t| t == &node.label) {
            return Err(format!(
                "{}: missing label {:?} for node {} in {:?}",
                case.name, node.label, node.id, scene.texts
            ));
        }
        for token in &node.member_tokens {
            if !joined_text.contains(token.as_str()) {
                return Err(format!(
                    "{}: missing member/attribute label {:?} for node {}",
                    case.name, token, node.id
                ));
            }
        }
    }
    for cluster in &case.clusters {
        if !scene.texts.iter().any(|t| t == &cluster.title) {
            return Err(format!(
                "{}: missing cluster title {:?} for {}",
                case.name, cluster.title, cluster.id
            ));
        }
    }
    for edge in &case.edges {
        if !edge.label.is_empty() && !scene.texts.iter().any(|t| t == &edge.label) {
            return Err(format!(
                "{}: missing edge label {:?} for {}->{}",
                case.name, edge.label, edge.authored_from, edge.authored_to
            ));
        }
    }

    // 4. Normalized bounds: canvas fit, zero overlap, containment, ordering, pinned centroid tolerances.
    let norm_nodes: BTreeMap<&str, NormBox> = scene
        .nodes
        .iter()
        .map(|(id, b)| (id.as_str(), b.normalize(scene.canvas_w, scene.canvas_h)))
        .collect();
    let norm_clusters: BTreeMap<&str, NormBox> = scene
        .clusters
        .iter()
        .map(|(id, b)| (id.as_str(), b.normalize(scene.canvas_w, scene.canvas_h)))
        .collect();

    let unit_canvas = NormBox {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
    for (&id, &nb) in &norm_nodes {
        if !unit_canvas.contains(nb, 1e-3) || nb.w <= 0.03 || nb.h <= 0.02 {
            return Err(format!(
                "{}: node {id} has out-of-range normalized bounds {nb:?}",
                case.name
            ));
        }
    }
    let node_vec: Vec<(&str, NormBox)> = norm_nodes.iter().map(|(&k, &v)| (k, v)).collect();
    for (i, &(a_id, a_box)) in node_vec.iter().enumerate() {
        for &(b_id, b_box) in &node_vec[i + 1..] {
            if a_box.overlaps(b_box, 1e-4) {
                return Err(format!(
                    "{}: normalized node overlap between {a_id} and {b_id}",
                    case.name
                ));
            }
        }
    }

    // Cluster containment, exclusion, and sibling non-overlap.
    let cluster_members: BTreeMap<&str, BTreeSet<&str>> = case
        .clusters
        .iter()
        .map(|c| {
            (
                c.id.as_str(),
                c.members
                    .iter()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>(),
            )
        })
        .collect();
    for cluster in &case.clusters {
        let cb = norm_clusters[cluster.id.as_str()];
        if !unit_canvas.contains(cb, 1e-3) {
            return Err(format!(
                "{}: cluster {} outside normalized canvas {cb:?}",
                case.name, cluster.id
            ));
        }
        let members = &cluster_members[cluster.id.as_str()];
        for (&node_id, &nb) in &norm_nodes {
            if members.contains(node_id) {
                if !cb.contains(nb, 1e-3) {
                    return Err(format!(
                        "{}: containment violation: member node {node_id} ({nb:?}) outside cluster {} ({cb:?})",
                        case.name, cluster.id
                    ));
                }
            } else if cb.overlaps(nb, 1e-3) {
                return Err(format!(
                    "{}: exclusion violation: non-member node {node_id} ({nb:?}) overlaps cluster {} ({cb:?})",
                    case.name, cluster.id
                ));
            }
        }
    }
    for (i, a) in case.clusters.iter().enumerate() {
        let a_box = norm_clusters[a.id.as_str()];
        let a_mem = &cluster_members[a.id.as_str()];
        for b in &case.clusters[i + 1..] {
            let b_box = norm_clusters[b.id.as_str()];
            let b_mem = &cluster_members[b.id.as_str()];
            if a_mem.is_superset(b_mem) {
                if !a_box.contains(b_box, 1e-3) {
                    return Err(format!(
                        "{}: nested cluster containment violation: {} outside {}",
                        case.name, b.id, a.id
                    ));
                }
            } else if b_mem.is_superset(a_mem) {
                if !b_box.contains(a_box, 1e-3) {
                    return Err(format!(
                        "{}: nested cluster containment violation: {} outside {}",
                        case.name, a.id, b.id
                    ));
                }
            } else if a_box.overlaps(b_box, 1e-3) {
                return Err(format!(
                    "{}: sibling clusters {} and {} overlap",
                    case.name, a.id, b.id
                ));
            }
        }
    }

    // Relative ordering parity along both axes wherever canonical centroids are separated.
    for (i, a) in case.nodes.iter().enumerate() {
        let ma = norm_nodes[a.id.as_str()];
        for b in &case.nodes[i + 1..] {
            let mb = norm_nodes[b.id.as_str()];
            if a.bounds.cx() + metrics.order_margin_norm < b.bounds.cx() && ma.cx() >= mb.cx() {
                return Err(format!(
                    "{}: horizontal ordering violation: {} (cx={:.3}) must precede {} (cx={:.3}) as in canonical ({:.3} < {:.3})",
                    case.name,
                    a.id,
                    ma.cx(),
                    b.id,
                    mb.cx(),
                    a.bounds.cx(),
                    b.bounds.cx()
                ));
            }
            if b.bounds.cx() + metrics.order_margin_norm < a.bounds.cx() && mb.cx() >= ma.cx() {
                return Err(format!(
                    "{}: horizontal ordering violation: {} (cx={:.3}) must precede {} (cx={:.3}) as in canonical ({:.3} < {:.3})",
                    case.name,
                    b.id,
                    mb.cx(),
                    a.id,
                    ma.cx(),
                    b.bounds.cx(),
                    a.bounds.cx()
                ));
            }
            if a.bounds.cy() + metrics.order_margin_norm < b.bounds.cy() && ma.cy() >= mb.cy() {
                return Err(format!(
                    "{}: vertical ordering violation: {} (cy={:.3}) must precede {} (cy={:.3}) as in canonical ({:.3} < {:.3})",
                    case.name,
                    a.id,
                    ma.cy(),
                    b.id,
                    mb.cy(),
                    a.bounds.cy(),
                    b.bounds.cy()
                ));
            }
            if b.bounds.cy() + metrics.order_margin_norm < a.bounds.cy() && mb.cy() >= ma.cy() {
                return Err(format!(
                    "{}: vertical ordering violation: {} (cy={:.3}) must precede {} (cy={:.3}) as in canonical ({:.3} < {:.3})",
                    case.name,
                    b.id,
                    mb.cy(),
                    a.id,
                    ma.cy(),
                    b.bounds.cy(),
                    a.bounds.cy()
                ));
            }
        }
    }

    // Pinned normalized centroid bounds against canonical reference.
    let (max_dx, max_dy) = match (case.family, horizontal) {
        (Family::Flowchart, true) => (
            metrics.max_flowchart_primary_center_delta,
            metrics.max_flowchart_cross_center_delta,
        ),
        (Family::Flowchart, false) => (
            metrics.max_flowchart_cross_center_delta,
            metrics.max_flowchart_primary_center_delta,
        ),
        (Family::Class, _) => (
            metrics.max_class_center_delta,
            metrics.max_class_center_delta,
        ),
        (Family::Er, true) => (
            metrics.max_er_primary_center_delta,
            metrics.max_er_cross_center_delta,
        ),
        (Family::Er, false) => (
            metrics.max_er_cross_center_delta,
            metrics.max_er_primary_center_delta,
        ),
    };
    for node in &case.nodes {
        let nb = norm_nodes[node.id.as_str()];
        let dx = (nb.cx() - node.bounds.cx()).abs();
        let dy = (nb.cy() - node.bounds.cy()).abs();
        if dx > max_dx || dy > max_dy {
            return Err(format!(
                "{}: normalized centroid divergence for {}: actual=({:.3},{:.3}) canonical=({:.3},{:.3}) delta=({dx:.3},{dy:.3}) limit=({max_dx:.3},{max_dy:.3})",
                case.name,
                node.id,
                nb.cx(),
                nb.cy(),
                node.bounds.cx(),
                node.bounds.cy()
            ));
        }
    }
    for cluster in &case.clusters {
        let cb = norm_clusters[cluster.id.as_str()];
        let dx = (cb.cx() - cluster.bounds.cx()).abs();
        let dy = (cb.cy() - cluster.bounds.cy()).abs();
        if dx > metrics.max_flowchart_cluster_center_delta
            || dy > metrics.max_flowchart_cluster_center_delta
        {
            return Err(format!(
                "{}: normalized cluster centroid divergence for {}: actual=({:.3},{:.3}) canonical=({:.3},{:.3}) delta=({dx:.3},{dy:.3}) limit={:.3}",
                case.name,
                cluster.id,
                cb.cx(),
                cb.cy(),
                cluster.bounds.cx(),
                cluster.bounds.cy(),
                metrics.max_flowchart_cluster_center_delta
            ));
        }
    }

    Ok(())
}

#[test]
fn canonical_geometry_parity_across_flowchart_groups_class_and_er() {
    let cases = load_canonical_cases();
    assert_eq!(cases.len(), 14);
    let mut counts = (0usize, 0usize, 0usize);
    for case in &cases {
        match case.family {
            Family::Flowchart => counts.0 += 1,
            Family::Class => counts.1 += 1,
            Family::Er => counts.2 += 1,
        }
        let source = load_fixture_source(&case.name);
        let output = render_diagram_checked(&source, "mermaid")
            .unwrap_or_else(|err| panic!("fixture {} failed to compile: {err}", case.name));
        assert_eq!(output.renderer, DiagramRenderer::InTree);
        assert_eq!(output.fallback, None);
        verify_scene_against_canonical(&output.svg, case, &PINNED_METRICS)
            .unwrap_or_else(|err| panic!("canonical geometry parity failed: {err}"));
    }
    assert_eq!(counts, (4, 6, 4));
}

#[test]
fn negative_controls_catch_identity_edge_label_bounds_containment_and_port_defects() {
    let cases: BTreeMap<String, CanonicalCase> = load_canonical_cases()
        .into_iter()
        .map(|c| (c.name.clone(), c))
        .collect();

    // 1. Node identity defect.
    let flow_sub = &cases["flowchart_subgraph"];
    let svg = render_diagram_checked(&load_fixture_source("flowchart_subgraph"), "mermaid")
        .unwrap()
        .svg;
    let bad_id = svg.replacen("data-node-id=\"A\"", "data-node-id=\"Z\"", 1);
    let err = verify_scene_against_canonical(&bad_id, flow_sub, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("node identity mismatch"), "{err}");

    // 2. Swapped edge endpoint defect.
    let bad_edge = svg.replacen(
        "data-edge-from=\"B\" data-edge-to=\"C\"",
        "data-edge-from=\"C\" data-edge-to=\"B\"",
        1,
    );
    let err = verify_scene_against_canonical(&bad_edge, flow_sub, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("edge endpoint mismatch"), "{err}");

    // 3. Corrupted edge label defect.
    let nested = &cases["flowchart_nested_groups_lr"];
    let nested_svg = render_diagram_checked(
        &load_fixture_source("flowchart_nested_groups_lr"),
        "mermaid",
    )
    .unwrap()
    .svg;
    let bad_label = nested_svg.replacen(">request</text>", ">wrong_label</text>", 1);
    let err = verify_scene_against_canonical(&bad_label, nested, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("missing edge label"), "{err}");

    // 4. Containment violation: shrink the Data subgraph box so member Cache sticks outside it
    // while keeping node/edge anchoring intact.
    let bad_contain = nested_svg.replacen(
        "width=\"267.5\" height=\"112.0\" rx=\"6\" class=\"fmd-subgraph-box\" data-subgraph-id=\"Data\"",
        "width=\"80.0\" height=\"112.0\" rx=\"6\" class=\"fmd-subgraph-box\" data-subgraph-id=\"Data\"",
        1,
    );
    assert_ne!(bad_contain, nested_svg);
    let err = verify_scene_against_canonical(&bad_contain, nested, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("containment violation"), "{err}");

    // 5. Vertical ordering violation: invert Animal and Dog while keeping edges anchored.
    let class_basic = &cases["class_basic"];
    let class_svg = render_diagram_checked(&load_fixture_source("class_basic"), "mermaid")
        .unwrap()
        .svg;
    let bad_order = class_svg
        .replacen(
            "<rect x=\"24.0\" y=\"24.0\" width=\"150.0\" height=\"76.0\" class=\"fmd-class-node\" data-node-id=\"Animal\"/>",
            "<rect x=\"24.0\" y=\"156.0\" width=\"150.0\" height=\"76.0\" class=\"fmd-class-node\" data-node-id=\"Animal\"/>",
            1,
        )
        .replacen(
            "<rect x=\"24.0\" y=\"156.0\" width=\"150.0\" height=\"76.0\" class=\"fmd-class-node\" data-node-id=\"Dog\"/>",
            "<rect x=\"24.0\" y=\"24.0\" width=\"150.0\" height=\"76.0\" class=\"fmd-class-node\" data-node-id=\"Dog\"/>",
            1,
        )
        .replacen(
            "M 99.0 100.0 L 99.0 128.0 L 99.0 128.0 L 99.0 156.0 ",
            "M 99.0 156.0 L 99.0 128.0 L 99.0 128.0 L 99.0 100.0 ",
            1,
        );
    assert_ne!(bad_order, class_svg);
    let err = verify_scene_against_canonical(&bad_order, class_basic, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("vertical ordering violation"), "{err}");

    // 6. Normalized centroid divergence without inverting ordering or breaking anchoring.
    let bad_centroid = class_svg
        .replacen(
            "<rect x=\"24.0\" y=\"156.0\" width=\"150.0\" height=\"76.0\" class=\"fmd-class-node\" data-node-id=\"Dog\"/>",
            "<rect x=\"44.0\" y=\"156.0\" width=\"150.0\" height=\"76.0\" class=\"fmd-class-node\" data-node-id=\"Dog\"/>",
            1,
        )
        .replacen(
            "M 99.0 100.0 L 99.0 128.0 L 99.0 128.0 L 99.0 156.0 ",
            "M 99.0 100.0 L 99.0 128.0 L 119.0 128.0 L 119.0 156.0 ",
            1,
        );
    assert_ne!(bad_centroid, class_svg);
    let err =
        verify_scene_against_canonical(&bad_centroid, class_basic, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("normalized centroid divergence"), "{err}");

    // 7. Multi-edge port-separation violation in ER diagram.
    let er_rel = &cases["er_relationships"];
    let er_svg = render_diagram_checked(&load_fixture_source("er_relationships"), "mermaid")
        .unwrap()
        .svg;
    let bad_ports = er_svg.replacen(
        "L 194.0 416.0 L 194.0 428.0\" class=\"fmd-er-edge\" data-edge-from=\"PRODUCT\" data-edge-to=\"LINE-ITEM\"",
        "L 170.0 416.0 L 170.0 428.0\" class=\"fmd-er-edge\" data-edge-from=\"PRODUCT\" data-edge-to=\"LINE-ITEM\"",
        1,
    );
    assert_ne!(bad_ports, er_svg);
    let err = verify_scene_against_canonical(&bad_ports, er_rel, &PINNED_METRICS).unwrap_err();
    assert!(err.contains("port separation violation"), "{err}");
}

#[test]
fn shared_fixtures_render_deterministically_across_html_streaming_pdf_svg_epub_and_flow() {
    let cases = load_canonical_cases();
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    let html_opts = HtmlOptions::default();
    let pdf_opts = PdfOptions::default();
    let svg_opts = SvgOptions::default();

    for case in &cases {
        let source = load_fixture_source(&case.name);
        let markdown = format!("# {}\n\n```mermaid\n{source}```\n", case.name);
        let doc = parse_markdown(&markdown);

        // HTML & streaming HTML determinism.
        let html_a = render_html_document(&doc, &html_opts).unwrap();
        let html_b = render_html_document(&doc, &html_opts).unwrap();
        assert_eq!(html_a, html_b, "{}: non-deterministic HTML", case.name);
        assert!(
            html_a.contains("class=\"fmd-diagram-wrapper\""),
            "{}",
            case.name
        );
        assert!(
            !html_a.contains("Diagram retained as source:"),
            "{}",
            case.name
        );
        assert!(!html_a.contains("language-mermaid"), "{}", case.name);
        let mut streamed = Vec::new();
        render_html_document_to_writer(&doc, &html_opts, &mut streamed).unwrap();
        assert_eq!(
            streamed,
            html_a.as_bytes(),
            "{}: streaming HTML diverged",
            case.name
        );

        // PDF determinism + clean diagnostics + tagged Figure.
        let pdf_a = render_pdf_with_diagnostics(&markdown, &pdf_opts).unwrap();
        let pdf_b = render_pdf_with_diagnostics(&markdown, &pdf_opts).unwrap();
        assert_eq!(
            pdf_a.bytes, pdf_b.bytes,
            "{}: non-deterministic PDF",
            case.name
        );
        assert!(
            !pdf_a
                .warnings
                .iter()
                .any(|w| matches!(w, RenderWarning::DiagramFallback { .. })),
            "{}: unexpected PDF diagram fallback warning: {:?}",
            case.name,
            pdf_a.warnings
        );
        let raw_pdf = String::from_utf8_lossy(&pdf_a.bytes);
        assert_eq!(raw_pdf.matches("/S /Figure").count(), 1, "{}", case.name);
        let layer = verification_text_layer(&doc, &pdf_opts).unwrap();
        let runs: Vec<_> = layer.pages.iter().flat_map(|p| &p.runs).collect();
        assert!(
            runs.iter().any(|r| r.kind == "image"),
            "{}: PDF verification layer missing diagram figure",
            case.name
        );

        // SVG poster determinism + clean diagnostics.
        let (poster_a, _, warnings_a) = render_svg_with_diagnostics(&doc, &svg_opts);
        let (poster_b, _, warnings_b) = render_svg_with_diagnostics(&doc, &svg_opts);
        assert_eq!(
            poster_a, poster_b,
            "{}: non-deterministic SVG poster",
            case.name
        );
        assert!(warnings_a.is_empty(), "{}: {warnings_a:?}", case.name);
        assert!(warnings_b.is_empty(), "{}: {warnings_b:?}", case.name);
        let poster_str = String::from_utf8(poster_a).unwrap();
        assert!(
            poster_str.contains("data:image/svg+xml;base64,"),
            "{}: SVG poster missing embedded diagram",
            case.name
        );

        // EPUB determinism.
        let epub_a = render_epub(&doc, &html_opts).unwrap();
        let epub_b = render_epub(&doc, &html_opts).unwrap();
        assert_eq!(epub_a, epub_b, "{}: non-deterministic EPUB", case.name);
        assert!(
            epub_a.starts_with(b"PK\x03\x04"),
            "{}: invalid EPUB zip",
            case.name
        );

        // Flow display list determinism + native vector paths + exact source transcript.
        let make_flow = || {
            FlowSession::new(
                &markdown,
                8,
                FlowDisplayLimits::default(),
                FlowLayoutOptions::default(),
                |text, size, role, style| fonts.shape(text, size, role, style),
            )
            .unwrap()
        };
        let flow_a = make_flow();
        let flow_b = make_flow();
        assert_eq!(
            flow_a.display().items(),
            flow_b.display().items(),
            "{}: non-deterministic Flow display items",
            case.name
        );
        assert!(
            flow_a
                .display()
                .items()
                .iter()
                .any(|item| matches!(item, DisplayItem::Path(_))),
            "{}: Flow fell back to text-only code instead of vector diagram paths",
            case.name
        );
        let diagrams: Vec<_> = flow_a
            .display()
            .reading_order()
            .iter()
            .filter(|node| node.role == AccessibleReadingRole::Diagram)
            .collect();
        assert_eq!(diagrams.len(), 1, "{}", case.name);
        assert_eq!(
            diagrams[0].text, source,
            "{}: Flow source transcript drift",
            case.name
        );
    }
}

#[test]
fn shared_fixtures_preserve_distinct_fallback_and_fail_closed_refusal_routes() {
    for case in &load_canonical_cases() {
        let source = load_fixture_source(&case.name);
        let direct = render_diagram_checked(&source, "mermaid").unwrap();
        assert_eq!(direct.renderer, DiagramRenderer::InTree);
        assert_eq!(direct.fallback, None);

        // Missing-provider and unsupported-syntax routes are explicitly permitted and distinct.
        let unavail =
            render_diagram_fallback(&source, "mermaid", DiagramProviderFailure::Unavailable)
                .unwrap();
        let unsup =
            render_diagram_fallback(&source, "mermaid", DiagramProviderFailure::Unsupported)
                .unwrap();
        assert_eq!(unavail.svg, direct.svg);
        assert_eq!(unsup.svg, direct.svg);
        assert_eq!(unavail.renderer, DiagramRenderer::InTree);
        assert_eq!(unsup.renderer, DiagramRenderer::InTree);
        assert_eq!(unavail.fallback, Some(DiagramProviderFailure::Unavailable));
        assert_eq!(unsup.fallback, Some(DiagramProviderFailure::Unsupported));

        // Malformed, unauthorized, and budget refusals NEVER fall back even on valid fixtures.
        for (failure, expected) in [
            (
                DiagramProviderFailure::Malformed,
                DiagramErrorKind::Malformed,
            ),
            (
                DiagramProviderFailure::Unauthorized,
                DiagramErrorKind::Unauthorized,
            ),
            (
                DiagramProviderFailure::BudgetExceeded,
                DiagramErrorKind::BudgetExceeded,
            ),
        ] {
            let err = render_diagram_fallback(&source, "mermaid", failure).unwrap_err();
            assert_eq!(err.kind, expected, "{}: {failure:?}", case.name);
        }
    }

    // Distinct in-tree classifications on mutated shared-family inputs.
    let huge = format!("flowchart TB\n{}", "A-->B\n".repeat(1025));
    for (source, expected) in [
        (
            "flowchart TB\nsubgraph G\nA-->B\n",
            DiagramErrorKind::Malformed,
        ),
        (
            "%%{init: {\"theme\": \"dark\"}}%%\nflowchart TB\nA-->B",
            DiagramErrorKind::Unsupported,
        ),
        (
            "classDiagram\nnamespace Core {\nclass Animal\n}",
            DiagramErrorKind::Unsupported,
        ),
        ("classDiagram\nAnimal <|--", DiagramErrorKind::Malformed),
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nstyle CUSTOMER fill:red",
            DiagramErrorKind::Unsupported,
        ),
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER",
            DiagramErrorKind::Malformed,
        ),
        (huge.as_str(), DiagramErrorKind::BudgetExceeded),
    ] {
        let err = render_diagram_checked(source, "mermaid").unwrap_err();
        assert_eq!(err.kind, expected, "{source:?} -> {err}");
    }
}
