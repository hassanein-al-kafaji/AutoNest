//! No-Fit Polygon (NFP) and Inner-Fit Polygon (IFP) computation.
//!
//! Instead of relying on an external Minkowski-sum implementation, the engine
//! decomposes polygons into convex pieces (triangulation + Hertel-Mehlhorn
//! merging) and builds NFPs as unions of exact convex Minkowski sums:
//!
//! ```text
//! outer_nfp(A, B) = A âٹ• (-B) = â‹ƒ (Ai âٹ• -Bj)
//! ```
//!
//! Conventions:
//! * `outer_nfp(A, B)` is the set of translation vectors `t` for which
//!   `t + B` intersects `A`. Translation vectors are applied to `B` in
//!   absolute coordinates.
//! * `inner_nfp(C, B)` is the set of translations `t` for which `t + B` is
//!   fully contained in `C` (respecting `C`'s holes).
//!
//! Holes:
//! * A hole `H` of `A` carves `inner_nfp(H, B)` out of `A`'s outer NFP
//!   (translations that put `B` entirely inside the hole do not touch any
//!   material of `A`).
//! * A hole `H` of container `C` removes `outer_nfp(H, B)` from the IFP
//!   (translations where `B` overlaps the hole are not allowed).

use clipper2::Paths as C2Paths;

use crate::boolean::*;
use crate::geom::*;


fn point_eq(a: Point, b: Point) -> bool {
    a.almost_equal(b, 1e-7)
}

// ---------------------------------------------------------------------------
// Triangulation
// ---------------------------------------------------------------------------

/// Triangulate a simple ring with earcut. Returns CCW triangles.
pub fn triangulate_ring(ring: &Ring) -> Vec<Ring> {
    let mut r = remove_redundant_points(ring, 1e-9);
    if r.len() < 3 {
        return Vec::new();
    }
    ensure_ccw(&mut r);
    let mut data: Vec<f64> = Vec::with_capacity(r.len() * 2);
    for p in &r {
        data.push(p.x);
        data.push(p.y);
    }
    let idx = match earcutr::earcut(&data, &[], 2) {
        Ok(i) => i,
        Err(_) => return Vec::new(),
    };
    let mut tris = Vec::with_capacity(idx.len() / 3);
    for ch in idx.chunks_exact(3) {
        let mut tri = vec![r[ch[0]], r[ch[1]], r[ch[2]]];
        if area_abs(&tri) > 1e-9 {
            ensure_ccw(&mut tri);
            tris.push(tri);
        }
    }
    tris
}

// ---------------------------------------------------------------------------
// Convex decomposition (triangulation + Hertel-Mehlhorn merging)
// ---------------------------------------------------------------------------

fn is_convex_ccw(ring: &[Point]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    for i in 0..n {
        let prev = ring[(i + n - 1) % n];
        let cur = ring[i];
        let next = ring[(i + 1) % n];
        let cross = (cur - prev).cross(next - cur);
        let scale = (cur - prev).norm() * (next - cur).norm();
        if cross < -1e-9 * scale.max(1e-12) {
            return false;
        }
    }
    signed_area(ring) > 0.0
}

/// Merge two convex CCW polygons sharing an oppositely oriented edge.
/// Returns `None` if they do not share an edge or the union is not convex.
fn try_merge_convex(p1: &[Point], p2: &[Point]) -> Option<Ring> {
    let n = p1.len();
    let m = p2.len();
    for i in 0..n {
        let a = p1[i];
        let b = p1[(i + 1) % n];
        for j in 0..m {
            if point_eq(p2[j], b) && point_eq(p2[(j + 1) % m], a) {
                // Follow p1 from b to a, then p2 from the vertex after a to
                // the vertex before b.
                let mut merged: Ring = Vec::with_capacity(n + m - 2);
                let mut k = (i + 1) % n;
                loop {
                    merged.push(p1[k]);
                    if k == i {
                        break;
                    }
                    k = (k + 1) % n;
                }
                let mut k = (j + 2) % m;
                while k != j {
                    merged.push(p2[k]);
                    k = (k + 1) % m;
                }
                if merged.len() >= 3 {
                    let cleaned = remove_redundant_points(&merged, 1e-9);
                    if cleaned.len() >= 3 && is_convex_ccw(&cleaned) {
                        return Some(cleaned);
                    }
                }
                return None;
            }
        }
    }
    None
}

