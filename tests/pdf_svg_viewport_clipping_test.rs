//! Exercise nested SVG viewports through the public Markdown-to-PDF API.
//! Inspect real page graphics states and annotations, with an independent
//! Poppler pixel check when available. No renderer geometry helper is reused.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{PdfImageAsset, PdfOptions, render_pdf};

type Point = [f64; 2];
type Rect = [f64; 4];
type Matrix = [f64; 6];
type Color = [f64; 3];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
const WHITE: Color = [1.0, 1.0, 1.0];
const RED: Color = [1.0, 0.0, 0.0];
const GREEN: Color = [0.0, 1.0, 0.0];
const BLUE: Color = [0.0, 0.0, 1.0];
// One opaque red RGB pixel, encoded as a standard PNG (no external asset).
const RED_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

struct Objects<'a> {
    bytes: &'a [u8],
    offsets: Vec<usize>,
    xref: usize,
}

impl<'a> Objects<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let marker = b"startxref\n";
        let at = bytes
            .windows(marker.len())
            .rposition(|p| p == marker)
            .unwrap();
        let xref = number(std::str::from_utf8(&bytes[at..]).unwrap(), "startxref\n");
        let mut lines = std::str::from_utf8(&bytes[xref..]).unwrap().lines();
        assert_eq!(lines.next(), Some("xref"));
        let header: Vec<_> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(header[0], "0");
        let count = header[1].parse().unwrap();
        let offsets: Vec<_> = lines
            .take(count)
            .map(|line| line.split_whitespace().next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(offsets.len(), count);
        Self {
            bytes,
            offsets,
            xref,
        }
    }

    fn object(&self, id: usize) -> &'a [u8] {
        let start = self.offsets[id];
        let end = self
            .offsets
            .iter()
            .copied()
            .filter(|&n| n > start)
            .min()
            .unwrap_or(self.xref);
        let header = format!("{id} 0 obj\n");
        assert!(self.bytes[start..end].starts_with(header.as_bytes()));
        &self.bytes[start + header.len()..end]
    }

    fn dictionary(&self, id: usize) -> &'a str {
        let body = self.object(id);
        let end = body
            .windows(8)
            .position(|p| p == b"\nstream\n")
            .unwrap_or(body.len());
        std::str::from_utf8(&body[..end]).unwrap()
    }

    fn dictionaries(&self) -> impl Iterator<Item = &'a str> + '_ {
        (1..self.offsets.len()).map(|id| self.dictionary(id))
    }

    fn pages(&self) -> Vec<String> {
        self.dictionaries()
            .filter(|d| d.contains("/Type /Page "))
            .map(|page| {
                let id = number(page, "/Contents ");
                let object = self.object(id);
                let start = object.windows(8).position(|p| p == b"\nstream\n").unwrap() + 8;
                let dict = self.dictionary(id);
                let encoded = &object[start..start + number(dict, "/Length ")];
                let bytes = if dict.contains("/FlateDecode") {
                    franken_markdown::zlib_decompress(encoded, 1 << 24).unwrap()
                } else {
                    assert!(!dict.contains("/Filter"));
                    encoded.to_vec()
                };
                String::from_utf8(bytes).unwrap()
            })
            .collect()
    }

    fn links(&self, target: &str) -> Vec<Rect> {
        let uri = format!("/URI (https://example.com/{target})");
        self.dictionaries()
            .filter(|d| d.contains("/Subtype /Link") && d.contains(&uri))
            .map(|d| rectangle(d, "/Rect ["))
            .collect()
    }
}

