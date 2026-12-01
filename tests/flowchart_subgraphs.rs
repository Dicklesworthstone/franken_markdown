//! Compound group ownership, geometry and complete-source admission.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::render_diagram_svg;
use std::collections::BTreeMap;

fn attribute<'a>(tag: &'a str, name: &str) -> &'a str {
    tag.split_once(&format!("{name}=\""))
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0
}

fn number(tag: &str, name: &str) -> f32 {
    attribute(tag, name).parse().unwrap()
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Bounds {
    fn rect(tag: &str) -> Self {
        Self {
            x: number(tag, "x"),
            y: number(tag, "y"),
            width: number(tag, "width"),
            height: number(tag, "height"),
        }
    }

    fn contains(self, other: Self) -> bool {
        self.x <= other.x + 0.11
            && self.y <= other.y + 0.11
            && self.x + self.width + 0.11 >= other.x + other.width
            && self.y + self.height + 0.11 >= other.y + other.height
    }

    fn overlaps(self, other: Self) -> bool {
        self.x + self.width > other.x + 0.11
            && other.x + other.width > self.x + 0.11
            && self.y + self.height > other.y + 0.11
            && other.y + other.height > self.y + 0.11
    }

    fn segment_inside(self, a: (f32, f32), b: (f32, f32)) -> bool {
        let (min_x, max_x) = (a.0.min(b.0), a.0.max(b.0));
        let (min_y, max_y) = (a.1.min(b.1), a.1.max(b.1));
        if (a.0 - b.0).abs() < 0.11 {
            a.0 > self.x + 0.11
                && a.0 < self.x + self.width - 0.11
                && max_y > self.y + 0.11
                && min_y < self.y + self.height - 0.11
        } else {
            a.1 > self.y + 0.11
                && a.1 < self.y + self.height - 0.11
                && max_x > self.x + 0.11
                && min_x < self.x + self.width - 0.11
        }
    }
}

fn scope<'a>(svg: &'a str, kind: &str, id: &str) -> &'a str {
    svg.lines()
        .find(|line| line.contains(&format!("data-{kind}-id=\"{id}\"")))
        .unwrap()
}

fn group(svg: &str, id: &str) -> Bounds {
    Bounds::rect(scope(svg, "subgraph", id).lines().next().unwrap())
}

fn node(svg: &str, id: &str) -> Bounds {
    let shape = scope(svg, "node", id).lines().next().unwrap();
    if shape.starts_with("<rect ") {
        Bounds::rect(shape)
    } else if shape.starts_with("<circle ") {
        let radius = number(shape, "r");
        Bounds {
            x: number(shape, "cx") - radius,
            y: number(shape, "cy") - radius,
            width: radius * 2.0,
            height: radius * 2.0,
        }
    } else {
        let coordinates: Vec<f32> = attribute(shape, "points")
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().unwrap())
            .collect();
        let xs: Vec<_> = coordinates.iter().step_by(2).copied().collect();
        let ys: Vec<_> = coordinates.iter().skip(1).step_by(2).copied().collect();
        let x = xs.iter().copied().fold(f32::INFINITY, f32::min);
        let y = ys.iter().copied().fold(f32::INFINITY, f32::min);
        Bounds {
            x,
            y,
            width: xs.into_iter().fold(f32::NEG_INFINITY, f32::max) - x,
            height: ys.into_iter().fold(f32::NEG_INFINITY, f32::max) - y,
        }
    }
}

fn paths(svg: &str) -> Vec<Vec<(f32, f32)>> {
    svg.lines()
        .filter(|line| line.contains("class=\"fmd-edge-path\""))
        .map(|line| {
            let words: Vec<_> = attribute(line, "d").split_whitespace().collect();
            words
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[cmd, x, y]| {
                    assert!(matches!(cmd, "M" | "L"));
                    (x.parse().unwrap(), y.parse().unwrap())
                })
                .collect()
        })
        .collect()
}

fn descendant(owner: &str, group: &str, parents: &BTreeMap<&str, &str>) -> bool {
    let mut current = owner;
    loop {
        if current == group {
            return true;
        }
        let Some(parent) = parents.get(current) else {
            return false;
        };
        current = parent;
    }
}

