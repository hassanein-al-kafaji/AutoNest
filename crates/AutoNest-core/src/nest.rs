//! Nesting engine: part preprocessing, placement heuristic and genetic
//! algorithm.
//!
//! A genetic algorithm explores insertion orders and discrete rotations.
//! The placement heuristic scores feasible positions found at NFP vertices.
//!
//! All polygons are in "translation space": NFP and IFP polygons directly
//! contain the translation vectors `t` applied to the part.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::boolean::*;
use crate::cut::COINCIDENCE_TOLERANCE;
use crate::geom::*;
use crate::nfp::*;
use crate::svg::{export_svg_bins_full, palette_color, SvgPlacement};

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct NestConfig {
    /// Minimum spacing between parts and between parts and the sheet edge.
    pub spacing: f64,
    /// Kerf (cut width). Added to the spacing so the finished parts keep the
    /// requested gap after the cut.
    pub kerf: f64,
    /// Number of discrete rotations (4 => 0, 90, 180, 270 degrees).
    pub rotations: usize,
    /// Explicit list of allowed rotation angles in degrees. When non-empty it
    /// overrides `rotations` (e.g. `[0, 30, 60]`).
    pub rotation_angles: Vec<f64>,
    /// Curve flattening tolerance for SVG import (mm).
    pub curve_tolerance: f64,
    /// Optional simplification tolerance applied while cleaning polygons.
    pub simplify_tolerance: f64,
    /// GA population size.
    pub population_size: usize,
    /// GA mutation rate in percent (10 => 10%).
    pub mutation_rate: f64,
    /// Allow placing parts inside holes of already placed parts.
    pub use_holes: bool,
    /// Number of generations after the initial population.
    pub generations: usize,
    /// Stop early when the best fitness has not improved for this many
    /// generations (0 disables early stopping).
    pub stagnation_generations: usize,
    /// Prefer placements that merge collinear edges with already placed
    /// parts.
    pub merge_lines: bool,
    /// Weight of merged edge length in the placement score.
    pub time_ratio: f64,
    /// Shortest edge considered for line merging (mm).
    pub merge_min_length: f64,
    /// Weight of the bounding-box dimension perpendicular to the packing direction.
    pub placement_weight: f64,
    /// How parents are selected for mating. `FavorBest` biases selection
    /// towards fitter individuals; `Original` samples across the population.
    pub selection: SelectionMode,
    /// Try every allowed rotation for each part while placing it instead of
    /// only the rotation chosen by the GA.
    pub greedy_rotation: bool,
    /// Allow mirroring parts (flip) in addition to rotating them.
    pub allow_flip: bool,
    /// Preferred packing direction of the layout.
    pub packing: PackingDirection,
    /// With a packing direction, only allow part orientations whose bounding
    /// box matches it (tall parts for vertical, wide parts for horizontal).
    pub strict_direction: bool,
    /// Respect the material grain: parts may only be rotated by 0/180°.
    pub preserve_grain: bool,
    /// Limit search effort on very large jobs and collision work on complex pairs.
    pub auto_effort: bool,
    /// Refine the best GA result with a local search.
    pub local_search: bool,
    /// Maximum number of local-search rounds.
    pub local_search_rounds: usize,
    /// Evaluate the GA population in parallel (uses all CPU cores).
    pub parallel: bool,
    /// After the GA, re-evaluate the best individual trying every rotation
    /// for each part as a final polish.
    pub polish: bool,
    /// Random seed for reproducible nests.
    pub seed: Option<u64>,
}

/// Preferred direction used when scoring placements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackingDirection {
    /// Compact the layout horizontally (wide layout).
    Horizontal,
    /// Compact the layout vertically (tall layout).
    Vertical,
    /// Minimize the occupied area without preferring either axis.
    Free,
}

impl PackingDirection {
    fn allows_bounds(self, bounds: Rect) -> bool {
        match self {
            Self::Horizontal => bounds.width + 1e-9 >= bounds.height,
            Self::Vertical => bounds.height + 1e-9 >= bounds.width,
            Self::Free => true,
        }
    }

    /// Placement score followed by the extent used by the layout fitness.
    fn placement_score(self, width: f64, height: f64, weight: f64) -> (f64, f64) {
        match self {
            Self::Horizontal => (height * weight + width, height),
            Self::Vertical => (width * weight + height, width),
            Self::Free => {
                // The square root preserves area ordering and keeps the score
                // in length units for the merged-edge bonus.
                let extent = (width * height).sqrt();
                (extent, extent)
            }
        }
    }
}

/// Parent selection strategy of the genetic algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMode {
    /// Samples across the whole population.
    Original,
    /// Linear weighting that favours the fittest individuals.
    FavorBest,
}

