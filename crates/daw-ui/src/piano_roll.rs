//! Piano Roll editor (C0..B8): ghost notes, scale highlight / snap, chord stamps, multi-note
//! selection with copy / paste / duplicate, and a velocity / pan / mod lane under the grid.

use crate::state::{PianoRollLane, PrDrag, StudioState, UiAudioAction};
use crate::theme::{color32_from_core, tint, with_alpha, StudioTheme};
use crate::widgets::{icon_button, toggle_badge, tool_strip, Icon};
use daw_core::{
    arpeggiate_notes, fl_note_name, humanize_notes, quantize_notes, snap_pitch_to_scale,
    stamp_chord, ArpMode, ChordKind, EditTool, Note, Project, ScaleKind, UndoStack,
};
use eframe::egui::{self, Color32, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, Vec2};

const MIN_MIDI: u8 = 12; // C0 (FL C1)
const MAX_MIDI: u8 = 119; // B8 (FL B9)
const NUM_PITCHES: usize = (MAX_MIDI - MIN_MIDI + 1) as usize; // 108 rows
const KEY_COL_W: f32 = 56.0;
const LANE_H: f32 = 76.0;
/// Empty space before tick 0 so the first note and its lane handle are never cut off.
const GRID_PAD: f32 = 10.0;
/// Horizontal offset between lane handles of notes that start together (chords).
const LANE_DODGE: f32 = 5.0;

const NOTE_CLASS_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

fn notes_mut(project: &mut Project, pat_idx: usize, ch_id: u32) -> Option<&mut Vec<Note>> {
    project.patterns.get_mut(pat_idx)?.notes_for_channel_mut(ch_id)
}

fn floor_to(tick: u32, quantum: u32) -> u32 {
    (tick / quantum.max(1)) * quantum.max(1)
}

fn set_selection(state: &mut StudioState, mut indices: Vec<usize>) {
    indices.sort_unstable();
    indices.dedup();
    state.pr_selection = indices;
}

// ------------------------------------------------------------ selection edits

fn delete_selected(notes: &mut Vec<Note>, state: &mut StudioState) {
    let mut idx = 0usize;
    let selection = std::mem::take(&mut state.pr_selection);
    notes.retain(|_| {
        let keep = selection.binary_search(&idx).is_err();
        idx += 1;
        keep
    });
}

fn copy_selected(notes: &[Note], state: &mut StudioState) {
    let picked: Vec<Note> = state
        .pr_selection
        .iter()
        .filter_map(|&i| notes.get(i).cloned())
        .collect();
    let Some(first) = picked.iter().map(|n| n.start_tick).min() else {
        return;
    };
    state.note_clipboard = picked
        .into_iter()
        .map(|mut n| {
            n.start_tick -= first;
            n
        })
        .collect();
    state.status_message = format!("Copied {} note(s)", state.note_clipboard.len());
}

fn paste_at(notes: &mut Vec<Note>, state: &mut StudioState, at_tick: u32) {
    if state.note_clipboard.is_empty() {
        return;
    }
    let first_new = notes.len();
    for note in &state.note_clipboard {
        let mut copy = note.clone();
        copy.start_tick += at_tick;
        notes.push(copy);
    }
    state.pr_selection = (first_new..notes.len()).collect();
    state.status_message = format!("Pasted {} note(s)", state.note_clipboard.len());
}

fn duplicate_selected(notes: &mut Vec<Note>, state: &mut StudioState, quantum: u32) {
    let picked: Vec<Note> = state
        .pr_selection
        .iter()
        .filter_map(|&i| notes.get(i).cloned())
        .collect();
    let (Some(start), Some(end)) = (
        picked.iter().map(|n| n.start_tick).min(),
        picked.iter().map(|n| n.start_tick + n.duration_ticks).max(),
    ) else {
        return;
    };
    let q = quantum.max(1);
    let span = (end - start).div_ceil(q).max(1) * q;
    let first_new = notes.len();
    for mut note in picked {
        note.start_tick += span;
        notes.push(note);
    }
    state.pr_selection = (first_new..notes.len()).collect();
}

fn shift_selected(notes: &mut [Note], state: &StudioState, tick_delta: i64, pitch_delta: i32) {
    let picked: Vec<usize> = state.pr_selection.iter().copied().filter(|&i| i < notes.len()).collect();
    // Keep the group's shape: stop the whole move when any note would leave the grid.
    let fits = picked.iter().all(|&i| {
        let n = &notes[i];
        let pitch = i32::from(n.pitch) + pitch_delta;
        i64::from(n.start_tick) + tick_delta >= 0
            && pitch >= i32::from(MIN_MIDI)
            && pitch <= i32::from(MAX_MIDI)
    });
    if !fits {
        return;
    }
    for i in picked {
        let n = &mut notes[i];
        n.start_tick = (i64::from(n.start_tick) + tick_delta) as u32;
        n.pitch = (i32::from(n.pitch) + pitch_delta) as u8;
    }
}

// --------------------------------------------------------------------- panel

/// The selected note indices, or every note when nothing is selected.
fn targets_or_all(notes: &[Note], selection: &[usize]) -> Vec<usize> {
    if selection.is_empty() {
        (0..notes.len()).collect()
    } else {
        selection.iter().copied().filter(|&i| i < notes.len()).collect()
    }
}

/// Each target note lasts until the next later start among the targets (chords stay chords);
/// the last group keeps its length.
fn legato(notes: &mut [Note], targets: &[usize]) {
    let mut starts: Vec<u32> = targets.iter().map(|&i| notes[i].start_tick).collect();
    starts.sort_unstable();
    starts.dedup();
    for &i in targets {
        let s = notes[i].start_tick;
        if let Some(&next) = starts.iter().find(|&&t| t > s) {
            notes[i].duration_ticks = (next - s).max(1);
        }
    }
}

/// Mirrors the target notes in time inside the span they cover.
fn reverse(notes: &mut [Note], targets: &[usize]) {
    let Some(lo) = targets.iter().map(|&i| notes[i].start_tick).min() else {
        return;
    };
    let hi = targets
        .iter()
        .map(|&i| notes[i].start_tick + notes[i].duration_ticks)
        .max()
        .unwrap_or(lo);
    for &i in targets {
        let end = notes[i].start_tick + notes[i].duration_ticks;
        notes[i].start_tick = lo + (hi - end);
    }
}

