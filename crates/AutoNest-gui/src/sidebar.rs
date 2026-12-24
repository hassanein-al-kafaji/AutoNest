use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use egui::{Align, Button, Color32, Frame, Label, Layout, RichText, Stroke, Ui, Vec2};

use super::{rtl_words, GuiState, PackingDirection, Unit};

mod preview;
use preview::Setting;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SidebarTab {
    Pieces,
    Settings,
    Results,
}

const TABS: [(SidebarTab, &str); 3] = [
    (SidebarTab::Pieces, "القطع"),
    (SidebarTab::Settings, "الإعدادات"),
    (SidebarTab::Results, "النتائج"),
];
const FIELD_HEIGHT: f32 = 37.0;
const ROW_HEIGHT: f32 = 32.0;

#[derive(Clone, Copy)]
struct Colors {
    background: Color32,
    card: Color32,
    control: Color32,
    border: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    accent_text: Color32,
    selected: Color32,
    success: Color32,
    alert: Color32,
}

impl Colors {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                background: Color32::from_rgb(17, 24, 32),
                card: Color32::from_rgb(25, 35, 46),
                control: Color32::from_rgb(34, 47, 61),
                border: Color32::from_rgb(49, 65, 81),
                text: Color32::from_rgb(236, 243, 248),
                muted: Color32::from_rgb(166, 186, 204),
                accent: Color32::from_rgb(101, 226, 204),
                accent_text: Color32::from_rgb(9, 41, 36),
                selected: Color32::from_rgb(29, 66, 65),
                success: Color32::from_rgb(128, 218, 170),
                alert: Color32::from_rgb(255, 167, 159),
            }
        } else {
            Self {
                background: Color32::from_rgb(235, 241, 246),
                card: Color32::from_rgb(252, 254, 255),
                control: Color32::from_rgb(239, 245, 250),
                border: Color32::from_rgb(194, 208, 220),
                text: Color32::from_rgb(24, 44, 63),
                muted: Color32::from_rgb(76, 100, 119),
                accent: Color32::from_rgb(14, 111, 96),
                accent_text: Color32::WHITE,
                selected: Color32::from_rgb(217, 244, 236),
                success: Color32::from_rgb(15, 110, 68),
                alert: Color32::from_rgb(161, 56, 51),
            }
        }
    }

    fn apply(self, ui: &mut Ui) {
        let style = ui.style_mut();
        style.spacing.item_spacing = Vec2::new(7.0, 6.0);
        style.spacing.interact_size.y = ROW_HEIGHT;
        style.spacing.button_padding = Vec2::new(9.0, 5.0);
        style.visuals.override_text_color = Some(self.text);
        style.visuals.extreme_bg_color = self.background;
        style.visuals.text_edit_bg_color = Some(self.background);
        style.visuals.selection.bg_fill = self.selected;
        style.visuals.selection.stroke = Stroke::new(1.0, self.accent);
        for widget in [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.open] {
            widget.bg_fill = self.control;
            widget.weak_bg_fill = self.control;
            widget.bg_stroke = Stroke::new(1.0, self.border);
        }
        for widget in [&mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active] {
            widget.bg_fill = self.selected;
            widget.weak_bg_fill = self.selected;
            widget.bg_stroke = Stroke::new(1.0, self.accent);
        }
    }
}

fn rtl_row<R>(ui: &mut Ui, height: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), height),
        Layout::right_to_left(Align::Center),
        contents,
    ).inner
}

fn column_width(ui: &Ui, columns: usize) -> f32 {
    ((ui.available_width() - ui.spacing().item_spacing.x * (columns - 1) as f32)
        / columns as f32).max(1.0)
}

fn text(ui: &mut Ui, label: &str, color: Color32) {
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        ui.add(Label::new(RichText::new(rtl_words(label)).color(color)).halign(Align::Max).wrap());
    });
}

fn help(ui: &mut Ui, colors: Colors, description: &str) {
    ui.menu_button(RichText::new("؟").color(colors.muted), |ui| {
        ui.set_max_width(228.0);
        text(ui, description, colors.text);
    }).response.on_hover_text(rtl_words("مساعدة"));
}

fn card(ui: &mut Ui, colors: Colors, title: &str, description: &str, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(colors.card)
        .stroke(Stroke::new(1.0, colors.border))
        .corner_radius(11)
        .inner_margin(11)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            rtl_row(ui, 25.0, |ui| {
                ui.label(RichText::new(rtl_words(title)).size(15.0).strong());
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    help(ui, colors, description);
                });
            });
            body(ui);
        });
}

fn button(label: &str, width: f32, height: f32) -> Button<'static> {
    Button::new(rtl_words(label))
        .min_size(Vec2::new(width, height))
        .corner_radius(7)
        .truncate()
}

fn choice(ui: &mut Ui, colors: Colors, active: bool, label: &str, width: f32) -> bool {
    let mut control = button(label, width, ROW_HEIGHT).selected(active);
    if active {
        control = control.fill(colors.selected).stroke(Stroke::new(1.0, colors.accent));
    }
    ui.add(control).clicked()
}

fn field<'a>(value: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .hint_text(hint.to_owned())
        .desired_width(width)
        .min_size(Vec2::new(width, FIELD_HEIGHT))
        .margin(egui::Margin::symmetric(9, 8))
}

fn toggle(ui: &mut Ui, colors: Colors, value: &mut bool, title: &str, description: &str) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
        response.request_focus();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *value, title));
    let position = ui.ctx().animate_bool(response.id, *value);
    let center = rect.center();
    let track = egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, center.y), Vec2::new(40.0, 22.0));
    let fill = if *value { colors.accent } else { colors.control };
    let outline = if response.hovered() || response.has_focus() { colors.accent } else { colors.border };
    let painter = ui.painter();
    painter.rect(track, 11, fill, Stroke::new(1.0, outline), egui::StrokeKind::Inside);
    let thumb = egui::lerp(track.left() + 11.0..=track.right() - 11.0, position);
    painter.circle_filled(egui::pos2(thumb, center.y), 8.0, Color32::WHITE);
    painter.text(
        egui::pos2(rect.right(), center.y),
        egui::Align2::RIGHT_CENTER,
        rtl_words(title),
        egui::FontId::proportional(13.0),
        colors.text,
    );
    response.on_hover_text(rtl_words(description))
}

