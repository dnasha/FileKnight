//! Colours, visuals and small reusable widgets for the medieval look.
//!
//! Two palettes: a candle-lit dark one and a parchment light one. Colours are
//! functions so every page follows the current choice.

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};
use fk_hydra::{Health, HeadStatus};
use std::sync::atomic::{AtomicBool, Ordering};

static LIGHT: AtomicBool = AtomicBool::new(false);

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

macro_rules! palette {
    ($($name:ident: $dark:expr, $light:expr;)*) => {
        $(pub fn $name() -> Color32 { if is_light() { $light } else { $dark } })*
    };
}

palette! {
    bg:        rgb(0x17, 0x14, 0x12), rgb(0xe6, 0xdb, 0xc4);
    panel:     rgb(0x1f, 0x1b, 0x18), rgb(0xf3, 0xeb, 0xda);
    card_fill: rgb(0x2a, 0x24, 0x1f), rgb(0xfc, 0xf7, 0xec);
    card_hi:   rgb(0x33, 0x2c, 0x25), rgb(0xef, 0xe4, 0xcd);
    border:    rgb(0x4a, 0x3f, 0x33), rgb(0xcf, 0xbe, 0x9c);
    ink:       rgb(0xec, 0xe1, 0xc9), rgb(0x2e, 0x24, 0x1a);
    ink_dim:   rgb(0xa8, 0x9c, 0x86), rgb(0x6f, 0x61, 0x4e);
    gold:      rgb(0xd8, 0xaa, 0x4f), rgb(0x9a, 0x6a, 0x12);
    gold_dark: rgb(0x8c, 0x6a, 0x2a), rgb(0xd9, 0xb3, 0x62);
    green:     rgb(0x6f, 0xb8, 0x6a), rgb(0x3d, 0x8a, 0x3a);
    amber:     rgb(0xe0, 0xb0, 0x4a), rgb(0xa8, 0x72, 0x0c);
    orange:    rgb(0xe0, 0x84, 0x3c), rgb(0xc0, 0x5a, 0x16);
    red:       rgb(0xd5, 0x4a, 0x40), rgb(0xb8, 0x30, 0x2a);
    slate:     rgb(0x86, 0x9c, 0xb4), rgb(0x4c, 0x67, 0x86);
    grey:      rgb(0x7a, 0x76, 0x70), rgb(0x8a, 0x84, 0x7c);
    // Widget fills.
    w_idle:    rgb(0x3b, 0x33, 0x2b), rgb(0xe8, 0xdc, 0xc2);
    w_hover:   rgb(0x4d, 0x42, 0x36), rgb(0xdf, 0xcf, 0xae);
    w_active:  rgb(0x5e, 0x50, 0x40), rgb(0xd4, 0xc0, 0x98);
    // Key numbers (space to reclaim).
    highlight: rgb(0xff, 0xc8, 0x57), rgb(0x7a, 0x48, 0x00);
    // Text drawn on a gold fill.
    on_gold:   rgb(0x1d, 0x16, 0x0c), rgb(0xff, 0xfb, 0xf0);
}

// Art colours that read on either background.
pub const CRIMSON: Color32 = rgb(0xa8, 0x32, 0x3e);
pub const STONE: Color32 = rgb(0x8b, 0x84, 0x7a);
pub const STONE_DARK: Color32 = rgb(0x5f, 0x59, 0x52);
pub const STONE_LIGHT: Color32 = rgb(0xa9, 0xa2, 0x96);
pub const BANNER_GOLD: Color32 = rgb(0xd8, 0xaa, 0x4f);

pub fn health_color(h: Option<Health>) -> Color32 {
    match h {
        Some(Health::Healthy) => green(),
        Some(Health::Stale) => amber(),
        Some(Health::NeverBackedUp) | None => slate(),
        Some(Health::Degraded) => orange(),
        Some(Health::Offline) => grey(),
        Some(Health::Critical) => red(),
    }
}