impl Default for NestConfig {
    fn default() -> Self {
        Self {
            spacing: 0.0,
            kerf: 0.0,
            rotations: 4,
            rotation_angles: Vec::new(),
            curve_tolerance: 0.3,
            simplify_tolerance: 0.0,
            population_size: 10,
            mutation_rate: 10.0,
            use_holes: false,
            generations: 10,
            stagnation_generations: 0,
            merge_lines: true,
            time_ratio: 0.5,
            merge_min_length: 1.0,
            placement_weight: 2.0,
            selection: SelectionMode::Original,
            greedy_rotation: false,
            allow_flip: false,
            packing: PackingDirection::Horizontal,
            strict_direction: false,
            preserve_grain: false,
            auto_effort: true,
            local_search: true,
            local_search_rounds: 2,
            parallel: true,
            polish: true,
            seed: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Parts and sheets
// ---------------------------------------------------------------------------

/// Reason a ring was discarded while building a part.
#[derive(Clone, Debug, PartialEq)]
pub struct PartBuildInfo {
    pub input_rings: usize,
    pub parts: usize,
    pub discarded: usize,
}

/// One nestable part: original geometry for display/export and offset
/// ("collision") geometry used by the NFP engine.
#[derive(Clone, Debug)]
pub struct Part {
    pub id: usize,
    /// Canonical geometry id: parts with identical geometry share it (used
    /// to share NFP/IFP computations between copies).
    pub geom_id: usize,
    /// Index among the cleaned input rings (source identity).
    pub source: usize,
    /// Original outer ring (absolute input coordinates).
    pub outer: Ring,
    /// Direct holes of the part (original geometry).
    pub holes: Vec<Ring>,
    /// All rings for rendering in order: (ring, is_hole). Outer first.
    pub display_rings: Vec<(Ring, bool)>,
    /// Collision shape with the part offset outward by spacing/2 and holes
    /// offset inward (shrunk) by spacing/2.
    pub collision: Shape,
    /// Original material area (outer minus direct holes).
    pub area: f64,
}

fn arc_tolerance(config: &NestConfig) -> f64 {
    (config.curve_tolerance * 0.1).clamp(0.001, 0.05)
}

/// Build parts from flattened closed rings: clean each ring, resolve
/// containment, and offset for spacing. Depth-0 rings become top-level parts;
/// rings directly inside them become holes; deeper rings stay attached to the
/// same part for rendering.
pub fn build_parts(rings: Vec<Ring>, config: &NestConfig) -> (Vec<Part>, PartBuildInfo) {
    build_grouped_parts([rings], 1, config)
}

/// Prepare workspace shapes whose outlines and holes have already been grouped.
pub fn build_shape_parts(shapes: &[Shape], copies: usize, config: &NestConfig) -> Vec<Part> {
    let groups = shapes.iter().map(|shape| {
        std::iter::once(&shape.outer).chain(&shape.holes).cloned().collect()
    });
    build_grouped_parts(groups, copies, config).0
}

pub(crate) fn build_grouped_parts(
    groups: impl IntoIterator<Item = Vec<Ring>>,
    copies: usize,
    config: &NestConfig,
) -> (Vec<Part>, PartBuildInfo) {
    let mut parts = Vec::new();
    let (mut input_rings, mut discarded) = (0, 0);
    for rings in groups {
        let (group, info) = build_part_group(rings, config);
        let source_offset = input_rings - discarded;
        parts.extend(group.into_iter().map(|mut part| {
            part.source += source_offset;
            part
        }));
        input_rings += info.input_rings;
        discarded += info.discarded;
    }

    // Canonical geometry ids let independent files and copies share NFP results.
    let mut geom_map = HashMap::new();
    for part in &mut parts {
        let sig = geometry_signature(&part.collision.outer, &part.collision.holes);
        let next = geom_map.len();
        part.geom_id = *geom_map.entry(sig).or_insert(next);
    }
    let original_count = parts.len();
    if original_count != 0 {
        for _ in 1..copies {
            parts.extend_from_within(..original_count);
        }
    }
    for (id, part) in parts.iter_mut().enumerate() {
        part.id = id;
    }
    let info = PartBuildInfo { input_rings, parts: parts.len(), discarded };
    (parts, info)
}

fn build_part_group(rings: Vec<Ring>, config: &NestConfig) -> (Vec<Part>, PartBuildInfo) {
    let input_rings = rings.len();
    let mut cleaned: Vec<Ring> = Vec::new();
    let mut discarded = 0usize;
    let min_area = (config.curve_tolerance * config.curve_tolerance).max(1e-6);
    for ring in rings {
        match clean_ring(&ring, config.simplify_tolerance) {
            Some(r) if r.len() >= 3 && area_abs(&r) > min_area => cleaned.push(r),
            _ => discarded += 1,
        }
    }
    let n = cleaned.len();
    if n == 0 {
        return (
            Vec::new(),
            PartBuildInfo {
                input_rings,
                parts: 0,
                discarded,
            },
        );
    }
    let areas: Vec<f64> = cleaned.iter().map(|r| area_abs(r)).collect();

    // parent[i] = smallest ring strictly containing ring i.
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        let probe = cleaned[i][0];
        let mut best: Option<usize> = None;
        for j in 0..n {
            if i == j || areas[j] <= areas[i] * (1.0 + 1e-9) {
                continue;
            }
            if point_in_ring(probe, &cleaned[j]) {
                match best {
                    None => best = Some(j),
                    Some(b) if areas[j] < areas[b] => best = Some(j),
                    _ => {}
                }
            }
        }
        parent[i] = best;
    }

    // Depth of each ring in the containment forest.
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

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        if let Some(p) = parent[i] {
            children[p].push(i);
        }
    }

    let tol = arc_tolerance(config);
    let half_spacing = (config.spacing + config.kerf) * 0.5;
    let mut parts: Vec<Part> = Vec::new();
    for i in 0..n {
        if depth[i] != 0 {
            continue;
        }
        // Normalize the part so its outer bounding box starts at (0, 0).
        // Placement translations then directly correspond to the part's
        // bounding-box position inside the sheet.
        let outer_raw = &cleaned[i];
        let ob = bounds(outer_raw);
        let origin = Point::new(ob.x, ob.y);
        let mut outer = translate_ring(outer_raw, Point::new(-origin.x, -origin.y));
        ensure_ccw(&mut outer);
        let mut holes: Vec<Ring> = Vec::new();
        let mut display_rings: Vec<(Ring, bool)> = vec![(outer.clone(), false)];

        // Walk descendants: depth-1 children are holes, depth-2 islands are
        // rendered as solid, etc.
        let mut stack: Vec<(usize, bool)> = children[i].iter().map(|&c| (c, true)).collect();
        stack.reverse();
        while let Some((idx, is_hole)) = stack.pop() {
            let mut ring = translate_ring(&cleaned[idx], Point::new(-origin.x, -origin.y));
            // Keep outer CCW and holes CW for the export / rendering paths.
            if is_hole {
                ensure_cw(&mut ring);
                holes.push(ring.clone());
            } else {
                ensure_ccw(&mut ring);
            }
            display_rings.push((ring, is_hole));
            for &c in children[idx].iter().rev() {
                stack.push((c, !is_hole));
            }
        }

        // Collision shape: outer expanded by spacing/2, direct holes shrunk
        // by spacing/2 so that nested parts keep full spacing to the hole.
        let collision_outer =
            offset_ring(&outer, half_spacing, tol).unwrap_or_else(|| outer.clone());
        let mut collision_holes = Vec::with_capacity(holes.len());
        for h in &holes {
            let ch = offset_ring(h, -half_spacing, tol).unwrap_or_else(|| h.clone());
            collision_holes.push(ch);
        }
        let area = (area_abs(&outer) - holes.iter().map(|h| area_abs(h)).sum::<f64>()).max(0.0);
        parts.push(Part {
            id: 0,
            geom_id: 0,
            source: i,
            outer,
            holes,
            display_rings,
            collision: Shape::with_holes(collision_outer, collision_holes),
            area,
        });
    }

    let info = PartBuildInfo {
        input_rings,
        parts: parts.len(),
        discarded,
    };
    (parts, info)
}

/// Hash of a shape's geometry (quantised) used to detect identical parts.
fn geometry_signature(outer: &Ring, holes: &[Ring]) -> u64 {
    use std::hash::{Hash, Hasher};
    fn feed(ring: &Ring, hasher: &mut std::collections::hash_map::DefaultHasher) {
        ring.len().hash(hasher);
        for p in ring {
            ((p.x * 1e6).round() as i64).hash(hasher);
            ((p.y * 1e6).round() as i64).hash(hasher);
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    feed(outer, &mut hasher);
    0x9E37_79B9_7F4A_7C15u64.hash(&mut hasher);
    for h in holes {
        feed(h, &mut hasher);
    }
    hasher.finish()
}

/// Shift a shape so that its bounding box starts at (0, 0).
pub fn normalize_sheet(sheet: &Shape) -> Shape {
    let b = sheet.bounds();
    sheet.translate(Point::new(-b.x, -b.y))
}

/// Build the collision sheet: outer shrunk by spacing/2 and holes expanded
/// by spacing/2. The input must already be normalized to the origin.
pub fn build_collision_bin(sheet: &Shape, config: &NestConfig) -> Shape {
    let half = (config.spacing + config.kerf) * 0.5;
    if half.abs() < 1e-12 {
        return sheet.clone();
    }
    let tol = arc_tolerance(config);
    let outer = offset_ring(&sheet.outer, -half, tol).unwrap_or_else(|| sheet.outer.clone());
    let holes = sheet
        .holes
        .iter()
        .map(|h| offset_ring(h, half, tol).unwrap_or_else(|| h.clone()))
        .collect();
    Shape::with_holes(outer, holes)
}

// ---------------------------------------------------------------------------
// Placement engine
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemSpec {
    pub id: usize,
    pub rotation: f64,
    /// Whether the part is mirrored.
    pub flipped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub id: usize,
    pub x: f64,
    pub y: f64,
    pub rotation: f64,
    /// Whether the placed part is mirrored.
    pub flipped: bool,
}

#[derive(Clone, Debug)]
pub struct PlaceResult {
    pub bins: Vec<Vec<Placement>>,
    pub unplaced: Vec<usize>,
    pub fitness: f64,
}

fn angle_key(deg: f64) -> i64 {
    (deg * 1000.0).round() as i64
}

/// Allowed rotation angles: the explicit list if given, otherwise `rotations`
/// evenly spaced angles.
pub fn rotation_angle_list(config: &NestConfig) -> Vec<f64> {
    if !config.rotation_angles.is_empty() {
        let mut v: Vec<f64> = config
            .rotation_angles
            .iter()
            .map(|a| a.rem_euclid(360.0))
            .collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        return v;
    }
    let n = config.rotations.max(1);
    (0..n).map(|i| i as f64 * 360.0 / n as f64).collect()
}

type OrientationKey = (usize, i64, bool);
type NfpKey = (OrientationKey, OrientationKey);
type NfpEntry = Arc<OnceLock<Arc<CPaths>>>;
type NfpCache = Mutex<HashMap<NfpKey, NfpEntry>>;

struct Engine<'a> {
    parts: &'a [Part],
    nfp_cache: &'a NfpCache,
    bin: Shape,
    bin_area: f64,
    use_holes: bool,
    merge_lines: bool,
    time_ratio: f64,
    merge_min_length: f64,
    merge_tolerance: f64,
    placement_weight: f64,
    greedy_rotation: bool,
    auto_effort: bool,
    /// Allowed rotation angles (from the rotation count or an explicit list).
    angles: Vec<f64>,
    allow_flip: bool,
    packing: PackingDirection,
    strict_direction: bool,
    preserve_grain: bool,
    ifp_cache: HashMap<OrientationKey, CPaths>,
    rot_cache: HashMap<OrientationKey, Shape>,
}

impl<'a> Engine<'a> {
    fn new(parts: &'a [Part], bin: Shape, config: &NestConfig, nfp_cache: &'a NfpCache) -> Self {
        let bin_area = area_abs(&bin.outer).max(1.0);
        let merge_tolerance = (0.1 * config.curve_tolerance).max(1e-4);
        Self {
            parts,
            nfp_cache,
            bin,
            bin_area,
            use_holes: config.use_holes,
            merge_lines: config.merge_lines && config.spacing + config.kerf <= merge_tolerance,
            time_ratio: config.time_ratio,
            merge_min_length: config.merge_min_length,
            merge_tolerance,
            placement_weight: config.placement_weight,
            greedy_rotation: config.greedy_rotation,
            auto_effort: config.auto_effort,
            angles: rotation_angle_list(config),
            allow_flip: config.allow_flip,
            packing: config.packing,
            strict_direction: config.strict_direction,
            preserve_grain: config.preserve_grain,
            ifp_cache: HashMap::new(),
            rot_cache: HashMap::new(),
        }
    }

    /// Display rings of a part at a rotation (and optional mirror)
    /// translated by `t`.
    fn shifted_display_rings(
        &self,
        id: usize,
        rotation: f64,
        flipped: bool,
        t: Point,
    ) -> Vec<Ring> {
        let rad = rotation.to_radians();
        self.parts[id]
            .display_rings
            .iter()
            .map(|(r, _)| {
                let base = if flipped { mirror_x(r) } else { r.clone() };
                translate_ring(&rotate_ring(&base, rad), t)
            })
            .collect()
    }

    fn rotated_shape(&mut self, id: usize, rotation: f64, flipped: bool) -> Shape {
        let gid = self.parts[id].geom_id;
        let key = (gid, angle_key(rotation), flipped);
        if let Some(v) = self.rot_cache.get(&key) {
            return v.clone();
        }
        let rad = rotation.to_radians();
        let src = &self.parts[id].collision;
        let outer0 = if flipped { mirror_x(&src.outer) } else { src.outer.clone() };
        let holes0: Vec<Ring> = src
            .holes
            .iter()
            .map(|h| if flipped { mirror_x(h) } else { h.clone() })
            .collect();
        let s = Shape {
            outer: rotate_ring(&outer0, rad),
            holes: holes0.iter().map(|h| rotate_ring(h, rad)).collect(),
        };
        self.rot_cache.insert(key, s.clone());
        s
    }

    /// Inner NFP of the sheet for a part at a given rotation (translation
    /// space: vertices are directly usable translations of the part).
    fn ifp(&mut self, id: usize, rotation: f64, flipped: bool) -> CPaths {
        let gid = self.parts[id].geom_id;
        let key = (gid, angle_key(rotation), flipped);
        if let Some(v) = self.ifp_cache.get(&key) {
            return v.clone();
        }
        let part = self.rotated_shape(id, rotation, flipped);
        let res = inner_nfp_shape_paths(&self.bin, &part.outer);
        self.ifp_cache.insert(key, res.clone());
        res
    }

    /// Outer NFP of placed part `a` against new part `b`, in translation
    /// space. When `use_holes` is on, holes of `a` are carved out so that
    /// `b` may sit inside them.
    #[allow(clippy::too_many_arguments)]
    fn outer_nfp_for(
        &mut self,
        a_id: usize,
        a_rotation: f64,
        a_flipped: bool,
        b_id: usize,
        b_rotation: f64,
        b_flipped: bool,
    ) -> Arc<CPaths> {
        let key = (
            (self.parts[a_id].geom_id, angle_key(a_rotation), a_flipped),
            (self.parts[b_id].geom_id, angle_key(b_rotation), b_flipped),
        );
        // Share the expensive polygon construction across candidates, while
        // letting workers compute unrelated pairs at the same time.
        let entry = {
            let mut cache = self.nfp_cache.lock().unwrap();
            match cache.get(&key) {
                Some(entry) => Arc::clone(entry),
                None if cache.len() < 8192 => Arc::clone(cache.entry(key).or_default()),
                None => NfpEntry::default(),
            }
        };
        Arc::clone(entry.get_or_init(|| {
            let a = self.rotated_shape(a_id, a_rotation, a_flipped);
            let b = self.rotated_shape(b_id, b_rotation, b_flipped);
            Arc::new(if self.use_holes && !a.holes.is_empty() {
                outer_nfp_shape_paths(&a, &b.outer)
            } else {
                outer_nfp_paths_with_effort(&a.outer, &b.outer, self.auto_effort && !self.use_holes)
            })
        }))
    }

    /// Rotation/mirror variants to try for a part.
    fn variants(&self) -> Vec<(f64, bool)> {
        let mut v = Vec::with_capacity(self.angles.len() * 2);
        for &a in &self.angles {
            v.push((a, false));
            if self.allow_flip {
                v.push((a, true));
            }
        }
        if v.is_empty() {
            v.push((0.0, false));
        }
        v
    }

    /// Whether an orientation is allowed by the grain and strict-direction
    /// constraints.
    fn orientation_ok(&mut self, id: usize, rot: f64, flip: bool) -> bool {
        if self.preserve_grain {
            let m = rot.rem_euclid(180.0);
            if !(m < 1e-9 || (180.0 - m).abs() < 1e-9) {
                return false;
            }
        }
        if self.strict_direction && self.packing != PackingDirection::Free {
            let bb = bounds(&self.rotated_shape(id, rot, flip).outer);
            return self.packing.allows_bounds(bb);
        }
        true
    }

    /// Variants of a part after applying the grain / direction constraints
    /// (falls back to all variants if none is allowed).
    fn allowed_variants(&mut self, id: usize) -> Vec<(f64, bool)> {
        let all = self.variants();
        if !(self.strict_direction || self.preserve_grain) {
            return all;
        }
        let mut filtered = Vec::new();
        for (r, f) in all.iter().copied() {
            if self.orientation_ok(id, r, f) {
                filtered.push((r, f));
            }
        }
        if filtered.is_empty() {
            all
        } else {
            filtered
        }
    }

    fn place_paths(&mut self, specs: &[ItemSpec]) -> PlaceResult {
        self.place_paths_with_progress(specs, &mut |_| {})
    }

    fn place_paths_with_progress(
        &mut self,
        specs: &[ItemSpec],
        on_placed: &mut dyn FnMut(usize),
    ) -> PlaceResult {
        let mut remaining: Vec<usize> = (0..specs.len()).collect();
        let mut all_bins: Vec<Vec<Placement>> = Vec::new();
        let mut fitness = 0.0f64;

        while !remaining.is_empty() {
            fitness += 1.0; // cost of opening a bin
            let mut placed: Vec<ItemSpec> = Vec::new();
            let mut placements: Vec<Placement> = Vec::new();
            let mut placed_display: Vec<Ring> = Vec::new();
            // Running bounding box of everything placed in this bin.
            let mut placed_bbox: Option<Rect> = None;
            let mut layout_extent: Option<f64> = None;
            let mut placed_in_this_bin: Vec<usize> = Vec::new();

            for &spec_idx in remaining.iter() {
                let item = specs[spec_idx];
                let mut variants: Vec<(f64, bool)> =
                    if self.greedy_rotation || placed.is_empty() {
                        self.allowed_variants(item.id)
                    } else {
                        vec![(item.rotation, item.flipped)]
                    };
                if !(self.greedy_rotation || placed.is_empty())
                    && (self.strict_direction || self.preserve_grain)
                    && !self.orientation_ok(item.id, item.rotation, item.flipped)
                {
                    variants = self.allowed_variants(item.id);
                }

                // Best candidate across the rotation/mirror variants tried for
                // this part: (placement, score, extent used by the fitness).
                let mut chosen: Option<(Placement, f64, Option<f64>)> = None;

                for (rot, flip) in variants {
                    let bin_nfp = self.ifp(item.id, rot, flip);
                    if bin_nfp.is_empty() {
                        continue;
                    }
                    let b_shape = self.rotated_shape(item.id, rot, flip);
                    let b_outer = b_shape.outer.clone();
                    let b_bbox = bounds(&b_outer);

                    if placed.is_empty() {
                        // First part in the bin: put it at the preferred corner.
                        let mut best_pos: Option<Point> = None;
                        for ring in paths_to_rings(&bin_nfp) {
                            if ring.len() < 3 {
                                continue;
                            }
                            for v in &ring {
                                best_pos = match best_pos {
                                    None => Some(*v),
                                    Some(b) => {
                                        // Gravity: start at the bottom of the
                                        // sheet (largest y, since y points
                                        // down) and then as far left as
                                        // possible.
                                        let better = v.y > b.y + 1e-9
                                            || ((v.y - b.y).abs() <= 1e-9 && v.x < b.x);
                                        if better {
                                            Some(*v)
                                        } else {
                                            Some(b)
                                        }
                                    }
                                };
                            }
                        }
                        if let Some(t) = best_pos {
                            let (min_x, min_y, max_x, max_y) =
                                bbox_with_placed(placed_bbox, &b_bbox, t);
                            let width = max_x - min_x;
                            let height = max_y - min_y;
                            let (score, _) =
                                self.packing.placement_score(width, height, self.placement_weight);
                            let cand = Placement {
                                id: item.id,
                                x: t.x,
                                y: t.y,
                                rotation: rot,
                                flipped: flip,
                            };
                            let better = match &chosen {
                                None => true,
                                Some((cp, cs, _)) => {
                                    score < *cs - 1e-9
                                        || ((score - *cs).abs() <= 1e-9 && cand.x < cp.x)
                                }
                            };
                            if better {
                                chosen = Some((cand, score, None));
                            }
                        }
                    } else {
                        // Allowed region = IFP minus the translated outer NFP
                        // of every part already placed. Done incrementally so
                        // the working polygon stays small and far-away parts
                        // (no bbox overlap) are skipped entirely.
                        let mut allowed = bin_nfp.clone();
                        for (j, p) in placed.iter().enumerate() {
                            let nfp = self.outer_nfp_for(
                                p.id,
                                p.rotation,
                                p.flipped,
                                item.id,
                                rot,
                                flip,
                            );
                            if nfp.is_empty() {
                                continue;
                            }
                            let off = Point::new(placements[j].x, placements[j].y);
                            let ab = match paths_bounds(&allowed) {
                                Some(b) => b,
                                None => break,
                            };
                            let nb = match paths_bounds(&nfp) {
                                Some(b) => b,
                                None => continue,
                            };
                            if ab.max_x() < nb.x + off.x
                                || nb.max_x() + off.x < ab.x
                                || ab.max_y() < nb.y + off.y
                                || nb.max_y() + off.y < ab.y
                            {
                                continue;
                            }
                            allowed = difference_paths(allowed, nfp.translate(off.x, off.y));
                            if allowed.is_empty() {
                                break;
                            }
                        }
                        let allowed_rings = paths_to_rings(&allowed);

                        // Evaluate every candidate's bounding-box score first,
                        // then only run the (expensive) merged-line scoring on
                        // the most promising ones.
                        let mut cands: Vec<(Point, f64, f64, Rect)> = Vec::new(); // (t, score, extent, bbox)
                        for ring in &allowed_rings {
                            if ring.len() < 3 || area_abs(ring) < 1e-4 {
                                continue;
                            }
                            for v in ring {
                                let t = Point::new(v.x, v.y);
                                let (min_x, min_y, max_x, max_y) =
                                    bbox_with_placed(placed_bbox, &b_bbox, t);
                                let width = max_x - min_x;
                                let height = max_y - min_y;
                                let (score, extent) =
                                    self.packing.placement_score(width, height, self.placement_weight);
                                cands.push((
                                    t,
                                    score,
                                    extent,
                                    Rect {
                                        x: min_x,
                                        y: min_y,
                                        width,
                                        height,
                                    },
                                ));
                            }
                        }
                        cands.sort_by(|a, b| {
                            a.1.partial_cmp(&b.1)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then(
                                    a.0.x
                                        .partial_cmp(&b.0.x)
                                        .unwrap_or(std::cmp::Ordering::Equal),
                                )
                        });
                        let limit = if self.merge_lines { 24 } else { 1 };
                        let mut best: Option<(Placement, f64, f64)> = None;
                        for (t, bbox_score, extent, cand_bbox) in cands.into_iter().take(limit) {
                            let mut score = bbox_score;
                            if self.merge_lines {
                                let margin = self.merge_tolerance + self.merge_min_length;
                                let near: Vec<Ring> = placed_display
                                    .iter()
                                    .filter(|r| {
                                        let rb = bounds(r);
                                        !(rb.max_x() < cand_bbox.x - margin
                                            || cand_bbox.max_x() + margin < rb.x
                                            || rb.max_y() < cand_bbox.y - margin
                                            || cand_bbox.max_y() + margin < rb.y)
                                    })
                                    .cloned()
                                    .collect();
                                let cand_rings =
                                    self.shifted_display_rings(item.id, rot, flip, t);
                                if let Some(first) = cand_rings.first() {
                                    let (merged, _) = merged_length(
                                        &near,
                                        first,
                                        self.merge_min_length,
                                        self.merge_tolerance,
                                    );
                                    score -= merged * self.time_ratio;
                                }
                            }
                            let cand = Placement {
                                id: item.id,
                                x: t.x,
                                y: t.y,
                                rotation: rot,
                                flipped: flip,
                            };
                            let better = match &best {
                                None => true,
                                Some((bp, bscore, _)) => {
                                    score < *bscore - 1e-9
                                        || ((score - *bscore).abs() <= 1e-9
                                            && cand.x < bp.x)
                                }
                            };
                            if better {
                                best = Some((cand, score, extent));
                            }
                        }
                        if let Some((cand, score, extent)) = best {
                            let better = match &chosen {
                                None => true,
                                Some((cp, cs, _)) => {
                                    score < *cs - 1e-9
                                        || ((score - *cs).abs() <= 1e-9 && cand.x < cp.x)
                                }
                            };
                            if better {
                                chosen = Some((cand, score, Some(extent)));
                            }
                        }
                    }
                }

                if let Some((p, _, extent)) = chosen {
                    if extent.is_some() {
                        layout_extent = extent;
                    }
                    // Store the rotation/mirror that was actually used, not
                    // the GA genes (they differ with greedy rotation search).
                    placed.push(ItemSpec {
                        id: item.id,
                        rotation: p.rotation,
                        flipped: p.flipped,
                    });
                    placements.push(p);
                    let placed_ring = translate_ring(
                        &self.rotated_shape(item.id, p.rotation, p.flipped).outer,
                        Point::new(p.x, p.y),
                    );
                    let rb = bounds(&placed_ring);
                    placed_bbox = Some(match placed_bbox {
                        None => rb,
                        Some(o) => o.union(&rb),
                    });
                    if self.merge_lines {
                        placed_display.extend(self.shifted_display_rings(
                            item.id,
                            p.rotation,
                            p.flipped,
                            Point::new(p.x, p.y),
                        ));
                    }
                    placed_in_this_bin.push(spec_idx);
                }
            }

            if let Some(extent) = layout_extent {
                fitness += extent / self.bin_area;
            }

            // Remove placed items from remaining (by spec index, descending).
            placed_in_this_bin.sort_unstable();
            for idx in placed_in_this_bin.into_iter().rev() {
                if let Some(pos) = remaining.iter().position(|&x| x == idx) {
                    remaining.remove(pos);
                }
            }

            if placements.is_empty() {
                break;
            }
            all_bins.push(placements);
            let placed_count: usize = all_bins.iter().map(|b| b.len()).sum();
            on_placed(placed_count);
        }

        fitness += 2.0 * remaining.len() as f64;
        let unplaced = remaining.iter().map(|&i| specs[i].id).collect();
        PlaceResult {
            bins: all_bins,
            unplaced,
            fitness,
        }
    }
}

/// Total length of collinear overlapping edges between ring `p` and all
/// rings in `parts`, together with the merged segments.
pub fn merged_length(
    parts: &[Ring],
    p: &Ring,
    min_length: f64,
    tolerance: f64,
) -> (f64, Vec<(Point, Point)>) {
    let min2 = min_length * min_length;
    let mut total = 0.0;
    let mut segments: Vec<(Point, Point)> = Vec::new();
    let n = p.len();
    if n < 2 {
        return (0.0, segments);
    }
    for i in 0..n {
        let a1 = p[i];
        let a2 = p[(i + 1) % n];
        let da = a2 - a1;
        if da.norm2() < min2 {
            continue;
        }
        let angle = da.y.atan2(da.x);
        let (s, c) = angle.sin_cos();
        let len_a = da.x * c + da.y * s; // signed length along the axis
        for b in parts {
            let m = b.len();
            if m < 2 {
                continue;
            }
            for k in 0..m {
                let b1 = b[k];
                let b2 = b[(k + 1) % m];
                let db = b2 - b1;
                if db.norm2() < min2 {
                    continue;
                }
                let r1 = b1 - a1;
                let r2 = b2 - a1;
                // Rotate so that a1->a2 lies on the x axis.
                let y1 = -r1.x * s + r1.y * c;
                let y2 = -r2.x * s + r2.y * c;
                if y1.abs() > tolerance || y2.abs() > tolerance {
                    continue;
                }
                let x1 = r1.x * c + r1.y * s;
                let x2 = r2.x * c + r2.y * s;
                let min1 = 0.0f64.min(len_a);
                let max1 = 0.0f64.max(len_a);
                let min_b = x1.min(x2);
                let max_b = x1.max(x2);
                if min_b >= max1 || max_b <= min1 {
                    continue;
                }
                let lo = min1.max(min_b);
                let hi = max1.min(max_b);
                let len = hi - lo;
                if len > 0.0 && len * len > min2 {
                    total += len;
                    let (s2, c2) = angle.sin_cos();
                    segments.push((
                        a1 + Point::new(lo * c2, lo * s2),
                        a1 + Point::new(hi * c2, hi * s2),
                    ));
                }
            }
        }
    }
    (total, segments)
}

/// Bounding box of the already placed parts united with a moved part
/// bounding box (`part_bbox` translated by `t`).
fn bbox_with_placed(
    placed: Option<Rect>,
    part_bbox: &Rect,
    t: Point,
) -> (f64, f64, f64, f64) {
    let moved = Rect {
        x: part_bbox.x + t.x,
        y: part_bbox.y + t.y,
        width: part_bbox.width,
        height: part_bbox.height,
    };
    let r = match placed {
        Some(p) => moved.union(&p),
        None => moved,
    };
    (r.x, r.y, r.max_x(), r.max_y())
}

// ---------------------------------------------------------------------------
// Genetic algorithm
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Individual {
    order: Vec<usize>,
    rotations: Vec<f64>,
    flips: Vec<bool>,
    fitness: Option<f64>,
}

struct GeneticAlgorithm {
    parts: Vec<Part>,
    bin_width: f64,
    bin_height: f64,
    config: NestConfig,
    population: Vec<Individual>,
    rng: StdRng,
}

impl GeneticAlgorithm {
    fn new(parts: &[Part], bin_bounds: Rect, config: &NestConfig, rng: StdRng) -> Self {
        let mut ga = Self {
            parts: parts.to_vec(),
            bin_width: bin_bounds.width,
            bin_height: bin_bounds.height,
            config: config.clone(),
            population: Vec::new(),
            rng,
        };
        // Seed with decreasing part area.
        let mut adam: Vec<usize> = (0..parts.len()).collect();
        adam.sort_by(|&a, &b| {
            parts[b]
                .area
                .partial_cmp(&parts[a].area)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let variants: Vec<(f64, bool)> = adam.iter().map(|&id| ga.random_variant(id)).collect();
        ga.population.push(Individual {
            order: adam,
            rotations: variants.iter().map(|v| v.0).collect(),
            flips: variants.iter().map(|v| v.1).collect(),
            fitness: None,
        });
        while ga.population.len() < config.population_size.max(1) {
            let first = ga.population[0].clone();
            let mutant = ga.mutate(&first);
            ga.population.push(mutant);
        }
        ga
    }

    fn angle_list(&self) -> Vec<f64> {
        rotation_angle_list(&self.config)
    }

    /// Pick a random rotation (and mirror, when enabled) that still lets the
    /// part fit inside the bin's bounding box.
    fn random_variant(&mut self, part_id: usize) -> (f64, bool) {
        let mut variants: Vec<(f64, bool)> = Vec::new();
        for a in self.angle_list() {
            variants.push((a, false));
            if self.config.allow_flip {
                variants.push((a, true));
            }
        }
        // Fisher-Yates shuffle.
        for i in (1..variants.len()).rev() {
            let j = self.rng.random_range(0..=i);
            variants.swap(i, j);
        }
        for &(a, f) in &variants {
            let mut ring = rotate_ring(&self.parts[part_id].collision.outer, a.to_radians());
            if f {
                ring = mirror_x(&ring);
            }
            let b = bounds(&ring);
            if b.width < self.bin_width && b.height < self.bin_height {
                if self.config.strict_direction && !self.config.packing.allows_bounds(b) {
                    continue;
                }
                if self.config.preserve_grain {
                    let m = a.rem_euclid(180.0);
                    if !(m < 1e-9 || (180.0 - m).abs() < 1e-9) {
                        continue;
                    }
                }
                return (a, f);
            }
        }
        (0.0, false)
    }

    fn mutate(&mut self, individual: &Individual) -> Individual {
        let mut clone = Individual {
            order: individual.order.clone(),
            rotations: individual.rotations.clone(),
            flips: individual.flips.clone(),
            fitness: None,
        };
        let rate = 0.01 * self.config.mutation_rate;
        for i in 0..clone.order.len() {
            if self.rng.random::<f64>() < rate {
                let j = i + 1;
                if j < clone.order.len() {
                    clone.order.swap(i, j);
                }
            }
            if self.rng.random::<f64>() < rate {
                let pid = clone.order[i];
                let (a, f) = self.random_variant(pid);
                clone.rotations[i] = a;
                clone.flips[i] = f;
            }
            if self.config.allow_flip && self.rng.random::<f64>() < rate {
                clone.flips[i] = !clone.flips[i];
            }
        }
        clone
    }

    fn mate(&mut self, male_idx: usize, female_idx: usize) -> (Individual, Individual) {
        let male = self.population[male_idx].clone();
        let female = self.population[female_idx].clone();
        let len = male.order.len();
        if len == 0 {
            return (
                Individual {
                    order: Vec::new(),
                    rotations: Vec::new(),
                    flips: Vec::new(),
                    fitness: None,
                },
                Individual {
                    order: Vec::new(),
                    rotations: Vec::new(),
                    flips: Vec::new(),
                    fitness: None,
                },
            );
        }
        let rand = self.rng.random::<f64>().clamp(0.1, 0.9);
        let cutpoint = ((rand * (len as f64 - 1.0)).round() as usize).min(len - 1);

        let mut gene1: Vec<usize> = male.order[..cutpoint].to_vec();
        let mut rot1: Vec<f64> = male.rotations[..cutpoint].to_vec();
        let mut flip1: Vec<bool> = male.flips[..cutpoint].to_vec();
        for i in 0..female.order.len() {
            if !gene1.contains(&female.order[i]) {
                gene1.push(female.order[i]);
                rot1.push(female.rotations[i]);
                flip1.push(female.flips[i]);
            }
        }

        let mut gene2: Vec<usize> = female.order[..cutpoint].to_vec();
        let mut rot2: Vec<f64> = female.rotations[..cutpoint].to_vec();
        let mut flip2: Vec<bool> = female.flips[..cutpoint].to_vec();
        for i in 0..male.order.len() {
            if !gene2.contains(&male.order[i]) {
                gene2.push(male.order[i]);
                rot2.push(male.rotations[i]);
                flip2.push(male.flips[i]);
            }
        }

        (
            Individual {
                order: gene1,
                rotations: rot1,
                flips: flip1,
                fitness: None,
            },
            Individual {
                order: gene2,
                rotations: rot2,
                flips: flip2,
                fitness: None,
            },
        )
    }

    fn random_weighted_individual(&mut self, exclude: Option<usize>) -> usize {
        let cands: Vec<usize> = (0..self.population.len())
            .filter(|&i| Some(i) != exclude)
            .collect();
        if cands.is_empty() {
            return 0;
        }
        let n = cands.len();
        let rand = self.rng.random::<f64>();
        if self.config.selection == SelectionMode::FavorBest {
            // Linear weights: the fittest individual (index 0) gets n shares,
            // the worst gets 1.
            let total = (n * (n + 1)) as f64 / 2.0;
            let mut acc = 0.0;
            for (i, &idx) in cands.iter().enumerate() {
                acc += (n - i) as f64 / total;
                if rand <= acc {
                    return idx;
                }
            }
            return cands[0];
        }
        let weight = 1.0 / n as f64;
        let mut lower = 0.0;
        let mut upper = weight;
        for (i, &idx) in cands.iter().enumerate() {
            if rand > lower && rand < upper {
                return idx;
            }
            lower = upper;
            upper += 2.0 * weight * ((n - i) as f64 / n as f64);
        }
        cands[0]
    }

    fn generation(&mut self) {
        self.population.sort_by(|a, b| {
            let fa = a.fitness.unwrap_or(f64::INFINITY);
            let fb = b.fitness.unwrap_or(f64::INFINITY);
            fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal)
        });
        // Elitism: keep the fittest individual (with its fitness).
        let mut newpop: Vec<Individual> = vec![self.population[0].clone()];
        let target = self.population.len();
        while newpop.len() < target {
            let male = self.random_weighted_individual(None);
            let female = self.random_weighted_individual(Some(male));
            let (c1, c2) = self.mate(male, female);
            let m1 = self.mutate(&c1);
            newpop.push(m1);
            if newpop.len() < target {
                let m2 = self.mutate(&c2);
                newpop.push(m2);
            }
        }
        self.population = newpop;
    }
}

// ---------------------------------------------------------------------------
// Public runner and results
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct NestResult {
    pub bins: Vec<Vec<Placement>>,
    pub unplaced: Vec<usize>,
    pub fitness: f64,
    /// Sheet normalized so its bounding box starts at (0, 0) (original
    /// geometry, without spacing offsets).
    pub sheet: Shape,
    /// Collision sheet used by the engine.
    pub bin_collision: Shape,
    pub parts: Vec<Part>,
    pub evaluations: usize,
    pub generations: usize,
    pub config: NestConfig,
}

impl NestResult {
    pub fn placed_count(&self) -> usize {
        self.bins.iter().map(|b| b.len()).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.unplaced.is_empty()
    }

    /// Material utilization: placed part area / total sheet area.
    pub fn utilization(&self) -> f64 {
        let used: f64 = self
            .bins
            .iter()
            .flatten()
            .map(|p| self.parts[p.id].area)
            .sum();
        let sheet_area = area_abs(&self.sheet.outer) * self.bins.len().max(1) as f64;
        if sheet_area <= 1e-12 {
            0.0
        } else {
            used / sheet_area
        }
    }

    /// Material utilization of every sheet.
    pub fn bin_utilizations(&self) -> Vec<f64> {
        let sheet_area = area_abs(&self.sheet.outer).max(1e-12);
        self.bins
            .iter()
            .map(|bin| {
                let used: f64 = bin.iter().map(|p| self.parts[p.id].area).sum();
                used / sheet_area
            })
            .collect()
    }

    /// Bounding box of all placed collision geometry inside bin `bin_index`.
    pub fn bin_bounds(&self, bin_index: usize) -> Option<Rect> {
        let bin = self.bins.get(bin_index)?;
        let mut all: Option<Rect> = None;
        for p in bin {
            let part = &self.parts[p.id];
            let rot = p.rotation.to_radians();
            let base = if p.flipped {
                mirror_x(&part.collision.outer)
            } else {
                part.collision.outer.clone()
            };
            let ring: Ring = base
                .iter()
                .map(|q| q.rotate(rot) + Point::new(p.x, p.y))
                .collect();
            let b = bounds(&ring);
            all = Some(match all {
                None => b,
                Some(o) => o.union(&b),
            });
        }
        all
    }

    /// Original part rings (with their hole flag) transformed to their final
    /// nested position.
    pub fn placed_display_rings_flagged(&self, p: &Placement) -> Vec<(Ring, bool)> {
        let part = &self.parts[p.id];
        let rad = p.rotation.to_radians();
        let off = Point::new(p.x, p.y);
        part.display_rings
            .iter()
            .map(|(r, is_hole)| {
                let base = if p.flipped { mirror_x(r) } else { r.clone() };
                (
                    base.iter().map(|q| q.rotate(rad) + off).collect(),
                    *is_hole,
                )
            })
            .collect()
    }

    /// Original part ring transformed to its final nested position.
    pub fn placed_display_rings(&self, p: &Placement) -> Vec<Ring> {
        self.placed_display_rings_flagged(p)
            .into_iter()
            .map(|(r, _)| r)
            .collect()
    }

    pub fn to_svg(&self) -> String {
        let bins: Vec<Vec<SvgPlacement>> = self
            .bins
            .iter()
            .map(|bin| {
                bin.iter()
                    .map(|p| SvgPlacement {
                        id: p.id,
                        x: p.x,
                        y: p.y,
                        rotation: p.rotation,
                        rings: self.placed_display_rings(p),
                        color: palette_color(p.id),
                    })
                    .collect()
            })
            .collect();
        export_svg_bins_full(
            &self.sheet,
            &bins,
            &if self.config.merge_lines {
                self.common_lines()
            } else {
                Vec::new()
            },
        )
    }

    /// Sheet rings and part rings laid out on a grid (one cell per bin),
    /// ready for DXF export.
    /// Shared (merged) cut segments between placed parts, per bin. These can
    /// be cut only once, saving machine time.
    pub fn common_lines(&self) -> Vec<Vec<(Point, Point)>> {
        let mut out = Vec::new();
        for bin in &self.bins {
            let mut others = Vec::new();
            let mut segs: Vec<(Point, Point)> = Vec::new();
            for placement in bin {
                let rings = self.placed_display_rings(placement);
                for ring in &rings {
                    let (_, segments) = merged_length(
                        &others,
                        ring,
                        self.config.merge_min_length,
                        COINCIDENCE_TOLERANCE,
                    );
                    segs.extend(segments);
                }
                others.extend(rings);
            }
            // Deduplicate segments found from both sides.
            let mut seen = std::collections::HashSet::new();
            let mut uniq = Vec::new();
            for (a, b) in segs {
                let (p, q) = if (a.x, a.y) < (b.x, b.y) { (a, b) } else { (b, a) };
                let key = (
                    (p.x * 1e6).round() as i64,
                    (p.y * 1e6).round() as i64,
                    (q.x * 1e6).round() as i64,
                    (q.y * 1e6).round() as i64,
                );
                if seen.insert(key) {
                    uniq.push((a, b));
                }
            }
            out.push(uniq);
        }
        out
    }

    /// Sheet rings, part rings and shared cut lines laid out on a grid (one
    /// cell per bin), ready for DXF/PLT export. Coordinates are mirrored to
    /// y-up.
    pub fn layout_for_dxf(&self) -> (Vec<Ring>, Vec<Vec<Ring>>, Vec<(Point, Point)>) {
        let b = bounds(&self.sheet.outer);
        let w = b.width.max(1.0);
        let h = b.height.max(1.0);
        let gap = (w.max(h) * 0.05).max(5.0);
        let n = self.bins.len().max(1);
        let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
        let mut sheets: Vec<Ring> = Vec::new();
        let mut parts: Vec<Vec<Ring>> = Vec::new();
        let bin_common = if self.config.merge_lines {
            self.common_lines()
        } else {
            Vec::new()
        };
        let mut common: Vec<(Point, Point)> = Vec::new();
        for (i, bin) in self.bins.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let off = Point::new(col as f64 * (w + gap), row as f64 * (h + gap));
            sheets.push(translate_ring(&self.sheet.outer, off));
            for hole in &self.sheet.holes {
                sheets.push(translate_ring(hole, off));
            }
            for p in bin {
                parts.push(
                    self.placed_display_rings(p)
                        .into_iter()
                        .map(|r| translate_ring(&r, off))
                        .collect(),
                );
            }
            if let Some(segs) = bin_common.get(i) {
                for (a, b) in segs {
                    common.push((*a + off, *b + off));
                }
            }
        }
        // DXF / HPGL are y-up while the engine works in y-down coordinates:
        // mirror y so the exported layout keeps the input's visual
        // orientation and has non-negative coordinates.
        let mut max_y = f64::NEG_INFINITY;
        for r in sheets.iter().chain(parts.iter().flatten()) {
            for p in r {
                max_y = max_y.max(p.y);
            }
        }
        if max_y.is_finite() {
            let flip = |r: &Ring| -> Ring {
                r.iter().map(|p| Point::new(p.x, max_y - p.y)).collect()
            };
            sheets = sheets.iter().map(flip).collect();
            parts = parts.iter().map(|g| g.iter().map(flip).collect()).collect();
            common = common
                .iter()
                .map(|(a, b)| (Point::new(a.x, max_y - a.y), Point::new(b.x, max_y - b.y)))
                .collect();
        }
        (sheets, parts, common)
    }

    pub fn to_dxf(&self) -> Result<String, String> {
        let (sheets, parts, common) = self.layout_for_dxf();
        crate::dxf::export_dxf_full(&sheets, &parts, &common)
    }

    /// HPGL (`.plt`) of the same grid layout used by [`Self::to_dxf`].
    pub fn to_plt(&self) -> String {
        let (sheets, parts, common) = self.layout_for_dxf();
        crate::plt::export_plt_full(&sheets, &parts, &common)
    }
}

fn make_rng(seed: Option<u64>) -> StdRng {
    let s = seed.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E3779B97F4A7C15)
    });
    StdRng::seed_from_u64(s)
}