fn number(text: &str, key: &str) -> usize {
    text.split_once(key)
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn rectangle(text: &str, key: &str) -> Rect {
    text.split_once(key)
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

fn multiply(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn transform(m: Matrix, p: Point) -> Point {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}

// Every fixture path is a convex rectangle/quadrilateral. Test both winding
// orders because SVG-to-PDF placement reverses the vertical coordinate axis.
fn contains(polygon: &[Point], point: Point) -> bool {
    assert!(polygon.len() >= 3);
    let origin = polygon[0];
    let area: f64 = polygon[1..]
        .windows(2)
        .map(|edge| {
            (edge[0][0] - origin[0]) * (edge[1][1] - origin[1])
                - (edge[0][1] - origin[1]) * (edge[1][0] - origin[1])
        })
        .sum();
    if area.abs() < 1e-9 {
        return false;
    }
    let mut positive = false;
    let mut negative = false;
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let cross = (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0]);
        positive |= cross > 0.00001;
        negative |= cross < -0.00001;
    }
    !(positive && negative)
}

#[derive(Clone)]
struct State {
    matrix: Matrix,
    color: Color,
    clips: Vec<Vec<Point>>,
}

enum Kind {
    Fill(Vec<Point>, Color),
    Text,
    Image,
}

struct Draw {
    kind: Kind,
    clips: Vec<Vec<Point>>,
}

impl Draw {
    fn permits(&self, point: Point) -> bool {
        self.clips.iter().all(|clip| contains(clip, point))
    }
}

// Follow the actual PDF q/Q, cm, path, W and paint operators, rather than
// merely checking that the stream contains a clip somewhere. These fixtures
// deliberately avoid compound/curved paths and literal text containing PDF
// operator tokens. Font glyphs remain normal PDF text, not invented outlines.
fn drawings(content: &str) -> Vec<Draw> {
    let tokens: Vec<_> = content.split_whitespace().collect();
    let mut state = State {
        matrix: IDENTITY,
        color: [0.0; 3],
        clips: Vec::new(),
    };
    let mut stack = Vec::new();
    let mut path = Vec::new();
    let mut draws = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let values = |count: usize| -> Vec<f64> {
            tokens[i - count..i]
                .iter()
                .map(|n| {
                    let value: f64 = n.parse().unwrap();
                    assert!(value.is_finite());
                    value
                })
                .collect()
        };
        let kind = match *token {
            "q" => {
                stack.push(state.clone());
                None
            }
            "Q" => {
                state = stack.pop().expect("balanced PDF graphics state");
                None
            }
            "cm" => {
                state.matrix = multiply(state.matrix, values(6).try_into().unwrap());
                None
            }
            "rg" => {
                state.color = values(3).try_into().unwrap();
                None
            }
            "re" => {
                let v = values(4);
                path = [
                    [v[0], v[1]],
                    [v[0] + v[2], v[1]],
                    [v[0] + v[2], v[1] + v[3]],
                    [v[0], v[1] + v[3]],
                ]
                .into_iter()
                .map(|p| transform(state.matrix, p))
                .collect();
                None
            }
            "m" => {
                path = vec![transform(state.matrix, values(2).try_into().unwrap())];
                None
            }
            "l" => {
                path.push(transform(state.matrix, values(2).try_into().unwrap()));
                None
            }
            "W" | "W*" => {
                assert!(path.len() >= 3);
                state.clips.push(path.clone());
                None
            }
            "n" => {
                path.clear();
                None
            }
            "f" | "f*" => Some(Kind::Fill(std::mem::take(&mut path), state.color)),
            "Tj" | "TJ" => Some(Kind::Text),
            "Do" => Some(Kind::Image),
            _ => None,
        };
        if let Some(kind) = kind {
            draws.push(Draw {
                kind,
                clips: state.clips.clone(),
            });
        }
    }
    assert!(
        stack.is_empty(),
        "a nested viewport leaked a PDF graphics state"
    );
    draws
}

struct Rendered {
    pdf: Vec<u8>,
    bounds: Rect,
    width: f64,
    height: f64,
    draws: Vec<Draw>,
}

impl Rendered {
    fn point(&self, point: Point) -> Point {
        [
            self.bounds[0] + point[0] * (self.bounds[2] - self.bounds[0]) / self.width,
            self.bounds[3] - point[1] * (self.bounds[3] - self.bounds[1]) / self.height,
        ]
    }

    fn rect(&self, rect: Rect) -> Rect {
        let low = self.point([rect[0], rect[3]]);
        let high = self.point([rect[2], rect[1]]);
        [low[0], low[1], high[0], high[1]]
    }

    fn assert_color(&self, point: Point, expected: Color) {
        let actual = self
            .draws
            .iter()
            .filter_map(|draw| match &draw.kind {
                Kind::Fill(path, color)
                    if contains(path, self.point(point)) && draw.permits(self.point(point)) =>
                {
                    Some(*color)
                }
                _ => None,
            })
            .next_back()
            .unwrap_or(WHITE);
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.005),
            "SVG point {point:?}: actual {actual:?}, expected {expected:?}"
        );
    }

    fn assert_links(&self, target: &str, expected: &[Rect]) {
        let mut actual = Objects::new(&self.pdf).links(target);
        let mut expected: Vec<_> = expected.iter().map(|&rect| self.rect(rect)).collect();
        actual.sort_by(|a, b| a[0].total_cmp(&b[0]));
        expected.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(actual.len(), expected.len(), "link {target}: {actual:?}");
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 0.04),
                "link {target}: actual {actual:?}, expected {expected:?}"
            );
        }
    }
}

fn render(width: f64, height: f64, root_attrs: &str, body: &str) -> Rendered {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" {root_attrs}>{body}</svg>"
    );
    let options = PdfOptions {
        image_assets: vec![PdfImageAsset::new("viewport.svg", svg.into_bytes())],
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    let pdf = render_pdf("![Viewport](viewport.svg)", &options).unwrap();
    let objects = Objects::new(&pdf);
    let figures: Vec<_> = objects
        .dictionaries()
        .filter(|d| d.contains("/Type /StructElem /S /Figure "))
        .map(|d| rectangle(d, "/BBox ["))
        .collect();
    assert_eq!(figures.len(), 1, "the SVG must really render as a figure");
    let pages = objects.pages();
    assert_eq!(pages.len(), 1);
    let draws = drawings(&pages[0]);
    assert!(!draws.is_empty());
    Rendered {
        pdf,
        bounds: figures[0],
        width,
        height,
        draws,
    }
}

