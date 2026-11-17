// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The kit's controls, after KitControls.swift and Theme.swift: buttons in
//! four kinds and two sizes, switches, segmented controls, pickers, text
//! fields, tags, progress, keycaps, cards, and the form layout of headed
//! sections of rows. Drawn with the painter so they look the same as the
//! Mac's rather than like stock egui.

use super::theme::{self, alpha, fonts, mix, p, radius, space};
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Destructive,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Regular,
    Small,
}

fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, Color32::WHITE).size().x)
}

/// A kit button. One primary per screen.
pub fn button_kind(ui: &mut Ui, label: &str, kind: Kind, size: Size, enabled: bool) -> Response {
    let pal = p();
    let (font, pad, height) = match size {
        Size::Regular => (fonts::medium(), 14.0, 30.0),
        Size::Small => (egui::FontId::new(12.0, fonts::semibold()), 10.0, 24.0),
    };
    let width = text_width(ui, label, font.clone()) + pad * 2.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    if ui.is_rect_visible(rect) {
        let (fg, mut bg, border) = match kind {
            Kind::Primary => (pal.on_accent, pal.accent, Color32::TRANSPARENT),
            Kind::Secondary => (pal.text, pal.raised, pal.line),
            Kind::Destructive => (pal.critical, pal.raised, pal.line),
        };
        if enabled && response.is_pointer_button_down_on() {
            bg = if kind == Kind::Primary {
                mix(bg, pal.page, 0.25)
            } else {
                mix(if bg == Color32::TRANSPARENT { pal.page } else { bg }, pal.text, 0.12)
            };
        } else if enabled && response.hovered() {
            bg = if kind == Kind::Primary {
                mix(bg, pal.page, 0.12)
            } else {
                mix(if bg == Color32::TRANSPARENT { pal.page } else { bg }, pal.text, 0.06)
            };
        }
        let fg = if enabled { fg } else { alpha(fg, 0.4) };
        let corner = CornerRadius::same(radius::SMALL);
        ui.painter().rect_filled(rect, corner, bg);
        if border != Color32::TRANSPARENT {
            ui.painter().rect_stroke(rect, corner, Stroke::new(1.0, border), StrokeKind::Inside);
        }
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

pub fn button(ui: &mut Ui, label: &str) -> Response {
    button_kind(ui, label, Kind::Secondary, Size::Regular, true)
}

pub fn primary(ui: &mut Ui, label: &str) -> Response {
    button_kind(ui, label, Kind::Primary, Size::Regular, true)
}

/// A small icon-only button, quiet until hovered.
pub fn icon_button(ui: &mut Ui, glyph: &str, tip: &str) -> Response {
    let pal = p();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(radius::SMALL), alpha(pal.text, 0.07));
    }
    let color = if response.hovered() { pal.text } else { pal.text_faint };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, fonts::icon(12.0), color);
    response.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A link-style button: plain text in the soft colour.
pub fn text_link(ui: &mut Ui, label: &str) -> Response {
    let pal = p();
    let font = fonts::support();
    let size = Vec2::new(text_width(ui, label, font.clone()), 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let color = if response.hovered() { pal.text } else { pal.text_soft };
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, label, font, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A switch: takes effect at once. Returns true when it changed.
pub fn switch(ui: &mut Ui, on: &mut bool, enabled: bool) -> bool {
    let pal = p();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(34.0, 20.0), if enabled { Sense::click() } else { Sense::hover() });
    let mut changed = false;
    if enabled && response.clicked() {
        *on = !*on;
        changed = true;
    }
    let how_on = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let track = mix(mix(pal.line, pal.sunk, 0.2), pal.accent, how_on);
    let track = if enabled { track } else { alpha(track, 0.4) };
    ui.painter().rect_filled(rect, CornerRadius::same(10), track);
    let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), how_on);
    let knob = if pal.dark && how_on > 0.5 { pal.on_accent } else { Color32::WHITE };
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, knob);
    if !pal.dark {
        ui.painter().circle_stroke(egui::pos2(x, rect.center().y), 8.0, Stroke::new(0.5, alpha(Color32::BLACK, 0.12)));
    }
    changed
}

/// A checkbox for a cell of a grid: takes effect at once. Returns true
/// when it changed. `tip` says what it does, for the mouse and screen readers.
pub fn checkbox(ui: &mut Ui, on: &mut bool, tip: &str) -> bool {
    let pal = p();
    let glyph = if *on { theme::icon::CHECKBOX_ON } else { theme::icon::CHECKBOX };
    let tint = if *on { pal.accent } else { pal.text_soft };
    let response = ui.add(egui::Label::new(egui::RichText::new(glyph).font(fonts::icon(16.0)).color(tint)).sense(Sense::click()));
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, tip));
    if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        *on = !*on;
        return true;
    }
    false
}

