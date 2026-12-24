//! DXF import (LINE, LWPOLYLINE, POLYLINE, CIRCLE, ARC, ELLIPSE, SPLINE,
//! INSERT blocks) and export.

use std::path::Path;

use dxf::entities::{Arc, Circle, Ellipse, Entity, EntityType, Insert, LwPolyline, Polyline, Spline};
use dxf::Drawing;

use crate::boolean::remove_redundant_points;
use crate::geom::{Point, Ring};

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

/// Load a DXF file and return all closed rings found in model space.
pub fn parse_dxf_file(path: impl AsRef<Path>, tolerance: f64) -> Result<Vec<Ring>, String> {
    let path = path.as_ref();
    let drawing = Drawing::load_file(path)
        .map_err(|e| format!("failed to read DXF {}: {e}", path.display()))?;
    Ok(rings_from_drawing(&drawing, tolerance.max(1e-4)))
}

/// Parse a DXF document from a string.
pub fn parse_dxf_str(text: &str, tolerance: f64) -> Result<Vec<Ring>, String> {
    let mut bytes = text.as_bytes();
    let drawing = Drawing::load(&mut bytes).map_err(|e| format!("failed to parse DXF: {e}"))?;
    Ok(rings_from_drawing(&drawing, tolerance.max(1e-4)))
}

fn rings_from_drawing(drawing: &Drawing, tolerance: f64) -> Vec<Ring> {
    let mut closed: Vec<Ring> = Vec::new();
    let mut open: Vec<Vec<Point>> = Vec::new();
    for e in drawing.entities().filter(|e| !e.common.is_in_paper_space) {
        collect_entity(e, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], drawing, tolerance, &mut closed, &mut open, 0);
    }
    // Join open chains whose endpoints coincide.
    let joined = join_chains(open, 0.05_f64.max(tolerance * 4.0));
    let mut out: Vec<Ring> = Vec::new();
    // DXF is y-up while the engine works in SVG-like y-down coordinates:
    // mirror y on import (export mirrors it back).
    for r in closed.into_iter().chain(joined) {
        let r: Ring = r.iter().map(|p| Point::new(p.x, -p.y)).collect();
        let r = remove_redundant_points(&r, 1e-7);
        if r.len() >= 3 {
            out.push(r);
        }
    }
    out
}

fn map_pt(ts: &[f64; 6], x: f64, y: f64) -> Point {
    // ts = [a, b, c, d, tx, ty] => x' = a*x + b*y + tx, y' = c*x + d*y + ty
    Point::new(ts[0] * x + ts[1] * y + ts[4], ts[2] * x + ts[3] * y + ts[5])
}

fn concat_transform(parent: &[f64; 6], child: &[f64; 6]) -> [f64; 6] {
    // Apply child first, then parent.
    let a = parent[0] * child[0] + parent[1] * child[2];
    let b = parent[0] * child[1] + parent[1] * child[3];
    let c = parent[2] * child[0] + parent[3] * child[2];
    let d = parent[2] * child[1] + parent[3] * child[3];
    let tx = parent[0] * child[4] + parent[1] * child[5] + parent[4];
    let ty = parent[2] * child[4] + parent[3] * child[5] + parent[5];
    [a, b, c, d, tx, ty]
}

