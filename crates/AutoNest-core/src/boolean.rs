//! Polygon boolean operations, offsetting and cleaning backed by Clipper2.
//!
//! All coordinates are in model units (mm) and are scaled internally to
//! integer coordinates with a scale of 1e7.

use clipper2::{
    difference, inflate_with_arc_tolerance, intersect, simplify, union, EndType, FillRule,
    JoinType, PointScaler,
};
use clipper2::Paths as C2Paths;

use crate::geom::{area_abs, bounds, point_in_ring, signed_area, Point, Ring, Shape};

/// Scale factor for converting coordinates to Clipper integers.
pub const CLIPPER_SCALE: f64 = 10_000_000.0;

/// Custom Clipper2 point scaler using 1e7 integer scaling.
#[derive(Debug, Default, Copy, Clone, PartialEq, Hash)]
pub struct NestScale;

impl PointScaler for NestScale {
    const MULTIPLIER: f64 = CLIPPER_SCALE;
}

pub type CPath = clipper2::Path<NestScale>;
pub type CPaths = C2Paths<NestScale>;

pub fn ring_to_path(ring: &[Point]) -> CPath {
    ring.iter()
        .map(|p| (p.x, p.y))
        .collect::<Vec<(f64, f64)>>()
        .into()
}

pub fn path_to_ring(path: &CPath) -> Ring {
    path.iter().map(|p| Point::new(p.x(), p.y())).collect()
}

pub fn paths_to_rings(paths: &CPaths) -> Vec<Ring> {
    paths.iter().map(path_to_ring).collect()
}

pub fn rings_to_paths(rings: &[Ring]) -> CPaths {
    let mut out = CPaths::default();
    for r in rings {
        if r.len() >= 3 {
            out.push(ring_to_path(r));
        }
    }
    out
}

pub fn paths_signed_area(paths: &CPaths) -> f64 {
    paths.signed_area()
}

fn non_zero() -> FillRule {
    FillRule::NonZero
}

pub fn union_paths(subject: CPaths, clip: CPaths) -> CPaths {
    union::<NestScale>(subject, clip, non_zero()).unwrap_or_default()
}

pub fn difference_paths(subject: CPaths, clip: CPaths) -> CPaths {
    difference::<NestScale>(subject, clip, non_zero()).unwrap_or_default()
}

pub fn intersect_paths(subject: CPaths, clip: CPaths) -> CPaths {
    intersect::<NestScale>(subject, clip, non_zero()).unwrap_or_default()
}

/// Offset closed rings by `delta`. Positive expands, negative shrinks.
pub fn offset_paths(paths: &CPaths, delta: f64, arc_tolerance: f64) -> CPaths {
    if delta == 0.0 {
        return paths.clone();
    }
    inflate_with_arc_tolerance::<NestScale>(
        paths.clone(),
        delta,
        JoinType::Round,
        EndType::Polygon,
        2.0,
        arc_tolerance.max(1e-6),
    )
}

/// Simplify a single ring with Douglas-Peucker style tolerance.
pub fn simplify_ring(ring: &Ring, epsilon: f64) -> Ring {
    if ring.len() < 3 {
        return ring.clone();
    }
    let p = ring_to_path(ring);
    let out: CPaths = simplify::<NestScale>(CPaths::from(p), epsilon.max(0.0), false);
    let mut best: Option<Ring> = None;
    let mut best_area = -1.0;
    for r in paths_to_rings(&out) {
        let a = area_abs(&r);
        if a > best_area {
            best_area = a;
            best = Some(r);
        }
    }
    best.unwrap_or_else(|| ring.clone())
}

/// Resolve self-intersections of a ring, keeping the largest resulting ring.
pub fn clean_ring(ring: &Ring, simplify_tolerance: f64) -> Option<Ring> {
    if ring.len() < 3 {
        return None;
    }
    let p = ring_to_path(ring);
    let resolved = union::<NestScale>(CPaths::from(p), CPaths::default(), non_zero()).ok()?;
    let mut best: Option<Ring> = None;
    let mut best_area = 0.0;
    for r in paths_to_rings(&resolved) {
        let a = area_abs(&r);
        if a > best_area {
            best_area = a;
            best = Some(r);
        }
    }
    let mut ring = best?;
    if simplify_tolerance > 0.0 {
        ring = simplify_ring(&ring, simplify_tolerance);
    }
    // Remove duplicated closing point, duplicate and collinear points.
    ring = remove_redundant_points(&ring, 1e-9);
    if ring.len() < 3 {
        None
    } else {
        Some(ring)
    }
}

pub fn remove_redundant_points(ring: &[Point], eps: f64) -> Ring {
    let mut out: Ring = Vec::with_capacity(ring.len());
    for &p in ring {
        if let Some(&last) = out.last() {
            if last.almost_equal(p, eps) {
                continue;
            }
        }
        out.push(p);
    }
    while out.len() > 1 && out[0].almost_equal(out[out.len() - 1], eps) {
        out.pop();
    }
    // Remove collinear vertices.
    let mut i = 0;
    while out.len() > 3 && i < out.len() {
        let n = out.len();
        let prev = out[(i + n - 1) % n];
        let cur = out[i];
        let next = out[(i + 1) % n];
        let cross = (cur - prev).cross(next - cur);
        let scale = ((cur - prev).norm() * (next - cur).norm()).max(1e-12);
        if cross.abs() <= eps * scale {
            out.remove(i);
            i = i.saturating_sub(1);
        } else {
            i += 1;
        }
    }
    out
}

