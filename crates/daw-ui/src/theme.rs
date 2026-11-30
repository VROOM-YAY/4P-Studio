//! Studio color tokens, `.flstheme` adaptation, typography/visual configuration, and readouts.

use daw_core::{ColorRgba, FlStudioTheme};
use eframe::egui::{self, Color32, CornerRadius, Stroke, Style, Visuals};

// "4P Violet" palette, taken from the app icon: violet ring, cream flower, near-black body.
pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0B, 0x0A, 0x10);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x13, 0x12, 0x1A);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x1C, 0x1A, 0x26);
pub const BG_SURFACE_ALT: Color32 = Color32::from_rgb(0x26, 0x23, 0x33);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x33, 0x2E, 0x43);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF5, 0xF0, 0xF6);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0xA0, 0x98, 0xB2);
pub const ACCENT_PRIMARY: Color32 = Color32::from_rgb(0xCE, 0x79, 0xFF);
pub const ACCENT_SECONDARY: Color32 = Color32::from_rgb(0xFF, 0xE2, 0xD0);
pub const METER_LOW: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x9C);
pub const METER_MID: Color32 = Color32::from_rgb(0xF5, 0xB4, 0x3C);
pub const METER_CLIP: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x6D);

/// Dark text drawn on top of accent fills.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x14, 0x10, 0x1C);

/// Shared type scale so every panel uses the same few text sizes.
pub mod font {
    pub const TINY: f32 = 11.0;
    pub const SMALL: f32 = 12.0;
    pub const BODY: f32 = 13.5;
    pub const TITLE: f32 = 15.0;
    pub const HEADING: f32 = 17.0;
}

/// Shared control heights so buttons, combo boxes and value fields line up in a row.
pub const CONTROL_H: f32 = 32.0;
pub const CONTROL_H_SM: f32 = 24.0;

/// Runtime theme palette supporting both the default BandLab-inspired dark studio
/// tokens and imported FL Studio `.flstheme` palettes.
#[derive(Debug, Clone)]
pub struct StudioTheme {
    pub name: String,
    pub bg_canvas: Color32,
    pub bg_panel: Color32,
    pub bg_surface: Color32,
    pub bg_surface_alt: Color32,
    pub border_subtle: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub accent_primary: Color32,
    pub accent_secondary: Color32,
    pub step_even: Color32,
    pub step_odd: Color32,
    pub pl_grid_back: Color32,
    pub pr_grid_back: Color32,
    pub meter_stops: [Color32; 6],
    pub note_colors: [Color32; 16],
    pub light_mode: bool,
}

impl Default for StudioTheme {
    fn default() -> Self {
        Self::dark_default()
    }
}

impl StudioTheme {
    pub fn dark_default() -> Self {
        let mut note_colors = [ACCENT_SECONDARY; 16];
        for (i, c) in note_colors.iter_mut().enumerate() {
            *c = color32_from_core(daw_core::CHANNEL_PALETTE[i % daw_core::CHANNEL_PALETTE.len()]);
        }
        Self {
            name: "4P Violet".to_string(),
            bg_canvas: BG_CANVAS,
            bg_panel: BG_PANEL,
            bg_surface: BG_SURFACE,
            bg_surface_alt: BG_SURFACE_ALT,
            border_subtle: BORDER_SUBTLE,
            text_primary: TEXT_PRIMARY,
            text_muted: TEXT_MUTED,
            accent_primary: ACCENT_PRIMARY,
            accent_secondary: ACCENT_SECONDARY,
            step_even: BG_SURFACE,
            step_odd: BG_SURFACE_ALT,
            pl_grid_back: BG_CANVAS,
            pr_grid_back: BG_CANVAS,
            meter_stops: [
                METER_LOW,
                Color32::from_rgb(0x8B, 0xE0, 0x6E),
                Color32::from_rgb(0xD4, 0xD8, 0x4A),
                METER_MID,
                Color32::from_rgb(0xFF, 0x86, 0x4A),
                METER_CLIP,
            ],
            note_colors,
            light_mode: false,
        }
    }

