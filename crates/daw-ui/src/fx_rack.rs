//! Zone 4 Tab 4 — BandLab-style Horizontal Instrument & FX Chain Rack
//! (`Source Generator` -> `Mixer Bus FX Slots` with live EQ curve & GR meter).

use crate::state::{StudioState, UiAudioAction};
use crate::theme::{color32_from_core, format_db, format_hz, format_ms, format_percent, tint, with_alpha, StudioTheme, CONTROL_H_SM};
use crate::widgets::{check_box, icon_button_flat, labeled_knob, rotary_knob, toggle_badge, Icon};
use daw_core::{
    fl_note_name, DahdsrConfig, DrumKitConfig, DrumVoiceKind, EqBandType, FilterType,
    FmSynthConfig, FxConfig, InstrumentConfig, ParametricEqConfig, Project, SamplerConfig,
    ThreeXOscConfig, UndoStack, Waveform,
};
use daw_dsp::{EqBand, EqBandKind, ParametricEq};
use eframe::egui::{self, Color32, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::sync::Arc;

pub fn show_instrument_and_fx_rack(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
) {
    let theme = state.theme.clone();
    let ch_id = state.selected_channel_id;
    let Some(ch_idx) = project.channels.iter().position(|c| c.id == ch_id) else {
        ui.label("No channel selected.");
        return;
    };

    let ch_name = project.channels[ch_idx].name.clone();
    let ch_color = color32_from_core(project.channels[ch_idx].color);
    let ch_bus = project.channels[ch_idx].mixer_bus;
    let active_bus_idx = state.selected_bus_idx.min(project.mixer_buses.len().saturating_sub(1));
    let bus_name = project.mixer_buses[active_bus_idx].name.clone();
    let fx_count = project.mixer_buses[active_bus_idx].fx_chain.len();

    // Signal flow header breadcrumb
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 28.0;
        ui.label(RichText::new("SIGNAL FLOW").strong().size(12.5).color(theme.text_muted));
        ui.label(RichText::new(format!("[{ch_name}]")).strong().color(ch_color));
        ui.label(RichText::new("→").color(theme.text_muted));
        if ui
            .button(format!("Bus {active_bus_idx}: {bus_name}"))
            .on_hover_text("Click to sync to selected channel's bus")
            .clicked()
        {
            state.selected_bus_idx = ch_bus;
        }
        ui.label(RichText::new(format!("→  {fx_count} FX")).color(theme.text_muted));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("+ Add FX", |ui| {
                for fx_name in daw_core::FxConfig::ALL_NAMES {
                    if ui.button(fx_name).clicked() {
                        ui.close_menu();
                        let fx = StudioState::default_fx_for(fx_name);
                        state.insert_fx_on_bus(project, undo, active_bus_idx, fx);
                    }
                }
            });
        });
    });

    ui.separator();

    egui::ScrollArea::both()
        .id_salt("fx_rack_h_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                // Card 1: Channel Source Instrument
                draw_source_instrument_card(ui, project, undo, state, ch_idx, &theme);

                // Cards 2..N: Connected Mixer Bus FX Chain
                let slot_count = project.mixer_buses[active_bus_idx].fx_chain.len();
                let mut pending_move: Option<(usize, isize)> = None;
                let mut pending_delete: Option<usize> = None;

                for slot_idx in 0..slot_count {
                    let action = draw_fx_slot_card(
                        ui,
                        project,
                        state,
                        active_bus_idx,
                        slot_idx,
                        slot_count,
                        &theme,
                    );
                    match action {
                        SlotCardAction::Move(delta) => pending_move = Some((slot_idx, delta)),
                        SlotCardAction::Delete => pending_delete = Some(slot_idx),
                        SlotCardAction::None => {}
                    }
                }

                if let Some((idx, delta)) = pending_move {
                    let target = (idx as isize + delta) as usize;
                    if target < project.mixer_buses[active_bus_idx].fx_chain.len() {
                        let before = project.clone();
                        project.mixer_buses[active_bus_idx]
                            .fx_chain
                            .swap(idx, target);
                        state.commit_if_changed(undo, &before, project);
                    }
                }
                if let Some(idx) = pending_delete {
                    let before = project.clone();
                    project.mixer_buses[active_bus_idx].fx_chain.remove(idx);
                    state.commit_if_changed(undo, &before, project);
                }

                // Trailing "+ Add FX" quick card
                egui::Frame::new()
                    .fill(with_alpha(theme.bg_surface, 120))
                    .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                      card_column(ui, 172.0, |ui| {
                        ui.label(RichText::new("+ INSERT FX").strong().size(12.5).color(theme.text_muted));
                        ui.add_space(6.0);
                        for fx_name in daw_core::FxConfig::ALL_NAMES {
                            if ui
                                .add_sized(Vec2::new(160.0, 26.0), egui::Button::new(fx_name))
                                .clicked()
                            {
                                let fx = StudioState::default_fx_for(fx_name);
                                state.insert_fx_on_bus(project, undo, active_bus_idx, fx);
                            }
                        }
                      });
                    });
            });
        });
}

fn draw_source_instrument_card(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    ch_idx: usize,
    theme: &StudioTheme,
) {
    let ch_id = project.channels[ch_idx].id;
    let ch_name = project.channels[ch_idx].name.clone();
    let ch_color = color32_from_core(project.channels[ch_idx].color);
    let kind_name = project.channels[ch_idx].instrument.kind_name();
    let card_w = match &project.channels[ch_idx].instrument {
        InstrumentConfig::ThreeXOsc(_) => 420.0,
        InstrumentConfig::FmSynth(_) => 360.0,
        InstrumentConfig::DrumKit(_) => 430.0,
        InstrumentConfig::Sampler(_) => 360.0,
    };

    egui::Frame::new()
        .fill(theme.bg_surface)
        .stroke(Stroke::new(1.4_f32, with_alpha(ch_color, 190)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
          card_column(ui, card_w, |ui| {
            // Header bar with generator type switcher
            ui.horizontal(|ui| {
                ui.label(RichText::new("SOURCE").size(11.5).strong().color(ch_color));
                ui.strong(&ch_name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::ComboBox::from_id_salt(("inst_kind", ch_id))
                        .width(120.0)
                        .selected_text(kind_name)
                        .show_ui(ui, |ui| {
                            for k in ["Tri Osc", "FM Synth", "16-Pad Drum Kit", "Sampler"] {
                                if ui.selectable_label(kind_name == k, k).clicked() && kind_name != k {
                                    let before = project.clone();
                                    project.channels[ch_idx].instrument =
                                        StudioState::default_instrument_for(k);
                                    state.commit_if_changed(undo, &before, project);
                                }
                            }
                        });
                    match project.channels[ch_idx].instrument {
                        InstrumentConfig::ThreeXOsc(_) | InstrumentConfig::FmSynth(_) => {
                            if ui
                                .button("Surprise me")
                                .on_hover_text("Roll a random sound (undo brings the old one back)")
                                .clicked()
                            {
                                let before = project.clone();
                                let mut dice = Dice::new(state.now + f64::from(ch_id));
                                let inst = &mut project.channels[ch_idx].instrument;
                                match inst {
                                    InstrumentConfig::ThreeXOsc(cfg) => *cfg = random_three_x(&mut dice),
                                    InstrumentConfig::FmSynth(cfg) => *cfg = random_fm(&mut dice),
                                    _ => {}
                                }
                                state.commit_if_changed(undo, &before, project);
                                state.audition_note(ch_id, 60, 104, project.channels[ch_idx].pan);
                                state.toast("New random sound. Ctrl+Z to go back");
                            }
                        }
                        InstrumentConfig::DrumKit(_) => {
                            ui.menu_button("Kit style", |ui| {
                                ui.set_min_width(170.0);
                                for style in KitStyle::ALL {
                                    if ui.button(style.name()).on_hover_text(style.hint()).clicked() {
                                        ui.close_menu();
                                        let before = project.clone();
                                        if let InstrumentConfig::DrumKit(cfg) = &mut project.channels[ch_idx].instrument {
                                            apply_kit_style(cfg, style);
                                        }
                                        state.commit_if_changed(undo, &before, project);
                                        state.audition_note(ch_id, 36, 110, 0.0);
                                        state.toast(format!("Kit style: {}", style.name()));
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Re-tune every pad at once: Classic, 808 Boom, Tight, Lo-fi");
                        }
                        InstrumentConfig::Sampler(_) => {}
                    }
                });
            });

            ui.separator();

            // Work on cloned/extracted instrument then assign back cleanly to allow state helper calls
            let mut inst = project.channels[ch_idx].instrument.clone();
            match &mut inst {
                InstrumentConfig::ThreeXOsc(cfg) => {
                    draw_three_x_osc_ui(ui, cfg, ch_id, ch_color, state, theme);
                }
                InstrumentConfig::FmSynth(cfg) => {
                    draw_fm_synth_ui(ui, cfg, ch_id, ch_color, state, theme);
                }
                InstrumentConfig::DrumKit(cfg) => {
                    draw_drum_kit_ui(ui, cfg, ch_id, ch_color, state, theme);
                }
                InstrumentConfig::Sampler(cfg) => {
                    draw_sampler_ui(ui, cfg, ch_id, ch_color, state, theme);
                }
            }
            if project.channels[ch_idx].instrument != inst {
                project.channels[ch_idx].instrument = inst;
                state.mark_mutated();
            }
          });
        });
}

/// Lays a card's content out top-to-bottom at a fixed minimum size. Cards live inside a
/// horizontal strip, so without this their rows would be placed side by side.
fn card_column(ui: &mut egui::Ui, width: f32, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, CARD_MIN_HEIGHT),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_min_size(Vec2::new(width, CARD_MIN_HEIGHT));
            add_contents(ui);
        },
    );
}

