//! Custom pure-vector studio controls (`TVectorWheel` rotary knobs, FL exponential dB faders,
//! 6-stop LED peak meters, and compact pill toggles).

use crate::theme::{bold, font, tint, with_alpha, StudioTheme, ON_ACCENT};
use daw_core::{linear_to_db, vol_to_db};
use eframe::egui::{self, emath::GuiRounding, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, Vec2};
use std::f32::consts::{FRAC_PI_2, PI};
use std::ops::RangeInclusive;

/// Result returned by custom interactive vector widgets so callers can trigger
/// single-gesture Undo snapshots and live audio parameter updates.
#[derive(Debug, Clone, Copy, Default)]
pub struct ControlInteraction {
    pub changed: bool,
    pub drag_started: bool,
}

/// Draws a `TVectorWheel`-inspired rotary studio knob with arc rail, beveled cap,
/// pointer line, Shift fine-drag, double/right-click reset, and Hint-pill updates.
#[allow(clippy::too_many_arguments)]
pub fn rotary_knob(
    ui: &mut egui::Ui,
    id_source: impl std::hash::Hash,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default_val: f32,
    size: f32,
    accent: Color32,
    label: &str,
    bipolar: bool,
    logarithmic: bool,
    formatter: impl Fn(f32) -> String,
    hint_out: &mut Option<String>,
    theme: &StudioTheme,
) -> ControlInteraction {
    let min = *range.start();
    let max = *range.end();
    let mut out = ControlInteraction::default();

    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    out.drag_started = response.drag_started();

    let prev_val = *value;
    if response.dragged() {
        let delta_y = -response.drag_delta().y;
        if delta_y.abs() > 0.0 {
            let fine = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl);
            let sensitivity = if fine { 0.0014 } else { 0.0065 };
            let mut norm = value_to_norm(*value, min, max, logarithmic);
            norm = (norm + delta_y * sensitivity).clamp(0.0, 1.0);
            *value = norm_to_value(norm, min, max, logarithmic).clamp(min, max);
        }
    }
    if response.double_clicked() || response.secondary_clicked() {
        out.drag_started = true;
        *value = default_val.clamp(min, max);
    }
    if (*value - prev_val).abs() > 1e-6 {
        out.changed = true;
    }

    let formatted = formatter(*value);
    let hint_line = format!("{label}: {formatted}");
    if response.hovered() || response.dragged() {
        *hint_out = Some(hint_line.clone());
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let center = rect.center();
        let radius = (size * 0.5 - 2.0).max(6.0);
        let start_angle = 0.75 * PI; // 135° (bottom-left in screen coords where +Y is down)
        let end_angle = 2.25 * PI; // 405° (bottom-right)
        let norm = value_to_norm(*value, min, max, logarithmic);
        let val_angle = start_angle + norm * (end_angle - start_angle);

        // Background track arc
        draw_arc(
            painter,
            center,
            radius,
            start_angle,
            end_angle,
            Stroke::new(2.6_f32, theme.bg_canvas),
        );

        // Active value arc
        if bipolar {
            let mid_angle = 1.5 * PI; // 12 o'clock
            let (a0, a1) = if val_angle >= mid_angle {
                (mid_angle, val_angle)
            } else {
                (val_angle, mid_angle)
            };
            if (a1 - a0).abs() > 0.01 {
                draw_arc(painter, center, radius, a0, a1, Stroke::new(2.8_f32, accent));
            }
        } else if (val_angle - start_angle).abs() > 0.01 {
            draw_arc(
                painter,
                center,
                radius,
                start_angle,
                val_angle,
                Stroke::new(2.8_f32, accent),
            );
        }

        // Beveled inner cap
        let cap_r = (radius - 3.6).max(3.5);
        let cap_fill = if response.hovered() || response.dragged() {
            tint(theme.bg_surface_alt, accent, 0.12)
        } else {
            theme.bg_surface
        };
        painter.circle_filled(center, cap_r, cap_fill);
        painter.circle_stroke(
            center,
            cap_r,
            Stroke::new(
                1.0_f32,
                if response.hovered() || response.dragged() {
                    accent
                } else {
                    theme.border_subtle
                },
            ),
        );

        // Pointer tick
        let dir = Vec2::new(val_angle.cos(), val_angle.sin());
        let p0 = center + dir * (cap_r * 0.25);
        let p1 = center + dir * (cap_r - 1.5);
        painter.line_segment([p0, p1], Stroke::new(1.8_f32, theme.text_primary));
    }

    let _ = id_source;
    response.on_hover_text(format!(
        "{hint_line}\nDrag vertically (Shift for fine control, right/double-click reset)"
    ));

    out
}