#[test]
fn nested_viewport_overflow_follows_css_and_svg_defaults() {
    // SVG2 requires auto to behave like visible when there is no scrolling
    // mechanism (as in PDF): https://www.w3.org/TR/SVG2/render.html#OverflowAndClipProperties
    for (root, style, attrs, clipped) in [
        ("", "", "", true),
        ("", "", "overflow='hidden'", true),
        ("", "", "overflow='scroll'", true),
        ("", "", "overflow='visible'", false),
        ("", "", "overflow='auto'", false),
        ("", "", "overflow='initial'", false),
        ("", "", "overflow='unset'", false),
        ("", "", "overflow='inherit'", false),
        ("overflow='hidden'", "", "overflow='inherit'", true),
        ("overflow='visible'", "", "", true),
        ("", "", "overflow='hidden' style='overflow:visible'", false),
        ("", "", "overflow='visible' style='overflow:hidden'", true),
        (
            "",
            "<style>.open { overflow:visible }</style>",
            "class='open'",
            false,
        ),
        (
            "",
            "<style>.open { overflow:visible }</style>",
            "class='open' style='overflow:hidden'",
            true,
        ),
        (
            "",
            "<style>.open { overflow:visible; overflow:invalid }</style>",
            "class='open'",
            false,
        ),
        ("", "", "overflow='visible' style='overflow:invalid'", false),
    ] {
        let body = format!(
            r#"{style}<svg x="40" y="30" width="60" height="40" {attrs}>
            <a href="https://example.com/oversized"><rect x="-20" y="-20" width="100" height="80" fill="red"/></a>
            </svg><rect x="160" y="80" width="20" height="20" fill="blue"/>"#
        );
        let pdf = render(200.0, 120.0, root, &body);
        pdf.assert_color([60.0, 50.0], RED);
        pdf.assert_color([30.0, 50.0], if clipped { WHITE } else { RED });
        pdf.assert_color([70.0, 80.0], if clipped { WHITE } else { RED });
        pdf.assert_color([170.0, 90.0], BLUE);
        pdf.assert_links(
            "oversized",
            &[if clipped {
                [40.0, 30.0, 100.0, 70.0]
            } else {
                [20.0, 10.0, 120.0, 90.0]
            }],
        );
    }
}

fn small_units() -> Rendered {
    render(
        200.0,
        100.0,
        "viewBox='0 0 .001 .0005'",
        r#"
        <svg width=".0005" height=".0005">
            <a href="https://example.com/scaled"><rect width="100" height="100" fill="red"/></a>
        </svg>"#,
    )
}

#[test]
fn fractional_svg_units_keep_clips_visible_after_image_scaling() {
    // A .0005-unit viewport becomes 75 PDF points. Rounding its path to two
    // decimals in SVG space would collapse it before the image matrix scales it.
    let pdf = small_units();
    pdf.assert_color([50.0, 50.0], RED);
    pdf.assert_color([150.0, 50.0], WHITE);
    pdf.assert_links("scaled", &[[0.0, 0.0, 100.0, 100.0]]);
}

#[test]
fn viewport_clips_use_transformed_bounds_before_viewbox_mapping() {
    // Parent translate * authored matrix maps the viewport's parent-space
    // (x,y) to (40 + x - y/2, 20 + x/2 + y). The viewBox must not change it.
    let placed = |x, y| [40.0 + x - y / 2.0, 20.0 + x / 2.0 + y];
    for aspect in ["none", "xMidYMid meet", "xMidYMid slice"] {
        let body = format!(
            r#"<g transform="translate(30 15)">
            <svg transform="matrix(1 .5 -.5 1 10 5)" x="10" y="10" width="60" height="30"
                viewBox="-20 10 20 60" preserveAspectRatio="{aspect}">
                <a href="https://example.com/transformed"><rect x="-1000" y="-1000" width="2000" height="2000" fill="red"/></a>
            </svg></g>"#
        );
        let pdf = render(200.0, 160.0, "", &body);
        pdf.assert_color(placed(40.0, 25.0), RED);
        // Each point lies inside the quad's axis-aligned bounding box but
        // outside the actual rotated/skewed viewport polygon.
        for point in [
            placed(5.0, 25.0),
            placed(75.0, 25.0),
            placed(40.0, 5.0),
            placed(40.0, 45.0),
        ] {
            pdf.assert_color(point, WHITE);
        }
        pdf.assert_links("transformed", &[[30.0, 35.0, 105.0, 95.0]]);
    }
    let pdf = render(
        200.0,
        160.0,
        "",
        r#"<g transform="translate(30 15)">
        <svg transform="matrix(1 .5 -.5 1 10 5)" x="10" y="10" width="60" height="30">
            <a href="https://example.com/outside-polygon"><rect x="-8" y="8" width="4" height="4" fill="red"/></a>
        </svg></g>"#,
    );
    pdf.assert_links("outside-polygon", &[]);
}