fn directed_port(bounds: Bounds, direction: &str, outgoing: bool) -> (f32, f32) {
    let end = matches!(direction, "TD" | "TB" | "LR") == outgoing;
    if matches!(direction, "LR" | "RL") {
        (
            bounds.x + if end { bounds.width } else { 0.0 },
            bounds.y + bounds.height / 2.0,
        )
    } else {
        (
            bounds.x + bounds.width / 2.0,
            bounds.y + if end { bounds.height } else { 0.0 },
        )
    }
}

/// Inspect the emitted scene, including every routing segment, instead of
/// deriving expected positions from the layer implementation.
fn assert_directed_scene(
    svg: &str,
    edges: &[(&str, &str, &str)],
    owners: &BTreeMap<&str, &str>,
    parents: &BTreeMap<&str, &str>,
    groups: &[&str],
) {
    let root = svg.lines().next().unwrap();
    let canvas = Bounds {
        x: 0.0,
        y: 0.0,
        width: number(root, "width"),
        height: number(root, "height"),
    };
    let nodes: BTreeMap<_, _> = owners.keys().map(|&id| (id, node(svg, id))).collect();
    let groups: BTreeMap<_, _> = groups.iter().map(|&id| (id, group(svg, id))).collect();
    let endpoint_bounds = |id| *nodes.get(id).or_else(|| groups.get(id)).unwrap();
    let endpoint_owner = |id| {
        owners
            .get(id)
            .or_else(|| parents.get(id))
            .copied()
            .unwrap_or("")
    };
    for (&id, &bounds) in &nodes {
        assert!(canvas.contains(bounds), "node {id} outside canvas");
        for (&other, &other_bounds) in &nodes {
            if id != other {
                assert!(!bounds.overlaps(other_bounds), "{id} overlaps {other}");
            }
        }
        for (&group, &group_bounds) in &groups {
            if descendant(owners[id], group, parents) {
                assert!(group_bounds.contains(bounds), "{id} outside {group}");
                assert!(
                    bounds.y >= group_bounds.y + 32.0,
                    "{id} covers {group} title"
                );
            } else {
                assert!(
                    !group_bounds.overlaps(bounds),
                    "{id} enters foreign {group}"
                );
            }
        }
    }
    for (&id, &bounds) in &groups {
        assert!(canvas.contains(bounds), "group {id} outside canvas");
        if let Some(parent) = parents.get(id) {
            assert!(groups[parent].contains(bounds));
            assert!(bounds.y >= groups[parent].y + 32.0);
        }
        for (&other, &other_bounds) in &groups {
            if !descendant(id, other, parents) && !descendant(other, id, parents) {
                assert!(
                    !bounds.overlaps(other_bounds),
                    "groups {id}/{other} overlap"
                );
            }
        }
    }
    let routes = paths(svg);
    assert_eq!(routes.len(), edges.len());
    for (route, &(from, to, direction)) in routes.iter().zip(edges) {
        for (actual, expected) in [
            (
                route[0],
                directed_port(endpoint_bounds(from), direction, true),
            ),
            (
                *route.last().unwrap(),
                directed_port(endpoint_bounds(to), direction, false),
            ),
        ] {
            assert!(
                (actual.0 - expected.0).abs() < 0.11 && (actual.1 - expected.1).abs() < 0.11,
                "{from}->{to} has wrong {direction} port: {actual:?} != {expected:?}"
            );
        }
        for &(x, y) in route {
            assert!(x.is_finite() && y.is_finite());
            assert!(x >= 0.0 && y >= 0.0 && x <= canvas.width && y <= canvas.height);
        }
        for segment in route.windows(2) {
            assert!(
                (segment[0].0 - segment[1].0).abs() < 0.11
                    || (segment[0].1 - segment[1].1).abs() < 0.11,
                "diagonal connector at a changed container axis: {segment:?}"
            );
            for (&id, &bounds) in &nodes {
                assert!(
                    !bounds.segment_inside(segment[0], segment[1]),
                    "{from}->{to} crosses node {id}: {segment:?}"
                );
            }
            for (&id, &bounds) in &groups {
                if !descendant(endpoint_owner(from), id, parents)
                    && !descendant(endpoint_owner(to), id, parents)
                {
                    assert!(
                        !bounds.segment_inside(segment[0], segment[1]),
                        "{from}->{to} crosses foreign group {id}: {segment:?}"
                    );
                }
            }
        }
    }
    for caption in svg
        .lines()
        .filter(|line| line.contains("class=\"fmd-edge-label-bg\""))
    {
        let bounds = Bounds::rect(caption);
        assert!(canvas.contains(bounds));
        assert!(nodes.values().all(|node| !node.overlaps(bounds)));
    }
}

