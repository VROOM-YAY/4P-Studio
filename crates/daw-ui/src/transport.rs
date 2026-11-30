//! Top bar (file menu, transport, save / export), bottom status bar and the small dialogs
//! (rename, unsaved changes, keyboard shortcuts).

use crate::project_io::{
    export_midi_dialog, import_midi_dialog, import_theme_dialog, perform_redo, perform_undo,
    request_action, run_action, save_project, save_project_as,
};
use crate::state::{PendingAction, RenameTarget, StudioState, UiAudioAction};
use crate::theme::{bold, font, format_bar_beat_step, tint, with_alpha, StudioTheme};
use crate::widgets::{
    accent_button, ghost_button, h_slider, horizontal_mini_meter, icon_button, play_button, record_button, segmented,
    toggle_badge, Icon,
};
use daw_core::{vol_to_db, Project, ProjectTemplate, TransportMode, UndoStack};
use eframe::egui::{self, Align, FontId, Layout, Rect, RichText, Stroke, Vec2};

pub const TOP_BAR_HEIGHT: f32 = 56.0;
pub const STATUS_BAR_HEIGHT: f32 = 28.0;
const CENTER_GROUP_W: f32 = 700.0;
const BTN_H: f32 = 32.0;

/// Accent colours offered in the File menu (the first is the 4P violet).
const ACCENTS: [[u8; 3]; 8] = [
    [0xCE, 0x79, 0xFF],
    [0x7B, 0x6C, 0xFF],
    [0x4A, 0xA3, 0xFF],
    [0x2F, 0xC7, 0xB5],
    [0x3F, 0xD5, 0x9B],
    [0xFF, 0xB3, 0x40],
    [0xFF, 0x7A, 0x59],
    [0xFF, 0x5D, 0x7D],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportFileCommand {
    ExportWav,
}

pub fn toggle_playback(state: &mut StudioState, playing: &mut bool) {
    *playing = !*playing;
    state.push_action(if *playing { UiAudioAction::Play } else { UiAudioAction::Pause });
}

pub fn stop_playback(state: &mut StudioState, playing: &mut bool) {
    *playing = false;
    state.meters.playhead_ticks = 0.0;
    state.push_action(UiAudioAction::Stop);
}

/// Formats a tick position as `m:ss.t` using the project tempo.
fn format_clock_time(ticks: f64, project: &Project) -> String {
    let beats = ticks.max(0.0) / f64::from(project.ppq.max(1));
    let secs = beats * 60.0 / f64::from(project.bpm.max(1.0));
    let minutes = (secs / 60.0).floor() as u64;
    format!("{minutes}:{:04.1}", secs - minutes as f64 * 60.0)
}

#[allow(clippy::too_many_arguments)]
pub fn show_transport_bar(
    ctx: &egui::Context,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    browser_open: &mut bool,
    playing: &mut bool,
) -> Option<TransportFileCommand> {
    let mut file_cmd: Option<TransportFileCommand> = None;
    let theme = state.theme.clone();

    egui::TopBottomPanel::top("transport_bar")
        .exact_height(TOP_BAR_HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(theme.bg_panel)
                .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                .inner_margin(egui::Margin::symmetric(12, 0)),
        )
        .show(ctx, |ui| {
            let bar = ui.max_rect();
            // Project name and master slider only when the whole transport still fits beside them.
            let wide = bar.width() >= 1470.0;

            // ---- left: file menu, undo / redo, library, project name
            let left = ui
                .allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(bar)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.spacing_mut().button_padding = egui::vec2(12.0, 4.0);
                        ui.spacing_mut().interact_size.y = BTN_H;
                        ui.menu_button(RichText::new("File").font(bold(font::BODY)), |ui| {
                            file_menu(ui, project, undo, state, &mut file_cmd);
                        });

                        if icon_button(ui, Icon::Undo, Vec2::splat(BTN_H), undo.can_undo(), &theme)
                            .on_hover_text(if undo.is_locked() { "Undo is disabled while playing" } else { "Undo  (Ctrl+Z)" })
                            .clicked()
                        {
                            perform_undo(project, undo, state);
                        }
                        if icon_button(ui, Icon::Redo, Vec2::splat(BTN_H), undo.can_redo(), &theme)
                            .on_hover_text(if undo.is_locked() { "Redo is disabled while playing" } else { "Redo  (Ctrl+Y)" })
                            .clicked()
                        {
                            perform_redo(project, undo, state);
                        }

                        if toggle_badge(ui, "Library", *browser_open, theme.accent_primary, Vec2::new(80.0, BTN_H), &theme)
                            .on_hover_text("Show or hide instruments, effects, presets and samples  (B)")
                            .clicked()
                        {
                            *browser_open = !*browser_open;
                        }

                        if wide {
                            ui.add_space(6.0);
                            let name = state.project_display_name(project);
                            let label = if state.unsaved_changes { format!("{name} •") } else { name.clone() };
                            let resp = ui
                                .add(
                                    egui::Label::new(RichText::new(label).size(14.0).color(theme.text_muted))
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(if state.unsaved_changes {
                                    "Unsaved changes. Click to rename the project."
                                } else {
                                    "Click to rename the project."
                                });
                            if resp.clicked() {
                                let title = project.title.clone();
                                state.begin_rename(RenameTarget::Project, &title);
                            }
                        }
                    },
                )
                .response
                .rect;

            // ---- right: master level, save, export
            let right_area = Rect::from_min_max(egui::pos2(left.right() + 8.0, bar.top()), bar.max);
            let right = ui
                .allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(right_area)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if accent_button(ui, "Export", theme.accent_primary, Vec2::new(72.0, BTN_H))
                            .on_hover_text("Export the song as a WAV file")
                            .clicked()
                        {
                            file_cmd = Some(TransportFileCommand::ExportWav);
                        }
                        if ghost_button(ui, "Save", Vec2::new(64.0, BTN_H), &theme)
                            .on_hover_text("Save the project  (Ctrl+S)")
                            .clicked()
                        {
                            save_project(project, state);
                        }

                        ui.add_space(4.0);
                        horizontal_mini_meter(
                            ui,
                            state.meters.master_peak_l,
                            state.meters.master_peak_r,
                            Vec2::new(60.0, 16.0),
                            &theme,
                        );
                        if wide {
                            if let Some(master) = project.mixer_buses.get_mut(0) {
                                let (res, resp) = h_slider(
                                    ui,
                                    &mut master.volume,
                                    0.0..=1.25,
                                    1.0,
                                    Vec2::new(96.0, 22.0),
                                    theme.accent_secondary,
                                    &theme,
                                );
                                let db = crate::theme::format_db(vol_to_db(master.volume));
                                if resp.hovered() || resp.dragged() {
                                    state.hover_hint = Some(format!("Master volume: {db}"));
                                }
                                resp.on_hover_text(format!("Master volume: {db}\nDouble-click to reset"));
                                if res.changed {
                                    state.mark_mutated();
                                }
                            }
                        }
                    },
                )
                .response
                .rect;

            // ---- center: transport
            let free_left = left.right() + 12.0;
            let free_right = right.left() - 12.0;
            let width = CENTER_GROUP_W.min((free_right - free_left).max(120.0));
            let x = (bar.center().x - width * 0.5).clamp(free_left, (free_right - width).max(free_left));
            let center_rect = Rect::from_min_size(egui::pos2(x, bar.top()), Vec2::new(width, bar.height()));
            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(center_rect)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.set_clip_rect(center_rect.intersect(ui.clip_rect()));
                    transport_controls(ui, project, undo, state, playing, &theme);
                },
            );
        });

    file_cmd
}