#[allow(clippy::too_many_arguments)]
fn collect_entity(
    e: &Entity,
    ts: &[f64; 6],
    drawing: &Drawing,
    tolerance: f64,
    closed: &mut Vec<Ring>,
    open: &mut Vec<Vec<Point>>,
    depth: u32,
) {
    match &e.specific {
        EntityType::Line(l) => {
            open.push(vec![map_pt(ts, l.p1.x, l.p1.y), map_pt(ts, l.p2.x, l.p2.y)]);
        }
        EntityType::Arc(a) => {
            let pts = arc_points(a, ts, tolerance);
            if a.start_angle.rem_euclid(360.0) == a.end_angle.rem_euclid(360.0)
                && (a.start_angle - a.end_angle).abs() > 1e-9
            {
                let mut ring = pts;
                if let Some(&first) = ring.first() {
                    if let Some(&last) = ring.last() {
                        if first.almost_equal(last, 1e-6) {
                            ring.pop();
                        }
                    }
                }
                closed.push(ring);
            } else {
                open.push(pts);
            }
        }
        EntityType::Circle(c) => {
            let pts = circle_points(c, ts, tolerance);
            closed.push(pts);
        }
        EntityType::Ellipse(el) => {
            let pts = ellipse_points(el, ts, tolerance);
            let full = ((el.end_parameter - el.start_parameter).abs() - std::f64::consts::TAU).abs()
                < 1e-6
                || (el.start_parameter - el.end_parameter).abs() < 1e-9;
            if full {
                let mut ring = pts;
                ring.pop();
                closed.push(ring);
            } else {
                open.push(pts);
            }
        }
        EntityType::LwPolyline(pl) => {
            let ring = lwpolyline_points(pl, ts, tolerance);
            push_maybe_closed(ring, pl.is_closed(), closed, open);
        }
        EntityType::Polyline(pl) => {
            let ring = polyline_points(pl, ts, tolerance);
            let is_closed = pl.is_closed();
            push_maybe_closed(ring, is_closed, closed, open);
        }
        EntityType::Spline(sp) => {
            let pts = spline_points(sp, ts, tolerance);
            push_maybe_closed(pts, sp.is_closed(), closed, open);
        }
        EntityType::Insert(ins) => {
            if depth > 8 {
                return;
            }
            collect_insert(ins, ts, drawing, tolerance, closed, open, depth);
        }
        _ => {}
    }
}

