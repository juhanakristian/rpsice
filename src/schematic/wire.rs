//! Wire segments: axis-aligned connections between grid points.

use super::GridPos;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

/// Which end of a wire a drag is moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireEnd {
    Start,
    End,
}

/// A single straight wire segment. Wires are always axis-aligned; the
/// editor routes diagonal drags as an L of two segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    pub id: u64,
    pub start: GridPos,
    pub end: GridPos,
}

impl Wire {
    /// Valid wires are axis-aligned and non-zero-length; returns `None`
    /// otherwise.
    pub fn new(id: u64, start: GridPos, end: GridPos) -> Option<Self> {
        if start == end || (start.0 != end.0 && start.1 != end.1) {
            return None;
        }
        Some(Self { id, start, end })
    }

    pub fn orientation(&self) -> Orientation {
        if self.start.1 == self.end.1 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        }
    }

    pub fn is_endpoint(&self, p: GridPos) -> bool {
        self.start == p || self.end == p
    }

    /// `p` lies on the segment, endpoints included.
    pub fn contains_point(&self, p: GridPos) -> bool {
        match self.orientation() {
            Orientation::Horizontal => {
                p.1 == self.start.1 && between(p.0, self.start.0, self.end.0)
            }
            Orientation::Vertical => p.0 == self.start.0 && between(p.1, self.start.1, self.end.1),
        }
    }

    pub fn bounds(&self) -> (GridPos, GridPos) {
        (
            (self.start.0.min(self.end.0), self.start.1.min(self.end.1)),
            (self.start.0.max(self.end.0), self.start.1.max(self.end.1)),
        )
    }

    /// Distance from a fractional grid point to the segment (hit testing).
    pub fn distance_to(&self, p: (f32, f32)) -> f32 {
        let (ax, ay) = (self.start.0 as f32, self.start.1 as f32);
        let (bx, by) = (self.end.0 as f32, self.end.1 as f32);
        let (dx, dy) = (bx - ax, by - ay);
        let len_sq = dx * dx + dy * dy;
        debug_assert!(len_sq > 0.0, "zero-length wire");
        let t = (((p.0 - ax) * dx + (p.1 - ay) * dy) / len_sq).clamp(0.0, 1.0);
        let (cx, cy) = (ax + t * dx, ay + t * dy);
        ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt()
    }

    /// Same span as the given endpoints, in either direction.
    pub fn same_span(&self, start: GridPos, end: GridPos) -> bool {
        (self.start == start && self.end == end) || (self.start == end && self.end == start)
    }
}

fn between(v: i32, a: i32, b: i32) -> bool {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    v >= lo && v <= hi
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_length_and_diagonal() {
        assert!(Wire::new(0, (1, 1), (1, 1)).is_none());
        assert!(Wire::new(0, (0, 0), (3, 2)).is_none());
        assert!(Wire::new(0, (0, 0), (3, 0)).is_some());
        assert!(Wire::new(0, (0, 0), (0, -5)).is_some());
    }

    #[test]
    fn containment_includes_endpoints_and_interior() {
        let w = Wire::new(0, (0, 0), (10, 0)).unwrap();
        assert!(w.contains_point((0, 0)));
        assert!(w.contains_point((5, 0)));
        assert!(w.contains_point((10, 0)));
        assert!(!w.contains_point((11, 0)));
        assert!(!w.contains_point((5, 1)));
    }

    #[test]
    fn distance_is_segment_distance() {
        let w = Wire::new(0, (0, 0), (10, 0)).unwrap();
        assert!((w.distance_to((5.0, 2.0)) - 2.0).abs() < 1e-6);
        assert!((w.distance_to((12.0, 0.0)) - 2.0).abs() < 1e-6);
        assert!(w.distance_to((5.0, 0.0)) < 1e-6);
    }
}
