//! HPGL (`.plt`) export for pen plotters / laser controllers.
//!
//! HPGL coordinates are plotter units of 1/40 mm (0.025 mm). The output is
//! scaled down automatically when the drawing exceeds the usual 16-bit
//! plotter range.

use std::fmt::Write as _;

use crate::cut::{split_ring, unique_segments};
use crate::geom::{Point, Ring};

/// HPGL plotter units per millimetre.
pub const UNITS_PER_MM: f64 = 40.0;
/// Largest absolute coordinate emitted (keeps a safety margin below 32767).
const MAX_UNITS: f64 = 30_000.0;

fn path_to_hpgl(points: &[Point], closed: bool, scale: f64, out: &mut String) {
    if points.len() < if closed { 3 } else { 2 } {
        return;
    }
    let conv = |p: &Point| (p.x * UNITS_PER_MM * scale, p.y * UNITS_PER_MM * scale);
    let (x0, y0) = conv(&points[0]);
    let _ = write!(out, "PU{:.0},{:.0};PD", x0, y0);
    for (i, p) in points[1..].iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let (x, y) = conv(p);
        let _ = write!(out, "{:.0},{:.0}", x, y);
    }
    if closed {
        let _ = write!(out, ",{:.0},{:.0}", x0, y0);
    }
    out.push_str(";PU;\n");
}

/// Build an HPGL document with the sheet outlines and part outlines.
///
/// `sheets` are the sheet boundary rings (outer first, then holes) and
/// `parts` groups the rings of every placed part.
pub fn export_plt_string(sheets: &[Ring], parts: &[Vec<Ring>]) -> String {
    export_plt_full(sheets, parts, &[])
}

/// Like [`export_plt_string`], drawing each shared cut once.
pub fn export_plt_full(
    sheets: &[Ring],
    parts: &[Vec<Ring>],
    common: &[(Point, Point)],
) -> String {
    let common = unique_segments(common);
    let points = sheets.iter().chain(parts.iter().flatten()).flatten().copied();
    let max = points.chain(common.iter().flat_map(|&(a, b)| [a, b]))
        .fold(0.0_f64, |max, p| max.max(p.x.abs()).max(p.y.abs())) * UNITS_PER_MM;
    let scale = if max > MAX_UNITS { MAX_UNITS / max } else { 1.0 };

    let mut out = String::from("IN;SP1;PA;\n");
    for r in sheets {
        path_to_hpgl(r, true, scale, &mut out);
    }
    for group in parts {
        for r in group {
            for path in split_ring(r, &common) {
                path_to_hpgl(&path.points, path.closed, scale, &mut out);
            }
        }
    }
    // Shared cut lines.
    for (a, b) in common {
        path_to_hpgl(&[a, b], false, scale, &mut out);
    }
    out.push_str("SP0;\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;

    fn square(x: f64, y: f64, s: f64) -> Ring {
        vec![
            Point::new(x, y),
            Point::new(x + s, y),
            Point::new(x + s, y + s),
            Point::new(x, y + s),
        ]
    }

    #[test]
    fn exports_hpgl_commands() {
        let sheet = vec![square(0.0, 0.0, 100.0)];
        let parts = vec![vec![square(10.0, 10.0, 20.0)]];
        let out = export_plt_string(&sheet, &parts);
        assert!(out.starts_with("IN;SP1;"));
        assert!(out.contains("PU0,0;PD"));
        // 100 mm -> 4000 units.
        assert!(out.contains("4000,0,"), "out: {out}");
        assert!(out.trim_end().ends_with("SP0;"));
        assert_eq!(out.matches("PU").count() > 2, true);
    }

    #[test]
    fn scales_down_large_drawings() {
        let sheet = vec![square(0.0, 0.0, 5000.0)];
        let out = export_plt_string(&sheet, &[]);
        // No coordinate exceeds the plotter range.
        let mut max: f64 = 0.0;
        for tok in out.split(|c: char| c == ';' || c == ',' || c == 'P' || c == 'U' || c == 'D' || c == '\n') {
            if let Ok(v) = tok.trim_start_matches('U').parse::<f64>() {
                max = max.max(v.abs());
            }
        }
        assert!(max <= MAX_UNITS + 1.0, "max {max}");
    }
}