/// Compact labeled rotary knob cell (knob + caption underneath).
#[allow(clippy::too_many_arguments)]
pub fn labeled_knob(
    ui: &mut egui::Ui,
    id_source: impl std::hash::Hash,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default_val: f32,
    size: f32,
    accent: Color32,
    label: &str,
    bipolar: bool,
    logarithmic: bool,
    formatter: impl Fn(f32) -> String,
    hint_out: &mut Option<String>,
    theme: &StudioTheme,
) -> ControlInteraction {
    let mut res = ControlInteraction::default();
    // Fixed cell width: a centered layout would otherwise claim all the remaining width and
    // push the knobs of one row apart unevenly.
    let cell_w = (size + 14.0).max(label.chars().count() as f32 * 6.8 + 8.0).max(40.0);
    ui.allocate_ui_with_layout(
        Vec2::new(cell_w, size + 20.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.set_width(cell_w);
            ui.spacing_mut().item_spacing.y = 2.0;
            {
            res = rotary_knob(
                ui,
                id_source,
                value,
                range,
                default_val,
                size,
                accent,
                label,
                bipolar,
                logarithmic,
                formatter,
                hint_out,
                theme,
            );
            ui.label(
                egui::RichText::new(label)
                    .size(11.5)
                    .color(theme.text_muted),
            );
            }
        },
    );
    res
}

/// FL-style vertical mixer fader (`0.0..=1.25` default range, unity at `1.0` -> `0.0 dB`).
#[allow(clippy::too_many_arguments)]
pub fn vertical_fader(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default_val: f32,
    size: Vec2,
    accent: Color32,
    label: &str,
    hint_out: &mut Option<String>,
    theme: &StudioTheme,
) -> ControlInteraction {
    let min = *range.start();
    let max = *range.end();
    let mut out = ControlInteraction::default();

    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    out.drag_started = response.drag_started();

    let prev = *value;
    if response.dragged() {
        let dy = -response.drag_delta().y;
        if dy.abs() > 0.0 {
            let fine = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl);
            let scale = if fine { 0.22 } else { 1.0 };
            let travel = (rect.height() - 16.0).max(20.0);
            let delta = (dy / travel) * (max - min) * scale;
            *value = (*value + delta).clamp(min, max);
        }
    }
    if response.double_clicked() || response.secondary_clicked() {
        out.drag_started = true;
        *value = default_val.clamp(min, max);
    }
    if (*value - prev).abs() > 1e-6 {
        out.changed = true;
    }

    let db = vol_to_db(*value);
    let hint_line = format!("{label}: {}", crate::theme::format_db(db));
    if response.hovered() || response.dragged() {
        *hint_out = Some(hint_line.clone());
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let track_x = rect.center().x + 4.0;
        let top = rect.top() + 8.0;
        let bottom = rect.bottom() - 8.0;
        let travel = (bottom - top).max(1.0);

        // Scale ticks on the left of the groove
        for &tick_v in &[1.25_f32, 1.0, 0.8, 0.55, 0.3, 0.0] {
            if tick_v < min || tick_v > max {
                continue;
            }
            let t = (tick_v - min) / (max - min).max(1e-6);
            let y = bottom - t * travel;
            let is_unity = (tick_v - 1.0).abs() < 0.01;
            let tick_color = if is_unity { accent } else { theme.border_subtle };
            let len = if is_unity { 7.0 } else { 4.5 };
            painter.line_segment(
                [Pos2::new(track_x - 5.0 - len, y), Pos2::new(track_x - 5.0, y)],
                Stroke::new(if is_unity { 1.4_f32 } else { 1.0_f32 }, tick_color),
            );
            if is_unity {
                painter.text(
                    Pos2::new(rect.left() + 1.0, y),
                    egui::Align2::LEFT_CENTER,
                    "0",
                    FontId::monospace(10.0),
                    theme.text_muted,
                );
            }
        }

        // Recessed groove
        let groove = Rect::from_center_size(Pos2::new(track_x, rect.center().y), Vec2::new(4.0, travel + 4.0));
        painter.rect_filled(groove, 2.0, theme.bg_canvas);
        painter.rect_stroke(groove, 2.0, Stroke::new(1.0_f32, theme.border_subtle), egui::StrokeKind::Inside);

        // Active fill below thumb
        let norm = ((*value - min) / (max - min).max(1e-6)).clamp(0.0, 1.0);
        let thumb_y = bottom - norm * travel;
        let fill_rect = Rect::from_min_max(
            Pos2::new(track_x - 1.5, thumb_y),
            Pos2::new(track_x + 1.5, bottom),
        );
        painter.rect_filled(fill_rect, 1.5, with_alpha(accent, 180));

        // Beveled fader cap
        let cap_rect = Rect::from_center_size(Pos2::new(track_x, thumb_y), Vec2::new(18.0, 11.0));
        let cap_color = if response.hovered() || response.dragged() {
            tint(theme.bg_surface_alt, accent, 0.2)
        } else {
            theme.bg_surface_alt
        };
        painter.rect_filled(cap_rect, 2.5, cap_color);
        painter.rect_stroke(
            cap_rect,
            2.5,
            Stroke::new(
                1.0_f32,
                if response.hovered() || response.dragged() {
                    accent
                } else {
                    theme.border_subtle
                },
            ),
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [
                Pos2::new(cap_rect.left() + 3.0, thumb_y),
                Pos2::new(cap_rect.right() - 3.0, thumb_y),
            ],
            Stroke::new(1.5_f32, theme.text_primary),
        );
    }

    response.on_hover_text(format!("{hint_line}\nDrag vertically (Shift fine, right/double-click 0 dB)"));
    out
}