fn theme_button(ui: &mut Ui, dark: &mut bool) -> egui::Response {
    let title = if *dark { "تفعيل الوضع الفاتح" } else { "تفعيل الوضع الداكن" };
    let response = ui.add(button("", 30.0, 30.0)).on_hover_text(rtl_words(title));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title));
    if response.clicked() {
        *dark = !*dark;
        ui.ctx().request_repaint();
    }
    let center = response.rect.center();
    let stroke = Stroke::new(1.45, Colors::new(*dark).accent);
    let painter = ui.painter();
    if *dark {
        painter.circle_stroke(center, 4.0, stroke);
        for i in 0..8 {
            let angle = i as f32 * std::f32::consts::FRAC_PI_4;
            let ray = Vec2::angled(angle);
            painter.line_segment([center + ray * 6.0, center + ray * 8.5], stroke);
        }
    } else {
        let tip = center + Vec2::new(-1.4, -7.4);
        let end = center + Vec2::new(7.2, 3.4);
        for points in [
            [tip, center + Vec2::new(-13.8, -5.0), center + Vec2::new(-6.0, 15.5), end],
            [end, center + Vec2::new(-0.5, 5.5), center + Vec2::new(-4.0, -2.0), tip],
        ] {
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke));
        }
    }
    response
}

fn brand_mark(ui: &mut Ui, colors: Colors, size: f32) {
    let (mark, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    ui.painter().rect_filled(mark, size * 0.24, colors.selected);
    let scale = size / 29.0;
    for (x, y, w, h) in [(6.0, 7.0, 7.0, 15.0), (15.0, 7.0, 8.0, 6.0), (15.0, 15.0, 8.0, 7.0)] {
        let tile = egui::Rect::from_min_size(mark.min + Vec2::new(x, y) * scale, Vec2::new(w, h) * scale);
        ui.painter().rect_filled(tile, 2.0 * scale, colors.accent);
    }
}

fn about_contents(ui: &mut Ui, colors: Colors) {
    let compact = ui.available_width() < 250.0;
    rtl_row(ui, 54.0, |ui| {
        brand_mark(ui, colors, if compact { 38.0 } else { 51.0 });
        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            let title = RichText::new(super::APP_NAME)
                .size(if compact { 17.0 } else { 20.0 }).strong();
            ui.add(Label::new(title).truncate());
            rtl_row(ui, 20.0, |ui| {
                ui.label(RichText::new(rtl_words("الإصدار")).color(colors.muted));
                ui.label(RichText::new(env!("CARGO_PKG_VERSION")).monospace().color(colors.accent));
            });
        });
    });
    rtl_row(ui, 24.0, |ui| {
        ui.label(RichText::new("التصميم").color(colors.muted));
        ui.hyperlink_to(rtl_words("حسنين الخفاجي"), "https://github.com/hassanein-al-kafaji");
    });
    Frame::new().fill(colors.background).corner_radius(9).inner_margin(11).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        let license_stacks = ui.available_width() < 230.0;
        let license = RichText::new(env!("CARGO_PKG_LICENSE")).monospace().color(colors.accent);
        rtl_row(ui, 24.0, |ui| {
            ui.label(RichText::new(rtl_words("مرجع التطوير")).color(colors.muted));
            ui.hyperlink_to("SVGnest", "https://github.com/Jack000/SVGnest");
            if !license_stacks {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.label(license.clone()));
            }
        });
        if license_stacks {
            rtl_row(ui, 22.0, |ui| ui.label(license));
        }
    });
}

fn inspect(active: &mut Option<Setting>, setting: Setting, response: &egui::Response) {
    if response.contains_pointer() || response.dragged() || (active.is_none() && response.has_focus()) {
        *active = Some(setting);
    }
}

fn slider(
    ui: &mut Ui,
    value: &mut f64,
    range: RangeInclusive<f64>,
    setting: Setting,
    digits: usize,
) -> egui::Response {
    let hi = *range.end();
    let mut mirrored = hi - *value;
    rtl_row(ui, ROW_HEIGHT, |ui| {
        let label = ui.allocate_ui_with_layout(
            Vec2::new(102.0, ROW_HEIGHT),
            Layout::right_to_left(Align::Center),
            |ui| { ui.add(Label::new(rtl_words(setting.title())).truncate()); },
        ).response;
        let track_width = (ui.available_width() - 65.0).max(35.0);
        ui.spacing_mut().slider_width = track_width;
        let mut control = egui::Slider::new(&mut mirrored, 0.0..=(hi - range.start()));
        if digits == 0 {
            control = control.integer();
        }
        let response = ui.add(control
            .custom_formatter(move |v, _| format!("{:.*}", digits, hi - v))
            .custom_parser(move |s| s.trim().parse::<f64>().ok().map(|v| hi - v)));
        if response.changed() {
            *value = (hi - mirrored).clamp(*range.start(), hi);
        }
        response.union(label)
    })
}

