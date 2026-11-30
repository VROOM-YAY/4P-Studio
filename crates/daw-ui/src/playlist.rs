//! Zone 3 — Center Primary Playlist / Arrangement Timeline.

use crate::state::{format_automation_target, RenameTarget, StudioState, StudioTab, UiAudioAction};
use crate::theme::{bold, color32_from_core, tint, with_alpha, StudioTheme};
use crate::widgets::{h_slider, icon_button, rotary_knob, toggle_badge, tool_strip, Icon};
use daw_core::{
    vol_to_db, AutomationPoint, AutomationTarget, ClipKind, EditTool,
    PlaylistClip, Project, UndoStack, MAX_INSERT_BUSES,
};
use eframe::egui::{self, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::path::Path;

/// Timeline zoom range in pixels per beat (low end lets long songs fit the window).
const MIN_ZOOM: f32 = 3.0;
const MAX_ZOOM: f32 = 160.0;
const HEADER_W: f32 = 204.0;

/// Deferred clip edits chosen from the "Edit clip" menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipEdit {
    SplitAtPlayhead,
    TrimToLoop,
    LoopClip,
    Normalize,
    ToggleReverse,
    ToggleInvert,
    ResetAudio,
}

#[derive(Debug, Clone, Copy)]
enum PlaylistDrag {
    MoveClip {
        clip_id: u32,
        grab_tick_offset: i64,
        /// Track the clip started on; a sound dropped on another track joins that track.
        origin_track: usize,
    },
    ResizeClip {
        clip_id: u32,
    },
    MoveAutoPoint {
        clip_id: u32,
        point_idx: usize,
    },
    SetLoop {
        anchor_tick: u32,
    },
}