/// Draws a vertical dual-channel L/R 6-stop LED dB peak meter (`Meter0..5`).
pub fn led_peak_meter(
    ui: &mut egui::Ui,
    peak_l: f32,
    peak_r: f32,
    hold_l: f32,
    hold_r: f32,
    size: Vec2,
    theme: &StudioTheme,
) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, theme.bg_canvas);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, theme.border_subtle), egui::StrokeKind::Inside);

    let inner = rect.shrink(2.0);
    let col_w = ((inner.width() - 2.0) * 0.5).max(3.0);
    let left_rect = Rect::from_min_size(inner.min, Vec2::new(col_w, inner.height()));
    let right_rect = Rect::from_min_size(
        Pos2::new(inner.max.x - col_w, inner.min.y),
        Vec2::new(col_w, inner.height()),
    );

    draw_vertical_meter_column(painter, left_rect, peak_l, hold_l, theme);
    draw_vertical_meter_column(painter, right_rect, peak_r, hold_r, theme);
}

fn draw_vertical_meter_column(
    painter: &egui::Painter,
    col: Rect,
    peak: f32,
    hold: f32,
    theme: &StudioTheme,
) {
    let norm = peak_to_meter_norm(peak);
    let hold_norm = peak_to_meter_norm(hold);
    let segments = 12_usize;
    let gap = 1.0_f32;
    let seg_h = ((col.height() - gap * (segments as f32 - 1.0)) / segments as f32).max(2.0);

    for idx in 0..segments {
        let seg_frac_bottom = idx as f32 / segments as f32;
        let seg_frac_top = (idx + 1) as f32 / segments as f32;
        let stop_idx = ((idx * 6) / segments).min(5);
        let color = theme.meter_stops[stop_idx];
        let y_bottom = col.bottom() - seg_frac_bottom * col.height();
        let y_top = (y_bottom - seg_h).max(col.top());
        let seg_rect = Rect::from_min_max(Pos2::new(col.left(), y_top), Pos2::new(col.right(), y_bottom));

        if norm >= seg_frac_bottom + 0.01 {
            let alpha = if norm >= seg_frac_top { 245 } else { 180 };
            painter.rect_filled(seg_rect, 1.0, with_alpha(color, alpha));
        } else {
            painter.rect_filled(seg_rect, 1.0, with_alpha(color, 18));
        }
    }

    if hold_norm > 0.02 {
        let hy = (col.bottom() - hold_norm * col.height()).clamp(col.top() + 1.0, col.bottom() - 1.0);
        let hold_color = if hold >= 1.0 {
            theme.meter_stops[5]
        } else {
            theme.text_primary
        };
        painter.line_segment(
            [Pos2::new(col.left(), hy), Pos2::new(col.right(), hy)],
            Stroke::new(1.5_f32, hold_color),
        );
    }
}

/// Compact horizontal L/R mini-meter used in the Zone 1 top transport bar.
pub fn horizontal_mini_meter(
    ui: &mut egui::Ui,
    peak_l: f32,
    peak_r: f32,
    size: Vec2,
    theme: &StudioTheme,
) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, theme.bg_canvas);
        painter.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, theme.border_subtle), egui::StrokeKind::Inside);

        let inner = rect.shrink(2.0);
        let row_h = ((inner.height() - 1.5) * 0.5).max(2.0);
        for (row_idx, peak) in [(0, peak_l), (1, peak_r)] {
            let y = inner.top() + row_idx as f32 * (row_h + 1.5);
            let row_rect = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), row_h));
            let norm = peak_to_meter_norm(peak);
            let segments = 10_usize;
            let seg_w = ((row_rect.width() - (segments as f32 - 1.0)) / segments as f32).max(2.0);
            for s in 0..segments {
                let frac = s as f32 / segments as f32;
                let stop_idx = ((s * 6) / segments).min(5);
                let col = theme.meter_stops[stop_idx];
                let x = row_rect.left() + s as f32 * (seg_w + 1.0);
                let seg = Rect::from_min_size(Pos2::new(x, y), Vec2::new(seg_w, row_h));
                let active = norm >= frac + 0.02;
                painter.rect_filled(seg, 1.0, with_alpha(col, if active { 245 } else { 32 }));
            }
        }
    }
    let db_l = linear_to_db(peak_l);
    let db_r = linear_to_db(peak_r);
    response.on_hover_text(format!(
        "Master Peak  L: {}  |  R: {}",
        crate::theme::format_db(db_l),
        crate::theme::format_db(db_r)
    ));
}