#[test]
fn group_endpoint_edges_preserve_independent_directions_and_complete_boundary_ports() {
    let owners = BTreeMap::from([
        ("A", "Left"),
        ("B", "Left"),
        ("C", "Right"),
        ("D", "Right"),
        ("Start", ""),
        ("Finish", ""),
    ]);
    let parents = BTreeMap::from([("Left", "Outer"), ("Right", "Outer")]);
    for outer in ["TD", "BT", "LR", "RL"] {
        for local in ["TD", "BT", "LR", "RL"] {
            for left in ["TD", "BT", "LR", "RL"] {
                for right in ["TD", "BT", "LR", "RL"] {
                    let code = format!(
                        "flowchart {outer}\nsubgraph Outer[Services]\ndirection {local}\n\
                         subgraph Left[First subsystem]\ndirection {left}\nA --> B\nend\n\
                         subgraph Right[Second subsystem]\ndirection {right}\nC --> D\nend\n\
                         Left --> Right\nLeft -. parallel .-> Right\nLeft -->|retry| Left\nend\n\
                         Start --> Outer --> Finish\nOuter ==>|restart| Outer\n"
                    );
                    let svg = render_diagram_svg(&code, "mermaid").unwrap();
                    assert_eq!(svg, render_diagram_svg(&code, "mermaid").unwrap());
                    assert_directed_scene(
                        &svg,
                        &[
                            ("A", "B", left),
                            ("C", "D", right),
                            ("Left", "Right", local),
                            ("Left", "Right", local),
                            ("Left", "Left", local),
                            ("Start", "Outer", outer),
                            ("Outer", "Finish", outer),
                            ("Outer", "Outer", outer),
                        ],
                        &owners,
                        &parents,
                        &["Outer", "Left", "Right"],
                    );
                    assert_eq!(svg.matches("data-node-id=").count(), owners.len());
                    for id in ["Outer", "Left", "Right"] {
                        assert!(!svg.contains(&format!("data-node-id=\"{id}\"")));
                    }
                    // These captions belong outside the two endpoint boxes,
                    // including their title bands and all descendant content.
                    for line in svg
                        .lines()
                        .filter(|line| line.contains("class=\"fmd-edge-label-bg\""))
                    {
                        let caption = Bounds::rect(line);
                        assert!(!group(&svg, "Left").overlaps(caption));
                        assert!(!group(&svg, "Right").overlaps(caption));
                    }
                }
            }
        }
    }
}

#[test]
fn mixed_group_node_and_ancestor_edges_keep_all_routes_out_of_unrelated_content() {
    let owners = BTreeMap::from([
        ("A", "Inner"),
        ("B", "Inner"),
        ("X", "West"),
        ("C", "East"),
        ("D", "East"),
        ("F", "Free"),
        ("G", "Free"),
        ("Start", ""),
    ]);
    let parents = BTreeMap::from([("Inner", "West"), ("Free", "West")]);
    for direction in ["TD", "BT", "LR", "RL"] {
        let code = format!(
            "flowchart {direction}\nInner -->|forward group reference| East\n\
             subgraph West\ndirection RL\nsubgraph Inner\ndirection BT\nA --> B\nend\nX\n\
             subgraph Free\ndirection LR\nF --> G\nend\nend\n\
             subgraph East\ndirection BT\nC --> D\nend\n\
             X --> C\nA -->|to ancestor| West\nWest -->|to descendant| B\n\
             Start --> West\nWest --> West\nInner --- East\n"
        );
        let svg = render_diagram_svg(&code, "mermaid").unwrap();
        assert_directed_scene(
            &svg,
            &[
                ("Inner", "East", direction),
                ("A", "B", direction),
                ("F", "G", "LR"),
                ("C", "D", direction),
                ("X", "C", direction),
                ("A", "West", direction),
                ("West", "B", direction),
                ("Start", "West", direction),
                ("West", "West", direction),
                ("Inner", "East", direction),
            ],
            &owners,
            &parents,
            &["West", "Inner", "Free", "East"],
        );
        // An external node relationship still overrides each crossed group's
        // direction; linking only to the group boundary does not weaken this.
        let inherited = code
            .replace("subgraph West\ndirection RL", "subgraph West")
            .replace("subgraph Inner\ndirection BT", "subgraph Inner")
            .replace("subgraph East\ndirection BT", "subgraph East");
        assert_eq!(svg, render_diagram_svg(&inherited, "mermaid").unwrap());
    }
}