/// Split a set of independent rings (Clipper2 output: positive = outer,
/// negative = hole, or arbitrary input rings) into shapes with their holes
/// using containment depth.
pub fn rings_to_shapes(rings: &[Ring]) -> Vec<Shape> {
    let n = rings.len();
    if n == 0 {
        return Vec::new();
    }
    let areas: Vec<f64> = rings.iter().map(|r| area_abs(r)).collect();
    // parent[i] = index of smallest ring strictly containing ring i
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if rings[i].is_empty() {
            continue;
        }
        let probe = rings[i][0];
        let mut best: Option<usize> = None;
        for j in 0..n {
            if i == j || areas[j] <= areas[i] {
                continue;
            }
            if point_in_ring(probe, &rings[j]) {
                match best {
                    None => best = Some(j),
                    Some(b) if areas[j] < areas[b] => best = Some(j),
                    _ => {}
                }
            }
        }
        parent[i] = best;
    }
    // Depth parity: even = outer, odd = hole.
    let mut depth = vec![0usize; n];
    for i in 0..n {
        let mut d = 0;
        let mut cur = parent[i];
        while let Some(p) = cur {
            d += 1;
            cur = parent[p];
        }
        depth[i] = d;
    }
    let mut shapes: Vec<Shape> = Vec::new();
    let mut shape_of: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if depth[i] % 2 == 0 {
            shape_of[i] = Some(shapes.len());
            shapes.push(Shape::new(rings[i].clone()));
        }
    }
    for i in 0..n {
        if depth[i] % 2 == 1 {
            if let Some(p) = parent[i] {
                if let Some(s) = shape_of[p] {
                    shapes[s].holes.push(rings[i].clone());
                }
            }
        }
    }
    shapes
}

/// Offset a single closed ring and return the largest resulting ring.
/// Returns `None` when the offset degenerates to nothing.
pub fn offset_ring(ring: &Ring, delta: f64, arc_tolerance: f64) -> Option<Ring> {
    if delta.abs() < 1e-12 {
        return Some(ring.clone());
    }
    let mut r = ring.to_vec();
    ensure_ccw(&mut r);
    let paths = rings_to_paths(&[r]);
    let off = offset_paths(&paths, delta, arc_tolerance.max(1e-5));
    let mut best: Option<Ring> = None;
    let mut best_area = 0.0;
    for cand in paths_to_rings(&off) {
        let a = area_abs(&cand);
        if a > best_area {
            best_area = a;
            best = Some(cand);
        }
    }
    match best {
        Some(r) => {
            let r = remove_redundant_points(&r, 1e-9);
            if r.len() >= 3 && area_abs(&r) > 1e-9 {
                Some(r)
            } else {
                None
            }
        }
        None => None,
    }
}

/// Normalize a ring so that it is counter-clockwise (positive area).
pub fn ensure_ccw(ring: &mut Ring) {
    if signed_area(ring) < 0.0 {
        ring.reverse();
    }
}

/// Normalize a ring so that it is clockwise (negative area).
pub fn ensure_cw(ring: &mut Ring) {
    if signed_area(ring) > 0.0 {
        ring.reverse();
    }
}

/// Build a rectangle ring (CCW).
pub fn rect_ring(rect: crate::geom::Rect) -> Ring {
    vec![
        Point::new(rect.x, rect.y),
        Point::new(rect.x + rect.width, rect.y),
        Point::new(rect.x + rect.width, rect.y + rect.height),
        Point::new(rect.x, rect.y + rect.height),
    ]
}

/// Bounding box of a ring as a CCW rectangle.
pub fn ring_bounds_rect(ring: &Ring) -> Ring {
    rect_ring(bounds(ring))
}

/// Add a side note: exported for consumers that need CPaths conversions.
pub fn paths_bounds(paths: &CPaths) -> Option<crate::geom::Rect> {
    let mut out: Option<crate::geom::Rect> = None;
    for p in paths_to_rings(paths) {
        if p.is_empty() {
            continue;
        }
        let b = bounds(&p);
        out = Some(match out {
            None => b,
            Some(o) => o.union(&b),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Ring {
        vec![
            Point::new(x, y),
            Point::new(x + w, y),
            Point::new(x + w, y + h),
            Point::new(x, y + h),
        ]
    }

    #[test]
    fn union_of_two_squares() {
        let a = rings_to_paths(&[rect(0.0, 0.0, 10.0, 10.0)]);
        let b = rings_to_paths(&[rect(5.0, 0.0, 10.0, 10.0)]);
        let u = union_paths(a, b);
        let area = paths_signed_area(&u);
        assert!((area - 150.0).abs() < 1e-3, "area={area}");
    }

    #[test]
    fn difference_of_squares_with_hole() {
        let a = rings_to_paths(&[rect(0.0, 0.0, 10.0, 10.0)]);
        let b = rings_to_paths(&[rect(2.0, 2.0, 4.0, 4.0)]);
        let d = difference_paths(a, b);
        let area = paths_signed_area(&d);
        assert!((area - 84.0).abs() < 1e-3, "area={area}");
        let shapes = rings_to_shapes(&paths_to_rings(&d));
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].holes.len(), 1);
        assert!((shapes[0].area() - 84.0).abs() < 1e-3);
    }

    #[test]
    fn offset_square_grows() {
        let a = rings_to_paths(&[rect(0.0, 0.0, 10.0, 10.0)]);
        let off = offset_paths(&a, 1.0, 0.01);
        let area = paths_signed_area(&off);
        // 10x10 square inflated by 1 with round joins: 100 + 40 + pi
        assert!((area - (100.0 + 40.0 + std::f64::consts::PI)).abs() < 0.05, "area={area}");
    }

    #[test]
    fn clean_self_intersecting_bowtie() {
        let bowtie = vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
            Point::new(10.0, 0.0),
            Point::new(0.0, 10.0),
        ];
        let cleaned = clean_ring(&bowtie, 0.0).unwrap();
        assert!(area_abs(&cleaned) > 1.0);
    }
}
