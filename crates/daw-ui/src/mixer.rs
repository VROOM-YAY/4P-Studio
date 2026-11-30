//! Zone 4 Tab 3 — Horizontal Docked Mixer Console (Master + 16 Insert Buses)
//! with FL exponential dB faders, 6-stop LED peak meters, sends, and inline FX slot controls.

use crate::state::{StudioState, StudioTab};
use crate::theme::{color32_from_core, format_db, tint, with_alpha, StudioTheme, CONTROL_H_SM};
use crate::widgets::{icon_button_flat, led_peak_meter, paint_icon, rotary_knob, toggle_badge, vertical_fader, Icon};
use daw_core::{vol_to_db, BusSend, Project, UndoStack, MAX_INSERT_BUSES};
use eframe::egui::{self, FontId, RichText, Stroke, Vec2};

pub fn show_mixer_console(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    active_tab: &mut StudioTab,
) {
    let theme = state.theme.clone();

    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 28.0;
        let bus_name = project
            .mixer_buses
            .get(state.selected_bus_idx)
            .map(|b| format!("Selected: Bus {} ({})", state.selected_bus_idx, b.name))
            .unwrap_or_default();
        ui.label(RichText::new(bus_name).size(12.0).color(theme.text_muted));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Edit effects").clicked() {
                *active_tab = StudioTab::InstrumentAndFxRack;
            }
        });
    });

    ui.separator();

    let bus_count = project.mixer_buses.len();
    egui::ScrollArea::both()
        .id_salt("mixer_console_h_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for bus_idx in 0..bus_count {
                    draw_mixer_strip(ui, project, undo, state, bus_idx, active_tab, &theme);
                }
            });
        });
}

