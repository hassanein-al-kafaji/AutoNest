use crate::geom::{Point, Ring};

pub(crate) type Segment = (Point, Point);

// Use geometric precision here, rather than the looser scoring tolerance:
// two close parallel edges still require two cuts.
pub(crate) const COINCIDENCE_TOLERANCE: f64 = 1e-6;

pub(crate) struct CutPath {
    pub points: Vec<Point>,
    pub closed: bool,
}

fn uncovered_ranges(start: Point, end: Point, shared: &[Segment]) -> Vec<(f64, f64)> {
    let direction = end - start;
    let length = direction.norm();
    if length <= COINCIDENCE_TOLERANCE {
        return vec![(0.0, 1.0)];
    }
    let axis = direction * length.recip();
    let mut covered = Vec::new();
    for &(a, b) in shared {
        let a = a - start;
        let b = b - start;
        if a.cross(axis).abs() > COINCIDENCE_TOLERANCE
            || b.cross(axis).abs() > COINCIDENCE_TOLERANCE
        {
            continue;
        }
        let a = a.dot(axis);
        let b = b.dot(axis);
        let low = a.min(b).max(0.0);
        let high = a.max(b).min(length);
        if high - low > COINCIDENCE_TOLERANCE {
            covered.push((low, high));
        }
    }
    covered.sort_unstable_by(|(a, _), (b, _)| a.total_cmp(b));

    let mut uncovered = Vec::new();
    let mut cursor = 0.0;
    for (low, high) in covered {
        if low - cursor > COINCIDENCE_TOLERANCE {
            uncovered.push((cursor / length, low / length));
        }
        cursor = cursor.max(high);
    }
    if length - cursor > COINCIDENCE_TOLERANCE {
        uncovered.push((cursor / length, 1.0));
    }
    uncovered
}

pub(crate) fn unique_segments(shared: &[Segment]) -> Vec<Segment> {
    let mut unique = Vec::new();
    for &(a, b) in shared {
        let ranges = uncovered_ranges(a, b, &unique);
        unique.extend(ranges.into_iter().map(|(start, end)| {
            (a + (b - a) * start, a + (b - a) * end)
        }));
    }
    unique
}

pub(crate) fn split_ring(ring: &Ring, shared: &[Segment]) -> Vec<CutPath> {
    let closed = || vec![CutPath { points: ring.clone(), closed: true }];
    if shared.is_empty() || ring.len() < 2 {
        return closed();
    }

    let mut paths: Vec<Vec<Point>> = Vec::new();
    let mut changed = false;
    for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        let ranges = uncovered_ranges(a, b, shared);
        changed |= ranges.as_slice() != [(0.0, 1.0)];
        for (start, end) in ranges {
            let from = a + (b - a) * start;
            let to = a + (b - a) * end;
            if let Some(path) = paths.last_mut().filter(|path| {
                path.last().is_some_and(|last| last.almost_equal(from, COINCIDENCE_TOLERANCE))
            }) {
                path.push(to);
            } else {
                paths.push(vec![from, to]);
            }
        }
    }
    if !changed {
        return closed();
    }
    let wraps = paths.len() > 1 && paths.last().and_then(|path| path.last())
        .is_some_and(|last| last.almost_equal(paths[0][0], COINCIDENCE_TOLERANCE));
    if wraps {
        let mut last = paths.pop().unwrap();
        last.extend(paths[0].iter().copied().skip(1));
        paths[0] = last;
    }
    paths.into_iter().map(|points| CutPath { points, closed: false }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Shape;
    use crate::svg::SvgPlacement;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Ring {
        vec![Point::new(x, y), Point::new(x + w, y), Point::new(x + w, y + h), Point::new(x, y + h)]
    }

    #[test]
    fn partial_shared_cut_preserves_the_other_edges_in_each_format() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(10.0, 2.0, 6.0, 6.0);
        let cut_start = Point::new(10.0, 2.0);
        let cut_end = Point::new(10.0, 8.0);
        let common = [(cut_start, cut_end), (cut_end, Point::new(10.0, 4.0))];
        assert_eq!(unique_segments(&common), [(cut_start, cut_end)]);
        let a_paths = split_ring(&a, &common);
        assert_eq!(a_paths.len(), 1);
        assert!(!a_paths[0].closed);
        assert_eq!(a_paths[0].points, [cut_end, a[2], a[3], a[0], a[1], cut_start]);
        let b_paths = split_ring(&b, &common);
        assert_eq!(b_paths.len(), 1);
        assert!(!b_paths[0].closed);
        assert_eq!(b_paths[0].points, b);

        let sheet = Shape::new(rect(-5.0, -5.0, 30.0, 30.0));
        let placements: Vec<_> = [a.clone(), b.clone()].into_iter().enumerate().map(|(id, ring)| SvgPlacement {
            id, x: 0.0, y: 0.0, rotation: 0.0, rings: vec![ring], color: "black".to_owned(),
        }).collect();
        let svg = crate::svg::export_svg_bins_full(&sheet, &[placements], &[common.to_vec()]);
        assert!(svg.contains("M15.0000 13.0000 L15.0000 15.0000 L5.0000 15.0000 L5.0000 5.0000 L15.0000 5.0000 L15.0000 7.0000"));
        assert!(svg.contains("M15.0000 7.0000 L21.0000 7.0000 L21.0000 13.0000 L15.0000 13.0000 \" fill=\"none\""));
        assert_eq!(svg.matches("M15.0000 7.0000 L15.0000 13.0000").count(), 1);

        let parts = [vec![a], vec![b]];
        let dxf = crate::dxf::export_dxf_full(&[], &parts, &common).unwrap();
        assert_eq!(dxf.matches("POLYLINE\r\n8\r\nPARTS\r\n66\r\n1\r\n70\r\n0").count(), 2);
        assert_eq!(dxf.matches("LINE\r\n8\r\nCOMMON\r\n10").count(), 1);

        let plt = crate::plt::export_plt_full(&[], &parts, &common);
        assert!(plt.contains("PU400,320;PD400,400,0,400,0,0,400,0,400,80;PU;"));
        assert!(plt.contains("PU400,80;PD640,80,640,320,400,320;PU;"));
        assert_eq!(plt.matches("PU400,80;PD400,320;PU;").count(), 1);
    }

    #[test]
    fn nearby_distinct_edges_remain_closed() {
        let ring = rect(0.0, 0.0, 10.0, 10.0);
        let shared = [(Point::new(10.001, 0.0), Point::new(10.001, 10.0))];
        let paths = split_ring(&ring, &shared);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].closed);
        assert_eq!(paths[0].points, ring);
    }
}
