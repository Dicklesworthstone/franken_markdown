//! Working calendars must preserve authored dates, dependency boundaries and
//! visible task intervals across Mermaid's excluded-day conventions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::render_diagram_svg;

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

fn dates(svg: &str) -> Vec<(&str, &str, &str)> {
    elements(svg, "fmd-gantt-task")
        .into_iter()
        .map(|bar| {
            let end = attr(bar, "data-end");
            let render_end = if bar.contains(" data-render-end=") {
                attr(bar, "data-render-end")
            } else {
                end
            };
            (attr(bar, "data-start"), end, render_end)
        })
        .collect()
}

#[test]
fn excluded_dates_match_mermaid_task_and_successor_boundaries() {
    // The dates are the public Mermaid ganttDb.spec.ts exclusion examples.
    // Compare logical ends and visible ends separately: a trailing weekend
    // delays the next task without painting the preceding task through it.
    let source = concat!(
        "gantt\nexcludes weekends 2019-02-06,friday\n",
        "One :id1, 2019-02-01, 1d\nTwo :id2, after id1, 2d\n",
        "Three :id3, after id2, 7d\nFour :id4, 2019-02-01, 2019-02-20\n",
        "Five :id5, after id4, 1d\nSix :id6, 2019-02-13, 2d\n",
        "Seven :id7, after id6, 1d\n",
    );
    let svg = render_diagram_svg(source, "gantt").unwrap();
    assert_eq!(
        dates(&svg),
        [
            ("2019-02-01", "2019-02-04", "2019-02-02"),
            ("2019-02-04", "2019-02-07", "2019-02-06"),
            ("2019-02-07", "2019-02-20", "2019-02-20"),
            ("2019-02-01", "2019-02-20", "2019-02-20"),
            ("2019-02-20", "2019-02-21", "2019-02-21"),
            ("2019-02-13", "2019-02-18", "2019-02-15"),
            ("2019-02-18", "2019-02-19", "2019-02-19"),
        ]
    );
    assert!(svg.contains("Next start: 2019-02-04</text>"));
    assert!(svg.contains("Next task boundary: 2019-02-04."));
    assert!(svg.contains("2019-02-01 – 2019-02-02</text>"));
    assert_eq!(svg, render_diagram_svg(source, "mermaid").unwrap());
}

#[test]
fn inclusion_overrides_weekday_weekend_and_explicit_date_exclusions() {
    let source = concat!(
        "gantt\nexcludes weekends\nexcludes saturday,2026-01-03\n",
        "includes 2026-01-03\nincludes 2026-01-04\n",
        "Friday :a, 2026-01-02, 1d\nSaturday :after a, 1d\n",
    );
    let svg = render_diagram_svg(source, "gantt").unwrap();
    assert_eq!(
        dates(&svg),
        [
            ("2026-01-02", "2026-01-03", "2026-01-03"),
            ("2026-01-03", "2026-01-04", "2026-01-04"),
        ]
    );
    assert!(elements(&svg, "fmd-gantt-excluded").is_empty());
    // Calendar directives are global, including when they follow tasks.
    let reordered = concat!(
        "gantt\nFriday :a, 2026-01-02, 1d\nSaturday :after a, 1d\n",
        "includes 2026-01-04, 2026-01-03\n",
        "excludes weekends saturday 2026-01-03\n",
    );
    assert_eq!(svg, render_diagram_svg(reordered, "gantt").unwrap());
}

#[test]
fn friday_weekends_and_authored_weekend_starts_are_deterministic() {
    for (directive, start, end, visible) in [
        (
            "excludes weekends",
            "2024-02-29",
            "2024-03-01",
            "2024-03-01",
        ),
        (
            "excludes weekends\nweekend friday",
            "2024-02-29",
            "2024-03-03",
            "2024-03-01",
        ),
        (
            "weekend saturday\nexcludes weekends",
            "2024-02-29",
            "2024-03-01",
            "2024-03-01",
        ),
        (
            "excludes weekends",
            "2026-01-03",
            "2026-01-05",
            "2026-01-04",
        ),
        ("excludes tuesday", "0001-01-01", "0001-01-03", "0001-01-02"),
        ("excludes monday", "0001-01-01", "0001-01-02", "0001-01-02"),
    ] {
        let svg =
            render_diagram_svg(&format!("gantt\n{directive}\nTask :{start}, 1d"), "gantt").unwrap();
        assert_eq!(dates(&svg), [(start, end, visible)], "{directive}");
    }
}

#[test]
fn fixed_end_dates_until_deadlines_and_zero_day_milestones_stay_fixed() {
    let source = concat!(
        "gantt\nexcludes weekends,2026-01-05\n",
        "Fixed :fixed, 2026-01-02, 2026-01-04\n",
        "Deadline :2026-01-02, until gate\n",
        "Gate :milestone, gate, 2026-01-04, 0d\n",
        "Dependent :after fixed, 1d\n",
    );
    let svg = render_diagram_svg(source, "gantt").unwrap();
    assert_eq!(
        dates(&svg),
        [
            ("2026-01-02", "2026-01-04", "2026-01-04"),
            ("2026-01-02", "2026-01-04", "2026-01-04"),
            ("2026-01-04", "2026-01-06", "2026-01-05"),
        ]
    );
    let milestone = elements(&svg, "fmd-gantt-milestone")[0];
    assert_eq!(attr(milestone, "data-start"), "2026-01-04");
    assert_eq!(attr(milestone, "data-end"), "2026-01-04");
}