impl GuiState {
    pub(super) fn show_sidebar(&mut self, ui: &mut Ui) {
        let colors = Colors::new(self.dark);
        let max_width = (ui.available_width() - 185.0).clamp(278.0, 480.0);
        egui::Panel::right("controls")
            .resizable(true)
            .default_size(374.0_f32.min(max_width))
            .size_range(278.0..=max_width)
            .frame(Frame::new().fill(colors.background))
            .show(ui, |ui| {
                colors.apply(ui);
                egui::Panel::bottom("sidebar_actions")
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(Frame::new().fill(colors.card).inner_margin(12))
                    .show(ui, |ui| self.sidebar_actions(ui, colors));

                Frame::new().fill(colors.background).inner_margin(12).show(ui, |ui| {
                    self.sidebar_header(ui, colors);
                });
                ui.separator();
                match self.sidebar_tab {
                    SidebarTab::Settings => self.settings_with_preview(ui, colors),
                    tab => {
                        egui::ScrollArea::vertical().id_salt(tab).auto_shrink([false, false]).show(ui, |ui| {
                            Frame::new().inner_margin(11).show(ui, |ui| {
                                if tab == SidebarTab::Pieces {
                                    self.sidebar_pieces(ui, colors);
                                } else {
                                    self.sidebar_results(ui, colors);
                                }
                            });
                        });
                    }
                }
            });
    }

