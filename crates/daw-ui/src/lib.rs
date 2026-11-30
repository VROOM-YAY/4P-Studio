//! Pure-Rust dark studio UI (`egui`/`eframe`) wired to `daw-core`, `daw-dsp`, and `daw-audio`.
//!
//! Layout: top bar (file, transport, save / export), optional library on the left, the
//! arrangement timeline in the middle, a collapsible editor panel at the bottom and a thin
//! status bar underneath.

pub mod browser;
pub mod drum_grid;
pub mod fx_rack;
pub mod mixer;
pub mod piano_roll;
pub mod playlist;
pub mod project_io;
pub mod record;
pub mod state;
pub mod step_seq;
pub mod theme;
pub mod transport;
pub mod widgets;

pub use state::StudioTab;

use crate::project_io::{
    import_fl_path, import_midi_path, load_settings, perform_redo, perform_undo, request_action,
    save_project, save_project_as, save_settings, Settings, PLAYBACK_LOCK_MESSAGE,
};
use crate::state::{PendingAction, RecordingNote, RenameTarget, StudioState, UiAudioAction};
use crate::theme::{apply_studio_theme, bold, install_studio_fonts, with_alpha, StudioTheme};
use crate::transport::{
    show_dialogs, show_status_bar, show_transport_bar, toggle_playback,
    TransportFileCommand,
};
use crate::widgets::{icon_button, toggle_badge, Icon};
use daw_audio::{render_project_to_wav, AudioEngineHandle, EngineCommand};
use daw_core::{ClipKind, EditTool, Project, UndoStack, WavExportConfig};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke, Vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// Time between animation frames while the transport runs or the pointer is held (~30 fps).
/// The playhead and meters are the only things moving, and every extra frame re-lays-out and
/// re-tessellates the whole window, so this is the main lever on UI CPU use.
const PLAY_FRAME: Duration = Duration::from_millis(30);
/// Time between frames while only the meters are still falling back after a stop (~20 fps).
const METER_FRAME: Duration = Duration::from_millis(48);
/// Time between frames while the window is not focused (~10 fps) or minimized (~2 fps).
const BACKGROUND_FRAME: Duration = Duration::from_millis(100);
const MINIMIZED_FRAME: Duration = Duration::from_millis(500);
/// Shortest time between two frames of any kind (~60 fps). Input-driven redraws (a pointer
/// moving over the window) would otherwise run at the monitor's refresh rate.
const MIN_FRAME: Duration = Duration::from_micros(16_000);
/// Slowest the playback animation is allowed to get on a machine that cannot afford more
/// (~15 fps), and the share of one CPU core the UI thread may spend on animation frames.
const SLOWEST_PLAY_FRAME: Duration = Duration::from_millis(66);
const UI_THREAD_BUDGET: f64 = 0.25;

/// CPU time used so far by the calling thread, in seconds.
#[cfg(windows)]
fn thread_cpu_seconds() -> Option<f64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> isize;
        fn GetThreadTimes(
            thread: isize,
            creation: *mut u64,
            exit: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
    }
    let (mut creation, mut exit, mut kernel, mut user) = (0_u64, 0_u64, 0_u64, 0_u64);
    // SAFETY: plain Win32 call writing four FILETIME-sized (64-bit) out-parameters.
    let ok = unsafe {
        GetThreadTimes(GetCurrentThread(), &mut creation, &mut exit, &mut kernel, &mut user)
    };
    (ok != 0).then(|| (kernel + user) as f64 * 1.0e-7)
}

#[cfg(not(windows))]
fn thread_cpu_seconds() -> Option<f64> {
    None
}

/// Measures what a frame really costs the UI thread (layout, tessellation, the graphics
/// driver's buffer swap...) and derives the playback animation interval from it, so a slow
/// machine automatically trades frame rate for CPU instead of pinning a core.
struct FramePacer {
    last_frame_start: Option<std::time::Instant>,
    window_start: std::time::Instant,
    window_cpu: Option<f64>,
    window_frames: u32,
    /// Smoothed CPU seconds per frame; `0.0` until first measured.
    frame_cost: f64,
}

impl FramePacer {
    fn new() -> Self {
        Self {
            last_frame_start: None,
            window_start: std::time::Instant::now(),
            window_cpu: None,
            window_frames: 0,
            frame_cost: 0.0,
        }
    }

    /// Call at the start of every frame: enforces [`MIN_FRAME`] and updates the cost estimate.
    fn begin_frame(&mut self) {
        if let Some(prev) = self.last_frame_start {
            let since = prev.elapsed();
            if since < MIN_FRAME {
                std::thread::sleep(MIN_FRAME - since);
            }
        }
        self.last_frame_start = Some(std::time::Instant::now());

        // Thread times tick coarsely (~16 ms), so average over a window of many frames.
        self.window_frames += 1;
        if self.window_start.elapsed() >= Duration::from_millis(1500) && self.window_frames >= 8 {
            let cpu = thread_cpu_seconds();
            if let (Some(now), Some(before)) = (cpu, self.window_cpu) {
                let cost = ((now - before) / f64::from(self.window_frames)).clamp(0.0, 0.25);
                self.frame_cost = if self.frame_cost == 0.0 {
                    cost
                } else {
                    self.frame_cost * 0.6 + cost * 0.4
                };
            }
            self.window_cpu = cpu;
            self.window_frames = 0;
            self.window_start = std::time::Instant::now();
        } else if self.window_cpu.is_none() {
            self.window_cpu = thread_cpu_seconds();
            self.window_frames = 0;
            self.window_start = std::time::Instant::now();
        }
    }

    /// Interval between playback animation frames that keeps the UI thread inside its budget.
    fn play_frame(&self) -> Duration {
        Duration::from_secs_f64(self.frame_cost / UI_THREAD_BUDGET).clamp(PLAY_FRAME, SLOWEST_PLAY_FRAME)
    }
}