pub fn show_piano_roll(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tool: &mut EditTool,
) {
    let theme = state.theme.clone();
    let ppq = project.ppq.max(1);
    let pat_id = state.active_pattern_id;
    let Some(pat_idx) = project.patterns.iter().position(|p| p.id == pat_id) else {
        ui.label("No active pattern.");
        return;
    };

    let ch_id = state.selected_channel_id;
    let ch_color = project
        .channel_by_id(ch_id)
        .map(|c| color32_from_core(c.color))
        .unwrap_or(theme.accent_primary);

    project.patterns[pat_idx].ensure_channel_rows(ch_id);

    // The selection belongs to one pattern + instrument; forget it when either changes.
    if state.pr_sel_key != (pat_id, ch_id) {
        state.pr_sel_key = (pat_id, ch_id);
        state.pr_selection.clear();
        state.pr_drag = None;
    }
    let note_count = project.patterns[pat_idx]
        .notes_for_channel(ch_id)
        .map(|n| n.len())
        .unwrap_or(0);
    state.pr_selection.retain(|&i| i < note_count);

    let snap_quantum = project.snap.ticks_per_snap(ppq).max(1);

    // 1. Toolbar
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().interact_size.y = 28.0;
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);

        let cur_ch_name = project
            .channel_by_id(ch_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "Instrument".to_string());
        egui::ComboBox::from_id_salt("pr_channel_sel")
            .width(112.0)
            .selected_text(cur_ch_name)
            .show_ui(ui, |ui| {
                let chans: Vec<(u32, String)> = project
                    .channels
                    .iter()
                    .map(|c| (c.id, c.name.clone()))
                    .collect();
                for (cid, cname) in chans {
                    if ui
                        .selectable_label(state.selected_channel_id == cid, cname)
                        .clicked()
                    {
                        state.select_channel(project, cid);
                    }
                }
            })
            .response
            .on_hover_text("Instrument whose notes you are editing");

        if tool_strip(ui, "piano_roll_tools", active_tool, &mut project.snap, &theme) {
            state.mark_mutated();
        }

        ui.separator();

        // Scale highlight + snap to scale
        egui::ComboBox::from_id_salt("pr_scale_root")
            .width(42.0)
            .selected_text(NOTE_CLASS_NAMES[usize::from(state.pr_scale_root % 12)])
            .show_ui(ui, |ui| {
                for (idx, name) in NOTE_CLASS_NAMES.iter().enumerate() {
                    ui.selectable_value(&mut state.pr_scale_root, idx as u8, *name);
                }
            })
            .response
            .on_hover_text("Key");
        let scale_text = state.pr_scale.map(|s| s.name()).unwrap_or("No scale");
        egui::ComboBox::from_id_salt("pr_scale_kind")
            .width(112.0)
            .selected_text(scale_text)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.pr_scale, None, "No scale");
                for &sk in &ScaleKind::ALL {
                    ui.selectable_value(&mut state.pr_scale, Some(sk), sk.name());
                }
            })
            .response
            .on_hover_text("Scale shown in the grid");
        if toggle_badge(
            ui,
            "Stay in scale",
            state.pr_snap_to_scale,
            theme.accent_secondary,
            Vec2::new(100.0, 28.0),
            &theme,
        )
        .on_hover_text("New and moved notes snap to the chosen scale")
        .clicked()
        {
            state.pr_snap_to_scale = !state.pr_snap_to_scale;
        }

        let chord_text = state.pr_chord_stamp.map(|c| c.name()).unwrap_or("Single notes");
        egui::ComboBox::from_id_salt("pr_chord_stamp")
            .width(104.0)
            .selected_text(chord_text)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.pr_chord_stamp, None, "Single notes");
                for &ck in &ChordKind::ALL {
                    ui.selectable_value(&mut state.pr_chord_stamp, Some(ck), ck.name());
                }
            })
            .response
            .on_hover_text("Draw whole chords with one click");

        ui.menu_button("Edit", |ui| {
            ui.set_min_width(200.0);
            let has_sel = !state.pr_selection.is_empty();
            let mut action: Option<&str> = None;
            if ui.add(egui::Button::new("Select all").shortcut_text("Ctrl+A")).clicked() {
                action = Some("all");
            }
            if ui.add_enabled(has_sel, egui::Button::new("Duplicate").shortcut_text("Ctrl+D")).clicked() {
                action = Some("dup");
            }
            if ui.add_enabled(has_sel, egui::Button::new("Delete").shortcut_text("Del")).clicked() {
                action = Some("del");
            }
            if ui.add_enabled(has_sel, egui::Button::new("Octave up").shortcut_text("Shift+Up")).clicked() {
                action = Some("up");
            }
            if ui.add_enabled(has_sel, egui::Button::new("Octave down").shortcut_text("Shift+Down")).clicked() {
                action = Some("down");
            }
            ui.separator();
            if ui
                .button("Quantize")
                .on_hover_text("Move every note of this instrument onto the snap grid")
                .clicked()
            {
                action = Some("quantize");
            }
            if ui
                .button("Humanize")
                .on_hover_text("Add small timing and velocity variations")
                .clicked()
            {
                action = Some("humanize");
            }
            if ui
                .button("Legato")
                .on_hover_text("Stretch every note up to the next one (selected notes, or all)")
                .clicked()
            {
                action = Some("legato");
            }
            if ui
                .add_enabled(state.pr_scale.is_some(), egui::Button::new("Snap to scale"))
                .on_hover_text("Move notes that are off the chosen scale onto it (selected notes, or all)")
                .clicked()
            {
                action = Some("scale");
            }
            if ui
                .button("Reverse")
                .on_hover_text("Play the notes backwards (selected notes, or all)")
                .clicked()
            {
                action = Some("reverse");
            }
            ui.menu_button("Arpeggiate", |ui| {
                ui.set_min_width(175.0);
                for (mode, lbl) in [
                    (ArpMode::Up, "Up"),
                    (ArpMode::Down, "Down"),
                    (ArpMode::UpDown, "Up / Down"),
                    (ArpMode::AsPlayed, "As played"),
                    (ArpMode::Random, "Random"),
                ] {
                    ui.radio_value(&mut state.pr_arp_mode, mode, lbl);
                }
                ui.add(egui::Slider::new(&mut state.pr_arp_octaves, 1..=4).text("Octaves"));
                if ui.button("Apply").clicked() {
                    action = Some("arp");
                }
            });

            if let Some(action) = action {
                ui.close_menu();
                let before = project.clone();
                if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
                    match action {
                        "all" => state.pr_selection = (0..notes.len()).collect(),
                        "dup" => duplicate_selected(notes, state, snap_quantum),
                        "del" => delete_selected(notes, state),
                        "up" => shift_selected(notes, state, 0, 12),
                        "down" => shift_selected(notes, state, 0, -12),
                        "quantize" => {
                            quantize_notes(notes, snap_quantum.max(6), 1.0);
                            state.status_message = "Notes moved onto the grid".to_string();
                        }
                        "humanize" => {
                            let seed = u64::from(pat_id) ^ (u64::from(ch_id) << 16) ^ (notes.len() as u64);
                            humanize_notes(notes, 4, 12, seed);
                            state.status_message = "Humanized the notes".to_string();
                        }
                        "legato" => {
                            let targets = targets_or_all(notes, &state.pr_selection);
                            legato(notes, &targets);
                            state.status_message = "Notes now run into each other".to_string();
                        }
                        "scale" => {
                            if let Some(scale) = state.pr_scale {
                                let root = state.pr_scale_root % 12;
                                let mut moved = 0;
                                for i in targets_or_all(notes, &state.pr_selection) {
                                    let snapped = snap_pitch_to_scale(notes[i].pitch, root, scale);
                                    if snapped != notes[i].pitch {
                                        notes[i].pitch = snapped;
                                        moved += 1;
                                    }
                                }
                                state.status_message = format!("Moved {moved} note(s) onto the scale");
                            }
                        }
                        "reverse" => {
                            let targets = targets_or_all(notes, &state.pr_selection);
                            reverse(notes, &targets);
                            state.status_message = "Reversed the notes".to_string();
                        }
                        "arp" => {
                            if !notes.is_empty() {
                                *notes = arpeggiate_notes(
                                    notes,
                                    snap_quantum.max(12),
                                    state.pr_arp_octaves,
                                    state.pr_arp_mode,
                                );
                                state.pr_selection.clear();
                                state.status_message = "Arpeggiated the notes".to_string();
                            }
                        }
                        _ => {}
                    }
                }
                state.commit_if_changed(undo, &before, project);
            }
        });

        // Zoom out / in stay together: when the toolbar wraps they move as one pair.
        if ui.available_size_before_wrap().x < 28.0 * 2.0 + 4.0 {
            ui.end_row();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, Icon::Minus, Vec2::splat(28.0), true, &theme)
                .on_hover_text("Zoom out  (Ctrl+wheel)")
                .clicked()
            {
                state.pr_zoom_x = (state.pr_zoom_x / 1.25).clamp(40.0, 220.0);
            }
            if icon_button(ui, Icon::Plus, Vec2::splat(28.0), true, &theme)
                .on_hover_text("Zoom in  (Ctrl+wheel)")
                .clicked()
            {
                state.pr_zoom_x = (state.pr_zoom_x * 1.25).clamp(40.0, 220.0);
            }
        });
    });

    ui.add_space(2.0);

    handle_edit_keys(ui, project, undo, state, pat_idx, ch_id, snap_quantum);

    // 2. Note grid + lane
    let px_per_beat = state.pr_zoom_x;
    let px_per_tick = px_per_beat / f32::from(ppq);
    let row_h = state.pr_row_height;
    let bar_ticks = u32::from(ppq) * 4;
    let pat_ticks = project.patterns[pat_idx]
        .length_ticks(ppq)
        .max(bar_ticks * 4);
    // One spare bar after the last note so there is always room to keep writing.
    let grid_w = ((pat_ticks + bar_ticks) as f32 * px_per_tick + GRID_PAD).max(800.0);
    let grid_h = NUM_PITCHES as f32 * row_h;

    let body_h = (ui.available_height() - LANE_H - 12.0).max(90.0);

    // Ctrl + mouse wheel zooms the note grid.
    if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
        let zoom = ui.input(|i| i.zoom_delta());
        if (zoom - 1.0).abs() > 1e-3 {
            state.pr_zoom_x = (state.pr_zoom_x * zoom).clamp(40.0, 220.0);
        }
    }

    // One scroll area for both axes with the piano keys pinned to the left edge.
    let mut scroll_area = egui::ScrollArea::both()
        .id_salt("piano_roll_scroll")
        .auto_shrink([false, false])
        .max_height(body_h);
    // Only on first open / project load: center around the first note (or middle C).
    if state.pr_needs_initial_scroll {
        let target_midi = project.patterns[pat_idx]
            .notes_for_channel(ch_id)
            .and_then(|ns| ns.first().map(|n| n.pitch))
            .unwrap_or(60)
            .clamp(MIN_MIDI, MAX_MIDI);
        let row_idx = f32::from(MAX_MIDI - target_midi);
        let y_off = (row_idx * row_h - body_h * 0.45).max(0.0);
        scroll_area = scroll_area.vertical_scroll_offset(y_off);
        state.pr_needs_initial_scroll = false;
    }

    let tool = *active_tool;
    let scroll_out = scroll_area.show_viewport(ui, |ui, viewport| {
        let content = Vec2::new((KEY_COL_W + grid_w).max(viewport.width()), grid_h);
        let (full_rect, _) = ui.allocate_exact_size(content, Sense::hover());
        let grid_rect = Rect::from_min_max(
            Pos2::new(full_rect.left() + KEY_COL_W, full_rect.top()),
            full_rect.max,
        );
        draw_note_grid(
            ui,
            grid_rect,
            project,
            undo,
            state,
            pat_idx,
            ch_id,
            ch_color,
            tool,
            px_per_tick,
            row_h,
            &theme,
        );

        let keys_rect = Rect::from_min_size(
            Pos2::new(full_rect.left() + viewport.min.x, full_rect.top()),
            Vec2::new(KEY_COL_W, grid_h),
        );
        draw_piano_keys(ui, keys_rect, project, state, ch_id, row_h, &theme);
    });
    let horiz_scroll_x = scroll_out.state.offset.x;
    let viewport_w = scroll_out.inner_rect.width() - KEY_COL_W;

    ui.add_space(2.0);

    // 3. Velocity / pan / mod lane, lined up with the grid above it
    draw_bottom_param_lane(
        ui,
        project,
        state,
        pat_idx,
        ch_id,
        ch_color,
        px_per_tick,
        horiz_scroll_x,
        viewport_w,
        &theme,
    );
}