fn push_maybe_closed(mut pts: Vec<Point>, closed_flag: bool, closed: &mut Vec<Ring>, open: &mut Vec<Vec<Point>>) {
    if pts.len() < 2 {
        return;
    }
    let first = pts[0];
    let last = *pts.last().unwrap();
    if closed_flag || first.almost_equal(last, 1e-6) {
        if first.almost_equal(last, 1e-6) {
            pts.pop();
        }
        if pts.len() >= 3 {
            closed.push(pts);
        }
    } else {
        open.push(pts);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_insert(
    ins: &Insert,
    ts: &[f64; 6],
    drawing: &Drawing,
    tolerance: f64,
    closed: &mut Vec<Ring>,
    open: &mut Vec<Vec<Point>>,
    depth: u32,
) {
    let block = match drawing.blocks().find(|b| b.name == ins.name) {
        Some(b) => b,
        None => return,
    };
    let rot = ins.rotation.to_radians();
    let (s, c) = rot.sin_cos();
    let sx = ins.x_scale_factor;
    let sy = ins.y_scale_factor;
    // local transform: scale, rotate, translate
    let local = [
        c * sx,
        -s * sy,
        s * sx,
        c * sy,
        ins.location.x,
        ins.location.y,
    ];
    let ts2 = concat_transform(ts, &local);
    let cols = ins.column_count.max(1) as i32;
    let rows = ins.row_count.max(1) as i32;
    for row in 0..rows {
        for col in 0..cols {
            let off = [
                1.0,
                0.0,
                0.0,
                1.0,
                col as f64 * ins.column_spacing,
                row as f64 * ins.row_spacing,
            ];
            let ts3 = concat_transform(&ts2, &off);
            for be in &block.entities {
                collect_entity(be, &ts3, drawing, tolerance, closed, open, depth + 1);
            }
        }
    }
}

fn arc_step(radius: f64, tolerance: f64) -> f64 {
    let r = radius.abs().max(1e-9);
    let t = tolerance.max(1e-6).min(r * 0.5);
    let step = 2.0 * (1.0 - t / r).acos();
    step.clamp(1e-3, std::f64::consts::FRAC_PI_8)
}

fn arc_points(a: &Arc, ts: &[f64; 6], tolerance: f64) -> Vec<Point> {
    let start = a.start_angle.to_radians();
    let mut end = a.end_angle.to_radians();
    let mut sweep = end - start;
    if sweep <= 1e-9 {
        sweep += std::f64::consts::TAU;
    }
    end = start + sweep;
    let step = arc_step(a.radius, tolerance);
    let n = ((sweep / step).ceil() as usize).max(2);
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let ang = start + sweep * i as f64 / n as f64;
        let ang = if i == n { end } else { ang };
        pts.push(map_pt(
            ts,
            a.center.x + a.radius * ang.cos(),
            a.center.y + a.radius * ang.sin(),
        ));
    }
    pts
}

fn circle_points(c: &Circle, ts: &[f64; 6], tolerance: f64) -> Vec<Point> {
    let step = arc_step(c.radius, tolerance);
    let n = ((std::f64::consts::TAU / step).ceil() as usize).max(8);
    (0..n)
        .map(|i| {
            let ang = std::f64::consts::TAU * i as f64 / n as f64;
            map_pt(
                ts,
                c.center.x + c.radius * ang.cos(),
                c.center.y + c.radius * ang.sin(),
            )
        })
        .collect()
}

fn ellipse_points(el: &Ellipse, ts: &[f64; 6], tolerance: f64) -> Vec<Point> {
    let major = Point::new(el.major_axis.x, el.major_axis.y);
    let maj_len = major.norm().max(1e-9);
    let minor = Point::new(-major.y, major.x) * el.minor_axis_ratio;
    let start = el.start_parameter;
    let mut end = el.end_parameter;
    if (end - start).abs() < 1e-9 {
        end = start + std::f64::consts::TAU;
    }
    if end < start {
        end += std::f64::consts::TAU;
    }
    let r = maj_len.max(major.norm() * el.minor_axis_ratio.abs());
    let step = arc_step(r, tolerance);
    let sweep = end - start;
    let n = ((sweep / step).ceil() as usize).max(8);
    (0..=n)
        .map(|i| {
            let t = start + sweep * i as f64 / n as f64;
            let (s, c) = t.sin_cos();
            let p = Point::new(el.center.x, el.center.y) + major * c + minor * s;
            map_pt(ts, p.x, p.y)
        })
        .collect()
}

/// Append an arc defined by two endpoints and a bulge to `out` (excluding
/// the start point, including the end point).
fn append_bulge(out: &mut Vec<Point>, p1: Point, p2: Point, bulge: f64, tolerance: f64, ts: &[f64; 6]) {
    if bulge.abs() < 1e-9 {
        out.push(map_pt(ts, p2.x, p2.y));
        return;
    }
    let chord = p2 - p1;
    let c = chord.norm();
    if c < 1e-12 {
        return;
    }
    let theta = 4.0 * bulge.atan(); // signed sweep angle
    let left = Point::new(-chord.y / c, chord.x / c);
    let h = c * (1.0 - bulge * bulge) / (4.0 * bulge);
    let center = (p1 + p2) * 0.5 + left * h;
    let radius = (p1 - center).norm();
    let a1 = (p1 - center).y.atan2((p1 - center).x);
    let step = arc_step(radius, tolerance);
    let n = ((theta.abs() / step).ceil() as usize).max(2);
    for i in 1..=n {
        let ang = a1 + theta * i as f64 / n as f64;
        let p = center + Point::new(ang.cos(), ang.sin()) * radius;
        out.push(map_pt(ts, p.x, p.y));
    }
}

fn lwpolyline_points(pl: &LwPolyline, ts: &[f64; 6], tolerance: f64) -> Vec<Point> {
    let n = pl.vertices.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out: Vec<Point> = Vec::new();
    let first = Point::new(pl.vertices[0].x, pl.vertices[0].y);
    out.push(map_pt(ts, first.x, first.y));
    let seg_count = if pl.is_closed() { n } else { n.saturating_sub(1) };
    for i in 0..seg_count {
        let v1 = &pl.vertices[i];
        let v2 = &pl.vertices[(i + 1) % n];
        append_bulge(
            &mut out,
            Point::new(v1.x, v1.y),
            Point::new(v2.x, v2.y),
            v1.bulge,
            tolerance,
            ts,
        );
    }
    out
}

fn polyline_points(pl: &Polyline, ts: &[f64; 6], tolerance: f64) -> Vec<Point> {
    let verts: Vec<&dxf::entities::Vertex> = pl.vertices().collect();
    let n = verts.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out: Vec<Point> = Vec::new();
    let first = Point::new(verts[0].location.x, verts[0].location.y);
    out.push(map_pt(ts, first.x, first.y));
    let seg_count = if pl.is_closed() { n } else { n.saturating_sub(1) };
    for i in 0..seg_count {
        let v1 = verts[i];
        let v2 = verts[(i + 1) % n];
        append_bulge(
            &mut out,
            Point::new(v1.location.x, v1.location.y),
            Point::new(v2.location.x, v2.location.y),
            v1.bulge,
            tolerance,
            ts,
        );
    }
    out
}

fn uniform_clamped_knots(n: usize, degree: usize) -> Vec<f64> {
    let m = n + degree + 1;
    let inner = n - degree - 1;
    let mut knots = Vec::with_capacity(m);
    for _ in 0..=degree {
        knots.push(0.0);
    }
    for i in 1..=inner {
        knots.push(i as f64 / (inner + 1) as f64);
    }
    for _ in 0..=degree {
        knots.push(1.0);
    }
    knots
}

fn spline_points(sp: &Spline, ts: &[f64; 6], tolerance: f64) -> Vec<Point> {
    let ctrl: Vec<Point> = sp
        .control_points
        .iter()
        .map(|p| Point::new(p.x, p.y))
        .collect();
    if ctrl.len() < 2 {
        return sp
            .fit_points
            .iter()
            .map(|p| map_pt(ts, p.x, p.y))
            .collect();
    }
    let degree = sp.degree_of_curve.clamp(1, 3) as usize;
    let n = ctrl.len();
    let degree = degree.min(n - 1).max(1);
    let knots = if sp.knot_values.len() == n + degree + 1
        && sp.knot_values.iter().all(|knot| knot.is_finite())
        && sp.knot_values.windows(2).all(|pair| pair[0] <= pair[1])
        && sp.knot_values[n] > sp.knot_values[degree]
    {
        sp.knot_values.clone()
    } else {
        uniform_clamped_knots(n, degree)
    };
    let weights = (sp.weight_values.len() == n
        && sp.weight_values.iter().all(|&w| w.is_finite() && w > 0.0))
        .then_some(sp.weight_values.as_slice());
    let ctrl: Vec<[f64; 3]> = ctrl
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let w = weights.map_or(1.0, |weights| weights[i]);
            let point = map_pt(ts, p.x, p.y);
            [point.x * w, point.y * w, w]
        })
        .collect();
    let eval = |span: usize, t: f64| -> [f64; 3] {
        // De Boor with homogeneous coordinates.
        let mut d = [[0.0; 3]; 4];
        d[..=degree].copy_from_slice(&ctrl[span - degree..=span]);
        for r in 1..=degree {
            for j in (r..=degree).rev() {
                let i = span - degree + j;
                let denom = knots[i + degree + 1 - r] - knots[i];
                let alpha = if denom > 0.0 { (t - knots[i]) / denom } else { 0.0 };
                d[j] = std::array::from_fn(|axis| {
                    (1.0 - alpha) * d[j - 1][axis] + alpha * d[j][axis]
                });
            }
        }
        d[degree]
    };

    let mut points = Vec::new();
    for span in degree..n {
        let start = knots[span];
        let end = knots[span + 1];
        if end == start {
            continue;
        }
        // Each knot span is a cubic (or lower) in homogeneous coordinates.
        // Recover its Bézier control points from four values on that span.
        let p0 = eval(span, start);
        let p3 = eval(span, end);
        let at_third = eval(span, start + (end - start) / 3.0);
        let at_two_thirds = eval(span, end - (end - start) / 3.0);
        let first: [f64; 3] =
            std::array::from_fn(|i| (27.0 * at_third[i] - 8.0 * p0[i] - p3[i]) / 6.0);
        let second: [f64; 3] =
            std::array::from_fn(|i| (27.0 * at_two_thirds[i] - p0[i] - 8.0 * p3[i]) / 6.0);
        let p1 = std::array::from_fn(|i| (2.0 * first[i] - second[i]) / 3.0);
        let p2 = std::array::from_fn(|i| (2.0 * second[i] - first[i]) / 3.0);
        points.push(project_spline_point(p0));
        flatten_spline_span([p0, p1, p2, p3], tolerance * tolerance, 0, &mut points);
    }
    points.dedup_by(|a, b| a.almost_equal(*b, 1e-7));
    points
}