pub fn show_playlist(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tool: &mut EditTool,
    active_tab: &mut StudioTab,
    dock_open: &mut bool,
) {
    let theme = state.theme.clone();
    let ppq = project.ppq.max(1);
    let bar_ticks = u32::from(ppq) * 4;
    let tab_before = *active_tab;

    // 1. Toolbar: add things on the left, tools in the middle, zoom on the right.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.spacing_mut().button_padding = egui::vec2(10.0, 5.0);
        ui.spacing_mut().interact_size.y = 28.0;

        ui.scope(|ui| {
            let dark = crate::theme::ON_ACCENT;
            let visuals = ui.visuals_mut();
            for w in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active, &mut visuals.widgets.open] {
                w.weak_bg_fill = theme.accent_primary;
                w.bg_fill = theme.accent_primary;
                w.bg_stroke = Stroke::NONE;
                w.fg_stroke = Stroke::new(1.0_f32, dark);
            }
            ui.menu_button(RichText::new("+ Add Track").font(bold(13.5)).color(dark), |ui| {
                ui.reset_style();
                ui.set_min_width(190.0);
                ui.label(RichText::new("Instrument").size(12.0).color(theme.text_muted));
                for (label, kind) in [
                    ("Synth (3 oscillators)", "Tri Osc"),
                    ("FM synth", "FM Synth"),
                    ("Drum kit", "16-Pad Drum Kit"),
                    ("Sampler", "Sampler"),
                ] {
                    if ui.button(label).clicked() {
                        ui.close_menu();
                        let inst = StudioState::default_instrument_for(kind);
                        state.add_instrument_track(project, undo, kind, inst);
                    }
                }
                ui.separator();
                if ui.button("Empty track").clicked() {
                    ui.close_menu();
                    state.add_playlist_track(project, undo);
                }
                if ui.button("Audio file...").clicked() {
                    ui.close_menu();
                    if let Some(path) = rfd::FileDialog::new().add_filter("WAV Audio", &["wav"]).pick_file() {
                        state.add_playlist_track(project, undo);
                        insert_audio_clip_from_path(project, undo, state, &path);
                    }
                }
            });
        });

        ui.menu_button("+ Add Clip", |ui| {
            ui.set_min_width(210.0);
            let track_idx = state.selected_track_idx.min(project.tracks.len().saturating_sub(1));
            let start = project.snap.snap_tick(state.meters.playhead_ticks.max(0.0) as u32, ppq);
            if ui
                .button("Current pattern")
                .on_hover_text("Places the pattern you are editing on the selected track at the playhead")
                .clicked()
            {
                ui.close_menu();
                let pat_len = state
                    .active_pattern(project)
                    .map(|p| p.length_ticks(ppq))
                    .unwrap_or(bar_ticks)
                    .max(bar_ticks);
                state.add_playlist_clip(
                    project,
                    undo,
                    track_idx,
                    start,
                    pat_len,
                    ClipKind::Pattern { pattern_id: state.active_pattern_id },
                );
            }
            if ui.button("Audio file...").clicked() {
                ui.close_menu();
                if let Some(path) = rfd::FileDialog::new().add_filter("WAV Audio", &["wav"]).pick_file() {
                    insert_audio_clip_from_path(project, undo, state, &path);
                }
            }
            ui.menu_button("Automation", |ui| {
                ui.set_min_width(200.0);
                let ch_id = state.selected_channel_id;
                let bus_idx = state.selected_bus_idx;
                for (label, target) in [
                    ("Master volume", AutomationTarget::MasterVolume),
                    ("Instrument filter cutoff", AutomationTarget::ChannelCutoff { channel_id: ch_id }),
                    ("Instrument volume", AutomationTarget::ChannelVolume { channel_id: ch_id }),
                    ("Instrument pan", AutomationTarget::ChannelPan { channel_id: ch_id }),
                    ("Mixer channel volume", AutomationTarget::MixerVolume { bus_index: bus_idx }),
                ] {
                    if ui.button(label).clicked() {
                        ui.close_menu();
                        let points = StudioState::default_automation_clip_points(bar_ticks);
                        state.add_playlist_clip(
                            project,
                            undo,
                            track_idx,
                            start,
                            bar_ticks * 4,
                            ClipKind::Automation { target, points },
                        );
                    }
                }
            });
        });

        ui.add_space(4.0);
        if tool_strip(ui, "playlist_tools", active_tool, &mut project.snap, &theme) {
            state.mark_mutated();
        }

        // Actions for the selected clip.
        if let Some(sel_id) = state.selected_clip_id {
            if let Some(pos) = project.clips.iter().position(|c| c.id == sel_id) {
                ui.separator();
                let is_muted = project.clips[pos].muted;
                if ui.button(if is_muted { "Unmute" } else { "Mute" }).on_hover_text("Mute the selected clip").clicked() {
                    let before = project.clone();
                    project.clips[pos].muted = !is_muted;
                    state.commit_if_changed(undo, &before, project);
                }
                if ui.button("Duplicate").on_hover_text("Copy the selected clip right after itself  (Ctrl+D)").clicked() {
                    state.duplicate_clip(project, undo, sel_id);
                }
                if let ClipKind::Pattern { pattern_id } = project.clips[pos].kind {
                    if ui
                        .button("Make unique")
                        .on_hover_text("Give this clip its own copy of the pattern so edits do not change the others")
                        .clicked()
                    {
                        if let Some(src_pat) = project.pattern_by_id(pattern_id).cloned() {
                            let before = project.clone();
                            let next_pid = project.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                            let mut unique = src_pat;
                            unique.id = next_pid;
                            unique.name = format!("{} #{}", unique.name, next_pid);
                            project.patterns.push(unique);
                            project.clips[pos].kind = ClipKind::Pattern { pattern_id: next_pid };
                            state.active_pattern_id = next_pid;
                            state.push_action(UiAudioAction::SetActivePattern(next_pid));
                            state.commit_if_changed(undo, &before, project);
                        }
                    }
                }
                let mut edit: Option<ClipEdit> = None;
                ui.menu_button("Edit clip", |ui| {
                    ui.set_min_width(250.0);
                    if ui.add(egui::Button::new("Split at playhead").shortcut_text("Ctrl+I")).clicked() {
                        edit = Some(ClipEdit::SplitAtPlayhead);
                    }
                    if ui
                        .button("Trim to loop region")
                        .on_hover_text("Keep only the part of the clip inside the loop region")
                        .clicked()
                    {
                        edit = Some(ClipEdit::TrimToLoop);
                    }
                    if ui.button("Loop this clip").on_hover_text("Set the loop region to this clip").clicked() {
                        edit = Some(ClipEdit::LoopClip);
                    }
                    let clip_len = project.clips[pos].length_ticks;
                    if let ClipKind::Audio { gain, fade_in_ticks, fade_out_ticks, reversed, inverted, .. } =
                        &mut project.clips[pos].kind
                    {
                        ui.separator();
                        ui.label(RichText::new("Audio").size(12.0).color(theme.text_muted));
                        let mut gain_db = 20.0 * gain.max(1e-4).log10();
                        let mut changed = ui
                            .add(egui::Slider::new(&mut gain_db, -40.0..=18.0).text("Gain").suffix(" dB").fixed_decimals(1))
                            .changed();
                        if changed {
                            *gain = 10.0_f32.powf(gain_db / 20.0).min(daw_core::MAX_CLIP_GAIN);
                        }
                        let beat = f32::from(ppq);
                        let len_beats = clip_len as f32 / beat;
                        let mut fi = *fade_in_ticks as f32 / beat;
                        let mut fo = *fade_out_ticks as f32 / beat;
                        if ui.add(egui::Slider::new(&mut fi, 0.0..=len_beats).text("Fade in").suffix(" beats")).changed() {
                            *fade_in_ticks = (fi * beat).round() as u32;
                            changed = true;
                        }
                        if ui.add(egui::Slider::new(&mut fo, 0.0..=len_beats).text("Fade out").suffix(" beats")).changed() {
                            *fade_out_ticks = (fo * beat).round() as u32;
                            changed = true;
                        }
                        if changed {
                            state.mark_mutated();
                        }
                        ui.horizontal(|ui| {
                            if ui.selectable_label(*reversed, "Reverse").on_hover_text("Play the clip backwards").clicked() {
                                edit = Some(ClipEdit::ToggleReverse);
                            }
                            if ui.selectable_label(*inverted, "Invert").on_hover_text("Flip the polarity").clicked() {
                                edit = Some(ClipEdit::ToggleInvert);
                            }
                            if ui.button("Normalize").on_hover_text("Raise the gain so the loudest peak sits at -0.2 dB").clicked() {
                                edit = Some(ClipEdit::Normalize);
                            }
                        });
                        if ui.button("Reset audio edits").clicked() {
                            edit = Some(ClipEdit::ResetAudio);
                        }
                    }
                    if edit.is_some() {
                        ui.close_menu();
                    }
                })
                .response
                .on_hover_text("Split, trim, fade, reverse, normalize...");
                match edit {
                    Some(ClipEdit::SplitAtPlayhead) => state.split_at_playhead(project, undo),
                    Some(ClipEdit::TrimToLoop) => state.trim_clip_to_loop(project, undo, sel_id),
                    Some(ClipEdit::LoopClip) => state.loop_clip(project, sel_id),
                    Some(ClipEdit::Normalize) => state.normalize_clip(project, undo, sel_id),
                    Some(kind @ (ClipEdit::ToggleReverse | ClipEdit::ToggleInvert | ClipEdit::ResetAudio)) => {
                        let before = project.clone();
                        if let ClipKind::Audio { reversed, inverted, gain, fade_in_ticks, fade_out_ticks, .. } =
                            &mut project.clips[pos].kind
                        {
                            match kind {
                                ClipEdit::ToggleReverse => *reversed = !*reversed,
                                ClipEdit::ToggleInvert => *inverted = !*inverted,
                                _ => {
                                    *reversed = false;
                                    *inverted = false;
                                    *gain = 1.0;
                                    *fade_in_ticks = 0;
                                    *fade_out_ticks = 0;
                                }
                            }
                        }
                        state.commit_if_changed(undo, &before, project);
                    }
                    None => {}
                }
                if ui.button("Delete").on_hover_text("Delete the selected clip  (Delete)").clicked() {
                    state.delete_clip(project, undo, sel_id);
                }
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui.button("Fit").on_hover_text("Zoom so the whole song fits  (Ctrl+F)").clicked() {
                state.playlist_fit_request = true;
            }
            ui.menu_button("Markers", |ui| {
                ui.set_min_width(220.0);
                let playhead = state.meters.playhead_ticks.max(0.0) as u32;
                if ui.add(egui::Button::new("Add marker at playhead").shortcut_text("M")).clicked() {
                    ui.close_menu();
                    state.add_marker_at(project, undo, playhead);
                }
                ui.menu_button("Add a marker every...", |ui| {
                    for bars in [1_u32, 2, 4, 8, 16] {
                        if ui.button(format!("{bars} bar{}", if bars == 1 { "" } else { "s" })).clicked() {
                            ui.close_menu();
                            state.add_markers_every(project, undo, bars);
                        }
                    }
                });
                ui.separator();
                if ui.add(egui::Button::new("Previous marker").shortcut_text("[")).clicked() {
                    state.jump_to_marker(project, false);
                }
                if ui.add(egui::Button::new("Next marker").shortcut_text("]")).clicked() {
                    state.jump_to_marker(project, true);
                }
                if !project.markers.is_empty() {
                    ui.separator();
                    let markers: Vec<(u32, String)> = project.markers.iter().map(|m| (m.tick, m.name.clone())).collect();
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for (tick, name) in markers {
                            let label = format!("{name}   ·  bar {}", tick / bar_ticks + 1);
                            if ui.button(label).on_hover_text("Move the playhead here").clicked() {
                                state.meters.playhead_ticks = f64::from(tick);
                                state.push_action(UiAudioAction::SeekTicks(f64::from(tick)));
                            }
                        }
                    });
                    if ui.button("Clear all markers").clicked() {
                        ui.close_menu();
                        let before = project.clone();
                        project.markers.clear();
                        state.commit_if_changed(undo, &before, project);
                    }
                }
            })
            .response
            .on_hover_text("Named positions on the timeline");
            if icon_button(ui, Icon::Plus, Vec2::splat(28.0), true, &theme).on_hover_text("Zoom in  (Ctrl+wheel)").clicked() {
                state.playlist_zoom_x = (state.playlist_zoom_x * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            }
            ui.scope(|ui| {
                ui.spacing_mut().slider_width = 80.0;
                ui.add(egui::Slider::new(&mut state.playlist_zoom_x, MIN_ZOOM..=MAX_ZOOM).logarithmic(true).show_value(false));
            });
            if icon_button(ui, Icon::Minus, Vec2::splat(28.0), true, &theme).on_hover_text("Zoom out  (Ctrl+wheel)").clicked() {
                state.playlist_zoom_x = (state.playlist_zoom_x / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            }
        });
    });

    // Keyboard: Delete removes the selected clip, Ctrl+D duplicates it (unless the piano
    // roll already used the key for its selected notes).
    if !ui.ctx().wants_keyboard_input() && !state.delete_key_used && state.rename.is_none() {
        if let Some(sel_id) = state.selected_clip_id {
            let (del, dup) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                    (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::D),
                )
            });
            if del {
                state.delete_clip(project, undo, sel_id);
            } else if dup {
                state.duplicate_clip(project, undo, sel_id);
            }
        }
    }

    ui.add_space(2.0);
    let tool = *active_tool;

    // Zoom to fit: the whole song across the visible lane width, scrolled to the start.
    let fit_now = std::mem::take(&mut state.playlist_fit_request);
    if fit_now {
        let avail = (ui.available_width() - HEADER_W - 20.0).max(120.0);
        let song_beats = project.song_length_ticks().max(bar_ticks) as f32 / f32::from(ppq);
        state.playlist_zoom_x = (avail / song_beats).clamp(MIN_ZOOM, MAX_ZOOM);
        state.status_message = "Zoomed to fit the song".to_string();
    }

    // 2. Track Headers (left) + Timeline Grid (right)
    let ruler_h = 24.0_f32;
    let track_h = state.playlist_track_height;
    let px_per_beat = state.playlist_zoom_x;
    let px_per_tick = px_per_beat / f32::from(ppq);

    let total_ticks = project
        .song_length_ticks()
        .max(bar_ticks * 8)
        .max(state.loop_end_tick + bar_ticks * 2);
    let total_width = (total_ticks as f32 * px_per_tick).max(900.0);
    let track_count = project.tracks.len().max(1);
    let total_tracks_h = track_count as f32 * track_h;

    // Ctrl + mouse wheel zooms the timeline.
    if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
        let zoom = ui.input(|i| i.zoom_delta());
        if (zoom - 1.0).abs() > 1e-3 {
            state.playlist_zoom_x = (state.playlist_zoom_x * zoom).clamp(MIN_ZOOM, MAX_ZOOM);
        }
    }

    // One scroll area for both axes: the scroll bars sit on the panel edges, and the
    // ruler / track headers stay pinned to the top / left of the visible region.
    let header_w = HEADER_W;
    let mut scroll = egui::ScrollArea::both()
        .id_salt("playlist_scroll")
        .auto_shrink([false, false]);
    if fit_now {
        scroll = scroll.horizontal_scroll_offset(0.0);
    }
    scroll
        .show_viewport(ui, |ui, viewport| {
            let content = Vec2::new(
                (header_w + total_width).max(viewport.width()),
                (ruler_h + total_tracks_h).max(viewport.height()),
            );
            let (full_rect, _) = ui.allocate_exact_size(content, Sense::hover());
            let pin = full_rect.min + viewport.min.to_vec2();

            let lanes_rect = Rect::from_min_max(
                Pos2::new(full_rect.left() + header_w, full_rect.top() + ruler_h),
                full_rect.max,
            );
            let ruler_rect = Rect::from_min_size(
                Pos2::new(lanes_rect.left(), pin.y),
                Vec2::new(lanes_rect.width(), ruler_h),
            );

            draw_timeline_lanes(
                ui,
                lanes_rect,
                project,
                undo,
                state,
                tool,
                active_tab,
                px_per_tick,
                track_h,
                &theme,
            );
            draw_timeline_ruler(ui, ruler_rect, project, undo, state, px_per_tick, &theme);
            draw_playhead_cursor(
                ui.painter(),
                Rect::from_min_max(ruler_rect.min, lanes_rect.max),
                ruler_rect,
                state.meters.playhead_ticks,
                px_per_tick,
                state.meters.playing,
                &theme,
            );

            // Pinned track header column (also blocks drags from reaching the lanes below it).
            let headers_rect = Rect::from_min_max(
                Pos2::new(pin.x, full_rect.top() + ruler_h),
                Pos2::new(pin.x + header_w, full_rect.bottom()),
            );
            ui.interact(
                headers_rect,
                Id::new("playlist_headers_bg"),
                Sense::click_and_drag(),
            );
            ui.painter().rect_filled(headers_rect, 0.0, theme.bg_panel);
            for t_idx in 0..project.tracks.len() {
                let row_rect = Rect::from_min_size(
                    Pos2::new(headers_rect.left(), headers_rect.top() + t_idx as f32 * track_h),
                    Vec2::new(header_w, track_h),
                );
                if ui.is_rect_visible(row_rect) {
                    draw_track_header_row(ui, project, undo, state, t_idx, row_rect, &theme);
                }
            }
            ui.painter().line_segment(
                [headers_rect.right_top(), headers_rect.right_bottom()],
                Stroke::new(1.0_f32, theme.border_subtle),
            );

            // Pinned top-left corner.
            let corner = Rect::from_min_size(pin, Vec2::new(header_w, ruler_h));
            ui.interact(corner, Id::new("playlist_corner"), Sense::click_and_drag());
            ui.painter().rect_filled(corner, 0.0, theme.bg_panel);
            ui.painter().line_segment(
                [corner.left_bottom(), corner.right_bottom()],
                Stroke::new(1.0_f32, theme.border_subtle),
            );
            ui.painter().line_segment(
                [corner.right_top(), corner.right_bottom()],
                Stroke::new(1.0_f32, theme.border_subtle),
            );
            ui.painter().text(
                Pos2::new(corner.left() + 8.0, corner.center().y),
                egui::Align2::LEFT_CENTER,
                format!("Tracks ({})", project.tracks.len()),
                FontId::proportional(12.0),
                theme.text_muted,
            );
        });

    // Opening a pattern from the timeline brings the editor panel up.
    if *active_tab != tab_before {
        *dock_open = true;
    }
}