/// Keyboard editing of the selected notes.
fn handle_edit_keys(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    pat_idx: usize,
    ch_id: u32,
    snap_quantum: u32,
) {
    if ui.ctx().wants_keyboard_input() || state.rename.is_some() || state.pending_action.is_some() {
        return;
    }
    let ppq = project.ppq.max(1);
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift));
    let pressed = |key: egui::Key| ui.input(|i| i.key_pressed(key));
    let (mut copy, mut cut, mut paste) = (false, false, false);
    ui.input(|i| {
        for event in &i.events {
            match event {
                egui::Event::Copy => copy = true,
                egui::Event::Cut => cut = true,
                egui::Event::Paste(_) => paste = true,
                _ => {}
            }
        }
    });
    // Ctrl+V only reaches the app as a Paste event when the clipboard holds text, so the
    // key itself is checked too.
    if ctrl && pressed(egui::Key::V) {
        paste = true;
    }

    let has_sel = !state.pr_selection.is_empty();
    let delete = has_sel && (pressed(egui::Key::Delete) || pressed(egui::Key::Backspace));
    let select_all = ctrl && pressed(egui::Key::A);
    let duplicate = has_sel && ctrl && pressed(egui::Key::D);
    let step = i64::from(snap_quantum.max(1));
    let mut tick_delta = 0_i64;
    let mut pitch_delta = 0_i32;
    if has_sel && !ctrl && !state.typing_keys {
        if pressed(egui::Key::ArrowUp) {
            pitch_delta = if shift { 12 } else { 1 };
        } else if pressed(egui::Key::ArrowDown) {
            pitch_delta = if shift { -12 } else { -1 };
        } else if pressed(egui::Key::ArrowLeft) {
            tick_delta = -step;
        } else if pressed(egui::Key::ArrowRight) {
            tick_delta = step;
        }
    }
    if has_sel && pressed(egui::Key::Escape) {
        state.pr_selection.clear();
    }

    if !(copy || cut || paste || delete || select_all || duplicate || tick_delta != 0 || pitch_delta != 0) {
        return;
    }
    if delete || duplicate {
        state.delete_key_used = true;
    }

    let pat_len = project.patterns[pat_idx].length_ticks(ppq).max(1);
    let paste_tick = floor_to((state.meters.playhead_ticks.max(0.0) as u32) % pat_len, snap_quantum);
    let before = project.clone();
    if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
        if copy || cut {
            copy_selected(notes, state);
            ui.ctx().copy_text("4P Studio notes".to_string());
        }
        if cut || delete {
            delete_selected(notes, state);
        }
        if paste {
            paste_at(notes, state, paste_tick);
        }
        if select_all {
            state.pr_selection = (0..notes.len()).collect();
        }
        if duplicate {
            duplicate_selected(notes, state, snap_quantum);
        }
        if tick_delta != 0 || pitch_delta != 0 {
            shift_selected(notes, state, tick_delta, pitch_delta);
        }
    }
    state.commit_if_changed(undo, &before, project);
}

