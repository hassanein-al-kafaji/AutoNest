//! SVG import (via usvg + kurbo-free curve flattening) and SVG export.

use std::fmt::Write as _;

use usvg::tiny_skia_path::PathSegment;

use crate::boolean::remove_redundant_points;
use crate::cut::{split_ring, unique_segments};
use crate::geom::{bounds, Point, Rect, Ring, Shape};

/// Parse an SVG document and return all closed subpaths (flattened rings)
/// in millimetres. Dimensions without physical units use the CAD convention
/// of one SVG unit per millimetre. Curves are flattened with `tolerance`.
pub fn parse_svg(svg: &str, tolerance: f64) -> Result<Vec<Ring>, String> {
    let xml_options = usvg::roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let document = usvg::roxmltree::Document::parse_with_options(svg, xml_options)
        .map_err(|e| format!("failed to parse SVG: {e}"))?;
    let root = document.root_element();
    let physical_viewport = ["width", "height"]
        .into_iter()
        .filter_map(|name| root.attribute(name))
        .any(|value| {
            ["mm", "cm", "in", "pt", "pc"].into_iter().any(|unit| {
                value.trim().strip_suffix(unit).is_some_and(|n| n.parse::<f64>().is_ok())
            })
        });
    let mut opt = usvg::Options::default();
    let scale = if physical_viewport {
        25.4 / f64::from(opt.dpi)
    } else {
        // Keep unitless drawing coordinates, and resolve absolute lengths in mm.
        opt.dpi = 25.4;
        1.0
    };
    let resolvers = usvg::Resolvers::default();
    let tree = usvg::Tree::from_xmltree(&document, &opt, &resolvers)
        .map_err(|e| format!("failed to parse SVG: {e}"))?;

    let mut out = Vec::new();
    for child in tree.root().children() {
        collect_node(child, scale, tolerance.max(0.01), &mut out);
    }
    Ok(out)
}

fn collect_node(node: &usvg::Node, scale: f64, tolerance: f64, out: &mut Vec<Ring>) {
    match node {
        usvg::Node::Group(g) => {
            for child in g.children() {
                collect_node(child, scale, tolerance, out);
            }
        }
        usvg::Node::Path(p) => {
            if !p.is_visible() {
                return;
            }
            flatten_path(p, scale, tolerance, out);
        }
        _ => {}
    }
}

fn flatten_path(path: &usvg::Path, scale: f64, tolerance: f64, out: &mut Vec<Ring>) {
    let ts = path.abs_transform();
    let map = |p: usvg::tiny_skia_path::Point| -> Point {
        let mut q = p;
        ts.map_point(&mut q);
        Point::new(f64::from(q.x) * scale, f64::from(q.y) * scale)
    };

    let mut rings: Vec<Ring> = Vec::new();
    let mut cur: Ring = Vec::new();
    let mut last = Point::new(0.0, 0.0);

    for seg in path.data().segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                if cur.len() >= 3 {
                    rings.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                last = map(p);
                cur.push(last);
            }
            PathSegment::LineTo(p) => {
                let q = map(p);
                cur.push(q);
                last = q;
            }
            PathSegment::QuadTo(c, p) => {
                let c = map(c);
                let q = map(p);
                let depth = 0;
                let mut pts = Vec::new();
                flatten_quad(last, c, q, tolerance, depth, &mut pts);
                cur.extend(pts);
                last = q;
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let c1 = map(c1);
                let c2 = map(c2);
                let q = map(p);
                let depth = 0;
                let mut pts = Vec::new();
                flatten_cubic(last, c1, c2, q, tolerance, depth, &mut pts);
                cur.extend(pts);
                last = q;
            }
            PathSegment::Close => {
                if cur.len() >= 3 {
                    let ring = std::mem::take(&mut cur);
                    rings.push(ring);
                } else {
                    cur.clear();
                }
            }
        }
    }
    if cur.len() >= 3 {
        rings.push(cur);
    }

    for ring in rings {
        let ring = remove_redundant_points(&ring, 1e-9);
        if ring.len() >= 3 {
            out.push(ring);
        }
    }
}

