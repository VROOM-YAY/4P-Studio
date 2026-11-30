//! Zone 2 — Collapsible Left Asset & Plugin Drawer (250px).

use crate::state::{BrowserCategory, StudioState, StudioTab, UiAudioAction};
use crate::theme::{with_alpha, StudioTheme, CONTROL_H_SM};
use crate::widgets::{icon_button, icon_button_flat, Icon};
use crate::project_io::{import_theme_dialog, request_action};
use crate::state::PendingAction;
use daw_core::{
    factory_presets, import_fst_bytes, ClipKind, PresetCategory, PresetPayload, Project, UndoStack,
    MAX_INSERT_BUSES,
};
use eframe::egui::{self, RichText, Stroke, Vec2};
use std::path::Path;
use std::sync::Arc;

const BROWSER_MIN_W: f32 = 208.0;
const BROWSER_MAX_W: f32 = 340.0;
const BROWSER_DEFAULT_W: f32 = 248.0;

pub fn show_browser_drawer(
    ctx: &egui::Context,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tab: &mut StudioTab,
) {
    let theme = state.theme.clone();
    // Fixed width snapped to whole physical pixels: a fractional edge (e.g. 250 pt at 125%
    // = 312.5 px) would put every panel to its right on half pixels and nudge them about.
    let ppp = ctx.pixels_per_point();
    let width = (state.browser_width.clamp(BROWSER_MIN_W, BROWSER_MAX_W) * ppp).round() / ppp;
    let panel = egui::SidePanel::left("asset_browser")
        .resizable(false)
        .exact_width(width)
        .frame(
            egui::Frame::new()
                .fill(theme.bg_panel)
                .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                .inner_margin(egui::Margin::same(8)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Library").font(crate::theme::bold(14.0)).color(theme.text_primary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} instruments", project.channels.len()))
                            .size(12.0)
                            .color(theme.text_muted),
                    );
                });
            });

            ui.add_space(4.0);
            // Search input + clear button
            ui.horizontal(|ui| {
                let search_w = if state.browser_search.is_empty() {
                    ui.available_width()
                } else {
                    ui.available_width() - CONTROL_H_SM - 6.0
                };
                let search_edit = egui::TextEdit::singleline(&mut state.browser_search)
                    .hint_text("Search instruments, FX, WAV...")
                    .margin(egui::Margin::symmetric(8, 5))
                    .desired_width(search_w);
                ui.add(search_edit);
                if !state.browser_search.is_empty() && icon_button_flat(ui, Icon::Close, CONTROL_H_SM, &theme).on_hover_text("Clear search").clicked() {
                    state.browser_search.clear();
                }
            });

            ui.add_space(6.0);
            // Category pills
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                for (cat, label) in [
                    (BrowserCategory::Instruments, "Instruments"),
                    (BrowserCategory::AudioFx, "Effects"),
                    (BrowserCategory::Presets, "Presets"),
                    (BrowserCategory::Samples, "Samples"),
                    (BrowserCategory::FlData, "Import"),
                ] {
                    let selected = state.browser_category == cat;
                    if ui
                        .selectable_label(
                            selected,
                            RichText::new(label).size(12.0).color(if selected {
                                theme.text_primary
                            } else {
                                theme.text_muted
                            }),
                        )
                        .clicked()
                    {
                        state.browser_category = cat;
                    }
                }
            });

            ui.separator();

            let query = state.browser_search.trim().to_ascii_lowercase();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match state.browser_category {
                BrowserCategory::Instruments => {
                    show_instruments_tab(ui, project, undo, state, active_tab, &query, &theme);
                }
                BrowserCategory::AudioFx => {
                    show_fx_tab(ui, project, undo, state, active_tab, &query, &theme);
                }
                BrowserCategory::Presets => {
                    show_presets_tab(ui, project, undo, state, active_tab, &query, &theme);
                }
                BrowserCategory::Samples => {
                    show_samples_tab(ui, project, undo, state, &query, &theme);
                }
                BrowserCategory::FlData => {
                    show_fl_data_tab(ui, project, undo, state, &query, &theme);
                }
            });
        });

    // Own resize grip on the right edge (the panel itself has a fixed, pixel-snapped width).
    let r = panel.response.rect;
    let grip = egui::Rect::from_min_max(egui::pos2(r.right() - 3.0, r.top()), egui::pos2(r.right() + 3.0, r.bottom()));
    let grip_resp = egui::Area::new(egui::Id::new("browser_resize_grip"))
        .order(egui::Order::Foreground)
        .fixed_pos(grip.min)
        .show(ctx, |ui| ui.allocate_exact_size(grip.size(), egui::Sense::click_and_drag()).1)
        .inner;
    if grip_resp.hovered() || grip_resp.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("browser_grip_line")))
            .rect_filled(
                egui::Rect::from_min_max(egui::pos2(r.right() - 1.0, r.top()), egui::pos2(r.right() + 1.0, r.bottom())),
                0.0,
                theme.accent_primary,
            );
    }
    if grip_resp.dragged() {
        state.browser_width = (state.browser_width + grip_resp.drag_delta().x).clamp(BROWSER_MIN_W, BROWSER_MAX_W);
    }
    if grip_resp.double_clicked() {
        state.browser_width = BROWSER_DEFAULT_W;
    }
}

