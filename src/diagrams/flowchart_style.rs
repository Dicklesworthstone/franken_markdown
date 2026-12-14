//! Bounded Mermaid presentation styles, resolved before any SVG is emitted.
//!
//! Authored classes are data, never CSS selectors. Only canonical colors and
//! bounded stroke geometry reach inline SVG styles, shared by HTML, PDF and
//! Flow. Unknown properties or unresolved references retain the whole source.

use super::diagnostic::Admission;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CLASSES: usize = 64;
const MAX_ASSIGNMENTS: usize = 1024;
const MAX_STYLE_BYTES: usize = 2048;

#[derive(Clone, Default)]
pub(super) struct Style {
    fill: Option<String>,
    stroke: Option<String>,
    color: Option<String>,
    width: Option<String>,
    dash: Option<String>,
}

impl Style {
    pub(super) fn parse(source: &str, admission: &Admission) -> Option<Self> {
        if source.len() > MAX_STYLE_BYTES {
            return admission.limit("flowchart style exceeds the 2048 byte limit");
        }
        if source.trim().is_empty() {
            return None;
        }
        // Mermaid escapes literal commas (notably dash arrays) with a
        // backslash. No other escape can introduce CSS syntax or a selector.
        let mut declarations = Vec::new();
        let mut current = String::new();
        let mut chars = source.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' if chars.next()? == ',' => current.push(','),
                '\\' => return None,
                ',' => declarations.push(std::mem::take(&mut current)),
                _ => current.push(ch),
            }
        }
        declarations.push(current);
        let mut style = Self::default();
        for declaration in declarations {
            let (key, value) = declaration.split_once(':')?;
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "fill" => style.fill = Some(color(value, true)?),
                "stroke" => style.stroke = Some(color(value, true)?),
                "color" => style.color = Some(color(value, false)?),
                "stroke-width" => style.width = Some(length(value, 8.0)?.to_string()),
                "stroke-dasharray" => style.dash = Some(dash(value)?),
                _ => {
                    return admission
                        .unsupported("flowchart style property is outside the native profile");
                }
            }
        }
        Some(style)
    }

    fn overlay(&mut self, other: &Self) {
        for (target, source) in [
            (&mut self.fill, &other.fill),
            (&mut self.stroke, &other.stroke),
            (&mut self.color, &other.color),
            (&mut self.width, &other.width),
            (&mut self.dash, &other.dash),
        ] {
            if source.is_some() {
                target.clone_from(source);
            }
        }
    }

    fn visible_shape(&self) -> bool {
        self.fill.as_deref() != Some("none")
            || (self.stroke.as_deref() != Some("none") && self.width.as_deref() != Some("0"))
    }

    pub(super) fn shape_attribute(&self) -> String {
        // A zero-width border means no stroke, including for the native Flow
        // scene, which deliberately rejects a painted zero-width stroke.
        let stroke = if self.width.as_deref() == Some("0") {
            Some("none")
        } else {
            self.stroke.as_deref()
        };
        attribute(&[
            ("fill", self.fill.as_deref()),
            ("stroke", stroke),
            ("stroke-width", self.width.as_deref()),
            ("stroke-dasharray", self.dash.as_deref()),
        ])
    }

    pub(super) fn text_attribute(&self) -> String {
        attribute(&[("fill", self.color.as_deref())])
    }
}

fn attribute(properties: &[(&str, Option<&str>)]) -> String {
    let mut result = String::new();
    for &(key, value) in properties {
        if let Some(value) = value {
            if result.is_empty() {
                result.push_str(" style=\"");
            } else {
                result.push(';');
            }
            result.push_str(key);
            result.push(':');
            result.push_str(value);
        }
    }
    if !result.is_empty() {
        result.push('"');
    }
    result
}

fn color(value: &str, allow_none: bool) -> Option<String> {
    let value = value.to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 => Some(format!(
                "#{}",
                hex.chars().flat_map(|ch| [ch, ch]).collect::<String>()
            )),
            6 => Some(value),
            _ => None,
        };
    }
    Some(
        match value.as_str() {
            "none" | "transparent" if allow_none => "none",
            "black" => "#000000",
            "silver" => "#c0c0c0",
            "gray" | "grey" => "#808080",
            "white" => "#ffffff",
            "maroon" => "#800000",
            "red" => "#ff0000",
            "purple" => "#800080",
            "fuchsia" | "magenta" => "#ff00ff",
            "green" => "#008000",
            "lime" => "#00ff00",
            "olive" => "#808000",
            "yellow" => "#ffff00",
            "navy" => "#000080",
            "blue" => "#0000ff",
            "teal" => "#008080",
            "aqua" | "cyan" => "#00ffff",
            "orange" => "#ffa500",
            "rebeccapurple" => "#663399",
            _ => return None,
        }
        .to_owned(),
    )
}