fn draw_piano_keys(
    ui: &mut egui::Ui,
    keys_rect: Rect,
    project: &Project,
    state: &mut StudioState,
    ch_id: u32,
    row_h: f32,
    theme: &StudioTheme,
) {
    let resp = ui.interact(keys_rect, Id::new("piano_roll_keys"), Sense::click_and_drag());
    let ch_pan = project.channel_by_id(ch_id).map(|c| c.pan).unwrap_or(0.0);

    // A key sounds for exactly as long as the mouse button is held on it; sliding plays a
    // glissando. The app shell releases `held_key` when the button goes up anywhere.
    let primary_down = ui.input(|i| i.pointer.primary_down());
    if resp.is_pointer_button_down_on() && primary_down {
        if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
            let row = ((pos.y - keys_rect.top()) / row_h).floor() as i32;
            let pitch = (i32::from(MAX_MIDI) - row).clamp(i32::from(MIN_MIDI), i32::from(MAX_MIDI)) as u8;
            if state.held_key != Some((ch_id, pitch)) {
                if let Some((old_ch, old_pitch)) = state.held_key.take() {
                    state.push_action(UiAudioAction::ReleaseNote {
                        channel_id: old_ch,
                        pitch: old_pitch,
                    });
                }
                state.push_action(UiAudioAction::TriggerNote {
                    channel_id: ch_id,
                    pitch,
                    velocity: 108,
                    pan: ch_pan,
                });
                state.held_key = Some((ch_id, pitch));
            }
        }
    }
    if resp.hovered() {
        state.hover_hint = Some("Click or drag on the keys to hear the instrument".to_string());
    }

    let held_pitch = state.held_key.filter(|(ch, _)| *ch == ch_id).map(|(_, p)| p);
    let p = ui.painter();
    for row_idx in 0..NUM_PITCHES {
        let pitch = MAX_MIDI - row_idx as u8;
        let y = keys_rect.top() + row_idx as f32 * row_h;
        let r = Rect::from_min_size(Pos2::new(keys_rect.left(), y), Vec2::new(KEY_COL_W, row_h));
        if !ui.is_rect_visible(r) {
            continue;
        }
        let pc = pitch % 12;
        let is_black = matches!(pc, 1 | 3 | 6 | 8 | 10);
        let is_held = held_pitch == Some(pitch);
        let fill = if is_held {
            theme.accent_primary
        } else if is_black {
            Color32::from_rgb(0x1E, 0x1B, 0x27)
        } else {
            Color32::from_rgb(0xEC, 0xE6, 0xF0)
        };
        p.rect_filled(r, 0.0, fill);
        p.rect_stroke(
            r,
            0.0,
            Stroke::new(0.6_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );
        if pc == 0 {
            p.text(
                Pos2::new(r.right() - 4.0, r.center().y),
                egui::Align2::RIGHT_CENTER,
                fl_note_name(pitch),
                FontId::monospace(11.0),
                Color32::from_rgb(0x15, 0x13, 0x1C),
            );
        } else if is_black && !is_held {
            let cap = Rect::from_min_size(r.min, Vec2::new(KEY_COL_W * 0.62, row_h));
            p.rect_filled(cap, 0.0, Color32::from_rgb(0x0D, 0x0C, 0x12));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_note_grid(
    ui: &mut egui::Ui,
    grid_rect: Rect,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    pat_idx: usize,
    ch_id: u32,
    ch_color: Color32,
    active_tool: EditTool,
    px_per_tick: f32,
    row_h: f32,
    theme: &StudioTheme,
) {
    let resp = ui.interact(
        grid_rect,
        Id::new("piano_roll_note_grid"),
        Sense::click_and_drag(),
    );
    let ppq = project.ppq.max(1);
    let beat_ticks = u32::from(ppq);
    let bar_ticks = beat_ticks * 4;
    let move_quantum = project.snap.ticks_per_snap(ppq).max(1);
    let snap_quantum = move_quantum.max(6);
    let origin_x = grid_rect.left() + GRID_PAD;
    let x_of = |tick: u32| origin_x + tick as f32 * px_per_tick;
    let tick_of = |x: f32| ((x - origin_x).max(0.0) / px_per_tick) as u32;
    let rect_of = |n: &Note| note_screen_rect(n, origin_x, grid_rect.top(), px_per_tick, row_h);
    let visible = ui.clip_rect();

    // 1. Background pitch rows + grid lines
    if ui.is_rect_visible(grid_rect) {
        let p = ui.painter();
        p.rect_filled(grid_rect, 0.0, theme.pr_grid_back);

        for row_idx in 0..NUM_PITCHES {
            let pitch = MAX_MIDI - row_idx as u8;
            let y = grid_rect.top() + row_idx as f32 * row_h;
            let row_rect = Rect::from_min_size(
                Pos2::new(grid_rect.left(), y),
                Vec2::new(grid_rect.width(), row_h),
            );
            if !ui.is_rect_visible(row_rect) {
                continue;
            }
            let pc = pitch % 12;
            let is_black = matches!(pc, 1 | 3 | 6 | 8 | 10);
            let in_scale = state
                .pr_scale
                .is_none_or(|sk| sk.contains_pitch(state.pr_scale_root, pitch));

            if state.pr_scale.is_some() {
                if !in_scale {
                    p.rect_filled(row_rect, 0.0, with_alpha(theme.bg_surface_alt, 120));
                } else if pc == state.pr_scale_root % 12 {
                    p.rect_filled(row_rect, 0.0, with_alpha(theme.accent_secondary, 7));
                }
            } else if is_black {
                p.rect_filled(row_rect, 0.0, with_alpha(theme.bg_surface_alt, 110));
            }
            p.line_segment(
                [Pos2::new(row_rect.left(), row_rect.bottom()), Pos2::new(row_rect.right(), row_rect.bottom())],
                Stroke::new(0.6_f32, with_alpha(theme.border_subtle, if pc == 0 { 190 } else { 75 })),
            );
        }

        // Vertical step / beat / bar lines (only the visible ones)
        let step_t = (u32::from(ppq) / 4).max(1);
        let first = floor_to(tick_of(visible.left()), step_t);
        let last = tick_of(visible.right().min(grid_rect.right())) + step_t;
        let mut t = first;
        while t <= last {
            let x = x_of(t);
            let is_bar = t.is_multiple_of(bar_ticks);
            let is_beat = t.is_multiple_of(beat_ticks);
            let col = if is_bar {
                with_alpha(theme.text_muted, 110)
            } else if is_beat {
                with_alpha(theme.border_subtle, 170)
            } else {
                with_alpha(theme.border_subtle, 55)
            };
            p.line_segment([Pos2::new(x, grid_rect.top()), Pos2::new(x, grid_rect.bottom())], Stroke::new(1.0_f32, col));
            if is_bar {
                p.text(
                    Pos2::new(x + 3.0, visible.top().max(grid_rect.top()) + 2.0),
                    egui::Align2::LEFT_TOP,
                    format!("{}", t / bar_ticks + 1),
                    FontId::monospace(11.0),
                    with_alpha(theme.text_muted, 200),
                );
            }
            t += step_t;
        }
    }

    // 2. Ghost notes from the other instruments in this pattern
    {
        let p = ui.painter();
        for (other_id, other_notes) in &project.patterns[pat_idx].notes {
            if *other_id == ch_id {
                continue;
            }
            for n in other_notes {
                if n.pitch < MIN_MIDI || n.pitch > MAX_MIDI {
                    continue;
                }
                let r = rect_of(n);
                if ui.is_rect_visible(r) {
                    p.rect_filled(r, 2.0, with_alpha(theme.text_muted, 30));
                    p.rect_stroke(
                        r,
                        2.0,
                        Stroke::new(0.8_f32, with_alpha(theme.text_muted, 60)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
    }

    // 3. Notes of the edited instrument
    if let Some(notes) = project.patterns[pat_idx].notes_for_channel(ch_id) {
        let p = ui.painter();
        for (idx, n) in notes.iter().enumerate() {
            if n.pitch < MIN_MIDI || n.pitch > MAX_MIDI {
                continue;
            }
            let r = rect_of(n);
            if !ui.is_rect_visible(r) {
                continue;
            }
            let selected = state.pr_selection.binary_search(&idx).is_ok();
            let note_col = if n.color_group > 0 {
                theme.note_colors[usize::from(n.color_group % 16)]
            } else {
                ch_color
            };
            let vel_bright = 0.55 + 0.45 * (f32::from(n.velocity) / 127.0);
            let fill = tint(theme.bg_surface, note_col, vel_bright);
            p.rect_filled(r, 3.0, fill);
            p.rect_stroke(
                r,
                3.0,
                if selected {
                    Stroke::new(2.0_f32, theme.text_primary)
                } else {
                    Stroke::new(1.0_f32, note_col)
                },
                egui::StrokeKind::Inside,
            );
            if r.width() >= 24.0 {
                p.text(
                    Pos2::new(r.left() + 4.0, r.center().y),
                    egui::Align2::LEFT_CENTER,
                    fl_note_name(n.pitch),
                    FontId::proportional(11.0),
                    crate::theme::ON_ACCENT,
                );
            }
        }
    }

    // 4. Pattern playhead line
    {
        let pat_len = project.patterns[pat_idx].length_ticks(ppq).max(1) as f64;
        let local_tick = state.meters.playhead_ticks.max(0.0) % pat_len;
        let px = origin_x + local_tick as f32 * px_per_tick;
        let col = if state.meters.playing {
            theme.accent_secondary
        } else {
            with_alpha(theme.accent_primary, 170)
        };
        ui.painter().line_segment(
            [Pos2::new(px, grid_rect.top()), Pos2::new(px, grid_rect.bottom())],
            Stroke::new(1.4_f32, col),
        );
    }

    // 5. Editing
    let ch_pan = project.channel_by_id(ch_id).map(|c| c.pan).unwrap_or(0.0);
    let (primary_pressed, primary_down, shift) = ui.input(|i| {
        (i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift)
    });
    let pointer_pos = ui.input(|i| i.pointer.latest_pos());
    if !primary_down {
        state.pr_drag = None;
    }
    let Some(pos) = pointer_pos else {
        return;
    };

    let pitch_at = |y: f32, state: &StudioState| -> u8 {
        let row = ((y - grid_rect.top()) / row_h).floor() as i32;
        let pitch = (i32::from(MAX_MIDI) - row).clamp(i32::from(MIN_MIDI), i32::from(MAX_MIDI)) as u8;
        match (state.pr_snap_to_scale, state.pr_scale) {
            (true, Some(sk)) => snap_pitch_to_scale(pitch, state.pr_scale_root, sk),
            _ => pitch,
        }
    };
    let hit_idx = project.patterns[pat_idx]
        .notes_for_channel(ch_id)
        .and_then(|notes| {
            notes.iter().rposition(|n| {
                n.pitch >= MIN_MIDI && n.pitch <= MAX_MIDI && rect_of(n).contains(pos)
            })
        });
    let near_right_edge = |project: &Project, idx: usize| {
        project.patterns[pat_idx]
            .notes_for_channel(ch_id)
            .and_then(|notes| notes.get(idx))
            .is_some_and(|n| {
                let r = rect_of(n);
                r.width() > 12.0 && (r.right() - pos.x).abs() <= 6.0
            })
    };

    if resp.hovered() && state.pr_drag.is_none() {
        match hit_idx {
            Some(idx) if active_tool != EditTool::Erase && active_tool != EditTool::Slice => {
                if near_right_edge(project, idx) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                } else {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                state.hover_hint = Some(
                    "Drag to move, drag the right edge to resize, right-click to delete, Shift+click to add to the selection"
                        .to_string(),
                );
            }
            _ => {
                state.hover_hint = Some(match active_tool {
                    EditTool::Draw => "Click to add a note, then drag to set its length".to_string(),
                    EditTool::Erase => "Click or drag across notes to delete them".to_string(),
                    EditTool::Slice => "Click a note to cut it in two".to_string(),
                    EditTool::Select => "Drag a box around notes to select them".to_string(),
                });
            }
        }
    }

    // Right-click deletes the note under the pointer.
    if resp.secondary_clicked() {
        if let Some(idx) = hit_idx {
            let before = project.clone();
            if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
                notes.remove(idx);
            }
            state.pr_selection.clear();
            state.commit_if_changed(undo, &before, project);
            return;
        }
    }

    // ---- press
    if resp.is_pointer_button_down_on() && primary_pressed {
        let raw_tick = tick_of(pos.x);
        let snapped_tick = floor_to(raw_tick, snap_quantum);
        let pitch = pitch_at(pos.y, state);

        match (active_tool, hit_idx) {
            (EditTool::Erase, hit) => {
                if let (Some(idx), Some(notes)) = (hit, notes_mut(project, pat_idx, ch_id)) {
                    notes.remove(idx);
                    state.mark_mutated();
                }
                state.pr_selection.clear();
                state.pr_drag = Some(PrDrag::Erase);
            }
            (EditTool::Slice, Some(idx)) => {
                let cut = floor_to(raw_tick, move_quantum);
                if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
                    let (start, end) = (notes[idx].start_tick, notes[idx].start_tick + notes[idx].duration_ticks);
                    if cut > start && cut < end {
                        let mut right = notes[idx].clone();
                        right.start_tick = cut;
                        right.duration_ticks = end - cut;
                        notes[idx].duration_ticks = cut - start;
                        notes.push(right);
                        state.mark_mutated();
                    }
                }
                state.pr_selection.clear();
            }
            (EditTool::Slice, None) => {}
            (_, Some(idx)) => {
                if shift {
                    match state.pr_selection.binary_search(&idx) {
                        Ok(at) => {
                            state.pr_selection.remove(at);
                        }
                        Err(at) => state.pr_selection.insert(at, idx),
                    }
                } else {
                    if state.pr_selection.binary_search(&idx).is_err() {
                        state.pr_selection = vec![idx];
                    }
                    let resize = near_right_edge(project, idx);
                    if let Some(notes) = project.patterns[pat_idx].notes_for_channel(ch_id) {
                        let hit_note = &notes[idx];
                        state.audition_note(ch_id, hit_note.pitch, hit_note.velocity, ch_pan);
                        state.pr_last_note_dur_ticks = hit_note.duration_ticks.max(snap_quantum);
                        state.pr_drag = Some(if resize {
                            PrDrag::Resize {
                                press_tick: raw_tick,
                                originals: state
                                    .pr_selection
                                    .iter()
                                    .filter_map(|&i| notes.get(i).map(|n| (i, n.duration_ticks)))
                                    .collect(),
                            }
                        } else {
                            PrDrag::Move {
                                press_tick: raw_tick,
                                press_pitch: pitch_at(pos.y, state),
                                originals: state
                                    .pr_selection
                                    .iter()
                                    .filter_map(|&i| notes.get(i).map(|n| (i, n.start_tick, n.pitch)))
                                    .collect(),
                            }
                        });
                    }
                }
            }
            (EditTool::Draw, None) => {
                let dur = state.pr_last_note_dur_ticks.max(snap_quantum);
                if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
                    let first_new = notes.len();
                    if let Some(chord) = state.pr_chord_stamp {
                        notes.extend(
                            stamp_chord(snapped_tick, dur, pitch, chord, 100)
                                .into_iter()
                                .filter(|n| n.pitch >= MIN_MIDI && n.pitch <= MAX_MIDI),
                        );
                    } else {
                        notes.push(Note::new(snapped_tick, dur, pitch));
                    }
                    let new_range: Vec<usize> = (first_new..notes.len()).collect();
                    let originals: Vec<(usize, u32)> =
                        new_range.iter().map(|&i| (i, notes[i].duration_ticks)).collect();
                    let pitches: Vec<u8> = new_range.iter().map(|&i| notes[i].pitch).collect();
                    state.pr_selection = new_range;
                    state.pr_drag = Some(PrDrag::Resize { press_tick: raw_tick, originals });
                    for p in pitches {
                        state.audition_note(ch_id, p, 100, ch_pan);
                    }
                    state.mark_mutated();
                }
            }
            (EditTool::Select, None) => {
                let base = if shift { state.pr_selection.clone() } else { Vec::new() };
                state.pr_selection = base.clone();
                state.pr_drag = Some(PrDrag::Band {
                    start_x: pos.x - grid_rect.left(),
                    start_y: pos.y - grid_rect.top(),
                    base,
                });
            }
        }
        return;
    }

    // ---- drag
    if !primary_down {
        return;
    }
    let Some(drag) = state.pr_drag.clone() else {
        return;
    };
    let raw_tick = tick_of(pos.x);
    match drag {
        PrDrag::Move { press_tick, press_pitch, originals } => {
            let mut tick_delta =
                i64::from(floor_to(raw_tick, move_quantum)) - i64::from(floor_to(press_tick, move_quantum));
            let mut pitch_delta = i32::from(pitch_at(pos.y, state)) - i32::from(press_pitch);
            // Keep the whole group inside the grid.
            let min_start = originals.iter().map(|o| i64::from(o.1)).min().unwrap_or(0);
            tick_delta = tick_delta.max(-min_start);
            let lowest = originals.iter().map(|o| i32::from(o.2)).min().unwrap_or(60);
            let highest = originals.iter().map(|o| i32::from(o.2)).max().unwrap_or(60);
            pitch_delta = pitch_delta
                .max(i32::from(MIN_MIDI) - lowest)
                .min(i32::from(MAX_MIDI) - highest);
            let single = originals.len() == 1;
            let mut changed = false;
            let mut sounded: Option<(u8, u8)> = None;
            if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
                for (idx, start, pitch) in originals {
                    let Some(note) = notes.get_mut(idx) else { continue };
                    let new_start = (i64::from(start) + tick_delta) as u32;
                    let new_pitch = (i32::from(pitch) + pitch_delta) as u8;
                    if note.start_tick != new_start || note.pitch != new_pitch {
                        if single && note.pitch != new_pitch {
                            sounded = Some((new_pitch, note.velocity));
                        }
                        note.start_tick = new_start;
                        note.pitch = new_pitch;
                        changed = true;
                    }
                }
            }
            if let Some((pitch, velocity)) = sounded {
                state.audition_note(ch_id, pitch, velocity, ch_pan);
            }
            if changed {
                state.mark_mutated();
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        PrDrag::Resize { press_tick, originals } => {
            let delta =
                i64::from(floor_to(raw_tick + move_quantum / 2, move_quantum)) - i64::from(floor_to(press_tick, move_quantum));
            let mut changed = false;
            let mut last_dur = None;
            if let Some(notes) = notes_mut(project, pat_idx, ch_id) {
                for (idx, dur) in originals {
                    let Some(note) = notes.get_mut(idx) else { continue };
                    let new_dur = (i64::from(dur) + delta).max(i64::from(snap_quantum)) as u32;
                    if note.duration_ticks != new_dur {
                        note.duration_ticks = new_dur;
                        changed = true;
                    }
                    last_dur = Some(new_dur);
                }
            }
            if let Some(dur) = last_dur {
                state.pr_last_note_dur_ticks = dur;
            }
            if changed {
                state.mark_mutated();
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        PrDrag::Erase => {
            if let (Some(idx), Some(notes)) = (hit_idx, notes_mut(project, pat_idx, ch_id)) {
                notes.remove(idx);
                state.mark_mutated();
            }
        }
        PrDrag::Band { start_x, start_y, base } => {
            let start = Pos2::new(grid_rect.left() + start_x, grid_rect.top() + start_y);
            let band = Rect::from_two_pos(start, pos);
            let mut picked = base;
            if let Some(notes) = project.patterns[pat_idx].notes_for_channel(ch_id) {
                picked.extend(
                    notes
                        .iter()
                        .enumerate()
                        .filter(|(_, n)| rect_of(n).intersects(band))
                        .map(|(i, _)| i),
                );
            }
            set_selection(state, picked);
            ui.painter().rect_filled(band, 2.0, with_alpha(theme.accent_secondary, 28));
            ui.painter().rect_stroke(
                band,
                2.0,
                Stroke::new(1.0_f32, theme.accent_secondary),
                egui::StrokeKind::Inside,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bottom_param_lane(
    ui: &mut egui::Ui,
    project: &mut Project,
    state: &mut StudioState,
    pat_idx: usize,
    ch_id: u32,
    ch_color: Color32,
    px_per_tick: f32,
    horiz_scroll_x: f32,
    viewport_w: f32,
    theme: &StudioTheme,
) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;

        // Lane picker, as wide as the piano keys so the lane lines up with the grid.
        ui.allocate_ui_with_layout(
            Vec2::new(KEY_COL_W, LANE_H),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.spacing_mut().interact_size.y = 16.0;
                ui.spacing_mut().button_padding = Vec2::new(5.0, 1.0);
                for (lane, label, tip) in [
                    (PianoRollLane::Velocity, "Velocity", "How hard each note is played"),
                    (PianoRollLane::Pan, "Pan", "Left / right position of each note"),
                    (PianoRollLane::ModX, "Mod X", "Per-note filter cutoff"),
                    (PianoRollLane::ModY, "Mod Y", "Per-note filter resonance"),
                ] {
                    ui.selectable_value(&mut state.pr_lane, lane, RichText::new(label).size(11.5))
                        .on_hover_text(tip);
                }
            },
        );

        let lane_w = viewport_w.max(200.0);
        let (lane_rect, lane_resp) =
            ui.allocate_exact_size(Vec2::new(lane_w, LANE_H), Sense::click_and_drag());
        let p = ui.painter_at(lane_rect);
        p.rect_filled(lane_rect, 3.0, theme.bg_canvas);
        p.rect_stroke(
            lane_rect,
            3.0,
            Stroke::new(1.0_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );

        let y_top = lane_rect.top() + 8.0;
        let y_bot = lane_rect.bottom() - 6.0;
        let bipolar = state.pr_lane == PianoRollLane::Pan;
        let mid_y = (y_top + y_bot) * 0.5;
        if bipolar {
            p.line_segment(
                [Pos2::new(lane_rect.left(), mid_y), Pos2::new(lane_rect.right(), mid_y)],
                Stroke::new(1.0_f32, theme.border_subtle),
            );
        }

        let lane = state.pr_lane;
        let value_of = |note: &Note| -> f32 {
            match lane {
                PianoRollLane::Velocity => f32::from(note.velocity) / 127.0,
                PianoRollLane::Pan => f32::from(note.pan) / 127.0,
                PianoRollLane::ModX => f32::from(note.mod_x) / 255.0,
                PianoRollLane::ModY => f32::from(note.mod_y) / 255.0,
            }
        };

        let Some(notes) = notes_mut(project, pat_idx, ch_id) else {
            return;
        };

        // Handle positions. Notes that start together are fanned out a few pixels (lowest
        // pitch first) so every note of a chord has its own handle.
        let mut order: Vec<usize> = (0..notes.len()).collect();
        order.sort_by_key(|&i| (notes[i].start_tick, notes[i].pitch));
        let mut handles: Vec<(usize, f32)> = Vec::with_capacity(notes.len());
        let mut prev_tick = None;
        let mut stack = 0usize;
        for idx in order {
            let tick = notes[idx].start_tick;
            stack = if prev_tick == Some(tick) { (stack + 1).min(5) } else { 0 };
            prev_tick = Some(tick);
            let x = lane_rect.left() + GRID_PAD + tick as f32 * px_per_tick - horiz_scroll_x
                + stack as f32 * LANE_DODGE;
            if x >= lane_rect.left() - 2.0 && x <= lane_rect.right() + 2.0 {
                handles.push((idx, x));
            }
        }

        let nearest = |pos: Pos2, notes: &[Note]| -> Option<usize> {
            handles
                .iter()
                .filter(|(_, x)| (pos.x - x).abs() <= 6.0)
                .min_by(|a, b| {
                    let key = |h: &(usize, f32)| {
                        let y = y_bot - value_of(&notes[h.0]) * (y_bot - y_top);
                        ((pos.x - h.1).abs() * 4.0 + (pos.y - y).abs() * 0.25) as i32
                    };
                    key(a).cmp(&key(b))
                })
                .map(|h| h.0)
        };

        // Editing: drag sets the value of the handle under the pointer. When that note is
        // part of the selection, the whole selection follows.
        let pointer = if lane_resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) {
            ui.input(|i| i.pointer.latest_pos())
        } else {
            None
        };
        if let Some(pos) = pointer {
            if let Some(target) = nearest(pos, notes) {
                let norm = (1.0 - ((pos.y - y_top) / (y_bot - y_top).max(1.0))).clamp(0.0, 1.0);
                let targets: Vec<usize> = if state.pr_selection.binary_search(&target).is_ok() {
                    state.pr_selection.clone()
                } else {
                    vec![target]
                };
                let mut changed = false;
                for idx in targets {
                    let Some(note) = notes.get_mut(idx) else { continue };
                    let before = note.clone();
                    match lane {
                        PianoRollLane::Velocity => note.velocity = ((norm * 127.0).round() as u8).max(1),
                        PianoRollLane::Pan => note.pan = (norm * 127.0).round() as u8,
                        PianoRollLane::ModX => note.mod_x = (norm * 255.0).round() as u8,
                        PianoRollLane::ModY => note.mod_y = (norm * 255.0).round() as u8,
                    }
                    changed |= *note != before;
                }
                if changed {
                    state.mark_mutated();
                }
            }
        }
        if lane_resp.double_clicked() || lane_resp.secondary_clicked() {
            // Reset to the default value.
            if let Some(pos) = lane_resp.interact_pointer_pos() {
                if let Some(target) = nearest(pos, notes) {
                    let note = &mut notes[target];
                    match lane {
                        PianoRollLane::Velocity => note.velocity = 100,
                        PianoRollLane::Pan => note.pan = 64,
                        PianoRollLane::ModX => note.mod_x = 128,
                        PianoRollLane::ModY => note.mod_y = 80,
                    }
                    state.mark_mutated();
                }
            }
        }

        let hovered = lane_resp
            .hover_pos()
            .and_then(|pos| nearest(pos, notes));
        if let Some(idx) = hovered {
            let note = &notes[idx];
            state.hover_hint = Some(match lane {
                PianoRollLane::Velocity => format!("{}  velocity {}", fl_note_name(note.pitch), note.velocity),
                PianoRollLane::Pan => format!(
                    "{}  pan {:+.0}%",
                    fl_note_name(note.pitch),
                    (f32::from(note.pan) - 64.0) / 64.0 * 100.0
                ),
                PianoRollLane::ModX => format!("{}  mod X {}", fl_note_name(note.pitch), note.mod_x),
                PianoRollLane::ModY => format!("{}  mod Y {}", fl_note_name(note.pitch), note.mod_y),
            });
        } else if lane_resp.hovered() {
            state.hover_hint = Some("Drag a handle up or down. Double-click resets it.".to_string());
        }

        // Unselected handles first so the selected ones stay on top.
        for pass_selected in [false, true] {
            for &(idx, x) in &handles {
                let selected = state.pr_selection.binary_search(&idx).is_ok();
                if selected != pass_selected {
                    continue;
                }
                let note = &notes[idx];
                let y_val = y_bot - value_of(note) * (y_bot - y_top);
                let base_y = if bipolar { mid_y } else { y_bot };
                let is_hot = hovered == Some(idx);
                let stem = if selected || is_hot { ch_color } else { with_alpha(ch_color, 170) };
                p.line_segment(
                    [Pos2::new(x, base_y), Pos2::new(x, y_val)],
                    Stroke::new(2.0_f32, stem),
                );
                let radius = if is_hot { 4.4 } else { 3.4 };
                p.circle_filled(Pos2::new(x, y_val), radius, if selected { theme.text_primary } else { ch_color });
                p.circle_stroke(
                    Pos2::new(x, y_val),
                    radius,
                    Stroke::new(1.0_f32, if selected { ch_color } else { theme.bg_canvas }),
                );
            }
        }
    });
}

fn note_screen_rect(note: &Note, origin_x: f32, top: f32, px_per_tick: f32, row_h: f32) -> Rect {
    let row_idx = f32::from(MAX_MIDI.saturating_sub(note.pitch));
    let x = origin_x + note.start_tick as f32 * px_per_tick;
    let w = (note.duration_ticks.max(6) as f32 * px_per_tick - 1.0).max(5.0);
    let y = top + row_idx * row_h + 1.0;
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, (row_h - 2.0).max(4.0)))
}
