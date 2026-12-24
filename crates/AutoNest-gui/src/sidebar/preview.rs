use egui::{Align, Color32, FontId, Layout, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2};

use super::{rtl_row, rtl_words, text, Colors, GuiState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Setting {
    Spacing,
    Kerf,
    Curve,
    Merge,
    Population,
    Generations,
    Mutation,
}

impl Setting {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Spacing => "التباعد",
            Self::Kerf => "عرض القص",
            Self::Curve => "دقة المنحنيات",
            Self::Merge => "دمج الخطوط المشتركة",
            Self::Population => "حجم المجتمع",
            Self::Generations => "الأجيال",
            Self::Mutation => "نسبة الطفرة",
        }
    }

    fn caption(self) -> &'static str {
        match self {
            Self::Spacing => "الحد الأدنى للفجوة بين القطع",
            Self::Kerf => "عرض المادة التي يزيلها الشعاع",
            Self::Curve => "زيادة السماحية تقلّل مقاطع المنحنى",
            Self::Merge => "الحافة المتطابقة تتحول إلى مسار واحد",
            Self::Population => "عدد المرشّحين في الجيل الواحد",
            Self::Generations => "عدد جولات التحسين بعد البداية",
            Self::Mutation => "فرصة تغيير ترتيب القطع أو دورانها",
        }
    }

    fn value(self, state: &GuiState) -> String {
        let cfg = &state.config;
        let shown_length = |mm| format!("{:.2} {}", state.unit.from_base(mm), state.unit.suffix());
        match self {
            Self::Spacing => shown_length(cfg.spacing),
            Self::Kerf => shown_length(cfg.kerf),
            Self::Curve => format!("{:.2} mm", cfg.curve_tolerance),
            Self::Merge if cfg.merge_lines => "مفعّل".into(),
            Self::Merge => "متوقف".into(),
            Self::Population => cfg.population_size.to_string(),
            Self::Generations => cfg.generations.to_string(),
            Self::Mutation => format!("{:.0}%", cfg.mutation_rate),
        }
    }

    fn paint(self, diagram: &Diagram<'_>, state: &GuiState) {
        let cfg = &state.config;
        match self {
            Self::Spacing => diagram.spacing(fraction(cfg.spacing, 50.0)),
            Self::Kerf => diagram.kerf(fraction(cfg.kerf, 20.0)),
            Self::Curve => diagram.curve(fraction(cfg.curve_tolerance, 2.0)),
            Self::Merge => diagram.merge(cfg.merge_lines),
            Self::Population => diagram.population(cfg.population_size),
            Self::Generations => diagram.generations(cfg.generations),
            Self::Mutation => diagram.mutation(fraction(cfg.mutation_rate, 100.0)),
        }
    }
}

fn fraction(value: f64, max: f64) -> f32 {
    (value / max).clamp(0.0, 1.0) as f32
}

pub(super) fn show(ui: &mut Ui, colors: Colors, setting: Option<Setting>, state: &GuiState, height: f32) {
    if height < 60.0 {
        return;
    }
    egui::Frame::new()
        .fill(colors.card)
        .stroke(Stroke::new(1.0, colors.border))
        .corner_radius(11)
        .outer_margin(egui::Margin { left: 11, right: 11, top: 0, bottom: 9 })
        .inner_margin(10)
        .show(ui, |ui| {
            rtl_row(ui, 24.0, |ui| {
                let title = setting.map_or("معاينة أثر الإعداد", Setting::title);
                ui.label(RichText::new(rtl_words(title)).size(15.0).strong());
                if let Some(setting) = setting {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(rtl_words(&setting.value(state))).color(colors.accent).strong());
                    });
                }
            });
            let plot_height = (height - 91.0).max(0.0);
            if plot_height >= 24.0 {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), plot_height), Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 7, colors.background);
                let diagram = Diagram { painter: &painter, rect: rect.shrink(8.0), colors };
                diagram.grid();
                if let Some(setting) = setting {
                    setting.paint(&diagram, state);
                } else {
                    diagram.guide(0.23, 0.77, 0.50);
                }
            }
            let caption = setting.map_or("مرّر على أحد الإعدادات لرؤية أثره", Setting::caption);
            text(ui, caption, colors.muted);
        });
}

struct Diagram<'a> {
    painter: &'a Painter,
    rect: Rect,
    colors: Colors,
}