/// Asks for one more frame `after` from now.
///
/// egui subtracts its predicted frame time (1/60 s) from every delayed repaint request, so a
/// delay of one frame or less - the old 16 ms - meant "repaint right away" and the window was
/// redrawn at the monitor's full refresh rate (144 fps on a 144 Hz panel). Adding the
/// prediction back makes the delay mean what it says.
pub(crate) fn repaint_in(ctx: &egui::Context, after: Duration) {
    let predicted = ctx.input(|i| i.predicted_dt).clamp(0.0, 0.1);
    ctx.request_repaint_after(after + Duration::from_secs_f32(predicted));
}

const DEFAULT_DOCK_HEIGHT: f32 = 360.0;
const MIN_DOCK_HEIGHT: f32 = 150.0;
const COLLAPSED_DOCK_HEIGHT: f32 = 44.0;
const DOCK_CTRL_H: f32 = 28.0;

/// Computer keys that play notes when "Typing keys" is on: `(key, semitones above C)`.
const TYPING_KEYS: [(egui::Key, i16); 17] = [
    (egui::Key::A, 0),
    (egui::Key::W, 1),
    (egui::Key::S, 2),
    (egui::Key::E, 3),
    (egui::Key::D, 4),
    (egui::Key::F, 5),
    (egui::Key::T, 6),
    (egui::Key::G, 7),
    (egui::Key::Y, 8),
    (egui::Key::H, 9),
    (egui::Key::U, 10),
    (egui::Key::J, 11),
    (egui::Key::K, 12),
    (egui::Key::O, 13),
    (egui::Key::L, 14),
    (egui::Key::P, 15),
    (egui::Key::Semicolon, 16),
];

/// Home-row keys that trigger drum pads when a drum kit is selected, and the pads they play:
/// kick, snare, clap, closed hat, open hat, rim, low tom, mid tom, crash, perc.
const DRUM_KEYS: [egui::Key; 10] = [
    egui::Key::A,
    egui::Key::S,
    egui::Key::D,
    egui::Key::F,
    egui::Key::G,
    egui::Key::H,
    egui::Key::J,
    egui::Key::K,
    egui::Key::L,
    egui::Key::Semicolon,
];
const DRUM_KEY_NOTES: [u8; 10] = [36, 38, 39, 42, 46, 37, 41, 45, 49, 50];

/// Main `eframe::App` studio shell.
pub struct DawStudioApp {
    pub active_tab: StudioTab,
    pub active_tool: EditTool,
    pub browser_open: bool,
    pub dock_open: bool,
    pub playing: bool,
    pub audio_device_name: Option<String>,
    pub project: Project,
    pub undo: UndoStack,
    pub state: StudioState,
    audio: AudioEngineHandle,
    applied_theme_key: (String, Color32, Color32),
    transport_override_until: f64,
    /// Height of the bottom editor panel. Only the user's drag changes it.
    dock_height: f32,
    /// Notes held down through the typing keyboard: `(key, channel_id, pitch)`.
    typed_notes: Vec<(egui::Key, u32, u8)>,
    window_title: String,
    dark_titlebar_set: bool,
    /// False in tests and other embedders that must not touch the user's settings file.
    persist_settings: bool,
    /// The first-launch welcome has been shown (saved in the settings file).
    welcomed: bool,
    /// Last status message seen, so a new one pops up as a toast.
    last_status: String,
    /// Frame-rate limiter and adaptive playback animation rate.
    pacer: FramePacer,
}

impl DawStudioApp {
    /// Initializes the studio shell with `Project::default()`.
    pub fn new(audio: AudioEngineHandle, audio_device_name: Option<String>) -> Self {
        Self::build(Project::default(), audio, audio_device_name, None, Settings::default(), false)
    }

    /// Initializes the studio shell with an explicit `Project` and optional audio status
    /// banner, restoring the user's saved preferences.
    pub fn with_project(
        project: Project,
        audio: AudioEngineHandle,
        audio_device_name: Option<String>,
        audio_status: Option<String>,
    ) -> Self {
        Self::build(project, audio, audio_device_name, audio_status, load_settings(), true)
    }

    fn build(
        project: Project,
        mut audio: AudioEngineHandle,
        audio_device_name: Option<String>,
        audio_status: Option<String>,
        settings: Settings,
        persist_settings: bool,
    ) -> Self {
        let mut state = StudioState::from_project(&project);
        state.sync_project_audio_assets(&project);
        state.recent_projects = settings.recent_projects.clone();
        state.metronome_enabled = settings.metronome;
        state.lock_while_playing = settings.lock_while_playing;
        if let Some([r, g, b]) = settings.accent {
            state.accent = settings.accent;
            state.theme.accent_primary = Color32::from_rgb(r, g, b);
        }
        if !settings.welcomed && persist_settings {
            state.toast("Welcome to 4P Studio. Press Space to play, ? for shortcuts, R to record");
        }

        if !audio.is_live() {
            if let Some(status) = audio_status {
                state.status_message = status;
            }
        } else {
            state.status_message = "Ready. Press Space to play.".to_string();
        }

        let _ = audio.send_command(EngineCommand::SyncProject(Box::new(project.clone())));
        let _ = audio.send_command(EngineCommand::SetActivePattern(state.active_pattern_id));
        let _ = audio.send_command(EngineCommand::SetBpm(project.bpm));
        let _ = audio.send_command(EngineCommand::SetSwing(project.swing));
        let _ = audio.send_command(EngineCommand::SetTransportMode(project.transport_mode));
        let _ = audio.send_command(EngineCommand::SetLoop {
            enabled: state.loop_enabled,
            start_tick: state.loop_start_tick,
            end_tick: state.loop_end_tick,
        });
        let _ = audio.send_command(EngineCommand::SetMetronome(state.metronome_enabled));
        state.project_dirty_audio = false;

        let default_theme = StudioTheme::dark_default();
        let applied_theme_key = (
            default_theme.name.clone(),
            default_theme.bg_canvas,
            default_theme.accent_primary,
        );
        let initial_status = state.status_message.clone();

        Self {
            active_tab: StudioTab::StepSequencer,
            active_tool: EditTool::Draw,
            browser_open: settings.browser_open,
            dock_open: settings.dock_open,
            playing: false,
            audio_device_name,
            project,
            undo: UndoStack::new(),
            state,
            audio,
            applied_theme_key,
            transport_override_until: 0.0,
            dock_height: settings.dock_height.max(MIN_DOCK_HEIGHT),
            typed_notes: Vec::new(),
            window_title: String::new(),
            dark_titlebar_set: false,
            persist_settings,
            welcomed: settings.welcomed || persist_settings,
            last_status: initial_status,
            pacer: FramePacer::new(),
        }
    }