#[test]
fn ancestor_clips_intersect_and_restore_after_visible_children() {
    for overflow in ["visible", "hidden"] {
        let body = format!(
            r##"<svg x="20" y="20" width="60" height="60">
            <svg x="40" y="0" width="60" height="60" overflow="{overflow}">
                <rect x="-100" y="-100" width="300" height="300" fill="red"/>
            </svg><rect width="10" height="10" fill="blue"/>
            </svg><rect x="100" y="20" width="20" height="20" fill="#00ff00"/>"##
        );
        let pdf = render(200.0, 120.0, "", &body);
        pdf.assert_color([70.0, 50.0], RED);
        pdf.assert_color(
            [40.0, 50.0],
            if overflow == "visible" { RED } else { WHITE },
        );
        pdf.assert_color([90.0, 50.0], WHITE);
        pdf.assert_color([25.0, 25.0], BLUE);
        pdf.assert_color([110.0, 30.0], GREEN);
    }
}

#[test]
fn reused_groups_and_symbol_instances_keep_distinct_nested_viewports() {
    for symbol in [false, true] {
        let (tag, attrs, second, expected) = if symbol {
            (
                "symbol",
                "viewBox='0 0 100 100'",
                "width='50' height='50'",
                [[20.0, 20.0, 50.0, 50.0], [145.0, 25.0, 160.0, 40.0]],
            )
        } else {
            (
                "g",
                "",
                "",
                [[20.0, 20.0, 50.0, 50.0], [150.0, 30.0, 180.0, 60.0]],
            )
        };
        let body = format!(
            r##"<defs><{tag} id="tile" {attrs}>
            <svg x="10" y="10" width="30" height="30">
                <a href="https://example.com/tile"><rect x="-100" y="-100" width="400" height="400" fill="red"/></a>
            </svg></{tag}></defs>
            <use href="#tile" x="10" y="10" width="100" height="100"/>
            <use href="#tile" x="140" y="20" {second}/>
            <rect x="220" y="100" width="10" height="10" fill="blue"/>"##
        );
        let pdf = render(240.0, 140.0, "", &body);
        for [x0, y0, x1, y1] in expected {
            pdf.assert_color([(x0 + x1) / 2.0, (y0 + y1) / 2.0], RED);
            pdf.assert_color([x0 - 5.0, (y0 + y1) / 2.0], WHITE);
        }
        pdf.assert_color([225.0, 105.0], BLUE);
        pdf.assert_links("tile", &expected);
    }
}

fn mixed_content(overflow: &str) -> String {
    format!(
        r##"<svg x="60" y="30" width="40" height="30" overflow="{overflow}">
        <a href="https://example.com/above"><rect x="-20" y="-15" width="80" height="10" fill="blue"/></a>
        <a href="https://example.com/outside-text"><text x="-40" y="12" font-size="12">OUT</text></a>
        <text x="5" y="20" font-size="8">IN</text>
        <a href="https://example.com/photo"><image x="-20" y="20" width="80" height="30" preserveAspectRatio="none"
            href="data:image/png;base64,{RED_PNG}"/></a>
        <rect x="5" y="5" width="10" height="5" fill="#00ff00"/>
        </svg><rect x="140" y="30" width="20" height="20" fill="blue"/>"##
    )
}

#[test]
fn text_raster_images_and_embedded_vectors_keep_the_active_viewport() {
    let pdf = render(200.0, 120.0, "", &mixed_content("hidden"));
    let texts = pdf
        .draws
        .iter()
        .filter(|draw| matches!(draw.kind, Kind::Text))
        .count();
    let images = pdf
        .draws
        .iter()
        .filter(|draw| matches!(draw.kind, Kind::Image))
        .count();
    assert!(texts >= 1, "SVG labels must remain selectable PDF text");
    assert_eq!(images, 1, "the embedded PNG must really paint");
    for draw in pdf
        .draws
        .iter()
        .filter(|draw| matches!(draw.kind, Kind::Text | Kind::Image))
    {
        assert!(draw.permits(pdf.point([80.0, 45.0])));
        assert!(
            !draw.permits(pdf.point([50.0, 45.0])),
            "text/image escaped the left viewport edge"
        );
        assert!(
            !draw.permits(pdf.point([80.0, 70.0])),
            "text/image escaped the bottom viewport edge"
        );
    }
    pdf.assert_color([50.0, 20.0], WHITE);
    pdf.assert_color([70.0, 37.0], GREEN);
    pdf.assert_color([150.0, 40.0], BLUE);
    pdf.assert_links("above", &[]);
    pdf.assert_links("outside-text", &[]);
    pdf.assert_links("photo", &[[60.0, 50.0, 100.0, 60.0]]);

    let inner = r#"<svg width="100" height="50"><svg x="20" y="10" width="20" height="20">
        <rect x="-100" y="-100" width="300" height="300" fill="red"/></svg>
        <rect x="80" y="30" width="10" height="10" fill="blue"/></svg>"#;
    let encoded = franken_markdown::html::base64_encode(inner.as_bytes());
    let body = format!(
        r##"<image x="10" y="10" width="160" height="80" preserveAspectRatio="none"
        href="data:image/svg+xml;base64,{encoded}"/>
        <rect x="180" y="100" width="10" height="10" fill="#00ff00"/>"##
    );
    let pdf = render(200.0, 120.0, "", &body);
    pdf.assert_color([50.0, 40.0], RED);
    pdf.assert_color([30.0, 40.0], WHITE);
    pdf.assert_color([80.0, 40.0], WHITE);
    pdf.assert_color([145.0, 65.0], BLUE);
    pdf.assert_color([185.0, 105.0], GREEN);
}