/// Decompose a simple polygon into convex pieces (all CCW).
pub fn convex_decompose(ring: &Ring) -> Vec<Ring> {
    let mut outer = remove_redundant_points(ring, 1e-9);
    ensure_ccw(&mut outer);
    if is_convex_ccw(&outer) {
        return vec![outer];
    }
    let mut pieces = triangulate_ring(ring);
    if pieces.len() <= 1 {
        return pieces;
    }
    let mut changed = true;
    while changed {
        changed = false;
        'outer: for i in 0..pieces.len() {
            for j in (i + 1)..pieces.len() {
                if let Some(merged) = try_merge_convex(&pieces[i], &pieces[j]) {
                    pieces[i] = merged;
                    pieces.remove(j);
                    changed = true;
                    break 'outer;
                }
            }
        }
    }
    pieces
}

// ---------------------------------------------------------------------------
// Convex Minkowski sum
// ---------------------------------------------------------------------------

fn half_plane(v: Point) -> u8 {
    if v.y > 0.0 || (v.y.abs() <= 1e-12 && v.x >= 0.0) {
        0
    } else {
        1
    }
}

fn angle_less(a: Point, b: Point) -> bool {
    let ha = half_plane(a);
    let hb = half_plane(b);
    if ha != hb {
        ha < hb
    } else {
        a.cross(b) > 0.0
    }
}

fn angle_equal(a: Point, b: Point) -> bool {
    let cross = a.cross(b);
    let scale = (a.norm() * b.norm()).max(1e-12);
    cross.abs() <= 1e-10 * scale && a.dot(b) > 0.0
}

/// Rotate a convex CCW polygon so it starts at its lowest-y (then lowest-x)
/// vertex.
fn rotate_to_lowest(poly: &[Point]) -> Ring {
    let mut best = 0;
    for (i, p) in poly.iter().enumerate() {
        let b = poly[best];
        if p.y < b.y - 1e-12 || ((p.y - b.y).abs() <= 1e-12 && p.x < b.x) {
            best = i;
        }
    }
    let mut out = Vec::with_capacity(poly.len());
    for k in 0..poly.len() {
        out.push(poly[(best + k) % poly.len()]);
    }
    out
}

fn edge_vectors(poly: &[Point]) -> Vec<Point> {
    let n = poly.len();
    (0..n).map(|i| poly[(i + 1) % n] - poly[i]).collect()
}

/// Exact Minkowski sum of two convex CCW polygons.
pub fn convex_minkowski(a: &Ring, b: &Ring) -> Ring {
    if a.len() < 3 || b.len() < 3 {
        return Vec::new();
    }
    let mut pa = rotate_to_lowest(a);
    let mut pb = rotate_to_lowest(b);
    // Ensure CCW (the sum formula requires consistent edge-angle ordering).
    if signed_area(&pa) < 0.0 {
        pa.reverse();
        pa = rotate_to_lowest(&pa);
    }
    if signed_area(&pb) < 0.0 {
        pb.reverse();
        pb = rotate_to_lowest(&pb);
    }
    let ea = edge_vectors(&pa);
    let eb = edge_vectors(&pb);
    let (n, m) = (ea.len(), eb.len());
    let (mut i, mut j) = (0usize, 0usize);
    let mut cur = pa[0] + pb[0];
    let mut res: Ring = Vec::with_capacity(n + m + 1);
    res.push(cur);
    let max_steps = n + m + 2;
    let mut steps = 0;
    while (i < n || j < m) && steps < max_steps {
        steps += 1;
        let step = if i < n && j < m {
            if angle_equal(ea[i], eb[j]) {
                let s = ea[i] + eb[j];
                i += 1;
                j += 1;
                s
            } else if angle_less(ea[i], eb[j]) {
                let s = ea[i];
                i += 1;
                s
            } else {
                let s = eb[j];
                j += 1;
                s
            }
        } else if i < n {
            let s = ea[i];
            i += 1;
            s
        } else {
            let s = eb[j];
            j += 1;
            s
        };
        cur = cur + step;
        res.push(cur);
    }
    // Last point equals the first one; drop it.
    if res.len() > 1 && point_eq(res[0], res[res.len() - 1]) {
        res.pop();
    }
    let cleaned = remove_redundant_points(&res, 1e-9);
    if cleaned.len() >= 3 {
        let mut cleaned = cleaned;
        ensure_ccw(&mut cleaned);
        cleaned
    } else {
        Vec::new()
    }
}