fn draw_track_header_row(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    t_idx: usize,
    row_rect: Rect,
    theme: &StudioTheme,
) {
    let selected = state.selected_track_idx == t_idx;
    let t_color = color32_from_core(project.tracks[t_idx].color);
    let bus_idx = project.tracks[t_idx].mixer_bus.min(MAX_INSERT_BUSES);
    let track_name = project.tracks[t_idx].name.clone();

    let bg = if selected {
        tint(theme.bg_surface, t_color, 0.14)
    } else {
        theme.bg_panel
    };

    let row_resp = ui.interact(
        row_rect,
        Id::new(("playlist_track_header", t_idx)),
        Sense::click_and_drag(),
    );
    if row_resp.clicked() {
        state.focus_track(project, t_idx);
    }
    if row_resp.double_clicked() {
        state.begin_rename(RenameTarget::Track(t_idx), &track_name);
    }

    if ui.is_rect_visible(row_rect) {
        let p = ui.painter();
        p.rect_filled(row_rect, 0.0, bg);
        p.rect_filled(
            Rect::from_min_size(row_rect.min, Vec2::new(4.0, row_rect.height())),
            0.0,
            t_color,
        );
        p.line_segment(
            [
                Pos2::new(row_rect.left(), row_rect.bottom()),
                Pos2::new(row_rect.right(), row_rect.bottom()),
            ],
            Stroke::new(1.0_f32, theme.border_subtle),
        );
    }

    // Deferred so the menu closures do not fight over `project` while the row is laid out.
    let mut menu_action: Option<TrackMenuAction> = None;
    let mut track_menu = |ui: &mut egui::Ui| {
        ui.set_min_width(160.0);
        if ui.button("Rename...").clicked() {
            ui.close_menu();
            menu_action = Some(TrackMenuAction::Rename);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for color in daw_core::CHANNEL_PALETTE {
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                ui.painter().rect_filled(rect, 4.0, color32_from_core(color));
                if resp.clicked() {
                    ui.close_menu();
                    menu_action = Some(TrackMenuAction::Color(color));
                }
            }
        });
        ui.separator();
        if ui.button("Move up").clicked() {
            ui.close_menu();
            menu_action = Some(TrackMenuAction::Move(-1));
        }
        if ui.button("Move down").clicked() {
            ui.close_menu();
            menu_action = Some(TrackMenuAction::Move(1));
        }
        ui.separator();
        if ui.button("Delete track").clicked() {
            ui.close_menu();
            menu_action = Some(TrackMenuAction::Delete);
        }
    };
    row_resp.context_menu(&mut track_menu);

    let inner = row_rect.shrink2(Vec2::new(10.0, 5.0));
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner), |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // Long names wrap onto a second line instead of being cut off.
            let name_w = (inner.width() - 2.0 * 24.0 - 3.0 * 4.0).max(40.0);
            let name_color = if selected { theme.text_primary } else { theme.text_muted };
            let mut job = egui::text::LayoutJob::single_section(
                track_name.clone(),
                egui::TextFormat { font_id: bold(13.0), color: name_color, ..Default::default() },
            );
            job.wrap = egui::text::TextWrapping {
                max_width: name_w,
                max_rows: 2,
                break_anywhere: false,
                overflow_character: Some('…'),
            };
            let galley = ui.fonts(|f| f.layout_job(job));
            let (name_rect, name_resp) =
                ui.allocate_exact_size(Vec2::new(name_w, galley.size().y.max(24.0)), Sense::click());
            let text_top = if galley.rows.len() > 1 { name_rect.top() } else { name_rect.center().y - galley.size().y / 2.0 };
            ui.painter().galley(Pos2::new(name_rect.left(), text_top), galley, name_color);
            let name_resp = name_resp.on_hover_text(&track_name);
            if name_resp.clicked() {
                state.focus_track(project, t_idx);
            }
            if name_resp.double_clicked() {
                state.begin_rename(RenameTarget::Track(t_idx), &track_name);
            }
            name_resp.context_menu(&mut track_menu);

            // Top-aligned: a centred group would stretch to the full header height and push
            // the volume row out of the header.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let solo = project.tracks[t_idx].solo;
                if toggle_badge(ui, "S", solo, theme.accent_secondary, Vec2::new(24.0, 24.0), theme)
                    .on_hover_text("Solo: hear only this track")
                    .clicked()
                {
                    project.tracks[t_idx].solo = !solo;
                    state.mark_mutated();
                }
                let muted = project.tracks[t_idx].muted;
                if toggle_badge(ui, "M", muted, theme.accent_primary, Vec2::new(24.0, 24.0), theme)
                    .on_hover_text("Mute this track")
                    .clicked()
                {
                    project.tracks[t_idx].muted = !muted;
                    state.mark_mutated();
                }
            });
        });

        ui.add_space(1.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if let Some(bus) = project.mixer_buses.get_mut(bus_idx) {
                let bus_name = bus.name.clone();
                let (res_vol, vol_resp) = h_slider(
                    ui,
                    &mut bus.volume,
                    0.0..=1.25,
                    1.0,
                    Vec2::new(92.0, 20.0),
                    t_color,
                    theme,
                );
                let db = crate::theme::format_db(vol_to_db(bus.volume));
                if vol_resp.hovered() || vol_resp.dragged() {
                    state.hover_hint = Some(format!("{bus_name} volume: {db}"));
                }
                vol_resp.on_hover_text(format!("Volume: {db}\nDouble-click to reset"));
                if res_vol.changed {
                    state.mark_mutated();
                }
                let res_pan = rotary_knob(
                    ui,
                    ("trk_pan", t_idx),
                    &mut bus.pan,
                    -1.0..=1.0,
                    0.0,
                    22.0,
                    theme.accent_secondary,
                    &format!("{bus_name} Pan"),
                    true,
                    false,
                    |v| format!("{:.0}%", v * 100.0),
                    &mut state.hover_hint,
                    theme,
                );
                if res_pan.changed {
                    state.mark_mutated();
                }
            }

            // Which mixer channel this track plays through.
            egui::ComboBox::from_id_salt(("track_bus", t_idx))
                .width(40.0)
                .selected_text(RichText::new(format!("{bus_idx}")).size(12.0))
                .show_ui(ui, |ui| {
                    for b in 0..=MAX_INSERT_BUSES.min(project.mixer_buses.len().saturating_sub(1)) {
                        let bname = &project.mixer_buses[b].name;
                        if ui
                            .selectable_value(&mut project.tracks[t_idx].mixer_bus, b, format!("{b}: {bname}"))
                            .clicked()
                        {
                            state.selected_bus_idx = b;
                            state.mark_mutated();
                        }
                    }
                })
                .response
                .on_hover_text("Mixer channel this track plays through");
        });
    });

    match menu_action {
        Some(TrackMenuAction::Rename) => state.begin_rename(RenameTarget::Track(t_idx), &track_name),
        Some(TrackMenuAction::Color(color)) => {
            let before = project.clone();
            project.tracks[t_idx].color = color;
            state.commit_if_changed(undo, &before, project);
        }
        Some(TrackMenuAction::Move(delta)) => state.move_track(project, undo, t_idx, delta),
        Some(TrackMenuAction::Delete) => state.delete_track(project, undo, t_idx),
        None => {}
    }
}

