// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The design kit's tokens, from DesignKit.swift and docs/design-kit.md:
//! the Ink skin's colours in light and dark, the type roles, the spacing
//! scale and the corner radii. Views ask for roles (`p().raised`), never
//! for hex values, so the look can be changed here in one place.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::cell::Cell;
use std::sync::Arc;

/// The whole skin, as DesignKit.swift defines it, used or not.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    /// The window, behind everything.
    pub page: Color32,
    /// The sidebar, wells, code.
    pub sunk: Color32,
    /// Cards, controls, anything sitting on the page.
    pub raised: Color32,
    pub text: Color32,
    pub text_soft: Color32,
    pub text_faint: Color32,
    /// Card edges and dividers, 1 point.
    pub line: Color32,
    /// The selected row, the main button, focus. In Ink, the text colour.
    pub accent: Color32,
    pub on_accent: Color32,
    pub highlight: Color32,
    pub good: Color32,
    pub warning: Color32,
    pub critical: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const LIGHT: Palette = Palette {
    dark: false,
    page: hex(0xfafafa),
    sunk: hex(0xf1f1f2),
    raised: hex(0xffffff),
    text: hex(0x111113),
    text_soft: hex(0x4a4a50),
    text_faint: hex(0x6b6b72),
    line: hex(0xdedee2),
    accent: hex(0x111113),
    on_accent: hex(0xffffff),
    highlight: hex(0xfff1c2),
    good: hex(0x17734b),
    warning: hex(0x955800),
    critical: hex(0xc0392b),
};

pub const DARK: Palette = Palette {
    dark: true,
    page: hex(0x131315),
    sunk: hex(0x0c0c0d),
    raised: hex(0x1c1c1f),
    text: hex(0xf2f2f3),
    text_soft: hex(0xb5b5bb),
    text_faint: hex(0x8c8c93),
    line: hex(0x2c2c31),
    accent: hex(0xf2f2f3),
    on_accent: hex(0x111113),
    highlight: hex(0x3a2f1a),
    good: hex(0x3fbf88),
    warning: hex(0xe0a13a),
    critical: hex(0xef6b5e),
};

thread_local! {
    static CURRENT: Cell<Palette> = const { Cell::new(LIGHT) };
}

/// The palette for this frame.
pub fn p() -> Palette {
    CURRENT.with(Cell::get)
}

pub fn set(palette: Palette) {
    CURRENT.with(|c| c.set(palette));
}

/// `color` at `opacity`, for washes like the selected row's.
pub fn alpha(color: Color32, opacity: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (opacity * 255.0) as u8)
}

/// The whole scale, used or not.
#[allow(dead_code)]
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 36.0;
}

pub mod radius {
    pub const SMALL: u8 = 6;
    pub const MEDIUM: u8 = 10;
    pub const LARGE: u8 = 14;
}

/// Pages are a single column this wide, centred when the window is wider.
pub const PAGE_WIDTH: f32 = 600.0;
pub const GUTTER: f32 = 20.0;
pub const SIDEBAR_WIDTH: f32 = 208.0;
pub const SETTINGS_SIDEBAR_WIDTH: f32 = 190.0;
/// Space above a page's title inside the main window's panel.
pub const PANEL_INSET: f32 = 22.0;
/// The gap between the main window's panel and the window's edge.
pub const PANEL_MARGIN: f32 = 8.0;

/// The type roles. Segoe UI stands in for San Francisco.
pub mod fonts {
    use super::*;

    pub fn semibold() -> FontFamily {
        FontFamily::Name("semibold".into())
    }

    pub fn bold() -> FontFamily {
        FontFamily::Name("bold".into())
    }

    pub fn icons() -> FontFamily {
        FontFamily::Name("icons".into())
    }

    /// The one big line on a page.
    pub fn display() -> FontId {
        FontId::new(30.0, bold())
    }
    /// A page's title.
    pub fn title() -> FontId {
        FontId::new(24.0, bold())
    }
    /// A figure to read at a glance.
    pub fn stat() -> FontId {
        FontId::new(26.0, bold())
    }
    /// The label above a group of rows.
    pub fn heading() -> FontId {
        FontId::new(13.0, semibold())
    }
    pub fn body() -> FontId {
        FontId::new(13.0, FontFamily::Proportional)
    }
    pub fn medium() -> FontId {
        FontId::new(13.0, semibold())
    }
    /// The line under a row's main line.
    pub fn support() -> FontId {
        FontId::new(12.0, FontFamily::Proportional)
    }
    pub fn caption() -> FontId {
        FontId::new(11.0, FontFamily::Proportional)
    }
    pub fn mono() -> FontId {
        FontId::new(12.0, FontFamily::Monospace)
    }
    pub fn icon(size: f32) -> FontId {
        FontId::new(size, icons())
    }
}