    fn sidebar_header(&mut self, ui: &mut Ui, colors: Colors) {
        rtl_row(ui, 34.0, |ui| {
            brand_mark(ui, colors, 29.0);
            ui.label(RichText::new(super::APP_NAME).size(18.0).strong());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if ui.add(button("؟", 30.0, 30.0)).on_hover_text(rtl_words("حول البرنامج")).clicked() {
                    self.show_about = !self.show_about;
                }
                if theme_button(ui, &mut self.dark).clicked() {
                    self.save_settings();
                }
            });
        });
        rtl_row(ui, ROW_HEIGHT, |ui| {
            let width = column_width(ui, TABS.len());
            for (tab, label) in TABS {
                if choice(ui, colors, self.sidebar_tab == tab, label, width) {
                    self.sidebar_tab = tab;
                }
            }
        });
    }

    pub(super) fn show_about_dialog(&mut self, ctx: &egui::Context) {
        let colors = Colors::new(self.dark);
        let viewport = ctx.content_rect().size();
        let padding: i8 = if viewport.x < 320.0 || viewport.y < 270.0 { 12 } else { 19 };
        let width = (viewport.x - 2.0 * f32::from(padding) - 24.0).clamp(1.0, 392.0);
        let body_height = (viewport.y - 2.0 * f32::from(padding) - 70.0).max(24.0);
        let dialog = egui::Modal::new(egui::Id::unique("about_auto_nest"))
            .frame(Frame::new().fill(colors.card).stroke(Stroke::new(1.0, colors.border))
                .inner_margin(padding).corner_radius(15))
            .show(ctx, |ui| {
                colors.apply(ui);
                ui.spacing_mut().scroll.floating = false;
                ui.set_width(width);
                // Size the scroll area from the viewport, even after a compact layout pass.
                ui.set_max_height(body_height + 48.0);
                egui::ScrollArea::vertical()
                    .id_salt("about_contents")
                    .max_height(body_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        about_contents(ui, colors);
                        #[cfg(all(windows, target_arch = "x86_64"))]
                        if self.updates.status == super::updates::Status::Ready {
                            self.update_button(ui, colors);
                        } else {
                            text(ui, self.updates.status.label(), colors.muted);
                        }
                    });
                ui.separator();
                rtl_row(ui, 34.0, |ui| {
                    ui.add(button("إغلاق", 84.0, 34.0)).clicked()
                })
            });
        if dialog.inner || dialog.should_close() {
            self.show_about = false;
        }
    }

    fn sidebar_pieces(&mut self, ui: &mut Ui, colors: Colors) {
        card(ui, colors, "ملفات القطع", "استورد ملفات SVG أو DXF من القرص أو اسحبها إلى مساحة العمل.", |ui| {
            rtl_row(ui, ROW_HEIGHT, |ui| {
                let width = ui.available_width() - 69.0 - ui.spacing().item_spacing.x;
                let import = button("استيراد ملفات", width, ROW_HEIGHT)
                    .fill(colors.selected)
                    .stroke(Stroke::new(1.0, colors.accent));
                if ui.add(import).clicked() {
                    if let Some(paths) = rfd::FileDialog::new().add_filter("SVG / DXF", &["svg", "dxf"]).pick_files() {
                        self.add_files(paths);
                    }
                }
                if ui.add_enabled(!self.inputs.is_empty(), button("مسح", 69.0, ROW_HEIGHT))
                    .on_hover_text(rtl_words("إزالة كل القطع من مساحة العمل")).clicked()
                {
                    self.inputs.clear();
                    self.input_shapes.clear();
                    self.selected = None;
                    self.rebuild_preview();
                }
            });
            rtl_row(ui, FIELD_HEIGHT, |ui| {
                let width = ui.available_width() - 65.0 - ui.spacing().item_spacing.x;
                let path = ui.add(field(&mut self.input_path, "C:\\path\\file.svg", width))
                    .on_hover_text(rtl_words("مسار ملف القطع"));
                let submit = ui.add(button("إضافة", 65.0, FIELD_HEIGHT)).clicked()
                    || (path.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if submit {
                    let path = PathBuf::from(self.input_path.trim());
                    if path.is_file() {
                        self.input_path.clear();
                        self.add_files(vec![path]);
                    } else {
                        self.error = Some(rtl_words("الملف غير موجود"));
                    }
                }
            });
            if self.inputs.is_empty() {
                text(ui, "اسحب ملفات القطع إلى مساحة العمل", colors.muted);
            } else {
                ui.separator();
                rtl_row(ui, 23.0, |ui| {
                    ui.label(rtl_words("الملفات المستوردة"));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(self.inputs.len().to_string()).color(colors.accent).strong());
                    });
                });
                egui::ScrollArea::vertical().id_salt("input_files").max_height(106.0).show(ui, |ui| {
                    for path in &self.inputs {
                        rtl_row(ui, 25.0, |ui| {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            ui.add(Label::new(rtl_words(&name)).truncate().halign(Align::Max))
                                .on_hover_text(path.display().to_string());
                        });
                    }
                });
                if let Some((width, height)) = self.single_size {
                    rtl_row(ui, 22.0, |ui| {
                        ui.label(RichText::new(format!("{:.2} × {:.2} {}",
                            self.unit.from_base(width), self.unit.from_base(height), self.unit.suffix())).color(colors.muted));
                    });
                }
            }
        });

        card(ui, colors, "تحرير القطع", "حدّد قطعة على اللوحة لتفعيل أزرار التحرير قبل الترتيب.", |ui| {
            self.sidebar_edit(ui, colors);
            ui.separator();
            rtl_row(ui, ROW_HEIGHT, |ui| {
                let width = column_width(ui, 2);
                if ui.add(button("ملاءمة العرض", width, ROW_HEIGHT)).on_hover_text("F").clicked() {
                    self.fit_pending = true;
                }
                if ui.add_enabled(self.selected.is_some(), button("تكبير المحدد", width, ROW_HEIGHT)).clicked() {
                    self.zoom_selection = true;
                }
            });
        });
        self.sidebar_directions(ui, colors);
        self.sidebar_sheet(ui, colors);
    }

    fn sidebar_edit(&mut self, ui: &mut Ui, colors: Colors) {
        #[derive(Clone, Copy)]
        enum Edit { Rotate, Flip, Copy, Remove }

        let selected = self.selected.filter(|&id| id < self.input_shapes.len() && self.result.is_none());
        match selected {
            Some(id) => rtl_row(ui, 23.0, |ui| {
                ui.label(RichText::new(rtl_words("القطعة المحددة")).color(colors.muted));
                ui.label(RichText::new(format!("#{}", id + 1)).color(colors.accent).strong());
            }),
            None => text(ui, "حدّد قطعة لتعديلها", colors.muted),
        }
        let actions = [
            ("تدوير 90°", "تدوير القطعة ربع دورة", Edit::Rotate),
            ("عكس", "عكس القطعة أفقيًا", Edit::Flip),
            ("تكرار", "وضع نسخة قرب القطعة في مساحة خالية", Edit::Copy),
            ("حذف", "إزالة القطعة المحددة من مساحة العمل", Edit::Remove),
        ];
        let columns = if ui.available_width() >= 303.0 { 4 } else { 2 };
        let mut action = None;
        for group in actions.chunks(columns) {
            rtl_row(ui, ROW_HEIGHT, |ui| {
                let width = column_width(ui, columns);
                for &(title, detail, edit) in group {
                    let mut control = button(title, width, ROW_HEIGHT);
                    if matches!(edit, Edit::Remove) && selected.is_some() {
                        control = Button::new(RichText::new(rtl_words(title)).color(colors.alert))
                            .min_size(Vec2::new(width, ROW_HEIGHT)).corner_radius(7).truncate();
                    }
                    if ui.add_enabled(selected.is_some(), control).on_hover_text(rtl_words(detail)).clicked() {
                        action = Some(edit);
                    }
                }
            });
        }
        if let (Some(id), Some(action)) = (selected, action) {
            match action {
                Edit::Rotate => self.input_shapes[id] = Self::rotate_shape_90(&self.input_shapes[id]),
                Edit::Flip => self.input_shapes[id] = Self::flip_shape_x(&self.input_shapes[id]),
                Edit::Copy => {
                    let copy = Self::nearby_copy(&self.input_shapes, id, self.config.spacing + self.config.kerf);
                    self.selected = Some(self.input_shapes.len());
                    self.input_shapes.push(copy);
                }
                Edit::Remove => {
                    self.input_shapes.remove(id);
                    self.selected = None;
                }
            }
            self.rebuild_preview();
        }
    }

    fn sidebar_sheet(&mut self, ui: &mut Ui, colors: Colors) {
        card(ui, colors, "مقاس الورقة", "المقاس التلقائي يتبع حدود القطع. اكتب الأبعاد أو اختر قالبًا لتحديد مقاس ثابت.", |ui| {
            rtl_row(ui, ROW_HEIGHT, |ui| {
                let width = column_width(ui, 2);
                if choice(ui, colors, !self.custom_sheet, "مقاس تلقائي", width) {
                    self.custom_sheet = false;
                }
                if choice(ui, colors, self.custom_sheet, "مقاس مخصص", width) {
                    self.custom_sheet = true;
                }
            });
            rtl_row(ui, ROW_HEIGHT, |ui| {
                ui.label(rtl_words("وحدة القياس"));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if choice(ui, colors, self.unit == Unit::Cm, "سم", 50.0) { self.unit = Unit::Cm; }
                    if choice(ui, colors, self.unit == Unit::Mm, "ملم", 50.0) { self.unit = Unit::Mm; }
                });
            });
            let range = self.unit.from_base(1.0)..=self.unit.from_base(100000.0);
            let mut w = self.unit.from_base(self.sheet_w);
            let mut h = self.unit.from_base(self.sheet_h);
            rtl_row(ui, FIELD_HEIGHT + 20.0, |ui| {
                let width = column_width(ui, 2);
                for (label, value) in [("العرض", &mut w), ("الارتفاع", &mut h)] {
                    ui.allocate_ui_with_layout(Vec2::new(width, FIELD_HEIGHT + 20.0), Layout::top_down(Align::Max), |ui| {
                        ui.label(RichText::new(rtl_words(label)).color(colors.muted));
                        if ui.add_sized([width, FIELD_HEIGHT], egui::DragValue::new(value).range(range.clone())).changed() {
                            self.custom_sheet = true;
                        }
                    });
                }
            });
            self.sheet_w = self.unit.to_base(w);
            self.sheet_h = self.unit.to_base(h);
            rtl_row(ui, 22.0, |ui| {
                ui.label(RichText::new(rtl_words("قوالب المقاس")).color(colors.muted));
            });
            let presets = [(1220.0, 2440.0), (1000.0, 1000.0), (600.0, 400.0), (300.0, 300.0)];
            let columns = if ui.available_width() >= 350.0 { 4 } else { 2 };
            for presets in presets.chunks(columns) {
                rtl_row(ui, ROW_HEIGHT, |ui| {
                    let width = column_width(ui, columns);
                    for &(w, h) in presets {
                        let title = format!("{} × {}", self.unit.from_base(w), self.unit.from_base(h));
                        if choice(ui, colors, self.custom_sheet && self.sheet_w == w && self.sheet_h == h, &title, width) {
                            self.custom_sheet = true;
                            self.sheet_w = w;
                            self.sheet_h = h;
                        }
                    }
                });
            }
        });
        card(ui, colors, "النسخ", "يُطبّق هذا العدد على كل قطعة قبل الترتيب.", |ui| {
            rtl_row(ui, FIELD_HEIGHT, |ui| {
                ui.label(rtl_words("عدد النسخ لكل قطعة"));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add_sized([82.0, FIELD_HEIGHT], egui::DragValue::new(&mut self.copies).range(1..=1000));
                });
            });
        });
    }

    fn settings_with_preview(&mut self, ui: &mut Ui, colors: Colors) {
        let height = ui.available_height();
        let preview_height = (height * 0.40).clamp(140.0, 238.0).min(height * 0.54);
        let scroll_height = (height - preview_height - ui.spacing().item_spacing.y).max(0.0);
        let id = ui.scope_id().with("setting_preview");
        let inspected = egui::ScrollArea::vertical()
            .id_salt(SidebarTab::Settings)
            .auto_shrink([false, false])
            .max_height(scroll_height)
            .show(ui, |ui| {
                Frame::new().inner_margin(11).show(ui, |ui| self.sidebar_settings(ui, colors)).inner
            }).inner;
        let active = ui.data_mut(|data| {
            if let Some(setting) = inspected {
                data.insert_temp(id, setting);
            }
            data.get_temp::<Setting>(id)
        });
        preview::show(ui, colors, active, self, preview_height);
    }

    fn sidebar_settings(&mut self, ui: &mut Ui, colors: Colors) -> Option<Setting> {
        let mut active = None;
        card(ui, colors, "القص", "اضبط التباعد وعرض شعاع القص ودقة تمثيل المنحنيات.", |ui| {
            let mut spacing = self.unit.from_base(self.config.spacing);
            let spacing_response = slider(ui, &mut spacing, 0.0..=self.unit.from_base(50.0), Setting::Spacing, 2);
            inspect(&mut active, Setting::Spacing, &spacing_response);
            self.config.spacing = self.unit.to_base(spacing);
            let mut kerf = self.unit.from_base(self.config.kerf);
            let kerf_response = slider(ui, &mut kerf, 0.0..=self.unit.from_base(20.0), Setting::Kerf, 2);
            inspect(&mut active, Setting::Kerf, &kerf_response);
            self.config.kerf = self.unit.to_base(kerf);
            let curve_response = slider(ui, &mut self.config.curve_tolerance, 0.01..=2.0, Setting::Curve, 2);
            inspect(&mut active, Setting::Curve, &curve_response);
            rtl_row(ui, 28.0, |ui| {
                let response = ui.checkbox(&mut self.config.merge_lines, rtl_words(Setting::Merge.title()));
                inspect(&mut active, Setting::Merge, &response);
            });
        });
        card(ui, colors, "تحسين الترتيب", "تتحكم هذه القيم في عدد المحاولات وطريقة توليد ترتيبات جديدة.", |ui| {
            let mut population = self.config.population_size as f64;
            let population_response = slider(ui, &mut population, 1.0..=40.0, Setting::Population, 0);
            inspect(&mut active, Setting::Population, &population_response);
            self.config.population_size = population.round().max(1.0) as usize;
            let mut generations = self.config.generations as f64;
            let generations_response = slider(ui, &mut generations, 0.0..=50.0, Setting::Generations, 0);
            inspect(&mut active, Setting::Generations, &generations_response);
            self.config.generations = generations.round().max(0.0) as usize;
            let mutation_response = slider(ui, &mut self.config.mutation_rate, 0.0..=100.0, Setting::Mutation, 2);
            inspect(&mut active, Setting::Mutation, &mutation_response);
        });
        active
    }

    fn sidebar_directions(&mut self, ui: &mut Ui, colors: Colors) {
        card(ui, colors, "اتجاه القطع", "حدّد كيف يمكن تدوير القطع وعكسها وتوزيعها على الورقة.", |ui| {
            rtl_row(ui, 22.0, |ui| { ui.label(RichText::new(rtl_words("زاوية الدوران")).color(colors.muted)); });
            rtl_row(ui, ROW_HEIGHT, |ui| {
                let width = column_width(ui, 4);
                for step in [45.0_f64, 90.0, 180.0, 360.0] {
                    let selected = self.config.rotation_angles.is_empty() && self.rotation_step == step;
                    if choice(ui, colors, selected, &format!("{step:.0}°"), width) {
                        self.rotation_step = step;
                        self.config.rotations = (360.0 / step).round().max(1.0) as usize;
                        self.config.rotation_angles.clear();
                        self.angles_text.clear();
                    }
                }
            });
            rtl_row(ui, FIELD_HEIGHT, |ui| {
                ui.label(rtl_words("زوايا مخصصة"));
                let response = ui.add(field(&mut self.angles_text, "0, 30, 60", ui.available_width()))
                    .on_hover_text(rtl_words("اكتب زوايا مفصولة بفواصل لتجاوز خيارات الدوران الثابتة"));
                if response.changed() {
                    self.config.rotation_angles = self.angles_text.split(',')
                        .filter_map(|s| s.trim().parse::<f64>().ok()).collect();
                }
            });
            rtl_row(ui, 22.0, |ui| { ui.label(RichText::new(rtl_words("اتجاه التجميع")).color(colors.muted)); });
            rtl_row(ui, ROW_HEIGHT, |ui| {
                let width = column_width(ui, 3);
                for (direction, title) in [
                    (PackingDirection::Horizontal, "أفقي"),
                    (PackingDirection::Vertical, "عمودي"),
                    (PackingDirection::Free, "حر"),
                ] {
                    if choice(ui, colors, self.config.packing == direction, title, width) {
                        self.config.packing = direction;
                        self.config.strict_direction = direction != PackingDirection::Free;
                    }
                }
            });
            toggle(ui, colors, &mut self.config.use_holes, "استخدام الفتحات", "السماح بوضع قطعة داخل فتحة قطعة أخرى");
            toggle(ui, colors, &mut self.config.allow_flip, "السماح بالعكس", "إتاحة عكس القطع أثناء الترتيب");
            toggle(ui, colors, &mut self.config.preserve_grain, "مراعاة اتجاه الألياف", "عند تفعيل الخيار يُسمح بدوران القطعة بمقدار 0 أو 180 درجة");
        });
    }

    fn sidebar_results(&mut self, ui: &mut Ui, colors: Colors) {
        let Some(result) = &self.result else {
            card(ui, colors, "نتيجة الترتيب", "بعد الترتيب يمكنك معاينة القطع والأوراق وتصدير المخطط.", |ui| {
                let status = if self.job.is_some() { "جارٍ ترتيب القطع" } else { "ابدأ الترتيب لعرض النتيجة" };
                text(ui, status, colors.muted);
            });
            return;
        };

        card(ui, colors, "ملخص الترتيب", "استغلال المادة هو نسبة مساحة القطع الموضوعة إلى مساحة الأوراق المستخدمة.", |ui| {
            let stats = [
                ("القطع الموضوعة", format!("{} / {}", result.placed_count(), result.parts.len()), colors.text),
                ("غير الموضوعة", result.unplaced.len().to_string(), if result.is_complete() { colors.success } else { colors.alert }),
                ("الأوراق المستخدمة", result.bins.len().to_string(), colors.text),
                ("استغلال المادة", format!("{:.1}%", result.utilization() * 100.0), colors.accent),
            ];
            for pair in stats.chunks_exact(2) {
                rtl_row(ui, 61.0, |ui| {
                    let width = column_width(ui, 2);
                    for (label, value, color) in pair {
                        ui.allocate_ui_with_layout(Vec2::new(width, 60.0), Layout::top_down(Align::Max), |ui| {
                            Frame::new().fill(colors.background).corner_radius(7).inner_margin(8).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(Label::new(RichText::new(rtl_words(label)).color(colors.muted)).truncate().halign(Align::Max));
                                ui.label(RichText::new(value).size(19.0).strong().color(*color));
                            });
                        });
                    }
                });
            }
            rtl_row(ui, 23.0, |ui| {
                ui.label(RichText::new(rtl_words("درجة الترتيب")).color(colors.muted));
                ui.label(format!("{:.3}", result.fitness));
            });
        });
        if !result.bins.is_empty() {
            card(ui, colors, "استغلال الأوراق", "تعرض كل نسبة مساحة القطع المستخدمة في الورقة المعنية.", |ui| {
                egui::ScrollArea::vertical().id_salt("sheet_use").max_height(116.0).show(ui, |ui| {
                    for (i, usage) in result.bin_utilizations().into_iter().enumerate() {
                        rtl_row(ui, 24.0, |ui| {
                            ui.label(rtl_words(&format!("الورقة {}", i + 1)));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.label(RichText::new(format!("{:.1}%", usage * 100.0)).color(colors.accent));
                            });
                        });
                    }
                });
            });
        }
        let unplaced: HashSet<_> = result.unplaced.iter().copied().collect();
        let mut clicked = None;
        card(ui, colors, "قطع النتيجة", "انقر رقم القطعة لتحديدها في اللوحة.", |ui| {
            egui::ScrollArea::vertical().id_salt("result_parts").max_height(200.0)
                .show_rows(ui, ROW_HEIGHT, result.parts.len(), |ui, rows| {
                    for part in &result.parts[rows] {
                        rtl_row(ui, ROW_HEIGHT, |ui| {
                            let title = format!("#{}   {:.2} {}²", part.id, self.unit.area_from_base(part.area), self.unit.suffix());
                            if ui.add(Button::selectable(self.selected == Some(part.id), title)).clicked() {
                                clicked = Some(part.id);
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let (status, color) = if unplaced.contains(&part.id) { ("غير موضوعة", colors.alert) } else { ("موضوعة", colors.success) };
                                ui.label(RichText::new(rtl_words(status)).color(color));
                            });
                        });
                    }
                });
        });
        if let Some(id) = clicked {
            self.selected = Some(id);
        }
    }

    fn sidebar_actions(&mut self, ui: &mut Ui, colors: Colors) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        if self.updates.status == super::updates::Status::Ready {
            self.update_button(ui, colors);
        }
        if let Some(error) = &self.error {
            rtl_row(ui, 24.0, |ui| {
                ui.add(Label::new(RichText::new(error).color(colors.alert)).truncate().halign(Align::Max))
                    .on_hover_text(error);
            });
        }
        let running = self.job.is_some();
        if running {
            let (fraction, detail) = if let Some((placed, total)) = self.progress.filter(|&(_, total)| total > 0) {
                let fraction = (placed as f32 / total as f32).clamp(0.0, 1.0);
                let detail = match (self.job_started, placed) {
                    (Some(started), placed) if placed > 0 => {
                        let eta = started.elapsed().as_secs_f64() * total.saturating_sub(placed) as f64 / placed as f64;
                        format!("{:.0}% · ~{:.0}s", fraction * 100.0, eta)
                    }
                    _ => format!("{:.0}%", fraction * 100.0),
                };
                (fraction, detail)
            } else if let Some(result) = self.result.as_ref().filter(|r| r.config.generations > 0) {
                let fraction = (result.generations as f32 / result.config.generations as f32).clamp(0.0, 1.0);
                (fraction, format!("{} / {}", result.generations, result.config.generations))
            } else {
                (0.0, String::new())
            };
            rtl_row(ui, 23.0, |ui| {
                ui.spinner();
                ui.label(rtl_words("جارٍ الترتيب"));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| { ui.label(detail); });
            });
            ui.add(egui::ProgressBar::new(fraction).desired_height(5.0).animate(self.progress.is_none()));
        }
        rtl_row(ui, 39.0, |ui| {
            let enabled = !running && !self.input_shapes.is_empty();
            let quick_width = (ui.available_width() * 0.37).max(93.0);
            let primary_width = ui.available_width() - quick_width - ui.spacing().item_spacing.x;
            let mut primary = button("ابدأ الترتيب", primary_width, 39.0);
            if enabled {
                primary = Button::new(RichText::new(rtl_words("ابدأ الترتيب")).color(colors.accent_text).strong())
                    .min_size(Vec2::new(primary_width, 39.0)).fill(colors.accent).corner_radius(7);
            }
            if ui.add_enabled(enabled, primary).on_hover_text("N").clicked() { self.start_nest(); }
            if ui.add_enabled(enabled, button("ترتيب سريع", quick_width, 39.0))
                .on_hover_text(rtl_words("مرور سريع واحد مناسب لعدد كبير من القطع")).clicked()
            {
                self.start_nest_fast();
            }
        });
        rtl_row(ui, ROW_HEIGHT, |ui| {
            ui.label(RichText::new(rtl_words("تصدير")).color(colors.muted));
            let enable_export = self.result.is_some();
            let width = column_width(ui, 3);
            for format in ["SVG", "DXF", "PLT"] {
                let response = ui.add_enabled(enable_export, button(format, width, ROW_HEIGHT));
                if response.clicked() {
                    match format {
                        "SVG" => self.export_svg(),
                        "DXF" => self.export_dxf(),
                        _ => self.export_plt(),
                    }
                }
            }
        });
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    fn update_button(&mut self, ui: &mut Ui, colors: Colors) {
        let running = self.job.is_some();
        let clicked = rtl_row(ui, ROW_HEIGHT, |ui| {
            let update = button("تحديث وإعادة التشغيل", ui.available_width(), ROW_HEIGHT)
                .fill(colors.selected)
                .stroke(Stroke::new(1.0, colors.accent));
            ui.add_enabled(!running, update)
                .on_disabled_hover_text(rtl_words("يمكنك التحديث بعد انتهاء ترتيب القطع"))
                .clicked()
        });
        if clicked && self.updates.restart() {
            self.save_settings();
            self.save_session();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(message) = self.updates.restart_error {
            text(ui, message, colors.alert);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
        ]
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn update_action_appears_above_nesting_when_a_package_is_ready() {
        use crate::updates::Status;

        let ctx = egui::Context::default();
        super::super::install_arabic_font(&ctx);
        let screen_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(850.0, 650.0));
        let label = rtl_words("تحديث وإعادة التشغيل");
        let nest_label = rtl_words("ابدأ الترتيب");
        let mut state = GuiState::default();
        for status in [Status::Checking, Status::Ready] {
            state.updates.status = status;
            let output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() },
                |ui| state.show_sidebar(ui),
            );
            let text_bounds = |caption: &str| {
                output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == caption => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
            };
            let action = text_bounds(&label);
            assert_eq!(action.is_some(), status == Status::Ready);
            if let Some(bounds) = action {
                assert!(bounds.bottom() < text_bounds(&nest_label).unwrap().top());
            }
        }
    }

    #[test]
    fn theme_and_switch_controls_respond_in_both_modes() {
        let ctx = egui::Context::default();
        super::super::install_arabic_font(&ctx);
        let mut dark = true;
        let mut enabled = false;
        let render = |events, dark: &mut bool, enabled: &mut bool| {
            let mut centers = (egui::Pos2::ZERO, egui::Pos2::ZERO);
            let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                Colors::new(*dark).apply(ui);
                centers.0 = theme_button(ui, dark).rect.center();
                centers.1 = toggle(ui, Colors::new(*dark), enabled, "استخدام الفتحات", "").rect.center();
            });
            output.textures_delta.clear();
            let switch_title = rtl_words("استخدام الفتحات");
            let label_left = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == switch_title => {
                    Some(text.visual_bounding_rect().left())
                }
                _ => None,
            }).unwrap();
            let track_right = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(track) if track.rect.size() == Vec2::new(40.0, 22.0) => {
                    Some(track.rect.right())
                }
                _ => None,
            }).unwrap();
            assert!(track_right < label_left, "the switch follows its label from right to left");
            centers
        };
        let (theme, switch) = render(Vec::new(), &mut dark, &mut enabled);
        render(click(theme), &mut dark, &mut enabled);
        assert!(!dark);
        render(click(switch), &mut dark, &mut enabled);
        assert!(enabled);
        render(click(theme), &mut dark, &mut enabled);
        assert!(dark);
        render(click(switch), &mut dark, &mut enabled);
        assert!(!enabled);
    }

    #[test]
    fn about_dialog_shows_the_source_license_and_designer_link() {
        let ctx = egui::Context::default();
        super::super::install_arabic_font(&ctx);
        let mut state = GuiState { show_about: true, ..GuiState::default() };
        let mut render = |events| ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(820.0, 650.0))),
                events,
                ..Default::default()
            },
            |ui| state.show_about_dialog(ui.ctx()),
        );
        // Egui sizes the modal in its first frame before painting its contents.
        render(Vec::new()).textures_delta.clear();
        let mut output = render(Vec::new());
        output.textures_delta.clear();
        let labels: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        }).collect();
        for expected in ["Apache-2.0", "SVGnest", env!("CARGO_PKG_VERSION")] {
            assert!(labels.contains(&expected), "missing {expected} in {labels:?}");
        }
        for (label, url) in [
            (rtl_words("حسنين الخفاجي"), "https://github.com/hassanein-al-kafaji"),
            ("SVGnest".to_owned(), "https://github.com/Jack000/SVGnest"),
        ] {
            let mut current = render(vec![egui::Event::PointerGone]);
            current.textures_delta.clear();
            let pos = current.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.visual_bounding_rect().center()),
                _ => None,
            }).expect("the About link is visible");
            render(vec![egui::Event::PointerMoved(pos)]).textures_delta.clear();
            let mut clicked = render(click(pos));
            clicked.textures_delta.clear();
            assert!(clicked.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::OpenUrl(link) if link.url == url)
            }), "the {label} link should open {url}");
        }
        assert!(state.show_about, "opening a link keeps the dialog open");
    }

    #[test]
    fn about_dialog_close_stays_visible_on_small_windows() {
        let ctx = egui::Context::default();
        super::super::install_arabic_font(&ctx);
        let mut state = GuiState { show_about: true, ..GuiState::default() };
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(260.0, 190.0));
        let mut render = |events| ctx.run_ui(
            egui::RawInput { screen_rect: Some(viewport), events, ..Default::default() },
            |ui| state.show_about_dialog(ui.ctx()),
        );
        render(Vec::new()).textures_delta.clear();
        let mut output = render(Vec::new());
        output.textures_delta.clear();
        let close_position = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == "إغلاق"
                    && viewport.contains_rect(text.visual_bounding_rect())
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()) => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        }).expect("the modal's close button must fit the viewport");
        render(click(close_position)).textures_delta.clear();
        assert!(!state.show_about);
    }

    #[test]
    fn previews_each_setting_when_hovered_and_keeps_the_last_example() {
        let ctx = egui::Context::default();
        super::super::install_arabic_font(&ctx);
        let mut state = GuiState { sidebar_tab: SidebarTab::Settings, ..GuiState::default() };
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(860.0, 1050.0));
        let mut render = |event| {
            let mut output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen_rect), events: vec![event], ..Default::default() },
                |ui| state.show_sidebar(ui),
            );
            output.textures_delta.clear();
            output.shapes.into_iter().filter_map(|shape| match shape.shape {
                egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.visual_bounding_rect())),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let labels = render(egui::Event::PointerGone);
        let cases = [
            (Setting::Spacing, "الحد الأدنى للفجوة بين القطع"),
            (Setting::Kerf, "عرض المادة التي يزيلها الشعاع"),
            (Setting::Curve, "زيادة السماحية تقلّل مقاطع المنحنى"),
            (Setting::Merge, "الحافة المتطابقة تتحول إلى مسار واحد"),
            (Setting::Population, "عدد المرشّحين في الجيل الواحد"),
            (Setting::Generations, "عدد جولات التحسين بعد البداية"),
            (Setting::Mutation, "فرصة تغيير ترتيب القطع أو دورانها"),
        ];
        for (setting, caption) in cases {
            let title = rtl_words(setting.title());
            let pos = labels.iter().find(|(label, _)| *label == title).unwrap().1.center();
            let texts = render(egui::Event::PointerMoved(pos));
            let caption = rtl_words(caption);
            assert!(texts.iter().any(|(label, bounds)| *label == caption && bounds.top() > pos.y), "{setting:?}");
        }
        let last = rtl_words(cases.last().unwrap().1);
        assert!(render(egui::Event::PointerGone).iter().any(|(label, _)| *label == last));
    }

    #[test]
    fn direction_and_sheet_controls_belong_to_the_pieces_tab() {
        let labels = ["اتجاه القطع", "اتجاه التجميع", "أفقي", "عمودي", "حر", "مقاس الورقة", "عدد النسخ لكل قطعة"]
            .map(rtl_words);
        for (tab, expected) in [(SidebarTab::Pieces, true), (SidebarTab::Settings, false)] {
            let ctx = egui::Context::default();
            super::super::install_arabic_font(&ctx);
            let mut state = GuiState { sidebar_tab: tab, ..GuiState::default() };
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(850.0, 1550.0))),
                    ..Default::default()
                },
                |ui| state.show_sidebar(ui),
            );
            output.textures_delta.clear();
            for label in &labels {
                let shown = output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
                });
                assert_eq!(shown, expected, "{tab:?}: {label}");
            }
            for label in ["الورقة", "ملف الورقة", "اختيار ملف"].map(rtl_words) {
                assert!(!output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
                }), "{tab:?}: {label}");
            }
        }
    }

    #[test]
    fn editing_actions_reflow_and_stay_inside_the_available_width() {
        let actions = ["تدوير 90°", "عكس", "تكرار", "حذف"].map(rtl_words);
        for (width, expected_rows) in [(242.0, 2), (332.0, 1)] {
            let ctx = egui::Context::default();
            super::super::install_arabic_font(&ctx);
            let colors = Colors::new(true);
            let mut state = GuiState::default();
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(width, 260.0));
            let mut output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(viewport), ..Default::default() },
                |ui| {
                    colors.apply(ui);
                    state.sidebar_edit(ui, colors);
                },
            );
            output.textures_delta.clear();
            let mut positions = Vec::new();
            for shape in output.shapes {
                if let egui::Shape::Text(text) = shape.shape {
                    if actions.iter().any(|label| label == text.galley.text()) {
                        let bounds = text.visual_bounding_rect();
                        assert!(viewport.contains_rect(bounds), "{} at {bounds:?}", text.galley.text());
                        positions.push(text.pos.y);
                    }
                }
            }
            assert_eq!(positions.len(), 4);
            positions.sort_by(f32::total_cmp);
            positions.dedup_by(|a, b| (*a - *b).abs() < 2.0);
            assert_eq!(positions.len(), expected_rows, "width {width}");
        }
    }
}