enum TrackMenuAction {
    Rename,
    Color(daw_core::ColorRgba),
    Move(isize),
    Delete,
}

/// Grid step in ticks so lines stay at least `min_px` apart at the current zoom.
fn grid_step_ticks(beat_ticks: u32, px_per_tick: f32, min_px: f32) -> u32 {
    let bar_ticks = beat_ticks * 4;
    let mut step = beat_ticks;
    while step as f32 * px_per_tick < min_px {
        step = if step < bar_ticks { bar_ticks } else { step * 2 };
    }
    step
}

/// Tick range `[first, last]` of `rect` (starting at tick 0 on its left edge) that is on screen,
/// with `first` aligned down to `align`.
fn visible_tick_range(ui: &egui::Ui, rect: Rect, px_per_tick: f32, align: u32) -> (u32, u32) {
    let clip = ui.clip_rect().intersect(rect);
    let first = ((clip.left() - rect.left()).max(0.0) / px_per_tick) as u32;
    let last = ((clip.right() - rect.left()).max(0.0) / px_per_tick).ceil() as u32 + 1;
    let align = align.max(1);
    ((first / align) * align, last)
}

/// Marker within a few pixels of screen x `x`.
fn marker_near(project: &Project, rect: Rect, px_per_tick: f32, x: f32) -> Option<(u32, String)> {
    project
        .markers
        .iter()
        .filter(|m| (rect.left() + m.tick as f32 * px_per_tick - x).abs() <= 6.0)
        .min_by(|a, b| {
            let da = (rect.left() + a.tick as f32 * px_per_tick - x).abs();
            let db = (rect.left() + b.tick as f32 * px_per_tick - x).abs();
            da.total_cmp(&db)
        })
        .map(|m| (m.tick, m.name.clone()))
}

