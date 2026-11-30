//! Loopwave-style beat grid for drum kits: one row per drum voice, one cell per 16th step.
//! Cells are drum notes in the pattern (the same notes the piano roll shows), so the grid and
//! the piano roll always agree. Click or drag to paint, Shift for a soft hit, right-click to
//! erase; right-click a voice name for fills, shifts and randomize.

use crate::state::StudioState;
use crate::theme::{bold, tint, with_alpha, StudioTheme, CONTROL_H_SM};
use crate::widgets::toggle_badge;
use daw_core::{DrumVoiceKind, InstrumentConfig, Note, Project, UndoStack};
use eframe::egui::{self, Color32, Id, Pos2, Rect, RichText, Sense, Stroke, Vec2};

const CELL_H: f32 = 22.0;
const LOUD: u8 = 110;
const SOFT: u8 = 64;

/// Geometry shared with the channel rows above so the cells line up with their step pads.
#[derive(Debug, Clone, Copy)]
pub struct GridLayout {
    pub controls_w: f32,
    pub step_w: f32,
    pub step_gap: f32,
    pub group_gap: f32,
    pub step_count: usize,
    pub play_step: Option<usize>,
}

/// What a press started painting: a velocity, or `None` to erase.
#[derive(Debug, Clone, Copy)]
struct Paint {
    channel_id: u32,
    value: Option<u8>,
}

/// Row tools from a voice's context menu and the Tools menu.
#[derive(Debug, Clone, Copy)]
enum RowOp {
    Every(usize),
    Randomize,
    Shift(i32),
    Clear,
}

#[derive(Debug, Clone, Copy)]
enum KitOp {
    Groove,
    Humanize,
    Shift(i32),
    Clear,
}

/// Order of the voices shown when only the main ones are visible.
const MAIN_VOICES: [DrumVoiceKind; 9] = [
    DrumVoiceKind::Kick,
    DrumVoiceKind::Snare,
    DrumVoiceKind::Clap,
    DrumVoiceKind::ClosedHat,
    DrumVoiceKind::OpenHat,
    DrumVoiceKind::Rim,
    DrumVoiceKind::LowTom,
    DrumVoiceKind::Perc,
    DrumVoiceKind::Crash,
];

/// `(pad index, name, midi note)` rows to show for this kit.
fn visible_pads(kit: &daw_core::DrumKitConfig, notes: &[Note], all: bool) -> Vec<(usize, String, u8)> {
    let mut rows: Vec<usize> = Vec::new();
    if all {
        rows.extend(0..kit.pads.len());
    } else {
        for kind in MAIN_VOICES {
            if let Some(i) = kit.pads.iter().position(|p| p.synth_voice == kind) {
                if !rows.contains(&i) {
                    rows.push(i);
                }
            }
        }
        // Any other pad that already has hits stays visible.
        for (i, pad) in kit.pads.iter().enumerate() {
            if !rows.contains(&i) && notes.iter().any(|n| n.pitch == pad.midi_note) {
                rows.push(i);
            }
        }
    }
    rows.into_iter()
        .map(|i| (i, kit.pads[i].name.clone(), kit.pads[i].midi_note))
        .collect()
}

/// Velocity of the hit in step `i` of `pitch`, if there is one.
fn cell(notes: &[Note], pitch: u8, i: usize, step_ticks: u32) -> Option<u8> {
    let lo = i as u32 * step_ticks;
    let hi = lo + step_ticks;
    notes
        .iter()
        .filter(|n| n.pitch == pitch && n.start_tick >= lo && n.start_tick < hi)
        .map(|n| n.velocity)
        .max()
}

fn set_cell(notes: &mut Vec<Note>, pitch: u8, i: usize, step_ticks: u32, value: Option<u8>) {
    let lo = i as u32 * step_ticks;
    let hi = lo + step_ticks;
    notes.retain(|n| !(n.pitch == pitch && n.start_tick >= lo && n.start_tick < hi));
    if let Some(vel) = value {
        notes.push(Note::with_velocity(lo, step_ticks, pitch, vel));
        notes.sort_by_key(|n| (n.start_tick, n.pitch));
    }
}