#[test]
fn truncated_reused_bodies_restore_the_sibling_graphics_state() {
    // Reusable bodies have a defensive element ceiling. Reaching it before
    // </svg> must close all retained clip scopes before rendering the sibling.
    let rectangles = "<rect x='-100' y='-100' width='300' height='300' fill='red'/>".repeat(1030);
    let body = format!(
        r##"<defs><g id="many"><svg x="20" y="20" width="40" height="40">{rectangles}</svg></g></defs>
        <use href="#many"/><svg width="0" height="30"><rect width="200" height="120" fill="red"/></svg>
        <svg x="140" y="20" width="5" height="5"/>
        <rect x="150" y="20" width="20" height="20" fill="blue"/>"##
    );
    let pdf = render(200.0, 120.0, "", &body);
    pdf.assert_color([30.0, 30.0], RED);
    pdf.assert_color([10.0, 30.0], WHITE);
    pdf.assert_color([160.0, 30.0], BLUE);
}

struct Raster {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Raster {
    fn read(bytes: &[u8]) -> Self {
        let mut at = 0;
        let mut tokens = Vec::new();
        while tokens.len() < 4 {
            while bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            if bytes[at] == b'#' {
                while bytes[at] != b'\n' {
                    at += 1;
                }
                continue;
            }
            let start = at;
            while !bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            tokens.push(std::str::from_utf8(&bytes[start..at]).unwrap());
        }
        assert_eq!(tokens[0], "P6");
        assert_eq!(tokens[3], "255");
        let width = tokens[1].parse().unwrap();
        let height = tokens[2].parse().unwrap();
        let pixels = bytes[at + 1..].to_vec();
        assert_eq!(pixels.len(), width * height * 3);
        Self {
            width,
            height,
            pixels,
        }
    }

    fn pixel(&self, point: Point) -> &[u8] {
        let x = (point[0] * 2.0) as usize;
        let y = self.height - (point[1] * 2.0) as usize;
        let offset = (y * self.width + x) * 3;
        &self.pixels[offset..offset + 3]
    }

    fn assert_color(&self, point: Point, expected: Color) {
        let pixel = self.pixel(point);
        assert!(
            pixel
                .iter()
                .zip(expected)
                .all(|(&a, b)| (f64::from(a) - b * 255.0).abs() < 20.0),
            "PDF point {point:?}: pixel {pixel:?}, expected {expected:?}"
        );
    }

    fn ink(&self, rect: Rect) -> usize {
        let x0 = (rect[0] * 2.0) as usize;
        let x1 = (rect[2] * 2.0) as usize;
        let y0 = self.height - (rect[3] * 2.0) as usize;
        let y1 = self.height - (rect[1] * 2.0) as usize;
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (y * self.width + x) * 3))
            .filter(|&offset| self.pixels[offset..offset + 3].iter().any(|&v| v < 220))
            .count()
    }
}