/// Segoe UI and the Segoe icon font from Windows' Fonts folder, with
/// egui's own fonts behind them for anything missing.
pub fn install_fonts(ctx: &egui::Context) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let dir = std::path::Path::new(&windir).join("Fonts");
    let mut defs = FontDefinitions::default();
    let mut load = |key: &str, files: &[&str]| -> bool {
        for file in files {
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                defs.font_data.insert(key.to_string(), Arc::new(FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let regular = load("segoe", &["segoeui.ttf"]);
    let semibold = load("segoe-semibold", &["seguisb.ttf", "segoeuib.ttf"]);
    let bold = load("segoe-bold", &["segoeuib.ttf"]);
    let icons = load("segoe-icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let symbols = load("segoe-symbol", &["seguisym.ttf"]);
    let mono = load("consolas", &["consola.ttf"]);

    let fallback: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let family = |name: Option<&str>| {
        let mut list: Vec<String> = name.map(|n| vec![n.to_string()]).unwrap_or_default();
        if symbols {
            list.push("segoe-symbol".into());
        }
        list.extend(fallback.iter().cloned());
        list
    };
    defs.families.insert(FontFamily::Proportional, family(regular.then_some("segoe")));
    defs.families.insert(fonts::semibold(), family(semibold.then_some("segoe-semibold").or(regular.then_some("segoe"))));
    defs.families.insert(fonts::bold(), family(bold.then_some("segoe-bold").or(regular.then_some("segoe"))));
    defs.families.insert(fonts::icons(), family(icons.then_some("segoe-icons")));
    if mono {
        defs.families.entry(FontFamily::Monospace).or_default().insert(0, "consolas".into());
    }
    ctx.set_fonts(defs);
}

/// egui's own widgets (text fields, the lists pickers open, scroll bars)
/// in the kit's colours and shapes.
pub fn style(ctx: &egui::Context, palette: Palette) {
    let mut visuals = if palette.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = palette.page;
    visuals.window_fill = palette.raised;
    visuals.extreme_bg_color = palette.raised;
    visuals.faint_bg_color = palette.sunk;
    visuals.override_text_color = Some(palette.text);
    visuals.hyperlink_color = palette.text;
    visuals.selection.bg_fill = alpha(palette.accent, 0.18);
    visuals.selection.stroke = egui::Stroke::new(1.0, palette.text);
    visuals.window_stroke = egui::Stroke::new(1.0, palette.line);
    visuals.window_corner_radius = egui::CornerRadius::same(radius::MEDIUM);
    visuals.menu_corner_radius = egui::CornerRadius::same(radius::MEDIUM);
    visuals.text_cursor.stroke = egui::Stroke::new(1.5, palette.text);
    for (state, fill) in [
        (&mut visuals.widgets.inactive, palette.raised),
        (&mut visuals.widgets.hovered, mix(palette.raised, palette.text, 0.05)),
        (&mut visuals.widgets.active, mix(palette.raised, palette.text, 0.1)),
        (&mut visuals.widgets.open, mix(palette.raised, palette.text, 0.05)),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = egui::Stroke::new(1.0, palette.line);
        state.fg_stroke = egui::Stroke::new(1.0, palette.text);
        state.corner_radius = egui::CornerRadius::same(radius::SMALL);
        state.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, palette.line);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, palette.text);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, mix(palette.line, palette.text, 0.3));
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, palette.text);
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(space::S, space::S);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        style.text_styles.insert(egui::TextStyle::Body, fonts::body());
        style.text_styles.insert(egui::TextStyle::Button, fonts::body());
        style.text_styles.insert(egui::TextStyle::Small, fonts::caption());
        style.text_styles.insert(egui::TextStyle::Heading, fonts::title());
        style.text_styles.insert(egui::TextStyle::Monospace, fonts::mono());
    });
}

/// Mix `b` into `a` by `t`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Segoe icon glyphs standing in for the Mac's SF Symbols.
#[allow(dead_code)]
pub mod icon {
    pub const HOME: &str = "\u{E80F}";
    pub const HISTORY: &str = "\u{E81C}";
    pub const RECORD: &str = "\u{E7C8}";
    pub const NOTE: &str = "\u{E70B}";
    pub const BOOK: &str = "\u{E82D}";
    pub const SNIPPET: &str = "\u{E8C1}";
    pub const STYLE: &str = "\u{E8D2}";
    pub const GEAR: &str = "\u{E713}";
    pub const MIC: &str = "\u{E720}";
    pub const WAND: &str = "\u{E945}";
    pub const WINDOW: &str = "\u{E737}";
    pub const PEOPLE: &str = "\u{E716}";
    pub const PUZZLE: &str = "\u{EA86}";
    pub const SPARKLE: &str = "\u{E9CE}";
    pub const PHONE: &str = "\u{E8EA}";
    pub const PERSON: &str = "\u{E77B}";
    pub const HAND: &str = "\u{E83D}";
    pub const SLIDERS: &str = "\u{E9E9}";
    pub const INFO: &str = "\u{E946}";
    pub const HELP: &str = "\u{E897}";
    pub const OUT: &str = "\u{E8A7}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CHECK_CIRCLE: &str = "\u{EC61}";
    pub const CIRCLE: &str = "\u{EA3A}";
    pub const CLOSE: &str = "\u{E711}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const SEARCH: &str = "\u{E721}";
    pub const COPY: &str = "\u{E8C8}";
    pub const DELETE: &str = "\u{E74D}";
    pub const ADD: &str = "\u{E710}";
    pub const REMOVE: &str = "\u{E738}";
    pub const LOCK: &str = "\u{E72E}";
    pub const UPLOAD: &str = "\u{E898}";
    pub const CALENDAR: &str = "\u{E787}";
    pub const PAUSE: &str = "\u{E769}";
    pub const KEYBOARD: &str = "\u{E765}";
    pub const TEXT: &str = "\u{E8D3}";
    pub const CHART: &str = "\u{E9D2}";
    pub const CHEVRON: &str = "\u{E70D}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const SUN: &str = "\u{E706}";
    pub const SHOW: &str = "\u{E7B3}";
    pub const HIDE: &str = "\u{ED1A}";
    pub const WAVE: &str = "\u{E995}";
    pub const CURSOR: &str = "\u{E8D2}";
    pub const PIN: &str = "\u{E718}";
    pub const UNPIN: &str = "\u{E77A}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const EDIT: &str = "\u{E70F}";
    pub const CHECKBOX: &str = "\u{E739}";
    pub const CHECKBOX_ON: &str = "\u{E73A}";
    pub const QUOTE: &str = "\u{E8BD}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const MORE: &str = "\u{E712}";
}