fn project_spline_point([x, y, w]: [f64; 3]) -> Point {
    Point::new(x / w, y / w)
}

fn flatten_spline_span(ctrl: [[f64; 3]; 4], tolerance2: f64, depth: u8, out: &mut Vec<Point>) {
    let [p0, p1, p2, p3] = ctrl.map(project_spline_point);
    let chord = p3 - p0;
    let distance2 = |p: Point| {
        let fraction = ((p - p0).dot(chord) / chord.norm2().max(f64::MIN_POSITIVE))
            .clamp(0.0, 1.0);
        (p - (p0 + chord * fraction)).norm2()
    };
    if depth == 12 || (distance2(p1) <= tolerance2 && distance2(p2) <= tolerance2) {
        out.push(p3);
        return;
    }
    let midpoint = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
    let ab = midpoint(ctrl[0], ctrl[1]);
    let bc = midpoint(ctrl[1], ctrl[2]);
    let cd = midpoint(ctrl[2], ctrl[3]);
    let abc = midpoint(ab, bc);
    let bcd = midpoint(bc, cd);
    let center = midpoint(abc, bcd);
    flatten_spline_span([ctrl[0], ab, abc, center], tolerance2, depth + 1, out);
    flatten_spline_span([center, bcd, cd, ctrl[3]], tolerance2, depth + 1, out);
}

