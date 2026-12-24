//! Convenience entry points: load an input file (SVG or DXF) and run the
//! nesting engine.

use std::path::Path;

use crate::boolean::rings_to_shapes;
use crate::dxf::parse_dxf_file;
use crate::geom::{bounds, Point, Ring, Shape};
use crate::nest::{build_grouped_parts, nest_prepared_parts_with_progress, NestConfig, NestResult};
use crate::svg::parse_svg;

/// Parse an SVG or DXF file into flattened closed rings.
pub fn load_rings(path: impl AsRef<Path>, curve_tolerance: f64) -> Result<Vec<Ring>, String> {
    let path = path.as_ref();
    let lower = path.to_string_lossy().to_lowercase();
    let rings: Vec<Ring> = if lower.ends_with(".dxf") {
        parse_dxf_file(path, 0.1)?
    } else {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        parse_svg(&text, curve_tolerance.max(0.01))?
    };
    if rings.is_empty() {
        return Err(format!("{}: no closed rings found", path.display()));
    }
    Ok(rings)
}

/// Sheet covering the bounding box of `rings` plus a small margin.
pub fn bbox_sheet(rings: &[Ring]) -> Option<Shape> {
    bbox_sheet_from_rings(rings)
}

fn bbox_sheet_from_rings<'a>(rings: impl IntoIterator<Item = &'a Ring>) -> Option<Shape> {
    let mut all: Option<crate::geom::Rect> = None;
    for r in rings {
        let b = bounds(r);
        all = Some(match all {
            None => b,
            Some(o) => o.union(&b),
        });
    }
    let bb = all?;
    // Leave a small margin so a part as big as the bounding box can still be placed.
    let margin = (bb.width.max(bb.height) * 0.01).max(1.0);
    Some(Shape::new(vec![
        Point::new(bb.x - margin, bb.y - margin),
        Point::new(bb.max_x() + margin, bb.y - margin),
        Point::new(bb.max_x() + margin, bb.max_y() + margin),
        Point::new(bb.x - margin, bb.max_y() + margin),
    ]))
}

/// Load an SVG or DXF file and return the flattened rings plus a "sheet"
/// shape covering the bounding box of all rings.
pub fn load_parts(path: impl AsRef<Path>) -> Result<(Vec<Ring>, Shape), String> {
    let path = path.as_ref();
    let rings = load_rings(path, 0.3)?;
    let shapes = rings_to_shapes(&rings);
    if shapes.is_empty() {
        return Err(format!(
            "{}: rings could not be converted to shapes",
            path.display()
        ));
    }
    let sheet = bbox_sheet(&rings)
        .ok_or_else(|| format!("{}: empty geometry", path.display()))?;
    Ok((rings, sheet))
}

/// Load parts from `path` and nest them using `config`. A sheet of
/// `width x height` may be supplied to override the bounding box of the
/// input.
pub fn nest_input(
    path: impl AsRef<Path>,
    config: &NestConfig,
    sheet: Option<(f64, f64)>,
) -> Result<NestResult, String> {
    nest_input_copies(path, config, sheet, 1)
}

/// Like [`nest_input`], but replicates every part `copies` times.
pub fn nest_input_copies(
    path: impl AsRef<Path>,
    config: &NestConfig,
    sheet: Option<(f64, f64)>,
    copies: usize,
) -> Result<NestResult, String> {
    let sheet = sheet.map(|(w, h)| {
        Shape::new(vec![
            Point::new(0.0, 0.0),
            Point::new(w, 0.0),
            Point::new(w, h),
            Point::new(0.0, h),
        ])
    });
    nest_inputs(&[path.as_ref().to_owned()], config, sheet, copies)
}

/// Nest parts from `path` on an explicit sheet shape (outer ring + holes),
/// replicating parts `copies` times.
pub fn nest_input_on_sheet(
    path: impl AsRef<Path>,
    config: &NestConfig,
    sheet: Shape,
    copies: usize,
) -> Result<NestResult, String> {
    nest_inputs(&[path.as_ref().to_owned()], config, Some(sheet), copies)
}

/// Nest parts from several input files on an optional explicit sheet. Resolve
/// holes within each file before combining and replicating the parts.
pub fn nest_inputs(
    inputs: &[std::path::PathBuf],
    config: &NestConfig,
    sheet: Option<Shape>,
    copies: usize,
) -> Result<NestResult, String> {
    nest_inputs_with_progress(inputs, config, sheet, copies, |_| {})
}

/// Like [`nest_inputs`], forwarding progress events to `on_event`.
pub fn nest_inputs_with_progress(
    inputs: &[std::path::PathBuf],
    config: &NestConfig,
    sheet: Option<Shape>,
    copies: usize,
    on_event: impl FnMut(crate::nest::NestEvent),
) -> Result<NestResult, String> {
    if inputs.is_empty() {
        return Err("no input files".to_string());
    }
    let groups = inputs.iter().map(|path| load_parts(path).map(|(rings, _)| rings))
        .collect::<Result<Vec<_>, _>>()?;
    let sheet = match sheet {
        Some(s) => s,
        None => bbox_sheet_from_rings(groups.iter().flatten()).ok_or_else(|| "empty input".to_string())?,
    };
    let (parts, _) = build_grouped_parts(groups, copies, config);
    Ok(nest_prepared_parts_with_progress(
        parts,
        sheet,
        config,
        on_event,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_temp(name: &str, content: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("autonest_test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn load_and_nest_sample_svg_path() {
        let p = write_temp(
            "t.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <rect x="0" y="0" width="20" height="20"/>
                <rect x="40" y="0" width="20" height="20"/>
            </svg>"#,
        );
        let (rings, sheet) = load_parts(&p).unwrap();
        assert_eq!(rings.len(), 2);
        let b = bounds(&rings[0]);
        assert!((b.width - 20.0).abs() < 1e-6);
        // Sheet should span the input bounding box plus a 1 unit margin.
        let bb = bounds(&sheet.outer);
        assert!((bb.width - 62.0).abs() < 1e-6, "sheet bounds {bb:?}");
    }

    #[test]
    fn copies_and_separate_input_files_preserve_part_identity() {
        let frame = write_temp("frame.svg", r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30">
            <path d="M0 0 H20 V20 H0 Z M5 5 H15 V15 H5 Z" fill-rule="evenodd"/>
        </svg>"#);
        let insert = write_temp("insert.svg", r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30">
            <rect x="7" y="7" width="6" height="6"/>
        </svg>"#);
        let config = NestConfig { seed: Some(42), ..NestConfig::default() };
        let result = nest_inputs(&[frame, insert], &config, None, 2).unwrap();
        let holes: Vec<_> = result.parts.iter().map(|part| part.holes.len()).collect();
        assert_eq!(holes, [1, 0, 1, 0]);
        for (id, part) in result.parts.iter().enumerate() {
            assert_eq!(part.id, id);
            assert_eq!(part.geom_id, result.parts[id % 2].geom_id);
        }
        assert_ne!(result.parts[0].geom_id, result.parts[1].geom_id);
    }
}