fn dist_to_line(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.norm2();
    if len2 < 1e-18 {
        return p.dist(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.dist(proj)
}

fn flatten_quad(p0: Point, p1: Point, p2: Point, tol: f64, depth: u32, out: &mut Vec<Point>) {
    if depth >= 16 || dist_to_line(p1, p0, p2) <= tol {
        out.push(p2);
        return;
    }
    let q0 = (p0 + p1) * 0.5;
    let q1 = (p1 + p2) * 0.5;
    let r = (q0 + q1) * 0.5;
    flatten_quad(p0, q0, r, tol, depth + 1, out);
    flatten_quad(r, q1, p2, tol, depth + 1, out);
}

fn flatten_cubic(
    p0: Point,
    p1: Point,
    p2: Point,
    p3: Point,
    tol: f64,
    depth: u32,
    out: &mut Vec<Point>,
) {
    let flat = dist_to_line(p1, p0, p3).max(dist_to_line(p2, p0, p3)) <= tol;
    if depth >= 16 || flat {
        out.push(p3);
        return;
    }
    let p01 = (p0 + p1) * 0.5;
    let p12 = (p1 + p2) * 0.5;
    let p23 = (p2 + p3) * 0.5;
    let p012 = (p01 + p12) * 0.5;
    let p123 = (p12 + p23) * 0.5;
    let mid = (p012 + p123) * 0.5;
    flatten_cubic(p0, p01, p012, mid, tol, depth + 1, out);
    flatten_cubic(mid, p123, p23, p3, tol, depth + 1, out);
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// A single placement ready for SVG export: transform plus the rings (outer
/// first, then holes) in original part coordinates.
#[derive(Clone, Debug)]
pub struct SvgPlacement {
    pub id: usize,
    pub x: f64,
    pub y: f64,
    /// Rotation in degrees.
    pub rotation: f64,
    pub rings: Vec<Ring>,
    pub color: String,
}

fn path_d(points: &[Point], b: &Rect, closed: bool) -> String {
    let mut d = String::new();
    for (i, p) in points.iter().enumerate() {
        let x = p.x - b.x;
        let y = p.y - b.y;
        let cmd = if i == 0 { 'M' } else { 'L' };
        let _ = write!(d, "{cmd}{x:.4} {y:.4} ");
    }
    if closed {
        d.push('Z');
    }
    d
}

fn shape_path_d(shape: &Shape, b: &Rect) -> String {
    let mut d = path_d(&shape.outer, b, true);
    for h in &shape.holes {
        d.push(' ');
        d.push_str(&path_d(h, b, true));
    }
    d
}

const PALETTE: &[&str] = &[
    "#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f", "#edc948", "#b07aa1", "#ff9da7",
    "#9c755f", "#bab0ac",
];

pub fn palette_color(index: usize) -> String {
    PALETTE[index % PALETTE.len()].to_string()
}

/// Write a nested layout as an SVG document. The sheet shape must already be
/// normalized so its bounding box starts at (0, 0).
pub fn export_svg(sheet: &Shape, placements: &[SvgPlacement]) -> String {
    export_svg_bins(sheet, &[placements.to_vec()])
}

/// Write several sheet layouts as a grid of sheets in one SVG document.
pub fn export_svg_bins(sheet: &Shape, bins: &[Vec<SvgPlacement>]) -> String {
    export_svg_bins_full(sheet, bins, &[])
}

/// Like [`export_svg_bins`], drawing each shared cut once (one entry per bin).
pub fn export_svg_bins_full(
    sheet: &Shape,
    bins: &[Vec<SvgPlacement>],
    common: &[Vec<(Point, Point)>],
) -> String {
    let b = bounds(&sheet.outer);
    let w = b.width.max(1.0);
    let h = b.height.max(1.0);
    let gap = (w.max(h) * 0.05).max(5.0);
    let n = bins.len().max(1);
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
    let rows = n.div_ceil(cols);
    let total_w = cols as f64 * w + cols.saturating_sub(1) as f64 * gap;
    let total_h = rows as f64 * h + rows.saturating_sub(1) as f64 * gap;

    let mut s = String::new();
    let _ = writeln!(
        s,
        r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.4}mm" height="{total_h:.4}mm" viewBox="0 0 {total_w:.4} {total_h:.4}">"##
    );
    for (i, bin) in bins.iter().enumerate() {
        let shared = common
            .get(i)
            .map(|segments| unique_segments(segments))
            .unwrap_or_default();
        let col = i % cols;
        let row = i / cols;
        let ox = col as f64 * (w + gap);
        let oy = row as f64 * (h + gap);
        let _ = writeln!(
            s,
            r#"  <g id="sheet-{i}" class="sheet" transform="translate({ox:.4} {oy:.4})">"#
        );
        let _ = writeln!(
            s,
            r##"    <path d="{}" fill="#fafafa" fill-rule="evenodd" stroke="#000000" stroke-width="0.2"/>"##,
            shape_path_d(sheet, &b)
        );
        for p in bin {
            let _ = writeln!(
                s,
                r#"    <g id="part-{id}" class="part" data-rotation="{rot:.6}">"#,
                id = p.id,
                rot = p.rotation
            );
            let mut d = String::new();
            let mut can_fill = true;
            for r in &p.rings {
                let paths = split_ring(r, &shared);
                can_fill &= paths.len() == 1 && paths[0].closed;
                for path in paths {
                    d.push_str(path_d(&path.points, &b, path.closed).trim_end());
                    d.push(' ');
                }
            }
            if !d.is_empty() {
                let fill = if can_fill { p.color.as_str() } else { "none" };
                let _ = writeln!(
                    s,
                    r##"      <path d="{d}" fill="{fill}" fill-opacity="0.45" fill-rule="evenodd" stroke="#111111" stroke-width="0.15"/>"##,
                );
            }
            let _ = writeln!(s, "    </g>");
        }
        if !shared.is_empty() {
            let mut d = String::new();
            for (a, end) in shared {
                d.push_str(&path_d(&[a, end], &b, false));
            }
            let _ = writeln!(
                s,
                r##"    <path class="common-lines" d="{d}" fill="none" stroke="#e15759" stroke-width="0.15"/>"##
            );
        }
        let _ = writeln!(s, "  </g>");
    }
    s.push_str("</svg>\n");
    s
}

/// Write only the geometry of a placement result (no style), useful for tests.
pub fn export_svg_plain(sheet: &Shape, placements: &[SvgPlacement]) -> String {
    export_svg(sheet, placements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_physical_viewports_in_millimetres() {
        for size in ["25.4mm", "2.54cm", "1in", "72pt", "6pc"] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 96 96">
                    <rect width="96" height="96"/>
                </svg>"#
            );
            let rings = parse_svg(&svg, 0.2).unwrap();
            let b = bounds(&rings[0]);
            assert!((b.width - 25.4).abs() < 1e-5 && (b.height - 25.4).abs() < 1e-5, "{size}: {b:?}");
        }
    }

    #[test]
    fn parses_rect_and_curves() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">
            <rect x="10" y="20" width="30" height="20"/>
            <path d="M 50 50 A 20 20 0 1 1 90 50 L 90 90 Z"/>
        </svg>"##;
        let rings = parse_svg(svg, 0.2).unwrap();
        assert_eq!(rings.len(), 2, "rings: {rings:?}");
        let b0 = bounds(&rings[0]);
        assert!((b0.min_x() - 10.0).abs() < 1e-3);
        assert!((b0.width - 30.0).abs() < 1e-3);
        let b1 = bounds(&rings[1]);
        assert!(b1.width > 35.0 && b1.height > 35.0, "arc bounds {:?}", b1);
    }

    #[test]
    fn parses_transformed_group() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <g transform="translate(10 5)">
                <path d="M 0 0 L 10 0 L 10 4 L 0 4 Z"/>
            </g>
        </svg>"##;
        let rings = parse_svg(svg, 0.2).unwrap();
        assert_eq!(rings.len(), 1);
        let b = bounds(&rings[0]);
        assert!((b.min_x() - 10.0).abs() < 1e-4);
        assert!((b.min_y() - 5.0).abs() < 1e-4);
        assert!((b.width - 10.0).abs() < 1e-4);
    }

    #[test]
    fn export_contains_parts() {
        let sheet = Shape::new(vec![
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 50.0),
            Point::new(0.0, 50.0),
        ]);
        let part = SvgPlacement {
            id: 0,
            x: 10.0,
            y: 20.0,
            rotation: 90.0,
            rings: vec![vec![
                Point::new(10.0, 20.0),
                Point::new(20.0, 20.0),
                Point::new(20.0, 25.0),
                Point::new(10.0, 25.0),
            ]],
            color: "#4e79a7".to_string(),
        };
        let out = export_svg(&sheet, &[part]);
        assert!(out.contains("width=\"100.0000mm\" height=\"50.0000mm\""));
        assert!(out.contains("viewBox=\"0 0 100.0000 50.0000\""));
        assert!(out.contains("data-rotation=\"90.000000\""));
        // SVG coordinates are kept as-is (the input is already y-down), so the
        // first point of the ring at (10, 20) stays at (10, 20).
        assert!(out.contains("M10.0000 20.0000 "), "out: {out}");
    }

    #[test]
    fn exported_svg_parses_back() {
        let sheet = Shape::with_holes(
            vec![
                Point::new(0.0, 0.0),
                Point::new(100.0, 0.0),
                Point::new(100.0, 50.0),
                Point::new(0.0, 50.0),
            ],
            vec![vec![
                Point::new(40.0, 10.0),
                Point::new(40.0, 30.0),
                Point::new(70.0, 30.0),
                Point::new(70.0, 10.0),
            ]],
        );
        let part_a = SvgPlacement {
            id: 0,
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            rings: vec![vec![
                Point::new(5.0, 5.0),
                Point::new(15.0, 5.0),
                Point::new(15.0, 15.0),
                Point::new(5.0, 15.0),
            ]],
            color: "#4e79a7".to_string(),
        };
        let part_b = SvgPlacement {
            id: 1,
            x: 0.0,
            y: 0.0,
            rotation: 180.0,
            rings: vec![
                vec![
                    Point::new(20.0, 5.0),
                    Point::new(30.0, 5.0),
                    Point::new(30.0, 25.0),
                    Point::new(20.0, 25.0),
                ],
                vec![
                    Point::new(23.0, 10.0),
                    Point::new(23.0, 20.0),
                    Point::new(27.0, 20.0),
                    Point::new(27.0, 10.0),
                ],
            ],
            color: "#f28e2b".to_string(),
        };
        let out = export_svg(&sheet, &[part_a, part_b]);
        let rings = parse_svg(&out, 0.1).unwrap();
        // 1 sheet outer + 1 sheet hole + 1 ring + 2 rings.
        assert_eq!(rings.len(), 5, "rings: {rings:?}");
        let all = bounds(&rings[0]);
        assert!((all.width - 100.0).abs() < 1e-3 && (all.height - 50.0).abs() < 1e-3);
    }
}