fn transport_controls(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    playing: &mut bool,
    theme: &StudioTheme,
) {
    ui.spacing_mut().item_spacing.x = 6.0;
    ui.spacing_mut().interact_size.y = BTN_H;

    if icon_button(ui, Icon::SkipBack, Vec2::splat(BTN_H), true, theme)
        .on_hover_text("Back to the start  (Home)")
        .clicked()
    {
        state.meters.playhead_ticks = 0.0;
        state.push_action(UiAudioAction::SeekTicks(0.0));
    }

    ui.add_space(2.0);
    if play_button(ui, *playing, 40.0, theme).on_hover_text("Play / pause  (Space)").clicked() {
        toggle_playback(state, playing);
    }
    ui.add_space(2.0);

    if icon_button(ui, Icon::Stop, Vec2::splat(BTN_H), true, theme)
        .on_hover_text("Stop and go back to the start")
        .clicked()
    {
        stop_playback(state, playing);
    }
    let recording = state.rec_armed && *playing;
    if record_button(ui, state.rec_armed, recording, Vec2::splat(BTN_H), theme)
        .on_hover_text("Record  (R)\nArm it, press play and play the computer keyboard: notes land in the pattern under the playhead, snapped to the grid")
        .clicked()
    {
        crate::record::toggle_record(state);
    }
    ui.add_space(4.0);

    // Position display: click switches between bars and minutes.
    let clock = if state.clock_shows_time {
        format_clock_time(state.meters.playhead_ticks, project)
    } else {
        format_bar_beat_step(state.meters.playhead_ticks, project.ppq)
    };
    let clock_btn = egui::Button::new(
        RichText::new(clock)
            .font(FontId::monospace(font::TITLE))
            .color(if *playing { theme.accent_primary } else { theme.text_primary }),
    )
    .fill(theme.bg_canvas)
    .stroke(Stroke::new(1.0_f32, theme.border_subtle))
    .corner_radius(6.0)
    .min_size(Vec2::new(108.0, BTN_H));
    if ui
        .add(clock_btn)
        .on_hover_text(if state.clock_shows_time {
            "Position in minutes : seconds. Click to show bars."
        } else {
            "Position in bar : beat : step. Click to show time."
        })
        .clicked()
    {
        state.clock_shows_time = !state.clock_shows_time;
    }

    let bpm_r = ui
        .add_sized(
            Vec2::new(96.0, BTN_H),
            egui::DragValue::new(&mut project.bpm)
                .range(40.0..=300.0)
                .speed(0.25)
                .fixed_decimals(1)
                .suffix(" bpm"),
        )
        .on_hover_text("Tempo. Drag, or double-click to type a value.");
    if bpm_r.changed() {
        state.push_action(UiAudioAction::SetBpm(project.bpm));
        state.mark_mutated();
    }
    // Scroll over the tempo to nudge it by 1 BPM.
    if bpm_r.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.5 {
            let before = project.clone();
            project.bpm = (project.bpm.round() + scroll.signum()).clamp(40.0, 300.0);
            state.push_action(UiAudioAction::SetBpm(project.bpm));
            state.commit_if_changed(undo, &before, project);
        }
    }
    if ghost_button(ui, "Tap", Vec2::new(40.0, BTN_H), theme)
        .on_hover_text("Tap tempo: click in time with the beat")
        .clicked()
    {
        let now = ui.input(|i| i.time);
        match state.tap_tempo(now) {
            Some(bpm) => {
                let before = project.clone();
                project.bpm = bpm;
                state.push_action(UiAudioAction::SetBpm(bpm));
                state.commit_if_changed(undo, &before, project);
                state.toast(format!("{bpm:.0} BPM"));
            }
            None => state.toast("Keep tapping..."),
        }
    }

    let mode_idx = match project.transport_mode {
        TransportMode::Pattern => 0,
        TransportMode::Song => 1,
    };
    if let Some(idx) = segmented(
        ui,
        &[
            ("Pattern", "Loop the pattern you are editing"),
            ("Song", "Play the whole arrangement in the timeline"),
        ],
        mode_idx,
        theme.accent_secondary,
        Vec2::new(66.0, BTN_H),
        theme,
    ) {
        if idx != mode_idx {
            let before = project.clone();
            project.transport_mode = if idx == 0 { TransportMode::Pattern } else { TransportMode::Song };
            state.push_action(UiAudioAction::SetTransportMode(project.transport_mode));
            state.commit_if_changed(undo, &before, project);
        }
    }

    if toggle_badge(ui, "Loop", state.loop_enabled, theme.accent_primary, Vec2::new(54.0, BTN_H), theme)
        .on_hover_text("Repeat the loop region. Shift+drag on the ruler to set it.")
        .clicked()
    {
        state.loop_enabled = !state.loop_enabled;
        state.push_action(UiAudioAction::SetLoop {
            enabled: state.loop_enabled,
            start_tick: state.loop_start_tick,
            end_tick: state.loop_end_tick,
        });
    }

    if toggle_badge(ui, "Click", state.metronome_enabled, theme.accent_primary, Vec2::new(54.0, BTN_H), theme)
        .on_hover_text("Metronome")
        .clicked()
    {
        state.metronome_enabled = !state.metronome_enabled;
        state.push_action(UiAudioAction::SetMetronome(state.metronome_enabled));
    }
}