    /// Installs the fonts and applies the default dark palette to `ctx`.
    pub fn configure_dark_theme(ctx: &egui::Context) {
        install_studio_fonts(ctx);
        apply_studio_theme(ctx, &StudioTheme::dark_default());
    }

    fn current_settings(&self) -> Settings {
        Settings {
            recent_projects: self.state.recent_projects.clone(),
            browser_open: self.browser_open,
            dock_open: self.dock_open,
            dock_height: self.dock_height,
            metronome: self.state.metronome_enabled,
            lock_while_playing: self.state.lock_while_playing,
            accent: self.state.accent,
            welcomed: self.welcomed,
        }
    }

    fn drain_audio_meters(&mut self, ctx: &egui::Context) {
        let mut latest = None;
        while let Some(snap) = self.audio.latest_meter() {
            latest = Some(snap);
        }

        let now = ctx.input(|i| i.time);
        if let Some(snap) = latest {
            self.state.meters.master_peak_l = snap.master_peak_l;
            self.state.meters.master_peak_r = snap.master_peak_r;
            for bus in 0..self.state.meters.bus_peaks.len().min(snap.bus_peaks.len()) {
                self.state.meters.bus_peaks[bus] = snap.bus_peaks[bus];
                self.state.meters.bus_fx_gr_db[bus] = snap.bus_fx_gr_db[bus];
            }
            self.state.meters.playhead_ticks = snap.playhead_ticks;
            self.state.meters.playing = snap.playing;
            self.state.meters.cpu_load = snap.cpu_load;
            self.state.meters.sample_rate = snap.sample_rate;
            self.state.meters.active_voices = snap.active_voices;

            if now >= self.transport_override_until {
                self.playing = snap.playing;
            }
        }

        let dt = ctx.input(|i| i.stable_dt.min(0.1));
        self.state.meters.decay_holds(dt);
    }

    fn flush_audio_actions(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let actions = std::mem::take(&mut self.state.pending_actions);
        for action in actions {
            let cmd = match action {
                UiAudioAction::Play => {
                    self.playing = true;
                    self.transport_override_until = now + 0.12;
                    EngineCommand::Play
                }
                UiAudioAction::Pause => {
                    self.playing = false;
                    self.transport_override_until = now + 0.12;
                    EngineCommand::Pause
                }
                UiAudioAction::Stop => {
                    self.playing = false;
                    self.state.meters.playhead_ticks = 0.0;
                    self.transport_override_until = now + 0.12;
                    EngineCommand::Stop
                }
                UiAudioAction::SeekTicks(t) => {
                    self.state.meters.playhead_ticks = t.max(0.0);
                    EngineCommand::SeekTicks(t)
                }
                UiAudioAction::SetBpm(bpm) => EngineCommand::SetBpm(bpm),
                UiAudioAction::SetSwing(swing) => EngineCommand::SetSwing(swing),
                UiAudioAction::SetTransportMode(mode) => EngineCommand::SetTransportMode(mode),
                UiAudioAction::SetActivePattern(id) => EngineCommand::SetActivePattern(id),
                UiAudioAction::SetLoop {
                    enabled,
                    start_tick,
                    end_tick,
                } => EngineCommand::SetLoop {
                    enabled,
                    start_tick,
                    end_tick,
                },
                UiAudioAction::SetMetronome(enabled) => EngineCommand::SetMetronome(enabled),
                UiAudioAction::TriggerNote {
                    channel_id,
                    pitch,
                    velocity,
                    pan,
                } => EngineCommand::TriggerNote {
                    channel_id,
                    pitch,
                    velocity,
                    pan,
                },
                UiAudioAction::ReleaseNote { channel_id, pitch } => {
                    EngineCommand::ReleaseNote { channel_id, pitch }
                }
                UiAudioAction::TriggerDrumPad {
                    channel_id,
                    pad_idx,
                    velocity,
                } => EngineCommand::TriggerDrumPad {
                    channel_id,
                    pad_idx,
                    velocity,
                },
                UiAudioAction::PreviewSample {
                    sample_rate,
                    samples,
                } => EngineCommand::PreviewSample {
                    sample_rate,
                    samples,
                },
                UiAudioAction::SetSamplerAudio {
                    channel_id,
                    sample_rate,
                    samples,
                } => EngineCommand::SetSamplerAudio {
                    channel_id,
                    sample_rate,
                    samples,
                },
                UiAudioAction::SetDrumPadAudio {
                    channel_id,
                    pad_idx,
                    sample_rate,
                    samples,
                } => EngineCommand::SetDrumPadAudio {
                    channel_id,
                    pad_idx,
                    sample_rate,
                    samples,
                },
                UiAudioAction::SetAudioClip {
                    path,
                    sample_rate,
                    samples,
                } => EngineCommand::SetAudioClip {
                    path,
                    sample_rate,
                    samples,
                },
                UiAudioAction::StopAllNotes => EngineCommand::StopAllNotes,
            };
            let _ = self.audio.send_command(cmd);
        }

        if self.state.project_dirty_audio
            && self
                .audio
                .send_command(EngineCommand::SyncProject(Box::new(self.project.clone())))
                .is_ok()
        {
            self.state.project_dirty_audio = false;
        }
    }

