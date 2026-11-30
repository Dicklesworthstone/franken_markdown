//! Deterministic, bounded Mermaid Gantt charts with working calendars.
//!
//! Resolve the complete dependency graph before drawing. An unsupported date
//! grammar, missing/cyclic dependency or limit preserves the entire code fence;
//! no task is omitted and the wall clock never supplies a missing start date.

use std::collections::{BTreeMap, BTreeSet};

use super::timeline::{Text, label};
use super::{SvgNum, escape_svg_text};

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_TASKS: usize = 128;
const MAX_SECTIONS: usize = 32;
const MAX_DEPENDENCIES: usize = 512;
const MAX_CALENDAR_RULES: usize = 512;
const MAX_CALENDAR_BANDS: usize = 512;
const MAX_DAYS: u32 = 36_600;
const MAX_DATE: u32 = 3_652_058; // 9999-12-31, with 0001-01-01 at zero.
const WIDTH: f32 = 960.0;
const LEFT: f32 = 304.0;
const PLOT: f32 = 616.0;
const COLORS: [&str; 6] = [
    "#2563eb", "#0f766e", "#7e22ce", "#b45309", "#0369a1", "#be123c",
];

enum Start {
    Date(u32),
    After(Vec<String>),
    Previous,
}

enum End {
    Date(u32),
    Days(u32),
    Until(String),
}

#[derive(Default)]
struct Tags {
    done: bool,
    active: bool,
    critical: bool,
    milestone: bool,
}

impl Tags {
    fn description(&self) -> String {
        [
            (self.done, "Done"),
            (self.active, "Active"),
            (self.critical, "Critical"),
            (self.milestone, "Milestone"),
        ]
        .into_iter()
        .filter_map(|(present, name)| present.then_some(name))
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

struct Task {
    label: String,
    id: Option<String>,
    start: Start,
    end: End,
    tags: Tags,
    section: usize,
}

struct Chart {
    title: Option<String>,
    sections: Vec<Option<String>>,
    tasks: Vec<Task>,
    calendar: Calendar,
}

#[derive(Default)]
struct Calendar {
    weekdays: u8,
    weekends: bool,
    weekend_start: Option<u8>,
    excluded: BTreeSet<u32>,
    included: BTreeSet<u32>,
    rules: usize,
}
impl Calendar {
    fn add(&mut self, source: &str, include: bool) -> Option<()> {
        let mut found = false;
        for token in source
            .split(|ch: char| ch == ',' || ch.is_whitespace())
            .filter(|token| !token.is_empty())
        {
            found = true;
            self.rules += 1;
            if self.rules > MAX_CALENDAR_RULES {
                return None;
            }
            if let Some(day) = date(token) {
                if include {
                    self.included.insert(day);
                } else {
                    self.excluded.insert(day);
                }
            } else if include {
                return None;
            } else if token == "weekends" {
                self.weekends = true;
            } else {
                let weekday = match token {
                    "monday" => 0,
                    "tuesday" => 1,
                    "wednesday" => 2,
                    "thursday" => 3,
                    "friday" => 4,
                    "saturday" => 5,
                    "sunday" => 6,
                    _ => return None,
                };
                self.weekdays |= 1 << weekday;
            }
        }
        found.then_some(())
    }
    fn excludes(&self, day: u32) -> bool {
        if self.included.contains(&day) {
            return false;
        }
        // 0001-01-01 was a Monday. No locale, timezone or wall clock participates.
        let weekday = (day % 7) as u8;
        let weekend = self.weekend_start.unwrap_or(5);
        self.weekdays & (1 << weekday) != 0
            || self.weekends && (weekday == weekend || weekday == weekend + 1)
            || self.excluded.contains(&day)
    }
    fn has_exclusions(&self) -> bool {
        self.weekdays != 0 || self.weekends || !self.excluded.is_empty()
    }
    /// Count admitted day boundaries after the authored start. A trailing run
    /// of excluded dates delays successors, but the painted bar ends before
    /// that gap. This keeps a Friday one-day task separate from its Monday
    /// successor, while an internal weekend still extends one continuous bar.
    fn finish(&self, start: u32, days: u32) -> Option<(u32, u32)> {
        if days == 0 || !self.has_exclusions() {
            let end = start.checked_add(days).filter(|&day| day <= MAX_DATE)?;
            return Some((end, end));
        }
        let mut remaining = days;
        let mut gap = None;
        // Explicit finite horizon even when every weekday is excluded. Never
        // search indefinitely for a workday, or extend beyond the chart budget.
        for offset in 1..=MAX_DAYS {
            let day = start.checked_add(offset).filter(|&day| day <= MAX_DATE)?;
            if self.excludes(day) {
                gap.get_or_insert(day);
            } else {
                remaining -= 1;
                if remaining == 0 {
                    return Some((day, gap.unwrap_or(day)));
                }
                gap = None;
            }
        }
        None
    }
    fn bands(&self, first: u32, last: u32) -> Option<Vec<(u32, u32)>> {
        let mut bands = Vec::new();
        if !self.has_exclusions() {
            return Some(bands);
        }
        let mut begin = None;
        for day in first..last {
            if self.excludes(day) {
                begin.get_or_insert(day);
            } else if let Some(start) = begin.take() {
                bands.push((start, day));
                if bands.len() > MAX_CALENDAR_BANDS {
                    return None;
                }
            }
        }
        if let Some(start) = begin {
            bands.push((start, last));
        }
        (bands.len() <= MAX_CALENDAR_BANDS).then_some(bands)
    }
}

fn keyword<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(word)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim_start())
}