impl Diagram<'_> {
    fn point(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(self.rect.left() + x * self.rect.width(), self.rect.top() + y * self.rect.height())
    }

    fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, color: Color32) {
        self.painter.line_segment([self.point(from.0, from.1), self.point(to.0, to.1)], Stroke::new(width, color));
    }

    fn block(&self, from: (f32, f32), to: (f32, f32), color: Color32) {
        let rect = Rect::from_min_max(self.point(from.0, from.1), self.point(to.0, to.1));
        self.painter.rect_filled(rect, 3, color);
    }

    fn grid(&self) {
        let color = self.colors.border.gamma_multiply(0.48);
        for i in 0..=12 {
            let x = i as f32 / 12.0;
            self.line((x, 0.0), (x, 1.0), 1.0, color);
        }
        for i in 0..=4 {
            let y = i as f32 / 4.0;
            self.line((0.0, y), (1.0, y), 1.0, color);
        }
    }

    fn guide(&self, left: f32, right: f32, y: f32) {
        let color = self.colors.accent;
        self.line((left, y), (right, y), 1.6, color);
        for x in [left, right] {
            self.line((x, y - 0.07), (x, y + 0.07), 1.6, color);
        }
        self.painter.circle_filled(self.point((left + right) * 0.5, y), 2.4, color);
    }

    fn spacing(&self, amount: f32) {
        let gap = amount.sqrt() * 0.31;
        let left = 0.50 - gap * 0.5;
        let right = 0.50 + gap * 0.5;
        self.block((0.10, 0.14), (left, 0.60), self.colors.selected);
        self.block((right, 0.14), (0.90, 0.60), self.colors.control);
        self.line((0.10, 0.14), (left, 0.14), 1.0, self.colors.muted);
        self.line((right, 0.14), (0.90, 0.14), 1.0, self.colors.muted);
        for x in [left, right] {
            self.line((x, 0.16), (x, 0.82), 1.2, self.colors.accent);
        }
        self.guide(left, right, 0.82);
    }

    fn kerf(&self, amount: f32) {
        let half = amount.sqrt() * 0.13;
        let (left, right) = (0.50 - half, 0.50 + half);
        self.block((0.08, 0.48), (left, 0.72), self.colors.selected);
        self.block((right, 0.48), (0.92, 0.72), self.colors.selected);
        self.painter.add(Shape::convex_polygon(
            vec![self.point(0.47, 0.10), self.point(0.53, 0.10), self.point(right, 0.48), self.point(left, 0.48)],
            self.colors.accent.gamma_multiply(0.32),
            Stroke::NONE,
        ));
        self.line((0.50, 0.11), (0.50, 0.72), 1.6, self.colors.accent);
        for x in [left, right] {
            self.line((x, 0.48), (x, 0.72), 1.4, self.colors.accent);
        }
        self.guide(left, right, 0.88);
    }

    fn curve(&self, amount: f32) {
        let sample = |t: f32| self.point(0.08 + 0.84 * t, 0.54 - 0.34 * (t * std::f32::consts::TAU).sin());
        self.painter.add(Shape::line((0..=64).map(|i| sample(i as f32 / 64.0)).collect(), Stroke::new(1.15, self.colors.muted)));
        let segments = (18.0 - 15.0 * amount.sqrt()).round() as usize;
        let points: Vec<_> = (0..=segments).map(|i| sample(i as f32 / segments as f32)).collect();
        for edge in points.windows(2) {
            self.painter.line_segment([edge[0], edge[1]], Stroke::new(1.6, self.colors.accent));
        }
        for p in points {
            self.painter.circle_filled(p, 2.3, self.colors.accent);
        }
    }

    fn merge(&self, enabled: bool) {
        self.block((0.13, 0.25), (0.50, 0.77), self.colors.selected);
        self.block((0.50, 0.25), (0.87, 0.77), self.colors.control);
        let tracks: &[(f32, Color32)] = if enabled {
            &[(0.50, self.colors.accent)]
        } else {
            &[(0.485, self.colors.muted), (0.515, self.colors.accent)]
        };
        for &(x, color) in tracks {
            self.line((x, 0.18), (x, 0.84), 2.2, color);
            self.painter.circle_filled(self.point(x, 0.18), 2.5, color);
            self.painter.circle_filled(self.point(x, 0.84), 2.5, color);
        }
    }

    fn population(&self, count: usize) {
        for i in 0..40 {
            let x = 0.93 - (i % 10) as f32 * 0.096;
            let y = 0.18 + (i / 10) as f32 * 0.22;
            let color = if i < count { self.colors.accent } else { self.colors.border };
            self.block((x - 0.029, y - 0.066), (x + 0.029, y + 0.066), color);
        }
    }

    fn generations(&self, count: usize) {
        let count = count.min(50);
        let samples = count.saturating_add(1).min(4);
        self.line((0.14, 0.53), (0.86, 0.53), 1.5, self.colors.border);
        for i in 0..samples {
            let x = 0.86 - i as f32 * 0.24;
            let generation = i * count / (samples - 1).max(1);
            let color = if i + 1 == samples { self.colors.accent } else { self.colors.muted };
            self.painter.circle_filled(self.point(x, 0.53), 4.5, color);
            self.painter.text(self.point(x, 0.27), egui::Align2::CENTER_CENTER, generation.to_string(), FontId::monospace(11.0), color);
        }
    }

    fn mutation(&self, probability: f32) {
        let changed = (probability * 10.0).round() as usize;
        for i in 0..10 {
            let x = 0.93 - i as f32 * 0.096;
            let affected = (i * 7) % 10 < changed;
            self.block((x - 0.029, 0.18), (x + 0.029, 0.39), self.colors.border);
            let (end, color) = if affected { (x + 0.018, self.colors.accent) } else { (x, self.colors.border) };
            self.line((x, 0.40), (end, 0.59), 1.3, color);
            self.block((end - 0.029, 0.60), (end + 0.029, 0.81), color);
        }
    }
}