#[test]
fn group_endpoint_resolution_keeps_explicit_collisions_and_real_node_limits() {
    let code = "flowchart LR; subgraph G; A --> B; end; subgraph H; C --> D; end; G --> H;";
    let svg = render_diagram_svg(code, "mermaid").unwrap();
    assert_eq!(
        svg,
        render_diagram_svg(
            &code.replace("flowchart LR;", "flowchart LR; G; H;"),
            "mermaid"
        )
        .unwrap()
    );
    for source in [
        "flowchart TD; G[Explicit node]; subgraph G; A; end; G --> A;",
        "flowchart TD; subgraph G; A; end; G[Explicit node] --> A;",
        "flowchart TD; G[G]; subgraph G; A; end;",
        "flowchart TD; subgraph G; G --> G; end;",
        "flowchart TD; subgraph G; subgraph H; H --> G; end; end;",
    ] {
        assert!(render_diagram_svg(source, "mermaid").is_none(), "{source}");
    }
    let mut maximum = String::from("flowchart TD;\n");
    for group in 0..64 {
        maximum.push_str(&format!("G{group};\n"));
    }
    for group in 0..64 {
        maximum.push_str(&format!("subgraph G{group}; N{group}; end;\n"));
    }
    for node in 64..256 {
        maximum.push_str(&format!("N{node};\n"));
    }
    maximum.push_str("G0 --> G63;\n");
    let svg = render_diagram_svg(&maximum, "mermaid").unwrap();
    assert_eq!(svg.matches("data-node-id=").count(), 256);
    assert_eq!(svg.matches("data-subgraph-id=").count(), 64);
    maximum.push_str("Overflow;\n");
    assert!(render_diagram_svg(&maximum, "mermaid").is_none());
}

#[test]
fn expanded_group_and_node_relationships_keep_every_authored_edge() {
    let owners = BTreeMap::from([
        ("A", "G"),
        ("B", "G"),
        ("C", "H"),
        ("D", "H"),
        ("X", ""),
        ("Y", ""),
        ("Finish", ""),
    ]);
    for direction in ["TD", "BT", "LR", "RL"] {
        let code = format!(
            "flowchart {direction}\nsubgraph G\ndirection RL\nA --> B\nend\n\
             subgraph H\ndirection BT\nC --> D\nend\n\
             G & X -->|requests| H & Y --> Finish\n"
        );
        let svg = render_diagram_svg(&code, "mermaid").unwrap();
        assert_directed_scene(
            &svg,
            &[
                ("A", "B", "RL"),
                ("C", "D", "BT"),
                ("G", "H", direction),
                ("G", "Y", direction),
                ("X", "H", direction),
                ("X", "Y", direction),
                ("H", "Finish", direction),
                ("Y", "Finish", direction),
            ],
            &owners,
            &BTreeMap::new(),
            &["G", "H"],
        );
        assert_eq!(svg.matches(">requests</text>").count(), 4);
    }
}