const CARD_MIN_HEIGHT: f32 = 210.0;

fn draw_three_x_osc_ui(
    ui: &mut egui::Ui,
    cfg: &mut ThreeXOscConfig,
    ch_id: u32,
    accent: Color32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(420.0);
    ui.horizontal_top(|ui| {
        // Left: 3 Oscillators + Mix
        ui.vertical(|ui| {
            for (idx, osc) in cfg.oscs.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Osc {}", idx + 1)).size(12.0).strong());
                    egui::ComboBox::from_id_salt(("3x_wave", ch_id, idx))
                        .width(78.0)
                        .selected_text(waveform_label(osc.waveform))
                        .show_ui(ui, |ui| {
                            for wf in [
                                Waveform::Sine,
                                Waveform::Triangle,
                                Waveform::Saw,
                                Waveform::Square,
                                Waveform::AnalogSaw,
                                Waveform::Noise,
                            ] {
                                ui.selectable_value(&mut osc.waveform, wf, waveform_label(wf));
                            }
                        });

                    let mut coarse = f32::from(osc.coarse_semitones);
                    if ui
                        .add(
                            egui::DragValue::new(&mut coarse)
                                .range(-24.0..=24.0)
                                .prefix("C ")
                                .suffix("st"),
                        )
                        .changed()
                    {
                        osc.coarse_semitones = coarse.round() as i8;
                    }
                    let mut fine = f32::from(osc.fine_cents);
                    if ui
                        .add(
                            egui::DragValue::new(&mut fine)
                                .range(-50.0..=50.0)
                                .prefix("F ")
                                .suffix("c"),
                        )
                        .changed()
                    {
                        osc.fine_cents = fine.round() as i8;
                    }
                    rotary_knob(
                        ui,
                        ("3x_det", ch_id, idx),
                        &mut osc.stereo_detune,
                        0.0..=1.0,
                        0.1,
                        20.0,
                        accent,
                        "Stereo Detune",
                        false,
                        false,
                        format_percent,
                        &mut state.hover_hint,
                        theme,
                    );
                });
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                labeled_knob(
                    ui,
                    ("3x_mix2", ch_id),
                    &mut cfg.osc2_mix,
                    0.0..=1.0,
                    0.5,
                    26.0,
                    accent,
                    "Osc2 Mix",
                    false,
                    false,
                    format_percent,
                    &mut state.hover_hint,
                    theme,
                );
                labeled_knob(
                    ui,
                    ("3x_mix3", ch_id),
                    &mut cfg.osc3_mix,
                    0.0..=1.0,
                    0.35,
                    26.0,
                    accent,
                    "Osc3 Mix",
                    false,
                    false,
                    format_percent,
                    &mut state.hover_hint,
                    theme,
                );
                check_box(ui, &mut cfg.am_osc3, "AM Osc3", theme);
            });
        });

        ui.separator();

        // Right: Filter + DAHDSR
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt(("3x_flt", ch_id))
                    .width(74.0)
                    .selected_text(filter_label(cfg.filter_type))
                    .show_ui(ui, |ui| {
                        for ft in [FilterType::LowPass, FilterType::HighPass, FilterType::BandPass] {
                            ui.selectable_value(&mut cfg.filter_type, ft, filter_label(ft));
                        }
                    });
                labeled_knob(
                    ui,
                    ("3x_cut", ch_id),
                    &mut cfg.cutoff_hz,
                    30.0..=20_000.0,
                    6_500.0,
                    28.0,
                    theme.accent_secondary,
                    "Cutoff",
                    false,
                    true,
                    format_hz,
                    &mut state.hover_hint,
                    theme,
                );
                labeled_knob(
                    ui,
                    ("3x_res", ch_id),
                    &mut cfg.resonance,
                    0.0..=0.95,
                    0.2,
                    28.0,
                    theme.accent_secondary,
                    "Res",
                    false,
                    false,
                    format_percent,
                    &mut state.hover_hint,
                    theme,
                );
            });
            draw_dahdsr_section(ui, &mut cfg.dahdsr, ("3x_env", ch_id), accent, state, theme);
        });
    });
}

fn draw_fm_synth_ui(
    ui: &mut egui::Ui,
    cfg: &mut FmSynthConfig,
    ch_id: u32,
    accent: Color32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(360.0);
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("fm_car", ch_id),
            &mut cfg.carrier_ratio,
            0.5..=8.0,
            1.0,
            28.0,
            accent,
            "Carrier",
            false,
            false,
            |v| format!("{v:.2}x"),
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("fm_mod", ch_id),
            &mut cfg.mod_ratio,
            0.5..=16.0,
            2.0,
            28.0,
            accent,
            "Mod Ratio",
            false,
            false,
            |v| format!("{v:.2}x"),
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("fm_idx", ch_id),
            &mut cfg.mod_index,
            0.0..=12.0,
            2.5,
            28.0,
            theme.accent_primary,
            "Index",
            false,
            false,
            |v| format!("{v:.2}"),
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("fm_fb", ch_id),
            &mut cfg.feedback,
            0.0..=1.0,
            0.12,
            28.0,
            theme.accent_primary,
            "Feedback",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("fm_mdec", ch_id),
            &mut cfg.mod_decay_s,
            0.01..=2.0,
            0.35,
            28.0,
            theme.accent_secondary,
            "Mod Dec",
            false,
            true,
            |v| format!("{v:.2}s"),
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("fm_cut", ch_id),
            &mut cfg.cutoff_hz,
            60.0..=20_000.0,
            11_000.0,
            28.0,
            theme.accent_secondary,
            "Cutoff",
            false,
            true,
            format_hz,
            &mut state.hover_hint,
            theme,
        );
    });
    ui.add_space(4.0);
    draw_dahdsr_section(ui, &mut cfg.dahdsr, ("fm_env", ch_id), accent, state, theme);
}