fn draw_timeline_ruler(
    ui: &mut egui::Ui,
    ruler_rect: Rect,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    px_per_tick: f32,
    theme: &StudioTheme,
) {
    let resp = ui.interact(ruler_rect, Id::new("playlist_ruler"), Sense::click_and_drag());
    let ppq = project.ppq.max(1);
    let beat_ticks = u32::from(ppq);
    let bar_ticks = beat_ticks * 4;
    let drag_id = Id::new("playlist_drag_state");
    let ctx_id = Id::new("playlist_ruler_ctx");

    // Double-clicking a marker renames it.
    if resp.double_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            if let Some((tick, name)) = marker_near(project, ruler_rect, px_per_tick, pos.x) {
                state.begin_rename(RenameTarget::Marker(tick), &name);
            }
        }
    }

    if resp.drag_started() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let raw_tick = ((pos.x - ruler_rect.left()).max(0.0) / px_per_tick) as u32;
            let snapped = project.snap.snap_tick(raw_tick, ppq);
            let shift = ui.input(|i| i.modifiers.shift);
            if shift {
                ui.ctx().data_mut(|d| d.insert_temp(drag_id, PlaylistDrag::SetLoop { anchor_tick: snapped }));
            } else {
                // Clicking right on a marker lands exactly on it.
                let target = marker_near(project, ruler_rect, px_per_tick, pos.x).map_or(snapped, |(t, _)| t);
                state.meters.playhead_ticks = f64::from(target);
                state.push_action(UiAudioAction::SeekTicks(f64::from(target)));
            }
        }
    }
    if resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let raw_tick = ((pos.x - ruler_rect.left()).max(0.0) / px_per_tick) as u32;
            let snapped = project.snap.snap_tick(raw_tick, ppq);
            let drag = ui.ctx().data(|d| d.get_temp::<PlaylistDrag>(drag_id));
            if let Some(PlaylistDrag::SetLoop { anchor_tick }) = drag {
                let start = anchor_tick.min(snapped);
                let end = anchor_tick.max(snapped).max(start + bar_ticks);
                state.loop_enabled = true;
                state.loop_start_tick = start;
                state.loop_end_tick = end;
                state.push_action(UiAudioAction::SetLoop {
                    enabled: true,
                    start_tick: start,
                    end_tick: end,
                });
            } else {
                state.meters.playhead_ticks = f64::from(snapped);
                state.push_action(UiAudioAction::SeekTicks(f64::from(snapped)));
            }
        }
    }
    if resp.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove::<PlaylistDrag>(drag_id));
    }

    // Right-click: marker menu at the clicked position.
    if resp.secondary_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let raw_tick = ((pos.x - ruler_rect.left()).max(0.0) / px_per_tick) as u32;
            let snapped = project.snap.snap_tick(raw_tick, ppq);
            let near = marker_near(project, ruler_rect, px_per_tick, pos.x);
            ui.ctx().data_mut(|d| d.insert_temp(ctx_id, (snapped, near)));
        }
    }
    resp.context_menu(|ui| {
        ui.set_min_width(190.0);
        let Some((tick, near)) = ui.ctx().data(|d| d.get_temp::<(u32, Option<(u32, String)>)>(ctx_id)) else {
            ui.close_menu();
            return;
        };
        if let Some((m_tick, m_name)) = near {
            ui.label(RichText::new(&m_name).strong());
            if ui.button("Rename marker...").clicked() {
                ui.close_menu();
                state.begin_rename(RenameTarget::Marker(m_tick), &m_name);
            }
            if ui.button("Delete marker").clicked() {
                ui.close_menu();
                state.delete_marker(project, undo, m_tick);
            }
            ui.separator();
        }
        if ui.button(format!("Add marker at bar {}", tick / bar_ticks + 1)).clicked() {
            ui.close_menu();
            state.add_marker_at(project, undo, tick);
        }
        if ui.button("Set loop to this bar").clicked() {
            ui.close_menu();
            let start = (tick / bar_ticks) * bar_ticks;
            state.loop_enabled = true;
            state.loop_start_tick = start;
            state.loop_end_tick = start + bar_ticks;
            state.push_action(UiAudioAction::SetLoop { enabled: true, start_tick: start, end_tick: start + bar_ticks });
        }
    });

    if resp.hovered() {
        state.hover_hint = Some(
            "Ruler: click/drag to seek | Shift+drag sets the loop | right-click for markers | double-click a marker to rename"
                .to_string(),
        );
    }

    if !ui.is_rect_visible(ruler_rect) {
        return;
    }

    let p = ui.painter();
    p.rect_filled(ruler_rect, 0.0, theme.bg_panel);

    // Loop range band
    if state.loop_enabled && state.loop_end_tick > state.loop_start_tick {
        let lx0 = ruler_rect.left() + state.loop_start_tick as f32 * px_per_tick;
        let lx1 = ruler_rect.left() + state.loop_end_tick as f32 * px_per_tick;
        let loop_rect = Rect::from_min_max(
            Pos2::new(lx0, ruler_rect.top()),
            Pos2::new(lx1, ruler_rect.top() + 7.0),
        );
        p.rect_filled(loop_rect, 1.0, theme.accent_secondary);
    }

    // Only the visible part of the ruler is drawn; labels stay at least ~34 px apart.
    let line_step = grid_step_ticks(beat_ticks, px_per_tick, 6.0);
    let label_step = grid_step_ticks(beat_ticks, px_per_tick, 34.0).max(bar_ticks);
    let (first, last) = visible_tick_range(ui, ruler_rect, px_per_tick, label_step);
    let mut tick = first;
    while tick <= last {
        let x = ruler_rect.left() + tick as f32 * px_per_tick;
        if tick % label_step == 0 {
            p.line_segment(
                [Pos2::new(x, ruler_rect.top() + 5.0), Pos2::new(x, ruler_rect.bottom())],
                Stroke::new(1.0_f32, theme.border_subtle),
            );
            p.text(
                Pos2::new(x + 4.0, ruler_rect.center().y + 2.0),
                egui::Align2::LEFT_CENTER,
                format!("{}", tick / bar_ticks + 1),
                FontId::monospace(12.0),
                theme.text_primary,
            );
        } else {
            p.line_segment(
                [Pos2::new(x, ruler_rect.bottom() - 6.0), Pos2::new(x, ruler_rect.bottom())],
                Stroke::new(1.0_f32, with_alpha(theme.border_subtle, 150)),
            );
        }
        tick += line_step;
    }

    // Markers: flag + name.
    let marker_col = color32_from_core(daw_core::CHANNEL_PALETTE[2]);
    let (first, last) = visible_tick_range(ui, ruler_rect, px_per_tick, 1);
    for m in project.markers.iter().filter(|m| m.tick + bar_ticks * 2 >= first && m.tick <= last) {
        let x = ruler_rect.left() + m.tick as f32 * px_per_tick;
        p.line_segment(
            [Pos2::new(x, ruler_rect.top()), Pos2::new(x, ruler_rect.bottom())],
            Stroke::new(1.5_f32, marker_col),
        );
        let galley = p.layout_no_wrap(m.name.clone(), FontId::proportional(11.0), crate::theme::ON_ACCENT);
        let tag = Rect::from_min_size(
            Pos2::new(x, ruler_rect.bottom() - galley.size().y - 3.0),
            galley.size() + Vec2::new(8.0, 2.0),
        );
        p.rect_filled(tag, 2.0, marker_col);
        p.galley(Pos2::new(tag.left() + 4.0, tag.top() + 1.0), galley, crate::theme::ON_ACCENT);
    }

    p.line_segment(
        [
            Pos2::new(ruler_rect.left(), ruler_rect.bottom()),
            Pos2::new(ruler_rect.right(), ruler_rect.bottom()),
        ],
        Stroke::new(1.0_f32, theme.border_subtle),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_timeline_lanes(
    ui: &mut egui::Ui,
    lanes_rect: Rect,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tool: EditTool,
    active_tab: &mut StudioTab,
    px_per_tick: f32,
    track_h: f32,
    theme: &StudioTheme,
) {
    let resp = ui.interact(
        lanes_rect,
        Id::new("playlist_grid_canvas"),
        Sense::click_and_drag(),
    );
    let ppq = project.ppq.max(1);
    let beat_ticks = u32::from(ppq);
    let bar_ticks = beat_ticks * 4;
    let snap_quantum = project.snap.ticks_per_snap(ppq);

    // Paint grid background
    if ui.is_rect_visible(lanes_rect) {
        let p = ui.painter();
        p.rect_filled(lanes_rect, 0.0, theme.pl_grid_back);

        // Alternating bar shading (visible range only)
        let (first_bar_tick, max_ticks) = visible_tick_range(ui, lanes_rect, px_per_tick, bar_ticks * 2);
        let mut bar_tick = first_bar_tick;
        let mut bar_idx = first_bar_tick / bar_ticks;
        while bar_tick <= max_ticks {
            let x0 = lanes_rect.left() + bar_tick as f32 * px_per_tick;
            let x1 = (x0 + bar_ticks as f32 * px_per_tick).min(lanes_rect.right());
            if bar_idx % 2 == 1 {
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(x0, lanes_rect.top()),
                        Pos2::new(x1, lanes_rect.bottom()),
                    ),
                    0.0,
                    with_alpha(theme.bg_surface, 42),
                );
            }
            bar_tick += bar_ticks;
            bar_idx += 1;
        }

        // Beat & bar lines, thinned out when zoomed far out
        let line_step = grid_step_ticks(beat_ticks, px_per_tick, 6.0);
        let mut t = first_bar_tick;
        while t <= max_ticks {
            let x = lanes_rect.left() + t as f32 * px_per_tick;
            let is_bar = t.is_multiple_of(bar_ticks);
            p.line_segment(
                [Pos2::new(x, lanes_rect.top()), Pos2::new(x, lanes_rect.bottom())],
                Stroke::new(
                    1.0_f32,
                    if is_bar {
                        theme.border_subtle
                    } else {
                        with_alpha(theme.border_subtle, 90)
                    },
                ),
            );
            t += line_step;
        }

        // Marker lines through every lane
        let marker_col = with_alpha(color32_from_core(daw_core::CHANNEL_PALETTE[2]), 120);
        for m in project.markers.iter().filter(|m| m.tick >= first_bar_tick && m.tick <= max_ticks) {
            let x = lanes_rect.left() + m.tick as f32 * px_per_tick;
            p.line_segment(
                [Pos2::new(x, lanes_rect.top()), Pos2::new(x, lanes_rect.bottom())],
                Stroke::new(1.0_f32, marker_col),
            );
        }

        // Horizontal track lanes
        for idx in 0..=project.tracks.len() {
            let y = lanes_rect.top() + idx as f32 * track_h;
            p.line_segment(
                [Pos2::new(lanes_rect.left(), y), Pos2::new(lanes_rect.right(), y)],
                Stroke::new(1.0_f32, theme.border_subtle),
            );
        }
    }

    // Draw existing clips
    let clip_count = project.clips.len();
    for idx in 0..clip_count {
        let clip_rect = clip_screen_rect(&project.clips[idx], lanes_rect, px_per_tick, track_h);
        if ui.is_rect_visible(clip_rect) {
            draw_clip_visual(ui, project, state, idx, clip_rect, theme);
        }
    }

    // Slice preview hairline
    if active_tool == EditTool::Slice {
        if let Some(pos) = resp.hover_pos() {
            let raw_tick = ((pos.x - lanes_rect.left()).max(0.0) / px_per_tick) as u32;
            let snapped = project.snap.snap_tick(raw_tick, ppq);
            let sx = lanes_rect.left() + snapped as f32 * px_per_tick;
            ui.painter().line_segment(
                [
                    Pos2::new(sx, lanes_rect.top()),
                    Pos2::new(sx, lanes_rect.bottom()),
                ],
                Stroke::new(1.5_f32, theme.accent_primary),
            );
        }
    }

    // Grid & clip interactions
    let drag_id = Id::new("playlist_drag_state");
    let pointer_pos = ui.input(|i| i.pointer.interact_pos());

    // Handle Automation breakpoint editing before clip move if hovering near a point
    if let Some(pos) = pointer_pos {
        let hit_clip_idx = find_clip_at(project, lanes_rect, pos, px_per_tick, track_h);

        // Right-click deletes automation point or clip
        if resp.secondary_clicked() {
            if let Some(c_idx) = hit_clip_idx {
                let clip_rect = clip_screen_rect(&project.clips[c_idx], lanes_rect, px_per_tick, track_h);
                if let Some(pt_idx) = find_auto_point_near(&project.clips[c_idx], clip_rect, pos, px_per_tick) {
                    let before = project.clone();
                    if let ClipKind::Automation { points, .. } = &mut project.clips[c_idx].kind {
                        if points.len() > 1 {
                            points.remove(pt_idx);
                            state.commit_if_changed(undo, &before, project);
                        }
                    }
                    return;
                }
                let before = project.clone();
                project.clips.remove(c_idx);
                state.commit_if_changed(undo, &before, project);
                return;
            }
        }

        // Double-click opens Pattern in Piano Roll or adds Automation breakpoint
        if resp.double_clicked() {
            if let Some(c_idx) = hit_clip_idx {
                let clip_rect = clip_screen_rect(&project.clips[c_idx], lanes_rect, px_per_tick, track_h);
                let before = project.clone();
                match &mut project.clips[c_idx].kind {
                    ClipKind::Pattern { .. } => {
                        // Opens this sound in the Piano Roll with its own instrument selected.
                        let clip_id = project.clips[c_idx].id;
                        state.focus_clip_sound(project, clip_id);
                        *active_tab = StudioTab::PianoRoll;
                        return;
                    }
                    ClipKind::Automation { points, .. } => {
                        let local_tick = ((pos.x - clip_rect.left()).max(0.0) / px_per_tick) as u32;
                        let val = (1.0 - ((pos.y - (clip_rect.top() + 18.0)) / (clip_rect.height() - 22.0).max(1.0))).clamp(0.0, 1.0);
                        points.push(AutomationPoint::new(local_tick, val));
                        points.sort_by_key(|p| p.tick);
                        state.commit_if_changed(undo, &before, project);
                        return;
                    }
                    ClipKind::Audio { .. } => {}
                }
            }
        }

        if resp.clicked() || resp.drag_started() {
            let track_idx = (((pos.y - lanes_rect.top()).max(0.0) / track_h) as usize)
                .min(project.tracks.len().saturating_sub(1));
            let raw_tick = ((pos.x - lanes_rect.left()).max(0.0) / px_per_tick) as u32;
            let snapped = project.snap.snap_tick(raw_tick, ppq);

            if let Some(c_idx) = hit_clip_idx {
                let clip_id = project.clips[c_idx].id;
                state.selected_clip_id = Some(clip_id);
                state.selected_track_idx = project.clips[c_idx].track_index;
                // The selected sound is the one the editors show: no manual instrument picking.
                state.focus_clip_sound(project, clip_id);
                let clip_rect = clip_screen_rect(&project.clips[c_idx], lanes_rect, px_per_tick, track_h);

                match active_tool {
                    EditTool::Erase => {
                        let before = project.clone();
                        project.clips.remove(c_idx);
                        state.commit_if_changed(undo, &before, project);
                    }
                    EditTool::Slice => {
                        state.split_clip_at(project, undo, c_idx, snapped);
                    }
                    _ => {
                        if let Some(pt_idx) =
                            find_auto_point_near(&project.clips[c_idx], clip_rect, pos, px_per_tick)
                        {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    drag_id,
                                    PlaylistDrag::MoveAutoPoint {
                                        clip_id,
                                        point_idx: pt_idx,
                                    },
                                );
                            });
                        } else if (clip_rect.right() - pos.x).abs() <= 9.0 {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(drag_id, PlaylistDrag::ResizeClip { clip_id });
                            });
                        } else {
                            let grab_offset = i64::from(raw_tick) - i64::from(project.clips[c_idx].start_tick);
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    drag_id,
                                    PlaylistDrag::MoveClip {
                                        clip_id,
                                        grab_tick_offset: grab_offset,
                                        origin_track: project.clips[c_idx].track_index,
                                    },
                                );
                            });
                        }
                    }
                }
            } else if active_tool == EditTool::Draw
                && pos.y < lanes_rect.top() + project.tracks.len() as f32 * track_h
            {
                let pat_id = state.active_pattern_id;
                let pat_len = state
                    .active_pattern(project)
                    .map(|p| p.length_ticks(ppq))
                    .unwrap_or(bar_ticks)
                    .max(bar_ticks);
                let before = project.clone();
                let new_id = state.add_playlist_clip(
                    project,
                    undo,
                    track_idx,
                    snapped,
                    pat_len,
                    ClipKind::Pattern { pattern_id: pat_id },
                );
                // Drawn on an instrument's track, a single-instrument sound plays on that instrument.
                if state.adopt_clip_into_track(project, new_id) {
                    state.commit_if_changed(undo, &before, project);
                }
                state.focus_clip_sound(project, new_id);
            }
        }
    }

    if resp.dragged() {
        if let (Some(pos), Some(drag)) = (
            pointer_pos,
            ui.ctx().data(|d| d.get_temp::<PlaylistDrag>(drag_id)),
        ) {
            let raw_tick = ((pos.x - lanes_rect.left()).max(0.0) / px_per_tick) as i64;
            let track_idx = (((pos.y - lanes_rect.top()).max(0.0) / track_h) as usize)
                .min(project.tracks.len().saturating_sub(1));

            match drag {
                PlaylistDrag::MoveClip {
                    clip_id,
                    grab_tick_offset,
                    ..
                } => {
                    if let Some(clip) = project.clips.iter_mut().find(|c| c.id == clip_id) {
                        let target_raw = (raw_tick - grab_tick_offset).max(0) as u32;
                        let snapped = project.snap.snap_tick(target_raw, ppq);
                        if clip.start_tick != snapped || clip.track_index != track_idx {
                            clip.start_tick = snapped;
                            clip.track_index = track_idx;
                            state.mark_mutated();
                        }
                    }
                }
                PlaylistDrag::ResizeClip { clip_id } => {
                    if let Some(clip) = project.clips.iter_mut().find(|c| c.id == clip_id) {
                        let end_snapped = project.snap.snap_tick(raw_tick.max(0) as u32, ppq);
                        let min_len = snap_quantum.max(24);
                        let new_len = end_snapped.saturating_sub(clip.start_tick).max(min_len);
                        if clip.length_ticks != new_len {
                            clip.length_ticks = new_len;
                            state.mark_mutated();
                        }
                    }
                }
                PlaylistDrag::MoveAutoPoint { clip_id, point_idx } => {
                    if let Some(clip) = project.clips.iter().find(|c| c.id == clip_id).cloned() {
                        let clip_rect = clip_screen_rect(&clip, lanes_rect, px_per_tick, track_h);
                        let local_tick = ((pos.x - clip_rect.left()).max(0.0) / px_per_tick)
                            .min(clip.length_ticks as f32) as u32;
                        let val = (1.0
                            - ((pos.y - (clip_rect.top() + 18.0))
                                / (clip_rect.height() - 22.0).max(1.0)))
                        .clamp(0.0, 1.0);
                        if let Some(clip_mut) = project.clips.iter_mut().find(|c| c.id == clip_id) {
                            if let ClipKind::Automation { points, .. } = &mut clip_mut.kind {
                                if let Some(pt) = points.get_mut(point_idx) {
                                    pt.tick = local_tick;
                                    pt.value = val;
                                    state.mark_mutated();
                                }
                            }
                        }
                    }
                }
                PlaylistDrag::SetLoop { .. } => {}
            }
        }
    }

    if resp.drag_stopped() {
        // A sound dropped on another track joins that track's instrument.
        if let Some(PlaylistDrag::MoveClip { clip_id, origin_track, .. }) =
            ui.ctx().data(|d| d.get_temp::<PlaylistDrag>(drag_id))
        {
            let moved = project.clips.iter().find(|c| c.id == clip_id).map(|c| c.track_index);
            if moved.is_some_and(|t| t != origin_track) {
                state.adopt_clip_into_track(project, clip_id);
                state.focus_clip_sound(project, clip_id);
            }
        }
        ui.ctx().data_mut(|d| d.remove::<PlaylistDrag>(drag_id));
    }
}

