//! Zone 4 Tab 1 — Step Sequencer / Channel Rack with 4-step beat grouping, Euclidean fill,
//! inline Mixer routing, rotary Vol/Pan knobs, and collapsible per-step Graph Editor.

use crate::drum_grid::{show_drum_grid, GridLayout};
use crate::state::{
    ensure_pattern_step_lengths, RenameTarget, StepGraphLane, StudioState, StudioTab, UiAudioAction,
};
use crate::theme::{color32_from_core, tint, with_alpha, StudioTheme, CONTROL_H_SM};
use crate::widgets::{rotary_knob, segmented, toggle_badge};
use daw_core::{
    generate_euclidean_steps, vol_to_db, InstrumentConfig, Project, Step, UndoStack,
    MAX_INSERT_BUSES,
};
use eframe::egui::{self, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// Height of header controls and of one channel row.
const HEADER_H: f32 = 28.0;
const ROW_H: f32 = 32.0;

#[derive(Debug, Clone, Copy)]
enum ChannelAction {
    Rename,
    Duplicate,
    Delete,
    ClearSteps,
}

#[derive(Debug, Clone, Copy)]
struct StepPaintState {
    channel_id: u32,
    target_active: bool,
}

pub fn show_step_sequencer(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tab: &mut StudioTab,
) {
    let theme = state.theme.clone();
    let pat_id = state.active_pattern_id;
    let pat_idx = project
        .patterns
        .iter()
        .position(|p| p.id == pat_id)
        .unwrap_or(0);
    if project.patterns.is_empty() {
        ui.label("No patterns in project.");
        return;
    }

    let pat_name = project.patterns[pat_idx].name.clone();
    let step_count = project.patterns[pat_idx].step_count.max(1);

    // 1. Header bar
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.spacing_mut().interact_size.y = HEADER_H;
        ui.label(RichText::new(&pat_name).font(crate::theme::bold(14.0)).color(theme.text_primary));

        ui.separator();
        ui.label(RichText::new("Steps").size(12.5).color(theme.text_muted));
        const COUNTS: [usize; 3] = [16, 32, 64];
        let sel = COUNTS.iter().position(|c| *c == step_count).unwrap_or(usize::MAX);
        if let Some(idx) = segmented(
            ui,
            &[("16", "16 steps"), ("32", "32 steps"), ("64", "64 steps")],
            sel,
            theme.accent_primary,
            Vec2::new(36.0, HEADER_H),
            &theme,
        ) {
            if COUNTS[idx] != step_count {
                let before = project.clone();
                ensure_pattern_step_lengths(&mut project.patterns[pat_idx], COUNTS[idx]);
                state.commit_if_changed(undo, &before, project);
            }
        }

        ui.separator();
        let mut swing_pct = project.swing * 100.0;
        let swing_r = ui
            .add(
                egui::DragValue::new(&mut swing_pct)
                    .range(0.0..=100.0)
                    .speed(0.5)
                    .fixed_decimals(0)
                    .prefix("Swing ")
                    .suffix("%"),
            )
            .on_hover_text("Delays every second step for a shuffled groove");
        if swing_r.changed() {
            project.swing = (swing_pct / 100.0).clamp(0.0, 1.0);
            state.push_action(UiAudioAction::SetSwing(project.swing));
            state.mark_mutated();
        }

        ui.separator();
        ui.menu_button("+ Add Instrument", |ui| {
            for (label, name) in [
                ("Synth (3 oscillators)", "Tri Osc"),
                ("FM synth", "FM Synth"),
                ("Drum kit", "16-Pad Drum Kit"),
                ("Sampler", "Sampler"),
            ] {
                if ui.button(label).clicked() {
                    ui.close_menu();
                    let inst = StudioState::default_instrument_for(name);
                    state.add_instrument_track(project, undo, name, inst);
                }
            }
        });

        ui.separator();
        if toggle_badge(
            ui,
            "Step values",
            state.step_graph_open,
            theme.accent_primary,
            Vec2::new(100.0, HEADER_H),
            &theme,
        )
        .clicked()
        {
            state.step_graph_open = !state.step_graph_open;
        }

        if state.step_graph_open {
            const LANES: [StepGraphLane; 4] = [
                StepGraphLane::Velocity,
                StepGraphLane::Pitch,
                StepGraphLane::Pan,
                StepGraphLane::FilterCutoff,
            ];
            let sel = LANES.iter().position(|l| *l == state.step_graph_lane).unwrap_or(0);
            if let Some(idx) = segmented(
                ui,
                &[
                    ("Vel", "Velocity of each step"),
                    ("Pitch", "Pitch offset of each step"),
                    ("Pan", "Pan of each step"),
                    ("Cutoff", "Filter cutoff offset of each step"),
                ],
                sel,
                theme.accent_primary,
                Vec2::new(56.0, HEADER_H),
                &theme,
            ) {
                state.step_graph_lane = LANES[idx];
            }
        }
    });

    ui.separator();

    // Ensure every channel has a row in the active pattern
    {
        let ch_ids: Vec<u32> = project.channels.iter().map(|c| c.id).collect();
        let pat = &mut project.patterns[pat_idx];
        for id in ch_ids {
            pat.ensure_channel_rows(id);
        }
    }

    // Current playing step index inside active pattern
    let ppq = project.ppq.max(1);
    let step_ticks = f64::from(ppq) / 4.0;
    let active_play_step = if state.meters.playing {
        let step_in_pat = ((state.meters.playhead_ticks / step_ticks).floor() as usize)
            % step_count.max(1);
        Some(step_in_pat)
    } else {
        None
    };

    let controls_w = 430.0_f32;
    let step_w = if step_count <= 16 {
        26.0
    } else if step_count <= 32 {
        20.0
    } else {
        16.0
    };
    let step_gap = 3.0_f32;
    let group_gap = 7.0_f32;

    let graph_h = if state.step_graph_open { 96.0 } else { 0.0 };
    let list_h = (ui.available_height() - graph_h - 4.0).max(80.0);

    let paint_id = Id::new("step_seq_paint_drag");
    if !ui.input(|i| i.pointer.primary_down()) {
        ui.ctx().data_mut(|d| d.remove::<StepPaintState>(paint_id));
    }

    // 2. Channel rows
    let mut channel_action: Option<(u32, ChannelAction)> = None;
    // Screen x of the first step pad, so the step graph below lines up with the pads.
    let mut grid_left: Option<f32> = None;
    egui::ScrollArea::both()
        .id_salt("step_seq_rows_scroll")
        .auto_shrink([false, false])
        .max_height(list_h)
        .show(ui, |ui| {
            let chan_count = project.channels.len();
            for ch_idx in 0..chan_count {
                let ch_id = project.channels[ch_idx].id;
                let ch_color = color32_from_core(project.channels[ch_idx].color);
                let selected = state.selected_channel_id == ch_id;

                let row_bg = if selected {
                    tint(theme.bg_surface, ch_color, 0.14)
                } else {
                    theme.bg_panel
                };

                egui::Frame::new()
                    .fill(row_bg)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if selected {
                            with_alpha(ch_color, 180)
                        } else {
                            theme.border_subtle
                        },
                    ))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;

                            // Left controls strip (fixed width so step columns align vertically!)
                            ui.allocate_ui_with_layout(
                                Vec2::new(controls_w, ROW_H),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(controls_w);
                                    ui.spacing_mut().interact_size.y = CONTROL_H_SM;
                                    ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
                                    // Mute / Solo
                                    let muted = project.channels[ch_idx].muted;
                                    if toggle_badge(
                                        ui,
                                        "M",
                                        muted,
                                        theme.accent_primary,
                                        Vec2::new(CONTROL_H_SM, CONTROL_H_SM),
                                        &theme,
                                    )
                                    .clicked()
                                    {
                                        project.channels[ch_idx].muted = !muted;
                                        state.mark_mutated();
                                    }

                                    let solo = project.channels[ch_idx].solo;
                                    if toggle_badge(
                                        ui,
                                        "S",
                                        solo,
                                        theme.accent_secondary,
                                        Vec2::new(CONTROL_H_SM, CONTROL_H_SM),
                                        &theme,
                                    )
                                    .clicked()
                                    {
                                        project.channels[ch_idx].solo = !solo;
                                        state.mark_mutated();
                                    }

                                    // Vol & Pan rotary knobs
                                    let ch_name = project.channels[ch_idx].name.clone();
                                    if rotary_knob(
                                        ui,
                                        ("ch_vol", ch_id),
                                        &mut project.channels[ch_idx].volume,
                                        0.0..=1.25,
                                        daw_core::DEFAULT_CHANNEL_VOLUME,
                                        CONTROL_H_SM + 2.0,
                                        ch_color,
                                        &format!("{ch_name} Vol"),
                                        false,
                                        false,
                                        |v| crate::theme::format_db(vol_to_db(v)),
                                        &mut state.hover_hint,
                                        &theme,
                                    )
                                    .changed
                                    {
                                        state.mark_mutated();
                                    }

                                    if rotary_knob(
                                        ui,
                                        ("ch_pan", ch_id),
                                        &mut project.channels[ch_idx].pan,
                                        -1.0..=1.0,
                                        0.0,
                                        CONTROL_H_SM + 2.0,
                                        theme.accent_secondary,
                                        &format!("{ch_name} Pan"),
                                        true,
                                        false,
                                        |v| format!("{:.0}%", v * 100.0),
                                        &mut state.hover_hint,
                                        &theme,
                                    )
                                    .changed
                                    {
                                        state.mark_mutated();
                                    }

                                    // Channel selector pill + quick audition on click
                                    let kind_tag = match project.channels[ch_idx].instrument {
                                        InstrumentConfig::ThreeXOsc(_) => "3x",
                                        InstrumentConfig::FmSynth(_) => "FM",
                                        InstrumentConfig::DrumKit(_) => "DR",
                                        InstrumentConfig::Sampler(_) => "SM",
                                    };
                                    let name_btn = ui
                                        .add_sized(
                                            Vec2::new(128.0, CONTROL_H_SM),
                                            egui::Button::new(
                                                RichText::new(format!("{ch_name} [{kind_tag}]"))
                                                    .size(12.0)
                                                    .color(theme.text_primary),
                                            )
                                            .fill(with_alpha(ch_color, 55))
                                            .stroke(Stroke::new(1.0_f32, ch_color)),
                                        )
                                        .on_hover_text("Click to select, double-click to edit the sound, right-click for more");
                                    if name_btn.clicked() {
                                        state.select_channel(project, ch_id);
                                    }
                                    name_btn.context_menu(|ui| {
                                        if ui.button("Rename...").clicked() {
                                            ui.close_menu();
                                            channel_action = Some((ch_id, ChannelAction::Rename));
                                        }
                                        if ui.button("Duplicate").clicked() {
                                            ui.close_menu();
                                            channel_action = Some((ch_id, ChannelAction::Duplicate));
                                        }
                                        if ui.button("Clear steps").clicked() {
                                            ui.close_menu();
                                            channel_action = Some((ch_id, ChannelAction::ClearSteps));
                                        }
                                        ui.separator();
                                        if ui.button("Delete instrument").clicked() {
                                            ui.close_menu();
                                            channel_action = Some((ch_id, ChannelAction::Delete));
                                        }
                                    });
                                    if name_btn.double_clicked() {
                                        state.select_channel(project, ch_id);
                                        *active_tab = StudioTab::InstrumentAndFxRack;
                                    }

                                    // Mixer bus selector
                                    let bus_idx = project.channels[ch_idx].mixer_bus;
                                    egui::ComboBox::from_id_salt(("ch_bus_sel", ch_id))
                                        .width(40.0)
                                        .selected_text(format!("B{bus_idx}"))
                                        .show_ui(ui, |ui| {
                                            for b in 0..=MAX_INSERT_BUSES
                                                .min(project.mixer_buses.len().saturating_sub(1))
                                            {
                                                let bname = &project.mixer_buses[b].name;
                                                if ui
                                                    .selectable_value(
                                                        &mut project.channels[ch_idx].mixer_bus,
                                                        b,
                                                        format!("{b}: {bname}"),
                                                    )
                                                    .clicked()
                                                {
                                                    state.selected_bus_idx = b;
                                                    state.mark_mutated();
                                                }
                                            }
                                        });

                                    // Euclidean quick-fill menu
                                    ui.menu_button("Euc", |ui| {
                                        ui.set_min_width(170.0);
                                        ui.label(RichText::new("Euclidean Fill").strong());
                                        ui.add(
                                            egui::Slider::new(&mut state.euc_pulses, 1..=step_count)
                                                .text("Pulses"),
                                        );
                                        ui.add(
                                            egui::Slider::new(
                                                &mut state.euc_rotation,
                                                0..=step_count.saturating_sub(1),
                                            )
                                            .text("Rotate"),
                                        );
                                        ui.horizontal(|ui| {
                                            if ui.button("Apply").clicked() {
                                                ui.close_menu();
                                                let before = project.clone();
                                                let hits = generate_euclidean_steps(
                                                    state.euc_pulses,
                                                    step_count,
                                                    state.euc_rotation,
                                                );
                                                if let Some(row) = project.patterns[pat_idx]
                                                    .steps_for_channel_mut(ch_id)
                                                {
                                                    for (i, hit) in hits.into_iter().enumerate() {
                                                        if let Some(s) = row.get_mut(i) {
                                                            s.active = hit;
                                                        }
                                                    }
                                                }
                                                state.status_message = format!(
                                                    "Applied Euclidean ({}/{}) to '{ch_name}'",
                                                    state.euc_pulses, step_count
                                                );
                                                state.commit_if_changed(undo, &before, project);
                                            }
                                            if ui.button("Clear").clicked() {
                                                ui.close_menu();
                                                let before = project.clone();
                                                if let Some(row) = project.patterns[pat_idx]
                                                    .steps_for_channel_mut(ch_id)
                                                {
                                                    for s in row.iter_mut() {
                                                        s.active = false;
                                                    }
                                                }
                                                state.commit_if_changed(undo, &before, project);
                                            }
                                        });
                                    });

                                    // Jump straight to Piano Roll for this channel
                                    let note_count = project.patterns[pat_idx]
                                        .notes_for_channel(ch_id)
                                        .map(|n| n.len())
                                        .unwrap_or(0);
                                    let pr_label = if note_count > 0 {
                                        format!("PR({note_count})")
                                    } else {
                                        "PR".to_string()
                                    };
                                    if ui
                                        .add(egui::Button::new(pr_label).min_size(Vec2::new(40.0, CONTROL_H_SM)))
                                        .on_hover_text("Edit this channel in Piano Roll")
                                        .clicked()
                                    {
                                        state.select_channel(project, ch_id);
                                        state.pr_needs_initial_scroll = true;
                                        *active_tab = StudioTab::PianoRoll;
                                    }
                                },
                            );

                            // Right step pad row (4-step StepEven/StepOdd grouping)
                            let mut row_steps = project.patterns[pat_idx]
                                .steps_for_channel(ch_id)
                                .map(|s| s.to_vec())
                                .unwrap_or_else(|| vec![Step::default(); step_count]);
                            if row_steps.len() < step_count {
                                row_steps.resize_with(step_count, Step::default);
                            }

                            let total_steps_w = step_count as f32 * step_w
                                + (step_count.saturating_sub(1) as f32) * step_gap
                                + ((step_count.saturating_sub(1) / 4) as f32) * (group_gap - step_gap);
                            let (grid_rect, _) = ui.allocate_exact_size(
                                Vec2::new(total_steps_w, ROW_H),
                                Sense::hover(),
                            );
                            grid_left.get_or_insert(grid_rect.left());

                            let mut changed_steps = false;
                            let mut x = grid_rect.left();
                            for (s_idx, step) in row_steps.iter_mut().enumerate().take(step_count) {
                                if s_idx > 0 && s_idx % 4 == 0 {
                                    x += group_gap - step_gap;
                                }
                                let pad_rect = Rect::from_min_size(
                                    Pos2::new(x, grid_rect.top()),
                                    Vec2::new(step_w, ROW_H),
                                );
                                x += step_w + step_gap;

                                let pad_resp = ui.interact(
                                    pad_rect,
                                    Id::new(("step_pad", pat_id, ch_id, s_idx)),
                                    Sense::click_and_drag(),
                                );

                                let is_odd_group = (s_idx / 4) % 2 == 1;
                                let is_playhead = active_play_step == Some(s_idx);
                                let active = step.active;

                                if pad_resp.hovered() {
                                    state.hover_hint = Some(format!(
                                        "Step {} | Vel {} | Pitch {:+} | Left-drag paint, right-click clear",
                                        s_idx + 1,
                                        step.velocity,
                                        step.pitch_offset
                                    ));
                                }

                                if pad_resp.secondary_clicked() && active {
                                    step.active = false;
                                    changed_steps = true;
                                } else if pad_resp.clicked() || pad_resp.drag_started() {
                                    let target = !active;
                                    step.active = target;
                                    changed_steps = true;
                                    state.select_channel(project, ch_id);
                                    if target {
                                        state.audition_note(
                                            ch_id,
                                            (60 + i16::from(step.pitch_offset)).clamp(0, 127) as u8,
                                            step.velocity,
                                            (f32::from(step.pan) - 64.0) / 64.0,
                                        );
                                    }
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(
                                            paint_id,
                                            StepPaintState {
                                                channel_id: ch_id,
                                                target_active: target,
                                            },
                                        );
                                    });
                                } else if ui.input(|i| i.pointer.primary_down())
                                    && pad_resp.hovered()
                                {
                                    if let Some(paint) =
                                        ui.ctx().data(|d| d.get_temp::<StepPaintState>(paint_id))
                                    {
                                        if paint.channel_id == ch_id
                                            && step.active != paint.target_active
                                        {
                                            step.active = paint.target_active;
                                            changed_steps = true;
                                        }
                                    }
                                }

                                if ui.is_rect_visible(pad_rect) {
                                    let p = ui.painter();
                                    let base = if is_odd_group {
                                        theme.step_odd
                                    } else {
                                        theme.step_even
                                    };
                                    let fill = if active {
                                        let vel_mix =
                                            0.45 + 0.55 * (f32::from(step.velocity) / 127.0);
                                        tint(base, ch_color, vel_mix)
                                    } else if pad_resp.hovered() {
                                        tint(base, theme.text_primary, 0.12)
                                    } else {
                                        base
                                    };
                                    p.rect_filled(pad_rect, 3.0, fill);
                                    let border_col = if is_playhead {
                                        theme.accent_secondary
                                    } else if active {
                                        ch_color
                                    } else {
                                        theme.border_subtle
                                    };
                                    p.rect_stroke(
                                        pad_rect,
                                        3.0,
                                        Stroke::new(
                                            if is_playhead { 1.8_f32 } else { 1.0_f32 },
                                            border_col,
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                    if active {
                                        let h_bar = ((f32::from(step.velocity) / 127.0)
                                            * (pad_rect.width() - 6.0))
                                            .max(2.0);
                                        p.line_segment(
                                            [
                                                Pos2::new(pad_rect.left() + 3.0, pad_rect.bottom() - 4.0),
                                                Pos2::new(pad_rect.left() + 3.0 + h_bar, pad_rect.bottom() - 4.0),
                                            ],
                                            Stroke::new(2.0_f32, crate::theme::ON_ACCENT),
                                        );
                                    }
                                }
                            }

                            if changed_steps {
                                if let Some(dst) =
                                    project.patterns[pat_idx].steps_for_channel_mut(ch_id)
                                {
                                    *dst = row_steps;
                                    state.mark_mutated();
                                }
                            }
                        });
                    });
                // Drum kits get a Loopwave-style grid with one row per voice.
                if matches!(project.channels[ch_idx].instrument, InstrumentConfig::DrumKit(_)) {
                    ui.add_space(3.0);
                    show_drum_grid(
                        ui,
                        project,
                        undo,
                        state,
                        pat_idx,
                        ch_id,
                        ch_color,
                        GridLayout {
                            controls_w,
                            step_w,
                            step_gap,
                            group_gap,
                            step_count,
                            play_step: active_play_step,
                        },
                        &theme,
                    );
                    ui.add_space(4.0);
                }
                ui.add_space(2.0);
            }
        });

    if let Some((id, action)) = channel_action {
        match action {
            ChannelAction::Rename => {
                let name = project.channel_by_id(id).map(|c| c.name.clone()).unwrap_or_default();
                state.begin_rename(RenameTarget::Channel(id), &name);
            }
            ChannelAction::Duplicate => state.duplicate_channel(project, undo, id),
            ChannelAction::Delete => state.delete_channel(project, undo, id),
            ChannelAction::ClearSteps => {
                let before = project.clone();
                if let Some(row) = project.patterns[pat_idx].steps_for_channel_mut(id) {
                    for s in row.iter_mut() {
                        s.active = false;
                    }
                }
                state.commit_if_changed(undo, &before, project);
            }
        }
        return;
    }

    // 3. Collapsible Per-Step Graph Editor for Selected Channel
    if state.step_graph_open {
        ui.separator();
        draw_step_graph_editor(
            ui,
            project,
            state,
            pat_idx,
            controls_w,
            grid_left,
            step_count,
            step_w,
            step_gap,
            group_gap,
            &theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_step_graph_editor(
    ui: &mut egui::Ui,
    project: &mut Project,
    state: &mut StudioState,
    pat_idx: usize,
    controls_w: f32,
    grid_left: Option<f32>,
    step_count: usize,
    step_w: f32,
    step_gap: f32,
    group_gap: f32,
    theme: &StudioTheme,
) {
    let ch_id = state.selected_channel_id;
    let ch_color = project
        .channel_by_id(ch_id)
        .map(|c| color32_from_core(c.color))
        .unwrap_or(theme.accent_secondary);
    let ch_name = project
        .channel_by_id(ch_id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "Channel".to_string());

    let label_w = grid_left
        .map(|x| x - ui.cursor().left() - ui.spacing().item_spacing.x)
        .unwrap_or(controls_w)
        .max(80.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(label_w, 82.0),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_min_width(label_w);
                ui.set_max_width(label_w);
                ui.label(
                    RichText::new(format!("Step Graph: {ch_name}"))
                        .strong()
                        .size(12.0),
                );
                let lane_name = match state.step_graph_lane {
                    StepGraphLane::Velocity => "Velocity (0..127)",
                    StepGraphLane::Pitch => "Pitch Offset (-24..+24 st)",
                    StepGraphLane::Pan => "Pan (L..R)",
                    StepGraphLane::FilterCutoff => "Filter Cutoff Offset",
                };
                ui.label(RichText::new(lane_name).size(12.0).color(theme.text_muted));
            },
        );

        let total_steps_w = step_count as f32 * step_w
            + (step_count.saturating_sub(1) as f32) * step_gap
            + ((step_count.saturating_sub(1) / 4) as f32) * (group_gap - step_gap);
        let (graph_rect, graph_resp) =
            ui.allocate_exact_size(Vec2::new(total_steps_w, 82.0), Sense::click_and_drag());

        let Some(steps) = project.patterns[pat_idx].steps_for_channel_mut(ch_id) else {
            return;
        };
        if steps.len() < step_count {
            steps.resize_with(step_count, Step::default);
        }

        let p = ui.painter();
        p.rect_filled(graph_rect, 4.0, theme.bg_canvas);
        p.rect_stroke(
            graph_rect,
            4.0,
            Stroke::new(1.0_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );

        let is_bipolar = matches!(
            state.step_graph_lane,
            StepGraphLane::Pitch | StepGraphLane::Pan | StepGraphLane::FilterCutoff
        );
        if is_bipolar {
            let mid_y = graph_rect.center().y;
            p.line_segment(
                [Pos2::new(graph_rect.left(), mid_y), Pos2::new(graph_rect.right(), mid_y)],
                Stroke::new(1.0_f32, theme.border_subtle),
            );
        }

        let pointer_pos = if graph_resp.dragged() || graph_resp.clicked() {
            graph_resp.interact_pointer_pos()
        } else {
            None
        };

        let mut x = graph_rect.left();
        for (s_idx, step) in steps.iter_mut().enumerate().take(step_count) {
            if s_idx > 0 && s_idx % 4 == 0 {
                x += group_gap - step_gap;
            }
            let col_rect = Rect::from_min_size(
                Pos2::new(x, graph_rect.top() + 3.0),
                Vec2::new(step_w, graph_rect.height() - 6.0),
            );
            x += step_w + step_gap;

            if let Some(pos) = pointer_pos {
                if pos.x >= col_rect.left() - 1.5 && pos.x <= col_rect.right() + 1.5 {
                    let norm = (1.0 - ((pos.y - col_rect.top()) / col_rect.height().max(1.0)))
                        .clamp(0.0, 1.0);
                    match state.step_graph_lane {
                        StepGraphLane::Velocity => {
                            step.velocity = (norm * 127.0).round() as u8;
                        }
                        StepGraphLane::Pitch => {
                            step.pitch_offset = ((norm * 48.0) - 24.0).round() as i8;
                        }
                        StepGraphLane::Pan => {
                            step.pan = (norm * 127.0).round() as u8;
                        }
                        StepGraphLane::FilterCutoff => {
                            step.filter_cutoff_offset = ((norm * 127.0) - 64.0).round() as i8;
                        }
                    }
                    state.mark_mutated();
                }
            }

            let val_norm = match state.step_graph_lane {
                StepGraphLane::Velocity => f32::from(step.velocity) / 127.0,
                StepGraphLane::Pitch => (f32::from(step.pitch_offset) + 24.0) / 48.0,
                StepGraphLane::Pan => f32::from(step.pan) / 127.0,
                StepGraphLane::FilterCutoff => (f32::from(step.filter_cutoff_offset) + 64.0) / 127.0,
            };

            let bar_col = if step.active {
                ch_color
            } else {
                with_alpha(ch_color, 75)
            };
            if is_bipolar {
                let mid = col_rect.center().y;
                let y_val = col_rect.bottom() - val_norm * col_rect.height();
                let bar = Rect::from_min_max(
                    Pos2::new(col_rect.left() + 2.0, y_val.min(mid)),
                    Pos2::new(col_rect.right() - 2.0, y_val.max(mid)),
                );
                p.rect_filled(bar, 2.0, bar_col);
            } else {
                let y_val = col_rect.bottom() - val_norm * col_rect.height();
                let bar = Rect::from_min_max(
                    Pos2::new(col_rect.left() + 2.0, y_val),
                    Pos2::new(col_rect.right() - 2.0, col_rect.bottom()),
                );
                p.rect_filled(bar, 2.0, bar_col);
            }

            p.text(
                Pos2::new(col_rect.center().x, col_rect.bottom() - 2.0),
                egui::Align2::CENTER_BOTTOM,
                format!("{}", s_idx + 1),
                FontId::monospace(10.0),
                with_alpha(theme.text_muted, 150),
            );
        }
    });
}