fn draw_drum_kit_ui(
    ui: &mut egui::Ui,
    cfg: &mut DrumKitConfig,
    ch_id: u32,
    accent: Color32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(430.0);
    if state.selected_drum_pad >= cfg.pads.len() {
        state.selected_drum_pad = 0;
    }

    ui.horizontal_top(|ui| {
        // Left: 4x4 clickable Drum Pads (FPC layout)
        ui.vertical(|ui| {
            for row in (0..4).rev() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    for col in 0..4 {
                        let pad_idx = row * 4 + col;
                        if let Some(pad) = cfg.pads.get(pad_idx) {
                            let is_sel = state.selected_drum_pad == pad_idx;
                            let has_wav = pad.sample_path.is_some();
                            let fill = if pad.muted {
                                theme.bg_canvas
                            } else if is_sel {
                                tint(theme.bg_surface_alt, accent, 0.45)
                            } else {
                                theme.bg_panel
                            };
                            let label = if has_wav {
                                format!("• {}", pad.name)
                            } else {
                                pad.name.clone()
                            };
                            let resp = ui.add_sized(
                                Vec2::new(56.0, 34.0),
                                egui::Button::new(RichText::new(label).size(10.5).color(
                                    if is_sel {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    },
                                ))
                                .fill(fill)
                                .stroke(Stroke::new(
                                    if is_sel { 1.5_f32 } else { 1.0_f32 },
                                    if is_sel { accent } else { theme.border_subtle },
                                ))
                                .corner_radius(4.0),
                            );
                            if resp.clicked() {
                                state.selected_drum_pad = pad_idx;
                                state.push_action(UiAudioAction::TriggerDrumPad {
                                    channel_id: ch_id,
                                    pad_idx,
                                    velocity: 112,
                                });
                            }
                        }
                    }
                });
            }
        });

        ui.separator();

        // Right: Selected Pad Inspector
        let pad_idx = state.selected_drum_pad;
        if let Some(pad) = cfg.pads.get_mut(pad_idx) {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.strong(format!("Pad {}: {}", pad_idx + 1, pad.name));
                    ui.label(
                        RichText::new(fl_note_name(pad.midi_note))
                            .font(FontId::monospace(12.0))
                            .color(theme.text_muted),
                    );
                    toggle_badge(
                        ui,
                        "M",
                        pad.muted,
                        theme.accent_primary,
                        Vec2::new(24.0, 24.0),
                        theme,
                    )
                    .clicked()
                    .then(|| pad.muted = !pad.muted);
                });

                egui::ComboBox::from_id_salt(("pad_voice", ch_id, pad_idx))
                    .width(135.0)
                    .selected_text(format!("{:?}", pad.synth_voice))
                    .show_ui(ui, |ui| {
                        for v in [
                            DrumVoiceKind::Kick,
                            DrumVoiceKind::Snare,
                            DrumVoiceKind::Clap,
                            DrumVoiceKind::ClosedHat,
                            DrumVoiceKind::OpenHat,
                            DrumVoiceKind::Rim,
                            DrumVoiceKind::LowTom,
                            DrumVoiceKind::MidTom,
                            DrumVoiceKind::HighTom,
                            DrumVoiceKind::Crash,
                            DrumVoiceKind::Ride,
                            DrumVoiceKind::Perc,
                            DrumVoiceKind::Sub808,
                        ] {
                            ui.selectable_value(&mut pad.synth_voice, v, format!("{v:?}"));
                        }
                    });

                ui.horizontal(|ui| {
                    labeled_knob(
                        ui,
                        ("pad_lvl", ch_id, pad_idx),
                        &mut pad.level,
                        0.0..=1.25,
                        0.85,
                        24.0,
                        accent,
                        "Level",
                        false,
                        false,
                        format_percent,
                        &mut state.hover_hint,
                        theme,
                    );
                    labeled_knob(
                        ui,
                        ("pad_pan", ch_id, pad_idx),
                        &mut pad.pan,
                        -1.0..=1.0,
                        0.0,
                        24.0,
                        theme.accent_secondary,
                        "Pan",
                        true,
                        false,
                        |v| format!("{:.0}%", v * 100.0),
                        &mut state.hover_hint,
                        theme,
                    );
                    labeled_knob(
                        ui,
                        ("pad_tune", ch_id, pad_idx),
                        &mut pad.tune_semitones,
                        -24.0..=24.0,
                        0.0,
                        24.0,
                        accent,
                        "Tune",
                        true,
                        false,
                        |v| format!("{v:+.1}st"),
                        &mut state.hover_hint,
                        theme,
                    );
                    labeled_knob(
                        ui,
                        ("pad_dec", ch_id, pad_idx),
                        &mut pad.decay,
                        0.05..=2.0,
                        0.4,
                        24.0,
                        theme.accent_secondary,
                        "Decay",
                        false,
                        false,
                        |v| format!("{v:.2}s"),
                        &mut state.hover_hint,
                        theme,
                    );
                });

                ui.horizontal(|ui| {
                    if ui.button("Load WAV...").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("WAV Audio", &["wav"])
                            .pick_file()
                        {
                            if let Ok(key) = state.load_wav_file(&path) {
                                if let Some(asset) = state.loaded_samples.get(&key) {
                                    pad.sample_path = Some(asset.path.clone());
                                    state.push_action(UiAudioAction::SetDrumPadAudio {
                                        channel_id: ch_id,
                                        pad_idx,
                                        sample_rate: asset.sample_rate,
                                        samples: Arc::clone(&asset.samples),
                                    });
                                }
                            }
                        }
                    }
                    if pad.sample_path.is_some() && ui.button("Clear WAV").clicked() {
                        pad.sample_path = None;
                    }
                });
            });
        }
    });
}

fn draw_sampler_ui(
    ui: &mut egui::Ui,
    cfg: &mut SamplerConfig,
    ch_id: u32,
    accent: Color32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(360.0);
    ui.horizontal(|ui| {
        if ui.button("Load WAV...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("WAV Audio", &["wav"])
                .pick_file()
            {
                if let Ok(key) = state.load_wav_file(&path) {
                    if let Some(asset) = state.loaded_samples.get(&key) {
                        cfg.sample_path = Some(asset.path.clone());
                        state.push_action(UiAudioAction::SetSamplerAudio {
                            channel_id: ch_id,
                            sample_rate: asset.sample_rate,
                            samples: Arc::clone(&asset.samples),
                        });
                    }
                }
            }
        }
        let sample_label = cfg
            .sample_path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("No WAV loaded");
        ui.label(RichText::new(sample_label).size(12.0).color(theme.text_muted));
        check_box(ui, &mut cfg.loop_enabled, "Loop", theme);
    });

    // Waveform preview canvas
    let (wave_rect, _) = ui.allocate_exact_size(Vec2::new(340.0, 56.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(wave_rect, 4.0, theme.bg_canvas);
    p.rect_stroke(
        wave_rect,
        4.0,
        Stroke::new(1.0_f32, theme.border_subtle),
        egui::StrokeKind::Inside,
    );

    if let Some(path) = &cfg.sample_path {
        if let Some(asset) = state.loaded_samples.get(path) {
            let mid_y = wave_rect.center().y;
            let half_h = wave_rect.height() * 0.44;
            // One line per pixel column: each column merges the overview buckets it covers.
            let n = asset.peaks.len();
            let cols = (wave_rect.width().max(1.0) as usize).min(n.max(1));
            for col in 0..cols.min(n) {
                let b0 = col * n / cols;
                let b1 = ((col + 1) * n / cols).max(b0 + 1).min(n);
                let (min_v, max_v) = asset.peaks[b0..b1]
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(lo, hi), &(a, b)| (lo.min(a), hi.max(b)));
                let x = wave_rect.left() + (col as f32 + 0.5) / cols as f32 * wave_rect.width();
                p.line_segment(
                    [
                        Pos2::new(x, mid_y - max_v * half_h),
                        Pos2::new(x, mid_y - min_v * half_h),
                    ],
                    Stroke::new(1.4_f32, accent),
                );
            }
        }
    } else {
        p.text(
            wave_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Load a WAV file to preview waveform",
            FontId::proportional(12.0),
            theme.text_muted,
        );
    }
    // Trim overlay region
    let tx0 = wave_rect.left() + cfg.trim_start.clamp(0.0, 1.0) * wave_rect.width();
    let tx1 = wave_rect.left() + cfg.trim_end.clamp(cfg.trim_start, 1.0) * wave_rect.width();
    p.line_segment(
        [Pos2::new(tx0, wave_rect.top()), Pos2::new(tx0, wave_rect.bottom())],
        Stroke::new(1.5_f32, theme.accent_secondary),
    );
    p.line_segment(
        [Pos2::new(tx1, wave_rect.top()), Pos2::new(tx1, wave_rect.bottom())],
        Stroke::new(1.5_f32, theme.accent_primary),
    );

    ui.horizontal(|ui| {
        let mut root = f32::from(cfg.root_note);
        if ui
            .add(
                egui::DragValue::new(&mut root)
                    .range(12.0..=108.0)
                    .prefix("Root "),
            )
            .changed()
        {
            cfg.root_note = root.round() as u8;
        }
        ui.label(
            RichText::new(fl_note_name(cfg.root_note))
                .font(FontId::monospace(12.0))
                .color(theme.accent_secondary),
        );

        labeled_knob(
            ui,
            ("smp_gain", ch_id),
            &mut cfg.gain,
            0.0..=2.0,
            1.0,
            24.0,
            accent,
            "Gain",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("smp_t0", ch_id),
            &mut cfg.trim_start,
            0.0..=0.95,
            0.0,
            24.0,
            theme.accent_secondary,
            "Start",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("smp_t1", ch_id),
            &mut cfg.trim_end,
            0.05..=1.0,
            1.0,
            24.0,
            theme.accent_primary,
            "End",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("smp_cut", ch_id),
            &mut cfg.cutoff_hz,
            40.0..=20_000.0,
            18_000.0,
            24.0,
            theme.accent_secondary,
            "Cutoff",
            false,
            true,
            format_hz,
            &mut state.hover_hint,
            theme,
        );
    });
    draw_dahdsr_section(ui, &mut cfg.dahdsr, ("smp_env", ch_id), accent, state, theme);
}

fn draw_dahdsr_section(
    ui: &mut egui::Ui,
    env: &mut DahdsrConfig,
    id_base: impl std::hash::Hash + Copy,
    accent: Color32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    // Mini DAHDSR vector preview curve
    let (env_rect, _) = ui.allocate_exact_size(Vec2::new(220.0, 34.0), Sense::hover());
    if ui.is_rect_visible(env_rect) {
        let p = ui.painter();
        p.rect_filled(env_rect, 3.0, theme.bg_canvas);
        p.rect_stroke(
            env_rect,
            3.0,
            Stroke::new(1.0_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );
        let d = env.delay_s.clamp(0.0, 1.0);
        let a = env.attack_s.clamp(0.001, 2.0);
        let h = env.hold_s.clamp(0.0, 1.0);
        let dec = env.decay_s.clamp(0.01, 2.0);
        let sus = env.sustain.clamp(0.0, 1.0);
        let rel = env.release_s.clamp(0.01, 2.0);
        let tot = (d + a + h + dec + 0.35 + rel).max(0.1);
        let w = env_rect.width() - 8.0;
        let x0 = env_rect.left() + 4.0;
        let yb = env_rect.bottom() - 4.0;
        let yt = env_rect.top() + 4.0;
        let pt_y = |norm: f32| yb - norm * (yb - yt);
        let pts = vec![
            Pos2::new(x0, yb),
            Pos2::new(x0 + (d / tot) * w, yb),
            Pos2::new(x0 + ((d + a) / tot) * w, yt),
            Pos2::new(x0 + ((d + a + h) / tot) * w, yt),
            Pos2::new(x0 + ((d + a + h + dec) / tot) * w, pt_y(sus)),
            Pos2::new(x0 + ((d + a + h + dec + 0.35) / tot) * w, pt_y(sus)),
            Pos2::new(x0 + w, yb),
        ];
        p.add(egui::Shape::line(pts, Stroke::new(1.6_f32, accent)));
    }

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (idx, (lbl, val, range, def)) in [
            ("Dly", &mut env.delay_s, 0.0..=0.5, 0.0),
            ("Atk", &mut env.attack_s, 0.001..=1.5, 0.005),
            ("Hld", &mut env.hold_s, 0.0..=0.5, 0.0),
            ("Dec", &mut env.decay_s, 0.01..=2.0, 0.25),
            ("Sus", &mut env.sustain, 0.0..=1.0, 0.75),
            ("Rel", &mut env.release_s, 0.01..=2.0, 0.15),
        ]
        .into_iter()
        .enumerate()
        {
            let is_sus = idx == 4;
            labeled_knob(
                ui,
                (id_base, idx),
                val,
                range,
                def,
                20.0,
                accent,
                lbl,
                false,
                !is_sus,
                move |v| {
                    if is_sus {
                        format_percent(v)
                    } else {
                        format!("{v:.2}s")
                    }
                },
                &mut state.hover_hint,
                theme,
            );
        }
    });
}

