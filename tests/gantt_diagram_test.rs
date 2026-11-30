//! Calendar semantics and bounded Gantt geometry through the public compiler.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{is_diagram_code, render_diagram_svg};

const PLAN: &str = concat!(
    "%% Fixed source dates\ngantt\ntitle Release & delivery\n",
    "dateFormat YYYY-MM-DD\naxisFormat %Y-%m-%d\ntodayMarker off\n",
    "section Preparation\nDesign :done, design, 2026-11-01, 3d\n",
    "Build :active, build, after design, 1w\nReview :crit, review, 2026-11-08, 4d\n",
    "section Delivery\nQualify :qa, after build review, 2d\n",
    "Release :milestone, release, after qa, 0d\n",
);

fn attr<'a>(element: &'a str, name: &str) -> &'a str {
    element
        .split_once(&format!(" {name}=\""))
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
}
fn elements<'a>(svg: &'a str, class: &str) -> Vec<&'a str> {
    let class = format!("class=\"{class}\"");
    svg.lines().filter(|line| line.contains(&class)).collect()
}
fn num(element: &str, name: &str) -> f32 {
    attr(element, name).parse().unwrap()
}

#[test]
fn complete_schedule_and_all_entry_points_preserve_dates_sections_and_status() {
    let svg = render_diagram_svg(PLAN, "mermaid").unwrap();
    assert_eq!(svg, render_diagram_svg(PLAN, "gantt").unwrap());
    assert_eq!(svg, render_diagram_svg(PLAN, "").unwrap());
    assert!(is_diagram_code(PLAN, ""));
    assert!(is_diagram_code("invalid", "gantt"));
    assert!(svg.contains("<title>Release &amp; delivery</title>"));
    let bars = elements(&svg, "fmd-gantt-task");
    let dates: Vec<_> = bars
        .iter()
        .map(|bar| (attr(bar, "data-start"), attr(bar, "data-end")))
        .collect();
    assert_eq!(
        dates,
        [
            ("2026-11-01", "2026-11-04"),
            ("2026-11-04", "2026-11-11"),
            ("2026-11-08", "2026-11-12"),
            ("2026-11-12", "2026-11-14")
        ]
    );
    assert_eq!(attr(bars[0], "fill"), "#57606a");
    assert_eq!(attr(bars[1], "fill"), "#0f766e");
    assert_eq!(attr(bars[2], "fill"), "#be123c");
    assert_eq!(elements(&svg, "fmd-gantt-section").len(), 2);
    let milestone = elements(&svg, "fmd-gantt-milestone")[0];
    assert_eq!(attr(milestone, "data-start"), "2026-11-14");
    assert_eq!(attr(milestone, "data-end"), "2026-11-14");
}

#[test]
fn implicit_and_forward_until_dependencies_use_real_calendar_days() {
    let svg = render_diagram_svg("gantt\nWaiting :2024-02-28, until delivery\nLeap :2024-02-28, 2d\nNext :1d\nsection Final\nDelivery :milestone, delivery, 2024-03-10, 0d", "gantt").unwrap();
    let dates: Vec<_> = elements(&svg, "fmd-gantt-task")
        .iter()
        .map(|bar| (attr(bar, "data-start"), attr(bar, "data-end")))
        .collect();
    assert_eq!(
        dates,
        [
            ("2024-02-28", "2024-03-10"),
            ("2024-02-28", "2024-03-01"),
            ("2024-03-01", "2024-03-02")
        ]
    );
}

#[test]
fn until_dependencies_resolve_endpoints_without_inventing_whole_task_cycles() {
    let svg = render_diagram_svg(
        concat!(
            "gantt\nDiscovery :a, 2026-01-01, until b\n",
            "Build :b, 2026-01-05, until c\n",
            "Release :c, after a gate, 1d\nApproval :gate, 2026-01-01, 10d",
        ),
        "gantt",
    )
    .unwrap();
    let dates: Vec<_> = elements(&svg, "fmd-gantt-task")
        .iter()
        .map(|bar| (attr(bar, "data-start"), attr(bar, "data-end")))
        .collect();
    assert_eq!(
        dates,
        [
            ("2026-01-01", "2026-01-05"),
            ("2026-01-05", "2026-01-11"),
            ("2026-01-11", "2026-01-12"),
            ("2026-01-01", "2026-01-11"),
        ]
    );
}