/// Distance from the top of a laid-out line of `font_id` to the middle of its capital letters,
/// measured from the real ink of an "H" so it is exact for every font and size.
pub fn cap_middle(painter: &egui::Painter, font_id: &FontId) -> Option<f32> {
    let galley = painter.layout_no_wrap("H".to_owned(), font_id.clone(), Color32::WHITE);
    let glyph = galley.rows.first()?.glyphs.first()?;
    let top = glyph.pos.y + glyph.uv_rect.offset.y;
    Some(top + glyph.uv_rect.size.y * 0.5)
}

/// Paints one line of text centered on `center`, using the middle of the capital letters
/// (not the line box) as the vertical center. Snapped to whole physical pixels.
pub fn paint_text_centered(
    painter: &egui::Painter,
    center: Pos2,
    text: &str,
    font_id: FontId,
    color: Color32,
) {
    let mid = cap_middle(painter, &font_id);
    let galley = painter.layout_no_wrap(text.to_owned(), font_id, color);
    let mid = mid.unwrap_or(galley.size().y * 0.5);
    let pos = Pos2::new(center.x - galley.size().x * 0.5, center.y - mid);
    painter.galley(pos.round_to_pixels(painter.pixels_per_point()), galley, color);
}

/// Check box with a label; the check mark is drawn as a shape, centered in its box.
pub fn check_box(ui: &mut egui::Ui, checked: &mut bool, label: &str, theme: &StudioTheme) -> Response {
    let box_side = 16.0;
    let font_id = FontId::proportional(font::BODY);
    let text_w = if label.is_empty() {
        0.0
    } else {
        ui.fonts(|f| f.layout_no_wrap(label.to_owned(), font_id.clone(), Color32::WHITE).size().x) + 7.0
    };
    let height = ui.spacing().interact_size.y.max(box_side);
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(box_side + text_w, height), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *checked, label));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let box_rect = Rect::from_center_size(
            Pos2::new(rect.left() + box_side * 0.5, rect.center().y),
            Vec2::splat(box_side),
        ).round_to_pixels(painter.pixels_per_point());
        if *checked {
            let fill = if resp.hovered() { tint(theme.accent_primary, Color32::WHITE, 0.12) } else { theme.accent_primary };
            painter.rect_filled(box_rect, 4.0, fill);
            // The tick's bounding box is centered on the box: x from -0.30 to +0.32, y from -0.22 to +0.20.
            let c = box_rect.center();
            let s = box_side;
            painter.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 0.30 * s, c.y + 0.01 * s),
                    Pos2::new(c.x - 0.08 * s, c.y + 0.21 * s),
                    Pos2::new(c.x + 0.31 * s, c.y - 0.21 * s),
                ],
                Stroke::new(2.0_f32, ON_ACCENT),
            ));
        } else {
            let (fill, stroke) = frame_colors(&resp, theme);
            painter.rect(box_rect, 4.0, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
        }
        if !label.is_empty() {
            let mid = cap_middle(painter, &font_id).unwrap_or(0.0);
            let galley = painter.layout_no_wrap(label.to_owned(), font_id, theme.text_primary);
            let pos = Pos2::new(box_rect.right() + 7.0, rect.center().y - mid);
            painter.galley(pos.round_to_pixels(painter.pixels_per_point()), galley, theme.text_primary);
        }
    }
    resp
}

/// Text size that fits a control of the given height (11 px for tiny badges, 13.5 for bars).
fn label_size_for_height(h: f32) -> f32 {
    (h * 0.46).clamp(font::TINY, font::BODY)
}

/// Background, border and text colors of a framed control in its current state.
fn frame_colors(resp: &Response, theme: &StudioTheme) -> (Color32, Color32) {
    if resp.is_pointer_button_down_on() {
        (tint(theme.bg_surface_alt, theme.accent_primary, 0.22), theme.accent_primary)
    } else if resp.hovered() {
        (theme.bg_surface_alt, with_alpha(theme.accent_primary, 200))
    } else {
        (theme.bg_surface, theme.border_subtle)
    }
}

/// Compact on/off toggle (`M`, `S`, `Loop`, `Library`...). Text is painted dead-center.
pub fn toggle_badge(
    ui: &mut egui::Ui,
    text: &str,
    active: bool,
    active_color: Color32,
    size: Vec2,
    theme: &StudioTheme,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, text));
    if ui.is_rect_visible(rect) {
        let (fill, stroke, text_color) = if active {
            let fill = if resp.hovered() { tint(active_color, Color32::WHITE, 0.12) } else { active_color };
            (fill, active_color, ON_ACCENT)
        } else {
            let (fill, stroke) = frame_colors(&resp, theme);
            let text = if resp.hovered() { theme.text_primary } else { theme.text_muted };
            (fill, stroke, text)
        };
        let radius = (size.y * 0.25).clamp(4.0, 7.0);
        let painter = ui.painter();
        painter.rect(rect, radius, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
        paint_text_centered(painter, rect.center(), text, bold(label_size_for_height(size.y)), text_color);
    }
    resp
}