fn read_row(notes: &[Note], pitch: u8, steps: usize, step_ticks: u32) -> Vec<Option<u8>> {
    (0..steps).map(|i| cell(notes, pitch, i, step_ticks)).collect()
}

fn write_row(notes: &mut Vec<Note>, pitch: u8, step_ticks: u32, row: &[Option<u8>]) {
    let end = row.len() as u32 * step_ticks;
    notes.retain(|n| !(n.pitch == pitch && n.start_tick < end));
    for (i, v) in row.iter().enumerate() {
        if let Some(vel) = v {
            notes.push(Note::with_velocity(i as u32 * step_ticks, step_ticks, pitch, *vel));
        }
    }
    notes.sort_by_key(|n| (n.start_tick, n.pitch));
}

/// Tiny xorshift so the dice buttons need no extra crate.
struct Dice(u64);
impl Dice {
    fn new(seed: f64) -> Self {
        Self((seed.to_bits() ^ 0x9E37_79B9_7F4A_7C15).max(1))
    }
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Chance of a hit on step `i` (of a 16-step bar) for each kind of voice: a solid kick and
/// backbeat, busy hats and a little colour.
fn groove_chance(kind: DrumVoiceKind, i: usize) -> f32 {
    match kind {
        DrumVoiceKind::Kick | DrumVoiceKind::Sub808 => match i {
            0 => 1.0,
            8 => 0.75,
            _ if i % 2 == 0 => 0.14,
            _ => 0.04,
        },
        DrumVoiceKind::Snare => {
            if i == 4 || i == 12 {
                0.55
            } else {
                0.04
            }
        }
        DrumVoiceKind::Clap => {
            if i == 4 || i == 12 {
                0.6
            } else {
                0.0
            }
        }
        DrumVoiceKind::ClosedHat => {
            if i % 2 == 0 {
                0.85
            } else {
                0.3
            }
        }
        DrumVoiceKind::OpenHat => {
            if i == 6 || i == 14 {
                0.3
            } else {
                0.0
            }
        }
        DrumVoiceKind::LowTom | DrumVoiceKind::MidTom | DrumVoiceKind::HighTom => {
            if i > 10 {
                0.07
            } else {
                0.0
            }
        }
        DrumVoiceKind::Rim => {
            if i % 2 == 1 {
                0.08
            } else {
                0.02
            }
        }
        DrumVoiceKind::Perc => {
            if i % 2 == 1 {
                0.35
            } else {
                0.1
            }
        }
        DrumVoiceKind::Ride => {
            if i % 4 == 2 {
                0.2
            } else {
                0.0
            }
        }
        DrumVoiceKind::Crash => 0.0,
    }
}

/// Draws the beat grid for the drum kit `ch_id` in pattern `pat_idx`.
#[allow(clippy::too_many_arguments)]
pub fn show_drum_grid(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    pat_idx: usize,
    ch_id: u32,
    ch_color: Color32,
    layout: GridLayout,
    theme: &StudioTheme,
) {
    let Some(kit) = project.channel_by_id(ch_id).and_then(|c| match &c.instrument {
        InstrumentConfig::DrumKit(k) => Some(k.clone()),
        _ => None,
    }) else {
        return;
    };
    let ch_pan = project.channel_by_id(ch_id).map(|c| c.pan).unwrap_or(0.0);
    let step_ticks = (u32::from(project.ppq.max(1)) / 4).max(1);
    let steps = layout.step_count;
    project.patterns[pat_idx].ensure_channel_rows(ch_id);
    let notes_snapshot = project.patterns[pat_idx].notes_for_channel(ch_id).map(|n| n.to_vec()).unwrap_or_default();
    let collapsed = state.drum_grid_collapsed.contains(&ch_id);

    let mut row_op: Option<(u8, DrumVoiceKind, RowOp)> = None;
    let mut kit_op: Option<KitOp> = None;

    // ---- header: fold arrow, title, main / all pads, tools
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.spacing_mut().interact_size.y = CONTROL_H_SM;
        ui.add_space(6.0);
        // Fold arrow, drawn as a shape (the UI font has no triangle glyphs).
        let (arrow_rect, arrow_resp) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::click());
        let c = arrow_rect.center();
        let col = if collapsed { theme.text_muted } else { theme.text_primary };
        let pts = if collapsed {
            vec![Pos2::new(c.x - 3.0, c.y - 5.0), Pos2::new(c.x + 4.0, c.y), Pos2::new(c.x - 3.0, c.y + 5.0)]
        } else {
            vec![Pos2::new(c.x - 5.0, c.y - 3.0), Pos2::new(c.x + 5.0, c.y - 3.0), Pos2::new(c.x, c.y + 4.0)]
        };
        ui.painter().add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
        let title = ui
            .add(
                egui::Label::new(RichText::new("Beat grid").font(bold(12.5)).color(col))
                    .sense(Sense::click()),
            )
            .on_hover_text("Show or hide one row per drum voice");
        if title.clicked() || arrow_resp.clicked() {
            if collapsed {
                state.drum_grid_collapsed.retain(|&c| c != ch_id);
            } else {
                state.drum_grid_collapsed.push(ch_id);
            }
        }
        if collapsed {
            return;
        }
        ui.label(
            RichText::new("Click or drag to paint · Shift = soft · Right-click = erase · Right-click a name for row tools")
                .size(11.5)
                .color(with_alpha(theme.text_muted, 190)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(6.0);
            ui.menu_button("Tools", |ui| {
                ui.set_min_width(190.0);
                if ui.button("Generate a groove").clicked() {
                    kit_op = Some(KitOp::Groove);
                    ui.close_menu();
                }
                if ui.button("Humanize velocities").clicked() {
                    kit_op = Some(KitOp::Humanize);
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Shift left one step").clicked() {
                    kit_op = Some(KitOp::Shift(-1));
                    ui.close_menu();
                }
                if ui.button("Shift right one step").clicked() {
                    kit_op = Some(KitOp::Shift(1));
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Clear the beat").clicked() {
                    kit_op = Some(KitOp::Clear);
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Generate a groove, humanize, shift or clear");
            if toggle_badge(
                ui,
                "All pads",
                state.drum_grid_all_pads,
                theme.accent_primary,
                Vec2::new(70.0, CONTROL_H_SM),
                theme,
            )
            .on_hover_text("Show all 16 pads instead of the main voices")
            .clicked()
            {
                state.drum_grid_all_pads = !state.drum_grid_all_pads;
            }
        });
    });
    if collapsed {
        return;
    }

    let rows = visible_pads(&kit, &notes_snapshot, state.drum_grid_all_pads);
    let paint_id = Id::new("drum_grid_paint");
    let (primary_down, secondary_down, shift) =
        ui.input(|i| (i.pointer.primary_down(), i.pointer.secondary_down(), i.modifiers.shift));
    // A paint stroke ends on the frame after the buttons came up (see the end of this
    // function), so the release frame's click is not treated as a second toggle.
    let frame_nr = ui.ctx().cumulative_pass_nr();
    let last_down_id = paint_id.with("last_down");
    if primary_down || secondary_down {
        ui.ctx().data_mut(|d| d.insert_temp(last_down_id, frame_nr));
    } else if ui.ctx().data(|d| d.get_temp::<u64>(last_down_id)).unwrap_or(0) + 1 < frame_nr {
        ui.ctx().data_mut(|d| d.remove::<Paint>(paint_id));
    }
    let mut changed = false;

    for (pad_idx, name, pitch) in rows {
        let kind = kit.pads[pad_idx].synth_voice;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(6.0);
            // Voice name, right-aligned in the controls column so cells sit under the step pads.
            ui.allocate_ui_with_layout(
                Vec2::new(layout.controls_w, CELL_H),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.set_min_width(layout.controls_w);
                    let btn = ui
                        .add_sized(
                            Vec2::new(118.0, CELL_H),
                            egui::Button::new(RichText::new(&name).size(12.0).color(theme.text_primary))
                                .fill(theme.bg_surface_alt)
                                .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                                .corner_radius(6.0),
                        )
                        .on_hover_text("Click to hear it · right-click for row tools");
                    if btn.clicked() {
                        state.audition_note(ch_id, pitch, LOUD, ch_pan);
                    }
                    btn.context_menu(|ui| {
                        ui.set_min_width(170.0);
                        if ui.button(format!("Preview {name}")).clicked() {
                            state.audition_note(ch_id, pitch, LOUD, ch_pan);
                            ui.close_menu();
                        }
                        ui.separator();
                        for (label, every) in [("Every step", 1), ("Every 2 steps", 2), ("Every beat", 4), ("Every 2 beats", 8)] {
                            if ui.button(label).clicked() {
                                row_op = Some((pitch, kind, RowOp::Every(every)));
                                ui.close_menu();
                            }
                        }
                        if ui.button("Randomize row").clicked() {
                            row_op = Some((pitch, kind, RowOp::Randomize));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Shift row left").clicked() {
                            row_op = Some((pitch, kind, RowOp::Shift(-1)));
                            ui.close_menu();
                        }
                        if ui.button("Shift row right").clicked() {
                            row_op = Some((pitch, kind, RowOp::Shift(1)));
                            ui.close_menu();
                        }
                        if ui.button(RichText::new("Clear row").color(Color32::from_rgb(0xFF, 0x8A, 0xA1))).clicked() {
                            row_op = Some((pitch, kind, RowOp::Clear));
                            ui.close_menu();
                        }
                    });
                },
            );

            // Cells
            let total_w = steps as f32 * layout.step_w
                + (steps.saturating_sub(1) as f32) * layout.step_gap
                + ((steps.saturating_sub(1) / 4) as f32) * (layout.group_gap - layout.step_gap);
            let (grid_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, CELL_H), Sense::hover());
            let mut x = grid_rect.left();
            for i in 0..steps {
                if i > 0 && i % 4 == 0 {
                    x += layout.group_gap - layout.step_gap;
                }
                let r = Rect::from_min_size(Pos2::new(x, grid_rect.top()), Vec2::new(layout.step_w, CELL_H));
                x += layout.step_w + layout.step_gap;
                let resp = ui.interact(r, Id::new(("drum_cell", ch_id, pitch, i)), Sense::click_and_drag());
                let current = project.patterns[pat_idx]
                    .notes_for_channel(ch_id)
                    .and_then(|n| cell(n, pitch, i, step_ticks));

                let pressed_here = resp.is_pointer_button_down_on()
                    && ui.ctx().data(|d| d.get_temp::<Paint>(paint_id)).is_none();
                if pressed_here {
                    let value = if secondary_down {
                        None
                    } else if shift {
                        if current == Some(SOFT) { None } else { Some(SOFT) }
                    } else if current.is_some() {
                        None
                    } else {
                        Some(LOUD)
                    };
                    ui.ctx().data_mut(|d| d.insert_temp(paint_id, Paint { channel_id: ch_id, value }));
                    state.select_channel(project, ch_id);
                }
                let paint = ui.ctx().data(|d| d.get_temp::<Paint>(paint_id));
                if let Some(p) = paint {
                    let over = ui.rect_contains_pointer(r) && (primary_down || secondary_down);
                    if p.channel_id == ch_id && over && current != p.value {
                        if let Some(notes) = project.patterns[pat_idx].notes_for_channel_mut(ch_id) {
                            set_cell(notes, pitch, i, step_ticks, p.value);
                            changed = true;
                        }
                        if let Some(v) = p.value {
                            if !state.meters.playing {
                                state.audition_note(ch_id, pitch, v, ch_pan);
                            }
                        }
                    }
                }
                // A press and release inside one frame never shows the button as down:
                // treat it as a plain toggle.
                let quick = resp.clicked() || resp.secondary_clicked();
                if quick && ui.ctx().data(|d| d.get_temp::<Paint>(paint_id)).is_none() {
                    let value = if resp.secondary_clicked() {
                        None
                    } else if shift {
                        if current == Some(SOFT) { None } else { Some(SOFT) }
                    } else if current.is_some() {
                        None
                    } else {
                        Some(LOUD)
                    };
                    if let Some(notes) = project.patterns[pat_idx].notes_for_channel_mut(ch_id) {
                        set_cell(notes, pitch, i, step_ticks, value);
                        changed = true;
                    }
                    if let Some(v) = value {
                        state.audition_note(ch_id, pitch, v, ch_pan);
                    }
                    state.select_channel(project, ch_id);
                }
                if resp.hovered() {
                    state.hover_hint = Some(format!("{name} · step {}", i + 1));
                }

                if ui.is_rect_visible(r) {
                    let value = project.patterns[pat_idx]
                        .notes_for_channel(ch_id)
                        .and_then(|n| cell(n, pitch, i, step_ticks));
                    let base = if (i / 4) % 2 == 1 { theme.step_odd } else { theme.step_even };
                    let fill = match value {
                        Some(v) if v < 90 => tint(base, ch_color, 0.5),
                        Some(_) => ch_color,
                        None if resp.hovered() => tint(base, theme.text_primary, 0.12),
                        None => base,
                    };
                    let p = ui.painter();
                    p.rect_filled(r, 4.0, fill);
                    if value.is_some() {
                        p.line_segment(
                            [Pos2::new(r.left() + 2.0, r.bottom() - 1.5), Pos2::new(r.right() - 2.0, r.bottom() - 1.5)],
                            Stroke::new(2.0_f32, Color32::from_black_alpha(46)),
                        );
                    }
                    if layout.play_step == Some(i) {
                        p.rect_stroke(r, 4.0, Stroke::new(1.8_f32, Color32::from_white_alpha(210)), egui::StrokeKind::Inside);
                    }
                }
            }
        });
        ui.add_space(2.0);
    }

    if changed {
        state.mark_mutated();
    }
    // ---- row and kit tools (each is one undo step)
    if row_op.is_none() && kit_op.is_none() {
        return;
    }
    let before = project.clone();
    let mut dice = Dice::new(state.now + f64::from(ch_id));
    let Some(notes) = project.patterns[pat_idx].notes_for_channel_mut(ch_id) else {
        return;
    };
    if let Some((pitch, kind, op)) = row_op {
        let mut row = read_row(notes, pitch, steps, step_ticks);
        apply_row_op(&mut row, kind, op, &mut dice);
        write_row(notes, pitch, step_ticks, &row);
    }
    if let Some(op) = kit_op {
        let shown = visible_pads(&kit, notes, state.drum_grid_all_pads);
        match op {
            KitOp::Groove => {
                for (pad_idx, _, pitch) in &shown {
                    let kind = kit.pads[*pad_idx].synth_voice;
                    let mut row = read_row(notes, *pitch, steps, step_ticks);
                    for (i, v) in row.iter_mut().enumerate() {
                        let hit = dice.next() < groove_chance(kind, i % 16);
                        *v = hit.then(|| if kind != DrumVoiceKind::Kick && dice.next() < 0.25 { SOFT } else { LOUD });
                    }
                    if kind == DrumVoiceKind::Crash {
                        row[0] = (dice.next() < 0.25).then_some(LOUD);
                    }
                    write_row(notes, *pitch, step_ticks, &row);
                }
                // An open hat silences the closed hat on the same step.
                let open = shown.iter().find(|(i, _, _)| kit.pads[*i].synth_voice == DrumVoiceKind::OpenHat).map(|r| r.2);
                let closed = shown.iter().find(|(i, _, _)| kit.pads[*i].synth_voice == DrumVoiceKind::ClosedHat).map(|r| r.2);
                if let (Some(o), Some(c)) = (open, closed) {
                    let open_row = read_row(notes, o, steps, step_ticks);
                    let mut closed_row = read_row(notes, c, steps, step_ticks);
                    for (cv, ov) in closed_row.iter_mut().zip(&open_row) {
                        if ov.is_some() {
                            *cv = None;
                        }
                    }
                    write_row(notes, c, step_ticks, &closed_row);
                }
                state.status_message = "Generated a new groove".to_string();
            }
            KitOp::Humanize => {
                for n in notes.iter_mut() {
                    let step = (n.start_tick / step_ticks) as usize;
                    let accent = if step % 4 == 0 { 1.0 } else { 0.75 };
                    let v = (accent + (dice.next() - 0.5) * 0.3).clamp(0.35, 1.0);
                    n.velocity = (v * 127.0).round() as u8;
                }
                state.status_message = "Humanized the velocities".to_string();
            }
            KitOp::Shift(dir) => {
                for (_, _, pitch) in &shown {
                    let mut row = read_row(notes, *pitch, steps, step_ticks);
                    rotate(&mut row, dir);
                    write_row(notes, *pitch, step_ticks, &row);
                }
            }
            KitOp::Clear => {
                let end = steps as u32 * step_ticks;
                notes.retain(|n| n.start_tick >= end);
            }
        }
    }
    state.commit_if_changed(undo, &before, project);
}