fn negate_ring(ring: &Ring) -> Ring {
    ring.iter().map(|p| Point::new(-p.x, -p.y)).collect()
}

/// Cover a detailed polygon with local hulls. Each source point remains
/// inside the cover, while concavities spanning cells remain available.
fn convex_cover(ring: &Ring) -> Vec<Ring> {
    const CELLS: usize = 4;
    let bb = bounds(ring);
    let source = CPaths::from(ring_to_path(ring));
    let cell_width = bb.width / CELLS as f64;
    let cell_height = bb.height / CELLS as f64;
    let mut pieces = Vec::new();
    for row in 0..CELLS {
        for col in 0..CELLS {
            let cell = Rect {
                x: bb.x + col as f64 * cell_width,
                y: bb.y + row as f64 * cell_height,
                width: cell_width,
                height: cell_height,
            };
            let clipped = intersect_paths(
                source.clone(),
                CPaths::from(ring_to_path(&rect_ring(cell))),
            );
            let points: Ring = paths_to_rings(&clipped).into_iter().flatten().collect();
            let hull = convex_hull(&points);
            if hull.len() >= 3 {
                pieces.push(hull);
            }
        }
    }
    pieces
}

/// Union of the Minkowski sums of each convex piece of A and each negated
/// convex piece of B.
fn minkowski_decomposed(a: &Ring, b: &Ring, bounded_effort: bool) -> CPaths {
    let mut pa = convex_decompose(a);
    let mut pb = convex_decompose(b);
    if pa.is_empty() || pb.is_empty() {
        return CPaths::default();
    }
    if bounded_effort && pa.len().saturating_mul(pb.len()) > 192 {
        if pa.len() > 16 {
            pa = convex_cover(a);
        }
        if pb.len() > 16 {
            pb = convex_cover(b);
        }
    }
    let pb: Vec<Ring> = pb.iter().map(negate_ring).collect();
    let mut combined = CPaths::default();
    for x in &pa {
        // Adjacent convex pieces produce heavily overlapping sums. Union
        // small groups first to avoid clipping every internal edge at once.
        for batch in pb.chunks(24) {
            let mut sums = CPaths::default();
            for y in batch {
                let sum = convex_minkowski(x, y);
                if sum.len() >= 3 && area_abs(&sum) > 1e-12 {
                    sums.push(ring_to_path(&sum));
                }
            }
            if sums.len() > 1 && (pa.len() > 1 || pb.len() > batch.len()) {
                sums = union_paths(sums, CPaths::default());
            }
            combined.push(sums);
        }
    }
    union_paths(combined, CPaths::default())
}

// ---------------------------------------------------------------------------
// Outer NFP
// ---------------------------------------------------------------------------

/// Outer NFP of two simple rings as Clipper paths (outer boundary plus any
/// inner rings carved by concavities). Translation vectors apply to `B`.
pub fn outer_nfp_paths(a: &Ring, b: &Ring) -> CPaths {
    outer_nfp_paths_with_effort(a, b, false)
}

pub(crate) fn outer_nfp_paths_with_effort(a: &Ring, b: &Ring, bounded_effort: bool) -> CPaths {
    if a.len() < 3 || b.len() < 3 {
        return CPaths::default();
    }
    let res = minkowski_decomposed(a, b, bounded_effort);
    paths_remove_small(&res, 1e-9)
}

/// Even-odd containment test against a set of Clipper rings produced by a
/// union/difference operation (positive outers, negative holes).
pub fn paths_contain_point(paths: &CPaths, p: Point) -> bool {
    let mut inside = false;
    for r in paths_to_rings(paths) {
        if point_in_ring(p, &r) {
            inside = !inside;
        }
    }
    inside
}

fn paths_remove_small(paths: &CPaths, min_area: f64) -> CPaths {
    let kept: Vec<Ring> = paths_to_rings(paths)
        .into_iter()
        .filter(|r| r.len() >= 3 && area_abs(r) > min_area)
        .map(|r| remove_redundant_points(&r, 1e-9))
        .filter(|r| r.len() >= 3)
        .collect();
    rings_to_paths(&kept)
}

/// Outer NFP of a shape (with holes) against a part outer ring:
/// `nfp(A.outer, B) \ â‹ƒ inner_nfp(A.hole, B)`.
pub fn outer_nfp_shape_paths(a: &Shape, b: &Ring) -> CPaths {
    let mut nfp = outer_nfp_paths(&a.outer, b);
    for hole in &a.holes {
        if hole.len() < 3 {
            continue;
        }
        let hole_fit = inner_nfp_shape_paths(&Shape::new(hole.clone()), b);
        if !hole_fit.is_empty() {
            nfp = difference_paths(nfp, hole_fit);
        }
    }
    paths_remove_small(&nfp, 1e-9)
}