/// Vector icons, drawn with shapes so they sit exactly in the middle of their box
/// (font glyphs such as ▶ ⏸ ⟲ all have different baselines and side bearings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    SkipBack,
    Undo,
    Redo,
    ChevronDown,
    ChevronUp,
    Plus,
    Minus,
    Close,
    Dot,
}

/// Paints `icon` centered in `rect`, scaled to the smaller side of the rect.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let line = Stroke::new((s * 0.13).clamp(1.4, 2.2), color);
    match icon {
        Icon::Play => {
            // Optical centering: a right-pointing triangle looks centered when its
            // centroid sits slightly right of the box center.
            let h = s * 0.92;
            let w = h * 0.88;
            let left = c.x - w * 0.42;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(left, c.y - h * 0.5),
                    Pos2::new(left + w, c.y),
                    Pos2::new(left, c.y + h * 0.5),
                ],
                color,
                Stroke::new(1.0_f32, color),
            ));
        }
        Icon::Pause => {
            let h = s * 0.86;
            let bar = s * 0.28;
            let gap = s * 0.2;
            for dx in [-(gap * 0.5 + bar * 0.5), gap * 0.5 + bar * 0.5] {
                painter.rect_filled(
                    Rect::from_center_size(Pos2::new(c.x + dx, c.y), Vec2::new(bar, h)),
                    1.5,
                    color,
                );
            }
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_center_size(c, Vec2::splat(s * 0.72)), 2.0, color);
        }
        Icon::SkipBack => {
            let h = s * 0.76;
            let bar_w = s * 0.14;
            let total = bar_w + s * 0.06 + h * 0.85;
            let left = c.x - total * 0.5;
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(left, c.y - h * 0.5), Vec2::new(bar_w, h)),
                1.0,
                color,
            );
            let tri_left = left + bar_w + s * 0.06;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(tri_left + h * 0.85, c.y - h * 0.5),
                    Pos2::new(tri_left + h * 0.85, c.y + h * 0.5),
                    Pos2::new(tri_left, c.y),
                ],
                color,
                Stroke::new(1.0_f32, color),
            ));
        }
        Icon::Undo | Icon::Redo => {
            // A hooked arrow: arc over the top, arrow head on the leading end.
            let flip = if icon == Icon::Undo { 1.0 } else { -1.0 };
            let r = s * 0.34;
            let center = Pos2::new(c.x, c.y + s * 0.06);
            let mut pts = Vec::with_capacity(24);
            for i in 0..=22 {
                let t = i as f32 / 22.0;
                let a = 1.05 * PI + t * 1.25 * PI; // left -> over the top -> lower right
                pts.push(Pos2::new(center.x + flip * a.cos() * r, center.y + a.sin() * r));
            }
            let tip = pts[0];
            painter.add(egui::Shape::line(pts, line));
            let head = s * 0.26;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(tip.x - head * 0.62, tip.y - head * 0.05),
                    Pos2::new(tip.x + head * 0.62, tip.y - head * 0.05),
                    Pos2::new(tip.x, tip.y + head * 0.8),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::ChevronDown | Icon::ChevronUp => {
            let dir = if icon == Icon::ChevronDown { 1.0 } else { -1.0 };
            let w = s * 0.32;
            let h = s * 0.17 * dir;
            painter.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - w, c.y - h),
                    Pos2::new(c.x, c.y + h),
                    Pos2::new(c.x + w, c.y - h),
                ],
                line,
            ));
        }
        Icon::Plus | Icon::Minus => {
            // Filled bars snapped to whole physical pixels: a fractional-width stroke centred
            // between pixels renders blurry and looks off-centre.
            let ppp = painter.ctx().pixels_per_point();
            let snap = |v: f32| (v * ppp).round() / ppp;
            let thick_px = (s * 0.15 * ppp).round().max(2.0);
            let thick = thick_px / ppp;
            let half_len = snap(s * 0.40);
            // Centre on a pixel boundary for even thickness, on a pixel centre for odd.
            let cx = if thick_px as i32 % 2 == 0 { snap(c.x) } else { snap(c.x - 0.5 / ppp) + 0.5 / ppp };
            let cy = if thick_px as i32 % 2 == 0 { snap(c.y) } else { snap(c.y - 0.5 / ppp) + 0.5 / ppp };
            let bar = |w: f32, h: f32| Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(w, h));
            painter.rect_filled(bar(half_len * 2.0, thick), 0.0, color);
            if icon == Icon::Plus {
                painter.rect_filled(bar(thick, half_len * 2.0), 0.0, color);
            }
        }
        Icon::Close => {
            let w = s * 0.28;
            painter.line_segment([Pos2::new(c.x - w, c.y - w), Pos2::new(c.x + w, c.y + w)], line);
            painter.line_segment([Pos2::new(c.x - w, c.y + w), Pos2::new(c.x + w, c.y - w)], line);
        }
        Icon::Dot => {
            painter.circle_filled(c, s * 0.3, color);
        }
    }
}