/// Join open polylines end-to-end where endpoints match, returning closed
/// rings.
fn join_chains(chains: Vec<Vec<Point>>, tol: f64) -> Vec<Ring> {
    let mut pool: Vec<Vec<Point>> = chains.into_iter().filter(|c| c.len() >= 2).collect();
    let mut rings: Vec<Ring> = Vec::new();
    while !pool.is_empty() {
        let mut cur = pool.remove(0);
        loop {
            if cur.len() >= 4 && cur[0].almost_equal(*cur.last().unwrap(), tol) {
                cur.pop();
                rings.push(cur);
                break;
            }
            let start = cur[0];
            let end = *cur.last().unwrap();
            let mut extended = false;
            for i in 0..pool.len() {
                let os = pool[i][0];
                let oe = *pool[i].last().unwrap();
                if end.almost_equal(os, tol) {
                    let other = pool.remove(i);
                    cur.extend_from_slice(&other[1..]);
                    extended = true;
                    break;
                }
                if end.almost_equal(oe, tol) {
                    let mut other = pool.remove(i);
                    other.reverse();
                    cur.extend_from_slice(&other[1..]);
                    extended = true;
                    break;
                }
                if start.almost_equal(oe, tol) {
                    let mut other = pool.remove(i);
                    other.pop();
                    other.extend_from_slice(&cur);
                    cur = other;
                    extended = true;
                    break;
                }
                if start.almost_equal(os, tol) {
                    let mut other = pool.remove(i);
                    other.reverse();
                    other.pop();
                    other.extend_from_slice(&cur);
                    cur = other;
                    extended = true;
                    break;
                }
            }
            if !extended {
                // Open chain that cannot be closed: ignore it.
                break;
            }
        }
    }
    rings
}
// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// Append a closed R12 `POLYLINE` (with `VERTEX` entries and `SEQEND`).
fn write_polyline(out: &mut String, points: &[Point], layer: &str, closed: bool) {
    use std::fmt::Write as _;
    if points.len() < 2 {
        return;
    }
    let flag = u8::from(closed);
    let _ = writeln!(out, "0\nPOLYLINE\n8\n{layer}\n66\n1\n70\n{flag}\n10\n0.0\n20\n0.0\n30\n0.0");
    for p in points {
        let _ = writeln!(
            out,
            "0\nVERTEX\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n0.0",
            p.x, p.y
        );
    }
    let _ = writeln!(out, "0\nSEQEND\n8\n{layer}");
}

/// Build a DXF R12 (AC1009) drawing with the sheet outlines and cut part
/// outlines, returning the DXF text.
///
/// R12 with `POLYLINE` entities is the most widely supported DXF flavour
/// (CorelDRAW, Illustrator, laser/CAM software).
pub fn export_dxf_string(sheets: &[Ring], parts: &[Vec<Ring>]) -> Result<String, String> {
    export_dxf_full(sheets, parts, &[])
}