/// Largest ring from a set of Clipper paths (falls back to any ring).
pub fn largest_ring(paths: &CPaths) -> Option<Ring> {
    let mut best: Option<(f64, Ring)> = None;
    for r in paths_to_rings(paths) {
        let a = signed_area(&r);
        if a > 0.0 && best.as_ref().map_or(true, |(ba, _)| a > *ba) {
            let r = remove_redundant_points(&r, 1e-9);
            if r.len() >= 3 {
                best = Some((a, r));
            }
        }
    }
    if best.is_none() {
        for mut r in paths_to_rings(paths) {
            let a = area_abs(&r);
            if a > 0.0 {
                ensure_ccw(&mut r);
                let r = remove_redundant_points(&r, 1e-9);
                if r.len() >= 3 && best.as_ref().map_or(true, |(ba, _)| a > *ba) {
                    best = Some((a, r));
                }
            }
        }
    }
    best.map(|(_, r)| r)
}

/// Outer NFP outer boundary as a single ring (largest component).
pub fn outer_nfp(a: &Ring, b: &Ring) -> Option<Ring> {
    largest_ring(&outer_nfp_paths(a, b))
}

// ---------------------------------------------------------------------------
// Inner NFP (IFP)
// ---------------------------------------------------------------------------

/// Inner NFP of a container shape (outer ring + holes) and a part outer ring.
///
/// Returns the set of translation vectors `t` (applied to the part) for which
/// `t + part` lies completely inside the container material.
pub fn inner_nfp_shape_paths(container: &Shape, part: &Ring) -> CPaths {
    if container.outer.len() < 3 || part.len() < 3 {
        return CPaths::default();
    }
    let mut c = container.outer.clone();
    let mut b = part.clone();
    c = remove_redundant_points(&c, 1e-9);
    ensure_cw(&mut c); // hole in the frame must be clockwise for earcut
    ensure_ccw(&mut b);

    let cb = bounds(&c);
    let bb = bounds(&b);
    if bb.width > cb.width + 1e-7 || bb.height > cb.height + 1e-7 {
        return CPaths::default();
    }
    // A rectangular sheet with no holes only needs the part's extrema.
    if container.holes.is_empty()
        && c.len() == 4
        && c.iter().all(|p| {
            (p.x == cb.x || p.x == cb.max_x()) && (p.y == cb.y || p.y == cb.max_y())
        })
        && (area_abs(&c) - cb.width * cb.height).abs() < 1e-7
    {
        let fit = Rect {
            x: cb.x - bb.x,
            y: cb.y - bb.y,
            width: cb.width - bb.width,
            height: cb.height - bb.height,
        };
        return if fit.width > 1e-7 && fit.height > 1e-7 {
            CPaths::from(ring_to_path(&rect_ring(fit)))
        } else {
            CPaths::default()
        };
    }

    // Frame R = bbox(C) expanded by bbox(B) dimensions plus a margin.
    let margin = bb.width.max(bb.height) + cb.width.max(cb.height) * 0.01 + 1.0;
    let frame_rect = Rect {
        x: cb.x - bb.width - margin,
        y: cb.y - bb.height - margin,
        width: cb.width + bb.width * 2.0 + 2.0 * margin,
        height: cb.height + bb.height * 2.0 + 2.0 * margin,
    };
    let frame = rect_ring(frame_rect);

    // Triangulate R \ C with earcut: outer ring = frame, hole = C.
    let mut data: Vec<f64> = Vec::with_capacity((frame.len() + c.len()) * 2);
    for p in &frame {
        data.push(p.x);
        data.push(p.y);
    }
    let hole_start = frame.len();
    for p in &c {
        data.push(p.x);
        data.push(p.y);
    }
    let tri_idx = match earcutr::earcut(&data, &[hole_start], 2) {
        Ok(t) => t,
        Err(_) => return CPaths::default(),
    };
    if tri_idx.len() < 3 {
        return CPaths::default();
    }
    let mut pts: Vec<Point> = Vec::with_capacity(frame.len() + c.len());
    pts.extend_from_slice(&frame);
    pts.extend_from_slice(&c);

    let mut complement: Vec<Ring> = Vec::new();
    for ch in tri_idx.chunks_exact(3) {
        let mut tri = vec![pts[ch[0]], pts[ch[1]], pts[ch[2]]];
        if area_abs(&tri) > 1e-9 {
            ensure_ccw(&mut tri);
            complement.push(tri);
        }
    }
    if complement.is_empty() {
        return CPaths::default();
    }

    // Q = (R \ C) âٹ• (-B). The complement is convex (each triangle), B is
    // decomposed into convex pieces; union all pairwise Minkowski sums.
    let neg_pieces: Vec<Ring> = convex_decompose(&b).iter().map(negate_ring).collect();
    if neg_pieces.is_empty() {
        return CPaths::default();
    }
    let mut grown = CPaths::default();
    for tri in &complement {
        for np in &neg_pieces {
            let s = convex_minkowski(tri, np);
            if s.len() >= 3 && area_abs(&s) > 1e-12 {
                grown.push(ring_to_path(&s));
            }
        }
    }
    let q = union_paths(grown, CPaths::default());

    // IFP = R \ Q, clipped to bbox(C) - bbox(B) to drop frame artifacts.
    let frame_paths = rings_to_paths(&[frame]);
    let res = difference_paths(frame_paths, q);
    let clip = rect_ring(Rect {
        x: cb.x - bb.max_x(),
        y: cb.y - bb.max_y(),
        width: (cb.max_x() - bb.x) - (cb.x - bb.max_x()),
        height: (cb.max_y() - bb.y) - (cb.y - bb.max_y()),
    });
    let mut res = intersect_paths(res, rings_to_paths(&[clip]));

    // Subtract overlaps with container holes.
    for hole in &container.holes {
        if hole.len() < 3 {
            continue;
        }
        let hole_overlap = outer_nfp_paths(hole, &b);
        if !hole_overlap.is_empty() {
            res = difference_paths(res, hole_overlap);
        }
    }

    // Filter degenerate slivers.
    let min_area = 1e-6 * (cb.width * cb.height).max(1.0);
    paths_remove_small(&res, min_area)
}