#[test]
fn every_combination_of_task_statuses_remains_visibly_distinguishable() {
    let mut seen = std::collections::BTreeSet::new();
    for bits in 0..16 {
        let tags: String = ["done", "active", "crit", "milestone"]
            .iter()
            .enumerate()
            .filter(|(index, _)| bits & (1 << index) != 0)
            .map(|(_, tag)| format!("{tag}, "))
            .collect();
        let svg = render_diagram_svg(
            &format!("gantt\nsection Work\nTask :{tags}2026-01-01, 1d"),
            "gantt",
        )
        .unwrap();
        let statuses = elements(&svg, "fmd-gantt-task-status").join("\n");
        assert!(
            seen.insert(statuses.clone()),
            "status combination {bits} was lost"
        );
        for (mask, name) in [
            (1, "Done"),
            (2, "Active"),
            (4, "Critical"),
            (8, "Milestone"),
        ] {
            assert_eq!(statuses.contains(name), bits & mask != 0);
        }
    }
}

#[test]
fn milestones_use_interval_midpoints_and_single_date_canvases_remain_finite() {
    let svg = render_diagram_svg(
        "gantt\nInterval :2026-01-01, 4d\nMiddle :milestone, 2026-01-01, 4d",
        "gantt",
    )
    .unwrap();
    let bar = elements(&svg, "fmd-gantt-task")[0];
    let marker = elements(&svg, "fmd-gantt-milestone")[0];
    let midpoint: f32 = attr(marker, "points")
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!((midpoint - num(bar, "x") - num(bar, "width") / 2.0).abs() < 0.1);
    let zero = render_diagram_svg("gantt\nLaunch :milestone, 2026-01-01, 0d", "gantt").unwrap();
    assert_eq!(elements(&zero, "fmd-gantt-milestone").len(), 1);
    assert_eq!(elements(&zero, "fmd-gantt-grid").len(), 1);
    assert!(!zero.contains("NaN") && !zero.contains("inf"));
}

#[test]
fn long_unicode_labels_and_complete_shapes_fit_the_canvas() {
    let long = "Measured😀e\u{0301}".repeat(12);
    let svg = render_diagram_svg(
        &format!(
            "gantt\ntitle {long}\nsection {long}\n{long} :2026-01-01, 2d\nShort :2026-01-02, 1d"
        ),
        "gantt",
    )
    .unwrap();
    let root = svg.lines().next().unwrap();
    let (width, height) = (num(root, "width"), num(root, "height"));
    for rect in svg.lines().filter(|line| line.starts_with("<rect ")) {
        assert!(num(rect, "x") >= 0.0 && num(rect, "y") >= 0.0);
        assert!(num(rect, "width") > 0.0 && num(rect, "height") > 0.0);
        assert!(num(rect, "x") + num(rect, "width") <= width);
        assert!(num(rect, "y") + num(rect, "height") <= height);
    }
    for text in svg.lines().filter(|line| line.starts_with("<text ")) {
        assert!(num(text, "x") >= 0.0 && num(text, "x") <= width);
        assert!(num(text, "y") > 0.0 && num(text, "y") < height);
        assert!(!text.contains(">\u{0301}"));
    }
    let labels: String = elements(&svg, "fmd-gantt-task-label")
        .iter()
        .map(|line| {
            line.split_once('>')
                .unwrap()
                .1
                .strip_suffix("</text>")
                .unwrap()
        })
        .collect();
    assert_eq!(labels, format!("{long}Short"));
    let bars = elements(&svg, "fmd-gantt-task");
    assert!(num(bars[0], "y") + num(bars[0], "height") < num(bars[1], "y"));
}

#[test]
fn labels_remain_plain_text_and_all_newline_conventions_agree() {
    let source = "gantt\ntitle </title><script>bad</script>\nsection A &amp; B\nSay #58; &lt;img&gt;<br>Again :2026-01-01, 1d\n";
    let svg = render_diagram_svg(source, "gantt").unwrap();
    assert_eq!(svg.matches("<svg ").count(), 1);
    assert!(!svg.contains("<script>") && !svg.contains("<img>") && !svg.contains("href="));
    assert!(svg.contains("&lt;script&gt;bad&lt;/script&gt;"));
    assert!(svg.contains(">Say : &lt;img&gt;</text>"));
    assert!(svg.contains(">Again</text>"));
    for newline in ["\r\n", "\r"] {
        assert_eq!(
            svg,
            render_diagram_svg(&source.replace('\n', newline), "gantt").unwrap()
        );
    }
}