#[test]
fn nested_local_directions_keep_their_own_axes_ports_and_complete_bounds() {
    let owners = BTreeMap::from([
        ("A", "Outer"),
        ("B", "Outer"),
        ("C", "Inherited"),
        ("D", "Inherited"),
        ("E", "Nested"),
        ("F", "Nested"),
        ("Outside", ""),
        ("Tail", ""),
    ]);
    let parents = BTreeMap::from([("Inherited", "Outer"), ("Nested", "Outer")]);
    for outer in ["TD", "BT", "LR", "RL"] {
        for local in ["TD", "BT", "LR", "RL"] {
            for nested in ["TD", "BT", "LR", "RL"] {
                let code = format!(
                    "flowchart {outer}\nsubgraph Outer[Local]\ndirection {local}\n\
                     A --> B\nsubgraph Inherited\nC --> D\nend\n\
                     subgraph Nested\ndirection {nested}\nE --> F\n\
                     F -->|feedback| E\nE --> E\nE -. parallel .-> F\nend\nend\nOutside --> Tail\n"
                );
                let svg = render_diagram_svg(&code, "mermaid").unwrap();
                assert_eq!(svg, render_diagram_svg(&code, "mermaid").unwrap());
                for (first, second, direction) in [
                    ("A", "B", local),
                    ("C", "D", local),
                    ("E", "F", nested),
                    ("Outside", "Tail", outer),
                ] {
                    let a = node(&svg, first);
                    let b = node(&svg, second);
                    match direction {
                        "TD" => assert!(a.y + a.height < b.y),
                        "BT" => assert!(a.y > b.y + b.height),
                        "LR" => assert!(a.x + a.width < b.x),
                        "RL" => assert!(a.x > b.x + b.width),
                        _ => unreachable!(),
                    }
                }
                assert_directed_scene(
                    &svg,
                    &[
                        ("A", "B", local),
                        ("C", "D", local),
                        ("E", "F", nested),
                        ("F", "E", nested),
                        ("E", "E", nested),
                        ("E", "F", nested),
                        ("Outside", "Tail", outer),
                    ],
                    &owners,
                    &parents,
                    &["Outer", "Inherited", "Nested"],
                );
                for text in ["Local", "Inherited", "Nested", "feedback", "parallel"] {
                    assert!(svg.contains(&format!(">{text}</text>")));
                }
            }
        }
    }
}

#[test]
fn external_node_links_inherit_the_effective_parent_direction_through_nested_groups() {
    for outer in ["TD", "BT", "LR", "RL"] {
        for local in ["TD", "BT", "LR", "RL"] {
            for external in [false, true] {
                let body = format!(
                    "subgraph Outer\ndirection {local}\nA --> B\n\
                     subgraph Linked\ndirection RL\nC --> D\nend\n\
                     subgraph Free\ndirection BT\nE --> F\nend\nB --> C\nend\n"
                );
                let suffix = if external {
                    "Start --> A\nD --> End\n"
                } else {
                    ""
                };
                let code = format!("flowchart {outer}\n{body}{suffix}");
                let svg = render_diagram_svg(&code, "mermaid").unwrap();
                let inherited = if external { outer } else { local };
                // Removing a direction that Mermaid overrides must leave the
                // exact same diagram, not merely an accepted graph.
                let expected_body =
                    body.replace("subgraph Linked\ndirection RL", "subgraph Linked");
                let expected_body = if external {
                    expected_body.replace(
                        &format!("subgraph Outer\ndirection {local}"),
                        "subgraph Outer",
                    )
                } else {
                    expected_body
                };
                assert_eq!(
                    svg,
                    render_diagram_svg(
                        &format!("flowchart {outer}\n{expected_body}{suffix}"),
                        "mermaid"
                    )
                    .unwrap()
                );
                let mut owners = BTreeMap::from([
                    ("A", "Outer"),
                    ("B", "Outer"),
                    ("C", "Linked"),
                    ("D", "Linked"),
                    ("E", "Free"),
                    ("F", "Free"),
                ]);
                let parents = BTreeMap::from([("Linked", "Outer"), ("Free", "Outer")]);
                let mut edges = vec![
                    ("A", "B", inherited),
                    ("C", "D", inherited),
                    ("E", "F", "BT"),
                    ("B", "C", inherited),
                ];
                if external {
                    owners.extend([("Start", ""), ("End", "")]);
                    edges.extend([("Start", "A", outer), ("D", "End", outer)]);
                }
                assert_directed_scene(
                    &svg,
                    &edges,
                    &owners,
                    &parents,
                    &["Outer", "Linked", "Free"],
                );
            }
        }
    }
}