fn file_menu(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    file_cmd: &mut Option<TransportFileCommand>,
) {
    ui.set_min_width(230.0);
    if ui
        .add(egui::Button::new("New project...").shortcut_text("Ctrl+N"))
        .on_hover_text("Start blank or from a ready-to-play song")
        .clicked()
    {
        ui.close_menu();
        state.show_templates = true;
    }
    if ui.add(egui::Button::new("Open...").shortcut_text("Ctrl+O")).clicked() {
        ui.close_menu();
        request_action(PendingAction::OpenDialog, project, undo, state);
    }
    ui.menu_button("Open recent", |ui| {
        ui.set_min_width(220.0);
        if state.recent_projects.is_empty() {
            ui.label(RichText::new("No recent projects yet").color(state.theme.text_muted));
        }
        for path in state.recent_projects.clone() {
            let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("project").to_string();
            if ui.button(name).on_hover_text(path.display().to_string()).clicked() {
                ui.close_menu();
                request_action(PendingAction::OpenPath(path), project, undo, state);
            }
        }
    });
    ui.separator();
    if ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S")).clicked() {
        ui.close_menu();
        save_project(project, state);
    }
    if ui.add(egui::Button::new("Save as...").shortcut_text("Ctrl+Shift+S")).clicked() {
        ui.close_menu();
        save_project_as(project, state);
    }
    if ui.add(egui::Button::new("Export WAV...").shortcut_text("Ctrl+E")).clicked() {
        ui.close_menu();
        *file_cmd = Some(TransportFileCommand::ExportWav);
    }
    if ui
        .button("Export MIDI...")
        .on_hover_text("Writes the arrangement (or the current pattern) as a .mid file, one track per instrument")
        .clicked()
    {
        ui.close_menu();
        export_midi_dialog(project, state);
    }
    if ui.button("Project notes...").clicked() {
        ui.close_menu();
        state.show_project_notes = true;
    }
    ui.separator();
    if ui.button("Open the demo song").clicked() {
        ui.close_menu();
        request_action(PendingAction::LoadDemo, project, undo, state);
    }
    ui.menu_button("Import", |ui| {
        ui.set_min_width(210.0);
        if ui.button("FL Studio project or score...").clicked() {
            ui.close_menu();
            request_action(PendingAction::ImportFl, project, undo, state);
        }
        if ui
            .button("MIDI file into the current pattern...")
            .on_hover_text("Replaces the selected instrument's notes in the current pattern")
            .clicked()
        {
            ui.close_menu();
            import_midi_dialog(project, undo, state);
        }
        if ui.button("FL Studio theme...").clicked() {
            ui.close_menu();
            import_theme_dialog(state);
        }
        if ui.button("Reset to the default theme").clicked() {
            ui.close_menu();
            state.theme = StudioTheme::dark_default();
            state.accent = None;
            state.status_message = "Default theme restored".to_string();
        }
    });
    ui.separator();
    let mut lock = state.lock_while_playing;
    if ui
        .checkbox(&mut lock, "Lock editing while playing")
        .on_hover_text("Off: change the song while it plays and record live (like Loopwave).\nOn: edits and undo are blocked until you stop.")
        .changed()
    {
        state.lock_while_playing = lock;
        if lock {
            state.rec_armed = false;
        }
        state.toast(if lock { "Editing locks while playing" } else { "You can edit while the song plays" });
    }
    ui.label(RichText::new("Accent colour").size(12.0).color(state.theme.text_muted));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let current = state.theme.accent_primary;
        for rgb in ACCENTS {
            let color = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::click());
            let painter = ui.painter();
            if color == current || resp.hovered() {
                painter.circle_stroke(rect.center(), 10.5, Stroke::new(2.0_f32, state.theme.text_primary));
            }
            painter.circle_filled(rect.center(), 8.0, color);
            if resp.clicked() {
                state.theme.accent_primary = color;
                state.accent = Some(rgb);
            }
        }
    });
    ui.separator();
    if ui.add(egui::Button::new("Keyboard shortcuts").shortcut_text("?")).clicked() {
        ui.close_menu();
        state.show_shortcuts = true;
    }
    if ui.button("Quit").clicked() {
        ui.close_menu();
        request_action(PendingAction::Quit, project, undo, state);
    }
}