/// Progress events reported while nesting.
pub enum NestEvent<'a> {
    /// Best complete layout found so far.
    Best(&'a NestResult),
    /// Placement progress inside one evaluation.
    Placed { placed: usize, total: usize },
}

/// Nest `part_rings` on `sheet` using `config`.
///
/// The sheet is normalized to the origin. Each used sheet is stored in `bins`.
pub fn nest(part_rings: Vec<Ring>, sheet: Shape, config: &NestConfig) -> NestResult {
    nest_with_progress(part_rings, sheet, config, |_| {})
}

/// Like [`nest`], but reports progress through `on_event` (used by the GUI
/// for a live preview and progress bars).
pub fn nest_with_progress(
    part_rings: Vec<Ring>,
    sheet: Shape,
    config: &NestConfig,
    on_event: impl FnMut(NestEvent),
) -> NestResult {
    let (parts, _) = build_parts(part_rings, config);
    nest_prepared_parts_with_progress(parts, sheet, config, on_event)
}

/// Nest workspace shapes without reassigning holes between them.
pub fn nest_shapes_with_progress(
    shapes: &[Shape],
    sheet: Shape,
    config: &NestConfig,
    copies: usize,
    on_event: impl FnMut(NestEvent),
) -> NestResult {
    let parts = build_shape_parts(shapes, copies, config);
    nest_prepared_parts_with_progress(parts, sheet, config, on_event)
}