#[test]
fn local_direction_uses_final_node_ownership_and_preserves_statement_boundaries() {
    let code = concat!(
        "flowchart TD; subgraph Outer; direction BT; subgraph Inner; ",
        "direction LR; A[\"direction TD; %% stays text\"]; B; end; end; ",
        "A --> B; subgraph Later; direction RL; A --> C; end; C --> A;"
    );
    let svg = render_diagram_svg(code, "mermaid").unwrap();
    // A still belongs to Inner; its crossing to C pins both Inner and Outer
    // to TD. Later also inherits TD because C is linked to the outside.
    let without_directions = code
        .replace("direction BT; ", "")
        .replace("direction LR; ", "")
        .replace("direction RL; ", "");
    assert_eq!(
        svg,
        render_diagram_svg(&without_directions, "mermaid").unwrap()
    );
    assert!(svg.contains(">direction TD; %% stays text</text>"));

    let internal = "flowchart LR; subgraph G; direction TB; A; B; end; A --> B;";
    let svg = render_diagram_svg(internal, "mermaid").unwrap();
    assert!(
        node(&svg, "A").y < node(&svg, "B").y,
        "root edge syntax is still internal to G"
    );
    assert_eq!(
        svg,
        render_diagram_svg(&internal.replace("direction TB", "direction TD"), "mermaid").unwrap()
    );
    let replaced = "subgraph G; direction LR; A --> B; direction RL; end;";
    let svg = render_diagram_svg(replaced, "flowchart").unwrap();
    assert!(node(&svg, "A").x > node(&svg, "B").x);
    assert_eq!(
        svg,
        render_diagram_svg(&replaced.replace("direction LR; ", ""), "flowchart").unwrap()
    );
}