enum SlotCardAction {
    None,
    Move(isize),
    Delete,
}

fn draw_fx_slot_card(
    ui: &mut egui::Ui,
    project: &mut Project,
    state: &mut StudioState,
    bus_idx: usize,
    slot_idx: usize,
    slot_count: usize,
    theme: &StudioTheme,
) -> SlotCardAction {
    let mut action = SlotCardAction::None;
    let mut slot = project.mixer_buses[bus_idx].fx_chain[slot_idx].clone();
    let is_selected = state.selected_fx_slot_id == Some(slot.id);
    let card_w = match &slot.effect {
        FxConfig::ParametricEq(_) => 320.0,
        FxConfig::CompressorLimiter(_) => 290.0,
        FxConfig::StereoDelay(_) => 260.0,
        FxConfig::AlgorithmicReverb(_) => 280.0,
        FxConfig::SoftSaturator(_) => 250.0,
        FxConfig::Bitcrusher(_) => 250.0,
        FxConfig::Flanger(_) => 290.0,
        FxConfig::StereoEnhancer(_) => 200.0,
        FxConfig::BassBooster(_) => 250.0,
    };
    let accent = if slot.enabled {
        theme.accent_secondary
    } else {
        theme.text_muted
    };

    egui::Frame::new()
        .fill(theme.bg_surface)
        .stroke(Stroke::new(
            if is_selected { 1.5_f32 } else { 1.0_f32 },
            if is_selected {
                theme.accent_primary
            } else {
                theme.border_subtle
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
          card_column(ui, card_w, |ui| {
            // Header: Bypass, Title, Reorder < >, Mix knob, Delete
            ui.horizontal(|ui| {
                if toggle_badge(
                    ui,
                    if slot.enabled { "ON" } else { "BYP" },
                    slot.enabled,
                    theme.accent_secondary,
                    Vec2::new(40.0, 24.0),
                    theme,
                )
                .clicked()
                {
                    slot.enabled = !slot.enabled;
                    state.selected_fx_slot_id = Some(slot.id);
                }

                ui.strong(&slot.name);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button_flat(ui, Icon::Close, CONTROL_H_SM, theme).on_hover_text("Remove FX").clicked() {
                        action = SlotCardAction::Delete;
                    }
                    if slot_idx + 1 < slot_count
                        && ui.button(">").on_hover_text("Move right").clicked()
                    {
                        action = SlotCardAction::Move(1);
                    }
                    if slot_idx > 0 && ui.button("<").on_hover_text("Move left").clicked() {
                        action = SlotCardAction::Move(-1);
                    }
                    rotary_knob(
                        ui,
                        ("fx_mix", slot.id),
                        &mut slot.mix,
                        0.0..=1.0,
                        1.0,
                        20.0,
                        accent,
                        &format!("{} Mix", slot.name),
                        false,
                        false,
                        format_percent,
                        &mut state.hover_hint,
                        theme,
                    );
                });
            });

            ui.separator();

            let enabled = slot.enabled;
            let mix = slot.mix;
            let slot_id = slot.id;
            match &mut slot.effect {
                FxConfig::ParametricEq(eq_cfg) => {
                    draw_eq_card_body(ui, eq_cfg, slot_id, enabled, mix, state, theme);
                }
                FxConfig::CompressorLimiter(comp_cfg) => {
                    let gr_db = state.meters.bus_fx_gr_db.get(bus_idx).copied().unwrap_or(0.0);
                    draw_compressor_card_body(ui, comp_cfg, slot_id, gr_db, state, theme);
                }
                FxConfig::StereoDelay(dly_cfg) => {
                    draw_delay_card_body(ui, dly_cfg, slot_id, state, theme);
                }
                FxConfig::AlgorithmicReverb(rev_cfg) => {
                    draw_reverb_card_body(ui, rev_cfg, slot_id, state, theme);
                }
                FxConfig::SoftSaturator(sat_cfg) => {
                    draw_saturator_card_body(ui, sat_cfg, slot_id, state, theme);
                }
                FxConfig::Bitcrusher(cfg) => draw_bitcrusher_card_body(ui, cfg, slot_id, state, theme),
                FxConfig::Flanger(cfg) => draw_flanger_card_body(ui, cfg, slot_id, state, theme),
                FxConfig::StereoEnhancer(cfg) => draw_enhancer_card_body(ui, cfg, slot_id, state, theme),
                FxConfig::BassBooster(cfg) => draw_bass_booster_card_body(ui, cfg, slot_id, state, theme),
            }
          });
        });

    if project.mixer_buses[bus_idx].fx_chain[slot_idx] != slot {
        project.mixer_buses[bus_idx].fx_chain[slot_idx] = slot;
        state.mark_mutated();
    }

    action
}