fn length(value: &str, maximum: f32) -> Option<f32> {
    let value = value.strip_suffix("px").unwrap_or(value);
    if value.is_empty()
        || value.len() > 32
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    let number = value.parse::<f32>().ok()?;
    (number.is_finite() && (0.0..=maximum).contains(&number)).then_some(number)
}

fn dash(value: &str) -> Option<String> {
    if value == "none" {
        return Some(value.to_owned());
    }
    if value.split(',').any(|part| part.trim().is_empty()) {
        return None;
    }
    let mut values = Vec::new();
    for part in value.split(|ch: char| ch == ',' || ch.is_ascii_whitespace()) {
        if !part.is_empty() {
            if values.len() == 8 {
                return None;
            }
            values.push(length(part, 128.0)?);
        }
    }
    if !values.iter().any(|value| *value > 0.0) {
        return None;
    }
    Some(
        values
            .iter()
            .map(f32::to_string)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[derive(Default)]
pub(super) struct StyleSheet {
    definitions: BTreeMap<String, Style>,
    classes: BTreeMap<String, Vec<String>>,
    direct: BTreeMap<String, Style>,
    assignments: usize,
}

impl StyleSheet {
    fn charge(&mut self, count: usize, admission: &Admission) -> Option<()> {
        self.assignments = self.assignments.checked_add(count)?;
        if self.assignments > MAX_ASSIGNMENTS {
            return admission.limit("flowchart exceeds the 1024 style-assignment limit");
        }
        Some(())
    }

    pub(super) fn define(
        &mut self,
        names: &[String],
        style: &Style,
        admission: &Admission,
    ) -> Option<()> {
        self.charge(names.len(), admission)?;
        for name in names {
            if !self.definitions.contains_key(name) && self.definitions.len() == MAX_CLASSES {
                return admission.limit("flowchart exceeds the 64 style-class limit");
            }
            self.definitions
                .entry(name.clone())
                .or_default()
                .overlay(style);
        }
        Some(())
    }

    pub(super) fn assign(
        &mut self,
        targets: &[String],
        names: &[String],
        admission: &Admission,
    ) -> Option<()> {
        self.charge(targets.len().checked_mul(names.len())?, admission)?;
        for target in targets {
            self.classes
                .entry(target.clone())
                .or_default()
                .extend_from_slice(names);
        }
        Some(())
    }

    pub(super) fn direct(
        &mut self,
        targets: &[String],
        style: &Style,
        admission: &Admission,
    ) -> Option<()> {
        self.charge(targets.len(), admission)?;
        for target in targets {
            self.direct
                .entry(target.clone())
                .or_default()
                .overlay(style);
        }
        Some(())
    }

    pub(super) fn resolve<'a>(
        &self,
        targets: impl Iterator<Item = &'a str>,
        admission: &Admission,
    ) -> Option<BTreeMap<String, Style>> {
        if self.classes.is_empty()
            && self.direct.is_empty()
            && !self.definitions.contains_key("default")
        {
            return Some(BTreeMap::new());
        }
        let targets: BTreeSet<_> = targets.collect();
        if self
            .classes
            .keys()
            .chain(self.direct.keys())
            .any(|id| !targets.contains(id.as_str()))
        {
            return None;
        }
        let mut resolved = BTreeMap::new();
        for target in targets {
            let mut style = Style::default();
            if let Some(names) = self.classes.get(target) {
                for name in names {
                    style.overlay(self.definitions.get(name)?);
                }
            } else if let Some(default) = self.definitions.get("default") {
                style.overlay(default);
            }
            if let Some(direct) = self.direct.get(target) {
                style.overlay(direct);
            }
            // Invisible shapes are outside the existing Flow scene contract.
            // Refuse this combination rather than drawing different diagrams
            // in HTML and the native outputs.
            if !style.visible_shape() {
                return admission.unsupported(
                    "invisible flowchart shapes are outside the shared rendering profile",
                );
            }
            resolved.insert(target.to_owned(), style);
        }
        Some(resolved)
    }
}