pub(crate) fn nest_prepared_parts_with_progress(
    parts: Vec<Part>,
    sheet: Shape,
    config: &NestConfig,
    mut on_event: impl FnMut(NestEvent),
) -> NestResult {
    let sheet_norm = normalize_sheet(&sheet);
    let bin_collision = build_collision_bin(&sheet_norm, config);
    let bin_bounds = bounds(&bin_collision.outer);

    if parts.is_empty() {
        return NestResult {
            bins: Vec::new(),
            unplaced: Vec::new(),
            fitness: 0.0,
            sheet: sheet_norm,
            bin_collision,
            parts,
            evaluations: 0,
            generations: 0,
            config: config.clone(),
        };
    }

    // Automatic effort scaling for big jobs.
    let mut eff = config.clone();
    if config.auto_effort {
        let n = parts.len();
        if n > 200 {
            eff.population_size = eff.population_size.min(4);
            eff.generations = eff.generations.min(2);
            eff.local_search_rounds = eff.local_search_rounds.min(1);
        } else if n > 100 {
            eff.population_size = eff.population_size.min(6);
            eff.generations = eff.generations.min(5);
        }
    }

    let nfp_cache = NfpCache::default();
    let mut engine = Engine::new(&parts, bin_collision.clone(), &eff, &nfp_cache);
    let mut ga = GeneticAlgorithm::new(&parts, bin_bounds, &eff, make_rng(eff.seed));

    let mut best: Option<(f64, PlaceResult)> = None;
    let mut best_genes: Option<Individual> = None;
    let mut best_generation = 0usize;
    let mut generation = 0usize;
    let mut evaluations = 0usize;
    let mut guard = 0usize;
    let max_guard = (eff.generations + 2) * (eff.population_size + 1) * 4 + 100;

    let specs_of = |ind: &Individual| -> Vec<ItemSpec> {
        ind.order
            .iter()
            .zip(ind.rotations.iter())
            .zip(ind.flips.iter())
            .map(|((&id, &rotation), &flipped)| ItemSpec {
                id,
                rotation,
                flipped,
            })
            .collect()
    };

    let make_result = |place: &PlaceResult, fitness: f64, generations: usize, evaluations: usize| {
        NestResult {
            bins: place.bins.clone(),
            unplaced: place.unplaced.clone(),
            fitness,
            sheet: sheet_norm.clone(),
            bin_collision: bin_collision.clone(),
            parts: parts.clone(),
            evaluations,
            generations,
            config: eff.clone(),
        }
    };

    loop {
        guard += 1;
        if guard > max_guard {
            break;
        }
        let unevaluated: Vec<usize> = (0..ga.population.len())
            .filter(|&i| ga.population[i].fitness.is_none())
            .collect();
        if unevaluated.is_empty() {
            if generation >= eff.generations {
                break;
            }
            generation += 1;
            ga.generation();
            if let Some((fit, res)) = &best {
                let progress = make_result(res, *fit, generation, evaluations);
                on_event(NestEvent::Best(&progress));
            }
            continue;
        }

        let results: Vec<(usize, PlaceResult)> = if eff.parallel && unevaluated.len() > 1 {
            use rayon::prelude::*;
            unevaluated
                .par_iter()
                .map(|&idx| {
                    let specs = specs_of(&ga.population[idx]);
                    let mut eng = Engine::new(&parts, bin_collision.clone(), &eff, &nfp_cache);
                    (idx, eng.place_paths(&specs))
                })
                .collect()
        } else {
            unevaluated
                .iter()
                .map(|&idx| {
                    let specs = specs_of(&ga.population[idx]);
                    let total = specs.len();
                    let mut progress = |placed: usize| {
                        on_event(NestEvent::Placed { placed, total });
                    };
                    (
                        idx,
                        engine.place_paths_with_progress(&specs, &mut progress),
                    )
                })
                .collect()
        };

        for (idx, res) in results {
            evaluations += 1;
            ga.population[idx].fitness = Some(res.fitness);
            let improved = match &best {
                None => true,
                Some((bf, _)) => res.fitness < *bf - 1e-12,
            };
            if improved {
                best = Some((res.fitness, res));
                best_genes = Some(ga.population[idx].clone());
                best_generation = generation;
            }
        }

        // Only check early stopping at generation boundaries.
        let at_boundary = ga.population.iter().all(|ind| ind.fitness.is_some());
        if at_boundary
            && eff.stagnation_generations > 0
            && generation.saturating_sub(best_generation) >= eff.stagnation_generations
        {
            break;
        }
    }

    // Final polish: re-place the best order trying every rotation/mirror.
    if eff.polish {
        if let Some(ind) = &best_genes {
            let mut polish_cfg = eff.clone();
            polish_cfg.greedy_rotation = true;
            let specs = specs_of(ind);
            let mut eng = Engine::new(&parts, bin_collision.clone(), &polish_cfg, &nfp_cache);
            let res = eng.place_paths(&specs);
            evaluations += 1;
            let improved = match &best {
                None => true,
                Some((bf, _)) => res.fitness < *bf - 1e-12,
            };
            if improved {
                best = Some((res.fitness, res));
            }
        }
    }

    // Local search around the best solution: try rotation/mirror variants and
    // adjacent order swaps, keeping any improvement.
    if eff.local_search {
        if let Some(ind) = &best_genes {
            let mut order = ind.order.clone();
            let mut rots = ind.rotations.clone();
            let mut flips = ind.flips.clone();
            let mut best_fit = best.as_ref().map(|(f, _)| *f).unwrap_or(f64::INFINITY);
            let n = order.len();
            // Scale the refinement budget with the GA effort: tiny GA
            // settings must not trigger a long local search.
            let effort = eff.population_size.saturating_mul(eff.generations.max(1));
            let budget = (effort / 2).min(40);
            if budget == 0 {
                // No effort requested: skip the local search entirely.
            } else {
                let mut used = 0usize;
            'rounds: for _ in 0..eff.local_search_rounds.max(1) {
                let mut improved = false;
                // Orientations.
                for i in 0..n {
                    for (a, f) in engine.allowed_variants(order[i]) {
                        if used >= budget {
                            break 'rounds;
                        }
                        if (a - rots[i]).abs() < 1e-9 && f == flips[i] {
                            continue;
                        }
                        let (oa, of) = (rots[i], flips[i]);
                        rots[i] = a;
                        flips[i] = f;
                        let specs: Vec<ItemSpec> = order
                            .iter()
                            .zip(rots.iter())
                            .zip(flips.iter())
                            .map(|((&id, &rotation), &flipped)| ItemSpec {
                                id,
                                rotation,
                                flipped,
                            })
                            .collect();
                        let res = engine.place_paths(&specs);
                        used += 1;
                        if res.fitness < best_fit - 1e-12 {
                            best_fit = res.fitness;
                            best = Some((res.fitness, res));
                            improved = true;
                        } else {
                            rots[i] = oa;
                            flips[i] = of;
                        }
                    }
                }
                // Adjacent order swaps.
                for i in 0..n.saturating_sub(1) {
                    if used >= budget {
                        break 'rounds;
                    }
                    order.swap(i, i + 1);
                    let specs: Vec<ItemSpec> = order
                        .iter()
                        .zip(rots.iter())
                        .zip(flips.iter())
                        .map(|((&id, &rotation), &flipped)| ItemSpec {
                            id,
                            rotation,
                            flipped,
                        })
                        .collect();
                    let res = engine.place_paths(&specs);
                    used += 1;
                    if res.fitness < best_fit - 1e-12 {
                        best_fit = res.fitness;
                        best = Some((res.fitness, res));
                        improved = true;
                    } else {
                        order.swap(i, i + 1);
                    }
                }
                if !improved {
                    break;
                }
            }
            }
        }
    }

    let (fitness, place) = best.unwrap_or((0.0, PlaceResult {
        bins: Vec::new(),
        unplaced: (0..parts.len()).collect(),
        fitness: 0.0,
    }));

    NestResult {
        bins: place.bins,
        unplaced: place.unplaced,
        fitness,
        sheet: sheet_norm,
        bin_collision,
        parts,
        evaluations,
        generations: generation,
        config: eff,
    }
}