/// Like [`export_dxf_string`], moving shared cut lines to the `COMMON` layer.
pub fn export_dxf_full(
    sheets: &[Ring],
    parts: &[Vec<Ring>],
    common: &[(Point, Point)],
) -> Result<String, String> {
    use std::fmt::Write as _;
    use crate::cut::{split_ring, unique_segments};
    let common = unique_segments(common);
    let mut out = String::new();
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let points = sheets.iter().chain(parts.iter().flatten()).flatten().copied();
    for p in points.chain(common.iter().flat_map(|&(a, b)| [a, b])) {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 0.0;
        max_y = 0.0;
    }

    // HEADER
    let _ = writeln!(
        out,
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$INSBASE\n10\n0.0\n20\n0.0\n30\n0.0\n9\n$EXTMIN\n10\n{min_x:.6}\n20\n{min_y:.6}\n30\n0.0\n9\n$EXTMAX\n10\n{max_x:.6}\n20\n{max_y:.6}\n30\n0.0\n0\nENDSEC"
    );
    // TABLES: one continuous linetype and layer 0.
    let _ = writeln!(
        out,
        "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLTYPE\n70\n1\n0\nLTYPE\n2\nCONTINUOUS\n70\n64\n3\nSolid line\n72\n65\n73\n0\n40\n0.0\n0\nENDTAB\n0\nTABLE\n2\nLAYER\n70\n2\n0\nLAYER\n2\n0\n70\n0\n62\n7\n6\nCONTINUOUS\n0\nLAYER\n2\nCOMMON\n70\n0\n62\n1\n6\nCONTINUOUS\n0\nENDTAB\n0\nENDSEC"
    );
    // ENTITIES
    let _ = writeln!(out, "0\nSECTION\n2\nENTITIES");
    for r in sheets {
        write_polyline(&mut out, r, "SHEET", true);
    }
    for rings in parts {
        for r in rings {
            for path in split_ring(r, &common) {
                write_polyline(&mut out, &path.points, "PARTS", path.closed);
            }
        }
    }
    // Shared cut lines: cut once instead of twice.
    for (a, b) in common {
        let _ = writeln!(
            out,
            "0\nLINE\n8\nCOMMON\n10\n{:.6}\n20\n{:.6}\n30\n0.0\n11\n{:.6}\n21\n{:.6}\n31\n0.0",
            a.x, a.y, b.x, b.y
        );
    }
    let _ = writeln!(out, "0\nENDSEC\n0\nEOF");
    // DXF files traditionally use CRLF line endings.
    Ok(out.replace('\n', "\r\n"))
}

pub fn export_dxf_file(
    path: impl AsRef<Path>,
    sheets: &[Ring],
    parts: &[Vec<Ring>],
) -> Result<(), String> {
    let text = export_dxf_string(sheets, parts)?;
    std::fs::write(path, text).map_err(|e| format!("failed to save DXF: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::bounds;

    #[test]
    fn parses_lwpolyline_and_circle() {
        let dxf = "\
0
SECTION
2
ENTITIES
0
LWPOLYLINE
8
0
90
4
70
1
10
0.0
20
0.0
10
10.0
20
0.0
10
10.0
20
5.0
10
0.0
20
5.0
0
CIRCLE
8
0
10
30.0
20
0.0
40
5.0
0
CIRCLE
67
1
10
50.0
20
0.0
40
5.0
0
ENDSEC
0
EOF
";
        let rings = parse_dxf_str(dxf, 0.05).unwrap();
        assert_eq!(rings.len(), 2, "rings {:?}", rings);
        let b0 = bounds(&rings[0]);
        assert!((b0.width - 10.0).abs() < 1e-6);
        let b1 = bounds(&rings[1]);
        assert!((b1.width - 10.0).abs() < 0.2, "circle bounds {:?}", b1);
    }

    #[test]
    fn spline_keeps_the_corner_between_knot_spans() {
        let mut spline = Spline {
            degree_of_curve: 3,
            knot_values: vec![0.0, 0.0, 0.0, 0.0, 0.3, 0.3, 0.3, 0.3, 1.0, 1.0, 1.0, 1.0],
            ..Spline::default()
        };
        spline.control_points = [
            (0.0, 0.0), (3.0, 0.0), (7.0, 0.0), (10.0, 0.0),
            (10.0, 0.0), (10.0, 3.0), (10.0, 7.0), (10.0, 10.0),
        ]
        .map(|(x, y)| dxf::Point::new(x, y, 0.0))
        .to_vec();
        let points = spline_points(&spline, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.1);
        assert_eq!(points, [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)]);
    }

    #[test]
    fn export_roundtrip() {
        let sheet = vec![vec![
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 50.0),
            Point::new(0.0, 50.0),
        ]];
        let parts = vec![vec![vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 5.0),
            Point::new(0.0, 5.0),
        ]]];
        let text = export_dxf_string(&sheet, &parts).unwrap();
        let rings = parse_dxf_str(&text, 0.05).unwrap();
        assert_eq!(rings.len(), 2);
    }
}