fn show_instruments_tab(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tab: &mut StudioTab,
    query: &str,
    theme: &StudioTheme,
) {
    let entries = [
        ("Tri Osc", "3-oscillator subtractive synth + SVF + DAHDSR"),
        ("FM Synth", "2-operator FM synth with decay mod envelope"),
        ("16-Pad Drum Kit", "16-pad synthesized + WAV drum rack"),
        ("Sampler", "Polyphonic WAV sampler with trim, loop & filter"),
    ];

    for (name, desc) in entries {
        if !query.is_empty()
            && !name.to_ascii_lowercase().contains(query)
            && !desc.to_ascii_lowercase().contains(query)
        {
            continue;
        }
        browser_card(ui, theme, |ui| {
            ui.strong(name);
            ui.label(RichText::new(desc).size(12.0).color(theme.text_muted));
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("+ Add Track")
                        .on_hover_text("Create a new Instrument Track + Channel + linked Mixer Bus")
                        .clicked()
                    {
                        let inst = StudioState::default_instrument_for(name);
                        state.add_instrument_track(project, undo, name, inst);
                        *active_tab = StudioTab::InstrumentAndFxRack;
                    }
                    if ui
                        .button("Replace")
                        .on_hover_text("Replace currently selected channel's instrument")
                        .clicked()
                    {
                        let before = project.clone();
                        if let Some(ch) = state.selected_channel_mut(project) {
                            ch.instrument = StudioState::default_instrument_for(name);
                            state.status_message = format!("Switched '{}' to {name}", ch.name);
                        }
                        state.commit_if_changed(undo, &before, project);
                        *active_tab = StudioTab::InstrumentAndFxRack;
                    }
                });
            });
        });
    }
}

fn show_fx_tab(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tab: &mut StudioTab,
    query: &str,
    theme: &StudioTheme,
) {
    // Target bus selector
    ui.horizontal(|ui| {
        ui.label(RichText::new("Target Bus:").size(12.0).color(theme.text_muted));
        let cur_bus_name = project
            .mixer_buses
            .get(state.selected_bus_idx)
            .map(|b| format!("{}: {}", state.selected_bus_idx, b.name))
            .unwrap_or_else(|| "0: Master".to_string());
        egui::ComboBox::from_id_salt("browser_fx_bus")
            .width(135.0)
            .selected_text(cur_bus_name)
            .show_ui(ui, |ui| {
                for (idx, bus) in project
                    .mixer_buses
                    .iter()
                    .enumerate()
                    .take(MAX_INSERT_BUSES + 1)
                {
                    let bname = &bus.name;
                    ui.selectable_value(&mut state.selected_bus_idx, idx, format!("{idx}: {bname}"));
                }
            });
    });
    ui.add_space(4.0);

    let fxs = [
        ("Parametric EQ", "5-band RBJ parametric EQ with live response curve"),
        ("Compressor / Limiter", "Soft-knee compressor + soft clip + brickwall ceiling"),
        ("Stereo Delay", "Tempo-synced stereo/ping-pong delay with LP & drive"),
        ("Algorithmic Reverb", "Stereo comb/allpass hall reverb with pre-delay"),
        ("Soft Saturator", "Harmonic soft-clip/tanh overdrive + tilt tone"),
        ("Bitcrusher", "Bit depth + sample rate reducer for lo-fi grit (LMMS Bitcrush)"),
        ("Flanger", "LFO-swept short delay with feedback, stereo sweep (LMMS Flanger)"),
        ("Stereo Enhancer", "Haas-delay widener for mono or narrow sources (LMMS Stereo Enhancer)"),
        ("Bass Booster", "Saturated low-end boost with frequency and drive (LMMS Bass Booster)"),
    ];

    for (name, desc) in fxs {
        if !query.is_empty()
            && !name.to_ascii_lowercase().contains(query)
            && !desc.to_ascii_lowercase().contains(query)
        {
            continue;
        }
        browser_card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                ui.strong(name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("+ Insert").clicked() {
                        let fx = StudioState::default_fx_for(name);
                        state.insert_fx_on_bus(project, undo, state.selected_bus_idx, fx);
                        *active_tab = StudioTab::InstrumentAndFxRack;
                    }
                });
            });
            ui.label(RichText::new(desc).size(12.0).color(theme.text_muted));
        });
    }
}