pub fn head_color(s: HeadStatus) -> Color32 {
    match s {
        HeadStatus::Healthy => green(),
        HeadStatus::Wounded => orange(),
        HeadStatus::Empty => slate(),
        HeadStatus::Offline => grey(),
    }
}

/// Switch palettes and restyle egui to match.
pub fn apply(ctx: &egui::Context, light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = panel();
    v.window_fill = card_fill();
    v.extreme_bg_color = if light { rgb(0xff, 0xfd, 0xf7) } else { bg() };
    v.faint_bg_color = card_hi();
    v.override_text_color = Some(ink());
    v.hyperlink_color = gold();
    v.selection.bg_fill = gold_dark();
    v.selection.stroke = Stroke::new(1.0, gold());
    v.window_stroke = Stroke::new(1.0, border());
    v.window_corner_radius = CornerRadius::same(10);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = card_fill();
    w.noninteractive.bg_stroke = Stroke::new(1.0, border());
    w.noninteractive.fg_stroke = Stroke::new(1.0, ink());
    for (s, fill, stroke) in [
        (&mut w.inactive, w_idle(), border()),
        (&mut w.hovered, w_hover(), gold_dark()),
        (&mut w.active, w_active(), gold()),
    ] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.bg_stroke = Stroke::new(1.0, stroke);
        s.fg_stroke = Stroke::new(1.0, ink());
    }
    for s in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = CornerRadius::same(6);
    }
    ctx.set_visuals_of(egui::Theme::Dark, v.clone());
    ctx.set_visuals_of(egui::Theme::Light, v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 26.0;
        use egui::{FontId, TextStyle::*};
        s.text_styles.insert(Body, FontId::proportional(14.5));
        s.text_styles.insert(Button, FontId::proportional(14.5));
        s.text_styles.insert(Small, FontId::proportional(12.0));
        s.text_styles.insert(Heading, FontId::proportional(24.0));
        s.text_styles.insert(Monospace, FontId::monospace(13.0));
    });
}

// The choice is a one-word file in the data folder.
fn pref_path() -> std::path::PathBuf {
    fk_core::paths::data_dir().join("ui-theme")
}

pub fn load_light_pref() -> bool {
    std::fs::read_to_string(pref_path()).map(|s| s.trim() == "light").unwrap_or(false)
}

pub fn save_light_pref(light: bool) {
    let _ = fk_core::fsutil::atomic_write(&pref_path(), if light { b"light" } else { b"dark" });
}

/// Text drawn twice, a hair apart, for a heavier weight than the font has.
pub fn bold_label(ui: &mut Ui, text: &str, size: f32, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(size), color);
    let (r, resp) = ui.allocate_exact_size(galley.size() + egui::vec2(1.0, 0.0), egui::Sense::hover());
    ui.painter().galley(r.min, galley.clone(), color);
    ui.painter().galley(r.min + egui::vec2(0.8, 0.0), galley, color);
    resp
}

pub fn card() -> Frame {
    Frame::new()
        .fill(card_fill())
        .stroke(Stroke::new(1.0, border()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

pub fn title(text: &str) -> RichText {
    RichText::new(text).size(28.0).color(gold()).strong()
}

pub fn section(text: &str) -> RichText {
    RichText::new(text.to_uppercase()).size(13.0).color(gold()).strong()
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(ink_dim())
}

/// A rounded coloured pill with a label.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.18))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.8)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).size(12.5).strong());
        });
}

pub fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(on_gold()).strong())
            .fill(gold())
            .stroke(Stroke::new(1.0, gold_dark())),
    )
}

pub fn danger_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(rgb(0xff, 0xf4, 0xe8))).fill(CRIMSON.gamma_multiply(if is_light() { 1.0 } else { 0.7 })))
}

/// "5 min ago", "2 days ago"…
pub fn ago(t: chrono::DateTime<chrono::Utc>) -> String {
    let s = (chrono::Utc::now() - t).num_seconds().max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub fn local_time(t: chrono::DateTime<chrono::Utc>) -> String {
    t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()
}