    /// Sends the note-offs for preview notes whose time is up.
    fn release_finished_auditions(&mut self, ctx: &egui::Context) {
        if self.state.auditions.is_empty() {
            return;
        }
        let now = self.state.now;
        let held = self.state.held_key;
        let mut still_waiting = Vec::new();
        for (channel_id, pitch, release_at) in std::mem::take(&mut self.state.auditions) {
            if release_at > now {
                still_waiting.push((channel_id, pitch, release_at));
            } else if held != Some((channel_id, pitch))
                && !self.typed_notes.iter().any(|(_, ch, p)| *ch == channel_id && *p == pitch)
            {
                let _ = self.audio.send_command(EngineCommand::ReleaseNote { channel_id, pitch });
            }
        }
        self.state.auditions = still_waiting;
        // Wake up exactly when the next preview note has to be released.
        if let Some(next) = self.state.auditions.iter().map(|a| a.2).reduce(f64::min) {
            repaint_in(ctx, Duration::from_secs_f64((next - now).clamp(0.005, 10.0)));
        }
    }

    fn release_typed_notes(&mut self) {
        for (_, channel_id, pitch) in std::mem::take(&mut self.typed_notes) {
            self.state.push_action(UiAudioAction::ReleaseNote { channel_id, pitch });
        }
        self.finish_held_recording();
    }

    /// True while played notes are being written into the song.
    fn recording_live(&self) -> bool {
        self.state.rec_armed && self.playing && !self.state.lock_while_playing
    }

    /// Writes notes still held down (keys up after playback stopped, focus lost...).
    fn finish_held_recording(&mut self) {
        for rn in std::mem::take(&mut self.state.rec_held) {
            let end = rn.start_ticks + 1.0;
            record::commit_note(&mut self.project, &mut self.undo, &mut self.state, rn, end);
        }
    }