/// Thin bar along the bottom edge: hints on the left, audio engine facts on the right.
pub fn show_status_bar(
    ctx: &egui::Context,
    state: &StudioState,
    audio_device_name: Option<&str>,
    is_audio_live: bool,
) {
    let theme = &state.theme;
    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(STATUS_BAR_HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(theme.bg_canvas)
                .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                .inner_margin(egui::Margin::symmetric(12, 0)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cpu = (state.meters.cpu_load * 100.0).clamp(0.0, 999.0);
                    let cpu_color = if cpu > 75.0 { theme.meter_stops[5] } else { theme.text_muted };
                    ui.label(RichText::new(format!("CPU {cpu:.0}%")).size(12.0).color(cpu_color));
                    ui.label(RichText::new("·").size(12.0).color(theme.text_muted));
                    let (text, color) = if is_audio_live {
                        (
                            format!(
                                "{}  ·  {:.1} kHz",
                                audio_device_name.unwrap_or("Audio output"),
                                state.meters.sample_rate as f32 / 1000.0
                            ),
                            theme.text_muted,
                        )
                    } else {
                        ("No audio output found".to_string(), theme.meter_stops[5])
                    };
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate());
                    if state.rec_armed {
                        ui.label(RichText::new("·").size(12.0).color(theme.text_muted));
                        ui.label(RichText::new("● REC armed").size(12.0).color(theme.meter_stops[5]))
                            .on_hover_text("Press R to disarm");
                    }
                    if state.edit_locked {
                        ui.label(RichText::new("·").size(12.0).color(theme.text_muted));
                        ui.label(RichText::new("Playing: editing locked").size(12.0).color(theme.accent_primary))
                            .on_hover_text("Stop playback (Space) to edit, undo or redo");
                    }

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let (hint, color) = match state.hover_hint.as_deref() {
                            Some(hint) => (hint, theme.text_primary),
                            None => (state.status_message.as_str(), theme.text_muted),
                        };
                        ui.add(egui::Label::new(RichText::new(hint).size(12.5).color(color)).truncate());
                    });
                });
            });
        });
}