#[test]
fn poppler_pixels_confirm_shapes_labels_and_images_are_clipped_when_available() {
    use std::process::Command;
    if Command::new("pdftoppm").arg("-v").output().is_err() {
        eprintln!("pdftoppm unavailable; the PDF graphics-state and annotation tests still run");
        return;
    }
    let directory = std::env::temp_dir().join(format!("fmd-svg-viewport-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let rasterize = |pdf: &Rendered, name: &str| {
        let input = directory.join(format!("{name}.pdf"));
        let prefix = directory.join(name);
        std::fs::write(&input, &pdf.pdf).unwrap();
        let result = Command::new("pdftoppm")
            .args(["-singlefile", "-r", "144"])
            .arg(&input)
            .arg(&prefix)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        Raster::read(&std::fs::read(prefix.with_extension("ppm")).unwrap())
    };
    for overflow in ["hidden", "visible"] {
        let pdf = render(200.0, 120.0, "", &mixed_content(overflow));
        let raster = rasterize(&pdf, overflow);
        raster.assert_color(pdf.point([70.0, 55.0]), RED);
        raster.assert_color(pdf.point([70.0, 37.0]), GREEN);
        raster.assert_color(pdf.point([150.0, 40.0]), BLUE);
        let outside_label_ink = raster.ink(pdf.rect([18.0, 28.0, 55.0, 45.0]));
        if overflow == "hidden" {
            raster.assert_color(pdf.point([50.0, 20.0]), WHITE);
            raster.assert_color(pdf.point([50.0, 65.0]), WHITE);
            assert_eq!(
                outside_label_ink, 0,
                "clipped text left visible glyphs outside the viewport"
            );
        } else {
            raster.assert_color(pdf.point([50.0, 20.0]), BLUE);
            raster.assert_color(pdf.point([50.0, 65.0]), RED);
            assert!(
                outside_label_ink > 10,
                "the visible-overflow control must really paint text"
            );
        }
    }
    let pdf = small_units();
    let raster = rasterize(&pdf, "small-units");
    raster.assert_color(pdf.point([50.0, 50.0]), RED);
    raster.assert_color(pdf.point([150.0, 50.0]), WHITE);
}

#[test]
fn symbol_instances_resolve_overflow_in_their_own_cascade() {
    for (style, symbol_attrs, use_attrs, clipped) in [
        ("", "", "", true),
        ("", "overflow='hidden'", "", true),
        ("", "overflow='scroll'", "", true),
        ("", "overflow='visible'", "", false),
        ("", "overflow='auto'", "", false),
        ("", "overflow='initial'", "", false),
        ("", "overflow='unset'", "", false),
        ("", "overflow='inherit'", "overflow='hidden'", true),
        ("", "overflow='inherit'", "overflow='visible'", false),
        ("", "", "overflow='visible'", true),
        ("", "overflow='visible'", "overflow='hidden'", false),
        (
            "<style>symbol.open { overflow:visible }</style>",
            "class='open' overflow='hidden'",
            "",
            false,
        ),
        (
            "<style>symbol.open { overflow:visible }</style>",
            "class='open' style='overflow:hidden'",
            "",
            true,
        ),
        (
            "<style>symbol.open { overflow:visible; overflow:invalid }</style>",
            "class='open'",
            "",
            false,
        ),
    ] {
        let body = format!(
            r##"{style}<defs>
            <symbol id="panel" viewBox="0 0 60 40" {symbol_attrs}>
                <a href="https://example.com/symbol-overflow"><rect x="-20" y="-20" width="100" height="80" fill="red"/></a>
            </symbol></defs>
            <use href="#panel" x="40" y="30" width="60" height="40" {use_attrs}/>
            <rect x="160" y="80" width="20" height="20" fill="blue"/>"##
        );
        let pdf = render(200.0, 120.0, "", &body);
        pdf.assert_color([60.0, 50.0], RED);
        pdf.assert_color([30.0, 50.0], if clipped { WHITE } else { RED });
        pdf.assert_color([70.0, 80.0], if clipped { WHITE } else { RED });
        pdf.assert_color([170.0, 90.0], BLUE);
        pdf.assert_links(
            "symbol-overflow",
            &[if clipped {
                [40.0, 30.0, 100.0, 70.0]
            } else {
                [20.0, 10.0, 120.0, 90.0]
            }],
        );
    }
}

#[test]
fn symbol_instances_keep_independent_sizes_and_viewbox_fits() {
    for aspect in ["none", "xMidYMid meet", "xMidYMid slice"] {
        let body = format!(
            r##"<defs>
            <symbol id="panel" viewBox="10 20 80 40" preserveAspectRatio="{aspect}">
                <a href="https://example.com/sized-symbol"><rect x="-1000" y="-1000" width="2000" height="2000" fill="red"/></a>
                <rect x="46" y="36" width="8" height="8" fill="blue"/>
            </symbol></defs>
            <use href="#panel" x="20" y="20" width="120" height="60"/>
            <use href="#panel" x="200" y="20" width="60" height="80"/>
            <rect x="300" y="120" width="20" height="20" fill="#00ff00"/>"##
        );
        let pdf = render(360.0, 200.0, "", &body);
        pdf.assert_color([80.0, 50.0], BLUE);
        pdf.assert_color([230.0, 60.0], BLUE);
        pdf.assert_color(
            [230.0, 54.0],
            if aspect.ends_with("meet") { RED } else { BLUE },
        );
        pdf.assert_color(
            [224.0, 60.0],
            if aspect.ends_with("slice") { BLUE } else { RED },
        );
        pdf.assert_color([30.0, 30.0], RED);
        pdf.assert_color([210.0, 30.0], RED);
        pdf.assert_color([10.0, 50.0], WHITE);
        pdf.assert_color([270.0, 60.0], WHITE);
        pdf.assert_color([310.0, 130.0], GREEN);
        pdf.assert_links(
            "sized-symbol",
            &[[20.0, 20.0, 140.0, 80.0], [200.0, 20.0, 260.0, 100.0]],
        );
    }
}

#[test]
fn symbol_transform_precedes_viewbox_under_a_transformed_use() {
    // Use matrix * use x/y * symbol matrix yields
    // (.875*x + 34.5, .75*x + 1.25*y + 43.5) before the viewBox.
    // Its nonzero viewBox origin must affect descendants, never the viewport.
    let placed = |x, y| [0.875 * x + 34.5, 0.75 * x + 1.25 * y + 43.5];
    for symbol_transform in [
        "transform='matrix(1 .25 .5 1 3 7)'",
        "style='transform:matrix(1 .25 .5 1 3 7)'",
    ] {
        let body = format!(
            r##"<defs>
        <symbol id="skewed" viewBox="10 20 80 40" preserveAspectRatio="none"
            {symbol_transform}>
            <a href="https://example.com/transformed-symbol"><rect x="-1000" y="-1000" width="2000" height="2000" fill="red"/></a>
            <rect x="46" y="36" width="8" height="8" fill="blue"/>
            <a href="https://example.com/outside-symbol-polygon"><rect x="30" y="16" width="4" height="2" fill="#00ff00"/></a>
        </symbol></defs>
        <use href="#skewed" transform="matrix(1 .5 -.5 1 30 20)" x="10" y="10" width="80" height="40"/>
        <rect x="180" y="30" width="20" height="20" fill="#00ff00"/>"##
        );
        let pdf = render(300.0, 200.0, "", &body);
        pdf.assert_color(placed(40.0, 20.0), BLUE);
        pdf.assert_color(placed(10.0, 10.0), RED);
        // Outside the parallelogram, but still inside its bounding rectangle.
        pdf.assert_color(placed(20.0, -5.0), WHITE);
        pdf.assert_color(placed(60.0, 45.0), WHITE);
        pdf.assert_color([190.0, 40.0], GREEN);
        pdf.assert_links("transformed-symbol", &[[34.5, 43.5, 104.5, 153.5]]);
        pdf.assert_links("outside-symbol-polygon", &[]);
    }
}

#[test]
fn visible_children_and_symbols_preserve_ancestor_viewport_clips() {
    let pdf = render(
        200.0,
        120.0,
        "",
        r##"<defs>
        <symbol id="parent" viewBox="0 0 60 60">
            <svg x="40" width="60" height="60" overflow="visible">
                <a href="https://example.com/symbol-parent"><rect x="-100" y="-100" width="300" height="300" fill="red"/></a>
            </svg><rect width="10" height="10" fill="blue"/>
        </symbol></defs>
        <use href="#parent" x="20" y="20" width="60" height="60"/>
        <rect x="100" y="20" width="20" height="20" fill="#00ff00"/>"##,
    );
    pdf.assert_color([40.0, 50.0], RED);
    pdf.assert_color([70.0, 50.0], RED);
    pdf.assert_color([90.0, 50.0], WHITE);
    pdf.assert_color([25.0, 25.0], BLUE);
    pdf.assert_color([110.0, 30.0], GREEN);
    pdf.assert_links("symbol-parent", &[[20.0, 20.0, 80.0, 80.0]]);

    let pdf = render(
        200.0,
        120.0,
        "",
        r##"<defs>
        <symbol id="open" viewBox="0 0 60 60" overflow="visible">
            <a href="https://example.com/svg-parent"><rect x="-100" y="-100" width="300" height="300" fill="red"/></a>
        </symbol></defs>
        <svg x="20" y="20" width="60" height="60">
            <use href="#open" x="40" width="60" height="60"/>
        </svg><rect x="100" y="20" width="20" height="20" fill="blue"/>"##,
    );
    pdf.assert_color([40.0, 50.0], RED);
    pdf.assert_color([90.0, 50.0], WHITE);
    pdf.assert_color([110.0, 30.0], BLUE);
    pdf.assert_links("svg-parent", &[[20.0, 20.0, 80.0, 80.0]]);
}

#[test]
fn symbol_dimensions_and_depth_limits_restore_sibling_rendering() {
    let definition = r##"<defs><symbol id="sized" width="40" height="30" viewBox="0 0 40 30">
        <a href="https://example.com/symbol-bounds"><rect x="-50" y="-50" width="200" height="200" fill="red"/></a>
        </symbol><symbol id="invalid" viewBox="0 0 0 20"><rect width="100" height="100" fill="red"/></symbol></defs>"##;
    let body = format!(
        r##"{definition}
        <use href="#sized" x="20" y="20"/>
        <use href="#sized" x="80" y="20" width="auto" height="auto"/>
        <use href="#sized" x="140" y="20" width="20" height="15"/>
        <use href="#sized" x="10" y="80" width="0"/>
        <use href="#sized" x="70" y="80" height="-1"/>
        <use href="#sized" x="100" y="80" width="NaN"/>
        <use href="#sized" x="120" y="80" width="1e999"/>
        <use href="#invalid" x="140" y="80" width="20" height="20"/>
        <rect x="170" y="80" width="20" height="20" fill="blue"/>"##
    );
    let pdf = render(200.0, 120.0, "", &body);
    for point in [[30.0, 30.0], [90.0, 30.0], [150.0, 27.0]] {
        pdf.assert_color(point, RED);
    }
    pdf.assert_color([10.0, 30.0], WHITE);
    pdf.assert_color([50.0, 90.0], WHITE);
    pdf.assert_color([180.0, 90.0], BLUE);
    pdf.assert_links(
        "symbol-bounds",
        &[
            [20.0, 20.0, 60.0, 50.0],
            [80.0, 20.0, 120.0, 50.0],
            [140.0, 20.0, 160.0, 35.0],
        ],
    );

    // The instance's own viewport consumes a scope too. At the existing
    // 64-scope ceiling, suppress only that instance and retain later siblings.
    let body = format!(
        r##"{definition}{}<use href="#sized" x="20" y="20"/>{}
        <use href="#sized" x="100" y="20"/><rect x="170" y="80" width="20" height="20" fill="blue"/>"##,
        "<svg width='200' height='120'>".repeat(64),
        "</svg>".repeat(64)
    );
    let pdf = render(200.0, 120.0, "", &body);
    pdf.assert_color([30.0, 30.0], WHITE);
    pdf.assert_color([110.0, 30.0], RED);
    pdf.assert_color([180.0, 90.0], BLUE);
    pdf.assert_links("symbol-bounds", &[[100.0, 20.0, 140.0, 50.0]]);
}

#[test]
fn use_can_instance_svg_documents_with_their_own_position_and_dimensions() {
    // The graphic is defined once. The first use keeps its declared size,
    // the second overrides it and the third intentionally suppresses it.
    let pdf = render(
        300.0,
        200.0,
        "",
        r##"
        <defs><svg id="tile" x="10%" y="5%" width="40" height="20"
                viewBox="5 10 20 10" preserveAspectRatio="none">
            <a href="https://example.com/tile"><rect x="-100" y="-100" width="500" height="500" fill="red"/></a>
            <rect x="10" y="12" width="4" height="3" fill="blue"/>
        </svg></defs>
        <use href="#tile" x="10" y="20"/>
        <use href="#tile" x="100" y="50" width="80" height="60"/>
        <use href="#tile" x="10" y="120" width="0"/>
        <rect x="240" y="150" width="10" height="10" fill="#00ff00"/>"##,
    );
    pdf.assert_links(
        "tile",
        &[[40.0, 30.0, 80.0, 50.0], [130.0, 60.0, 210.0, 120.0]],
    );
    pdf.assert_color([54.0, 37.0], BLUE);
    pdf.assert_color([158.0, 80.0], BLUE);
    pdf.assert_color([41.0, 31.0], RED);
    pdf.assert_color([129.0, 61.0], WHITE);
    pdf.assert_color([51.0, 131.0], WHITE);
    pdf.assert_color([245.0, 155.0], GREEN);
}

#[test]
fn symbols_only_paint_when_instantiated_including_inside_reused_groups() {
    let pdf = render(
        200.0,
        120.0,
        "",
        r##"
        <symbol id="stamp" x="5" y="10" width="20" height="20">
            <a href="https://example.com/stamp"><rect width="20" height="20" fill="blue"/></a>
        </symbol>
        <defs><g id="panel">
            <symbol id="unused"><rect width="50" height="50" fill="red"/></symbol>
            <use href="#stamp" x="10"/>
        </g></defs>
        <use href="#panel" x="80" y="30"/>"##,
    );
    pdf.assert_color([10.0, 15.0], WHITE);
    pdf.assert_color([82.0, 32.0], WHITE);
    pdf.assert_color([100.0, 45.0], BLUE);
    pdf.assert_links("stamp", &[[95.0, 40.0, 115.0, 60.0]]);
}

#[test]
fn nested_uses_do_not_repaint_an_enclosing_svg_or_group() {
    let pdf = render(
        200.0,
        120.0,
        "",
        r##"<defs><svg id="frame" width="60" height="60">
            <a href="https://example.com/frame"><rect width="8" height="8" fill="blue"/></a>
            <use href="#leg"/>
        </svg><g id="leg">
            <a href="https://example.com/leg"><rect x="10" width="8" height="8" fill="red"/></a>
            <use href="#frame" x="20"/>
        </g></defs>
        <use href="#frame" x="20" y="30"/><use href="#frame" x="110" y="60"/>"##,
    );
    pdf.assert_links(
        "frame",
        &[[20.0, 30.0, 28.0, 38.0], [110.0, 60.0, 118.0, 68.0]],
    );
    pdf.assert_links(
        "leg",
        &[[30.0, 30.0, 38.0, 38.0], [120.0, 60.0, 128.0, 68.0]],
    );
    pdf.assert_color([43.0, 34.0], WHITE);
    pdf.assert_color([133.0, 64.0], WHITE);
}
