//! Auto Nest GUI (eframe + egui) with an Arabic sidebar and a canvas with pan
//! and cursor-centred zoom.
//!
//! Note on Arabic text: egui shapes text with HarfBuzz but lays the resulting
//! words out in logical order from the left. To display Arabic the way it is
//! read (first word on the right) every Arabic string goes through
//! [`rtl_words`], which reverses the word order.

// No console window: this is a pure GUI application.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use eframe::{App, NativeOptions};
use egui::epaint::{PathShape, Shape, Stroke};
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Ui, Vec2};

use autonest_core::boolean::rings_to_shapes;
use autonest_core::geom::{bounds, point_in_ring, Point, Ring, Shape as NestShape};
use autonest_core::nest::{
    build_collision_bin, build_shape_parts, nest_shapes_with_progress, NestConfig, NestEvent,
    NestResult, PackingDirection, Placement,
};
use autonest_core::nfp::convex_decompose;
use autonest_core::run::{bbox_sheet, load_parts};
use autonest_core::units::Unit;

mod sidebar;
use sidebar::SidebarTab;
#[cfg(all(windows, target_arch = "x86_64"))]
mod updates;

const CANVAS_BG_DARK: Color32 = Color32::from_gray(22);
const CANVAS_BG_LIGHT: Color32 = Color32::from_gray(246);

/// Reverse the words of an Arabic string so it is displayed in reading order.
///
/// egui shapes each word correctly but lays them out left-to-right in logical
/// order, which puts the first Arabic word on the left. Reversing the word
/// order before layout restores the correct right-to-left appearance. Strings
/// without Arabic are returned unchanged.
fn rtl_words(s: &str) -> String {
    let has_arabic = s
        .chars()
        .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c) || ('\u{0750}'..='\u{077F}').contains(&c));
    if !has_arabic {
        return s.to_string();
    }
    s.split(' ').rev().collect::<Vec<_>>().join(" ")
}

/// Colours used by the canvas for the current theme.
struct Theme {
    canvas_bg: Color32,
    grid: Color32,
    outline: Color32,
    hole: Color32,
    hint: Color32,
}

impl Theme {
    fn of(dark: bool) -> Self {
        if dark {
            Self {
                canvas_bg: CANVAS_BG_DARK,
                grid: Color32::from_gray(36),
                outline: Color32::from_gray(190),
                hole: Color32::from_gray(110),
                hint: Color32::from_gray(140),
            }
        } else {
            Self {
                canvas_bg: CANVAS_BG_LIGHT,
                grid: Color32::from_gray(222),
                outline: Color32::from_gray(60),
                hole: Color32::from_gray(120),
                hint: Color32::from_gray(100),
            }
        }
    }
}

const PALETTE: &[&str] = &[
    "#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f", "#edc948", "#b07aa1", "#ff9da7",
    "#9c755f", "#bab0ac",
];

fn palette_color(index: usize) -> Color32 {
    let c = PALETTE[index % PALETTE.len()];
    let r: u8 = c[1..3].parse().unwrap_or(100);
    let g: u8 = c[3..5].parse().unwrap_or(120);
    let b: u8 = c[5..7].parse().unwrap_or(160);
    Color32::from_rgba_unmultiplied(r, g, b, 170)
}

enum NestMsg {
    /// Best layout found so far (sent at generation boundaries).
    Best(NestResult),
    /// Placement progress inside one evaluation.
    Placed { placed: usize, total: usize },
    /// Final result or error.
    Done(Result<NestResult, String>),
}

struct NestJob {
    receiver: Receiver<NestMsg>,
    copies: usize,
    workspace_changed: bool,
}

// ---------------------------------------------------------------------------
// Persisted settings
// ---------------------------------------------------------------------------

/// Settings that survive closing the application (stored as a small
/// key=value file in `%APPDATA%\Auto Nest\settings.txt`).
#[derive(Clone, Debug, PartialEq)]
struct SavedSettings {
    sheet_w: f64,
    sheet_h: f64,
    custom_sheet: bool,
    dark: bool,
    unit: Unit,
    spacing: f64,
    rotations: usize,
    population: usize,
    generations: usize,
    mutation_rate: f64,
    curve_tolerance: f64,
    use_holes: bool,
    merge_lines: bool,
    allow_flip: bool,
    preserve_grain: bool,
    packing: PackingDirection,
    copies: usize,
    rotation_angles: Vec<f64>,
}

impl Default for SavedSettings {
    fn default() -> Self {
        let cfg = NestConfig::default();
        Self {
            sheet_w: 1220.0,
            sheet_h: 2440.0,
            custom_sheet: false,
            dark: true,
            unit: Unit::Mm,
            spacing: cfg.spacing,
            rotations: cfg.rotations,
            population: cfg.population_size,
            generations: cfg.generations,
            mutation_rate: cfg.mutation_rate,
            curve_tolerance: cfg.curve_tolerance,
            use_holes: cfg.use_holes,
            merge_lines: cfg.merge_lines,
            allow_flip: cfg.allow_flip,
            preserve_grain: cfg.preserve_grain,
            packing: cfg.packing,
            copies: 1,
            rotation_angles: Vec::new(),
        }
    }
}

const APP_NAME: &str = "Auto Nest";

fn settings_path() -> Option<PathBuf> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join(APP_NAME).join("settings.txt"));
    }
    std::env::current_dir()
        .ok()
        .map(|d| d.join("auto-nest-settings.txt"))
}