fn show_presets_tab(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tab: &mut StudioTab,
    query: &str,
    theme: &StudioTheme,
) {
    for preset in factory_presets() {
        let matches = query.is_empty()
            || preset.name.to_ascii_lowercase().contains(query)
            || preset
                .tags
                .iter()
                .any(|t| t.to_ascii_lowercase().contains(query));
        if !matches {
            continue;
        }
        browser_card(ui, theme, |ui| {
            let badge = match preset.category {
                PresetCategory::Instrument => ("INST", theme.accent_secondary),
                PresetCategory::DrumKit => ("DRUM", theme.accent_primary),
                PresetCategory::Effect => ("FX", crate::theme::color32_from_core(daw_core::CHANNEL_PALETTE[2])),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(badge.0).size(11.0).strong().color(badge.1));
                ui.add(egui::Label::new(RichText::new(&preset.name).strong().size(12.5)).truncate());
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(preset.tags.join(" · "))
                        .size(11.5)
                        .color(theme.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &preset.payload {
                        PresetPayload::Instrument(inst) => {
                            if ui.button("+ Add").clicked() {
                                state.add_instrument_track(
                                    project,
                                    undo,
                                    preset.name.clone(),
                                    inst.clone(),
                                );
                                *active_tab = StudioTab::InstrumentAndFxRack;
                            }
                            if ui.button("Load").clicked() {
                                let before = project.clone();
                                if let Some(ch) = state.selected_channel_mut(project) {
                                    ch.instrument = inst.clone();
                                    state.status_message =
                                        format!("Loaded preset '{}' onto '{}'", preset.name, ch.name);
                                }
                                state.commit_if_changed(undo, &before, project);
                                *active_tab = StudioTab::InstrumentAndFxRack;
                            }
                        }
                        PresetPayload::Effect(fx) => {
                            if ui.button("+ Bus FX").clicked() {
                                state.insert_fx_on_bus(
                                    project,
                                    undo,
                                    state.selected_bus_idx,
                                    fx.clone(),
                                );
                                *active_tab = StudioTab::InstrumentAndFxRack;
                            }
                        }
                    }
                });
            });
        });
    }
}