    /// Maps an imported FL Studio `.flstheme` into the studio token set while keeping
    /// panel hierarchy and text contrast legible.
    pub fn from_fl_theme(name: impl Into<String>, fl: &FlStudioTheme) -> Self {
        let bg_panel = color32_from_core(fl.back_color);
        let pl_grid = color32_from_core(fl.pl_grid_back);
        let pr_grid = color32_from_core(fl.pr_grid_back);
        let step_even = color32_from_core(fl.step_even);
        let step_odd = color32_from_core(fl.step_odd);
        let text_primary = color32_from_core(fl.text_color);
        let text_muted = tint(text_primary, bg_panel, 0.38);
        let border_subtle = if fl.light_mode {
            tint(bg_panel, Color32::BLACK, 0.22)
        } else {
            tint(bg_panel, Color32::WHITE, 0.14)
        };
        let bg_surface = tint(bg_panel, step_even, 0.65);
        let bg_surface_alt = tint(bg_panel, step_odd, 0.75);

        let mut meter_stops = [METER_LOW; 6];
        for (i, c) in fl.meter.iter().enumerate() {
            meter_stops[i] = color32_from_core(*c);
        }

        let mut note_colors = [ACCENT_SECONDARY; 16];
        for (i, c) in fl.note_colors.iter().enumerate() {
            note_colors[i] = color32_from_core(*c);
        }

        Self {
            name: name.into(),
            bg_canvas: pl_grid,
            bg_panel,
            bg_surface,
            bg_surface_alt,
            border_subtle,
            text_primary,
            text_muted,
            accent_primary: color32_from_core(fl.highlight),
            accent_secondary: color32_from_core(fl.option),
            step_even,
            step_odd,
            pl_grid_back: pl_grid,
            pr_grid_back: pr_grid,
            meter_stops,
            note_colors,
            light_mode: fl.light_mode,
        }
    }
}

pub fn apply_studio_theme(ctx: &egui::Context, theme: &StudioTheme) {
    let mut visuals = if theme.light_mode {
        Visuals::light()
    } else {
        Visuals::dark()
    };

    visuals.window_fill = theme.bg_panel;
    visuals.panel_fill = theme.bg_panel;
    visuals.extreme_bg_color = theme.bg_canvas;
    visuals.faint_bg_color = theme.bg_surface;
    visuals.code_bg_color = theme.bg_canvas;
    visuals.override_text_color = Some(theme.text_primary);

    let radius = CornerRadius::same(6);
    visuals.widgets.noninteractive.bg_fill = theme.bg_surface;
    visuals.widgets.noninteractive.weak_bg_fill = theme.bg_panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, theme.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, theme.text_muted);
    visuals.widgets.noninteractive.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = theme.bg_surface;
    visuals.widgets.inactive.weak_bg_fill = theme.bg_surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, theme.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, theme.text_primary);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = theme.bg_surface_alt;
    visuals.widgets.hovered.weak_bg_fill = theme.bg_surface_alt;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, with_alpha(theme.accent_primary, 200));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, theme.text_primary);
    visuals.widgets.hovered.corner_radius = radius;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = tint(theme.bg_surface_alt, theme.accent_primary, 0.25);
    visuals.widgets.active.weak_bg_fill = tint(theme.bg_surface_alt, theme.accent_primary, 0.18);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, theme.accent_primary);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, theme.text_primary);
    visuals.widgets.active.corner_radius = radius;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = theme.bg_surface_alt;
    visuals.widgets.open.weak_bg_fill = theme.bg_surface_alt;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, theme.accent_primary);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, theme.text_primary);
    visuals.widgets.open.corner_radius = radius;

    visuals.selection.bg_fill = with_alpha(theme.accent_primary, 150);
    visuals.selection.stroke = Stroke::new(1.0_f32, theme.text_primary);
    visuals.hyperlink_color = theme.accent_primary;
    visuals.window_stroke = Stroke::new(1.0_f32, theme.border_subtle);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);

    let mut style: Style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(6.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 4.0);
    style.spacing.interact_size = egui::vec2(36.0, CONTROL_H_SM);
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 9.0;
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.window_margin = egui::Margin::same(14);
    for (text_style, font_id) in [
        (
            egui::TextStyle::Heading,
            egui::FontId::new(font::HEADING, egui::FontFamily::Name("bold".into())),
        ),
        (egui::TextStyle::Body, egui::FontId::proportional(font::BODY)),
        (egui::TextStyle::Button, egui::FontId::proportional(font::BODY)),
        (egui::TextStyle::Small, egui::FontId::proportional(font::SMALL)),
        (egui::TextStyle::Monospace, egui::FontId::monospace(font::BODY)),
    ] {
        style.text_styles.insert(text_style, font_id);
    }
    style.spacing.slider_width = 120.0;
    // Thin overlay scroll bars: never reserve a gutter next to the content.
    let mut scroll = egui::style::ScrollStyle::floating();
    scroll.floating_allocated_width = 0.0;
    scroll.dormant_handle_opacity = 0.45;
    scroll.dormant_background_opacity = 0.0;
    style.spacing.scroll = scroll;
    ctx.set_style(style);
}

/// Font for headings and emphasised labels (Segoe UI Bold when Windows provides it).
pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("bold".into()))
}