impl SavedSettings {
    fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_text(&text)
    }

    fn from_text(text: &str) -> Self {
        let mut s = Self::default();
        let mut packing = None;
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            let num = |s: &mut f64| {
                if let Ok(x) = v.parse() {
                    *s = x;
                }
            };
            match k {
                "sheet_w" => {
                    if let Ok(x) = v.parse() {
                        s.sheet_w = x;
                    }
                }
                "sheet_h" => {
                    if let Ok(x) = v.parse() {
                        s.sheet_h = x;
                    }
                }
                "custom_sheet" => s.custom_sheet = v == "1",
                "dark" => s.dark = v == "1",
                "unit" => s.unit = if v == "cm" { Unit::Cm } else { Unit::Mm },
                "spacing" => num(&mut s.spacing),
                "rotations" => {
                    if let Ok(x) = v.parse() {
                        s.rotations = x;
                    }
                }
                "population" => {
                    if let Ok(x) = v.parse() {
                        s.population = x;
                    }
                }
                "generations" => {
                    if let Ok(x) = v.parse() {
                        s.generations = x;
                    }
                }
                "mutation_rate" => num(&mut s.mutation_rate),
                "curve_tolerance" => num(&mut s.curve_tolerance),
                "use_holes" => s.use_holes = v == "1",
                "merge_lines" => s.merge_lines = v == "1",
                "allow_flip" => s.allow_flip = v == "1",
                "preserve_grain" => s.preserve_grain = v == "1",
                "packing_direction" => {
                    packing = match v {
                        "horizontal" => Some(PackingDirection::Horizontal),
                        "vertical" => Some(PackingDirection::Vertical),
                        "free" => Some(PackingDirection::Free),
                        _ => packing,
                    };
                }
                "packing_vertical" => {
                    s.packing = if v == "1" {
                        PackingDirection::Vertical
                    } else {
                        PackingDirection::Horizontal
                    };
                }
                "copies" => {
                    if let Ok(x) = v.parse() {
                        s.copies = x;
                    }
                }
                "rotation_angles" => {
                    s.rotation_angles = v
                        .split(',')
                        .filter_map(|x| x.trim().parse::<f64>().ok())
                        .collect();
                }
                _ => {}
            }
        }
        s.packing = packing.unwrap_or(s.packing);
        s
    }

    fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.to_text());
    }

    fn to_text(&self) -> String {
        let packing = match self.packing {
            PackingDirection::Horizontal => "horizontal",
            PackingDirection::Vertical => "vertical",
            PackingDirection::Free => "free",
        };
        format!(
            "sheet_w={}\nsheet_h={}\ncustom_sheet={}\ndark={}\nunit={}\n\
             spacing={}\nrotations={}\npopulation={}\ngenerations={}\n\
             mutation_rate={}\ncurve_tolerance={}\nuse_holes={}\nmerge_lines={}\n\
             allow_flip={}\npreserve_grain={}\npacking_direction={}\ncopies={}\nrotation_angles={}\n",
            self.sheet_w,
            self.sheet_h,
            self.custom_sheet as u8,
            self.dark as u8,
            self.unit.suffix(),
            self.spacing,
            self.rotations,
            self.population,
            self.generations,
            self.mutation_rate,
            self.curve_tolerance,
            self.use_holes as u8,
            self.merge_lines as u8,
            self.allow_flip as u8,
            self.preserve_grain as u8,
            packing,
            self.copies,
            self.rotation_angles
                .iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    }
}

// ---------------------------------------------------------------------------
// Prepared drawing geometry
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct DrawItem {
    /// Convex pieces of the solid regions (filled).
    fills: Vec<Ring>,
    /// Outer outlines.
    outlines: Vec<Ring>,
    /// Hole outlines.
    holes: Vec<Ring>,
    color: Color32,
    /// Part this item belongs to (for selection).
    part_id: Option<usize>,
}

fn shape_rings(s: &NestShape) -> Vec<(Ring, bool)> {
    let mut rings = vec![(s.outer.clone(), false)];
    for h in &s.holes {
        rings.push((h.clone(), true));
    }
    rings
}

fn build_item(
    rings: &[(Ring, bool)],
    color: Color32,
    ts: &dyn Fn(Point) -> Point,
) -> DrawItem {
    let mut item = DrawItem {
        color,
        ..Default::default()
    };
    for (ring, is_hole) in rings {
        let t: Ring = ring.iter().map(|&p| ts(p)).collect();
        if *is_hole {
            item.holes.push(t);
        } else {
            for piece in convex_decompose(ring) {
                item.fills.push(piece.iter().map(|&p| ts(p)).collect());
            }
            item.outlines.push(t);
        }
    }
    item
}

fn item_bounds(items: &[DrawItem]) -> Option<autonest_core::geom::Rect> {
    let mut b: Option<autonest_core::geom::Rect> = None;
    for it in items {
        for r in it
            .fills
            .iter()
            .chain(it.outlines.iter())
            .chain(it.holes.iter())
        {
            let rb = bounds(r);
            b = Some(match b {
                None => rb,
                Some(o) => o.union(&rb),
            });
        }
    }
    b
}

fn build_result_items(result: &NestResult) -> Vec<DrawItem> {
    let sb = bounds(&result.sheet.outer);
    let w = sb.width.max(1.0);
    let h = sb.height.max(1.0);
    let gap = (w.max(h) * 0.1).max(10.0);
    let n = result.bins.len().max(1);
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
    let rows = n.div_ceil(cols);

    let mut items: Vec<DrawItem> = Vec::new();
    for (bi, bin) in result.bins.iter().enumerate() {
        let off = Point::new(
            (bi % cols) as f64 * (w + gap),
            (bi / cols) as f64 * (h + gap),
        );
        // Sheet outline (outer + holes).
        let mut sheet_item = DrawItem {
            color: Color32::from_gray(200),
            ..Default::default()
        };
        sheet_item.outlines.push(
            result
                .sheet
                .outer
                .iter()
                .map(|&p| p + off)
                .collect::<Ring>(),
        );
        for hole in &result.sheet.holes {
            sheet_item
                .holes
                .push(hole.iter().map(|&p| p + off).collect::<Ring>());
        }
        items.push(sheet_item);

        for p in bin {
            let color = palette_color(p.id);
            let rings = result.placed_display_rings_flagged(p);
            let mut item = build_item(&rings, color, &|q: Point| q + off);
            item.part_id = Some(p.id);
            items.push(item);
        }
    }

    // Unplaced parts in a red strip below the sheets.
    let placed: Vec<usize> = result
        .bins
        .iter()
        .flat_map(|b| b.iter().map(|p| p.id))
        .collect();
    let mut strip_x = 0.0;
    let strip_y = rows as f64 * (h + gap);
    for part in &result.parts {
        if placed.contains(&part.id) {
            continue;
        }
        let pb = bounds(&part.outer);
        let off = Point::new(strip_x - pb.x, strip_y - pb.y);
        let mut item = build_item(
            &part.display_rings,
            Color32::LIGHT_RED,
            &|q: Point| q + off,
        );
        item.part_id = Some(part.id);
        items.push(item);
        strip_x += pb.width + gap * 0.25;
    }
    items
}

// ---------------------------------------------------------------------------
// Application state
// ---------------------------------------------------------------------------

struct GuiState {
    sidebar_tab: SidebarTab,
    inputs: Vec<PathBuf>,
    input_shapes: Vec<NestShape>,
    preview: Vec<DrawItem>,

    config: NestConfig,
    custom_sheet: bool,
    sheet_w: f64,
    sheet_h: f64,
    /// Editable text of a file path to add to the workspace.
    input_path: String,
    copies: usize,

    /// Dimensions of the single loaded file (only shown with one file).
    single_size: Option<(f64, f64)>,