fn draw_eq_card_body(
    ui: &mut egui::Ui,
    cfg: &mut ParametricEqConfig,
    slot_id: u32,
    enabled: bool,
    mix: f32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(300.0);
    let (graph_rect, graph_resp) =
        ui.allocate_exact_size(Vec2::new(296.0, 110.0), Sense::click_and_drag());

    let drag_id = Id::new(("eq_band_drag", slot_id));
    // Rose, cream, mint, periwinkle, violet: distinct bands from the studio palette.
    let band_colors = [0, 6, 2, 4, 5].map(|i| color32_from_core(daw_core::CHANNEL_PALETTE[i]));
    let eff_mix = if enabled { mix.clamp(0.0, 1.0) } else { 0.0 };

    // Inset plot area so handles and extreme ±18 dB curves stay cleanly inside the 1 px border.
    let plot_rect = graph_rect.shrink(6.0);
    let freq_to_x = |f: f32| -> f32 {
        let t = (f.clamp(20.0, 20_000.0) / 20.0).log10() / 3.0;
        plot_rect.left() + t.clamp(0.0, 1.0) * plot_rect.width()
    };
    let x_to_freq = |x: f32| -> f32 {
        let t = ((x - plot_rect.left()) / plot_rect.width().max(1.0)).clamp(0.0, 1.0);
        20.0 * 1_000.0_f32.powf(t)
    };
    let db_to_y = |db: f32| -> f32 {
        let norm = (db.clamp(-18.0, 18.0) + 18.0) / 36.0;
        plot_rect.bottom() - norm * plot_rect.height()
    };
    let y_to_db = |y: f32| -> f32 {
        let norm = ((plot_rect.bottom() - y) / plot_rect.height().max(1.0)).clamp(0.0, 1.0);
        norm * 36.0 - 18.0
    };
    let band_curve_pos = |b_idx: usize, eq_state: &ParametricEqConfig, dsp: &ParametricEq| -> Pos2 {
        let band = &eq_state.bands[b_idx];
        let x = freq_to_x(band.freq_hz);
        let db = if enabled && band.enabled {
            dsp.magnitude_response_db(band.freq_hz.clamp(20.0, 20_000.0), 48_000.0)
        } else {
            0.0
        };
        Pos2::new(x, db_to_y(db))
    };

    // Hit-test handles directly against their true coordinates on the composite EQ curve.
    let initial_dsp_eq = build_dsp_eq(cfg, eff_mix, enabled);
    let pressed_now =
        graph_resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
    if pressed_now {
        if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
            let mut best_within: Option<(usize, f32)> = None;
            let mut best_any: Option<(usize, f32)> = None;
            for i in 0..cfg.bands.len() {
                let dist = band_curve_pos(i, cfg, &initial_dsp_eq).distance(pos);
                if best_any.is_none_or(|(_, d)| dist < d) {
                    best_any = Some((i, dist));
                }
                if dist <= 20.0 && best_within.is_none_or(|(_, d)| dist < d) {
                    best_within = Some((i, dist));
                }
            }
            if let Some((idx, _)) = best_within.or(best_any) {
                state.selected_eq_band = idx;
                ui.ctx().data_mut(|d| d.insert_temp(drag_id, idx));
            }
        }
    }

    if graph_resp.double_clicked() {
        let idx = state.selected_eq_band.min(cfg.bands.len() - 1);
        let band = &mut cfg.bands[idx];
        band.gain_db = 0.0;
        band.q = if is_cut_eq_band(band.band_type) { 0.71 } else { 1.0 };
    } else if graph_resp.dragged() {
        if let (Some(pos), Some(active_band)) = (
            ui.input(|i| i.pointer.latest_pos()),
            ui.ctx().data(|d| d.get_temp::<usize>(drag_id)),
        ) {
            if active_band < cfg.bands.len() {
                let drag_mix = if enabled { eff_mix } else { 1.0 };
                apply_eq_band_drag(cfg, active_band, x_to_freq(pos.x), y_to_db(pos.y), drag_mix);
                let band = &cfg.bands[active_band];
                state.hover_hint = Some(format!(
                    "EQ Band {}: {} | {}",
                    active_band + 1,
                    format_hz(band.freq_hz),
                    format_db(band.gain_db)
                ));
            }
        }
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        ui.ctx().data_mut(|d| d.remove::<usize>(drag_id));
    }

    // Mouse wheel over the graph narrows or widens the selected band.
    if graph_resp.hovered() {
        let wheel = ui.input(|i| i.raw_scroll_delta.y);
        if wheel.abs() > 0.0 {
            let sel = state.selected_eq_band.min(cfg.bands.len() - 1);
            let band = &mut cfg.bands[sel];
            band.q = (band.q * (1.0 + wheel.signum() * 0.12)).clamp(0.2, 10.0);
            if is_cut_eq_band(band.band_type) {
                band.gain_db = cut_filter_peak_db(band.q);
            }
            state.hover_hint = Some(format!("EQ Band {}: Q {:.2}", sel + 1, band.q));
        } else if state.hover_hint.is_none() {
            state.hover_hint =
                Some("Drag a band to shape the sound. Mouse wheel changes its width.".to_string());
        }
    }

    let dsp_eq = build_dsp_eq(cfg, eff_mix, enabled);
    let sel = state.selected_eq_band.min(cfg.bands.len() - 1);

    if ui.is_rect_visible(graph_rect) {
        let p = ui.painter_at(graph_rect);
        p.rect_filled(graph_rect, 4.0, theme.bg_canvas);
        p.rect_stroke(
            graph_rect,
            4.0,
            Stroke::new(1.0_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );

        // Grid lines (100Hz, 1kHz, 10kHz, 0dB)
        for hz in [100.0_f32, 1_000.0, 10_000.0] {
            let gx = freq_to_x(hz);
            p.line_segment(
                [
                    Pos2::new(gx, graph_rect.top() + 1.0),
                    Pos2::new(gx, graph_rect.bottom() - 1.0),
                ],
                Stroke::new(0.8_f32, with_alpha(theme.border_subtle, 130)),
            );
        }
        let y0 = db_to_y(0.0);
        p.line_segment(
            [
                Pos2::new(graph_rect.left() + 1.0, y0),
                Pos2::new(graph_rect.right() - 1.0, y0),
            ],
            Stroke::new(1.0_f32, theme.border_subtle),
        );

        // Sample the composite response across log-spaced frequencies PLUS every band's exact
        // frequency so high-Q peaks are never clipped and every handle sits dead-on the curve.
        let mut freqs: Vec<f32> = (0..128)
            .map(|s| 20.0 * 1_000.0_f32.powf(s as f32 / 127.0))
            .collect();
        for band in &cfg.bands {
            freqs.push(band.freq_hz.clamp(20.0, 20_000.0));
        }
        freqs.sort_by(f32::total_cmp);
        freqs.dedup_by(|a, b| (*a - *b).abs() < 1e-3);

        let mut pts = Vec::with_capacity(freqs.len() + 2);
        pts.push(Pos2::new(
            graph_rect.left() + 1.0,
            db_to_y(dsp_eq.magnitude_response_db(20.0, 48_000.0)),
        ));
        for &hz in &freqs {
            pts.push(Pos2::new(
                freq_to_x(hz),
                db_to_y(dsp_eq.magnitude_response_db(hz, 48_000.0)),
            ));
        }
        pts.push(Pos2::new(
            graph_rect.right() - 1.0,
            db_to_y(dsp_eq.magnitude_response_db(20_000.0, 48_000.0)),
        ));

        // Soft fill between the curve and the 0 dB line. A segment that crosses the line is
        // split at the crossing; a single quad there would twist into a bow-tie.
        let fill = with_alpha(theme.accent_secondary, 22);
        for pair in pts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (da, db) = (a.y - y0, b.y - y0);
            if da.abs() < 0.1 && db.abs() < 0.1 {
                continue;
            }
            if da * db < 0.0 {
                let t = da / (da - db);
                let cross = Pos2::new(a.x + (b.x - a.x) * t, y0);
                p.add(egui::Shape::convex_polygon(
                    vec![a, cross, Pos2::new(a.x, y0)],
                    fill,
                    Stroke::NONE,
                ));
                p.add(egui::Shape::convex_polygon(
                    vec![cross, b, Pos2::new(b.x, y0)],
                    fill,
                    Stroke::NONE,
                ));
            } else {
                let quad = vec![a, b, Pos2::new(b.x, y0), Pos2::new(a.x, y0)];
                p.add(egui::Shape::convex_polygon(quad, fill, Stroke::NONE));
            }
        }
        p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, theme.accent_secondary)));

        // Axis labels
        for (hz, label) in [(100.0_f32, "100"), (1_000.0, "1k"), (10_000.0, "10k")] {
            p.text(
                Pos2::new(freq_to_x(hz) + 3.0, graph_rect.bottom() - 2.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                FontId::monospace(10.0),
                with_alpha(theme.text_muted, 170),
            );
        }

        // Band nodes positioned directly on the composite curve (selected band drawn last on top).
        for i in (0..cfg.bands.len())
            .filter(|&idx| idx != sel)
            .chain(std::iter::once(sel))
        {
            let band = &cfg.bands[i];
            let c = band_curve_pos(i, cfg, &dsp_eq);
            let col = if band.enabled {
                band_colors[i % band_colors.len()]
            } else {
                theme.text_muted
            };
            let is_sel = sel == i;
            if is_sel {
                if (c.y - y0).abs() > 2.0 {
                    p.line_segment(
                        [Pos2::new(c.x, y0), c],
                        Stroke::new(1.0_f32, with_alpha(col, 100)),
                    );
                }
                p.circle_filled(c, 8.5, with_alpha(col, 45));
            }
            p.circle_filled(c, if is_sel { 5.5 } else { 4.2 }, col);
            p.circle_stroke(
                c,
                if is_sel { 5.5 } else { 4.2 },
                Stroke::new(1.2_f32, theme.text_primary),
            );
        }
    }

    // Selected band strip below graph
    let sel = state.selected_eq_band.min(cfg.bands.len() - 1);
    ui.horizontal(|ui| {
        for i in 0..cfg.bands.len() {
            if ui
                .selectable_label(sel == i, RichText::new(format!("B{}", i + 1)).size(11.5))
                .clicked()
            {
                state.selected_eq_band = i;
            }
        }
        let b = &mut cfg.bands[sel];
        check_box(ui, &mut b.enabled, "", theme);
        let prev_type = b.band_type;
        egui::ComboBox::from_id_salt(("eq_btype", slot_id, sel))
            .width(68.0)
            .selected_text(format!("{:?}", b.band_type))
            .show_ui(ui, |ui| {
                for bt in [
                    EqBandType::HighPass,
                    EqBandType::LowShelf,
                    EqBandType::Bell,
                    EqBandType::HighShelf,
                    EqBandType::LowPass,
                ] {
                    ui.selectable_value(&mut b.band_type, bt, format!("{bt:?}"));
                }
            });
        if b.band_type != prev_type {
            if is_cut_eq_band(b.band_type) {
                b.q = 0.71;
                b.gain_db = cut_filter_peak_db(b.q);
            } else if is_cut_eq_band(prev_type) {
                b.gain_db = b.gain_db.clamp(-18.0, 18.0);
                b.q = 1.0;
            }
        }
    });
    let b = &mut cfg.bands[sel];
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("eq_f", slot_id, sel),
            &mut b.freq_hz,
            20.0..=20_000.0,
            1_000.0,
            22.0,
            band_colors[sel % band_colors.len()],
            "Freq",
            false,
            true,
            format_hz,
            &mut state.hover_hint,
            theme,
        );
        let gain_range = match b.band_type {
            EqBandType::LowShelf | EqBandType::HighShelf => -36.0..=36.0,
            EqBandType::Bell => -24.0..=24.0,
            EqBandType::HighPass | EqBandType::LowPass => -18.0..=18.0,
        };
        let gain_resp = labeled_knob(
            ui,
            ("eq_g", slot_id, sel),
            &mut b.gain_db,
            gain_range,
            0.0,
            22.0,
            band_colors[sel % band_colors.len()],
            "Gain",
            true,
            false,
            format_db,
            &mut state.hover_hint,
            theme,
        );
        if gain_resp.changed && is_cut_eq_band(b.band_type) {
            b.q = (10.0_f32.powf(b.gain_db / 20.0).clamp(0.2, 10.0) * 1000.0).round() / 1000.0;
            b.gain_db = cut_filter_peak_db(b.q);
        }
        let q_default = if is_cut_eq_band(b.band_type) { 0.71 } else { 1.0 };
        let q_resp = labeled_knob(
            ui,
            ("eq_q", slot_id, sel),
            &mut b.q,
            0.2..=10.0,
            q_default,
            22.0,
            theme.accent_secondary,
            "Q",
            false,
            true,
            |v| format!("{v:.2}"),
            &mut state.hover_hint,
            theme,
        );
        if q_resp.changed && is_cut_eq_band(b.band_type) {
            b.gain_db = cut_filter_peak_db(b.q);
        }
    });
}