/// Rename box, "unsaved changes" question and the shortcut list.
pub fn show_dialogs(ctx: &egui::Context, project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    let theme = state.theme.clone();

    // ---- rename
    if state.rename.is_some() {
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("rename_modal")).show(ctx, |ui| {
            ui.set_width(300.0);
            let what = match state.rename.as_ref().map(|(t, _)| t) {
                Some(RenameTarget::Project) => "Rename project",
                Some(RenameTarget::Track(_)) => "Rename track",
                Some(RenameTarget::Channel(_)) => "Rename instrument",
                Some(RenameTarget::Pattern(_)) => "Rename pattern",
                Some(RenameTarget::Bus(_)) => "Rename mixer channel",
                Some(RenameTarget::Marker(_)) => "Rename marker",
                None => "Rename",
            };
            ui.label(RichText::new(what).font(bold(16.0)));
            ui.add_space(8.0);
            if let Some((_, text)) = state.rename.as_mut() {
                let edit = ui.add(
                    egui::TextEdit::singleline(text)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(8, 6)),
                );
                if state.rename_focus_pending {
                    edit.request_focus();
                    state.rename_focus_pending = false;
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    apply = true;
                }
            }
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if accent_button(ui, "Rename", theme.accent_primary, Vec2::new(80.0, 28.0)).clicked() {
                    apply = true;
                }
                if ghost_button(ui, "Cancel", Vec2::new(70.0, 28.0), &theme).clicked() {
                    cancel = true;
                }
            });
        });
        if apply {
            state.apply_rename(project, undo);
        } else if cancel || modal.should_close() {
            state.rename = None;
        }
    }

    // ---- unsaved changes
    if let Some(action) = state.pending_action.clone() {
        let mut choice: Option<bool> = None; // Some(true) = save first, Some(false) = discard
        let mut cancel = false;
        let name = state.project_display_name(project);
        let modal = egui::Modal::new(egui::Id::new("unsaved_modal")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new("Save your changes?").font(bold(16.0)));
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("\"{name}\" has changes that have not been saved."))
                    .color(theme.text_muted),
            );
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if accent_button(ui, "Save", theme.accent_primary, Vec2::new(74.0, 28.0)).clicked() {
                    choice = Some(true);
                }
                if ghost_button(ui, "Don't save", Vec2::new(90.0, 28.0), &theme).clicked() {
                    choice = Some(false);
                }
                if ghost_button(ui, "Cancel", Vec2::new(70.0, 28.0), &theme).clicked() {
                    cancel = true;
                }
            });
        });
        match choice {
            Some(true) => {
                state.pending_action = None;
                if save_project(project, state) {
                    run_action(action, project, undo, state);
                }
            }
            Some(false) => {
                state.pending_action = None;
                state.unsaved_changes = false;
                run_action(action, project, undo, state);
            }
            None => {
                if cancel || modal.should_close() {
                    state.pending_action = None;
                }
            }
        }
    }

    // ---- "New project" template picker
    if state.show_templates && state.pending_action.is_none() {
        let mut picked: Option<ProjectTemplate> = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("template_modal")).show(ctx, |ui| {
            ui.set_width(660.0);
            ui.label(RichText::new("New project").font(bold(17.0)));
            ui.add_space(2.0);
            ui.label(
                RichText::new("Start blank, or open a short song and make it yours.")
                    .size(13.0)
                    .color(theme.text_muted),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for (i, t) in ProjectTemplate::ALL.into_iter().enumerate() {
                    if template_card(ui, t, i, &theme).clicked() {
                        picked = Some(t);
                    }
                }
            });
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ghost_button(ui, "Cancel", Vec2::new(76.0, 30.0), &theme).clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(t) = picked {
            state.show_templates = false;
            request_action(PendingAction::NewFromTemplate(t), project, undo, state);
        } else if cancel || modal.should_close() {
            state.show_templates = false;
        }
    }

    // ---- project notes (LMMS "Project Notes"); saved inside the project file
    if state.show_project_notes {
        let mut open = true;
        egui::Window::new(RichText::new("Project notes").font(bold(15.0)))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(420.0, 300.0))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Lyrics, ideas, credits, to-dos. Saved with the project.")
                        .size(12.5)
                        .color(theme.text_muted),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut project.notes)
                        .desired_width(f32::INFINITY)
                        .desired_rows(12)
                        .interactive(!state.edit_locked);
                    if ui.add(edit).changed() {
                        state.unsaved_changes = true;
                    }
                });
            });
        if !open {
            state.show_project_notes = false;
        }
    }

    // ---- shortcuts
    if state.show_shortcuts {
        let mut open = true;
        egui::Window::new(RichText::new("Keyboard shortcuts").font(bold(15.0)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(470.0);
                let groups: [(&str, &[(&str, &str)]); 5] = [
                    (
                        "Project",
                        &[
                            ("Ctrl+N / Ctrl+O", "New project (templates) / open"),
                            ("Ctrl+S / Ctrl+Shift+S", "Save / save as"),
                            ("Ctrl+E", "Export WAV"),
                            ("Ctrl+Z / Ctrl+Y", "Undo / redo (unlimited)"),
                            ("? or F1", "This shortcut sheet"),
                        ],
                    ),
                    (
                        "Playback",
                        &[
                            ("Space", "Play or pause"),
                            ("Home", "Back to the start"),
                            ("Shift+drag on ruler", "Set the loop region"),
                            ("M", "Add a marker at the playhead"),
                            ("[  /  ]", "Jump to the previous / next marker"),
                            ("Scroll over BPM", "Nudge the tempo by 1"),
                        ],
                    ),
                    (
                        "Recording",
                        &[
                            ("R", "Arm / disarm recording"),
                            ("A W S E D F T G Y H U J K", "Play the selected synth (Z / X = octave)"),
                            ("A S D F G H J K L ;", "Drum kit pads: kick, snare, clap, hats... (Shift = soft)"),
                            ("While armed + playing", "Played notes land in the pattern, snapped to the grid"),
                        ],
                    ),
                    (
                        "Editing",
                        &[
                            ("1 2 3 4", "Draw, Erase, Slice, Select tool"),
                            ("Delete", "Delete selected notes or clip"),
                            ("Ctrl+A / Ctrl+D", "Select all notes / duplicate selection"),
                            ("Ctrl+C / Ctrl+X / Ctrl+V", "Copy, cut, paste notes"),
                            ("Arrow keys", "Move selected notes (Shift+Up/Down = octave)"),
                            ("Right-click", "Delete a note or clip, reset a knob"),
                            ("Ctrl+mouse wheel", "Zoom the timeline or piano roll"),
                            ("Ctrl+I", "Split clips at the playhead"),
                            ("Ctrl+F", "Zoom the timeline to fit the song"),
                        ],
                    ),
                    (
                        "Panels",
                        &[
                            ("B", "Show or hide the library"),
                            ("F6 F7 F9 F10", "Beats, Piano Roll, Mixer, Instrument & Effects"),
                            ("Right-click a drum voice", "Fills, shifts, randomize and clear for that row"),
                        ],
                    ),
                ];
                for (title, rows) in groups {
                    ui.add_space(4.0);
                    ui.label(RichText::new(title).font(bold(13.5)).color(theme.accent_secondary));
                    egui::Grid::new(("shortcut_grid", title))
                        .num_columns(2)
                        .spacing([18.0, 4.0])
                        .show(ui, |ui| {
                            for (keys, what) in rows {
                                ui.label(RichText::new(*keys).font(FontId::monospace(12.5)).color(theme.text_primary));
                                ui.label(RichText::new(*what).size(13.0).color(theme.text_muted));
                                ui.end_row();
                            }
                        });
                }
            });
        if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.show_shortcuts = false;
        }
    }
}