    result: Option<NestResult>,
    result_copies: usize,
    result_items: Vec<DrawItem>,
    error: Option<String>,
    job: Option<NestJob>,
    /// Placement progress of the running job: (placed, total).
    progress: Option<(usize, usize)>,
    /// Time the running job started (for the ETA).
    job_started: Option<std::time::Instant>,
    /// Currently selected part id.
    selected: Option<usize>,
    /// Dark or light theme.
    dark: bool,
    /// Unit used for entered and displayed lengths.
    unit: Unit,
    /// Selected rotation step in degrees (45/90/180/360).
    rotation_step: f64,
    /// Text of the custom rotation angles field.
    angles_text: String,
    /// Whether the "About" window is shown.
    show_about: bool,
    #[cfg(all(windows, target_arch = "x86_64"))]
    updates: updates::Updates,

    // Canvas view: screen = rect.min + offset + (world - world_min) * scale.
    view_scale: Option<f32>,
    view_offset: Vec2,
    fit_pending: bool,
    /// One-shot: zoom the canvas on the selected part.
    zoom_selection: bool,
    /// Last settings written to disk (used to detect changes).
    last_saved: SavedSettings,
    /// True while restoring the saved session (disables saving).
    restoring: bool,
    /// Start nesting automatically on the first frame (used for testing).
    auto_nest: bool,
}

impl Default for GuiState {
    fn default() -> Self {
        Self {
            sidebar_tab: SidebarTab::Pieces,
            inputs: Vec::new(),
            input_shapes: Vec::new(),
            preview: Vec::new(),
            config: NestConfig {
                strict_direction: true,
                ..NestConfig::default()
            },
            custom_sheet: false,
            sheet_w: 1220.0,
            sheet_h: 2440.0,
            input_path: String::new(),
            copies: 1,
            single_size: None,
            result: None,
            result_copies: 1,
            result_items: Vec::new(),
            error: None,
            job: None,
            progress: None,
            job_started: None,
            selected: None,
            dark: true,
            unit: Unit::Mm,
            rotation_step: 90.0,
            angles_text: String::new(),
            show_about: false,
            #[cfg(all(windows, target_arch = "x86_64"))]
            updates: updates::Updates::default(),
            view_scale: None,
            view_offset: Vec2::ZERO,
            fit_pending: true,
            zoom_selection: false,
            last_saved: SavedSettings::default(),
            restoring: false,
            auto_nest: false,
        }
    }
}

impl App for GuiState {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        self.updates.poll();

        if self.auto_nest {
            self.auto_nest = false;
            self.start_nest();
        }
        // Accept SVG/DXF files dropped onto the window.
        let dropped: Option<PathBuf> = ui.ctx().input(|i| {
            i.raw.dropped_files.iter().find_map(|f| {
                let p = f.path();
                let s = p.to_string_lossy().to_lowercase();
                if s.ends_with(".svg") || s.ends_with(".dxf") {
                    Some(p.to_path_buf())
                } else {
                    None
                }
            })
        });
        if let Some(p) = dropped {
            self.add_files(vec![p]);
        }
        self.poll_job();
        if self.job.is_some() {
            ui.ctx().request_repaint();
        }
        // Keyboard shortcuts (only when no text field has focus).
        if !self.show_about && ui.ctx().memory(|m| m.focused().is_none()) {
            let (fit, start, escape) = ui.ctx().input(|i| {
                (
                    i.key_pressed(egui::Key::F),
                    i.key_pressed(egui::Key::N),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if fit {
                self.fit_pending = true;
            }
            if start && self.job.is_none() && !self.inputs.is_empty() {
                self.start_nest();
            }
            if escape {
                self.selected = None;
            }
        }
        let visuals = themed_visuals(self.dark);
        ui.ctx().set_visuals(visuals);
        // Non-floating scroll bars allocate their own space instead of
        // covering the panel content.
        ui.style_mut().spacing.scroll.floating = false;

        self.show_sidebar(ui);

        egui::CentralPanel::default().show(ui, |ui| {
            self.draw_canvas(ui);
        });

        if self.show_about {
            self.show_about_dialog(ui.ctx());
        }

        // Persist every option change (deferred while the user is still
        // dragging a slider or typing).
        let cur = self.current_settings();
        if cur != self.last_saved && !ui.ctx().input(|i| i.pointer.any_down()) {
            cur.save();
            self.last_saved = cur;
        }
    }
}

/// Visuals for the dark/light theme with rounded widget corners.
fn themed_visuals(dark: bool) -> egui::Visuals {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let radius = egui::CornerRadius::from(5u8);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    // A clearly visible hover effect on buttons and icons.
    if dark {
        v.widgets.inactive.weak_bg_fill = Color32::from_gray(48);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_gray(72));
        v.widgets.hovered.bg_fill = Color32::from_gray(82);
        v.widgets.hovered.weak_bg_fill = Color32::from_gray(82);
        v.widgets.active.bg_fill = Color32::from_gray(104);
        v.widgets.active.weak_bg_fill = Color32::from_gray(104);
    } else {
        v.widgets.inactive.weak_bg_fill = Color32::from_gray(228);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_gray(190));
        v.widgets.hovered.bg_fill = Color32::from_gray(214);
        v.widgets.hovered.weak_bg_fill = Color32::from_gray(214);
        v.widgets.active.bg_fill = Color32::from_gray(198);
        v.widgets.active.weak_bg_fill = Color32::from_gray(198);
    }
    v
}