    /// Plays the selected instrument from the computer keyboard. Drum kits get one pad per key
    /// on the home row (A S D F G H J K L ;), Shift for a soft hit. While recording, every
    /// note played is written into the pattern under the playhead.
    fn handle_typing_keys(&mut self, ctx: &egui::Context) {
        if !self.state.typing_keys || ctx.wants_keyboard_input() {
            self.release_typed_notes();
            return;
        }
        if !self.playing && !self.state.rec_held.is_empty() {
            self.finish_held_recording();
        }
        let channel_id = self.state.selected_channel_id;
        let pan = self.project.channel_by_id(channel_id).map(|c| c.pan).unwrap_or(0.0);
        let drum_kit = matches!(
            self.project.channel_by_id(channel_id).map(|c| &c.instrument),
            Some(daw_core::InstrumentConfig::DrumKit(_))
        );
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            let egui::Event::Key { key, pressed, repeat, modifiers, .. } = event else {
                continue;
            };
            if modifiers.ctrl || modifiers.command || modifiers.alt {
                continue;
            }
            if pressed && !repeat {
                if key == egui::Key::Z {
                    self.state.typing_octave = (self.state.typing_octave - 1).max(-3);
                    self.state.status_message = format!("Typing keys octave {:+}", self.state.typing_octave);
                } else if key == egui::Key::X {
                    self.state.typing_octave = (self.state.typing_octave + 1).min(3);
                    self.state.status_message = format!("Typing keys octave {:+}", self.state.typing_octave);
                }
            }
            let pitch = if drum_kit {
                let Some(idx) = DRUM_KEYS.iter().position(|k| *k == key) else {
                    continue;
                };
                DRUM_KEY_NOTES[idx]
            } else {
                let Some((_, semis)) = TYPING_KEYS.iter().find(|(k, _)| *k == key) else {
                    continue;
                };
                (60 + i16::from(self.state.typing_octave) * 12 + semis).clamp(0, 127) as u8
            };
            let key_id = key as u64;
            if pressed && !repeat {
                if !self.typed_notes.iter().any(|(k, _, _)| *k == key) {
                    let velocity = if modifiers.shift { 64 } else { 104 };
                    self.typed_notes.push((key, channel_id, pitch));
                    self.state.push_action(UiAudioAction::TriggerNote {
                        channel_id,
                        pitch,
                        velocity,
                        pan,
                    });
                    if self.recording_live() {
                        self.state.rec_held.push(RecordingNote {
                            key_id,
                            channel_id,
                            pitch,
                            velocity,
                            start_ticks: self.state.meters.playhead_ticks,
                        });
                    }
                }
            } else if !pressed {
                if let Some(pos) = self.typed_notes.iter().position(|(k, _, _)| *k == key) {
                    let (_, ch, pitch) = self.typed_notes.remove(pos);
                    self.state.push_action(UiAudioAction::ReleaseNote { channel_id: ch, pitch });
                }
                if let Some(pos) = self.state.rec_held.iter().position(|r| r.key_id == key_id) {
                    let rn = self.state.rec_held.remove(pos);
                    // Drum hits are one grid step long whatever the key's hold time.
                    let end = if drum_kit { rn.start_ticks + 1.0 } else { self.state.meters.playhead_ticks };
                    record::commit_note(&mut self.project, &mut self.undo, &mut self.state, rn, end);
                }
            }
        }
    }

    fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        let wants_kb = ctx.wants_keyboard_input();
        if self.state.rename.is_some() || self.state.pending_action.is_some() {
            return;
        }
        let (ctrl, shift) = ctx.input(|i| (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift));
        let pressed = |key: egui::Key| ctx.input(|i| i.key_pressed(key));

        if ctrl && !shift && pressed(egui::Key::Z) {
            perform_undo(&mut self.project, &mut self.undo, &mut self.state);
            return;
        }
        if ctrl && (pressed(egui::Key::Y) || (shift && pressed(egui::Key::Z))) {
            perform_redo(&mut self.project, &mut self.undo, &mut self.state);
            return;
        }
        if ctrl && pressed(egui::Key::S) {
            if shift {
                save_project_as(&self.project, &mut self.state);
            } else {
                save_project(&self.project, &mut self.state);
            }
            return;
        }
        if ctrl && pressed(egui::Key::O) {
            request_action(PendingAction::OpenDialog, &mut self.project, &mut self.undo, &mut self.state);
            return;
        }
        if ctrl && pressed(egui::Key::N) {
            self.state.show_templates = true;            return;
        }
        if ctrl && pressed(egui::Key::E) {
            self.export_wav_dialog();
            return;
        }
        if ctrl && !shift && pressed(egui::Key::I) {
            // Audacity: Split at the playhead.
            self.state.split_at_playhead(&mut self.project, &mut self.undo);
            return;
        }
        if ctrl && !shift && pressed(egui::Key::F) {
            // Audacity: Zoom to fit the whole project.
            self.state.playlist_fit_request = true;
            return;
        }
        if pressed(egui::Key::F1) {
            self.state.show_shortcuts = !self.state.show_shortcuts;
        }

        if wants_kb || ctrl {
            return;
        }

        let question = ctx.input(|i| {
            i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
        });
        if question {
            self.state.show_shortcuts = !self.state.show_shortcuts;
        }
        if pressed(egui::Key::R) {
            record::toggle_record(&mut self.state);
        }
        if pressed(egui::Key::Space) {
            toggle_playback(&mut self.state, &mut self.playing);
        }
        if pressed(egui::Key::Home) {
            self.state.meters.playhead_ticks = 0.0;
            self.state.push_action(UiAudioAction::SeekTicks(0.0));
        }
        if pressed(egui::Key::B) || pressed(egui::Key::F8) {
            self.browser_open = !self.browser_open;
        }
        if pressed(egui::Key::M) && !self.state.typing_keys {
            let tick = self.state.meters.playhead_ticks.max(0.0) as u32;
            self.state.add_marker_at(&mut self.project, &mut self.undo, tick);
        }
        if pressed(egui::Key::OpenBracket) {
            self.state.jump_to_marker(&self.project, false);
        }
        if pressed(egui::Key::CloseBracket) {
            self.state.jump_to_marker(&self.project, true);
        }
        for (key, tab) in [
            (egui::Key::F6, StudioTab::StepSequencer),
            (egui::Key::F7, StudioTab::PianoRoll),
            (egui::Key::F9, StudioTab::MixerConsole),
            (egui::Key::F10, StudioTab::InstrumentAndFxRack),
        ] {
            if pressed(key) {
                self.active_tab = tab;
                self.dock_open = true;
            }
        }
        for (key, tool) in [
            (egui::Key::Num1, EditTool::Draw),
            (egui::Key::Num2, EditTool::Erase),
            (egui::Key::Num3, EditTool::Slice),
            (egui::Key::Num4, EditTool::Select),
        ] {
            if pressed(key) {
                self.active_tool = tool;
            }
        }
    }

    /// Files dragged onto the window: projects open, FL files import, WAVs become audio clips.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<std::path::PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        for path in dropped {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "json" => request_action(
                    PendingAction::OpenPath(path),
                    &mut self.project,
                    &mut self.undo,
                    &mut self.state,
                ),
                "flp" | "fsc" => import_fl_path(&path, &mut self.project, &mut self.undo, &mut self.state),
                "mid" | "midi" => import_midi_path(&path, &mut self.project, &mut self.undo, &mut self.state),
                "flstheme" => {
                    if let Err(err) = self.state.import_fl_theme_file(&path) {
                        self.state.status_message = err;
                    }
                }
                "wav" => match self.state.load_wav_file(&path) {
                    Ok(key) => {
                        if let Some(asset) = self.state.loaded_samples.get(&key).cloned() {
                            let beats = (asset.duration_secs * (self.project.bpm / 60.0)).max(1.0);
                            let len_ticks = (beats * f32::from(self.project.ppq.max(1))).round() as u32;
                            let start = self
                                .project
                                .snap
                                .snap_tick(self.state.meters.playhead_ticks.max(0.0) as u32, self.project.ppq);
                            let track_idx = self
                                .state
                                .selected_track_idx
                                .min(self.project.tracks.len().saturating_sub(1));
                            self.state.add_playlist_clip(
                                &mut self.project,
                                &mut self.undo,
                                track_idx,
                                start,
                                len_ticks,
                                ClipKind::audio(asset.path.clone()),
                            );
                            self.state.status_message = format!("Added '{}' to the timeline", asset.name);
                        }
                    }
                    Err(err) => self.state.status_message = err,
                },
                _ => {
                    self.state.status_message =
                        "That file type is not supported. Drop a project, a WAV, a MIDI or an FL Studio file.".to_string();
                }
            }
        }
    }

    fn export_wav_dialog(&mut self) {
        let default_name = format!("{}.wav", self.state.project_display_name(&self.project));
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV Audio (24-bit PCM)", &["wav"])
            .set_file_name(default_name)
            .save_file()
        else {
            return;
        };

        let sample_map = self
            .state
            .loaded_samples
            .iter()
            .map(|(k, v)| (k.clone(), (v.sample_rate, Arc::clone(&v.samples))))
            .collect::<HashMap<_, _>>();

        let cfg = WavExportConfig {
            sample_rate: self.audio.sample_rate().max(48_000),
            channels: 2,
            bits_per_sample: 24,
        };

        match render_project_to_wav(&self.project, &path, cfg, &sample_map) {
            Ok(()) => {
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("export.wav");
                self.state.status_message = format!("Exported '{fname}'");
            }
            Err(err) => {
                self.state.status_message = format!("Export failed: {err}");
            }
        }
    }

    /// Rolls back any project change made during a frame that started with playback running.
    /// The transport mode (Pattern / Song) and the snap grid are playback / view controls and
    /// stay changeable; replacing the whole project (new, open, import) is let through too.
    fn enforce_edit_lock(&mut self, mut guard: Project, dirty: bool, unsaved: bool) {
        if self.state.project_replaced {
            return;
        }
        guard.transport_mode = self.project.transport_mode;
        guard.snap = self.project.snap;
        if guard == self.project {
            return;
        }
        self.project = guard;
        self.state.project_dirty_audio = dirty;
        self.state.unsaved_changes = unsaved;
        // Drop engine updates that belonged to the rejected edit and re-sync what panels may
        // already have sent (tempo, swing, active pattern).
        self.state
            .pending_actions
            .retain(|a| !matches!(a, UiAudioAction::SetBpm(_) | UiAudioAction::SetSwing(_)));
        self.state.ensure_valid_selection(&self.project);
        self.state.push_action(UiAudioAction::SetBpm(self.project.bpm));
        self.state.push_action(UiAudioAction::SetSwing(self.project.swing));
        self.state.push_action(UiAudioAction::SetActivePattern(self.state.active_pattern_id));
        self.state.status_message = PLAYBACK_LOCK_MESSAGE.to_string();
    }

    /// Floating message centred above the bottom panel; fades out after a couple of seconds.
    fn show_toast(&mut self, ctx: &egui::Context, bottom_offset: f32) {
        const SHOW_FOR: f64 = 2.6;
        let Some((text, at)) = self.state.toast.clone() else {
            return;
        };
        let age = self.state.now - at;
        if age > SHOW_FOR || age < 0.0 {
            self.state.toast = None;
            return;
        }
        let fade_in = (age / 0.12).clamp(0.0, 1.0) as f32;
        let fade_out = ((SHOW_FOR - age) / 0.35).clamp(0.0, 1.0) as f32;
        let theme = &self.state.theme;
        egui::Area::new(egui::Id::new("studio_toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -bottom_offset + (1.0 - fade_in) * 8.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(fade_in * fade_out);
                egui::Frame::new()
                    .fill(theme.bg_surface_alt)
                    .stroke(Stroke::new(1.0_f32, theme.border_subtle))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_black_alpha(110),
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.label(RichText::new(text).font(bold(13.5)).color(theme.text_primary));
                    });
            });
        // Animate only while fading; in between, sleep until the fade-out starts.
        const FADE_OUT: f64 = 0.35;
        if age < 0.12 || age >= SHOW_FOR - FADE_OUT {
            repaint_in(ctx, PLAY_FRAME);
        } else {
            repaint_in(ctx, Duration::from_secs_f64(SHOW_FOR - FADE_OUT - age));
        }
    }

    /// Tab row of the bottom panel: editors on the left, pattern picker and toggles on the right.
    fn show_bottom_dock_tabs(&mut self, ui: &mut egui::Ui) {
        let theme = self.state.theme.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = DOCK_CTRL_H;
            let tabs = [
                (StudioTab::StepSequencer, "Beats", "Step sequencer  (F6)"),
                (StudioTab::PianoRoll, "Piano Roll", "Edit notes  (F7)"),
                (StudioTab::MixerConsole, "Mixer", "Levels, sends and effects  (F9)"),
                (StudioTab::InstrumentAndFxRack, "Instrument & Effects", "Sound design  (F10)"),
            ];
            for (tab, label, tip) in tabs {
                let active = self.active_tab == tab && self.dock_open;
                let text = if active {
                    RichText::new(label).font(bold(13.5)).color(theme.text_primary)
                } else {
                    RichText::new(label).size(13.5).color(theme.text_muted)
                };
                let btn = egui::Button::new(text)
                    .fill(if active { with_alpha(theme.accent_primary, 46) } else { Color32::TRANSPARENT })
                    .stroke(if active {
                        Stroke::new(1.0_f32, theme.accent_primary)
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(0.0, DOCK_CTRL_H));
                if ui.add(btn).on_hover_text(tip).clicked() {
                    if active {
                        self.dock_open = false;
                    } else {
                        self.active_tab = tab;
                        self.dock_open = true;
                    }
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let arrow = if self.dock_open { Icon::ChevronDown } else { Icon::ChevronUp };
                if icon_button(ui, arrow, Vec2::splat(DOCK_CTRL_H), true, &theme)
                    .on_hover_text(if self.dock_open { "Hide this panel" } else { "Show this panel" })
                    .clicked()
                {
                    self.dock_open = !self.dock_open;
                }

                if toggle_badge(
                    ui,
                    "Typing keys",
                    self.state.typing_keys,
                    theme.accent_primary,
                    Vec2::new(96.0, DOCK_CTRL_H),
                    &theme,
                )
                .on_hover_text("Play the selected instrument with A W S E D F T G Y H U J K  (Z / X = octave)")
                .clicked()
                {
                    self.state.typing_keys = !self.state.typing_keys;
                }

                // Pattern picker shared by the Beats and Piano Roll editors.
                let pattern_id = self.state.active_pattern_id;
                let active_name = self
                    .state
                    .active_pattern(&self.project)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "Pattern".to_string());
                ui.menu_button("More", |ui| {
                    if ui.button("New pattern").clicked() {
                        ui.close_menu();
                        self.state.add_new_pattern(&mut self.project, &mut self.undo);
                    }
                    if ui.button("Duplicate pattern").clicked() {
                        ui.close_menu();
                        self.state.clone_active_pattern(&mut self.project, &mut self.undo);
                    }
                    if ui.button("Rename pattern...").clicked() {
                        ui.close_menu();
                        self.state.begin_rename(RenameTarget::Pattern(pattern_id), &active_name);
                    }
                    if ui.button("Delete pattern").clicked() {
                        ui.close_menu();
                        self.state.delete_pattern(&mut self.project, &mut self.undo, pattern_id);
                    }
                })
                .response
                .on_hover_text("Pattern options");
                if icon_button(ui, Icon::Plus, Vec2::splat(DOCK_CTRL_H), true, &theme)
                    .on_hover_text("New empty pattern")
                    .clicked()
                {
                    self.state.add_new_pattern(&mut self.project, &mut self.undo);
                }
                egui::ComboBox::from_id_salt("dock_pattern_combo")
                    .width(150.0)
                    .selected_text(active_name.clone())
                    .show_ui(ui, |ui| {
                        let pats: Vec<(u32, String)> =
                            self.project.patterns.iter().map(|p| (p.id, p.name.clone())).collect();
                        for (pid, pname) in pats {
                            if ui
                                .selectable_value(&mut self.state.active_pattern_id, pid, pname)
                                .clicked()
                            {
                                self.state.push_action(UiAudioAction::SetActivePattern(pid));
                                self.state.pr_selection.clear();
                            }
                        }
                    });
                ui.label(RichText::new("Pattern").size(12.5).color(theme.text_muted));
            });
        });
    }
}