/// One choice among many. Returns true when it changed.
pub fn picker(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    value: &mut String,
    options: &[(String, String)],
    width: f32,
) -> bool {
    let selected = options.iter().find(|(k, _)| k == value).map(|(_, l)| l.clone()).unwrap_or_else(|| value.clone());
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).width(width).selected_text(selected).show_ui(ui, |ui| {
        for (key, label) in options {
            if ui.selectable_label(value == key, label).clicked() && value != key {
                *value = key.clone();
                changed = true;
            }
        }
    });
    changed
}

pub fn options(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// A one-line text field.
pub fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let pal = p();
    let frame = egui::Frame::new()
        .fill(pal.raised)
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(radius::SMALL))
        .inner_margin(egui::Margin::symmetric(10, 6));
    frame
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(text).hint_text(hint).frame(egui::Frame::NONE).desired_width(width - 20.0).font(fonts::body()),
            )
        })
        .inner
}

pub fn secret_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let pal = p();
    egui::Frame::new()
        .fill(pal.raised)
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(radius::SMALL))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(text).hint_text(hint).password(true).frame(egui::Frame::NONE).desired_width(width - 20.0))
        })
        .inner
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TagKind {
    Good,
    Warning,
    Critical,
    Neutral,
}

/// A two-word state with an icon. Colour never works alone.
pub fn tag(ui: &mut Ui, text: &str, kind: TagKind) {
    let pal = p();
    let (color, glyph) = match kind {
        TagKind::Good => (pal.good, theme::icon::CHECK),
        TagKind::Warning => (pal.warning, "!"),
        TagKind::Critical => (pal.critical, theme::icon::CLOSE),
        TagKind::Neutral => (pal.text_soft, "•"),
    };
    let font = egui::FontId::new(12.0, fonts::semibold());
    let width = text_width(ui, text, font.clone()) + 16.0 + 14.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(11), alpha(color, 0.12));
    let glyph_font = if glyph.len() > 2 { fonts::icon(9.0) } else { egui::FontId::new(11.0, fonts::bold()) };
    ui.painter().text(egui::pos2(rect.left() + 13.0, rect.center().y), Align2::CENTER_CENTER, glyph, glyph_font, color);
    ui.painter().text(egui::pos2(rect.left() + 22.0, rect.center().y), Align2::LEFT_CENTER, text, font, color);
}

/// How far along, 0…1.
pub fn progress(ui: &mut Ui, value: f32, width: f32) {
    let pal = p();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(3), alpha(pal.text, 0.1));
    let mut fill = rect;
    fill.set_width(width * value.clamp(0.0, 1.0));
    ui.painter().rect_filled(fill, CornerRadius::same(3), pal.accent);
}

/// A microphone level, green until it's close to clipping.
pub fn level_meter(ui: &mut Ui, level: f32) {
    let pal = p();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(180.0, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(3), alpha(pal.text_soft, 0.2));
    let mut fill = rect;
    fill.set_width((180.0 * level).max(4.0));
    ui.painter().rect_filled(fill, CornerRadius::same(3), if level > 0.85 { pal.warning } else { pal.good });
}

/// A key as it looks on the keyboard.
pub fn keycap(ui: &mut Ui, label: &str, size: f32) {
    let pal = p();
    let font = egui::FontId::new(size, fonts::semibold());
    let width = (text_width(ui, label, font.clone()) + size * 1.1).max(size * 2.0);
    let height = size * 1.5;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height + 1.0), Sense::hover());
    let cap = Rect::from_min_size(rect.min, Vec2::new(width, height));
    let corner = CornerRadius::same((size * 0.42) as u8);
    ui.painter().rect_filled(cap.translate(Vec2::new(0.0, 1.0)), corner, alpha(Color32::BLACK, 0.08));
    ui.painter().rect_filled(cap, corner, pal.raised);
    ui.painter().rect_stroke(cap, corner, Stroke::new(1.0, pal.line), StrokeKind::Inside);
    ui.painter().text(cap.center(), Align2::CENTER_CENTER, label, font, pal.text);
}

/// A coloured dot, for status lines.
pub fn dot(ui: &mut Ui, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
}

pub fn glyph(ui: &mut Ui, glyph: &str, size: f32, color: Color32) -> Response {
    ui.label(egui::RichText::new(glyph).font(fonts::icon(size)).color(color))
}

/// Text in the support style, soft.
pub fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(fonts::support()).color(p().text_soft)).wrap());
}

pub fn colored_note(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(fonts::support()).color(color)).wrap());
}

pub fn body(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(fonts::body()).color(p().text)).wrap());
}

pub fn soft(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(fonts::body()).color(p().text_soft)).wrap());
}