#[test]
fn excluded_bands_merge_and_inclusion_overrides_split_the_shading() {
    let source = concat!(
        "gantt\nexcludes weekends,2026-01-05\nincludes 2026-01-04\n",
        "Task :2026-01-02, 3d\n",
    );
    let svg = render_diagram_svg(source, "gantt").unwrap();
    let bands = elements(&svg, "fmd-gantt-excluded");
    let intervals: Vec<_> = bands
        .iter()
        .map(|band| (attr(band, "data-start"), attr(band, "data-end")))
        .collect();
    assert_eq!(
        intervals,
        [("2026-01-03", "2026-01-04"), ("2026-01-05", "2026-01-06")]
    );
    assert!(svg.contains("Shaded: excluded dates</text>"));
    let root = svg.lines().next().unwrap();
    let height: f32 = attr(root, "height").parse().unwrap();
    for band in bands {
        let x: f32 = attr(band, "x").parse().unwrap();
        let y: f32 = attr(band, "y").parse().unwrap();
        let w: f32 = attr(band, "width").parse().unwrap();
        let h: f32 = attr(band, "height").parse().unwrap();
        assert!(x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0);
        assert!(x + w <= 960.0 && y + h <= height);
    }
}

#[test]
fn entirely_excluded_calendars_terminate_and_inclusions_can_supply_workdays() {
    let excluded = "excludes monday,tuesday,wednesday,thursday,friday,saturday,sunday";
    assert!(
        render_diagram_svg(&format!("gantt\n{excluded}\nTask :2026-01-01, 1d"), "gantt").is_none()
    );
    let rescued = format!("gantt\n{excluded}\nincludes 2026-01-02\nTask :2026-01-01, 1d");
    let svg = render_diagram_svg(&rescued, "gantt").unwrap();
    assert_eq!(dates(&svg), [("2026-01-01", "2026-01-02", "2026-01-02")]);
    assert!(render_diagram_svg(&format!("{rescued}\nNext :1d"), "gantt").is_none());
    assert!(
        render_diagram_svg(
            &format!("gantt\n{excluded}\nFixed :2026-01-01, 2026-01-02"),
            "gantt"
        )
        .is_some()
    );
}

#[test]
fn rule_band_date_and_duration_limits_preserve_the_complete_source() {
    let exact = format!(
        "gantt\nexcludes {}\nTask :2026-01-01, 1d",
        "monday ".repeat(512)
    );
    assert!(render_diagram_svg(&exact, "gantt").is_some());
    assert!(render_diagram_svg(&(exact + "\nincludes 2026-01-02"), "gantt").is_none());
    let exact_bands = "gantt\nexcludes weekends\nTask :2026-01-05, 2035-10-29";
    let svg = render_diagram_svg(exact_bands, "gantt").unwrap();
    assert_eq!(elements(&svg, "fmd-gantt-excluded").len(), 512);
    assert!(
        render_diagram_svg(&exact_bands.replace("2035-10-29", "2035-11-05"), "gantt").is_none()
    );
    for source in [
        "gantt\nexcludes weekends\nTask :9999-12-30, 2d",
        "gantt\nexcludes weekends\nTask :2026-01-01, 36600d",
        "gantt\nexcludes 2026-02-29\nTask :2026-01-01, 1d",
        "gantt\nexcludes weekdays\nTask :2026-01-01, 1d",
        "gantt\nexcludes\nTask :2026-01-01, 1d",
        "gantt\nincludes monday\nTask :2026-01-01, 1d",
        "gantt\nweekend sunday\nTask :2026-01-01, 1d",
        "gantt\nweekend friday\nweekend saturday\nTask :2026-01-01, 1d",
    ] {
        assert!(render_diagram_svg(source, "gantt").is_none(), "{source}");
    }
}

#[test]
fn no_effect_calendar_rules_preserve_existing_figure_bytes() {
    let source = "gantt\nTask :2026-01-01, 1d\nNext :2d";
    let svg = render_diagram_svg(source, "gantt").unwrap();
    for rule in [
        "weekend friday",
        "includes 2026-01-03",
        "excludes 2027-01-01",
        "excludes weekends\nincludes 2026-01-03,2026-01-04",
    ] {
        assert_eq!(
            svg,
            render_diagram_svg(&format!("{source}\n{rule}"), "gantt").unwrap(),
            "{rule}"
        );
    }
    for newline in ["\r", "\r\n"] {
        let with_rules = format!("{source}\nexcludes weekends");
        assert_eq!(
            render_diagram_svg(&with_rules, "gantt"),
            render_diagram_svg(&with_rules.replace('\n', newline), "gantt")
        );
    }
}