/// Framed square-ish button holding one vector icon.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    size: Vec2,
    enabled: bool,
    theme: &StudioTheme,
) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, format!("{icon:?}")));
    if ui.is_rect_visible(rect) {
        let (fill, stroke) = if enabled { frame_colors(&resp, theme) } else { (theme.bg_surface, theme.border_subtle) };
        let painter = ui.painter();
        painter.rect(rect, 6.0, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
        let color = if !enabled {
            with_alpha(theme.text_muted, 90)
        } else if resp.hovered() {
            theme.text_primary
        } else {
            tint(theme.text_primary, theme.text_muted, 0.35)
        };
        let icon_side = (size.y * 0.42).clamp(8.0, 14.0);
        paint_icon(painter, Rect::from_center_size(rect.center(), Vec2::splat(icon_side)), icon, color);
    }
    resp
}

/// Small frameless icon button (clear search, remove FX, preview a sample).
pub fn icon_button_flat(ui: &mut egui::Ui, icon: Icon, side: f32, theme: &StudioTheme) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(rect, 5.0, theme.bg_surface_alt);
        }
        let color = if resp.hovered() { theme.text_primary } else { theme.text_muted };
        paint_icon(painter, Rect::from_center_size(rect.center(), Vec2::splat(side * 0.46)), icon, color);
    }
    resp
}

/// Record-arm button: a red dot that turns into a red, gently pulsing pill while armed.
pub fn record_button(ui: &mut egui::Ui, armed: bool, recording: bool, size: Vec2, theme: &StudioTheme) -> Response {
    const REC: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x6D);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, armed, "Record"));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if armed {
            let pulse = if recording {
                // Recording implies playback, which already animates the window at its paced rate.
                (0.5 + 0.5 * (ui.input(|i| i.time) * std::f64::consts::TAU).sin()) as f32
            } else {
                0.0
            };
            painter.rect_filled(rect.expand(2.0 + pulse * 2.0), 8.0, with_alpha(REC, (40.0 + 30.0 * pulse) as u8));
            painter.rect_filled(rect, 6.0, if resp.hovered() { tint(REC, Color32::WHITE, 0.12) } else { REC });
            painter.circle_filled(rect.center(), size.y * 0.17, Color32::WHITE);
        } else {
            let (fill, stroke) = frame_colors(&resp, theme);
            painter.rect(rect, 6.0, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
            painter.circle_filled(rect.center(), size.y * 0.17, if resp.hovered() { REC } else { tint(REC, theme.text_muted, 0.35) });
        }
    }
    resp
}

/// Round main play / pause button with a perfectly centered vector icon.
pub fn play_button(ui: &mut egui::Ui, playing: bool, diameter: f32, theme: &StudioTheme) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if playing { "Pause" } else { "Play" }));
    if ui.is_rect_visible(rect) {
        let base = if playing { theme.accent_primary } else { theme.text_primary };
        let fill = if resp.is_pointer_button_down_on() {
            tint(base, Color32::BLACK, 0.12)
        } else if resp.hovered() {
            tint(base, theme.accent_primary, 0.25)
        } else {
            base
        };
        let painter = ui.painter();
        let c = rect.center();
        let r = diameter * 0.5;
        if playing {
            painter.circle_filled(c, r + 3.0, with_alpha(theme.accent_primary, 40));
        }
        painter.circle_filled(c, r, fill);
        let icon = if playing { Icon::Pause } else { Icon::Play };
        paint_icon(painter, Rect::from_center_size(c, Vec2::splat(diameter * 0.36)), icon, ON_ACCENT);
    }
    resp
}

#[inline]
pub fn peak_to_meter_norm(peak: f32) -> f32 {
    if !peak.is_finite() || peak <= 1e-4 {
        return 0.0;
    }
    let db = linear_to_db(peak).clamp(-48.0, 3.0);
    ((db + 48.0) / 51.0).clamp(0.0, 1.0)
}

fn value_to_norm(val: f32, min: f32, max: f32, logarithmic: bool) -> f32 {
    if (max - min).abs() < 1e-9 {
        return 0.0;
    }
    if logarithmic && min > 0.0 && max > min {
        let ratio = (val.clamp(min, max) / min).ln() / (max / min).ln();
        ratio.clamp(0.0, 1.0)
    } else {
        ((val - min) / (max - min)).clamp(0.0, 1.0)
    }
}