fn draw_clip_visual(
    ui: &mut egui::Ui,
    project: &Project,
    state: &StudioState,
    clip_idx: usize,
    rect: Rect,
    theme: &StudioTheme,
) {
    let clip = &project.clips[clip_idx];
    let selected = state.selected_clip_id == Some(clip.id);
    let p = ui.painter();

    // Every sound takes the colour of the track it sits on.
    let track_color = project.tracks.get(clip.track_index).map(|t| color32_from_core(t.color));
    let (title, kind_color) = match &clip.kind {
        ClipKind::Pattern { pattern_id } => {
            if let Some(pat) = project.pattern_by_id(*pattern_id) {
                (pat.name.clone(), color32_from_core(pat.color))
            } else {
                (format!("Pattern {pattern_id}"), theme.accent_primary)
            }
        }
        ClipKind::Audio { sample_path, reversed, inverted, .. } => {
            let mut name = std::path::Path::new(sample_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Audio Clip")
                .to_string();
            if *reversed {
                name.push_str("  [rev]");
            }
            if *inverted {
                name.push_str("  [inv]");
            }
            (name, theme.accent_secondary)
        }
        ClipKind::Automation { target, .. } => (
            format!("Auto: {}", format_automation_target(target, project)),
            crate::theme::color32_from_core(daw_core::CHANNEL_PALETTE[4]),
        ),
    };
    let base_color = track_color.unwrap_or(kind_color);

    let fill_alpha = if clip.muted { 24 } else { 58 };
    let header_alpha = if clip.muted { 80 } else { 195 };
    p.rect_filled(rect, 4.0, with_alpha(base_color, fill_alpha));

    let header_h = 16.0_f32.min(rect.height());
    let header_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), header_h));
    p.rect_filled(header_rect, 3.0, with_alpha(base_color, header_alpha));

    let label = if clip.muted {
        format!("[M] {title}")
    } else {
        title
    };
    p.text(
        Pos2::new(header_rect.left() + 5.0, header_rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.5),
        crate::theme::ON_ACCENT,
    );

    let body_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 2.0, rect.top() + header_h + 2.0),
        Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0),
    );
    if body_rect.height() > 6.0 && body_rect.width() > 6.0 {
        match &clip.kind {
            ClipKind::Pattern { pattern_id } => {
                if let Some(pat) = project.pattern_by_id(*pattern_id) {
                    let pat_len = pat.length_ticks(project.ppq).max(1) as f32;
                    for (_, notes) in &pat.notes {
                        for n in notes {
                            let nx0 = body_rect.left()
                                + (n.start_tick as f32 / pat_len) * body_rect.width();
                            let nx1 = (nx0
                                + ((n.duration_ticks.max(12) as f32 / pat_len)
                                    * body_rect.width()))
                            .min(body_rect.right());
                            let pitch_norm = 1.0 - (f32::from(n.pitch.clamp(24, 96) - 24) / 72.0);
                            let ny = body_rect.top() + pitch_norm * (body_rect.height() - 3.0);
                            if nx0 <= body_rect.right() {
                                p.line_segment(
                                    [Pos2::new(nx0, ny), Pos2::new(nx1, ny)],
                                    Stroke::new(2.0_f32, with_alpha(base_color, 210)),
                                );
                            }
                        }
                    }
                }
            }
            ClipKind::Audio {
                sample_path,
                offset_samples,
                gain,
                fade_in_ticks,
                fade_out_ticks,
                reversed,
                inverted,
            } => {
                if let Some(asset) = state.loaded_samples.get(sample_path).filter(|a| !a.peaks.is_empty()) {
                    // Draw exactly the part of the file this clip plays, column by column, with
                    // gain, fades, reverse and polarity applied, and only where it is on screen.
                    let mid_y = body_rect.center().y;
                    let half_h = body_rect.height() * 0.45;
                    let total = asset.samples.len().max(1) as f64;
                    let buckets = asset.peaks.len();
                    let per_bucket = total / buckets as f64;
                    let spt = crate::state::source_samples_per_tick(project, asset.sample_rate);
                    let len_ticks = f64::from(clip.length_ticks.max(1));
                    let region_start = *offset_samples as f64;
                    let region_len = len_ticks * spt;
                    let width = body_rect.width().max(1.0);
                    let visible = ui.clip_rect().intersect(body_rect);
                    let x_from = (visible.left() - body_rect.left()).max(0.0).floor() as i32;
                    let x_to = (visible.right() - body_rect.left()).min(width).ceil() as i32;
                    let polarity = if *inverted { -1.0 } else { 1.0 };
                    let stroke = Stroke::new(1.0_f32, with_alpha(base_color, 210));
                    for col in x_from..x_to {
                        let t0 = f64::from(col) / f64::from(width);
                        let t1 = f64::from(col + 1) / f64::from(width);
                        let (a, b) = if *reversed { (1.0 - t1, 1.0 - t0) } else { (t0, t1) };
                        let s0 = region_start + a * region_len;
                        let s1 = region_start + b * region_len;
                        if s0 >= total {
                            continue;
                        }
                        let b0 = ((s0 / per_bucket) as usize).min(buckets - 1);
                        let b1 = ((s1 / per_bucket).ceil() as usize).clamp(b0 + 1, buckets);
                        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                        for &(mn, mx) in &asset.peaks[b0..b1] {
                            lo = lo.min(mn);
                            hi = hi.max(mx);
                        }
                        let local = t0 * len_ticks;
                        let mut env = *gain;
                        if *fade_in_ticks > 0 && local < f64::from(*fade_in_ticks) {
                            env *= (local / f64::from(*fade_in_ticks)) as f32;
                        }
                        let to_end = len_ticks - local;
                        if *fade_out_ticks > 0 && to_end < f64::from(*fade_out_ticks) {
                            env *= (to_end / f64::from(*fade_out_ticks)) as f32;
                        }
                        let (lo, hi) = if polarity < 0.0 { (-hi, -lo) } else { (lo, hi) };
                        let x = body_rect.left() + col as f32 + 0.5;
                        let y0 = mid_y - (hi * env).clamp(-1.0, 1.0) * half_h;
                        let y1 = mid_y - (lo * env).clamp(-1.0, 1.0) * half_h;
                        p.line_segment([Pos2::new(x, y0), Pos2::new(x, y1.max(y0 + 1.0))], stroke);
                    }
                    // Fade ramps as thin guides.
                    let px_per_tick = width / len_ticks as f32;
                    let guide = Stroke::new(1.0_f32, with_alpha(theme.text_primary, 140));
                    if *fade_in_ticks > 0 {
                        let fx = body_rect.left() + *fade_in_ticks as f32 * px_per_tick;
                        p.line_segment([body_rect.left_bottom(), Pos2::new(fx, body_rect.top())], guide);
                    }
                    if *fade_out_ticks > 0 {
                        let fx = body_rect.right() - *fade_out_ticks as f32 * px_per_tick;
                        p.line_segment([Pos2::new(fx, body_rect.top()), body_rect.right_bottom()], guide);
                    }
                } else {
                    p.line_segment(
                        [
                            Pos2::new(body_rect.left(), body_rect.center().y),
                            Pos2::new(body_rect.right(), body_rect.center().y),
                        ],
                        Stroke::new(1.0_f32, with_alpha(base_color, 130)),
                    );
                }
            }
            ClipKind::Automation { points, .. } => {
                let len_f = clip.length_ticks.max(1) as f32;
                let mut sorted = points.clone();
                sorted.sort_by_key(|pt| pt.tick);
                let mut poly = Vec::with_capacity(sorted.len() + 2);
                for pt in &sorted {
                    let x = body_rect.left()
                        + (pt.tick as f32 / len_f).clamp(0.0, 1.0) * body_rect.width();
                    let y = body_rect.bottom() - pt.value.clamp(0.0, 1.0) * body_rect.height();
                    poly.push(Pos2::new(x, y));
                }
                if poly.len() >= 2 {
                    p.add(egui::Shape::line(poly.clone(), Stroke::new(1.8_f32, base_color)));
                }
                for center in poly {
                    p.circle_filled(center, 3.5, theme.text_primary);
                    p.circle_stroke(center, 3.5, Stroke::new(1.2_f32, base_color));
                }
            }
        }
    }

    p.rect_stroke(
        rect,
        4.0,
        Stroke::new(
            if selected { 1.8_f32 } else { 1.0_f32 },
            if selected {
                theme.text_primary
            } else {
                with_alpha(base_color, 220)
            },
        ),
        egui::StrokeKind::Inside,
    );
}