#[test]
fn malformed_or_unsupported_schedules_preserve_the_whole_fence() {
    for source in [
        "gantt",
        "gantt LR\nTask :2026-01-01, 1d",
        "gantt\nTask :1d",
        "gantt\nTask :2026-02-29, 1d",
        "gantt\nTask :2026-01-01, 1.5d",
        "gantt\nTask :2026-01-01, 24h",
        "gantt\nTask :2026-01-02, 2026-01-01",
        "gantt\nTask :2026-01-01, 0d",
        "gantt\nTask :2026-01-01, 1d\nexcludes weekends",
        "gantt\ndateFormat DD-MM-YYYY\nTask :01-01-2026, 1d",
        "gantt\naxisFormat %H:%M\nTask :2026-01-01, 1d",
        "gantt\ntodayMarker stroke:red\nTask :2026-01-01, 1d",
        "gantt\nTask :2026-01-01, 1d\nclick Task href https://example.com",
        "gantt\nsection Empty\nsection Next\nTask :2026-01-01, 1d",
        "gantt\nTask :2026-01-01, 1d\nsection Empty",
        "gantt\nTask :a, after b, 1d\nOther :b, after a, 1d",
        "gantt\nTask :after unknown, 1d",
        "gantt\nTask :a, 2026-01-01, 1d\nOther :a, 2026-01-02, 1d",
        "gantt\nTask :done, done, 2026-01-01, 1d",
        "gantt\nTask :vert, 2026-01-01, 0d",
        "%%{init: {}}%%\ngantt\nTask :2026-01-01, 1d",
        "gantt\nTask :2026-01-01, 1d\nunknown directive",
    ] {
        assert!(render_diagram_svg(source, "gantt").is_none(), "{source}");
        assert!(render_diagram_svg(source, "mermaid").is_none(), "{source}");
    }
}

#[test]
fn task_section_dependency_label_and_source_limits_refuse_excess_completely() {
    let tasks: String = (0..128)
        .map(|i| format!("Task{i} :2026-01-01, 1d\n"))
        .collect();
    let svg = render_diagram_svg(&format!("gantt\n{tasks}"), "gantt").unwrap();
    assert_eq!(elements(&svg, "fmd-gantt-task").len(), 128);
    assert!(render_diagram_svg(&format!("gantt\n{tasks}Extra :2026-01-01, 1d"), "gantt").is_none());
    let sections: String = (0..32)
        .map(|i| format!("section {i}\nTask :2026-01-01, 1d\n"))
        .collect();
    assert!(render_diagram_svg(&format!("gantt\n{sections}"), "gantt").is_some());
    assert!(
        render_diagram_svg(
            &format!("gantt\n{sections}section Extra\nTask :2026-01-01, 1d"),
            "gantt"
        )
        .is_none()
    );
    assert!(
        render_diagram_svg(
            &format!("gantt\n{} :2026-01-01, 1d", "x".repeat(1025)),
            "gantt"
        )
        .is_none()
    );
    let prefix = "gantt\nTask :2026-01-01, 1d\n%%";
    let exact = format!("{prefix}{}", "x".repeat(64 * 1024 - prefix.len()));
    assert!(render_diagram_svg(&exact, "gantt").is_some());
    assert!(render_diagram_svg(&(exact + "x"), "gantt").is_none());
    assert!(
        render_diagram_svg(
            &format!(
                "gantt\nA :a, 2026-01-01, 1d\nB :after {}, 1d",
                "a ".repeat(513)
            ),
            "gantt"
        )
        .is_none()
    );
}

#[test]
fn explicit_other_dialects_and_similar_headers_retain_ownership() {
    for language in [
        "timeline",
        "flowchart",
        "sequence",
        "pie",
        "state",
        "class",
        "er",
    ] {
        assert!(render_diagram_svg(PLAN, language).is_none(), "{language}");
    }
    assert!(!is_diagram_code("gantts\nTask :2026-01-01, 1d", ""));
    assert!(render_diagram_svg("flowchart LR\ngantt --> release", "flowchart").is_some());
}
