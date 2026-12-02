//! Nested SVG viewport geometry, independent of an element's viewBox mapping.
//!
//! A viewport can be rotated or reflected. Retaining its four corners keeps
//! painted clipping exact and lets link bounds reject geometrically disjoint
//! shapes even when their axis-aligned bounding boxes overlap.

use super::{SvgRootGeometry, SvgTransform, SvgViewport, svg_geometry};

pub(super) type Clip = [(f32, f32); 4];
pub(super) const MAX_DEPTH: u8 = 64;

pub(super) fn nested_clip(
    attrs: &[(String, String)],
    parent: SvgViewport,
    geometry: SvgRootGeometry,
    transform: SvgTransform,
) -> Option<Clip> {
    let x = svg_geometry::attribute(attrs, "x", Some(parent)).unwrap_or(0.0);
    let y = svg_geometry::attribute(attrs, "y", Some(parent)).unwrap_or(0.0);
    rectangle((x, y, geometry.viewport.w, geometry.viewport.h), transform)
}

pub(super) fn rectangle(rect: (f32, f32, f32, f32), transform: SvgTransform) -> Option<Clip> {
    let (x, y, w, h) = rect;
    let (x, y, w, h) = (f64::from(x), f64::from(y), f64::from(w), f64::from(h));
    let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)].map(|(x, y)| {
        (
            (f64::from(transform.a) * x + f64::from(transform.c) * y + f64::from(transform.e))
                as f32,
            (f64::from(transform.b) * x + f64::from(transform.d) * y + f64::from(transform.f))
                as f32,
        )
    });
    corners
        .iter()
        .all(|&(x, y)| x.is_finite() && y.is_finite())
        .then_some(corners)
}

/// Intersect a convex polygon with a transformed rectangular viewport.
/// Wider intermediates keep finite SVG f32 coordinates from overflowing in
/// cross products. Each edge adds at most one vertex, so work stays bounded by
/// the admitted SVG element/scope inventory.
pub(super) fn intersect(polygon: &mut Vec<(f64, f64)>, clip: Clip) {
    let clip = clip.map(|(x, y)| (f64::from(x), f64::from(y)));
    let area = (clip[1].0 - clip[0].0) * (clip[3].1 - clip[0].1)
        - (clip[1].1 - clip[0].1) * (clip[3].0 - clip[0].0);
    if !area.is_finite() || area == 0.0 {
        polygon.clear();
        return;
    }
    let orientation = area.signum();
    let mut output = Vec::with_capacity(polygon.len() + 4);
    for index in 0..4 {
        let Some(&last) = polygon.last() else { return };
        let start = clip[index];
        let end = clip[(index + 1) % 4];
        let distance = |point: (f64, f64)| {
            orientation
                * ((end.0 - start.0) * (point.1 - start.1)
                    - (end.1 - start.1) * (point.0 - start.0))
        };
        let mut previous = last;
        let mut previous_distance = distance(previous);
        output.clear();
        for &point in polygon.iter() {
            let current_distance = distance(point);
            if (previous_distance >= 0.0) != (current_distance >= 0.0) {
                let fraction = previous_distance / (previous_distance - current_distance);
                output.push((
                    previous.0 + fraction * (point.0 - previous.0),
                    previous.1 + fraction * (point.1 - previous.1),
                ));
            }
            if current_distance >= 0.0 {
                output.push(point);
            }
            previous = point;
            previous_distance = current_distance;
        }
        std::mem::swap(polygon, &mut output);
    }
}