pub(super) fn is_header(line: &str) -> bool {
    keyword(line, "gantt").is_some()
}

fn leap(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn year_start(year: u32) -> u32 {
    let previous = year - 1;
    previous * 365 + previous / 4 - previous / 100 + previous / 400
}

fn month_days(year: u32, month: u32) -> u32 {
    match month {
        2 => {
            if leap(year) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn date(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, b)| i != 4 && i != 7 && !b.is_ascii_digit())
    {
        return None;
    }
    let year: u32 = text[..4].parse().ok()?;
    let month: u32 = text[5..7].parse().ok()?;
    let day: u32 = text[8..].parse().ok()?;
    if year == 0 || !(1..=12).contains(&month) || day == 0 || day > month_days(year, month) {
        return None;
    }
    Some(year_start(year) + (1..month).map(|m| month_days(year, m)).sum::<u32>() + day - 1)
}

fn date_text(day: u32) -> String {
    let (mut low, mut high) = (1, 10_000);
    while low + 1 < high {
        let middle = (low + high) / 2;
        if year_start(middle) <= day {
            low = middle;
        } else {
            high = middle;
        }
    }
    let mut remainder = day - year_start(low);
    let mut month = 1;
    while remainder >= month_days(low, month) {
        remainder -= month_days(low, month);
        month += 1;
    }
    format!("{low:04}-{month:02}-{:02}", remainder + 1)
}

fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn start(text: &str, dependencies: &mut usize) -> Option<Start> {
    if let Some(day) = date(text) {
        return Some(Start::Date(day));
    }
    let ids = keyword(text, "after")?
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if ids.is_empty() || ids.iter().any(|id| !identifier(id)) {
        return None;
    }
    *dependencies = dependencies.checked_add(ids.len())?;
    (*dependencies <= MAX_DEPENDENCIES).then_some(Start::After(ids))
}

fn end(text: &str, dependencies: &mut usize) -> Option<End> {
    if let Some(day) = date(text) {
        return Some(End::Date(day));
    }
    if let Some(id) = keyword(text, "until") {
        if !identifier(id) {
            return None;
        }
        *dependencies = dependencies.checked_add(1)?;
        return (*dependencies <= MAX_DEPENDENCIES).then(|| End::Until(id.to_owned()));
    }
    let (number, scale) = if let Some(days) = text.strip_suffix('d') {
        (days, 1)
    } else {
        (text.strip_suffix('w')?, 7)
    };
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let days = number.parse::<u32>().ok()?.checked_mul(scale)?;
    (days <= MAX_DAYS).then_some(End::Days(days))
}

fn parse(source: &str) -> Option<Chart> {
    if source.len() > MAX_SOURCE_BYTES
        || source.chars().any(|ch| {
            (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
                || matches!(ch, '\u{fffe}' | '\u{ffff}')
        })
    {
        return None;
    }
    let mut lines = source
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty() && (!line.starts_with("%%") || line.starts_with("%%{")));
    if lines.next()? != "gantt" {
        return None;
    }
    let mut chart = Chart {
        title: None,
        sections: vec![None],
        tasks: Vec::new(),
        calendar: Calendar::default(),
    };
    let mut dependencies = 0;
    let mut date_format = false;
    let mut axis_format = false;
    let mut today_marker = false;
    let mut section_has_task = true;
    let mut ids = BTreeMap::new();
    for line in lines {
        if let Some(value) = keyword(line, "title") {
            if chart.title.is_some() || !chart.tasks.is_empty() {
                return None;
            }
            chart.title = Some(label(value)?);
        } else if let Some(value) = keyword(line, "dateFormat") {
            if date_format || !chart.tasks.is_empty() || value != "YYYY-MM-DD" {
                return None;
            }
            date_format = true;
        } else if let Some(value) = keyword(line, "axisFormat") {
            if axis_format || !chart.tasks.is_empty() || value != "%Y-%m-%d" {
                return None;
            }
            axis_format = true;
        } else if let Some(value) = keyword(line, "todayMarker") {
            if today_marker || !chart.tasks.is_empty() || value != "off" {
                return None;
            }
            today_marker = true;
        } else if let Some(value) = keyword(line, "excludes") {
            chart.calendar.add(value, false)?;
        } else if let Some(value) = keyword(line, "includes") {
            chart.calendar.add(value, true)?;
        } else if let Some(value) = keyword(line, "weekend") {
            if chart.calendar.weekend_start.is_some() {
                return None;
            }
            chart.calendar.weekend_start = Some(match value {
                "friday" => 4,
                "saturday" => 5,
                _ => return None,
            });
        } else if let Some(value) = keyword(line, "section") {
            if !section_has_task || chart.sections.len() > MAX_SECTIONS {
                return None;
            }
            chart.sections.push(Some(label(value)?));
            section_has_task = false;
        } else {
            if chart.tasks.len() == MAX_TASKS {
                return None;
            }
            let (name, metadata) = line.split_once(':')?;
            let mut fields = metadata.split(',').map(str::trim).collect::<Vec<_>>();
            if fields.len() > 7 || fields.iter().any(|field| field.is_empty()) {
                return None;
            }
            let mut tags = Tags::default();
            let mut consumed = 0;
            for field in &fields {
                let flag = match *field {
                    "done" => &mut tags.done,
                    "active" => &mut tags.active,
                    "crit" => &mut tags.critical,
                    "milestone" => &mut tags.milestone,
                    _ => break,
                };
                if *flag {
                    return None;
                }
                *flag = true;
                consumed += 1;
            }
            fields.drain(..consumed);
            let (id, start, end) = match fields.as_slice() {
                [finish] => (None, Start::Previous, end(finish, &mut dependencies)?),
                [begin, finish] => (
                    None,
                    start(begin, &mut dependencies)?,
                    end(finish, &mut dependencies)?,
                ),
                [id, begin, finish] if identifier(id) => {
                    if ids.insert((*id).to_owned(), chart.tasks.len()).is_some() {
                        return None;
                    }
                    (
                        Some((*id).to_owned()),
                        start(begin, &mut dependencies)?,
                        end(finish, &mut dependencies)?,
                    )
                }
                _ => return None,
            };
            chart.tasks.push(Task {
                label: label(name.trim())?,
                id,
                start,
                end,
                tags,
                section: chart.sections.len() - 1,
            });
            section_has_task = true;
        }
    }
    (!chart.tasks.is_empty() && section_has_task).then_some(chart)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Interval {
    start: u32,
    end: u32,
    render_end: u32,
}

fn schedule(chart: &Chart) -> Option<Vec<Interval>> {
    let ids: BTreeMap<&str, usize> = chart
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(index, task)| task.id.as_deref().map(|id| (id, index)))
        .collect();
    // Validate all references before resolving, including forward references.
    for (index, task) in chart.tasks.iter().enumerate() {
        match &task.start {
            Start::After(names) if names.iter().any(|id| !ids.contains_key(id.as_str())) => {
                return None;
            }
            Start::Previous if index == 0 => return None,
            _ => {}
        }
        if let End::Until(id) = &task.end
            && !ids.contains_key(id.as_str())
        {
            return None;
        }
    }
    // A dependency owns one endpoint, not necessarily the whole target task.
    // In particular `until b` can use b's authored start before b's own end is
    // known. Resolving whole intervals invents cycles in valid schedules.
    let mut starts: Vec<Option<u32>> = vec![None; chart.tasks.len()];
    let mut ends: Vec<Option<u32>> = vec![None; chart.tasks.len()];
    let mut render_ends: Vec<Option<u32>> = vec![None; chart.tasks.len()];
    for _ in 0..chart.tasks.len() * 2 {
        let mut progress = false;
        for (index, task) in chart.tasks.iter().enumerate() {
            if starts[index].is_none() {
                starts[index] = match &task.start {
                    Start::Date(day) => Some(*day),
                    Start::Previous => index.checked_sub(1).and_then(|i| ends[i]),
                    Start::After(names) => {
                        let mut latest = Some(0);
                        for id in names {
                            latest = latest
                                .zip(ends[*ids.get(id.as_str())?])
                                .map(|(last, end)| last.max(end));
                        }
                        latest
                    }
                };
                progress |= starts[index].is_some();
            }
            if ends[index].is_none() {
                let interval_end = match &task.end {
                    // Authored end dates and until deadlines remain fixed;
                    // only a duration promises a number of admitted days.
                    End::Date(day) => Some((*day, *day)),
                    End::Days(days) => match starts[index] {
                        Some(start) => Some(chart.calendar.finish(start, *days)?),
                        None => None,
                    },
                    End::Until(id) => starts[*ids.get(id.as_str())?].map(|day| (day, day)),
                };
                if let Some((end, render_end)) = interval_end {
                    ends[index] = Some(end);
                    render_ends[index] = Some(render_end);
                }
                progress |= ends[index].is_some();
            }
            if let (Some(start), Some(end)) = (starts[index], ends[index])
                && (end > MAX_DATE || end < start || (end == start && !task.tags.milestone))
            {
                return None;
            }
        }
        if starts.iter().chain(&ends).all(Option::is_some) {
            break;
        }
        if !progress {
            return None;
        }
    }
    starts
        .into_iter()
        .zip(ends)
        .zip(render_ends)
        .map(|((start, end), render_end)| {
            Some(Interval {
                start: start?,
                end: end?,
                render_end: render_end?,
            })
        })
        .collect()
}

pub(super) fn render(source: &str) -> Option<String> {
    let chart = parse(source)?;
    let schedule = schedule(&chart)?;
    let first = schedule.iter().map(|time| time.start).min()?;
    let last = schedule.iter().map(|time| time.end).max()?;
    let span = last - first;
    if span > MAX_DAYS {
        return None;
    }
    let calendar_bands = chart.calendar.bands(first, last)?;
    let mut budget = 2048;
    let title = Text::new(
        chart.title.as_deref().unwrap_or("Project schedule"),
        20.0,
        WIDTH - 48.0,
        &mut budget,
    )?;
    let labels = chart
        .tasks
        .iter()
        .map(|task| Text::new(&task.label, 13.0, LEFT - 64.0, &mut budget))
        .collect::<Option<Vec<_>>>()?;
    let statuses = chart
        .tasks
        .iter()
        .zip(&schedule)
        .map(|(task, time)| {
            let mut text = task.tags.description();
            if time.render_end != time.end {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("Next start: {}", date_text(time.end)));
            }
            if text.is_empty() {
                Some(None)
            } else {
                Text::new(&text, 10.0, LEFT - 64.0, &mut budget).map(Some)
            }
        })
        .collect::<Option<Vec<_>>>()?;
    let sections = chart
        .sections
        .iter()
        .map(|name| match name {
            Some(name) => Text::new(name, 14.0, WIDTH - 72.0, &mut budget).map(Some),
            None => Some(None),
        })
        .collect::<Option<Vec<_>>>()?;
    let top = 24.0 + title.height() + 40.0 + if calendar_bands.is_empty() { 0.0 } else { 18.0 };
    let mut y = top;
    let mut rows = Vec::with_capacity(labels.len());
    let mut section_rows = Vec::new();
    let mut previous_section = None;
    for ((task, label), status) in chart.tasks.iter().zip(&labels).zip(&statuses) {
        if previous_section != Some(task.section) {
            if let Some(section) = &sections[task.section] {
                section_rows.push((task.section, y));
                y += section.height() + 16.0;
            }
            previous_section = Some(task.section);
        }
        let height = (label.height() + status.as_ref().map_or(0.0, Text::height) + 24.0).max(48.0);
        rows.push((y, height));
        y += height;
    }
    let height = y + 44.0;
    if height > 16_384.0 || f64::from(WIDTH) * f64::from(height.ceil()) > 100_000_000.0 {
        return None;
    }
    let x = |day: f64| LEFT + ((day - f64::from(first)) / f64::from(span.max(1))) as f32 * PLOT;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 960 {}\" width=\"960\" height=\"{}\" class=\"fmd-diagram fmd-gantt\" role=\"img\" xml:space=\"preserve\">\n<title>{}</title>\n<desc>",
        SvgNum(height),
        SvgNum(height),
        escape_svg_text(chart.title.as_deref().unwrap_or("Gantt chart"))
    );
    for (task, time) in chart.tasks.iter().zip(&schedule) {
        let status = task.tags.description();
        svg.push_str(&format!(
            "{}: {} to {}{}. ",
            escape_svg_text(&task.label.replace('\n', " ")),
            date_text(time.start),
            date_text(time.render_end),
            if status.is_empty() {
                String::new()
            } else {
                format!(" ({status})")
            }
        ));
        if time.render_end != time.end {
            svg.push_str(&format!("Next task boundary: {}. ", date_text(time.end)));
        }
    }
    svg.push_str("</desc>\n<style>.fmd-gantt text{font-family:Arial,Helvetica,sans-serif;fill:#1f2328}.fmd-gantt .fmd-gantt-title,.fmd-gantt .fmd-gantt-section-label{font-weight:600}</style>\n");
    svg.push_str(&format!(
        "<rect x=\"12\" y=\"12\" width=\"936\" height=\"{}\" rx=\"8\" fill=\"#ffffff\"/>\n",
        SvgNum(height - 24.0)
    ));
    title.draw(&mut svg, 24.0, 24.0, "fmd-gantt-title", "start");
    if !calendar_bands.is_empty() {
        svg.push_str(&format!("<text x=\"32\" y=\"{}\" font-size=\"10\" class=\"fmd-gantt-calendar-label\">Shaded: excluded dates</text>\n", SvgNum(24.0 + title.height() + 18.0)));
        for (begin, end) in calendar_bands {
            let at = x(f64::from(begin));
            svg.push_str(&format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#f1f3f5\" class=\"fmd-gantt-excluded\" data-start=\"{}\" data-end=\"{}\"/>\n", SvgNum(at), SvgNum(top - 10.0), SvgNum((x(f64::from(end)) - at).max(0.1)), SvgNum(y - top + 10.0), date_text(begin), date_text(end)));
        }
    }
    // At most five calendar ticks: every date is authored or derived from it.
    let ticks = span.min(4);
    for index in 0..=ticks {
        let day = first + if ticks == 0 { 0 } else { span * index / ticks };
        let at = x(f64::from(day));
        svg.push_str(&format!("<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#d0d7de\" stroke-width=\"1\" class=\"fmd-gantt-grid\"/>\n", SvgNum(at), SvgNum(top - 10.0), SvgNum(at), SvgNum(y)));
        let anchor = if index == 0 {
            "start"
        } else if index == ticks {
            "end"
        } else {
            "middle"
        };
        for baseline in [top - 18.0, y + 23.0] {
            svg.push_str(&format!("<text x=\"{}\" y=\"{}\" font-size=\"11\" text-anchor=\"{anchor}\" class=\"fmd-gantt-date\">{}</text>\n", SvgNum(at), SvgNum(baseline), date_text(day)));
        }
    }
    for (section, at) in section_rows {
        let label = sections[section].as_ref()?;
        svg.push_str(&format!("<rect x=\"24\" y=\"{}\" width=\"912\" height=\"{}\" fill=\"#eef2f6\" class=\"fmd-gantt-section\"/>\n", SvgNum(at), SvgNum(label.height() + 12.0)));
        label.draw(&mut svg, 32.0, at + 6.0, "fmd-gantt-section-label", "start");
    }
    for (index, ((task, time), label)) in chart.tasks.iter().zip(&schedule).zip(&labels).enumerate()
    {
        let (row, row_height) = rows[index];
        label.draw(&mut svg, 32.0, row + 6.0, "fmd-gantt-task-label", "start");
        let mut details = row + label.height() + 6.0;
        if let Some(status) = &statuses[index] {
            status.draw(&mut svg, 32.0, details, "fmd-gantt-task-status", "start");
            details += status.height();
        }
        svg.push_str(&format!("<text x=\"32\" y=\"{}\" font-size=\"10\" class=\"fmd-gantt-task-dates\">{} – {}</text>\n", SvgNum(details + 12.0), date_text(time.start), date_text(time.render_end)));
        let color = if task.tags.critical {
            "#be123c"
        } else if task.tags.done {
            "#57606a"
        } else if task.tags.active {
            "#0f766e"
        } else {
            COLORS[task.section % COLORS.len()]
        };
        let center_y = row + row_height / 2.0;
        let render_end_attr = if time.render_end == time.end {
            String::new()
        } else {
            format!(" data-render-end=\"{}\"", date_text(time.render_end))
        };
        if task.tags.milestone {
            let center_x = x((f64::from(time.start) + f64::from(time.render_end)) / 2.0);
            svg.push_str(&format!("<polygon points=\"{},{} {},{} {},{} {},{}\" fill=\"{color}\" class=\"fmd-gantt-milestone\" data-task-index=\"{index}\" data-start=\"{}\" data-end=\"{}\"{render_end_attr}/>\n", SvgNum(center_x), SvgNum(center_y - 8.0), SvgNum(center_x + 8.0), SvgNum(center_y), SvgNum(center_x), SvgNum(center_y + 8.0), SvgNum(center_x - 8.0), SvgNum(center_y), date_text(time.start), date_text(time.end)));
        } else {
            let begin = x(f64::from(time.start));
            let width = (x(f64::from(time.render_end)) - begin).max(0.1);
            svg.push_str(&format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"22\" rx=\"3\" fill=\"{color}\" class=\"fmd-gantt-task\" data-task-index=\"{index}\" data-start=\"{}\" data-end=\"{}\"{render_end_attr}/>\n", SvgNum(begin), SvgNum(center_y - 11.0), SvgNum(width), date_text(time.start), date_text(time.end)));
        }
    }
    svg.push_str("</svg>\n");
    (svg.len() <= 2 * 1024 * 1024).then_some(svg)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn calendar_roundtrips_and_rejects_invalid_dates() {
        for value in [
            "0001-01-01",
            "1900-02-28",
            "2000-02-29",
            "2024-12-31",
            "9999-12-31",
        ] {
            assert_eq!(date_text(date(value).unwrap()), value);
        }
        assert_eq!(date("9999-12-31"), Some(MAX_DATE));
        for value in [
            "0000-01-01",
            "1900-02-29",
            "2026-02-29",
            "2026-04-31",
            "2026-13-01",
            "2026-01-00",
            "2026-1-01",
        ] {
            assert!(date(value).is_none(), "{value}");
        }
        assert_eq!(date_text(date("2024-02-28").unwrap() + 2), "2024-03-01");
        assert_eq!(date_text(date("2025-12-31").unwrap() + 1), "2026-01-01");
    }

    #[test]
    fn dependency_resolution_keeps_source_order_and_uses_latest_predecessor() {
        let chart = parse("gantt\nFirst :a, 2026-01-01, 3d\nJoin :j, after a b, 1w\nSecond :b, 2026-01-02, 5d\nThen :2d\nRelease :milestone, r, after j, 0d").unwrap();
        let times = schedule(&chart).unwrap();
        let dates: Vec<_> = times
            .iter()
            .map(|time| (date_text(time.start), date_text(time.end)))
            .collect();
        assert_eq!(
            dates,
            [
                ("2026-01-01", "2026-01-04"),
                ("2026-01-07", "2026-01-14"),
                ("2026-01-02", "2026-01-07"),
                ("2026-01-07", "2026-01-09"),
                ("2026-01-14", "2026-01-14")
            ]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
        );
    }

    #[test]
    fn cycles_missing_dates_and_invalid_intervals_preserve_source_fallback() {
        for source in [
            "gantt\nA :1d",
            "gantt\nA :a, after b, 1d\nB :b, after a, 1d",
            "gantt\nA :after absent, 1d",
            "gantt\nA :a, 2026-01-01, 1d\nB :a, 2026-01-02, 1d",
            "gantt\nA :2026-01-02, 2026-01-01",
            "gantt\nA :2026-01-01, 0d",
            "gantt\nA :9999-12-31, 1d",
            "gantt\nA :2026-01-01, 4294967295w",
            "gantt\nA :2026-01-01, until missing",
        ] {
            assert!(render(source).is_none(), "{source}");
        }
    }
}