#[test]
fn nested_subgraphs_keep_real_ownership_and_obstacle_free_relationships_in_every_direction() {
    let body = concat!(
        "Start[Start]\n",
        "subgraph Service[\"Service layer\"]\n",
        " A[API] --> B([Worker])\n",
        " subgraph Store[Persistence]\n C[Cache] --> D((Index))\n end\n",
        " B --> C\nend\n",
        "subgraph Client[Clients]\n E(Web) --> F{Choose}\nend\n",
        "Start --> E\nF -->|request| A\nB -.->|status| E\n",
        "D --> D\nC ==> A\nA --- F\nF -->|parallel| A\n"
    );
    let owners = BTreeMap::from([
        ("Start", ""),
        ("A", "Service"),
        ("B", "Service"),
        ("C", "Store"),
        ("D", "Store"),
        ("E", "Client"),
        ("F", "Client"),
    ]);
    let parents = BTreeMap::from([("Store", "Service")]);
    let edges = [
        ("A", "B"),
        ("C", "D"),
        ("B", "C"),
        ("E", "F"),
        ("Start", "E"),
        ("F", "A"),
        ("B", "E"),
        ("D", "D"),
        ("C", "A"),
        ("A", "F"),
        ("F", "A"),
    ];
    for direction in ["TD", "TB", "BT", "LR", "RL"] {
        let code = format!("flowchart {direction}\n{body}");
        let svg = render_diagram_svg(&code, "mermaid").unwrap();
        assert_eq!(svg, render_diagram_svg(&code, "mermaid").unwrap());
        let root = svg.lines().next().unwrap();
        let canvas = Bounds {
            x: 0.0,
            y: 0.0,
            width: number(root, "width"),
            height: number(root, "height"),
        };
        let groups = BTreeMap::from([
            ("Service", group(&svg, "Service")),
            ("Store", group(&svg, "Store")),
            ("Client", group(&svg, "Client")),
        ]);
        let nodes: BTreeMap<_, _> = owners.keys().map(|&id| (id, node(&svg, id))).collect();
        for (&id, &bounds) in &nodes {
            assert!(
                canvas.contains(bounds),
                "{direction}: node {id} outside canvas"
            );
            for (&group_id, &group_bounds) in &groups {
                if descendant(owners[id], group_id, &parents) {
                    assert!(
                        group_bounds.contains(bounds),
                        "{direction}: {id} outside {group_id}"
                    );
                    assert!(
                        bounds.y >= group_bounds.y + 32.0,
                        "{direction}: node covers group title"
                    );
                } else {
                    assert!(
                        !group_bounds.overlaps(bounds),
                        "{direction}: foreign node {id} inside {group_id}"
                    );
                }
            }
        }
        for (&a, &bounds) in &groups {
            assert!(canvas.contains(bounds));
            for (&b, &other) in &groups {
                if a != b && !descendant(a, b, &parents) && !descendant(b, a, &parents) {
                    assert!(
                        !bounds.overlaps(other),
                        "{direction}: sibling groups {a}, {b} overlap"
                    );
                }
            }
        }
        assert!(groups["Service"].contains(groups["Store"]));
        for (&a, &bounds) in &nodes {
            for (&b, &other) in &nodes {
                if a != b {
                    assert!(!bounds.overlaps(other), "overlapping {a}, {b}");
                }
            }
        }
        let routes = paths(&svg);
        assert_eq!(routes.len(), edges.len());
        let horizontal = matches!(direction, "LR" | "RL");
        let forward = matches!(direction, "TD" | "TB" | "LR");
        for (points, &(from, to)) in routes.iter().zip(&edges) {
            let port = |bounds: Bounds, outgoing: bool| {
                if horizontal {
                    (
                        bounds.x
                            + if forward == outgoing {
                                bounds.width
                            } else {
                                0.0
                            },
                        bounds.y + bounds.height / 2.0,
                    )
                } else {
                    (
                        bounds.x + bounds.width / 2.0,
                        bounds.y
                            + if forward == outgoing {
                                bounds.height
                            } else {
                                0.0
                            },
                    )
                }
            };
            for (actual, expected) in [
                (points[0], port(nodes[from], true)),
                (*points.last().unwrap(), port(nodes[to], false)),
            ] {
                assert!(
                    (actual.0 - expected.0).abs() < 0.11 && (actual.1 - expected.1).abs() < 0.11,
                    "{direction}: wrong port {from}->{to}"
                );
            }
            for &point in points {
                assert!(
                    point.0 >= 0.0
                        && point.1 >= 0.0
                        && point.0 <= canvas.width
                        && point.1 <= canvas.height
                );
            }
            for segment in points.windows(2) {
                assert!(
                    (segment[0].0 - segment[1].0).abs() < 0.11
                        || (segment[0].1 - segment[1].1).abs() < 0.11
                );
                for (&id, &bounds) in &nodes {
                    assert!(
                        !bounds.segment_inside(segment[0], segment[1]),
                        "{direction}: {from}->{to} crosses node {id}: {segment:?}"
                    );
                }
                for (&id, &bounds) in &groups {
                    if !descendant(owners[from], id, &parents)
                        && !descendant(owners[to], id, &parents)
                    {
                        assert!(
                            !bounds.segment_inside(segment[0], segment[1]),
                            "{direction}: {from}->{to} crosses foreign group {id}"
                        );
                    }
                }
            }
        }
        assert_ne!(
            routes[5], routes[10],
            "parallel relationships need distinct routes"
        );
        for line in svg
            .lines()
            .filter(|line| line.contains("class=\"fmd-edge-label-bg\""))
        {
            let caption = Bounds::rect(line);
            assert!(canvas.contains(caption));
            assert!(nodes.values().all(|node| !node.overlaps(caption)));
        }
        for label in [
            "Service layer",
            "Persistence",
            "Clients",
            "request",
            "status",
            "parallel",
        ] {
            assert!(svg.contains(&format!(">{label}</text>")), "missing {label}");
        }
        assert!(svg.contains("stroke-dasharray=\"4,4\""));
        assert!(svg.contains("style=\"stroke-width:3\""));
        assert!(svg.contains("style=\"marker-end:none\""));
    }
}