fn clip_screen_rect(
    clip: &PlaylistClip,
    lanes_rect: Rect,
    px_per_tick: f32,
    track_h: f32,
) -> Rect {
    let x0 = lanes_rect.left() + clip.start_tick as f32 * px_per_tick;
    let w = (clip.length_ticks as f32 * px_per_tick).max(12.0);
    let y0 = lanes_rect.top() + clip.track_index as f32 * track_h + 2.0;
    Rect::from_min_size(Pos2::new(x0, y0), Vec2::new(w, (track_h - 4.0).max(16.0)))
}

fn find_clip_at(
    project: &Project,
    lanes_rect: Rect,
    pos: Pos2,
    px_per_tick: f32,
    track_h: f32,
) -> Option<usize> {
    project.clips.iter().rposition(|c| {
        clip_screen_rect(c, lanes_rect, px_per_tick, track_h).contains(pos)
    })
}

fn find_auto_point_near(
    clip: &PlaylistClip,
    clip_rect: Rect,
    pos: Pos2,
    _px_per_tick: f32,
) -> Option<usize> {
    let ClipKind::Automation { points, .. } = &clip.kind else {
        return None;
    };
    let header_h = 16.0_f32.min(clip_rect.height());
    let body_rect = Rect::from_min_max(
        Pos2::new(clip_rect.left() + 2.0, clip_rect.top() + header_h + 2.0),
        Pos2::new(clip_rect.right() - 2.0, clip_rect.bottom() - 2.0),
    );
    let len_f = clip.length_ticks.max(1) as f32;
    points.iter().position(|pt| {
        let px = body_rect.left() + (pt.tick as f32 / len_f).clamp(0.0, 1.0) * body_rect.width();
        let py = body_rect.bottom() - pt.value.clamp(0.0, 1.0) * body_rect.height();
        pos.distance(Pos2::new(px, py)) <= 8.0
    })
}