fn show_samples_tab(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    query: &str,
    theme: &StudioTheme,
) {
    ui.horizontal(|ui| {
        if ui.button("Load WAV...").clicked() {
            if let Some(files) = rfd::FileDialog::new()
                .add_filter("WAV Audio", &["wav"])
                .pick_files()
            {
                let mut count = 0usize;
                for path in files {
                    if state.load_wav_file(&path).is_ok() {
                        count += 1;
                    }
                }
                if count > 0 {
                    state.status_message = format!("Loaded {count} WAV file(s)");
                }
            }
        }
        if ui.button("Scan Folder...").clicked() {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Ok(entries) = std::fs::read_dir(&folder) {
                    let mut count = 0usize;
                    for entry in entries.flatten().take(48) {
                        let p = entry.path();
                        if p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
                            && state.load_wav_file(&p).is_ok()
                        {
                            count += 1;
                        }
                    }
                    state.status_message = format!("Loaded {count} WAV(s) from folder");
                }
            }
        }
    });
    ui.add_space(4.0);

    if state.sample_list_order.is_empty() {
        ui.label(
            RichText::new("No WAV samples loaded yet.\nClick 'Load WAV...' to audition and drag into Sampler, Drum Pads, or Playlist.")
                .size(12.0)
                .color(theme.text_muted),
        );
        return;
    }

    let keys = state.sample_list_order.clone();
    for key in keys {
        let Some(asset) = state.loaded_samples.get(&key).cloned() else {
            continue;
        };
        if !query.is_empty() && !asset.name.to_ascii_lowercase().contains(query) {
            continue;
        }
        browser_card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                if icon_button(ui, Icon::Play, egui::Vec2::splat(CONTROL_H_SM), true, theme)
                    .on_hover_text("Audition WAV sample")
                    .clicked()
                {
                    state.push_action(UiAudioAction::PreviewSample {
                        sample_rate: asset.sample_rate,
                        samples: Arc::clone(&asset.samples),
                    });
                    state.status_message = format!("Auditioning '{}'", asset.name);
                }
                ui.add(egui::Label::new(RichText::new(&asset.name).strong().size(12.5)).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{:.2}s", asset.duration_secs))
                            .size(11.5)
                            .color(theme.text_muted),
                    );
                });
            });
            ui.horizontal(|ui| {
                if ui.button("To Sampler").clicked() {
                    state.assign_wav_to_selected_sampler(project, undo, &key);
                }
                if ui.button("To Pad").clicked() {
                    state.assign_wav_to_selected_drum_pad(project, undo, &key);
                }
                if ui.button("To Clip").clicked() {
                    let beats = (asset.duration_secs * (project.bpm / 60.0)).max(1.0);
                    let len_ticks = (beats * f32::from(project.ppq.max(1))).round() as u32;
                    let start = project.snap.snap_tick(
                        state.meters.playhead_ticks.max(0.0) as u32,
                        project.ppq,
                    );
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
                    state.status_message = format!("Placed audio clip '{}'", asset.name);
                }
            });
        });
    }
}

fn show_fl_data_tab(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    query: &str,
    theme: &StudioTheme,
) {
    ui.horizontal_wrapped(|ui| {
        if ui.button("Import .flp / .fsc...").clicked() {
            request_action(PendingAction::ImportFl, project, undo, state);
        }
        if ui.button("Import .flstheme...").clicked() {
            import_theme_dialog(state);
        }
        if ui.button("Inspect .fst...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Preset", &["fst"])
                .pick_file()
            {
                match std::fs::read(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|b| import_fst_bytes(&b).map_err(|e| e.to_string()))
                {
                    Ok(info) => {
                        state.status_message = format!(
                            ".fst: plug={} chan={} state={}B",
                            info.plugin_name.as_deref().unwrap_or("-"),
                            info.channel_name.as_deref().unwrap_or("-"),
                            info.plugin_state_len
                        );
                    }
                    Err(e) => state.status_message = format!("FST error: {e}"),
                }
            }
        }
    });

    ui.add_space(4.0);
    if ui
        .button("Scan Installed Themes & Scores")
        .on_hover_text("Lists themes & scores from C:\\Program Files\\Image-Line\\FL Studio 2026 without modifying anything")
        .clicked()
    {
        state.scan_fl_studio_library_readonly();
    }

    if !state.discovered_fl_themes.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Themes").strong().size(12.0).color(theme.accent_secondary));
        let paths = state.discovered_fl_themes.clone();
        for p in paths {
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Theme");
            if !query.is_empty() && !name.to_ascii_lowercase().contains(query) {
                continue;
            }
            if ui.selectable_label(state.theme.name == name, name).clicked() {
                if let Err(err) = state.import_fl_theme_file(&p) {
                    state.status_message = err;
                }
            }
        }
    }

    if !state.discovered_fl_scores.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Scores (.fsc -> Active Channel)").strong().size(12.0).color(theme.accent_primary));
        let paths = state.discovered_fl_scores.clone();
        for p in paths {
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Score");
            if !query.is_empty() && !name.to_ascii_lowercase().contains(query) {
                continue;
            }
            if ui.button(format!("Load {name}")).clicked() {
                if let Err(err) = state.import_fl_file(Path::new(&p), project, undo) {
                    state.status_message = err;
                }
            }
        }
    }
}

fn browser_card(ui: &mut egui::Ui, theme: &StudioTheme, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(with_alpha(theme.bg_surface, 220))
        .stroke(Stroke::new(1.0_f32, theme.border_subtle))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(7))
        .show(ui, content);
    ui.add_space(4.0);
}