#[inline]
fn is_cut_eq_band(t: EqBandType) -> bool {
    matches!(t, EqBandType::HighPass | EqBandType::LowPass)
}

#[inline]
fn cut_filter_peak_db(q: f32) -> f32 {
    ((20.0 * q.max(0.1).log10()) * 10.0).round() / 10.0
}

#[inline]
fn to_dsp_band(b: &daw_core::EqBandConfig) -> EqBand {
    EqBand {
        enabled: b.enabled,
        kind: map_eq_kind(b.band_type),
        freq_hz: b.freq_hz,
        q: b.q,
        gain_db: b.gain_db,
    }
}

fn build_dsp_eq(cfg: &ParametricEqConfig, mix: f32, enabled: bool) -> ParametricEq {
    let mut dsp_eq = ParametricEq::default();
    dsp_eq.bypassed = !enabled;
    dsp_eq.mix = mix.clamp(0.0, 1.0);
    for (i, band_slot) in dsp_eq.bands.iter_mut().enumerate() {
        if let Some(b) = cfg.bands.get(i) {
            *band_slot = to_dsp_band(b);
        } else {
            band_slot.enabled = false;
        }
    }
    dsp_eq
}

/// Solves for the dragged band's frequency and gain/Q so the composite EQ curve meets `(freq_hz, target_total_db)`.
fn apply_eq_band_drag(
    cfg: &mut ParametricEqConfig,
    active_band: usize,
    freq_hz: f32,
    target_total_db: f32,
    eff_mix: f32,
) {
    let Some(_) = cfg.bands.get(active_band) else {
        return;
    };
    let new_freq = (freq_hz.clamp(20.0, 20_000.0) * 10.0).round() / 10.0;

    let mut others_eq = ParametricEq::default();
    for (j, b) in cfg.bands.iter().enumerate() {
        others_eq.bands[j] = if j == active_band {
            EqBand {
                enabled: false,
                ..EqBand::default()
            }
        } else {
            to_dsp_band(b)
        };
    }
    for slot in &mut others_eq.bands[5..7] {
        slot.enabled = false;
    }
    let others_db = others_eq.magnitude_response_db(new_freq, 48_000.0);
    let mix_scale = eff_mix.max(0.05);
    let needed_band_db = (target_total_db / mix_scale) - others_db;

    let band = &mut cfg.bands[active_band];
    band.freq_hz = new_freq;
    band.enabled = true;
    match band.band_type {
        EqBandType::Bell => {
            band.gain_db = ((needed_band_db * 10.0).round() / 10.0).clamp(-24.0, 24.0);
        }
        EqBandType::LowShelf | EqBandType::HighShelf => {
            // RBJ shelf magnitude at f_c is 0.5 * gain_db
            band.gain_db = ((needed_band_db * 2.0 * 10.0).round() / 10.0).clamp(-36.0, 36.0);
        }
        EqBandType::HighPass | EqBandType::LowPass => {
            // RBJ 2nd-order LP/HP magnitude at f_c is 20 * log10(Q) dB
            let q = 10.0_f32.powf(needed_band_db / 20.0).clamp(0.2, 10.0);
            band.q = (q * 1000.0).round() / 1000.0;
            band.gain_db = cut_filter_peak_db(band.q);
        }
    }
}

fn map_eq_kind(t: EqBandType) -> EqBandKind {
    match t {
        EqBandType::LowShelf => EqBandKind::LowShelf,
        EqBandType::Bell => EqBandKind::Bell,
        EqBandType::HighShelf => EqBandKind::HighShelf,
        EqBandType::LowPass => EqBandKind::LowPass,
        EqBandType::HighPass => EqBandKind::HighPass,
    }
}

fn draw_compressor_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::CompressorLimiterConfig,
    slot_id: u32,
    gr_db: f32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(245.0);
    // Live Gain Reduction bar
    let (gr_rect, _) = ui.allocate_exact_size(Vec2::new(235.0, 22.0), Sense::hover());
    if ui.is_rect_visible(gr_rect) {
        let p = ui.painter();
        p.rect_filled(gr_rect, 3.0, theme.bg_canvas);
        p.rect_stroke(
            gr_rect,
            3.0,
            Stroke::new(1.0_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );
        let norm = (gr_db / 24.0).clamp(0.0, 1.0);
        if norm > 0.005 {
            let fill_w = (gr_rect.width() - 4.0) * norm;
            let bar = Rect::from_min_size(
                Pos2::new(gr_rect.right() - 2.0 - fill_w, gr_rect.top() + 3.0),
                Vec2::new(fill_w, gr_rect.height() - 6.0),
            );
            p.rect_filled(bar, 2.0, theme.accent_primary);
        }
        p.text(
            Pos2::new(gr_rect.left() + 6.0, gr_rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("GR: -{gr_db:.1} dB"),
            FontId::monospace(11.5),
            theme.text_primary,
        );
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("cmp_th", slot_id),
            &mut cfg.threshold_db,
            -48.0..=0.0,
            -14.0,
            26.0,
            theme.accent_primary,
            "Thresh",
            false,
            false,
            format_db,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("cmp_rat", slot_id),
            &mut cfg.ratio,
            1.0..=20.0,
            3.0,
            26.0,
            theme.accent_primary,
            "Ratio",
            false,
            false,
            |v| format!("{v:.1}:1"),
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("cmp_atk", slot_id),
            &mut cfg.attack_ms,
            0.2..=120.0,
            8.0,
            26.0,
            theme.accent_secondary,
            "Attack",
            false,
            true,
            format_ms,
            &mut state.hover_hint,
            theme,
        );
    });
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("cmp_rel", slot_id),
            &mut cfg.release_ms,
            10.0..=1000.0,
            120.0,
            26.0,
            theme.accent_secondary,
            "Release",
            false,
            true,
            format_ms,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("cmp_ceil", slot_id),
            &mut cfg.ceiling_db,
            -12.0..=0.0,
            -0.5,
            26.0,
            theme.accent_primary,
            "Ceiling",
            false,
            false,
            format_db,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("cmp_mk", slot_id),
            &mut cfg.makeup_db,
            -12.0..=24.0,
            0.0,
            26.0,
            theme.accent_primary,
            "Makeup",
            true,
            false,
            format_db,
            &mut state.hover_hint,
            theme,
        );
        check_box(ui, &mut cfg.soft_clip, "Clip", theme);
    });
}

fn draw_delay_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::StereoDelayConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(235.0);
    ui.horizontal(|ui| {
        let sync_label = match cfg.tempo_sync_16ths {
            None => "Free (ms)",
            Some(1) => "1/16",
            Some(2) => "1/8",
            Some(3) => "3/16 Dot",
            Some(4) => "1/4",
            Some(6) => "3/8",
            Some(8) => "1/2",
            Some(n) => return_sync_label(n),
        };
        egui::ComboBox::from_id_salt(("dly_sync", slot_id))
            .width(86.0)
            .selected_text(sync_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.tempo_sync_16ths, None, "Free (ms)");
                for (steps, lbl) in [
                    (1_u8, "1/16"),
                    (2, "1/8"),
                    (3, "3/16 Dot"),
                    (4, "1/4"),
                    (6, "3/8"),
                    (8, "1/2"),
                ] {
                    ui.selectable_value(&mut cfg.tempo_sync_16ths, Some(steps), lbl);
                }
            });
        check_box(ui, &mut cfg.ping_pong, "Ping-Pong", theme);
    });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("dly_ms", slot_id),
            &mut cfg.time_ms,
            20.0..=1500.0,
            320.0,
            28.0,
            theme.accent_secondary,
            "Time",
            false,
            true,
            format_ms,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("dly_fb", slot_id),
            &mut cfg.feedback,
            0.0..=0.92,
            0.35,
            28.0,
            theme.accent_primary,
            "Feedback",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("dly_lp", slot_id),
            &mut cfg.lp_cutoff_hz,
            400.0..=18_000.0,
            5_200.0,
            28.0,
            theme.accent_secondary,
            "LP Tone",
            false,
            true,
            format_hz,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("dly_sat", slot_id),
            &mut cfg.saturation,
            0.0..=1.0,
            0.15,
            28.0,
            theme.accent_primary,
            "Drive",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
    });
}

fn return_sync_label(n: u8) -> &'static str {
    match n {
        5 => "5/16",
        7 => "7/16",
        _ => "Sync",
    }
}