fn draw_mixer_strip(
    ui: &mut egui::Ui,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
    bus_idx: usize,
    active_tab: &mut StudioTab,
    theme: &StudioTheme,
) {
    let selected = state.selected_bus_idx == bus_idx;
    let is_master = bus_idx == 0;
    let bus_color = color32_from_core(project.mixer_buses[bus_idx].color);
    let accent = if is_master {
        theme.accent_primary
    } else {
        bus_color
    };

    let bg = if selected {
        tint(theme.bg_surface, accent, 0.14)
    } else {
        theme.bg_panel
    };

    let strip_w = 122.0_f32;
    let inner_w = strip_w - 14.0;
    let frame_resp = egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(
            if selected { 1.5_f32 } else { 1.0_f32 },
            if selected { accent } else { theme.border_subtle },
        ))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
          ui.vertical(|ui| {
            ui.set_width(inner_w);
            ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
            ui.spacing_mut().interact_size.x = 30.0;

            // Top color strip & clickable bus name header
            let bus_label = if is_master {
                "MASTER".to_string()
            } else {
                format!("{bus_idx:02} {}", project.mixer_buses[bus_idx].name)
            };
            let hdr_btn = ui.add_sized(
                Vec2::new(inner_w, 20.0),
                egui::Button::new(
                    RichText::new(bus_label)
                        .size(12.0)
                        .strong()
                        .color(crate::theme::ON_ACCENT),
                )
                .fill(with_alpha(accent, if selected { 240 } else { 185 }))
                .corner_radius(3.0),
            );
            if hdr_btn.clicked() {
                state.selected_bus_idx = bus_idx;
            }
            if hdr_btn.double_clicked() {
                state.selected_bus_idx = bus_idx;
                *active_tab = StudioTab::InstrumentAndFxRack;
            }
            if !is_master {
                let current = project.mixer_buses[bus_idx].name.clone();
                hdr_btn.context_menu(|ui| {
                    if ui.button("Rename...").clicked() {
                        ui.close_menu();
                        state.begin_rename(crate::state::RenameTarget::Bus(bus_idx), &current);
                    }
                });
            }

            ui.add_space(4.0);

            // Pan + Stereo Separation rotary knobs
            let b_name = project.mixer_buses[bus_idx].name.clone();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(6.0);
                if rotary_knob(
                    ui,
                    ("mix_pan", bus_idx),
                    &mut project.mixer_buses[bus_idx].pan,
                    -1.0..=1.0,
                    0.0,
                    28.0,
                    theme.accent_secondary,
                    &format!("{b_name} Pan"),
                    true,
                    false,
                    |v| format!("{:.0}%", v * 100.0),
                    &mut state.hover_hint,
                    theme,
                )
                .changed
                {
                    state.mark_mutated();
                }

                if rotary_knob(
                    ui,
                    ("mix_sep", bus_idx),
                    &mut project.mixer_buses[bus_idx].stereo_separation,
                    -1.0..=1.0,
                    0.0,
                    28.0,
                    accent,
                    &format!("{b_name} Stereo Sep"),
                    true,
                    false,
                    |v| format!("{:+.0}%", v * 100.0),
                    &mut state.hover_hint,
                    theme,
                )
                .changed
                {
                    state.mark_mutated();
                }

                // Mute / Solo column
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let muted = project.mixer_buses[bus_idx].muted;
                    if toggle_badge(
                        ui,
                        "M",
                        muted,
                        theme.accent_primary,
                        Vec2::new(24.0, 20.0),
                        theme,
                    )
                    .clicked()
                    {
                        project.mixer_buses[bus_idx].muted = !muted;
                        state.mark_mutated();
                    }
                    if !is_master {
                        let solo = project.mixer_buses[bus_idx].solo;
                        if toggle_badge(
                            ui,
                            "S",
                            solo,
                            theme.accent_secondary,
                            Vec2::new(24.0, 20.0),
                            theme,
                        )
                        .clicked()
                        {
                            project.mixer_buses[bus_idx].solo = !solo;
                            state.mark_mutated();
                        }
                    }
                });
            });

            ui.add_space(4.0);

            // Vertical exponential dB fader + Dual 6-stop LED Peak Meter
            let peaks = state.meters.bus_peaks.get(bus_idx).copied().unwrap_or([0.0; 2]);
            let holds = state.meters.bus_holds.get(bus_idx).copied().unwrap_or([0.0; 2]);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(4.0);
                if vertical_fader(
                    ui,
                    &mut project.mixer_buses[bus_idx].volume,
                    0.0..=1.25,
                    1.0,
                    Vec2::new(56.0, 120.0),
                    accent,
                    &format!("{b_name} Fader"),
                    &mut state.hover_hint,
                    theme,
                )
                .changed
                {
                    state.mark_mutated();
                }

                led_peak_meter(
                    ui,
                    peaks[0],
                    peaks[1],
                    holds[0],
                    holds[1],
                    Vec2::new(30.0, 120.0),
                    theme,
                );
            });

            // Tabular monospace dB readout + GR badge
            let db_str = format_db(vol_to_db(project.mixer_buses[bus_idx].volume));
            let gr = state.meters.bus_fx_gr_db.get(bus_idx).copied().unwrap_or(0.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(db_str)
                        .font(FontId::monospace(11.5))
                        .color(theme.text_primary),
                );
                if gr > 0.1 {
                    ui.label(
                        RichText::new(format!("-{gr:.1}"))
                            .font(FontId::monospace(11.0))
                            .color(theme.accent_primary),
                    );
                }
            });

            ui.separator();

            // Compact Bus Sends (for Insert buses 1..=16)
            if !is_master {
                let mut remove_send: Option<usize> = None;
                let send_len = project.mixer_buses[bus_idx].sends.len();
                for s_idx in 0..send_len {
                    let target = project.mixer_buses[bus_idx].sends[s_idx].target_bus;
                    let target_name = project
                        .mixer_buses
                        .get(target)
                        .map(|b| b.name.clone())
                        .unwrap_or_else(|| "Aux".to_string());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let mut amt_pct = project.mixer_buses[bus_idx].sends[s_idx].amount * 100.0;
                        if ui
                            .add(
                                egui::DragValue::new(&mut amt_pct)
                                    .range(0.0..=100.0)
                                    .speed(1.0)
                                    .prefix(format!("to {target}: "))
                                    .suffix("%"),
                            )
                            .on_hover_text(format!("Send to {target_name}"))
                            .changed()
                        {
                            project.mixer_buses[bus_idx].sends[s_idx].amount =
                                (amt_pct / 100.0).clamp(0.0, 1.0);
                            state.mark_mutated();
                        }
                        if icon_button_flat(ui, Icon::Close, CONTROL_H_SM, &theme).on_hover_text("Remove send").clicked() {
                            remove_send = Some(s_idx);
                        }
                    });
                }
                if let Some(rm) = remove_send {
                    let before = project.clone();
                    project.mixer_buses[bus_idx].sends.remove(rm);
                    state.commit_if_changed(undo, &before, project);
                }

                ui.menu_button("+ Send", |ui| {
                    for target_idx in 1..=MAX_INSERT_BUSES.min(project.mixer_buses.len().saturating_sub(1)) {
                        if target_idx == bus_idx {
                            continue;
                        }
                        let tname = project.mixer_buses[target_idx].name.clone();
                        if ui.button(format!("{target_idx}: {tname}")).clicked() {
                            ui.close_menu();
                            let before = project.clone();
                            let exists = project.mixer_buses[bus_idx]
                                .sends
                                .iter()
                                .any(|s| s.target_bus == target_idx);
                            if !exists {
                                project.mixer_buses[bus_idx].sends.push(BusSend {
                                    target_bus: target_idx,
                                    amount: 0.25,
                                    pre_fader: false,
                                });
                            }
                            state.commit_if_changed(undo, &before, project);
                        }
                    }
                });
            }

            ui.separator();

            // Stacked FX Slot pills (inline Bypass + Mix drag + click to open in FX Rack)
            let slot_count = project.mixer_buses[bus_idx].fx_chain.len();
            for slot in project.mixer_buses[bus_idx].fx_chain.iter_mut().take(slot_count) {
                let slot_id = slot.id;
                let mut enabled = slot.enabled;
                let slot_name = slot.name.clone();
                let mut mix_pct = slot.mix * 100.0;
                let mut changed_slot = false;

                egui::Frame::new()
                    .fill(if enabled {
                        theme.bg_surface
                    } else {
                        theme.bg_canvas
                    })
                    .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::symmetric(4, 2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.spacing_mut().interact_size.y = 24.0;
                            let led_col = if enabled {
                                theme.accent_secondary
                            } else {
                                theme.text_muted
                            };
                            let (led_rect, led_resp) = ui.allocate_exact_size(Vec2::new(12.0, 24.0), egui::Sense::click());
                            paint_icon(ui.painter(), led_rect, Icon::Dot, led_col);
                            if led_resp
                                .on_hover_text("Bypass / Enable FX slot")
                                .clicked()
                            {
                                enabled = !enabled;
                                changed_slot = true;
                            }

                            let short = short_fx_name(&slot_name);
                            if ui
                                .add_sized(
                                    Vec2::new(inner_w - 70.0, 24.0),
                                    egui::Button::new(
                                        RichText::new(short)
                                            .size(11.0)
                                            .color(if enabled {
                                                theme.text_primary
                                            } else {
                                                theme.text_muted
                                            }),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text(format!("{slot_name} — click to edit in FX Rack"))
                                .clicked()
                            {
                                state.selected_bus_idx = bus_idx;
                                state.selected_fx_slot_id = Some(slot_id);
                                *active_tab = StudioTab::InstrumentAndFxRack;
                            }

                            if ui
                                .add(
                                    egui::DragValue::new(&mut mix_pct)
                                        .range(0.0..=100.0)
                                        .speed(1.0)
                                        .fixed_decimals(0)
                                        .suffix("%"),
                                )
                                .on_hover_text("Wet/Dry Mix")
                                .changed()
                            {
                                changed_slot = true;
                            }
                        });
                    });

                if changed_slot {
                    slot.enabled = enabled;
                    slot.mix = (mix_pct / 100.0).clamp(0.0, 1.0);
                    state.mark_mutated();
                }
            }

            if slot_count < 8 {
                ui.menu_button("+ FX", |ui| {
                    for fx_name in daw_core::FxConfig::ALL_NAMES {
                        if ui.button(fx_name).clicked() {
                            ui.close_menu();
                            let fx = StudioState::default_fx_for(fx_name);
                            state.insert_fx_on_bus(project, undo, bus_idx, fx);
                        }
                    }
                });
            }
          });
        });

    // Clicking anywhere on a strip selects it without stealing the click from its controls.
    if ui.rect_contains_pointer(frame_resp.response.rect)
        && ui.input(|i| i.pointer.primary_pressed())
    {
        state.selected_bus_idx = bus_idx;
    }
}

fn short_fx_name(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.contains("eq") {
        "PEQ"
    } else if lower.contains("comp") || lower.contains("limit") {
        "Comp"
    } else if lower.contains("delay") {
        "Delay"
    } else if lower.contains("reverb") {
        "Verb"
    } else if lower.contains("sat") {
        "Sat"
    } else if lower.contains("crush") {
        "Crush"
    } else if lower.contains("flang") {
        "Flang"
    } else if lower.contains("enhanc") {
        "Wide"
    } else if lower.contains("bass") {
        "Bass"
    } else {
        "FX"
    }
}