fn rotate(row: &mut [Option<u8>], dir: i32) {
    if row.is_empty() {
        return;
    }
    if dir > 0 {
        row.rotate_right(dir as usize % row.len());
    } else {
        row.rotate_left(dir.unsigned_abs() as usize % row.len());
    }
}

fn apply_row_op(row: &mut [Option<u8>], _kind: DrumVoiceKind, op: RowOp, dice: &mut Dice) {
    match op {
        RowOp::Every(n) => {
            for (i, v) in row.iter_mut().enumerate() {
                *v = (i % n == 0).then_some(LOUD);
            }
        }
        RowOp::Randomize => {
            for v in row.iter_mut() {
                *v = (dice.next() < 0.3).then(|| if dice.next() < 0.3 { SOFT } else { LOUD });
            }
        }
        RowOp::Shift(dir) => rotate(row, dir),
        RowOp::Clear => row.iter_mut().for_each(|v| *v = None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_read_and_write_drum_notes() {
        let mut notes = Vec::new();
        set_cell(&mut notes, 36, 4, 24, Some(LOUD));
        set_cell(&mut notes, 38, 4, 24, Some(SOFT));
        assert_eq!(cell(&notes, 36, 4, 24), Some(LOUD));
        assert_eq!(cell(&notes, 38, 4, 24), Some(SOFT));
        assert_eq!(cell(&notes, 36, 5, 24), None);
        set_cell(&mut notes, 36, 4, 24, None);
        assert_eq!(cell(&notes, 36, 4, 24), None);
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn row_tools_fill_and_shift() {
        let mut notes = vec![Note::with_velocity(0, 24, 42, 90)];
        let mut row = read_row(&notes, 36, 16, 24);
        let mut dice = Dice::new(1.0);
        apply_row_op(&mut row, DrumVoiceKind::Kick, RowOp::Every(4), &mut dice);
        write_row(&mut notes, 36, 24, &row);
        let kicks: Vec<u32> = notes.iter().filter(|n| n.pitch == 36).map(|n| n.start_tick).collect();
        assert_eq!(kicks, vec![0, 96, 192, 288]);
        // Other voices are untouched.
        assert!(notes.iter().any(|n| n.pitch == 42));

        let mut row = read_row(&notes, 36, 16, 24);
        apply_row_op(&mut row, DrumVoiceKind::Kick, RowOp::Shift(1), &mut dice);
        write_row(&mut notes, 36, 24, &row);
        let kicks: Vec<u32> = notes.iter().filter(|n| n.pitch == 36).map(|n| n.start_tick).collect();
        assert_eq!(kicks, vec![24, 120, 216, 312]);
    }

    #[test]
    fn main_voices_come_from_the_default_kit() {
        let kit = daw_core::DrumKitConfig::default();
        let rows = visible_pads(&kit, &[], false);
        let names: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(names[..5], ["Kick", "Snare", "Clap", "Closed Hat", "Open Hat"]);
        assert_eq!(visible_pads(&kit, &[], true).len(), 16);
    }
}