pub fn medium(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(fonts::medium()).color(p().text)).wrap());
}

pub fn heading(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(fonts::heading()).color(p().text));
}

/// "Not available on Windows yet", for a row whose feature isn't ported.
pub const NOT_ON_WINDOWS: &str = "Not available on Windows yet.";

/// A quiet rounded panel on the page.
pub fn card<R>(ui: &mut Ui, padding: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let pal = p();
    egui::Frame::new()
        .fill(pal.raised)
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(radius::MEDIUM))
        .inner_margin(egui::Margin::same(padding as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A settings page: headed sections down one column.
pub fn form(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(space::S);
        let width = ui.available_width().min(theme::PAGE_WIDTH + theme::GUTTER * 2.0);
        ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::Min), |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin { left: theme::GUTTER as i8, right: theme::GUTTER as i8, top: 0, bottom: space::XL as i8 })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::XL;
                    add(ui);
                });
        });
    });
}

/// The rows of one section, separated by hairlines.
pub struct Rows<'a> {
    ui: &'a mut Ui,
    count: usize,
}

impl Rows<'_> {
    /// A row holding whatever `add` draws, padded like a KitRow.
    pub fn row<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        let pal = p();
        if self.count > 0 {
            let (rect, _) = self.ui.allocate_exact_size(Vec2::new(self.ui.available_width(), 1.0), Sense::hover());
            self.ui.painter().rect_filled(
                Rect::from_min_max(egui::pos2(rect.left() + space::L, rect.top()), rect.max),
                CornerRadius::ZERO,
                pal.line,
            );
        }
        self.count += 1;
        egui::Frame::new()
            .inner_margin(egui::Margin { left: space::L as i8, right: space::L as i8, top: 11, bottom: 11 })
            .show(self.ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(24.0);
                add(ui)
            })
            .inner
    }

    /// Label on the left, a control on the right.
    pub fn labeled<R>(&mut self, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.row(|ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(label).font(fonts::body()).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), add).inner
            })
            .inner
        })
    }

    /// A switch row. Returns true when it changed.
    pub fn toggle(&mut self, label: &str, on: &mut bool) -> bool {
        self.labeled(label, |ui| switch(ui, on, true))
    }

    pub fn toggle_enabled(&mut self, label: &str, on: &mut bool, enabled: bool) -> bool {
        self.row(|ui| {
            ui.horizontal(|ui| {
                let color = if enabled { p().text } else { p().text_faint };
                ui.label(egui::RichText::new(label).font(fonts::body()).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| switch(ui, on, enabled)).inner
            })
            .inner
        })
    }

    /// A picker row. Returns true when it changed.
    pub fn picker(&mut self, label: &str, value: &mut String, options: &[(String, String)], width: f32) -> bool {
        let id = label.to_string();
        self.labeled(label, |ui| picker(ui, id, value, options, width))
    }

    pub fn value(&mut self, label: &str, value: &str) {
        self.labeled(label, |ui| {
            ui.label(egui::RichText::new(value).font(fonts::body()).color(p().text_soft));
        });
    }

    /// Support text in a row of its own.
    pub fn note(&mut self, text: &str) {
        self.row(|ui| note(ui, text));
    }

    /// A row for something Windows can't do yet: the label, dimmed, with why.
    pub fn unavailable(&mut self, label: &str) {
        self.unavailable_because(label, NOT_ON_WINDOWS);
    }

    /// A row for something that can't work here, dimmed, with the reason.
    pub fn unavailable_because(&mut self, label: &str, why: &str) {
        self.row(|ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(label).font(fonts::body()).color(p().text_faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(egui::RichText::new(why).font(fonts::support()).color(p().text_faint));
                });
            });
        });
    }
}

/// A headed group of rows, KitSection.
pub fn section(ui: &mut Ui, title: Option<&str>, add: impl FnOnce(&mut Rows)) {
    let pal = p();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = space::S;
        if let Some(title) = title {
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                heading(ui, title);
            });
        }
        egui::Frame::new().fill(pal.raised).stroke(Stroke::new(1.0, pal.line)).corner_radius(CornerRadius::same(radius::MEDIUM)).show(
            ui,
            |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut rows = Rows { ui, count: 0 };
                add(&mut rows);
            },
        );
    });
}

/// A page's title and subtitle, as `Page` draws them.
pub fn page_header(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    egui::Frame::new()
        .inner_margin(egui::Margin { left: theme::GUTTER as i8, right: theme::GUTTER as i8, top: theme::PANEL_INSET as i8, bottom: 10 })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(egui::RichText::new(title).font(fonts::title()).color(p().text));
            if let Some(subtitle) = subtitle {
                ui.add(egui::Label::new(egui::RichText::new(subtitle).font(fonts::support()).color(p().text_soft)).wrap());
            }
        });
}