fn draw_reverb_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::AlgorithmicReverbConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(245.0);
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("rev_rm", slot_id),
            &mut cfg.room_size,
            0.1..=1.0,
            0.65,
            28.0,
            theme.accent_secondary,
            "Room",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("rev_dec", slot_id),
            &mut cfg.decay,
            0.05..=0.98,
            0.55,
            28.0,
            theme.accent_primary,
            "Decay",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("rev_dmp", slot_id),
            &mut cfg.damping,
            0.0..=1.0,
            0.45,
            28.0,
            theme.accent_secondary,
            "Damp",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
    });
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("rev_pre", slot_id),
            &mut cfg.pre_delay_ms,
            0.0..=120.0,
            18.0,
            28.0,
            theme.accent_secondary,
            "Pre-Delay",
            false,
            false,
            format_ms,
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("rev_wid", slot_id),
            &mut cfg.width,
            0.0..=1.0,
            0.9,
            28.0,
            theme.accent_primary,
            "Width",
            false,
            false,
            format_percent,
            &mut state.hover_hint,
            theme,
        );
    });
}

fn draw_saturator_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::SoftSaturatorConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(200.0);
    // Waveshaper transfer curve preview
    let (sh_rect, _) = ui.allocate_exact_size(Vec2::new(190.0, 66.0), Sense::hover());
    if ui.is_rect_visible(sh_rect) {
        let p = ui.painter();
        p.rect_filled(sh_rect, 4.0, theme.bg_canvas);
        p.rect_stroke(
            sh_rect,
            4.0,
            Stroke::new(1.0_f32, theme.border_subtle),
            egui::StrokeKind::Inside,
        );
        p.line_segment(
            [
                Pos2::new(sh_rect.left(), sh_rect.center().y),
                Pos2::new(sh_rect.right(), sh_rect.center().y),
            ],
            Stroke::new(0.8_f32, theme.border_subtle),
        );
        p.line_segment(
            [
                Pos2::new(sh_rect.center().x, sh_rect.top()),
                Pos2::new(sh_rect.center().x, sh_rect.bottom()),
            ],
            Stroke::new(0.8_f32, theme.border_subtle),
        );

        let drive = cfg.drive.clamp(0.2, 10.0);
        let denom = drive.tanh().max(1e-3);
        let mut pts = Vec::with_capacity(49);
        for i in 0..=48 {
            let x_norm = i as f32 / 48.0;
            let inp = x_norm * 2.0 - 1.0;
            let out = (inp * drive).tanh() / denom;
            let px = sh_rect.left() + x_norm * sh_rect.width();
            let py = sh_rect.center().y - out * (sh_rect.height() * 0.42);
            pts.push(Pos2::new(px, py));
        }
        p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, theme.accent_primary)));
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        labeled_knob(
            ui,
            ("sat_drv", slot_id),
            &mut cfg.drive,
            0.5..=8.0,
            1.5,
            30.0,
            theme.accent_primary,
            "Drive",
            false,
            false,
            |v| format!("{v:.2}x"),
            &mut state.hover_hint,
            theme,
        );
        labeled_knob(
            ui,
            ("sat_tone", slot_id),
            &mut cfg.tone,
            -1.0..=1.0,
            0.0,
            30.0,
            theme.accent_secondary,
            "Tone",
            true,
            false,
            |v| format!("{:+.0}%", v * 100.0),
            &mut state.hover_hint,
            theme,
        );
    });
}

fn draw_bitcrusher_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::BitcrusherConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(200.0);
    // Staircase preview of one sine cycle at the chosen resolution.
    let (rect, _) = ui.allocate_exact_size(Vec2::new(200.0, 60.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, 4.0, theme.bg_canvas);
        let levels = 2.0_f32.powf(cfg.bits.clamp(1.0, 16.0) - 1.0);
        let hold = cfg.downsample.clamp(1.0, 32.0);
        let n = 96;
        let mut pts = Vec::with_capacity(n + 1);
        let mut held = 0.0_f32;
        let mut count = 0.0_f32;
        for i in 0..=n {
            if count <= 0.0 {
                let x = (i as f32 / n as f32 * std::f32::consts::TAU).sin();
                held = (x * levels).round() / levels;
                count += hold / 2.0;
            }
            count -= 1.0;
            let px = rect.left() + i as f32 / n as f32 * rect.width();
            pts.push(Pos2::new(px, rect.center().y - held * rect.height() * 0.42));
        }
        p.add(egui::Shape::line(pts, Stroke::new(1.8_f32, theme.accent_primary)));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        labeled_knob(ui, ("bc_bits", slot_id), &mut cfg.bits, 1.0..=16.0, 8.0, 30.0, theme.accent_primary, "Bits",
            false, false, |v| format!("{v:.1} bit"), &mut state.hover_hint, theme);
        labeled_knob(ui, ("bc_ds", slot_id), &mut cfg.downsample, 1.0..=32.0, 4.0, 30.0, theme.accent_secondary, "Rate div",
            false, true, |v| format!("1/{v:.1}"), &mut state.hover_hint, theme);
        labeled_knob(ui, ("bc_drv", slot_id), &mut cfg.drive_db, -12.0..=24.0, 0.0, 30.0, theme.accent_secondary, "Drive",
            false, false, format_db, &mut state.hover_hint, theme);
    });
}

fn draw_flanger_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::FlangerConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(240.0);
    ui.horizontal(|ui| {
        labeled_knob(ui, ("fl_rate", slot_id), &mut cfg.rate_hz, 0.01..=10.0, 0.25, 30.0, theme.accent_primary, "Rate",
            false, true, |v| format!("{v:.2} Hz"), &mut state.hover_hint, theme);
        labeled_knob(ui, ("fl_depth", slot_id), &mut cfg.depth_ms, 0.0..=10.0, 2.5, 30.0, theme.accent_secondary, "Depth",
            false, false, format_ms, &mut state.hover_hint, theme);
        labeled_knob(ui, ("fl_delay", slot_id), &mut cfg.delay_ms, 0.1..=10.0, 1.5, 30.0, theme.accent_secondary, "Delay",
            false, false, format_ms, &mut state.hover_hint, theme);
        labeled_knob(ui, ("fl_fb", slot_id), &mut cfg.feedback, -0.95..=0.95, 0.45, 30.0, theme.accent_primary, "Feedback",
            true, false, |v| format!("{:+.0}%", v * 100.0), &mut state.hover_hint, theme);
    });
}

fn draw_enhancer_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::StereoEnhancerConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(150.0);
    ui.horizontal(|ui| {
        labeled_knob(ui, ("se_width", slot_id), &mut cfg.width, 0.0..=1.0, 0.4, 36.0, theme.accent_primary, "Width",
            false, false, |v| format!("{:.0}% ({:.1} ms)", v * 100.0, v * 20.0), &mut state.hover_hint, theme);
    });
    ui.label(RichText::new("Haas delay widening. Check mono compatibility on the master.").size(11.5).color(theme.text_muted));
}

fn draw_bass_booster_card_body(
    ui: &mut egui::Ui,
    cfg: &mut daw_core::BassBoosterConfig,
    slot_id: u32,
    state: &mut StudioState,
    theme: &StudioTheme,
) {
    ui.set_min_width(200.0);
    ui.horizontal(|ui| {
        labeled_knob(ui, ("bb_freq", slot_id), &mut cfg.freq_hz, 20.0..=400.0, 100.0, 30.0, theme.accent_primary, "Freq",
            false, true, format_hz, &mut state.hover_hint, theme);
        labeled_knob(ui, ("bb_gain", slot_id), &mut cfg.gain, 0.0..=10.0, 1.0, 30.0, theme.accent_secondary, "Gain",
            false, false, |v| format!("{v:.2}x"), &mut state.hover_hint, theme);
        labeled_knob(ui, ("bb_ratio", slot_id), &mut cfg.ratio, 0.1..=10.0, 2.0, 30.0, theme.accent_secondary, "Ratio",
            false, true, |v| format!("{v:.2}"), &mut state.hover_hint, theme);
    });
}

fn waveform_label(w: Waveform) -> &'static str {
    match w {
        Waveform::Sine => "Sine",
        Waveform::Triangle => "Triangle",
        Waveform::Saw => "Saw",
        Waveform::Square => "Square",
        Waveform::AnalogSaw => "Analog Saw",
        Waveform::Noise => "Noise",
    }
}

fn filter_label(f: FilterType) -> &'static str {
    match f {
        FilterType::LowPass => "LowPass",
        FilterType::HighPass => "HighPass",
        FilterType::BandPass => "BandPass",
    }
}

// ---------------------------------------------------------------------------------------------
// "Surprise me" sounds and drum kit styles (Loopwave)

/// Tiny xorshift for the dice buttons.
struct Dice(u64);

impl Dice {
    fn new(seed: f64) -> Self {
        Self((seed.to_bits() ^ 0x2545_F491_4F6C_DD1D).max(1))
    }
    /// Uniform in `0.0..1.0`.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[((self.next() * items.len() as f32) as usize).min(items.len() - 1)]
    }
}