#[test]
fn nested_membership_and_later_cross_group_references_do_not_move_existing_nodes() {
    let code = concat!(
        "graph TD\nA[First]\nsubgraph Outer\nA\n",
        "subgraph Inner\nA --> B\nend\nC\nend\n",
        "subgraph Other\nA --> D\nend\nD --> A\nA[Final]\n"
    );
    let svg = render_diagram_svg(code, "mermaid").unwrap();
    assert!(group(&svg, "Inner").contains(node(&svg, "A")));
    assert!(group(&svg, "Inner").contains(node(&svg, "B")));
    assert!(group(&svg, "Outer").contains(node(&svg, "C")));
    assert!(!group(&svg, "Other").overlaps(node(&svg, "A")));
    assert!(group(&svg, "Other").contains(node(&svg, "D")));
    assert_eq!(svg.matches("data-node-id=\"A\"").count(), 1);
    assert!(svg.contains(">Final</text>"));
    assert!(!svg.contains(">First</text>"));
    assert_eq!(paths(&svg).len(), 3);
}

#[test]
fn named_titled_and_semicolon_groups_preserve_literal_labels() {
    let code = "%% diagram\nflowchart LR; subgraph Backend [\"<API> & storage; %% [x] -->\"]; A --> B; end; subgraphical --> ending;";
    let svg = render_diagram_svg(code, "mermaid").unwrap();
    assert!(svg.contains(">&lt;API&gt; &amp; storage; %% [x] --&gt;</text>"));
    assert!(!svg.contains("<API>"));
    assert!(svg.contains(">subgraphical</text>"));
    assert!(svg.contains(">ending</text>"));
    assert_eq!(
        svg,
        render_diagram_svg(&code.replace('\n', "\r\n"), "mermaid").unwrap()
    );
    assert!(render_diagram_svg("subgraph G; A --> B; end", "flowchart").is_some());
}

#[test]
fn unsupported_or_malformed_group_contracts_refuse_the_entire_graph() {
    for body in [
        "subgraph G\nA --> B\n",
        "end\nA --> B",
        "subgraph G\nA\nend\nend",
        "subgraph G\ndirection SIDEWAYS\nA --> B\nend",
        "subgraph G\ndirection\nA --> B\nend",
        "subgraph G\ndirection LR trailing\nA --> B\nend",
        "subgraph G\nA --> B\nend\ndirection LR",
        "subgraph G\nA --> B\nend\nG[Conflicting node] --> C",
        "G[Conflicting node] --> C\nsubgraph G\nA --> B\nend",
        "subgraph G\nG[Conflicting node] --> A\nend",
        "subgraph G\nA\nend\nsubgraph G\nB\nend",
        "subgraph G\nend\nA",
        "subgraph G[\"\"]\nA\nend",
        "subgraph G[\"unterminated]\nA\nend",
        "subgraph G[title] trailing\nA\nend",
        "subgraph title with spaces\nA\nend",
        "subgraph G\nA --> B\nend\nclassDef group font-size:24px",
        "subgraph G\nA --> B\nend\nG@{ view: collapsed }",
    ] {
        let code = format!("graph TD\nBefore[Keep entire source]\n{body}\nAfter");
        assert!(render_diagram_svg(&code, "mermaid").is_none(), "{code}");
    }
}

#[test]
fn subgraph_depth_count_and_canvas_work_are_bounded() {
    let nested = |depth| {
        format!(
            "graph TD\n{}A --> B\n{}",
            (0..depth)
                .map(|i| format!("subgraph G{i}\n"))
                .collect::<String>(),
            "end\n".repeat(depth)
        )
    };
    assert!(render_diagram_svg(&nested(16), "mermaid").is_some());
    assert!(render_diagram_svg(&nested(17), "mermaid").is_none());
    let groups = |count| {
        format!(
            "graph LR\n{}",
            (0..count)
                .map(|i| format!("subgraph G{i}\nN{i}\nend\n"))
                .collect::<String>()
        )
    };
    assert!(render_diagram_svg(&groups(64), "mermaid").is_some());
    assert!(render_diagram_svg(&groups(65), "mermaid").is_none());
    let code = format!(
        "graph TD\nsubgraph G\n{}{}end",
        (0..255)
            .map(|i| format!("N{i} --> N{}\n", i + 1))
            .collect::<String>(),
        "N0 --> N255\n".repeat(769)
    );
    assert!(code.len() < 64 * 1024);
    assert!(
        render_diagram_svg(&code, "mermaid").is_none(),
        "a million-coordinate canvas must preserve source instead of emitting unusable geometry"
    );
    assert!(render_diagram_svg("graph TD\nsubgraph Fresh\nA --> B\nend", "mermaid").is_some());
}