fn draw_playhead_cursor(
    painter: &egui::Painter,
    full_rect: Rect,
    ruler_rect: Rect,
    playhead_ticks: f64,
    px_per_tick: f32,
    playing: bool,
    theme: &StudioTheme,
) {
    let x = full_rect.left() + (playhead_ticks.max(0.0) as f32) * px_per_tick;
    if x < full_rect.left() || x > full_rect.right() {
        return;
    }
    let col = if playing {
        theme.accent_secondary
    } else {
        theme.accent_primary
    };
    painter.line_segment(
        [Pos2::new(x, ruler_rect.top()), Pos2::new(x, full_rect.bottom())],
        Stroke::new(1.5_f32, col),
    );
    let tri = vec![
        Pos2::new(x - 5.0, ruler_rect.top()),
        Pos2::new(x + 5.0, ruler_rect.top()),
        Pos2::new(x, ruler_rect.top() + 8.0),
    ];
    painter.add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
}

fn insert_audio_clip_from_path(
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    path: &Path,
) {
    match state.load_wav_file(path) {
        Ok(key) => {
            if let Some(asset) = state.loaded_samples.get(&key).cloned() {
                let beats = (asset.duration_secs * (project.bpm / 60.0)).max(1.0);
                let len_ticks = (beats * f32::from(project.ppq.max(1))).round() as u32;
                let start = project
                    .snap
                    .snap_tick(state.meters.playhead_ticks.max(0.0) as u32, project.ppq);
                let track_idx = state
                    .selected_track_idx
                    .min(project.tracks.len().saturating_sub(1));
                state.add_playlist_clip(
                    project,
                    undo,
                    track_idx,
                    start,
                    len_ticks,
                    ClipKind::audio(asset.path.clone()),
                );
                state.status_message = format!("Added audio clip '{}'", asset.name);
            }
        }
        Err(err) => state.status_message = err,
    }
}