/// A playable random subtractive patch: musical oscillator intervals, a filter that is never
/// fully shut and an envelope that is either plucky or sustained.
fn random_three_x(d: &mut Dice) -> ThreeXOscConfig {
    let waves = [Waveform::Saw, Waveform::AnalogSaw, Waveform::Square, Waveform::Triangle, Waveform::Sine];
    let intervals: [i8; 7] = [0, 0, 7, 12, -12, 12, 19];
    let mut cfg = ThreeXOscConfig::default();
    for (i, osc) in cfg.oscs.iter_mut().enumerate() {
        osc.waveform = d.pick(&waves);
        osc.coarse_semitones = if i == 0 { 0 } else { d.pick(&intervals) };
        osc.fine_cents = d.range(-12.0, 12.0) as i8;
        osc.stereo_detune = d.range(0.0, 0.4);
        osc.phase = d.next();
    }
    cfg.osc2_mix = d.range(0.2, 0.8);
    cfg.osc3_mix = d.range(0.0, 0.5);
    cfg.cutoff_hz = 300.0 * 2f32.powf(d.range(0.5, 5.0));
    cfg.resonance = d.range(0.05, 0.6);
    cfg.filter_type = FilterType::LowPass;
    cfg.dahdsr = random_env(d);
    cfg
}

fn random_fm(d: &mut Dice) -> FmSynthConfig {
    let ratios = [0.5, 1.0, 1.0, 2.0, 3.0, 3.5, 4.0, 7.0];
    FmSynthConfig {
        carrier_ratio: d.pick(&[1.0, 1.0, 2.0, 0.5]),
        mod_ratio: d.pick(&ratios),
        mod_index: d.range(0.4, 5.0),
        feedback: d.range(0.0, 0.3),
        mod_decay_s: d.range(0.08, 1.2),
        cutoff_hz: 800.0 * 2f32.powf(d.range(0.5, 3.8)),
        resonance: d.range(0.05, 0.4),
        dahdsr: random_env(d),
    }
}

fn random_env(d: &mut Dice) -> DahdsrConfig {
    let plucky = d.next() < 0.5;
    DahdsrConfig {
        delay_s: 0.0,
        attack_s: if plucky { d.range(0.001, 0.01) } else { d.range(0.005, 0.6) },
        hold_s: 0.0,
        decay_s: d.range(0.1, 1.2),
        sustain: if plucky { d.range(0.0, 0.3) } else { d.range(0.4, 0.9) },
        release_s: d.range(0.06, 0.9),
    }
}

/// Drum kit voicings applied to every pad at once (they keep the pads' own samples).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KitStyle {
    Classic,
    Boom808,
    Tight,
    LoFi,
}

impl KitStyle {
    const ALL: [KitStyle; 4] = [KitStyle::Classic, KitStyle::Boom808, KitStyle::Tight, KitStyle::LoFi];

    fn name(self) -> &'static str {
        match self {
            KitStyle::Classic => "Classic",
            KitStyle::Boom808 => "808 Boom",
            KitStyle::Tight => "Tight",
            KitStyle::LoFi => "Lo-fi",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            KitStyle::Classic => "The default kit",
            KitStyle::Boom808 => "Long, deep kick and toms",
            KitStyle::Tight => "Short, punchy and a little higher",
            KitStyle::LoFi => "Detuned, softer and darker",
        }
    }
}

fn apply_kit_style(cfg: &mut DrumKitConfig, style: KitStyle) {
    let defaults = DrumKitConfig::default();
    for (i, pad) in cfg.pads.iter_mut().enumerate() {
        let base = defaults.pads.get(i).unwrap_or(pad);
        let (mut tune, mut decay, mut level) = (0.0_f32, base.decay, base.level);
        let kind = pad.synth_voice;
        match style {
            KitStyle::Classic => {}
            KitStyle::Boom808 => match kind {
                DrumVoiceKind::Kick | DrumVoiceKind::Sub808 => {
                    tune = -4.0;
                    decay *= 2.3;
                    level = (level * 1.1).min(1.0);
                }
                DrumVoiceKind::Snare => {
                    tune = -2.0;
                    decay *= 1.2;
                }
                DrumVoiceKind::LowTom | DrumVoiceKind::MidTom | DrumVoiceKind::HighTom => {
                    tune = -3.0;
                    decay *= 1.8;
                }
                DrumVoiceKind::OpenHat => decay *= 1.4,
                _ => {}
            },
            KitStyle::Tight => {
                decay *= 0.6;
                match kind {
                    DrumVoiceKind::Kick => {
                        tune = 2.0;
                        decay = base.decay * 0.55;
                    }
                    DrumVoiceKind::Snare => tune = 3.0,
                    DrumVoiceKind::ClosedHat => decay = base.decay * 0.7,
                    _ => {}
                }
            }
            KitStyle::LoFi => {
                tune = -3.0;
                decay *= 0.85;
                level *= 0.9;
                match kind {
                    DrumVoiceKind::Kick => {
                        tune = -2.0;
                        decay = base.decay * 1.2;
                        level = base.level;
                    }
                    DrumVoiceKind::ClosedHat => level = base.level * 0.6,
                    DrumVoiceKind::Perc => level = base.level * 0.7,
                    DrumVoiceKind::Crash => level = base.level * 0.5,
                    _ => {}
                }
            }
        }
        pad.tune_semitones = tune;
        pad.decay = decay;
        pad.level = level;
    }
}

#[cfg(test)]
mod surprise_tests {
    use super::*;

    #[test]
    fn random_sounds_stay_in_range() {
        let mut d = Dice::new(12.5);
        for _ in 0..200 {
            let s = random_three_x(&mut d);
            assert!((300.0..=10_000.0).contains(&s.cutoff_hz));
            assert!(s.dahdsr.attack_s > 0.0 && s.dahdsr.release_s > 0.0);
            let f = random_fm(&mut d);
            assert!(f.mod_index > 0.0 && f.cutoff_hz >= 800.0);
        }
    }

    #[test]
    fn kit_styles_change_and_restore_the_kit() {
        let mut kit = DrumKitConfig::default();
        apply_kit_style(&mut kit, KitStyle::Boom808);
        assert!(kit.pads[0].decay > DrumKitConfig::default().pads[0].decay);
        apply_kit_style(&mut kit, KitStyle::Classic);
        assert_eq!(kit, DrumKitConfig::default());
    }

    #[test]
    fn eq_default_is_flat_bell_bands() {
        let cfg = ParametricEqConfig::default();
        assert!(cfg.bands.iter().all(|b| b.band_type == EqBandType::Bell && b.gain_db == 0.0));
        let dsp = build_dsp_eq(&cfg, 1.0, true);
        for hz in [20.0_f32, 60.0, 250.0, 1_000.0, 5_000.0, 20_000.0] {
            assert!(dsp.magnitude_response_db(hz, 48_000.0).abs() < 1e-4);
        }
    }

    #[test]
    fn eq_drag_inverse_places_composite_curve_at_target_for_all_band_types() {
        let cases: &[(EqBandType, f32, &[f32])] = &[
            (EqBandType::Bell, 650.0, &[-18.0, -9.0, 0.0, 6.0, 18.0]),
            (EqBandType::LowShelf, 140.0, &[-18.0, -7.5, 0.0, 8.0, 18.0]),
            (EqBandType::HighShelf, 4_200.0, &[-18.0, -6.0, 0.0, 9.5, 18.0]),
            (EqBandType::HighPass, 85.0, &[-13.0, -3.0, 0.0, 6.0, 14.0]),
            (EqBandType::LowPass, 6_000.0, &[-13.0, -3.0, 0.0, 6.0, 14.0]),
        ];

        for &(band_type, freq_hz, targets) in cases {
            for &target_db in targets {
                let mut cfg = ParametricEqConfig::default();
                cfg.bands[0].band_type = band_type;
                apply_eq_band_drag(&mut cfg, 0, freq_hz, target_db, 1.0);
                let dsp = build_dsp_eq(&cfg, 1.0, true);
                let actual = dsp.magnitude_response_db(cfg.bands[0].freq_hz, 48_000.0);
                assert!(
                    (actual - target_db).abs() < 0.15,
                    "solo {band_type:?} target {target_db} dB got {actual} dB (band={:?})",
                    cfg.bands[0]
                );
            }
        }

        // Crossed multi-band configuration (mirrors overlapping HP + shelves + bell scenario).
        let mut multi = ParametricEqConfig::default();
        multi.bands[0].band_type = EqBandType::HighPass;
        multi.bands[1].band_type = EqBandType::LowShelf;
        multi.bands[4].band_type = EqBandType::HighShelf;

        let drags = [
            (0, 55.0_f32, 0.0_f32),
            (1, 600.0, -4.0),
            (4, 170.0, 2.0),
            (2, 220.0, -3.0),
            (3, 5_500.0, -4.0),
        ];
        for (idx, freq, target) in drags {
            apply_eq_band_drag(&mut multi, idx, freq, target, 1.0);
            let dsp = build_dsp_eq(&multi, 1.0, true);
            let actual = dsp.magnitude_response_db(multi.bands[idx].freq_hz, 48_000.0);
            assert!(
                (actual - target).abs() < 0.15,
                "multi band {idx} at {freq} Hz target {target} dB got {actual} dB"
            );
        }
    }
}