fn norm_to_value(norm: f32, min: f32, max: f32, logarithmic: bool) -> f32 {
    let n = norm.clamp(0.0, 1.0);
    if logarithmic && min > 0.0 && max > min {
        min * (max / min).powf(n)
    } else {
        min + n * (max - min)
    }
}

fn draw_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    stroke: Stroke,
) {
    let span = (end_angle - start_angle).abs();
    let steps = ((span / FRAC_PI_2) * 10.0).ceil().max(4.0) as usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_angle + (end_angle - start_angle) * t;
        pts.push(center + Vec2::new(a.cos(), a.sin()) * radius);
    }
    painter.add(egui::Shape::line(pts, stroke));
}

/// Horizontal value slider with a thin track and round thumb (track volume, master volume).
#[allow(clippy::too_many_arguments)]
pub fn h_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default_val: f32,
    size: Vec2,
    accent: Color32,
    theme: &StudioTheme,
) -> (ControlInteraction, Response) {
    let min = *range.start();
    let max = *range.end();
    let mut out = ControlInteraction::default();
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    out.drag_started = response.drag_started();

    let prev = *value;
    let x0 = rect.left() + 6.0;
    let x1 = rect.right() - 6.0;
    if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) {
        if let Some(pos) = response.interact_pointer_pos() {
            let norm = ((pos.x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            *value = min + norm * (max - min);
        }
    }
    if response.double_clicked() || response.secondary_clicked() {
        out.drag_started = true;
        *value = default_val.clamp(min, max);
    }
    if (*value - prev).abs() > 1e-6 {
        out.changed = true;
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let y = rect.center().y;
        let norm = ((*value - min) / (max - min).max(1e-6)).clamp(0.0, 1.0);
        let thumb_x = x0 + norm * (x1 - x0);
        painter.line_segment(
            [Pos2::new(x0, y), Pos2::new(x1, y)],
            Stroke::new(3.0_f32, theme.bg_canvas),
        );
        painter.line_segment(
            [Pos2::new(x0, y), Pos2::new(thumb_x, y)],
            Stroke::new(3.0_f32, with_alpha(accent, 220)),
        );
        let radius = if response.hovered() || response.dragged() { 6.0 } else { 5.0 };
        painter.circle_filled(Pos2::new(thumb_x, y), radius, theme.text_primary);
        painter.circle_stroke(Pos2::new(thumb_x, y), radius, Stroke::new(1.0_f32, theme.bg_canvas));
    }
    (out, response)
}

/// Width a painted text button needs for `text` at `font_id`, plus horizontal padding.
fn text_button_width(ui: &egui::Ui, text: &str, font_id: &FontId, min_w: f32) -> f32 {
    let w = ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font_id.clone(), Color32::WHITE).size().x);
    (w + 24.0).max(min_w)
}

/// Filled call-to-action button (Save, Export, Add Track).
pub fn accent_button(ui: &mut egui::Ui, text: &str, color: Color32, min_size: Vec2) -> Response {
    let font_id = bold(label_size_for_height(min_size.y).max(font::SMALL + 0.5));
    let w = text_button_width(ui, text, &font_id, min_size.x);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, min_size.y), Sense::click());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    if ui.is_rect_visible(rect) {
        let fill = if resp.is_pointer_button_down_on() {
            tint(color, Color32::BLACK, 0.15)
        } else if resp.hovered() {
            tint(color, Color32::WHITE, 0.14)
        } else {
            color
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 6.0, fill);
        paint_text_centered(painter, rect.center(), text, font_id, ON_ACCENT);
    }
    resp
}

/// Standard toolbar button with a visible frame.
pub fn ghost_button(ui: &mut egui::Ui, text: &str, min_size: Vec2, theme: &StudioTheme) -> Response {
    let font_id = FontId::proportional(label_size_for_height(min_size.y).max(font::SMALL + 0.5));
    let w = text_button_width(ui, text, &font_id, min_size.x);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, min_size.y), Sense::click());
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    if ui.is_rect_visible(rect) {
        let (fill, stroke) = frame_colors(&resp, theme);
        let painter = ui.painter();
        painter.rect(rect, 6.0, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
        paint_text_centered(painter, rect.center(), text, font_id, theme.text_primary);
    }
    resp
}