/// Uses Segoe UI for text when Windows has it and keeps the bundled fonts as fallback for
/// symbols. Always registers the "bold" family, so [`bold`] is safe to use everywhere.
pub fn install_studio_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let windows_fonts = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
        .join("Fonts");

    let mut regular_stack = fallback.clone();
    let mut bold_stack = fallback;
    if let Ok(bytes) = std::fs::read(windows_fonts.join("segoeui.ttf")) {
        fonts.font_data.insert(
            "segoe".into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes).tweak(segoe_tweak())),
        );
        regular_stack.insert(0, "segoe".into());
        bold_stack.insert(0, "segoe".into());
    }
    if let Ok(bytes) = std::fs::read(windows_fonts.join("segoeuib.ttf")) {
        fonts.font_data.insert(
            "segoe_bold".into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes).tweak(segoe_tweak())),
        );
        bold_stack.insert(0, "segoe_bold".into());
    }
    fonts.families.insert(egui::FontFamily::Proportional, regular_stack);
    fonts
        .families
        .insert(egui::FontFamily::Name("bold".into()), bold_stack);
    ctx.set_fonts(fonts);
}

/// No vertical nudge: measured on screen, egui already puts Segoe UI capitals on the middle of
/// a control (-0.07 left them 2 px high, +0.05 1.5 px low). Kept as the single place to tune
/// it. Painted widgets ignore it and center on the measured ink of the capitals.
fn segoe_tweak() -> egui::FontTweak {
    egui::FontTweak {
        y_offset_factor: -0.04,
        ..Default::default()
    }
}

#[inline]
pub fn color32_from_core(c: ColorRgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

#[inline]
pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

pub fn tint(base: Color32, target: Color32, factor: f32) -> Color32 {
    let t = factor.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let r = (base.r() as f32 * inv + target.r() as f32 * t).round() as u8;
    let g = (base.g() as f32 * inv + target.g() as f32 * t).round() as u8;
    let b = (base.b() as f32 * inv + target.b() as f32 * t).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, b, base.a())
}

/// Formats `ticks` (at `ppq` ticks per beat, 4/4 time) as `Bar:Beat:Step` (`001:01:01`).
pub fn format_bar_beat_step(ticks: f64, ppq: u16) -> String {
    let ppq_f = f64::from(ppq.max(1));
    let safe_ticks = if ticks.is_finite() && ticks >= 0.0 {
        ticks
    } else {
        0.0
    };
    let step_ticks = (ppq_f / 4.0).max(1.0);
    let total_steps = (safe_ticks / step_ticks).floor() as u64;
    let steps_per_beat = 4_u64;
    let beats_per_bar = 4_u64;
    let steps_per_bar = steps_per_beat * beats_per_bar;

    let bar = total_steps / steps_per_bar + 1;
    let rem_bar = total_steps % steps_per_bar;
    let beat = rem_bar / steps_per_beat + 1;
    let step = rem_bar % steps_per_beat + 1;
    format!("{bar:03}:{beat:02}:{step:02}")
}

pub fn format_db(db: f32) -> String {
    if !db.is_finite() || db <= -70.0 {
        "-inf dB".to_string()
    } else if db >= 0.05 {
        format!("+{db:.1} dB")
    } else {
        format!("{db:.1} dB")
    }
}

pub fn format_hz(hz: f32) -> String {
    if hz >= 1_000.0 {
        format!("{:.2} kHz", hz / 1_000.0)
    } else {
        format!("{:.0} Hz", hz)
    }
}

pub fn format_ms(ms: f32) -> String {
    if ms >= 1_000.0 {
        format!("{:.2} s", ms / 1_000.0)
    } else {
        format!("{:.1} ms", ms)
    }
}

pub fn format_percent(norm: f32) -> String {
    format!("{:.0}%", (norm * 100.0).clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bar_beat_step_at_96_ppq() {
        assert_eq!(format_bar_beat_step(0.0, 96), "001:01:01");
        assert_eq!(format_bar_beat_step(24.0, 96), "001:01:02");
        assert_eq!(format_bar_beat_step(96.0, 96), "001:02:01");
        assert_eq!(format_bar_beat_step(384.0, 96), "002:01:01");
    }

    #[test]
    fn formats_db_and_hz_cleanly() {
        assert_eq!(format_db(f32::NEG_INFINITY), "-inf dB");
        assert_eq!(format_db(0.0), "0.0 dB");
        assert_eq!(format_db(3.25), "+3.2 dB");
        assert_eq!(format_hz(440.0), "440 Hz");
        assert_eq!(format_hz(2_500.0), "2.50 kHz");
    }
}