impl GuiState {
    /// State restored from disk (sheet, theme, unit and all nesting
    /// options), with optional input files.
    fn new(files: Vec<PathBuf>) -> Self {
        let saved = SavedSettings::load();
        let mut config = NestConfig::default();
        config.spacing = saved.spacing;
        config.rotations = saved.rotations.max(1);
        config.population_size = saved.population.max(1);
        config.generations = saved.generations;
        config.mutation_rate = saved.mutation_rate;
        config.curve_tolerance = saved.curve_tolerance;
        config.use_holes = saved.use_holes;
        config.merge_lines = saved.merge_lines;
        config.allow_flip = saved.allow_flip;
        config.preserve_grain = saved.preserve_grain;
        config.packing = saved.packing;
        config.strict_direction = saved.packing != PackingDirection::Free;
        config.rotation_angles = saved.rotation_angles.clone();
        let angles_text = saved
            .rotation_angles
            .iter()
            .map(|a| a.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut state = Self {
            config,
            angles_text,
            custom_sheet: saved.custom_sheet,
            sheet_w: saved.sheet_w,
            sheet_h: saved.sheet_h,
            dark: saved.dark,
            unit: saved.unit,
            copies: saved.copies.max(1),
            rotation_step: 360.0 / saved.rotations.max(1) as f64,
            last_saved: saved,
            ..Default::default()
        };
        state.restoring = true;
        if files.is_empty() {
            state.load_session();
        } else {
            state.add_files(files);
        }
        state.restoring = false;
        state.save_session();
        state
    }

    fn current_settings(&self) -> SavedSettings {
        SavedSettings {
            sheet_w: self.sheet_w,
            sheet_h: self.sheet_h,
            custom_sheet: self.custom_sheet,
            dark: self.dark,
            unit: self.unit,
            spacing: self.config.spacing,
            rotations: self.config.rotations,
            population: self.config.population_size,
            generations: self.config.generations,
            mutation_rate: self.config.mutation_rate,
            curve_tolerance: self.config.curve_tolerance,
            use_holes: self.config.use_holes,
            merge_lines: self.config.merge_lines,
            allow_flip: self.config.allow_flip,
            preserve_grain: self.config.preserve_grain,
            packing: self.config.packing,
            copies: self.copies,
            rotation_angles: self.config.rotation_angles.clone(),
        }
    }

    fn save_settings(&mut self) {
        let s = self.current_settings();
        s.save();
        self.last_saved = s;
    }

    fn session_path() -> Option<PathBuf> {
        settings_path().map(|p| p.with_file_name("session.txt"))
    }

    fn ring_to_text(r: &Ring) -> String {
        r.iter()
            .map(|p| format!("{},{}", p.x, p.y))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn ring_from_text(s: &str) -> Ring {
        s.split_whitespace()
            .filter_map(|t| {
                let (x, y) = t.split_once(',')?;
                Some(Point::new(x.parse().ok()?, y.parse().ok()?))
            })
            .collect()
    }

    /// Save the workspace (shapes, files and the last layout) so the app
    /// reopens where the user left it.
    fn save_session(&self) {
        if self.restoring {
            return;
        }
        let Some(path) = Self::session_path() else {
            return;
        };
        let Some(dir) = path.parent() else {
            return;
        };
        if let Err(e) = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(self.session_text().as_bytes())?;
            file.persist(&path).map_err(|e| e.error)?;
            Ok(())
        })() {
            self.log_error(&format!("Could not save workspace: {e}"));
        }
    }

    fn session_text(&self) -> String {
        let mut out = String::new();
        for f in &self.inputs {
            out.push_str(&format!("file={}\n", f.display()));
        }
        for s in &self.input_shapes {
            let rings: Vec<String> = std::iter::once(&s.outer)
                .chain(s.holes.iter())
                .map(Self::ring_to_text)
                .collect();
            out.push_str(&format!("shape={}\n", rings.join("|")));
        }
        if let Some(res) = &self.result {
            let cfg = &res.config;
            out.push_str(&format!(
                "layout_copies={}\nlayout_spacing={}\nlayout_kerf={}\nlayout_curve_tolerance={}\nlayout_simplify_tolerance={}\nlayout_merge_lines={}\n",
                self.result_copies, cfg.spacing, cfg.kerf, cfg.curve_tolerance,
                cfg.simplify_tolerance, cfg.merge_lines,
            ));
            out.push_str(&format!("sheet={}\n", Self::ring_to_text(&res.sheet.outer)));
            for h in &res.sheet.holes {
                out.push_str(&format!("sheethole={}\n", Self::ring_to_text(h)));
            }
            for bin in &res.bins {
                let ps: Vec<String> = bin
                    .iter()
                    .map(|p| {
                        format!(
                            "{},{},{},{},{}",
                            p.id, p.x, p.y, p.rotation, p.flipped as u8
                        )
                    })
                    .collect();
                out.push_str(&format!("bin={}\n", ps.join(";")));
            }
            out.push_str(&format!(
                "unplaced={}\n",
                res.unplaced
                    .iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
            out.push_str(&format!("fitness={}\n", res.fitness));
        }
        out
    }

    /// Restore the saved workspace and layout.
    fn load_session(&mut self) {
        let Some(path) = Self::session_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        self.restore_session(&text);
    }

    fn restore_session(&mut self, text: &str) {
        let mut files: Vec<PathBuf> = Vec::new();
        let mut shapes: Vec<NestShape> = Vec::new();
        let mut sheet: Option<NestShape> = None;
        let mut bins: Vec<Vec<Placement>> = Vec::new();
        let mut unplaced: Vec<usize> = Vec::new();
        let mut fitness = 0.0f64;
        let mut layout_config = self.config.clone();
        let mut layout_copies = None;
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k {
                "file" => files.push(PathBuf::from(v)),
                "shape" => {
                    let rings: Vec<Ring> = v.split('|').map(Self::ring_from_text).collect();
                    if !rings.is_empty() {
                        shapes.push(NestShape::with_holes(
                            rings[0].clone(),
                            rings[1..].to_vec(),
                        ));
                    }
                }
                "sheet" => sheet = Some(NestShape::new(Self::ring_from_text(v))),
                "sheethole" => {
                    if let Some(s) = &mut sheet {
                        s.holes.push(Self::ring_from_text(v));
                    }
                }
                "bin" => {
                    let mut bin = Vec::new();
                    for t in v.split(';').filter(|t| !t.is_empty()) {
                        let f: Vec<&str> = t.split(',').collect();
                        if f.len() >= 5 {
                            if let (Ok(id), Ok(x), Ok(y), Ok(rot)) = (
                                f[0].parse(),
                                f[1].parse(),
                                f[2].parse(),
                                f[3].parse::<f64>(),
                            ) {
                                bin.push(Placement {
                                    id,
                                    x,
                                    y,
                                    rotation: rot,
                                    flipped: f[4] == "1",
                                });
                            }
                        }
                    }
                    bins.push(bin);
                }
                "unplaced" => {
                    unplaced = v.split(',').filter_map(|x| x.parse().ok()).collect()
                }
                "fitness" => fitness = v.parse().unwrap_or(0.0),
                "layout_copies" => layout_copies = v.parse::<usize>().ok().filter(|&n| n > 0),
                "layout_spacing" => layout_config.spacing = v.parse().unwrap_or(layout_config.spacing),
                "layout_kerf" => layout_config.kerf = v.parse().unwrap_or(layout_config.kerf),
                "layout_curve_tolerance" => {
                    layout_config.curve_tolerance = v.parse().unwrap_or(layout_config.curve_tolerance)
                }
                "layout_simplify_tolerance" => {
                    layout_config.simplify_tolerance = v.parse().unwrap_or(layout_config.simplify_tolerance)
                }
                "layout_merge_lines" => {
                    layout_config.merge_lines = v.parse().unwrap_or(layout_config.merge_lines)
                }
                _ => {}
            }
        }
        if shapes.is_empty() {
            return;
        }
        self.inputs = files;
        self.input_shapes = shapes;
        self.rebuild_preview();
        if let Some(sheet) = sheet.filter(|sheet| sheet.outer.len() >= 3) {
            let base_parts = build_shape_parts(&self.input_shapes, 1, &layout_config);
            let part_count = bins.iter().map(Vec::len).sum::<usize>() + unplaced.len();
            // Older sessions saved every placement id but omitted the run's copy count.
            let copies = layout_copies
                .unwrap_or_else(|| part_count.checked_div(base_parts.len()).unwrap_or(0));
            let mut seen = vec![false; part_count];
            let valid = copies > 0
                && part_count > 0
                && base_parts.len().checked_mul(copies) == Some(part_count)
                && bins.iter().flatten().all(|p| {
                    p.x.is_finite() && p.y.is_finite() && p.rotation.is_finite()
                })
                && bins.iter().flatten().map(|p| p.id).chain(unplaced.iter().copied()).all(|id| {
                    seen.get_mut(id).is_some_and(|slot| !std::mem::replace(slot, true))
                });
            if valid {
                let parts = if copies == 1 {
                    base_parts
                } else {
                    build_shape_parts(&self.input_shapes, copies, &layout_config)
                };
                let bin_collision = build_collision_bin(&sheet, &layout_config);
                let result = NestResult {
                    bins,
                    unplaced,
                    fitness,
                    sheet,
                    bin_collision,
                    parts,
                    evaluations: 0,
                    generations: 0,
                    config: layout_config,
                };
                self.result_items = build_result_items(&result);
                self.result = Some(result);
                self.result_copies = copies;
            }
        }
        self.selected = None;
        self.fit_pending = true;
    }

    fn poll_job(&mut self) {
        let Some(job) = &self.job else { return };
        let copies = job.copies;
        let workspace_changed = job.workspace_changed;
        match job.receiver.try_recv() {
            Ok(NestMsg::Best(result)) if !workspace_changed => {
                self.result_items = build_result_items(&result);
                self.result = Some(result);
                self.result_copies = copies;
            }
            Ok(NestMsg::Placed { placed, total }) if !workspace_changed => {
                self.progress = Some((placed, total));
            }
            Ok(NestMsg::Done(Ok(result))) => {
                self.job = None;
                self.error = None;
                self.progress = None;
                self.job_started = None;
                if !workspace_changed {
                    self.result_items = build_result_items(&result);
                    self.result = Some(result);
                    self.result_copies = copies;
                    self.fit_pending = true;
                    self.save_session();
                }
            }
            Ok(NestMsg::Done(Err(e))) => {
                self.job = None;
                self.progress = None;
                self.job_started = None;
                if !workspace_changed {
                    self.log_error(&e);
                    self.error = Some(e);
                }
            }
            Ok(_) | Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                self.progress = None;
                self.job_started = None;
            }
        }
    }