/// Inner NFP for a simple container ring (no holes).
pub fn inner_nfp_paths(container: &Ring, part: &Ring) -> CPaths {
    inner_nfp_shape_paths(&Shape::new(container.clone()), part)
}

/// Convenience wrapper returning the IFP rings of `inner_nfp_paths`.
pub fn inner_nfp(container: &Ring, part: &Ring) -> Vec<Ring> {
    paths_to_rings(&inner_nfp_paths(container, part))
}

/// Does `part` fit inside `container` at all?
pub fn part_fits(container: &Ring, part: &Ring) -> bool {
    !inner_nfp_paths(container, part).is_empty()
}

/// Only used to keep the Clipper type import meaningful for downstream users.
pub type NfpPaths = C2Paths<NestScale>;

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

    fn l_shape() -> Ring {
        vec![
            Point::new(0.0, 0.0),
            Point::new(30.0, 0.0),
            Point::new(30.0, 10.0),
            Point::new(10.0, 10.0),
            Point::new(10.0, 30.0),
            Point::new(0.0, 30.0),
        ]
    }

    fn random_star(rng: &mut rand::rngs::StdRng, center: Point) -> Ring {
        use rand::Rng;
        let n = rng.random_range(5..10);
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            let ang = std::f64::consts::TAU * i as f64 / n as f64;
            let r = rng.random_range(4.0..18.0);
            pts.push(center + Point::new(r * ang.cos(), r * ang.sin()));
        }
        let mut pts: Ring = remove_redundant_points(&pts, 1e-9);
        ensure_ccw(&mut pts);
        pts
    }

    #[test]
    fn outer_nfp_matches_actual_overlap() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        for iter in 0..4 {
            let a = random_star(&mut rng, Point::new(0.0, 0.0));
            let b = random_star(&mut rng, Point::new(0.0, 0.0));
            let nfp = outer_nfp_paths(&a, &b);
            for _ in 0..40 {
                let t = Point::new(
                    rng.random_range(-40.0..40.0),
                    rng.random_range(-40.0..40.0),
                );
                let bt = translate_ring(&b, t);
                let inter = intersect_paths(
                    rings_to_paths(&[a.clone()]),
                    rings_to_paths(&[bt]),
                );
                let overlap_area = paths_signed_area(&inter);
                let in_nfp = paths_contain_point(&nfp, t);
                if overlap_area > 1.0 {
                    assert!(in_nfp, "iter {iter}: overlap {overlap_area} but t={t:?} not in NFP");
                }
                if overlap_area < 1e-6 {
                    assert!(
                        !in_nfp,
                        "iter {iter}: no overlap (area {overlap_area}) but t={t:?} in NFP; a={a:?} b={b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn inner_nfp_only_returns_valid_translations() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let container = l_shape();
        let part = rect(0.0, 0.0, 4.0, 3.0);
        let ifp = inner_nfp_paths(&container, &part);
        let cb = bounds(&container);
        for _ in 0..80 {
            let t = Point::new(
                rng.random_range(cb.x - 5.0..cb.max_x()),
                rng.random_range(cb.y - 5.0..cb.max_y()),
            );
            if paths_contain_point(&ifp, t) {
                let moved = translate_ring(&part, t);
                let inside = difference_paths(
                    rings_to_paths(&[moved]),
                    rings_to_paths(&[container.clone()]),
                );
                assert!(
                    paths_signed_area(&inside).abs() < 1e-3,
                    "IFP said t={t:?} fits but part leaves container by {}",
                    paths_signed_area(&inside)
                );
            }
        }
        // A clearly valid translation must be inside.
        assert!(paths_contain_point(&ifp, Point::new(1.0, 1.0)));
    }

    #[test]
    fn convex_minkowski_of_squares() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = vec![
            Point::new(0.0, 0.0),
            Point::new(4.0, 0.0),
            Point::new(4.0, 4.0),
            Point::new(0.0, 4.0),
        ];
        let s = convex_minkowski(&a, &b);
        let bb = bounds(&s);
        assert!((bb.min_x() - 0.0).abs() < 1e-9);
        assert!((bb.max_x() - 14.0).abs() < 1e-9);
        assert!((area_abs(&s) - 196.0).abs() < 1e-6);
    }

    #[test]
    fn convex_minkowski_triangle_square() {
        let tri = vec![
            Point::new(10.0, 10.0),
            Point::new(30.0, 10.0),
            Point::new(10.0, 30.0),
        ];
        let sq = rect(0.0, 0.0, 5.0, 5.0);
        let s = convex_minkowski(&tri, &sq);
        // Expected area 425 (25x25 square minus a leg-20 corner triangle).
        assert!((area_abs(&s) - 425.0).abs() < 1e-6, "area={}", area_abs(&s));
        assert!(is_convex_ccw(&s));
    }

    #[test]
    fn convex_minkowski_negative_pattern() {
        let tri = vec![
            Point::new(10.0, 10.0),
            Point::new(30.0, 10.0),
            Point::new(10.0, 30.0),
        ];
        let neg_sq = vec![
            Point::new(0.0, 0.0),
            Point::new(-5.0, 0.0),
            Point::new(-5.0, -5.0),
            Point::new(0.0, -5.0),
        ];
        let s = convex_minkowski(&tri, &neg_sq);
        assert!((area_abs(&s) - 425.0).abs() < 1e-6, "area={}", area_abs(&s));
        let bb = bounds(&s);
        assert!((bb.min_x() - 5.0).abs() < 1e-9);
        assert!((bb.min_y() - 5.0).abs() < 1e-9);
        assert!((bb.max_x() - 30.0).abs() < 1e-9);
        assert!((bb.max_y() - 30.0).abs() < 1e-9);
    }

    #[test]
    fn decomposition_of_l_shape() {
        let pieces = convex_decompose(&l_shape());
        assert!(!pieces.is_empty());
        let total: f64 = pieces.iter().map(|p| area_abs(p)).sum();
        assert!((total - 500.0).abs() < 1e-6, "total={total}");
        for p in &pieces {
            assert!(is_convex_ccw(p));
        }
    }

    #[test]
    fn decomposition_of_concave_polygon_keeps_area() {
        // A star-like / U shape.
        let u = vec![
            Point::new(0.0, 0.0),
            Point::new(30.0, 0.0),
            Point::new(30.0, 30.0),
            Point::new(22.0, 30.0),
            Point::new(22.0, 8.0),
            Point::new(8.0, 8.0),
            Point::new(8.0, 30.0),
            Point::new(0.0, 30.0),
        ];
        let pieces = convex_decompose(&u);
        let total: f64 = pieces.iter().map(|p| area_abs(p)).sum();
        assert!((total - area_abs(&u)).abs() < 1e-6, "total={total} expected={}", area_abs(&u));
        for p in &pieces {
            assert!(is_convex_ccw(p));
        }
    }

    #[test]
    fn outer_nfp_of_squares() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(0.0, 0.0, 4.0, 4.0);
        let nfp = outer_nfp(&a, &b).expect("nfp");
        let bb = bounds(&nfp);
        assert!((bb.min_x() - -4.0).abs() < 1e-6, "minx {}", bb.min_x());
        assert!((bb.max_x() - 10.0).abs() < 1e-6, "maxx {}", bb.max_x());
        assert!((bb.min_y() - -4.0).abs() < 1e-6);
        assert!((bb.max_y() - 10.0).abs() < 1e-6);
        assert!((area_abs(&nfp) - 196.0).abs() < 1e-3, "area {}", area_abs(&nfp));
    }

    #[test]
    fn outer_nfp_of_offset_part() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(3.0, 2.0, 4.0, 4.0);
        let nfp = outer_nfp(&a, &b).expect("nfp");
        // t + B overlaps A  <=>  t in {a - b}: x in [-7, 7], y in [-6, 8]
        let bb = bounds(&nfp);
        assert!((bb.min_x() - -7.0).abs() < 1e-6, "minx {}", bb.min_x());
        assert!((bb.max_x() - 7.0).abs() < 1e-6, "maxx {}", bb.max_x());
        assert!((bb.min_y() - -6.0).abs() < 1e-6);
        assert!((bb.max_y() - 8.0).abs() < 1e-6);
    }

    #[test]
    fn outer_nfp_of_concave_shape_has_hole() {
        // U shape vs a small block that fits in the notch: the NFP must
        // exclude translations where the part sits inside the notch.
        let u = vec![
            Point::new(0.0, 0.0),
            Point::new(30.0, 0.0),
            Point::new(30.0, 30.0),
            Point::new(22.0, 30.0),
            Point::new(22.0, 8.0),
            Point::new(8.0, 8.0),
            Point::new(8.0, 30.0),
            Point::new(0.0, 30.0),
        ];
        let b = rect(0.0, 0.0, 4.0, 4.0);
        let paths = outer_nfp_paths(&u, &b);
        // (12, 14) places B at x:[12,16], y:[14,18] fully inside the notch.
        assert!(!paths_contain_point(&paths, Point::new(12.0, 14.0)));
        // (2, 2) overlaps the left arm (B at x:[2,6], y:[2,6]).
        assert!(paths_contain_point(&paths, Point::new(2.0, 2.0)));
        // (26, 2) overlaps the right arm.
        assert!(paths_contain_point(&paths, Point::new(26.0, 2.0)));
    }

    #[test]
    fn outer_nfp_concave_contains_forbidden_point() {
        // L-shape vs small square: the notch of the L is not part of the NFP.
        let a = l_shape();
        let b = rect(0.0, 0.0, 5.0, 5.0);
        let nfp = outer_nfp(&a, &b).expect("nfp");
        assert!(!point_in_ring(Point::new(20.0, 20.0), &nfp));
        assert!(point_in_ring(Point::new(5.0, 5.0), &nfp));
    }

    #[test]
    fn inner_nfp_of_squares() {
        let c = rect(0.0, 0.0, 100.0, 50.0);
        let b = rect(0.0, 0.0, 20.0, 10.0);
        let rings = inner_nfp(&c, &b);
        assert!(!rings.is_empty());
        let bb = bounds(&rings[0]);
        assert!((bb.min_x() - 0.0).abs() < 1e-5, "minx {}", bb.min_x());
        assert!((bb.max_x() - 80.0).abs() < 1e-5, "maxx {}", bb.max_x());
        assert!((bb.min_y() - 0.0).abs() < 1e-5);
        assert!((bb.max_y() - 40.0).abs() < 1e-5);
        assert!((area_abs(&rings[0]) - 3200.0).abs() < 1e-2, "area {}", area_abs(&rings[0]));
    }

    #[test]
    fn inner_nfp_of_offset_part() {
        let c = rect(0.0, 0.0, 100.0, 50.0);
        let b = rect(10.0, 10.0, 20.0, 10.0);
        let rings = inner_nfp(&c, &b);
        assert!(!rings.is_empty());
        let bb = bounds(&rings[0]);
        assert!((bb.min_x() - -10.0).abs() < 1e-5, "minx {}", bb.min_x());
        assert!((bb.max_x() - 70.0).abs() < 1e-5, "maxx {}", bb.max_x());
        assert!((bb.min_y() - -10.0).abs() < 1e-5);
        assert!((bb.max_y() - 30.0).abs() < 1e-5);
        assert!((area_abs(&rings[0]) - 3200.0).abs() < 1e-2);
    }

    #[test]
    fn inner_nfp_l_shape_container() {
        let c = l_shape();
        let b = rect(0.0, 0.0, 5.0, 5.0);
        let rings = inner_nfp(&c, &b);
        assert!(!rings.is_empty());
        let total: f64 = rings.iter().map(|r| area_abs(r)).sum();
        // Eroded L: 25x5 horizontal bar + 5x20 vertical bar = 225.
        assert!((total - 225.0).abs() < 1.0, "total {total}");
        // Translation (0,0) keeps B inside the L.
        let any_contains = rings.iter().any(|r| point_in_ring(Point::new(0.0, 0.0), r));
        assert!(any_contains);
        // Translation (20,20) is in the notch -> not allowed.
        let any_notch = rings.iter().any(|r| point_in_ring(Point::new(20.0, 20.0), r));
        assert!(!any_notch);
    }

    #[test]
    fn inner_nfp_part_too_big() {
        let c = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(0.0, 0.0, 20.0, 5.0);
        let rings = inner_nfp(&c, &b);
        let total: f64 = rings.iter().map(|r| area_abs(r)).sum();
        assert!(total < 1e-3, "expected no fit, got {total}");
    }

    #[test]
    fn inner_nfp_concave_part_inside_square() {
        // Part is an L shape (concave) inside a 50x50 square.
        let c = rect(0.0, 0.0, 50.0, 50.0);
        let b = l_shape(); // bounds 30x30, area 500
        let rings = inner_nfp(&c, &b);
        assert!(!rings.is_empty());
        let bb = bounds(&rings[0]);
        assert!((bb.min_x() - 0.0).abs() < 1e-4, "minx {}", bb.min_x());
        assert!((bb.max_x() - 20.0).abs() < 1e-4, "maxx {}", bb.max_x());
        assert!((bb.min_y() - 0.0).abs() < 1e-4);
        assert!((bb.max_y() - 20.0).abs() < 1e-4);
        // For a concave part the IFP is a subset of the bbox product, at
        // most 20x20.
        let total: f64 = rings.iter().map(|r| area_abs(r)).sum();
        assert!(total <= 400.0 + 1e-3, "total {total}");
    }

    #[test]
    fn inner_nfp_with_container_hole() {
        // 100x50 sheet with a 20x20 hole at (40,15)-(60,35).
        let sheet = Shape::with_holes(
            rect(0.0, 0.0, 100.0, 50.0),
            vec![rect(40.0, 15.0, 20.0, 20.0)],
        );
        let part = rect(0.0, 0.0, 10.0, 10.0);
        let paths = inner_nfp_shape_paths(&sheet, &part);
        let rings = paths_to_rings(&paths);
        // Signed sum: outer + hole = 3600 - 900 = 2700.
        // (Overlap NFP of the 20x20 hole for the 10x10 part is 30x30 = 900.)
        let total: f64 = rings.iter().map(|r| signed_area(r)).sum();
        assert!((total - 2700.0).abs() < 2.0, "total {total}");
        // Cannot place through the hole: probe at t=(45,20) overlaps hole.
        assert!(!paths_contain_point(&paths, Point::new(45.0, 20.0)));
        // t=(1,1) is fine.
        assert!(paths_contain_point(&paths, Point::new(1.0, 1.0)));
    }

    #[test]
    fn outer_nfp_shape_carves_hole_fit() {
        // Frame-like A: 40x40 outer with a 20x20 hole at (10,10)-(30,30).
        let a = Shape::with_holes(
            rect(0.0, 0.0, 40.0, 40.0),
            vec![rect(10.0, 10.0, 20.0, 20.0)],
        );
        let b = rect(0.0, 0.0, 8.0, 8.0);
        let paths = outer_nfp_shape_paths(&a, &b);
        // t=(15,15) puts B fully inside the hole -> free.
        assert!(!paths_contain_point(&paths, Point::new(15.0, 15.0)));
        // t=(2,2) overlaps material -> forbidden.
        assert!(paths_contain_point(&paths, Point::new(2.0, 2.0)));
        // t=(15,5) puts B over the hole's bottom border material -> forbidden.
        assert!(paths_contain_point(&paths, Point::new(15.0, 5.0)));
    }
}