/// Convenience: rectangular sheet with given width and height.
pub fn nest_rect(part_rings: Vec<Ring>, width: f64, height: f64, config: &NestConfig) -> NestResult {
    let sheet = Shape::new(vec![
        Point::new(0.0, 0.0),
        Point::new(width, 0.0),
        Point::new(width, height),
        Point::new(0.0, height),
    ]);
    nest(part_rings, sheet, config)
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

    fn rect_ring_paths(p: &Placement, parts: &[Part]) -> Ring {
        let rad = p.rotation.to_radians();
        let base = if p.flipped {
            mirror_x(&parts[p.id].outer)
        } else {
            parts[p.id].outer.clone()
        };
        base.iter()
            .map(|q| q.rotate(rad) + Point::new(p.x, p.y))
            .collect()
    }

    fn rings_overlap(a: &Ring, b: &Ring) -> bool {
        let ba = bounds(a);
        let bb = bounds(b);
        if ba.max_x() <= bb.min_x() + 1e-6
            || bb.max_x() <= ba.min_x() + 1e-6
            || ba.max_y() <= bb.min_y() + 1e-6
            || bb.max_y() <= ba.min_y() + 1e-6
        {
            return false;
        }
        // Check vertex containment both ways (sufficient for convex rects).
        a.iter().any(|p| point_in_ring(*p, b)) || b.iter().any(|p| point_in_ring(*p, a))
    }

    #[test]
    fn build_parts_detects_holes() {
        let cfg = NestConfig::default();
        let (parts, info) = build_parts(
            vec![rect(0.0, 0.0, 40.0, 40.0), rect(10.0, 10.0, 20.0, 20.0)],
            &cfg,
        );
        assert_eq!(info.parts, 1);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].holes.len(), 1);
        assert!((parts[0].area - (1600.0 - 400.0)).abs() < 1e-6);
        assert_eq!(parts[0].display_rings.len(), 2);
    }

    #[test]
    fn build_parts_applies_spacing_offsets() {
        let cfg = NestConfig {
            spacing: 2.0,
            ..Default::default()
        };
        let (parts, _) = build_parts(vec![rect(0.0, 0.0, 10.0, 10.0)], &cfg);
        let b = bounds(&parts[0].collision.outer);
        assert!((b.width - 12.0).abs() < 0.05, "width {}", b.width);
        assert!((b.height - 12.0).abs() < 0.05);
    }

    #[test]
    fn nest_four_squares_in_sheet() {
        let cfg = NestConfig {
            rotations: 1,
            population_size: 4,
            generations: 2,
            seed: Some(7),
            ..Default::default()
        };
        let rings = vec![
            rect(0.0, 0.0, 30.0, 30.0),
            rect(50.0, 0.0, 30.0, 30.0),
            rect(100.0, 0.0, 30.0, 30.0),
            rect(150.0, 0.0, 30.0, 30.0),
        ];
        let res = nest_rect(rings, 100.0, 100.0, &cfg);
        assert!(res.is_complete(), "unplaced: {:?}", res.unplaced);
        assert_eq!(res.bins.len(), 1, "fitness {}", res.fitness);
        assert_eq!(res.placed_count(), 4);
        let bin = &res.bins[0];
        // All parts inside the sheet.
        for p in bin {
            let r = rect_ring_paths(p, &res.parts);
            let b = bounds(&r);
            assert!(b.min_x() >= -1e-6 && b.min_y() >= -1e-6, "bounds {:?}", b);
            assert!(b.max_x() <= 100.0 + 1e-6 && b.max_y() <= 100.0 + 1e-6, "bounds {:?}", b);
        }
        // No pair overlaps.
        for i in 0..bin.len() {
            for j in (i + 1)..bin.len() {
                let ri = rect_ring_paths(&bin[i], &res.parts);
                let rj = rect_ring_paths(&bin[j], &res.parts);
                assert!(!rings_overlap(&ri, &rj), "parts {i} and {j} overlap");
            }
        }
        let svg = res.to_svg();
        assert!(svg.contains("<svg"));
        assert_eq!(svg.matches("class=\"part\"").count(), 4);
    }

    #[test]
    fn spacing_is_respected_between_parts() {
        let cfg = NestConfig {
            spacing: 4.0,
            rotations: 1,
            population_size: 3,
            generations: 1,
            seed: Some(3),
            ..Default::default()
        };
        let rings = vec![rect(0.0, 0.0, 10.0, 10.0), rect(30.0, 0.0, 10.0, 10.0)];
        let res = nest_rect(rings, 100.0, 100.0, &cfg);
        assert!(res.is_complete());
        assert_eq!(res.bins.len(), 1);
        let bin = &res.bins[0];
        let r0 = rect_ring_paths(&bin[0], &res.parts);
        let r1 = rect_ring_paths(&bin[1], &res.parts);
        let b0 = bounds(&r0);
        let b1 = bounds(&r1);
        // Original 10x10 squares with spacing 4 must leave at least 4 units
        // between them on either x or y.
        let gap_x = (b1.min_x() - b0.max_x()).max(b0.min_x() - b1.max_x());
        let gap_y = (b1.min_y() - b0.max_y()).max(b0.min_y() - b1.max_y());
        assert!(
            gap_x >= 4.0 - 1e-3 || gap_y >= 4.0 - 1e-3,
            "gap_x={gap_x} gap_y={gap_y} b0={b0:?} b1={b1:?}"
        );
        // And 2 units from the sheet border.
        for b in [b0, b1] {
            assert!(b.min_x() >= 2.0 - 1e-3 && b.min_y() >= 2.0 - 1e-3);
            assert!(b.max_x() <= 98.0 + 1e-3 && b.max_y() <= 98.0 + 1e-3);
        }
    }

    #[test]
    fn opens_multiple_bins_when_needed() {
        let cfg = NestConfig {
            rotations: 1,
            population_size: 3,
            generations: 0,
            seed: Some(11),
            ..Default::default()
        };
        let rings: Vec<Ring> = (0..5).map(|i| rect(i as f64 * 50.0, 0.0, 30.0, 30.0)).collect();
        let res = nest_rect(rings, 50.0, 50.0, &cfg);
        assert!(res.is_complete());
        assert_eq!(res.bins.len(), 5, "bins {}", res.bins.len());
        assert_eq!(res.placed_count(), 5);
    }

    #[test]
    fn oversized_part_is_unplaced() {
        let cfg = NestConfig {
            rotations: 1,
            population_size: 2,
            generations: 0,
            seed: Some(1),
            ..Default::default()
        };
        let rings = vec![rect(0.0, 0.0, 30.0, 30.0), rect(40.0, 0.0, 80.0, 30.0)];
        let res = nest_rect(rings, 60.0, 60.0, &cfg);
        assert_eq!(res.parts.len(), 2);
        assert_eq!(res.placed_count(), 1);
        assert_eq!(res.unplaced.len(), 1);
        assert!(!res.is_complete());
    }

    #[test]
    fn part_nests_inside_hole_when_enabled() {
        let cfg = NestConfig {
            spacing: 0.0,
            rotations: 1,
            population_size: 4,
            generations: 2,
            seed: Some(5),
            use_holes: true,
            ..Default::default()
        };
        let frame = rect(0.0, 0.0, 40.0, 40.0);
        let hole = rect(10.0, 10.0, 20.0, 20.0);
        let small = rect(60.0, 0.0, 10.0, 10.0);
        // Sheet is 45x45 so the frame and the small part cannot sit side by
        // side; the small part must go into the frame's hole.
        let res = nest(
            vec![frame, hole, small],
            Shape::new(rect(0.0, 0.0, 45.0, 45.0)),
            &cfg,
        );
        assert!(res.is_complete(), "unplaced {:?}", res.unplaced);
        assert_eq!(res.bins.len(), 1, "bins {}", res.bins.len());
        assert_eq!(res.placed_count(), 2);
        // The small 10x10 part must be inside the frame's 20x20 hole, i.e.
        // its final bounding box lies within the frame's inner region.
        let small_id = res
            .parts
            .iter()
            .find(|p| (p.area - 100.0).abs() < 1e-6)
            .map(|p| p.id)
            .unwrap();
        let frame_id = res
            .parts
            .iter()
            .find(|p| (p.area - 1200.0).abs() < 1e-6)
            .map(|p| p.id)
            .unwrap();
        let fp = res.bins[0].iter().find(|p| p.id == frame_id).unwrap();
        let fb = bounds(&rect_ring_paths(fp, &res.parts));
        let sp = res.bins[0].iter().find(|p| p.id == small_id).unwrap();
        let sb = bounds(&rect_ring_paths(sp, &res.parts));
        // The frame's hole is the 20x20 square at (10,10)..(30,30) relative
        // to the frame's bounding box.
        let hole = Rect {
            x: fb.x + 10.0,
            y: fb.y + 10.0,
            width: (fb.width - 20.0).max(0.0),
            height: (fb.height - 20.0).max(0.0),
        };
        assert!(
            sb.min_x() >= hole.min_x() - 1e-4
                && sb.max_x() <= hole.max_x() + 1e-4
                && sb.min_y() >= hole.min_y() - 1e-4
                && sb.max_y() <= hole.max_y() + 1e-4,
            "small bounds {:?} not inside hole {:?} (frame {:?})",
            sb,
            hole,
            fb
        );
    }

    #[test]
    fn flip_and_packing_options_nest_cleanly() {
        for packing in [
            PackingDirection::Horizontal,
            PackingDirection::Vertical,
            PackingDirection::Free,
        ] {
            let cfg = NestConfig {
                rotations: 4,
                allow_flip: true,
                packing,
                population_size: 4,
                generations: 2,
                seed: Some(11),
                ..Default::default()
            };
            let rings = vec![
                rect(0.0, 0.0, 40.0, 20.0),
                rect(0.0, 0.0, 20.0, 40.0),
                rect(0.0, 0.0, 30.0, 30.0),
            ];
            let res = nest_rect(rings, 100.0, 100.0, &cfg);
            assert!(res.is_complete(), "packing {:?}: unplaced {:?}", packing, res.unplaced);
            for bin in &res.bins {
                for i in 0..bin.len() {
                    for j in (i + 1)..bin.len() {
                        let ri = rect_ring_paths(&bin[i], &res.parts);
                        let rj = rect_ring_paths(&bin[j], &res.parts);
                        assert!(
                            !rings_overlap(&ri, &rj),
                            "packing {:?}: parts {} and {} overlap",
                            packing,
                            bin[i].id,
                            bin[j].id
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn free_packing_uses_orientations_that_fit_either_sheet_axis() {
        let config = NestConfig {
            packing: PackingDirection::Free,
            strict_direction: true,
            seed: Some(11),
            ..Default::default()
        };
        let parts = vec![rect(0.0, 0.0, 80.0, 20.0); 2];
        for (width, height) in [(60.0, 100.0), (100.0, 60.0)] {
            let result = nest_rect(parts.clone(), width, height, &config);
            assert!(result.is_complete());
            assert_eq!(result.bins.len(), 1);
            for placement in &result.bins[0] {
                let bounds = bounds(&rect_ring_paths(placement, &result.parts));
                assert_eq!(bounds.width > bounds.height, width > height);
            }
        }
    }

    #[test]
    fn merged_length_of_shared_edge() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(10.0, 0.0, 10.0, 10.0); // shares the edge x = 10
        let (len, segs) = merged_length(&[a.clone()], &b, 0.5, 1e-3);
        assert!((len - 10.0).abs() < 1e-6, "len {len}");
        assert_eq!(segs.len(), 1, "segs {segs:?}");
        let (c1, c2) = segs[0];
        assert!((c1.x - 10.0).abs() < 1e-6 && (c2.x - 10.0).abs() < 1e-6);

        // Far apart: nothing merges.
        let c = rect(100.0, 0.0, 10.0, 10.0);
        let (len2, segs2) = merged_length(&[a], &c, 0.5, 1e-3);
        assert!(len2 < 1e-9, "len2 {len2}");
        assert!(segs2.is_empty());
    }

    #[test]
    fn a_part_can_share_cut_edges_with_another_parts_hole() {
        let config = NestConfig::default();
        let sheet = Shape::new(rect(0.0, 0.0, 40.0, 40.0));
        let shapes = [
            Shape::with_holes(rect(0.0, 0.0, 20.0, 20.0), vec![rect(5.0, 5.0, 10.0, 10.0)]),
            Shape::new(rect(0.0, 0.0, 10.0, 10.0)),
        ];
        let result = NestResult {
            bins: vec![vec![
                Placement { id: 0, x: 0.0, y: 0.0, rotation: 0.0, flipped: false },
                Placement { id: 1, x: 5.0, y: 5.0, rotation: 0.0, flipped: false },
            ]],
            unplaced: Vec::new(),
            fitness: 0.0,
            bin_collision: sheet.clone(),
            sheet,
            parts: build_shape_parts(&shapes, 1, &config),
            evaluations: 0,
            generations: 0,
            config,
        };
        let cuts = result.common_lines();
        assert_eq!(cuts[0].len(), 4);
        assert!((cuts[0].iter().map(|(a, b)| a.dist(*b)).sum::<f64>() - 40.0).abs() < 1e-6);
    }

    #[test]
    fn random_nests_are_valid() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(123);
        let cfg = NestConfig {
            rotations: 4,
            population_size: 4,
            generations: 2,
            seed: Some(1),
            ..Default::default()
        };
        for _case in 0..3 {
            let mut rings = Vec::new();
            for i in 0..6 {
                let w = rng.random_range(5.0..30.0);
                let h = rng.random_range(5.0..30.0);
                rings.push(rect(i as f64 * 40.0, 0.0, w, h));
            }
            let res = nest_rect(rings, 100.0, 100.0, &cfg);
            assert!(res.is_complete(), "unplaced {:?}", res.unplaced);
            for bin in &res.bins {
                for p in bin {
                    let b = bounds(&rect_ring_paths(p, &res.parts));
                    assert!(
                        b.min_x() >= -1e-3
                            && b.min_y() >= -1e-3
                            && b.max_x() <= 100.0 + 1e-3
                            && b.max_y() <= 100.0 + 1e-3,
                        "part outside the sheet: {b:?}"
                    );
                }
                for i in 0..bin.len() {
                    for j in (i + 1)..bin.len() {
                        assert!(
                            !rings_overlap(
                                &rect_ring_paths(&bin[i], &res.parts),
                                &rect_ring_paths(&bin[j], &res.parts)
                            ),
                            "overlap between parts {} and {}",
                            bin[i].id,
                            bin[j].id
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn greedy_rotation_placements_do_not_overlap() {        let cfg = NestConfig {
            rotations: 4,
            greedy_rotation: true,
            population_size: 3,
            generations: 2,
            seed: Some(9),
            ..Default::default()
        };
        let rings = vec![
            rect(0.0, 0.0, 30.0, 30.0),
            rect(0.0, 0.0, 20.0, 40.0),
            rect(0.0, 0.0, 35.0, 25.0),
            rect(0.0, 0.0, 15.0, 15.0),
            rect(0.0, 0.0, 25.0, 25.0),
        ];
        let res = nest_rect(rings, 100.0, 100.0, &cfg);
        for bin in &res.bins {
            for i in 0..bin.len() {
                for j in (i + 1)..bin.len() {
                    let ri = rect_ring_paths(&bin[i], &res.parts);
                    let rj = rect_ring_paths(&bin[j], &res.parts);
                    assert!(
                        !rings_overlap(&ri, &rj),
                        "parts {} and {} overlap (placements {:?} / {:?})",
                        bin[i].id,
                        bin[j].id,
                        bin[i],
                        bin[j]
                    );
                }
            }
        }
    }
}