/// One clickable card of the template picker: coloured art, name, description and tempo.
fn template_card(ui: &mut egui::Ui, template: ProjectTemplate, idx: usize, theme: &StudioTheme) -> egui::Response {
    const ART: [(egui::Color32, egui::Color32); 4] = [
        (egui::Color32::from_rgb(0x26, 0x23, 0x33), egui::Color32::from_rgb(0x26, 0x23, 0x33)),
        (egui::Color32::from_rgb(0x7B, 0x6C, 0xFF), egui::Color32::from_rgb(0xFF, 0x5D, 0x7D)),
        (egui::Color32::from_rgb(0xFF, 0xB3, 0x40), egui::Color32::from_rgb(0xFF, 0x5D, 0x7D)),
        (egui::Color32::from_rgb(0x2F, 0xC7, 0xB5), egui::Color32::from_rgb(0x4A, 0xA3, 0xFF)),
    ];
    let size = Vec2::new(155.0, 176.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let lift = if resp.hovered() { -2.0 } else { 0.0 };
    let card = rect.translate(Vec2::new(0.0, lift));
    let painter = ui.painter();
    painter.rect(
        card,
        12.0,
        theme.bg_surface,
        Stroke::new(1.0_f32, if resp.hovered() { theme.accent_primary } else { theme.border_subtle }),
        egui::StrokeKind::Inside,
    );

    // Art: a diagonal-ish gradient with a little wave drawn on it.
    let art = Rect::from_min_size(card.min + Vec2::splat(10.0), Vec2::new(card.width() - 20.0, 58.0));
    let (c1, c2) = ART[idx % ART.len()];
    let mut mesh = egui::Mesh::default();
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(art.left_top(), c1);
    mesh.colored_vertex(art.right_top(), tint(c1, c2, 0.6));
    mesh.colored_vertex(art.right_bottom(), c2);
    mesh.colored_vertex(art.left_bottom(), tint(c1, c2, 0.4));
    mesh.add_triangle(base, base + 1, base + 2);
    mesh.add_triangle(base, base + 2, base + 3);
    painter.add(egui::Shape::mesh(mesh));
    let wave_col = if idx == 0 { theme.text_muted } else { egui::Color32::from_white_alpha(230) };
    let pts: Vec<egui::Pos2> = (0..=40)
        .map(|i| {
            let t = i as f32 / 40.0;
            let amp = if idx == 0 { 0.0 } else { 9.0 * (1.0 - (t - 0.5).abs() * 1.2) };
            egui::pos2(
                art.left() + 22.0 + t * (art.width() - 44.0),
                art.center().y + (t * std::f32::consts::TAU * (1.5 + idx as f32 * 0.5)).sin() * amp,
            )
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(2.4_f32, wave_col)));

    let text_left = card.left() + 12.0;
    let mut y = art.bottom() + 10.0;
    painter.text(egui::pos2(text_left, y), egui::Align2::LEFT_TOP, template.name(), bold(14.0), theme.text_primary);
    y += 22.0;
    let galley = painter.layout(
        template.description().to_string(),
        FontId::proportional(11.5),
        theme.text_muted,
        card.width() - 24.0,
    );
    painter.galley(egui::pos2(text_left, y), galley, theme.text_muted);
    painter.text(
        egui::pos2(text_left, card.bottom() - 12.0),
        egui::Align2::LEFT_BOTTOM,
        if template == ProjectTemplate::Blank { "Empty".to_string() } else { format!("{} BPM", template.bpm()) },
        bold(11.0),
        with_alpha(theme.text_muted, 170),
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Keeps `with_alpha` in use for callers that tint status colours.
pub fn status_color(ok: bool, theme: &StudioTheme) -> egui::Color32 {
    if ok {
        theme.accent_secondary
    } else {
        with_alpha(theme.text_muted, 180)
    }
}