impl eframe::App for DawStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pacer.begin_frame();
        self.state.hover_hint = None;
        self.state.delete_key_used = false;
        self.state.now = ctx.input(|i| i.time);

        if !self.dark_titlebar_set {
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
            // Open maximized. Done here, once the window exists, rather than with
            // `ViewportBuilder::with_maximized`: maximizing at creation time on a scaled display
            // (e.g. 125%) left the window flagged maximized but only partly covering the screen.
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            self.dark_titlebar_set = true;
        }

        let theme_key = (
            self.state.theme.name.clone(),
            self.state.theme.bg_canvas,
            self.state.theme.accent_primary,
        );
        if theme_key != self.applied_theme_key {
            apply_studio_theme(ctx, &self.state.theme);
            self.applied_theme_key = theme_key;
        }

        // Closing the window with unsaved work asks first.
        if ctx.input(|i| i.viewport().close_requested())
            && self.state.unsaved_changes
            && !self.state.quit_confirmed
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.state.pending_action = Some(PendingAction::Quit);
        }
        if self.state.quit_confirmed {
            self.state.quit_confirmed = false;
            self.state.unsaved_changes = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        self.drain_audio_meters(ctx);

        // Edit lock: while the transport plays, the project cannot be changed and undo/redo are
        // disabled. Whatever a panel changes this frame is rolled back before it reaches the
        // engine, the undo history or the saved file.
        // Off by default: like Loopwave, the song can be edited while it plays.
        let edit_locked = self.playing && self.state.lock_while_playing;
        self.state.edit_locked = edit_locked;
        self.undo.set_locked(edit_locked);
        self.state.project_replaced = false;
        // Only frames that carry user input can edit the project, so the (comparatively costly)
        // guard copy is skipped on the many pure-animation frames during playback.
        let has_input = ctx.input(|i| {
            !i.events.is_empty() || i.pointer.any_down() || !i.raw.dropped_files.is_empty()
        });
        let frame_guard = (edit_locked && has_input).then(|| {
            (
                self.project.clone(),
                self.state.project_dirty_audio,
                self.state.unsaved_changes,
            )
        });

        let wants_kb = ctx.wants_keyboard_input();
        let (pointer_pressed, pointer_down) =
            ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down()));
        if pointer_pressed || (wants_kb && self.state.gesture_snapshot.is_none()) {
            self.state.gesture_snapshot = Some(self.project.clone());
        }

        self.handle_dropped_files(ctx);
        self.handle_keyboard_shortcuts(ctx);
        self.handle_typing_keys(ctx);

        // Top bar
        if let Some(TransportFileCommand::ExportWav) = show_transport_bar(
            ctx,
            &mut self.project,
            &mut self.undo,
            &mut self.state,
            &mut self.browser_open,
            &mut self.playing,
        ) {
            self.export_wav_dialog();
        }

        show_status_bar(ctx, &self.state, self.audio_device_name.as_deref(), self.audio.is_live());

        // Library drawer
        if self.browser_open {
            browser::show_browser_drawer(
                ctx,
                &mut self.project,
                &mut self.undo,
                &mut self.state,
                &mut self.active_tab,
            );
        }

        // Bottom editor panel. Its height is owned by the app (not derived from tab content),
        // so it never jumps when switching tabs and never springs back after a resize.
        let theme_snapshot = self.state.theme.clone();
        let screen = ctx.screen_rect();
        let max_dock_h = (screen.height() - 230.0).max(MIN_DOCK_HEIGHT);
        self.dock_height = self.dock_height.clamp(MIN_DOCK_HEIGHT, max_dock_h);
        let ppp = ctx.pixels_per_point();
        // Whole physical pixels, so nothing below the panel edge lands on a half pixel.
        let shown_height = if self.dock_open { self.dock_height } else { COLLAPSED_DOCK_HEIGHT };
        let shown_height = (shown_height * ppp).round() / ppp;
        egui::TopBottomPanel::bottom("studio_workspace_dock")
            .resizable(false)
            .exact_height(shown_height)
            .frame(
                egui::Frame::new()
                    .fill(theme_snapshot.bg_panel)
                    .stroke(Stroke::new(1.0_f32, theme_snapshot.border_subtle))
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ctx, |ui| {
                let inner = ui.max_rect();
                if self.dock_open {
                    // Resize grip along the panel's top edge.
                    let grip = egui::Rect::from_min_max(
                        egui::pos2(inner.left() - 8.0, inner.top() - 8.0),
                        egui::pos2(inner.right() + 8.0, inner.top()),
                    );
                    let grip_resp =
                        ui.interact(grip, egui::Id::new("dock_resize_grip"), egui::Sense::click_and_drag());
                    if grip_resp.hovered() || grip_resp.dragged() {
                        ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(grip.min, Vec2::new(grip.width(), 2.0)),
                            0.0,
                            theme_snapshot.accent_secondary,
                        );
                    }
                    if grip_resp.dragged() {
                        if let Some(pos) = grip_resp.interact_pointer_pos() {
                            self.dock_height = (self.dock_height + grip.top() - pos.y + 3.0)
                                .clamp(MIN_DOCK_HEIGHT, max_dock_h);
                        }
                    }
                    if grip_resp.double_clicked() {
                        self.dock_height = DEFAULT_DOCK_HEIGHT.min(max_dock_h);
                    }
                }
                ui.set_clip_rect(inner.expand2(Vec2::new(8.0, 8.0)).intersect(ui.clip_rect()));

                self.show_bottom_dock_tabs(ui);
                if !self.dock_open {
                    return;
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                match self.active_tab {
                    StudioTab::StepSequencer => {
                        step_seq::show_step_sequencer(
                            ui,
                            &mut self.project,
                            &mut self.undo,
                            &mut self.state,
                            &mut self.active_tab,
                        );
                    }
                    StudioTab::PianoRoll => {
                        piano_roll::show_piano_roll(
                            ui,
                            &mut self.project,
                            &mut self.undo,
                            &mut self.state,
                            &mut self.active_tool,
                        );
                    }
                    StudioTab::MixerConsole => {
                        mixer::show_mixer_console(
                            ui,
                            &mut self.project,
                            &mut self.undo,
                            &mut self.state,
                            &mut self.active_tab,
                        );
                    }
                    StudioTab::InstrumentAndFxRack => {
                        fx_rack::show_instrument_and_fx_rack(
                            ui,
                            &mut self.project,
                            &mut self.undo,
                            &mut self.state,
                        );
                    }
                }
            });

        // Arrangement timeline
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme_snapshot.bg_canvas)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ctx, |ui| {
                playlist::show_playlist(
                    ui,
                    &mut self.project,
                    &mut self.undo,
                    &mut self.state,
                    &mut self.active_tool,
                    &mut self.active_tab,
                    &mut self.dock_open,
                );
            });

        show_dialogs(ctx, &mut self.project, &mut self.undo, &mut self.state);

        // Every new status message also pops up briefly above the bottom panel.
        if self.state.status_message != self.last_status {
            self.last_status = self.state.status_message.clone();
            let already = self.state.toast.as_ref().is_some_and(|(t, _)| *t == self.last_status);
            if !already && !self.last_status.is_empty() {
                self.state.toast = Some((self.last_status.clone(), self.state.now));
            }
        }
        self.show_toast(ctx, shown_height + transport::STATUS_BAR_HEIGHT + 14.0);

        // Commit discrete or continuous gesture undo snapshot cleanly when pointer/kb finishes
        if !pointer_down {
            if let Some((channel_id, pitch)) = self.state.held_key.take() {
                self.state.push_action(UiAudioAction::ReleaseNote { channel_id, pitch });
            }
        }
        if let Some((guard, dirty, unsaved)) = frame_guard {
            self.enforce_edit_lock(guard, dirty, unsaved);
        }
        // While locked the pending gesture snapshot is kept; it is committed after playback stops.
        if !pointer_down && !wants_kb && !edit_locked {
            if let Some(before) = self.state.gesture_snapshot.take() {
                if before != self.project {
                    let _ = self.undo.push_snapshot(&before);
                    self.state.project_dirty_audio = true;
                    self.state.unsaved_changes = true;
                }
            }
        } else if let Some(before) = self.state.gesture_snapshot.as_ref() {
            if *before != self.project {
                self.state.project_dirty_audio = true;
                self.state.unsaved_changes = true;
            }
        }

        self.flush_audio_actions(ctx);
        self.release_finished_auditions(ctx);

        let title = format!(
            "{}{} - 4P Studio",
            self.state.project_display_name(&self.project),
            if self.state.unsaved_changes { " •" } else { "" }
        );
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        let meters_active = self.state.meters.any_meter_active();
        if self.playing || meters_active || pointer_down {
            let (focused, minimized) =
                ctx.input(|i| (i.focused, i.viewport().minimized.unwrap_or(false)));
            let play_frame = self.pacer.play_frame();
            let frame = if minimized {
                MINIMIZED_FRAME
            } else if pointer_down {
                play_frame
            } else if !focused {
                BACKGROUND_FRAME
            } else if self.playing {
                play_frame
            } else {
                METER_FRAME.max(play_frame)
            };
            repaint_in(ctx, frame);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = self.audio.send_command(EngineCommand::StopAllNotes);
        let _ = self.audio.send_command(EngineCommand::Stop);
        if self.persist_settings {
            save_settings(&self.current_settings());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_app_initializes_with_expected_defaults() {
        let app = DawStudioApp::new(
            AudioEngineHandle::new_offline(),
            Some("Mock WASAPI Output".to_string()),
        );
        assert_eq!(app.active_tab, StudioTab::StepSequencer);
        assert_eq!(app.active_tool, EditTool::Draw);
        assert!(app.browser_open);
        assert!(app.dock_open);
        assert!(!app.playing);
        assert_eq!(app.audio_device_name.as_deref(), Some("Mock WASAPI Output"));
        assert!(!app.project.channels.is_empty());
        assert!(!app.project.mixer_buses.is_empty());
        assert!(!app.state.project_dirty_audio);
        assert!(!app.state.unsaved_changes);
    }

    #[test]
    fn edits_are_rolled_back_and_undo_blocked_while_playing() {
        let mut app = DawStudioApp::new(AudioEngineHandle::new_offline(), None);
        // One recorded edit before playback.
        let before = app.project.clone();
        app.project.bpm += 1.0;
        app.state.commit_if_changed(&mut app.undo, &before, &app.project);
        assert!(app.undo.can_undo());

        // Playback starts: the stack locks.
        app.undo.set_locked(true);
        app.state.edit_locked = true;
        let guard = app.project.clone();
        app.project.title = "changed while playing".to_string();
        app.project.transport_mode = daw_core::TransportMode::Pattern; // playback control: allowed
        app.enforce_edit_lock(guard.clone(), false, false);
        assert_eq!(app.project.title, guard.title, "content edit must be rolled back");
        assert_eq!(app.project.transport_mode, daw_core::TransportMode::Pattern);
        assert_eq!(app.state.status_message, PLAYBACK_LOCK_MESSAGE);

        let bpm = app.project.bpm;
        perform_undo(&mut app.project, &mut app.undo, &mut app.state);
        assert_eq!(app.project.bpm, bpm, "undo must do nothing while playing");
        assert!(!app.undo.can_undo());

        // Playback stops: undo works again.
        app.undo.set_locked(false);
        perform_undo(&mut app.project, &mut app.undo, &mut app.state);
        assert_eq!(app.project.bpm, before.bpm);
        assert!(app.undo.can_redo());
    }
}