    /// Append an error to `%APPDATA%\Auto Nest\error.log` (the console is
    /// hidden in the GUI build).
    fn log_error(&self, msg: &str) {
        if let Some(dir) = settings_path().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("error.log");
            let line = format!("{msg}\n");
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
    }

    /// Add files to the workspace (loading their shapes) and refresh.
    fn add_files(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            match load_parts(&p) {
                Ok((rings, _)) => {
                    self.input_shapes.extend(rings_to_shapes(&rings));
                    self.inputs.push(p);
                }
                Err(e) => self.error = Some(e),
            }
        }
        self.rebuild_preview();
    }

    /// Rebuild the preview and the workspace bar from `input_shapes`.
    fn rebuild_preview(&mut self) {
        self.preview = self
            .input_shapes
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut item = build_item(&shape_rings(s), palette_color(i), &|p| p);
                item.part_id = Some(i);
                item
            })
            .collect();
        self.single_size = if self.inputs.len() == 1 {
            let mut bb: Option<autonest_core::geom::Rect> = None;
            for s in &self.input_shapes {
                for r in std::iter::once(&s.outer).chain(s.holes.iter()) {
                    let rb = bounds(r);
                    bb = Some(match bb {
                        None => rb,
                        Some(o) => o.union(&rb),
                    });
                }
            }
            bb.map(|r| (r.width, r.height))
        } else {
            None
        };
        self.result = None;
        self.result_items.clear();
        if let Some(job) = &mut self.job {
            job.workspace_changed = true;
            self.progress = None;
        }
        self.fit_pending = true;
        self.save_session();
    }

    /// Rotate one workspace shape by 90° around its centre.
    fn rotate_shape_90(s: &NestShape) -> NestShape {
        let b = bounds(&s.outer);
        let c = Point::new(b.x + b.width * 0.5, b.y + b.height * 0.5);
        let rot = |r: &Ring| -> Ring {
            r.iter()
                .map(|p| {
                    let q = *p - c;
                    Point::new(c.x - q.y, c.y + q.x)
                })
                .collect()
        };
        NestShape::with_holes(rot(&s.outer), s.holes.iter().map(rot).collect())
    }

    /// Mirror one workspace shape horizontally around its centre.
    fn flip_shape_x(s: &NestShape) -> NestShape {
        let b = bounds(&s.outer);
        let cx = b.x + b.width * 0.5;
        let m = |r: &Ring| -> Ring {
            r.iter()
                .map(|p| Point::new(2.0 * cx - p.x, p.y))
                .collect()
        };
        NestShape::with_holes(m(&s.outer), s.holes.iter().map(m).collect())
    }

    /// Find the closest position where the copy's bounds clear every workspace shape.
    fn nearby_copy(shapes: &[NestShape], id: usize, min_spacing: f64) -> NestShape {
        let source = &shapes[id];
        let original = source.bounds();
        let gap = (original.width.min(original.height) * 0.06).clamp(1.0, 12.0).max(min_spacing);
        let occupied: Vec<_> = shapes.iter().map(|shape| shape.bounds().expand(gap)).collect();
        let mut best = Point::new(f64::INFINITY, 0.0);
        let mut rows = vec![original.y];
        for rect in &occupied {
            rows.extend([rect.min_y() - original.height, rect.max_y()]);
        }
        rows.sort_unstable_by(|a, b| {
            (a - original.y).abs().total_cmp(&(b - original.y).abs()).then_with(|| b.total_cmp(a))
        });
        rows.dedup();

        let mut blocked = Vec::new();
        for y in rows {
            let dy = y - original.y;
            if dy * dy >= best.norm2() {
                break;
            }
            // Between adjacent obstacle edges the horizontal constraints are constant.
            blocked.clear();
            blocked.extend(occupied.iter()
                .filter(|rect| rect.min_y() - original.height < y && y < rect.max_y())
                .map(|rect| (rect.min_x() - original.width, rect.max_x())));
            blocked.sort_unstable_by(|(a, _), (b, _)| a.total_cmp(b));

            let mut right = original.x;
            for &(start, end) in &blocked {
                if start < right && right < end {
                    right = end;
                }
            }
            let mut left = original.x;
            for &(start, end) in blocked.iter().rev() {
                if start < left && left < end {
                    left = start;
                }
            }
            let right = right - original.x;
            let left = left - original.x;
            let candidate = Point::new(if right <= -left { right } else { left }, dy);
            if candidate.norm2() < best.norm2() {
                best = candidate;
            }
        }
        source.translate(best)
    }

    // -----------------------------------------------------------------------
    // Canvas
    // -----------------------------------------------------------------------

    fn fit(&mut self, rect: Rect, wb: &autonest_core::geom::Rect) {
        let w = wb.width.max(1e-6);
        let h = wb.height.max(1e-6);
        let s = ((rect.width() * 0.92) as f64 / w)
            .min((rect.height() * 0.92) as f64 / h) as f32;
        let s = s.max(1e-6);
        self.view_scale = Some(s);
        let used = Vec2::new(w as f32 * s, h as f32 * s);
        self.view_offset = Vec2::new(
            (rect.width() - used.x) * 0.5,
            (rect.height() - used.y) * 0.5,
        );
        self.fit_pending = false;
    }

    fn draw_canvas(&mut self, ui: &mut Ui) {
        let rect = ui.available_rect_before_wrap();
        if rect.width() < 4.0 || rect.height() < 4.0 {
            return;
        }
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        if resp.dragged() {
            self.view_offset += resp.drag_delta();
        }
        if resp.hovered() {
            let scroll = ui.ctx().input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 1e-3 {
                let cursor = resp.hover_pos().unwrap_or(rect.center());
                let old = self.view_scale.unwrap_or(1.0);
                let factor = (scroll * 0.0015).exp().clamp(0.5, 2.0);
                let (new, offset) = zoom_at(old, self.view_offset, cursor - rect.min, factor);
                self.view_offset = offset;
                self.view_scale = Some(new);
            }
        }

        let use_result = self.result.is_some();
        let empty = if use_result {
            self.result_items.is_empty()
        } else {
            self.preview.is_empty()
        };
        let theme = Theme::of(self.dark);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, theme.canvas_bg);
        if empty {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                rtl_words("اسحب الملف وأفلته هنا أو اضغط استيراد ملف"),
                egui::FontId::proportional(16.0),
                theme.hint,
            );
            return;
        }
        let wb = if use_result {
            item_bounds(&self.result_items)
        } else {
            item_bounds(&self.preview)
        };
        let Some(wb) = wb else { return };
        let zoom_bbox = if self.zoom_selection {
            self.zoom_selection = false;
            self.selected.and_then(|sel| {
                let sel_items: Vec<DrawItem> = if use_result {
                    &self.result_items
                } else {
                    &self.preview
                }
                .iter()
                .filter(|it| it.part_id == Some(sel))
                .cloned()
                .collect();
                item_bounds(&sel_items)
            })
        } else {
            None
        };
        if let Some(zb) = zoom_bbox {
            self.fit(rect, &zb);
        } else if self.fit_pending || self.view_scale.is_none() {
            self.fit(rect, &wb);
        }
        let scale = self.view_scale.unwrap_or(1.0);
        let origin =
            rect.min + self.view_offset - Vec2::new(wb.x as f32 * scale, wb.y as f32 * scale);

        draw_grid(&painter, rect, scale, origin, theme.grid);

        let items = if use_result {
            &self.result_items
        } else {
            &self.preview
        };

        // Click selects the topmost part under the cursor (drag pans).
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let world = Point::new(
                    ((pos.x - origin.x) / scale) as f64,
                    ((pos.y - origin.y) / scale) as f64,
                );
                self.selected = pick_part(items, world);
            }
        }

        for it in items {
            let selected = it.part_id.is_some() && it.part_id == self.selected;
            let fill_color = if selected {
                Color32::from_rgb(255, 214, 64)
            } else {
                it.color
            };
            let line_color = if selected {
                Color32::from_rgb(255, 230, 120)
            } else {
                theme.outline
            };
            let width = if selected { 2.5 } else { 1.0 };
            for f in &it.fills {
                paint_ring(&painter, f, scale, origin, fill_color, true, 0.0);
            }
            for o in &it.outlines {
                paint_ring(&painter, o, scale, origin, line_color, false, width);
            }
            for h in &it.holes {
                paint_ring(&painter, h, scale, origin, theme.hole, false, 1.0);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Actions
    // -----------------------------------------------------------------------

    fn start_nest(&mut self) {
        self.start_nest_with(false);
    }

    /// One quick pass (small population, no generations) for big jobs.
    fn start_nest_fast(&mut self) {
        self.start_nest_with(true);
    }

    fn start_nest_with(&mut self, fast: bool) {
        if self.input_shapes.is_empty() {
            return;
        }
        self.sidebar_tab = SidebarTab::Results;
        let shapes = self.input_shapes.clone();
        let mut config = self.config.clone();
        if fast {
            // One single pass: no GA generations, no polish, no local search,
            // no merged-line scoring (the expensive part).
            config.population_size = 1;
            config.generations = 0;
            config.polish = false;
            config.local_search = false;
            config.merge_lines = false;
            config.parallel = false;
            config.greedy_rotation = false;
        }
        let size = if self.custom_sheet {
            Some((self.sheet_w, self.sheet_h))
        } else {
            None
        };
        let copies = self.copies.max(1);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let sheet = match size {
                Some((w, h)) => NestShape::new(vec![
                    Point::new(0.0, 0.0),
                    Point::new(w, 0.0),
                    Point::new(w, h),
                    Point::new(0.0, h),
                ]),
                None => {
                    let outlines: Vec<_> = shapes.iter().map(|shape| shape.outer.clone()).collect();
                    let Some(sheet) = bbox_sheet(&outlines) else {
                        let _ = tx.send(NestMsg::Done(Err("لا توجد قطع للترتيب".to_string())));
                        return;
                    };
                    sheet
                }
            };
            let tx_progress = tx.clone();
            let out = nest_shapes_with_progress(&shapes, sheet, &config, copies, |ev| {
                let msg = match ev {
                    NestEvent::Best(r) => NestMsg::Best(r.clone()),
                    NestEvent::Placed { placed, total } => {
                        NestMsg::Placed { placed, total }
                    }
                };
                let _ = tx_progress.send(msg);
            });
            let _ = tx.send(NestMsg::Done(Ok(out)));
        });
        self.job = Some(NestJob {
            receiver: rx,
            copies,
            workspace_changed: false,
        });
        self.job_started = Some(std::time::Instant::now());
        self.progress = None;
        self.error = None;
    }

    fn export_svg(&mut self) {
        let Some(result) = &self.result else { return };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SVG", &["svg"])
            .set_file_name("nested.svg")
            .save_file()
        {
            if let Err(e) = std::fs::write(&path, result.to_svg()) {
                self.error = Some(format!("failed to write {}: {e}", path.display()));
            }
        }
    }

    fn export_dxf(&mut self) {
        let Some(result) = &self.result else { return };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("DXF", &["dxf"])
            .set_file_name("nested.dxf")
            .save_file()
        {
            match result.to_dxf() {
                Ok(text) => {
                    if let Err(e) = std::fs::write(&path, text) {
                        self.error = Some(format!("failed to write {}: {e}", path.display()));
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    fn export_plt(&mut self) {
        let Some(result) = &self.result else { return };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PLT (HPGL)", &["plt"])
            .set_file_name("nested.plt")
            .save_file()
        {
            if let Err(e) = std::fs::write(&path, result.to_plt()) {
                self.error = Some(format!("failed to write {}: {e}", path.display()));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Painting helpers
// ---------------------------------------------------------------------------

/// Topmost part under `world` (later items are drawn on top).
fn pick_part(items: &[DrawItem], world: Point) -> Option<usize> {
    for it in items.iter().rev() {
        if it.part_id.is_none() {
            continue;
        }
        let inside = it.outlines.iter().any(|r| point_in_ring(world, r))
            && !it.holes.iter().any(|r| point_in_ring(world, r));
        if inside {
            return it.part_id;
        }
    }
    None
}

/// Zoom by `factor` keeping the world point under `cursor` (canvas
/// coordinates) fixed. Returns the new scale and view offset.
fn zoom_at(scale: f32, offset: Vec2, cursor: Vec2, factor: f32) -> (f32, Vec2) {
    let new_scale = (scale * factor).clamp(0.01, 500.0);
    let k = new_scale / scale;
    (new_scale, cursor - (cursor - offset) * k)
}

fn paint_ring(
    painter: &egui::Painter,
    ring: &Ring,
    scale: f32,
    origin: Pos2,
    color: Color32,
    fill: bool,
    width: f32,
) {
    if ring.len() < 3 {
        return;
    }
    let pts: Vec<Pos2> = ring
        .iter()
        .map(|p| Pos2::new(origin.x + p.x as f32 * scale, origin.y + p.y as f32 * scale))
        .collect();
    if fill {
        painter.add(Shape::Path(PathShape::convex_polygon(
            pts,
            color,
            Stroke::new(0.0, Color32::TRANSPARENT),
        )));
    } else {
        painter.add(Shape::Path(PathShape::closed_line(
            pts,
            Stroke::new(width, color),
        )));
    }
}

fn draw_grid(painter: &egui::Painter, rect: Rect, scale: f32, origin: Pos2, color: Color32) {
    let target = 50.0 / scale as f64; // world units for ~50 px
    let pow = 10f64.powf(target.max(1e-9).log10().floor());
    let mut step = pow * 10.0;
    for m in [1.0, 2.0, 5.0, 10.0] {
        if pow * m >= target {
            step = pow * m;
            break;
        }
    }
    if !step.is_finite() || step <= 0.0 {
        return;
    }
    let wx0 = (rect.min.x - origin.x) as f64 / scale as f64;
    let wx1 = (rect.max.x - origin.x) as f64 / scale as f64;
    let wy0 = (rect.min.y - origin.y) as f64 / scale as f64;
    let wy1 = (rect.max.y - origin.y) as f64 / scale as f64;
    let stroke = Stroke::new(1.0, color);
    let mut x = (wx0 / step).floor() * step;
    let mut guard = 0;
    while x <= wx1 && guard < 4000 {
        let sx = origin.x + (x as f32) * scale;
        painter.line_segment(
            [Pos2::new(sx, rect.min.y), Pos2::new(sx, rect.max.y)],
            stroke,
        );
        x += step;
        guard += 1;
    }
    let mut y = (wy0 / step).floor() * step;
    guard = 0;
    while y <= wy1 && guard < 4000 {
        let sy = origin.y + (y as f32) * scale;
        painter.line_segment(
            [Pos2::new(rect.min.x, sy), Pos2::new(rect.max.x, sy)],
            stroke,
        );
        y += step;
        guard += 1;
    }
}

fn native_options() -> NativeOptions {
    let mut viewport = egui::ViewportBuilder::default();
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    NativeOptions {
        viewport,
        ..Default::default()
    }
}

/// Decode the embedded application icon (already scaled to 256×256 at
/// build time so startup stays fast).
fn load_icon() -> Option<egui::IconData> {
    const ICON_PNG: &[u8] = include_bytes!("../assets/icon_256.png");
    let img = image::load_from_memory(ICON_PNG).ok()?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

/// Install the bundled Noto Sans Arabic font as a fallback for Arabic glyphs.
fn install_arabic_font(ctx: &egui::Context) {
    const ARABIC_FONT: &[u8] = include_bytes!("../assets/NotoSansArabic-Regular.ttf");
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "arabic".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(ARABIC_FONT)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        if let Some(list) = fonts.families.get_mut(&family) {
            list.push("arabic".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

fn main() -> eframe::Result {
    #[cfg(all(windows, target_arch = "x86_64"))]
    let update_lock = updates::initialize();

    let mut files: Vec<PathBuf> = Vec::new();
    let mut dark_flag: Option<bool> = None;
    let mut unit_flag: Option<Unit> = None;
    let mut about_flag = false;
    let mut nest_flag = false;
    for arg in std::env::args_os().skip(1).map(PathBuf::from) {
        match arg.to_string_lossy().to_lowercase().as_str() {
            "--light" => dark_flag = Some(false),
            "--dark" => dark_flag = Some(true),
            "--cm" => unit_flag = Some(Unit::Cm),
            "--mm" => unit_flag = Some(Unit::Mm),
            "--about" => about_flag = true,
            "--nest" => nest_flag = true,
            _ if arg.exists() => files.push(arg),
            _ => {}
        }
    }
    eframe::run_native(
        APP_NAME,
        native_options(),
        Box::new(move |ctx| -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
            install_arabic_font(&ctx.egui_ctx);
            let mut state = GuiState::new(files);
            #[cfg(all(windows, target_arch = "x86_64"))]
            {
                state.updates = updates::Updates::start(&ctx.egui_ctx, update_lock);
            }
            if let Some(d) = dark_flag {
                state.dark = d;
            }
            if let Some(u) = unit_flag {
                state.unit = u;
            }
            state.show_about = about_flag;
            state.auto_nest = nest_flag;
            Ok(Box::new(state))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_free_packing_and_reads_legacy_directions() {
        assert_eq!(
            SavedSettings::from_text("packing_vertical=1").packing,
            PackingDirection::Vertical
        );
        assert_eq!(
            SavedSettings::from_text("packing_vertical=0").packing,
            PackingDirection::Horizontal
        );
        let settings = SavedSettings {
            packing: PackingDirection::Free,
            ..SavedSettings::default()
        };
        assert_eq!(SavedSettings::from_text(&settings.to_text()), settings);
        assert_eq!(
            SavedSettings::from_text("packing_direction=free\npacking_vertical=1").packing,
            PackingDirection::Free
        );
    }

    #[test]
    fn restores_copied_layout_and_its_settings_independently_of_current_options() {
        let rectangle = |x: f64, y: f64, w: f64, h: f64| {
            vec![Point::new(x, y), Point::new(x + w, y), Point::new(x + w, y + h), Point::new(x, y + h)]
        };
        let input_shapes = vec![NestShape::with_holes(
            rectangle(0.0, 0.0, 20.0, 20.0),
            vec![rectangle(5.0, 5.0, 10.0, 10.0)],
        )];
        let config = NestConfig {
            spacing: 2.0,
            merge_lines: false,
            seed: Some(42),
            ..NestConfig::default()
        };
        let sheet = NestShape::new(rectangle(0.0, 0.0, 70.0, 50.0));
        let result = nest_shapes_with_progress(&input_shapes, sheet, &config, 2, |_| {});
        assert_eq!(result.placed_count(), 2);
        let original = GuiState { input_shapes, result: Some(result), result_copies: 2, ..GuiState::default() };
        let session = original.session_text();
        let legacy_session = session.lines().filter(|line| !line.starts_with("layout_"))
            .collect::<Vec<_>>().join("\n");

        for (text, current_config) in [(&session, NestConfig::default()), (&legacy_session, config.clone())] {
            let mut restored = GuiState { config: current_config, copies: 3, restoring: true, ..GuiState::default() };
            restored.restore_session(text);
            let actual = restored.result.as_ref().unwrap();
            let expected = original.result.as_ref().unwrap();
            assert_eq!(restored.copies, 3);
            assert_eq!(restored.result_copies, 2);
            assert_eq!(actual.bins, expected.bins);
            assert_eq!(actual.config.spacing, 2.0);
            assert!(!actual.config.merge_lines);
            assert!(actual.parts.iter().all(|part| part.holes.len() == 1));
            assert_eq!(actual.to_svg(), expected.to_svg());
        }
    }

    #[test]
    fn zoom_keeps_cursor_world_point() {
        let scale = 2.0f32;
        let offset = Vec2::new(10.0, 20.0);
        let cursor = Vec2::new(100.0, 50.0);
        let world = (cursor - offset) / scale;
        let (ns, no) = zoom_at(scale, offset, cursor, 1.7);
        let world2 = (cursor - no) / ns;
        assert!(
            (world.x - world2.x).abs() < 1e-4 && (world.y - world2.y).abs() < 1e-4,
            "{world:?} vs {world2:?}"
        );
    }

    #[test]
    fn rtl_words_reverses_arabic_only() {
        assert_eq!(rtl_words("جامع القطع تلقائي"), "تلقائي القطع جامع");
        assert_eq!(rtl_words("SVG"), "SVG");
        assert_eq!(rtl_words("w 122"), "w 122");
        assert_eq!(rtl_words("الملفات"), "الملفات");
        assert_eq!(rtl_words("القطع: 13"), "13 القطع:");
    }

    #[test]
    fn picks_topmost_part() {
        let square = |x: f64, y: f64, s: f64| -> Ring {
            vec![
                Point::new(x, y),
                Point::new(x + s, y),
                Point::new(x + s, y + s),
                Point::new(x, y + s),
            ]
        };
        let mut a = build_item(&[(square(0.0, 0.0, 10.0), false)], Color32::RED, &|p| p);
        a.part_id = Some(0);
        let mut b = build_item(&[(square(5.0, 5.0, 10.0), false)], Color32::BLUE, &|p| p);
        b.part_id = Some(1);
        let items = vec![a, b];
        assert_eq!(pick_part(&items, Point::new(7.0, 7.0)), Some(1)); // overlap: topmost b
        assert_eq!(pick_part(&items, Point::new(2.0, 2.0)), Some(0));
        assert_eq!(pick_part(&items, Point::new(30.0, 30.0)), None);
    }

    #[test]
    fn shape_edit_transforms() {
        let s = NestShape::new(vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 20.0),
            Point::new(0.0, 20.0),
        ]);
        let r = GuiState::rotate_shape_90(&s);
        let b = bounds(&r.outer);
        assert!((b.width - 20.0).abs() < 1e-9 && (b.height - 10.0).abs() < 1e-9, "{b:?}");
        let f = GuiState::flip_shape_x(&s);
        let fb = bounds(&f.outer);
        assert!((fb.width - 10.0).abs() < 1e-9 && (fb.height - 20.0).abs() < 1e-9);
    }

    #[test]
    fn copies_near_the_original_when_the_adjacent_sides_are_blocked() {
        let square = |x, y| {
            vec![Point::new(x, y), Point::new(x + 10.0, y), Point::new(x + 10.0, y + 10.0), Point::new(x, y + 10.0)]
        };
        let original = NestShape::with_holes(square(0.0, 0.0), vec![vec![
            Point::new(2.0, 2.0), Point::new(6.0, 2.0), Point::new(6.0, 6.0), Point::new(2.0, 6.0),
        ]]);
        let clear = GuiState::nearby_copy(std::slice::from_ref(&original), 0, 2.0);
        assert_eq!(clear, original.translate(Point::new(12.0, 0.0)));

        let shapes = [
            original,
            NestShape::new(square(11.0, 0.0)),
            NestShape::new(square(-11.0, 0.0)),
            NestShape::new(square(0.0, 11.0)),
            NestShape::new(square(0.0, -11.0)),
        ];
        let copy = GuiState::nearby_copy(&shapes, 0, 0.0);
        assert_eq!(copy, shapes[0].translate(Point::new(11.0, 11.0)));
        let copy_bounds = copy.bounds();
        for shape in &shapes {
            let rect = shape.bounds().expand(1.0);
            assert!(copy_bounds.min_x() >= rect.max_x() || copy_bounds.max_x() <= rect.min_x()
                || copy_bounds.min_y() >= rect.max_y() || copy_bounds.max_y() <= rect.min_y());
        }
    }
}