/// One connected row of mutually exclusive choices; returns the index that was clicked.
/// Each entry is `(label, tooltip)`.
pub fn segmented(
    ui: &mut egui::Ui,
    labels: &[(&str, &str)],
    selected: usize,
    accent: Color32,
    cell: Vec2,
    theme: &StudioTheme,
) -> Option<usize> {
    let total = Vec2::new(cell.x * labels.len() as f32, cell.y);
    let base_id = ui.next_auto_id();
    let (rect, _) = ui.allocate_exact_size(total, Sense::hover());
    // All geometry is done in whole physical pixels so the gap around the selected pill is
    // identical on all four sides at any display scale (1 px border + the same padding).
    let ppp = ui.pixels_per_point();
    let px = |v: f32| (v * ppp).round();
    let (l, t, r, b) = (px(rect.left()), px(rect.top()), px(rect.right()), px(rect.bottom()));
    let border = 1.0_f32; // physical pixels
    let pad = px(2.0).max(2.0); // physical pixels between border and pill
    let to_pt = |v: f32| v / ppp;
    let rect = Rect::from_min_max(Pos2::new(to_pt(l), to_pt(t)), Pos2::new(to_pt(r), to_pt(b)));
    let inner_l = l + border;
    let inner_w = (r - border) - inner_l;
    let n = labels.len().max(1) as f32;
    let edge = |i: usize| inner_l + (i as f32 * inner_w / n).round();
    let pill_top = t + border + pad;
    let pill_bottom = b - border - pad;

    let mut clicked = None;
    ui.painter().rect_filled(rect, 6.0, theme.bg_canvas);
    for (idx, (label, tip)) in labels.iter().enumerate() {
        let (x0, x1) = (edge(idx), edge(idx + 1));
        let cell_rect = Rect::from_min_max(Pos2::new(to_pt(x0), rect.top()), Pos2::new(to_pt(x1), rect.bottom()));
        let pill = Rect::from_min_max(
            Pos2::new(to_pt(x0 + pad), to_pt(pill_top)),
            Pos2::new(to_pt(x1 - pad), to_pt(pill_bottom)),
        );
        let resp = ui
            .interact(cell_rect, base_id.with(("segmented", idx)), Sense::click())
            .on_hover_text(*tip);
        let is_sel = idx == selected;
        if is_sel {
            ui.painter().rect_filled(pill, 4.0, accent);
        } else if resp.hovered() {
            ui.painter().rect_filled(pill, 4.0, theme.bg_surface_alt);
        }
        paint_text_centered(
            ui.painter(),
            pill.center(),
            label,
            if is_sel { bold(label_size_for_height(cell.y).min(font::SMALL + 0.5)) } else { FontId::proportional(label_size_for_height(cell.y).min(font::SMALL + 0.5)) },
            if is_sel { ON_ACCENT } else if resp.hovered() { theme.text_primary } else { theme.text_muted },
        );
        if resp.clicked() {
            clicked = Some(idx);
        }
    }
    // Exactly one physical pixel wide, so it does not blur into the padding.
    ui.painter().rect_stroke(rect, 6.0, Stroke::new(to_pt(border), theme.border_subtle), egui::StrokeKind::Inside);
    clicked
}

/// Edit tool picker plus snap chooser, shared by the playlist and the piano roll.
/// Returns true when the snap setting changed.
pub fn tool_strip(
    ui: &mut egui::Ui,
    id_salt: &str,
    active_tool: &mut daw_core::EditTool,
    snap: &mut daw_core::SnapMode,
    theme: &StudioTheme,
) -> bool {
    use daw_core::{EditTool, SnapMode};
    const TOOLS: [(EditTool, &str, &str); 4] = [
        (EditTool::Draw, "Draw", "Draw: click to add, drag to move or resize  (1)"),
        (EditTool::Erase, "Erase", "Erase: click or drag to delete  (2)"),
        (EditTool::Slice, "Slice", "Slice: click to cut in two  (3)"),
        (EditTool::Select, "Select", "Select: drag a box, then move, copy or delete  (4)"),
    ];
    let labels: Vec<(&str, &str)> = TOOLS.iter().map(|(_, l, t)| (*l, *t)).collect();
    let selected = TOOLS.iter().position(|(t, _, _)| t == active_tool).unwrap_or(0);
    ui.push_id(id_salt, |ui| {
        if let Some(idx) = segmented(ui, &labels, selected, theme.accent_primary, Vec2::new(56.0, 28.0), theme) {
            *active_tool = TOOLS[idx].0;
        }
    });

    let mut changed = false;
    egui::ComboBox::from_id_salt((id_salt, "snap"))
        .width(104.0)
        .selected_text(format!("Snap: {}", snap_label(*snap)))
        .show_ui(ui, |ui| {
            for mode in [
                SnapMode::Bar,
                SnapMode::Beat,
                SnapMode::Step,
                SnapMode::HalfStep,
                SnapMode::Cell,
                SnapMode::Line,
                SnapMode::None,
            ] {
                if ui.selectable_value(snap, mode, snap_label(mode)).clicked() {
                    changed = true;
                }
            }
        });
    changed
}

pub fn snap_label(mode: daw_core::SnapMode) -> &'static str {
    use daw_core::SnapMode;
    match mode {
        SnapMode::Line => "Line",
        SnapMode::Cell => "Cell",
        SnapMode::Step => "Step",
        SnapMode::HalfStep => "1/2 Step",
        SnapMode::Beat => "Beat",
        SnapMode::Bar => "Bar",
        SnapMode::None => "Off",
    }
}
