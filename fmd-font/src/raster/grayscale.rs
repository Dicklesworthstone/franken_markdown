//! Small, optional scan converter. Only the consumer choosing Grayscale pays
//! for this storage. All scratch is retained across glyphs and runs.
use super::{
    DeviceOutline, MAX_MASK_DIMENSION, MaskRasterizer, PathCommand, RasterError, RasterWork,
};

const SAMPLES: usize = 16;
const MAX_EDGES: usize = 65_536;
type XY = [f64; 2];

#[derive(Debug, Clone, Copy)]
struct Edge {
    low: XY,
    high: XY,
    direction: i32,
}

/// Unhinted nonzero-winding scan conversion. Adaptive subdivision bounds
/// curve deviation by 1/64 pixel. Sixteen horizontal slices per pixel use
/// continuous horizontal coverage, including subpixel origins and counters.
/// Reuse a single instance to amortize the scanline and path buffers.
#[derive(Default, Debug)]
pub struct Grayscale {
    edges: Vec<Edge>,
    active: Vec<Edge>,
    crossings: Vec<(f64, i32)>,
    row: Vec<f64>,
}

fn mid(a: XY, b: XY) -> XY {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

fn third(a: XY, b: XY) -> XY {
    [(2.0 * a[0] + b[0]) / 3.0, (2.0 * a[1] + b[1]) / 3.0]
}

fn near(a: XY, b: XY) -> bool {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy <= 1.0 / 4096.0
}

impl Grayscale {
    fn line(&mut self, a: XY, b: XY) -> Result<(), RasterError> {
        if a[1] == b[1] {
            return Ok(());
        }
        if self.edges.len() >= MAX_EDGES {
            return Err(RasterError::WorkLimit);
        }
        let (low, high, direction) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
        self.edges.push(Edge {
            low,
            high,
            direction,
        });
        Ok(())
    }

    fn cubic(
        &mut self,
        [a, b, c, d]: [XY; 4],
        depth: u8,
        work: &mut RasterWork,
    ) -> Result<(), RasterError> {
        work.spend(1)?;
        // Compare with the degree-elevated straight segment, not the
        // infinite line: a collinear curve can backtrack past its endpoints.
        if near(b, third(a, d)) && near(c, third(d, a)) {
            return self.line(a, d);
        }
        if depth == 0 {
            return Err(RasterError::WorkLimit);
        }
        let ab = mid(a, b);
        let bc = mid(b, c);
        let cd = mid(c, d);
        let left = mid(ab, bc);
        let right = mid(bc, cd);
        let split = mid(left, right);
        self.cubic([a, ab, left, split], depth - 1, work)?;
        self.cubic([split, right, cd, d], depth - 1, work)
    }

    fn flatten(
        &mut self,
        outline: &DeviceOutline<'_>,
        work: &mut RasterWork,
    ) -> Result<(), RasterError> {
        use PathCommand::*;
        self.edges.clear();
        work.spend(outline.commands.len())?;
        let bounds = outline.placement.bounds;
        let local = |[x, y]: XY| {
            let x = x - f64::from(bounds.left);
            let y = y - f64::from(bounds.top);
            if (0.0..=bounds.width as f64).contains(&x) && (0.0..=bounds.height as f64).contains(&y)
            {
                Ok([x, y])
            } else {
                Err(RasterError::InvalidPlacement)
            }
        };
        let mut start = None;
        let mut from = [0.0; 2];
        for &command in outline.commands {
            if let Move(p) = command {
                if start.is_some() {
                    return Err(RasterError::InvalidPlacement);
                }
                from = local(p)?;
                start = Some(from);
                continue;
            }
            let first = start.ok_or(RasterError::InvalidPlacement)?;
            match command {
                Move(_) => return Err(RasterError::InvalidPlacement),
                Line(p) => {
                    let to = local(p)?;
                    self.line(from, to)?;
                    from = to;
                }
                Quad(ctrl, p) => {
                    let ctrl = local(ctrl)?;
                    let to = local(p)?;
                    // Exact degree elevation, sharing the cubic flatness test.
                    self.cubic([from, third(ctrl, from), third(ctrl, to), to], 14, work)?;
                    from = to;
                }
                Cubic(c1, c2, p) => {
                    let to = local(p)?;
                    self.cubic([from, local(c1)?, local(c2)?, to], 14, work)?;
                    from = to;
                }
                Close => {
                    self.line(from, first)?;
                    start = None;
                }
            }
        }
        if start.is_some() {
            return Err(RasterError::InvalidPlacement);
        }
        Ok(())
    }

    fn scan(&mut self, next: &mut usize, y: f64, work: &mut RasterWork) -> Result<(), RasterError> {
        // Half-open intersections count ordinary vertices exactly once.
        self.active.retain(|edge| y < edge.high[1]);
        while let Some(&edge) = self.edges.get(*next).filter(|e| e.low[1] <= y) {
            if y < edge.high[1] {
                self.active.push(edge);
            }
            *next += 1;
        }
        work.spend(sort_cost(self.active.len()))?;
        self.crossings.clear();
        for edge in &self.active {
            let t = (y - edge.low[1]) / (edge.high[1] - edge.low[1]);
            let x = edge.low[0] + t * (edge.high[0] - edge.low[0]);
            self.crossings.push((x, edge.direction));
        }
        self.crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        let mut left = 0.0;
        for &(x, direction) in &self.crossings {
            if winding == 0 {
                left = x;
            }
            winding += direction;
            if winding == 0 && x > left {
                let begin = (left.floor() as usize).min(self.row.len());
                let end = (x.ceil() as usize).min(self.row.len());
                for (offset, v) in self.row[begin..end].iter_mut().enumerate() {
                    let u = (begin + offset) as f64;
                    *v += x.min(u + 1.0) - left.max(u);
                }
            }
        }
        if winding != 0 {
            return Err(RasterError::InvalidPlacement);
        }
        Ok(())
    }
}

fn sort_cost(n: usize) -> usize {
    n * (1 + (usize::BITS - n.leading_zeros()) as usize)
}

impl MaskRasterizer for Grayscale {
    fn paint(
        &mut self,
        outline: &DeviceOutline<'_>,
        coverage: &mut [u8],
        work: &mut RasterWork,
    ) -> Result<(), RasterError> {
        let b = outline.placement.bounds;
        if b.width > MAX_MASK_DIMENSION
            || b.height > MAX_MASK_DIMENSION
            || coverage.len() != b.width * b.height
        {
            return Err(RasterError::MaskLimit);
        }
        if coverage.is_empty() {
            return Ok(());
        }
        work.spend(coverage.len() * SAMPLES)?;
        self.flatten(outline, work)?;
        work.spend(sort_cost(self.edges.len()))?;
        self.edges
            .sort_unstable_by(|a, b| a.low[1].total_cmp(&b.low[1]));
        self.row.resize(b.width, 0.0);
        self.active.clear();
        let mut next = 0;
        for (row, pixels) in coverage.chunks_exact_mut(b.width).enumerate() {
            self.row.fill(0.0);
            for sample in 0..SAMPLES {
                let y = row as f64 + (sample as f64 + 0.5) / SAMPLES as f64;
                self.scan(&mut next, y, work)?;
            }
            for (dest, v) in pixels.iter_mut().zip(&self.row) {
                *dest = (v * (255.0 / SAMPLES as f64)).round() as u8;
            }
        }
        Ok(())
    }
}
