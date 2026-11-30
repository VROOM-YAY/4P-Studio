//! Shared studio UI state, WAV waveform cache, project mutation helpers, and audio action queue.

use crate::theme::StudioTheme;
use daw_core::{
    factory_presets, import_flp_bytes, import_fsc_bytes, parse_flstheme_ini, read_wav_stereo,
    eval_automation, ArpMode, AutomationPoint, AutomationTarget, Channel, ChordKind, ClipKind,
    DrumKitConfig, FmSynthConfig, FxConfig, FxSlot, InstrumentConfig, Note, Pattern, PlaylistClip,
    Project, ProjectTemplate, SamplerConfig, ScaleKind, SoftSaturatorConfig, Step, ThreeXOscConfig, Track,
    TransportMode, UndoStack, CHANNEL_PALETTE, DEFAULT_CHANNEL_VOLUME, MAX_CLIP_GAIN,
    MAX_INSERT_BUSES,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTab {
    StepSequencer,
    PianoRoll,
    MixerConsole,
    InstrumentAndFxRack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserCategory {
    Instruments,
    AudioFx,
    Presets,
    Samples,
    FlData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepGraphLane {
    Velocity,
    Pitch,
    Pan,
    FilterCutoff,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameTarget {
    Project,
    Track(usize),
    Channel(u32),
    Pattern(u32),
    Bus(usize),
    /// Timeline marker at this tick.
    Marker(u32),
}

/// Something that replaces or closes the project and therefore asks about unsaved changes first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAction {
    NewProject,
    LoadDemo,
    OpenDialog,
    OpenPath(PathBuf),
    ImportFl,
    Quit,
    /// Start over from one of the "New project" templates.
    NewFromTemplate(ProjectTemplate),
}

/// A note held on the computer keyboard while recording: where and how it started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordingNote {
    pub key_id: u64,
    pub channel_id: u32,
    pub pitch: u8,
    pub velocity: u8,
    /// Playhead position (absolute ticks) when the key went down.
    pub start_ticks: f64,
}

/// In-progress piano roll mouse gesture.
#[derive(Debug, Clone, PartialEq)]
pub enum PrDrag {
    /// Moving the selected notes; `originals` holds `(index, start_tick, pitch)` at press time.
    Move {
        press_tick: u32,
        press_pitch: u8,
        originals: Vec<(usize, u32, u8)>,
    },
    /// Resizing the selected notes; `originals` holds `(index, duration_ticks)` at press time.
    Resize {
        press_tick: u32,
        originals: Vec<(usize, u32)>,
    },
    Erase,
    /// Rubber-band selection from `(tick, pitch)` at press time; `base` is the kept selection.
    Band {
        start_x: f32,
        start_y: f32,
        base: Vec<usize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PianoRollLane {
    Velocity,
    Pan,
    ModX,
    ModY,
}

/// Telemetry mirror updated from `daw_audio::MeterSnapshot` without tying UI sub-modules
/// directly to `daw_audio` concrete struct layout until synchronized in `lib.rs`.
#[derive(Debug, Clone, Copy)]
pub struct StudioMeters {
    pub master_peak_l: f32,
    pub master_peak_r: f32,
    pub bus_peaks: [[f32; 2]; 17],
    pub bus_holds: [[f32; 2]; 17],
    pub bus_fx_gr_db: [f32; 17],
    pub playhead_ticks: f64,
    pub playing: bool,
    pub cpu_load: f32,
    pub sample_rate: u32,
    pub active_voices: u32,
}

impl Default for StudioMeters {
    fn default() -> Self {
        Self {
            master_peak_l: 0.0,
            master_peak_r: 0.0,
            bus_peaks: [[0.0; 2]; 17],
            bus_holds: [[0.0; 2]; 17],
            bus_fx_gr_db: [0.0; 17],
            playhead_ticks: 0.0,
            playing: false,
            cpu_load: 0.0,
            sample_rate: 48_000,
            active_voices: 0,
        }
    }
}

impl StudioMeters {
    pub fn decay_holds(&mut self, dt: f32) {
        let decay = (dt * 1.4).clamp(0.0, 0.5);
        for bus in 0..17 {
            for ch in 0..2 {
                let p = self.bus_peaks[bus][ch];
                if p >= self.bus_holds[bus][ch] {
                    self.bus_holds[bus][ch] = p;
                } else {
                    self.bus_holds[bus][ch] = (self.bus_holds[bus][ch] - decay).max(p);
                }
            }
        }
    }

    pub fn any_meter_active(&self) -> bool {
        self.master_peak_l > 0.002
            || self.master_peak_r > 0.002
            || self
                .bus_holds
                .iter()
                .any(|lr| lr[0] > 0.002 || lr[1] > 0.002)
    }
}

/// Effects the audio engine runs per mixer channel.
pub const MAX_FX_PER_BUS: usize = 8;

/// Waveform overview resolution; clips draw from these buckets instead of the raw samples.
pub const PEAK_BUCKETS: usize = 4096;

/// Cached stereo audio buffer plus pre-computed waveform envelope buckets for fast UI rendering.
#[derive(Debug, Clone)]
pub struct LoadedWavAsset {
    pub path: String,
    pub name: String,
    pub sample_rate: u32,
    pub samples: Arc<[[f32; 2]]>,
    /// Min/max overview buckets, shared so cloning an asset never copies them.
    pub peaks: Arc<[(f32, f32)]>,
    pub duration_secs: f32,
}

impl LoadedWavAsset {
    pub fn from_buffer(path: String, sample_rate: u32, samples: Vec<[f32; 2]>) -> Self {
        let name = Path::new(&path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&path)
            .to_string();
        let sr = sample_rate.max(1);
        let duration_secs = samples.len() as f32 / sr as f32;
        let peaks: Arc<[(f32, f32)]> = Arc::from(compute_peaks(&samples, PEAK_BUCKETS));
        Self {
            path,
            name,
            sample_rate: sr,
            samples: Arc::from(samples),
            peaks,
            duration_secs,
        }
    }
}

fn compute_peaks(samples: &[[f32; 2]], max_buckets: usize) -> Vec<(f32, f32)> {
    if samples.is_empty() || max_buckets == 0 {
        return Vec::new();
    }
    let bucket_count = samples.len().min(max_buckets);
    let mut out = Vec::with_capacity(bucket_count);
    for b in 0..bucket_count {
        let start = (b * samples.len()) / bucket_count;
        let end = (((b + 1) * samples.len()) / bucket_count).max(start + 1).min(samples.len());
        let mut min_v = 1.0_f32;
        let mut max_v = -1.0_f32;
        for frame in &samples[start..end] {
            let mono = 0.5 * (frame[0] + frame[1]);
            min_v = min_v.min(mono);
            max_v = max_v.max(mono);
        }
        out.push((min_v, max_v));
    }
    out
}

/// Pending high-level audio/engine actions produced by UI panels and dispatched in `lib.rs`.
#[derive(Debug, Clone)]
pub enum UiAudioAction {
    Play,
    Pause,
    Stop,
    SeekTicks(f64),
    SetBpm(f32),
    SetSwing(f32),
    SetTransportMode(TransportMode),
    SetActivePattern(u32),
    SetLoop {
        enabled: bool,
        start_tick: u32,
        end_tick: u32,
    },
    SetMetronome(bool),
    TriggerNote {
        channel_id: u32,
        pitch: u8,
        velocity: u8,
        pan: f32,
    },
    ReleaseNote {
        channel_id: u32,
        pitch: u8,
    },
    TriggerDrumPad {
        channel_id: u32,
        pad_idx: usize,
        velocity: u8,
    },
    PreviewSample {
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetSamplerAudio {
        channel_id: u32,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetDrumPadAudio {
        channel_id: u32,
        pad_idx: usize,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetAudioClip {
        path: String,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    StopAllNotes,
}

#[derive(Debug, Clone)]
pub struct StudioState {
    pub active_pattern_id: u32,
    pub selected_channel_id: u32,
    pub selected_track_idx: usize,
    pub selected_bus_idx: usize,
    pub selected_fx_slot_id: Option<u32>,
    pub selected_drum_pad: usize,
    pub selected_eq_band: usize,
    pub selected_clip_id: Option<u32>,

    pub loop_enabled: bool,
    pub loop_start_tick: u32,
    pub loop_end_tick: u32,
    pub metronome_enabled: bool,

    pub browser_category: BrowserCategory,
    pub browser_search: String,
    pub discovered_fl_themes: Vec<PathBuf>,
    pub discovered_fl_scores: Vec<PathBuf>,

    pub playlist_zoom_x: f32,
    pub playlist_track_height: f32,
    /// Width of the Library sidebar in points (snapped to whole pixels when drawn).
    pub browser_width: f32,

    pub step_graph_open: bool,
    pub step_graph_lane: StepGraphLane,
    pub euc_pulses: usize,
    pub euc_rotation: usize,

    pub pr_zoom_x: f32,
    pub pr_row_height: f32,
    pub pr_lane: PianoRollLane,
    pub pr_scale_root: u8,
    pub pr_scale: Option<ScaleKind>,
    pub pr_snap_to_scale: bool,
    pub pr_chord_stamp: Option<ChordKind>,
    pub pr_last_note_dur_ticks: u32,
    pub pr_arp_mode: ArpMode,
    pub pr_arp_octaves: u8,
    pub pr_needs_initial_scroll: bool,
    /// Selected note indices in the active pattern + channel (`pr_sel_key`), kept sorted.
    pub pr_selection: Vec<usize>,
    pub pr_sel_key: (u32, u32),
    pub pr_drag: Option<PrDrag>,
    pub note_clipboard: Vec<Note>,
    /// Piano key currently held down with the mouse: `(channel_id, pitch)`.
    pub held_key: Option<(u32, u8)>,

    /// File the project was opened from or last saved to.
    pub project_path: Option<PathBuf>,
    pub unsaved_changes: bool,
    pub recent_projects: Vec<PathBuf>,
    pub rename: Option<(RenameTarget, String)>,
    pub rename_focus_pending: bool,
    pub pending_action: Option<PendingAction>,
    pub quit_confirmed: bool,
    pub show_shortcuts: bool,
    pub typing_keys: bool,
    pub typing_octave: i8,
    pub clock_shows_time: bool,
    /// Set by the panel that used the Delete key this frame so only one panel reacts to it.
    pub delete_key_used: bool,
    /// UI clock in seconds, refreshed every frame.
    pub now: f64,
    /// Preview notes waiting for their note-off: `(channel_id, pitch, release_at)`.
    pub auditions: Vec<(u32, u8, f64)>,

    pub meters: StudioMeters,
    pub loaded_samples: HashMap<String, LoadedWavAsset>,
    pub sample_list_order: Vec<String>,
    pub theme: StudioTheme,

    pub status_message: String,
    pub hover_hint: Option<String>,
    pub project_dirty_audio: bool,
    pub pending_actions: Vec<UiAudioAction>,
    pub gesture_snapshot: Option<Project>,

    /// True while the transport plays: project edits and undo/redo are blocked.
    pub edit_locked: bool,
    /// Set when the whole project was replaced (new / open / import) so the edit lock lets it through.
    pub project_replaced: bool,
    pub show_project_notes: bool,
    /// Asks the playlist to zoom so the whole song fits the visible width.
    pub playlist_fit_request: bool,

    /// Preference: block edits while the transport plays (off = edit live, like Loopwave).
    pub lock_while_playing: bool,
    /// Record button: notes played on the keyboard while the song runs are written down.
    pub rec_armed: bool,
    /// Notes currently held down during a take.
    pub rec_held: Vec<RecordingNote>,
    /// Recent tap-tempo clicks (UI time in seconds).
    pub tap_times: Vec<f64>,
    /// Short message floating above the bottom panel: `(text, shown_at)`.
    pub toast: Option<(String, f64)>,
    /// "New project" template picker is open.
    pub show_templates: bool,
    /// Drum kits show every pad in the beat grid instead of the main voices only.
    pub drum_grid_all_pads: bool,
    /// Drum kit channels whose beat grid is folded away.
    pub drum_grid_collapsed: Vec<u32>,
    /// Accent colour picked in the File menu (saved in the settings file).
    pub accent: Option<[u8; 3]>,
}

impl StudioState {
    pub fn from_project(project: &Project) -> Self {
        let active_pattern_id = project.patterns.first().map(|p| p.id).unwrap_or(1);
        let selected_channel_id = project.channels.first().map(|c| c.id).unwrap_or(1);
        let selected_bus_idx = project
            .channels
            .first()
            .map(|c| c.mixer_bus)
            .unwrap_or(1)
            .min(MAX_INSERT_BUSES);
        let bar_ticks = u32::from(project.ppq.max(1)) * 4;
        Self {
            active_pattern_id,
            selected_channel_id,
            selected_track_idx: 0,
            selected_bus_idx,
            selected_fx_slot_id: None,
            selected_drum_pad: 0,
            selected_eq_band: 2,
            selected_clip_id: None,

            loop_enabled: true,
            loop_start_tick: 0,
            loop_end_tick: bar_ticks * 4,
            metronome_enabled: false,

            browser_category: BrowserCategory::Instruments,
            browser_search: String::new(),
            discovered_fl_themes: Vec::new(),
            discovered_fl_scores: Vec::new(),

            playlist_zoom_x: 68.0,
            playlist_track_height: 66.0,
            browser_width: 248.0,

            step_graph_open: false,
            step_graph_lane: StepGraphLane::Velocity,
            euc_pulses: 5,
            euc_rotation: 0,

            pr_zoom_x: 96.0,
            pr_row_height: 15.0,
            pr_lane: PianoRollLane::Velocity,
            pr_scale_root: 0,
            pr_scale: Some(ScaleKind::NaturalMinor),
            pr_snap_to_scale: false,
            pr_chord_stamp: None,
            pr_last_note_dur_ticks: u32::from(project.ppq.max(1)) / 2,
            pr_arp_mode: ArpMode::Up,
            pr_arp_octaves: 2,
            pr_needs_initial_scroll: true,
            pr_selection: Vec::new(),
            pr_sel_key: (0, 0),
            pr_drag: None,
            note_clipboard: Vec::new(),
            held_key: None,

            project_path: None,
            unsaved_changes: false,
            recent_projects: Vec::new(),
            rename: None,
            rename_focus_pending: false,
            pending_action: None,
            quit_confirmed: false,
            show_shortcuts: false,
            typing_keys: false,
            typing_octave: 0,
            clock_shows_time: false,
            delete_key_used: false,
            now: 0.0,
            auditions: Vec::new(),

            meters: StudioMeters::default(),
            loaded_samples: HashMap::new(),
            sample_list_order: Vec::new(),
            theme: StudioTheme::dark_default(),

            status_message: "Ready".to_string(),
            hover_hint: None,
            project_dirty_audio: true,
            pending_actions: Vec::new(),
            gesture_snapshot: None,

            edit_locked: false,
            project_replaced: false,
            show_project_notes: false,
            playlist_fit_request: false,

            lock_while_playing: false,
            rec_armed: false,
            rec_held: Vec::new(),
            tap_times: Vec::new(),
            toast: None,
            show_templates: false,
            drum_grid_all_pads: false,
            drum_grid_collapsed: Vec::new(),
            accent: None,
        }
    }

    /// Shows `text` as a short toast and in the status bar.
    pub fn toast(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.status_message = text.clone();
        self.toast = Some((text, self.now));
    }

    /// Tap tempo: averages the last few taps; a pause of two seconds starts over.
    /// Returns the new tempo once there are at least two taps.
    pub fn tap_tempo(&mut self, now: f64) -> Option<f32> {
        if self.tap_times.last().is_some_and(|&t| now - t > 2.0) {
            self.tap_times.clear();
        }
        self.tap_times.push(now);
        if self.tap_times.len() > 6 {
            self.tap_times.remove(0);
        }
        if self.tap_times.len() < 2 {
            return None;
        }
        let first = self.tap_times[0];
        let last = *self.tap_times.last()?;
        let avg = (last - first) / (self.tap_times.len() - 1) as f64;
        (avg > 0.0).then(|| (60.0 / avg).round().clamp(40.0, 300.0) as f32)
    }

    pub fn push_action(&mut self, action: UiAudioAction) {
        self.pending_actions.push(action);
    }

    pub fn mark_mutated(&mut self) {
        self.project_dirty_audio = true;
        self.unsaved_changes = true;
    }

    /// Plays a short preview note that releases itself, so a click can never leave a note hanging.
    pub fn audition_note(&mut self, channel_id: u32, pitch: u8, velocity: u8, pan: f32) {
        let release_at = self.now + 0.28;
        if let Some(entry) = self
            .auditions
            .iter_mut()
            .find(|(ch, p, _)| *ch == channel_id && *p == pitch)
        {
            entry.2 = release_at;
        } else {
            self.auditions.push((channel_id, pitch, release_at));
        }
        self.push_action(UiAudioAction::TriggerNote {
            channel_id,
            pitch,
            velocity,
            pan,
        });
    }

    pub fn begin_rename(&mut self, target: RenameTarget, current: &str) {
        self.rename = Some((target, current.to_string()));
        self.rename_focus_pending = true;
    }

    /// Display name of the project: the file name when it has one, otherwise its title.
    pub fn project_display_name(&self, project: &Project) -> String {
        self.project_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| project.title.clone())
    }

    pub fn remember_recent(&mut self, path: &Path) {
        self.recent_projects.retain(|p| p != path);
        self.recent_projects.insert(0, path.to_path_buf());
        self.recent_projects.truncate(8);
    }

    pub fn ensure_valid_selection(&mut self, project: &Project) {
        if !project.patterns.iter().any(|p| p.id == self.active_pattern_id) {
            self.active_pattern_id = project.patterns.first().map(|p| p.id).unwrap_or(1);
        }
        if !project.channels.iter().any(|c| c.id == self.selected_channel_id) {
            self.selected_channel_id = project.channels.first().map(|c| c.id).unwrap_or(1);
        }
        if self.selected_track_idx >= project.tracks.len() && !project.tracks.is_empty() {
            self.selected_track_idx = project.tracks.len() - 1;
        }
        if self.selected_bus_idx >= project.mixer_buses.len() {
            self.selected_bus_idx = 0;
        }
        if let Some(id) = self.selected_clip_id {
            if !project.clips.iter().any(|c| c.id == id) {
                self.selected_clip_id = None;
            }
        }
        self.pr_selection.clear();
        self.pr_drag = None;
    }

    /// Commits a pre-edit snapshot if `project` changed relative to `before`.
    pub fn commit_if_changed(&mut self, undo: &mut UndoStack, before: &Project, current: &Project) {
        self.gesture_snapshot = None;
        if before != current {
            let _ = undo.push_snapshot(before);
            self.project_dirty_audio = true;
            self.unsaved_changes = true;
        }
    }

    pub fn active_pattern<'a>(&self, project: &'a Project) -> Option<&'a Pattern> {
        project
            .pattern_by_id(self.active_pattern_id)
            .or_else(|| project.patterns.first())
    }

    pub fn active_pattern_mut<'a>(&self, project: &'a mut Project) -> Option<&'a mut Pattern> {
        let id = self.active_pattern_id;
        if let Some(pos) = project.patterns.iter().position(|p| p.id == id) {
            Some(&mut project.patterns[pos])
        } else {
            project.patterns.first_mut()
        }
    }

    pub fn selected_channel<'a>(&self, project: &'a Project) -> Option<&'a Channel> {
        project
            .channel_by_id(self.selected_channel_id)
            .or_else(|| project.channels.first())
    }

    pub fn selected_channel_mut<'a>(&self, project: &'a mut Project) -> Option<&'a mut Channel> {
        let id = self.selected_channel_id;
        if let Some(pos) = project.channels.iter().position(|c| c.id == id) {
            Some(&mut project.channels[pos])
        } else {
            project.channels.first_mut()
        }
    }

    pub fn select_channel(&mut self, project: &Project, channel_id: u32) {
        self.selected_channel_id = channel_id;
        if let Some(ch) = project.channel_by_id(channel_id) {
            self.selected_bus_idx = ch.mixer_bus.min(MAX_INSERT_BUSES);
        }
    }

    /// Loads a WAV file from disk into the asset cache and returns its path key.
    pub fn load_wav_file(&mut self, path: &Path) -> Result<String, String> {
        let buf = read_wav_stereo(path).map_err(|e| format!("WAV load failed: {e}"))?;
        let key = path.to_string_lossy().into_owned();
        let asset = LoadedWavAsset::from_buffer(key.clone(), buf.sample_rate, buf.samples);
        let sr = asset.sample_rate;
        let samples = Arc::clone(&asset.samples);
        if !self.sample_list_order.contains(&key) {
            self.sample_list_order.push(key.clone());
        }
        self.loaded_samples.insert(key.clone(), asset);
        self.push_action(UiAudioAction::SetAudioClip {
            path: key.clone(),
            sample_rate: sr,
            samples,
        });
        Ok(key)
    }

    /// Synchronizes any pre-cached WAV buffers used by Sampler, DrumKit pads, or Audio clips
    /// into the audio engine (e.g. after loading a project `.json`).
    pub fn sync_project_audio_assets(&mut self, project: &Project) {
        for ch in &project.channels {
            match &ch.instrument {
                InstrumentConfig::Sampler(smp) => {
                    if let Some(path) = &smp.sample_path {
                        if !self.loaded_samples.contains_key(path) {
                            let _ = self.load_wav_file(Path::new(path));
                        }
                        if let Some(asset) = self.loaded_samples.get(path) {
                            self.push_action(UiAudioAction::SetSamplerAudio {
                                channel_id: ch.id,
                                sample_rate: asset.sample_rate,
                                samples: Arc::clone(&asset.samples),
                            });
                        }
                    }
                }
                InstrumentConfig::DrumKit(kit) => {
                    for (pad_idx, pad) in kit.pads.iter().enumerate() {
                        if let Some(path) = &pad.sample_path {
                            if !self.loaded_samples.contains_key(path) {
                                let _ = self.load_wav_file(Path::new(path));
                            }
                            if let Some(asset) = self.loaded_samples.get(path) {
                                self.push_action(UiAudioAction::SetDrumPadAudio {
                                    channel_id: ch.id,
                                    pad_idx,
                                    sample_rate: asset.sample_rate,
                                    samples: Arc::clone(&asset.samples),
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for clip in &project.clips {
            if let ClipKind::Audio { sample_path, .. } = &clip.kind {
                if !self.loaded_samples.contains_key(sample_path) {
                    let _ = self.load_wav_file(Path::new(sample_path));
                }
                if let Some(asset) = self.loaded_samples.get(sample_path) {
                    self.push_action(UiAudioAction::SetAudioClip {
                        path: sample_path.clone(),
                        sample_rate: asset.sample_rate,
                        samples: Arc::clone(&asset.samples),
                    });
                }
            }
        }
    }

    /// Adds a new Channel + auto-linked Playlist Track + ensures Pattern rows.
    pub fn add_instrument_track(
        &mut self,
        project: &mut Project,
        undo: &mut UndoStack,
        name: impl Into<String>,
        instrument: InstrumentConfig,
    ) -> u32 {
        let before = project.clone();
        let next_id = project.channels.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let idx = project.channels.len();
        let color = CHANNEL_PALETTE[idx % CHANNEL_PALETTE.len()];
        let bus_idx = ((idx % MAX_INSERT_BUSES) + 1).min(MAX_INSERT_BUSES);
        let ch_name: String = name.into();

        if let Some(bus) = project.mixer_buses.get_mut(bus_idx) {
            if bus.name.starts_with("Insert ") {
                bus.name = ch_name.clone();
                bus.color = color;
            }
        }

        project.channels.push(Channel {
            id: next_id,
            name: ch_name.clone(),
            color,
            mixer_bus: bus_idx,
            volume: DEFAULT_CHANNEL_VOLUME,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument,
        });

        for pat in &mut project.patterns {
            pat.ensure_channel_rows(next_id);
        }

        project.tracks.push(Track {
            name: ch_name.clone(),
            color,
            mixer_bus: bus_idx,
            muted: false,
            solo: false,
            armed: false,
        });

        self.selected_channel_id = next_id;
        self.selected_track_idx = project.tracks.len().saturating_sub(1);
        self.selected_bus_idx = bus_idx;
        self.status_message = format!("Added track & channel '{ch_name}' -> Bus {bus_idx}");
        self.commit_if_changed(undo, &before, project);
        next_id
    }

    /// Appends a new blank Pattern (ensuring rows for all existing channels) and activates it.
    pub fn add_new_pattern(&mut self, project: &mut Project, undo: &mut UndoStack) -> u32 {
        let before = project.clone();
        let next_id = project.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let color = CHANNEL_PALETTE[(next_id as usize - 1) % CHANNEL_PALETTE.len()];
        let mut pat = Pattern::new(next_id, format!("Pattern {next_id}"), color, 16);
        for ch in &project.channels {
            pat.ensure_channel_rows(ch.id);
        }
        project.patterns.push(pat);
        self.active_pattern_id = next_id;
        self.push_action(UiAudioAction::SetActivePattern(next_id));
        self.status_message = format!("Created Pattern {next_id}");
        self.commit_if_changed(undo, &before, project);
        next_id
    }

    /// Clones the currently active Pattern into a new pattern and selects it.
    pub fn clone_active_pattern(&mut self, project: &mut Project, undo: &mut UndoStack) -> Option<u32> {
        let src = self.active_pattern(project)?.clone();
        let before = project.clone();
        let next_id = project.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let mut cloned = src;
        cloned.id = next_id;
        cloned.name = format!("{} (Copy)", cloned.name);
        cloned.color = CHANNEL_PALETTE[(next_id as usize - 1) % CHANNEL_PALETTE.len()];
        project.patterns.push(cloned);
        self.active_pattern_id = next_id;
        self.push_action(UiAudioAction::SetActivePattern(next_id));
        self.status_message = format!("Cloned into Pattern {next_id}");
        self.commit_if_changed(undo, &before, project);
        Some(next_id)
    }

    /// Inserts an audio effect slot onto `bus_idx` and selects it in the FX Rack.
    pub fn insert_fx_on_bus(
        &mut self,
        project: &mut Project,
        undo: &mut UndoStack,
        bus_idx: usize,
        effect: FxConfig,
    ) {
        if project.mixer_buses.get(bus_idx).is_some_and(|b| b.fx_chain.len() >= MAX_FX_PER_BUS) {
            self.status_message = format!("A mixer channel holds at most {MAX_FX_PER_BUS} effects");
            return;
        }
        let before = project.clone();
        let next_slot_id = project
            .mixer_buses
            .iter()
            .flat_map(|b| b.fx_chain.iter().map(|s| s.id))
            .max()
            .unwrap_or(0)
            + 1;
        if let Some(bus) = project.mixer_buses.get_mut(bus_idx) {
            let slot = FxSlot::new(next_slot_id, effect);
            let fx_name = slot.name.clone();
            bus.fx_chain.push(slot);
            self.selected_bus_idx = bus_idx;
            self.selected_fx_slot_id = Some(next_slot_id);
            self.status_message = format!("Inserted {fx_name} on {}", bus.name);
        }
        self.commit_if_changed(undo, &before, project);
    }

    /// Creates a new default Playlist Track.
    pub fn add_playlist_track(&mut self, project: &mut Project, undo: &mut UndoStack) {
        let before = project.clone();
        let idx = project.tracks.len();
        let bus = ((idx % MAX_INSERT_BUSES) + 1).min(MAX_INSERT_BUSES);
        project.tracks.push(Track {
            name: format!("Track {}", idx + 1),
            color: CHANNEL_PALETTE[idx % CHANNEL_PALETTE.len()],
            mixer_bus: bus,
            muted: false,
            solo: false,
            armed: false,
        });
        self.selected_track_idx = idx;
        self.status_message = format!("Added Track {}", idx + 1);
        self.commit_if_changed(undo, &before, project);
    }

    /// Places a Pattern, Audio, or Automation clip at `(track_index, start_tick)`.
    pub fn add_playlist_clip(
        &mut self,
        project: &mut Project,
        undo: &mut UndoStack,
        track_index: usize,
        start_tick: u32,
        length_ticks: u32,
        kind: ClipKind,
    ) -> u32 {
        let before = project.clone();
        let next_id = project.clips.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        project.clips.push(PlaylistClip {
            id: next_id,
            track_index,
            start_tick,
            length_ticks: length_ticks.max(24),
            kind,
            muted: false,
        });
        self.selected_clip_id = Some(next_id);
        self.commit_if_changed(undo, &before, project);
        next_id
    }

    /// Imports an FL Studio `.flp` project or `.fsc` Piano Roll score file.
    pub fn import_fl_file(
        &mut self,
        path: &Path,
        project: &mut Project,
        undo: &mut UndoStack,
    ) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Read failed: {e}"))?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "fsc" {
            let notes = import_fsc_bytes(&bytes).map_err(|e| format!("FSC parse error: {e}"))?;
            let before = project.clone();
            let ch_id = self.selected_channel_id;
            if let Some(pat) = self.active_pattern_mut(project) {
                pat.ensure_channel_rows(ch_id);
                if let Some(dst) = pat.notes_for_channel_mut(ch_id) {
                    *dst = notes.clone();
                }
            }
            self.status_message = format!(
                "Imported {} notes from {}",
                notes.len(),
                path.file_name().and_then(|n| n.to_str()).unwrap_or("score.fsc")
            );
            self.commit_if_changed(undo, &before, project);
            Ok(())
        } else {
            let imported = import_flp_bytes(&bytes).map_err(|e| format!("FLP parse error: {e}"))?;
            let before = project.clone();
            *project = imported;
            self.active_pattern_id = project.patterns.first().map(|p| p.id).unwrap_or(1);
            self.selected_channel_id = project.channels.first().map(|c| c.id).unwrap_or(1);
            self.selected_track_idx = 0;
            self.selected_bus_idx = project.channels.first().map(|c| c.mixer_bus).unwrap_or(1);
            self.pr_needs_initial_scroll = true;
            self.push_action(UiAudioAction::Stop);
            self.push_action(UiAudioAction::SetActivePattern(self.active_pattern_id));
            self.push_action(UiAudioAction::SetBpm(project.bpm));
            self.push_action(UiAudioAction::SetTransportMode(project.transport_mode));
            self.status_message = format!(
                "Imported FLP '{}' ({} channels, {} patterns)",
                project.title,
                project.channels.len(),
                project.patterns.len()
            );
            self.commit_if_changed(undo, &before, project);
            Ok(())
        }
    }

    pub fn import_fl_theme_file(&mut self, path: &Path) -> Result<(), String> {
        let ini = std::fs::read_to_string(path).map_err(|e| format!("Theme read failed: {e}"))?;
        let fl_theme = parse_flstheme_ini(&ini);
        let name = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("Imported Theme");
        self.theme = StudioTheme::from_fl_theme(name, &fl_theme);
        self.status_message = format!("Applied theme '{name}'");
        Ok(())
    }

    pub fn assign_wav_to_selected_sampler(
        &mut self,
        project: &mut Project,
        undo: &mut UndoStack,
        path_key: &str,
    ) {
        let Some(asset) = self.loaded_samples.get(path_key).cloned() else {
            return;
        };
        let before = project.clone();
        if let Some(ch) = self.selected_channel_mut(project) {
            if let InstrumentConfig::Sampler(smp) = &mut ch.instrument {
                smp.sample_path = Some(asset.path.clone());
                let ch_id = ch.id;
                self.push_action(UiAudioAction::SetSamplerAudio {
                    channel_id: ch_id,
                    sample_rate: asset.sample_rate,
                    samples: Arc::clone(&asset.samples),
                });
                self.status_message = format!("Loaded '{}' into Sampler '{}'", asset.name, ch.name);
                self.commit_if_changed(undo, &before, project);
                return;
            }
        }
        // Otherwise create a dedicated Sampler track
        let ch_id = self.add_instrument_track(
            project,
            undo,
            asset.name.trim_end_matches(".wav").to_string(),
            InstrumentConfig::Sampler(SamplerConfig {
                sample_path: Some(asset.path.clone()),
                ..SamplerConfig::default()
            }),
        );
        self.push_action(UiAudioAction::SetSamplerAudio {
            channel_id: ch_id,
            sample_rate: asset.sample_rate,
            samples: asset.samples,
        });
    }

    pub fn assign_wav_to_selected_drum_pad(
        &mut self,
        project: &mut Project,
        undo: &mut UndoStack,
        path_key: &str,
    ) {
        let Some(asset) = self.loaded_samples.get(path_key).cloned() else {
            return;
        };
        let pad_idx = self.selected_drum_pad;
        let before = project.clone();
        if let Some(ch) = self.selected_channel_mut(project) {
            if let InstrumentConfig::DrumKit(kit) = &mut ch.instrument {
                if let Some(pad) = kit.pads.get_mut(pad_idx) {
                    pad.sample_path = Some(asset.path.clone());
                    let ch_id = ch.id;
                    self.push_action(UiAudioAction::SetDrumPadAudio {
                        channel_id: ch_id,
                        pad_idx,
                        sample_rate: asset.sample_rate,
                        samples: asset.samples,
                    });
                    self.status_message = format!("Loaded '{}' into Pad {}", asset.name, pad_idx + 1);
                    self.commit_if_changed(undo, &before, project);
                    return;
                }
            }
        }
        self.status_message = "Select a 16-Pad Drum Kit channel first to assign a pad WAV".to_string();
    }

    pub fn default_instrument_for(name: &str) -> InstrumentConfig {
        match name {
            "Tri Osc" => InstrumentConfig::ThreeXOsc(ThreeXOscConfig::default()),
            "FM Synth" => InstrumentConfig::FmSynth(FmSynthConfig::default()),
            "16-Pad Drum Kit" => InstrumentConfig::DrumKit(DrumKitConfig::default()),
            _ => InstrumentConfig::Sampler(SamplerConfig::default()),
        }
    }

    pub fn default_fx_for(name: &str) -> FxConfig {
        FxConfig::from_name(name).unwrap_or_else(|| FxConfig::SoftSaturator(SoftSaturatorConfig::default()))
    }

    pub fn default_automation_clip_points(bar_ticks: u32) -> Vec<AutomationPoint> {
        vec![
            AutomationPoint::new(0, 0.25),
            AutomationPoint::new(bar_ticks * 2, 0.85),
            AutomationPoint::new(bar_ticks * 4, 0.35),
        ]
    }

    pub fn default_automation_target(channel_id: u32) -> AutomationTarget {
        AutomationTarget::ChannelCutoff { channel_id }
    }

    /// Scans read-only FL Studio 2026 library assets (themes & scores) if installed.
    pub fn scan_fl_studio_library_readonly(&mut self) {
        let root = Path::new(r"C:\Program Files\Image-Line\FL Studio 2026");
        self.discovered_fl_themes.clear();
        self.discovered_fl_scores.clear();
        collect_ext_recursive(&root.join(r"Artwork\Themes"), "flstheme", &mut self.discovered_fl_themes, 24);
        collect_ext_recursive(&root.join(r"Data\Patches\Scores"), "fsc", &mut self.discovered_fl_scores, 32);
        self.status_message = format!(
            "Found {} themes and {} .fsc scores (read-only)",
            self.discovered_fl_themes.len(),
            self.discovered_fl_scores.len()
        );
    }

    /// Removes a playlist track together with the clips on it.
    pub fn delete_track(&mut self, project: &mut Project, undo: &mut UndoStack, track_idx: usize) {
        if track_idx >= project.tracks.len() || project.tracks.len() <= 1 {
            self.status_message = "A project needs at least one track".to_string();
            return;
        }
        let before = project.clone();
        let name = project.tracks.remove(track_idx).name;
        project.clips.retain(|c| c.track_index != track_idx);
        for clip in &mut project.clips {
            if clip.track_index > track_idx {
                clip.track_index -= 1;
            }
        }
        self.selected_clip_id = None;
        self.selected_track_idx = self.selected_track_idx.min(project.tracks.len() - 1);
        self.status_message = format!("Deleted track '{name}'");
        self.commit_if_changed(undo, &before, project);
    }

    /// Swaps a track with its neighbour (`delta` = -1 up, +1 down), carrying its clips along.
    pub fn move_track(&mut self, project: &mut Project, undo: &mut UndoStack, track_idx: usize, delta: isize) {
        let target = track_idx as isize + delta;
        if target < 0 || target as usize >= project.tracks.len() || track_idx >= project.tracks.len() {
            return;
        }
        let target = target as usize;
        let before = project.clone();
        project.tracks.swap(track_idx, target);
        for clip in &mut project.clips {
            if clip.track_index == track_idx {
                clip.track_index = target;
            } else if clip.track_index == target {
                clip.track_index = track_idx;
            }
        }
        self.selected_track_idx = target;
        self.commit_if_changed(undo, &before, project);
    }

    /// Removes an instrument channel and its step / note rows from every pattern.
    pub fn delete_channel(&mut self, project: &mut Project, undo: &mut UndoStack, channel_id: u32) {
        if project.channels.len() <= 1 {
            self.status_message = "A project needs at least one instrument".to_string();
            return;
        }
        let Some(pos) = project.channels.iter().position(|c| c.id == channel_id) else {
            return;
        };
        let before = project.clone();
        let name = project.channels.remove(pos).name;
        for pat in &mut project.patterns {
            pat.steps.retain(|(id, _)| *id != channel_id);
            pat.notes.retain(|(id, _)| *id != channel_id);
        }
        self.push_action(UiAudioAction::StopAllNotes);
        self.ensure_valid_selection(project);
        self.pr_selection.clear();
        self.status_message = format!("Deleted instrument '{name}'");
        self.commit_if_changed(undo, &before, project);
    }

    /// Copies an instrument channel including its steps and notes in every pattern.
    pub fn duplicate_channel(&mut self, project: &mut Project, undo: &mut UndoStack, channel_id: u32) {
        let Some(src) = project.channel_by_id(channel_id).cloned() else {
            return;
        };
        let before = project.clone();
        let next_id = project.channels.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let mut copy = src;
        copy.id = next_id;
        copy.name = format!("{} 2", copy.name);
        copy.solo = false;
        let name = copy.name.clone();
        project.channels.push(copy);
        for pat in &mut project.patterns {
            if let Some(steps) = pat.steps_for_channel(channel_id).map(|s| s.to_vec()) {
                pat.steps.push((next_id, steps));
            }
            if let Some(notes) = pat.notes_for_channel(channel_id).map(|n| n.to_vec()) {
                pat.notes.push((next_id, notes));
            }
            pat.ensure_channel_rows(next_id);
        }
        self.selected_channel_id = next_id;
        self.status_message = format!("Duplicated instrument as '{name}'");
        self.commit_if_changed(undo, &before, project);
    }

    /// Removes a pattern and every playlist clip that plays it.
    pub fn delete_pattern(&mut self, project: &mut Project, undo: &mut UndoStack, pattern_id: u32) {
        if project.patterns.len() <= 1 {
            self.status_message = "A project needs at least one pattern".to_string();
            return;
        }
        let before = project.clone();
        project.patterns.retain(|p| p.id != pattern_id);
        project
            .clips
            .retain(|c| !matches!(c.kind, ClipKind::Pattern { pattern_id: id } if id == pattern_id));
        self.ensure_valid_selection(project);
        self.push_action(UiAudioAction::SetActivePattern(self.active_pattern_id));
        self.pr_selection.clear();
        self.status_message = "Deleted pattern".to_string();
        self.commit_if_changed(undo, &before, project);
    }

    /// Places a copy of a clip right after the original and selects it.
    pub fn duplicate_clip(&mut self, project: &mut Project, undo: &mut UndoStack, clip_id: u32) {
        let Some(src) = project.clips.iter().find(|c| c.id == clip_id).cloned() else {
            return;
        };
        let before = project.clone();
        let next_id = project.clips.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let mut copy = src;
        copy.id = next_id;
        copy.start_tick = copy.start_tick.saturating_add(copy.length_ticks);
        project.clips.push(copy);
        self.selected_clip_id = Some(next_id);
        self.status_message = "Duplicated clip".to_string();
        self.commit_if_changed(undo, &before, project);
    }

    pub fn delete_clip(&mut self, project: &mut Project, undo: &mut UndoStack, clip_id: u32) {
        let before = project.clone();
        project.clips.retain(|c| c.id != clip_id);
        if self.selected_clip_id == Some(clip_id) {
            self.selected_clip_id = None;
        }
        self.commit_if_changed(undo, &before, project);
    }

    /// Applies the text typed into the rename box.
    pub fn apply_rename(&mut self, project: &mut Project, undo: &mut UndoStack) {
        let Some((target, text)) = self.rename.take() else {
            return;
        };
        let name = text.trim();
        if name.is_empty() {
            return;
        }
        let before = project.clone();
        match target {
            RenameTarget::Project => project.title = name.to_string(),
            RenameTarget::Track(idx) => {
                if let Some(track) = project.tracks.get_mut(idx) {
                    track.name = name.to_string();
                }
            }
            RenameTarget::Channel(id) => {
                if let Some(ch) = project.channels.iter_mut().find(|c| c.id == id) {
                    ch.name = name.to_string();
                }
            }
            RenameTarget::Pattern(id) => {
                if let Some(pat) = project.patterns.iter_mut().find(|p| p.id == id) {
                    pat.name = name.to_string();
                }
            }
            RenameTarget::Bus(idx) => {
                if let Some(bus) = project.mixer_buses.get_mut(idx) {
                    bus.name = name.to_string();
                }
            }
            RenameTarget::Marker(tick) => {
                if let Some(m) = project.markers.iter_mut().find(|m| m.tick == tick) {
                    m.name = name.to_string();
                }
            }
        }
        self.commit_if_changed(undo, &before, project);
    }

    pub fn factory_preset_count() -> usize {
        factory_presets().len()
    }
}

impl LoadedWavAsset {
    /// Largest absolute sample value in `[start, start + len)` across both channels.
    pub fn region_peak(&self, start: usize, len: usize) -> f32 {
        let end = start.saturating_add(len).min(self.samples.len());
        let start = start.min(end);
        self.samples[start..end]
            .iter()
            .fold(0.0_f32, |m, f| m.max(f[0].abs()).max(f[1].abs()))
    }
}

/// Source samples per tick for audio recorded at `sample_rate`, at the project tempo.
pub fn source_samples_per_tick(project: &Project, sample_rate: u32) -> f64 {
    let bpm = if project.bpm.is_finite() { project.bpm.clamp(20.0, 400.0) } else { 120.0 };
    let ticks_per_sec = f64::from(bpm) / 60.0 * f64::from(project.ppq.max(1));
    f64::from(sample_rate.max(1)) / ticks_per_sec
}

/// BandLab-style ownership: a sound on the playlist belongs to the track (instrument) it sits on,
/// and selecting a track or clip makes that sound the one being edited.
impl StudioState {
    /// The instrument a clip's sound belongs to: the track's instrument when it plays in the
    /// clip's pattern, otherwise the only instrument with content in the pattern.
    pub fn clip_owner_channel(project: &Project, clip: &PlaylistClip) -> Option<u32> {
        let track_ch = project.track_channel(clip.track_index);
        match &clip.kind {
            ClipKind::Pattern { pattern_id } => {
                let content = project.pattern_content_channels(*pattern_id);
                match track_ch {
                    Some(t) if content.is_empty() || content.contains(&t) => Some(t),
                    _ if content.len() == 1 => Some(content[0]),
                    _ => track_ch.or_else(|| content.first().copied()),
                }
            }
            ClipKind::Automation { target, .. } => match target {
                AutomationTarget::ChannelVolume { channel_id }
                | AutomationTarget::ChannelPan { channel_id }
                | AutomationTarget::ChannelCutoff { channel_id }
                | AutomationTarget::ChannelResonance { channel_id } => Some(*channel_id),
                _ => track_ch,
            },
            ClipKind::Audio { .. } => track_ch,
        }
    }

    /// Makes `channel_id` the instrument shown in the editors (Piano Roll, Instrument & Effects).
    fn focus_channel(&mut self, project: &Project, channel_id: u32) {
        if self.selected_channel_id != channel_id && project.channel_by_id(channel_id).is_some() {
            self.select_channel(project, channel_id);
            self.pr_selection.clear();
            self.pr_drag = None;
        }
    }

    /// Selecting a clip makes its sound the one being edited: its pattern and its instrument.
    pub fn focus_clip_sound(&mut self, project: &Project, clip_id: u32) {
        let Some(clip) = project.clips.iter().find(|c| c.id == clip_id) else {
            return;
        };
        if let ClipKind::Pattern { pattern_id } = clip.kind {
            if self.active_pattern_id != pattern_id && project.pattern_by_id(pattern_id).is_some() {
                self.active_pattern_id = pattern_id;
                self.push_action(UiAudioAction::SetActivePattern(pattern_id));
                self.pr_selection.clear();
                self.pr_drag = None;
            }
        }
        if let Some(ch) = Self::clip_owner_channel(project, clip) {
            self.focus_channel(project, ch);
        }
    }

    /// Selecting a track selects its instrument and opens its sound: the pattern clip under the
    /// playhead on that track, otherwise its first pattern clip.
    pub fn focus_track(&mut self, project: &Project, track_idx: usize) {
        let Some(track) = project.tracks.get(track_idx) else {
            return;
        };
        self.selected_track_idx = track_idx;
        self.selected_bus_idx = track.mixer_bus.min(MAX_INSERT_BUSES);
        let playhead = self.meters.playhead_ticks.max(0.0) as u32;
        let mut on_track: Vec<&PlaylistClip> = project
            .clips
            .iter()
            .filter(|c| c.track_index == track_idx && matches!(c.kind, ClipKind::Pattern { .. }))
            .collect();
        on_track.sort_by_key(|c| c.start_tick);
        let clip = on_track
            .iter()
            .find(|c| c.start_tick <= playhead && playhead < c.start_tick.saturating_add(c.length_ticks))
            .or(on_track.first());
        if let Some(clip) = clip {
            self.focus_clip_sound(project, clip.id);
        } else if let Some(ch) = project.track_channel(track_idx) {
            self.focus_channel(project, ch);
        }
    }

    /// A sound placed on another track takes on that track's instrument and colour.
    /// Only single-instrument clips are moved over; patterns holding several instruments
    /// (FL-style grooves) keep playing all of them. A pattern other clips still use is copied
    /// first so those clips are unaffected. Records no undo step (the caller's gesture does).
    pub fn adopt_clip_into_track(&mut self, project: &mut Project, clip_id: u32) -> bool {
        let Some(pos) = project.clips.iter().position(|c| c.id == clip_id) else {
            return false;
        };
        let clip = project.clips[pos].clone();
        let ClipKind::Pattern { pattern_id } = clip.kind else {
            return false;
        };
        let Some(dest) = project.track_channel(clip.track_index) else {
            return false;
        };
        let content = project.pattern_content_channels(pattern_id);
        if content.len() != 1 || content[0] == dest {
            return false;
        }
        let src = content[0];
        let dest_name = project.channel_by_id(dest).map(|c| c.name.clone()).unwrap_or_default();
        let shared = project.clips.iter().any(|c| {
            c.id != clip_id && matches!(c.kind, ClipKind::Pattern { pattern_id: p } if p == pattern_id)
        });
        let target_pid = if shared {
            let Some(mut copy) = project.pattern_by_id(pattern_id).cloned() else {
                return false;
            };
            let new_id = project.patterns.iter().map(|p| p.id).max().unwrap_or(0) + 1;
            copy.id = new_id;
            copy.name = format!("{} ({dest_name})", copy.name);
            project.patterns.push(copy);
            project.clips[pos].kind = ClipKind::Pattern { pattern_id: new_id };
            new_id
        } else {
            pattern_id
        };
        let track_color = project.tracks[clip.track_index].color;
        let Some(pat) = project.patterns.iter_mut().find(|p| p.id == target_pid) else {
            return false;
        };
        pat.ensure_channel_rows(src);
        pat.ensure_channel_rows(dest);
        let notes = pat.notes_for_channel_mut(src).map(std::mem::take).unwrap_or_default();
        if let Some(dst) = pat.notes_for_channel_mut(dest) {
            *dst = notes;
        }
        let blank = vec![Step::default(); pat.step_count];
        let steps = pat.steps_for_channel_mut(src).map(|s| std::mem::replace(s, blank)).unwrap_or_default();
        if let Some(dst) = pat.steps_for_channel_mut(dest) {
            *dst = steps;
        }
        pat.color = track_color;
        self.status_message = format!("The sound now plays on {dest_name}");
        self.mark_mutated();
        true
    }
}

/// Audacity / LMMS derived clip and marker editing.
impl StudioState {
    fn clip_samples_per_tick(&self, project: &Project, clip: &PlaylistClip) -> f64 {
        let sr = match &clip.kind {
            ClipKind::Audio { sample_path, .. } => self
                .loaded_samples
                .get(sample_path)
                .map(|a| a.sample_rate)
                .unwrap_or(self.meters.sample_rate),
            _ => self.meters.sample_rate,
        };
        source_samples_per_tick(project, sr)
    }

    /// Splits clip `clip_idx` at `split_tick` without recording undo. Returns the new right-hand clip id.
    fn split_clip_inner(&mut self, project: &mut Project, clip_idx: usize, split_tick: u32) -> Option<u32> {
        let clip = project.clips.get(clip_idx)?.clone();
        let clip_end = clip.start_tick.saturating_add(clip.length_ticks);
        if split_tick <= clip.start_tick || split_tick >= clip_end {
            return None;
        }
        let left_len = split_tick - clip.start_tick;
        let right_len = clip_end - split_tick;
        let spt = self.clip_samples_per_tick(project, &clip);
        let next_id = project.clips.iter().map(|c| c.id).max().unwrap_or(0) + 1;

        let mut right_clip = clip.clone();
        right_clip.id = next_id;
        right_clip.start_tick = split_tick;
        right_clip.length_ticks = right_len;

        match (&mut project.clips[clip_idx].kind, &mut right_clip.kind) {
            (
                ClipKind::Audio { offset_samples: l_off, fade_out_ticks: l_fo, reversed, .. },
                ClipKind::Audio { offset_samples: r_off, fade_in_ticks: r_fi, .. },
            ) => {
                // A forward clip's right half starts later in the file; a reversed clip's
                // left half (heard first) is the end of the file region.
                if *reversed {
                    *l_off = l_off.saturating_add((f64::from(right_len) * spt).round() as u64);
                } else {
                    *r_off = r_off.saturating_add((f64::from(left_len) * spt).round() as u64);
                }
                *l_fo = 0;
                *r_fi = 0;
            }
            (ClipKind::Automation { points: l_pts, .. }, ClipKind::Automation { points: r_pts, .. }) => {
                let boundary_val = eval_automation(l_pts, left_len);
                l_pts.retain(|p| p.tick < left_len);
                l_pts.push(AutomationPoint::new(left_len, boundary_val));

                let mut shifted = vec![AutomationPoint::new(0, boundary_val)];
                shifted.extend(
                    r_pts
                        .iter()
                        .filter(|pt| pt.tick > left_len)
                        .map(|pt| AutomationPoint::new(pt.tick - left_len, pt.value)),
                );
                *r_pts = shifted;
            }
            _ => {}
        }
        if let ClipKind::Audio { fade_in_ticks, .. } = &mut project.clips[clip_idx].kind {
            *fade_in_ticks = (*fade_in_ticks).min(left_len);
        }
        if let ClipKind::Audio { fade_out_ticks, .. } = &mut right_clip.kind {
            *fade_out_ticks = (*fade_out_ticks).min(right_len);
        }
        project.clips[clip_idx].length_ticks = left_len;
        project.clips.push(right_clip);
        Some(next_id)
    }

    /// Splits one clip at `split_tick` (Slice tool).
    pub fn split_clip_at(&mut self, project: &mut Project, undo: &mut UndoStack, clip_idx: usize, split_tick: u32) {
        let before = project.clone();
        if self.split_clip_inner(project, clip_idx, split_tick).is_some() {
            self.status_message = "Split clip".to_string();
            self.commit_if_changed(undo, &before, project);
        }
    }

    /// Audacity "Split" (Ctrl+I): splits the selected clip at the playhead, or when it does not
    /// cross the playhead, every clip on the selected track that does.
    pub fn split_at_playhead(&mut self, project: &mut Project, undo: &mut UndoStack) {
        let tick = self.meters.playhead_ticks.max(0.0) as u32;
        let crosses = |c: &PlaylistClip| c.start_tick < tick && tick < c.start_tick.saturating_add(c.length_ticks);
        let mut targets: Vec<u32> = self
            .selected_clip_id
            .and_then(|id| project.clips.iter().find(|c| c.id == id && crosses(c)))
            .map(|c| vec![c.id])
            .unwrap_or_default();
        if targets.is_empty() {
            let track = self.selected_track_idx;
            targets = project
                .clips
                .iter()
                .filter(|c| c.track_index == track && crosses(c))
                .map(|c| c.id)
                .collect();
        }
        if targets.is_empty() {
            self.status_message = "No clip under the playhead on the selected track".to_string();
            return;
        }
        let before = project.clone();
        let mut count = 0;
        for id in targets {
            if let Some(idx) = project.clips.iter().position(|c| c.id == id) {
                if self.split_clip_inner(project, idx, tick).is_some() {
                    count += 1;
                }
            }
        }
        let plural = if count == 1 { "" } else { "s" };
        self.status_message = format!("Split {count} clip{plural} at the playhead");
        self.commit_if_changed(undo, &before, project);
    }

    /// Audacity "Trim audio outside selection": keeps only the part of the clip inside the loop region.
    pub fn trim_clip_to_loop(&mut self, project: &mut Project, undo: &mut UndoStack, clip_id: u32) {
        let (start, end) = (self.loop_start_tick, self.loop_end_tick);
        let Some(clip) = project.clips.iter().find(|c| c.id == clip_id).cloned() else {
            return;
        };
        let clip_end = clip.start_tick.saturating_add(clip.length_ticks);
        if end <= start || end <= clip.start_tick || start >= clip_end {
            self.status_message = "The clip is outside the loop region".to_string();
            return;
        }
        let before = project.clone();
        let mut keep_id = clip_id;
        if let Some(idx) = project.clips.iter().position(|c| c.id == keep_id) {
            if let Some(right) = self.split_clip_inner(project, idx, start) {
                project.clips.retain(|c| c.id != keep_id);
                keep_id = right;
            }
        }
        if let Some(idx) = project.clips.iter().position(|c| c.id == keep_id) {
            if let Some(right) = self.split_clip_inner(project, idx, end) {
                project.clips.retain(|c| c.id != right);
            }
        }
        self.selected_clip_id = Some(keep_id);
        self.status_message = "Trimmed the clip to the loop region".to_string();
        self.commit_if_changed(undo, &before, project);
    }

    /// Audacity "Set loop region to selection": loops the selected clip.
    pub fn loop_clip(&mut self, project: &Project, clip_id: u32) {
        if let Some(c) = project.clips.iter().find(|c| c.id == clip_id) {
            self.loop_enabled = true;
            self.loop_start_tick = c.start_tick;
            self.loop_end_tick = c.start_tick.saturating_add(c.length_ticks.max(1));
            self.push_action(UiAudioAction::SetLoop {
                enabled: true,
                start_tick: self.loop_start_tick,
                end_tick: self.loop_end_tick,
            });
            self.status_message = "Loop region set to the clip".to_string();
        }
    }

    /// Audacity "Normalize": sets the clip gain so its loudest sample peaks at -0.2 dBFS.
    pub fn normalize_clip(&mut self, project: &mut Project, undo: &mut UndoStack, clip_id: u32) {
        let Some(pos) = project.clips.iter().position(|c| c.id == clip_id) else {
            return;
        };
        let clip = project.clips[pos].clone();
        let ClipKind::Audio { sample_path, offset_samples, .. } = &clip.kind else {
            return;
        };
        let Some(asset) = self.loaded_samples.get(sample_path) else {
            self.status_message = "The audio file for this clip is not loaded".to_string();
            return;
        };
        let len = (f64::from(clip.length_ticks) * source_samples_per_tick(project, asset.sample_rate)).ceil() as usize;
        let peak = asset.region_peak(*offset_samples as usize, len);
        if peak < 1e-5 {
            self.status_message = "The clip is silent; nothing to normalize".to_string();
            return;
        }
        let new_gain = (0.977 / peak).clamp(0.0, MAX_CLIP_GAIN);
        let before = project.clone();
        if let ClipKind::Audio { gain, .. } = &mut project.clips[pos].kind {
            *gain = new_gain;
        }
        self.status_message = format!("Normalized: clip gain {:+.1} dB", 20.0 * new_gain.log10());
        self.commit_if_changed(undo, &before, project);
    }

    /// Adds a marker at `tick` named "Marker N".
    pub fn add_marker_at(&mut self, project: &mut Project, undo: &mut UndoStack, tick: u32) {
        let before = project.clone();
        let name = format!("Marker {}", project.markers.len() + 1);
        project.add_marker(tick, name.clone());
        self.status_message = format!("Added '{name}'");
        self.commit_if_changed(undo, &before, project);
    }

    /// Audacity "Regular interval labels": a marker at the start of every `bars` bars of the song.
    pub fn add_markers_every(&mut self, project: &mut Project, undo: &mut UndoStack, bars: u32) {
        let bar_ticks = u32::from(project.ppq.max(1)) * 4;
        let step = bar_ticks * bars.max(1);
        let end = project.song_length_ticks();
        let before = project.clone();
        let mut tick = 0;
        while tick < end {
            project.add_marker(tick, format!("Bar {}", tick / bar_ticks + 1));
            tick += step;
        }
        let plural = if bars == 1 { "" } else { "s" };
        self.status_message = format!("Added markers every {bars} bar{plural}");
        self.commit_if_changed(undo, &before, project);
    }

    pub fn delete_marker(&mut self, project: &mut Project, undo: &mut UndoStack, tick: u32) {
        let before = project.clone();
        project.markers.retain(|m| m.tick != tick);
        self.commit_if_changed(undo, &before, project);
    }

    /// Moves the playhead to the next (`forward`) or previous marker. Works during playback.
    pub fn jump_to_marker(&mut self, project: &Project, forward: bool) {
        let now = self.meters.playhead_ticks.max(0.0) as u32;
        let target = if forward {
            project.next_marker_after(now)
        } else {
            // Some slack so repeated presses during playback step back past the marker just passed.
            project.prev_marker_before(now.saturating_sub(u32::from(project.ppq) / 2))
        };
        match target {
            Some(m) => {
                let (tick, name) = (m.tick, m.name.clone());
                self.meters.playhead_ticks = f64::from(tick);
                self.push_action(UiAudioAction::SeekTicks(f64::from(tick)));
                self.status_message = format!("Jumped to '{name}'");
            }
            None => self.status_message = "No more markers in that direction".to_string(),
        }
    }
}

fn collect_ext_recursive(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, limit: usize) {
    if out.len() >= limit || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= limit {
            break;
        }
        let p = entry.path();
        if p.is_dir() {
            collect_ext_recursive(&p, ext, out, limit);
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(p);
        }
    }
}

/// Ensures every pattern in `project` has rows for all channels and consistent step counts.
pub fn ensure_pattern_step_lengths(pattern: &mut Pattern, new_steps: usize) {
    let target = new_steps.clamp(1, 64);
    pattern.step_count = target;
    for (_, row) in &mut pattern.steps {
        row.resize_with(target, Step::default);
    }
}

/// Formats an automation target concisely for clip headers and dropdowns.
pub fn format_automation_target(target: &AutomationTarget, project: &Project) -> String {
    match target {
        AutomationTarget::MasterVolume => "Master Volume".to_string(),
        AutomationTarget::ChannelVolume { channel_id } => {
            let name = project
                .channel_by_id(*channel_id)
                .map(|c| c.name.as_str())
                .unwrap_or("Channel");
            format!("{name} Vol")
        }
        AutomationTarget::ChannelPan { channel_id } => {
            let name = project
                .channel_by_id(*channel_id)
                .map(|c| c.name.as_str())
                .unwrap_or("Channel");
            format!("{name} Pan")
        }
        AutomationTarget::ChannelCutoff { channel_id } => {
            let name = project
                .channel_by_id(*channel_id)
                .map(|c| c.name.as_str())
                .unwrap_or("Channel");
            format!("{name} Cutoff")
        }
        AutomationTarget::ChannelResonance { channel_id } => {
            let name = project
                .channel_by_id(*channel_id)
                .map(|c| c.name.as_str())
                .unwrap_or("Channel");
            format!("{name} Res")
        }
        AutomationTarget::MixerVolume { bus_index } => {
            let name = project
                .mixer_buses
                .get(*bus_index)
                .map(|b| b.name.as_str())
                .unwrap_or("Bus");
            format!("{name} Vol")
        }
        AutomationTarget::MixerPan { bus_index } => {
            let name = project
                .mixer_buses
                .get(*bus_index)
                .map(|b| b.name.as_str())
                .unwrap_or("Bus");
            format!("{name} Pan")
        }
        AutomationTarget::FxMix { bus_index, slot_id } => {
            format!("Bus {bus_index} FX#{slot_id} Mix")
        }
        AutomationTarget::Custom { param_name } => param_name.clone(),
    }
}

/// Inserts or updates a note in `notes`, returning the index of the added note.
pub fn add_note_clean(notes: &mut Vec<Note>, note: Note) -> usize {
    notes.push(note);
    notes.len() - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_state_creates_tracks_patterns_and_fx_with_undo() {
        let mut project = Project::new_empty();
        let mut undo = UndoStack::new();
        let mut state = StudioState::from_project(&project);

        let initial_channels = project.channels.len();
        let initial_tracks = project.tracks.len();
        let ch_id = state.add_instrument_track(
            &mut project,
            &mut undo,
            "FM Lead",
            StudioState::default_instrument_for("FM Synth"),
        );
        assert_eq!(project.channels.len(), initial_channels + 1);
        assert_eq!(project.tracks.len(), initial_tracks + 1);
        assert_eq!(state.selected_channel_id, ch_id);
        assert!(undo.can_undo());

        let pat_id = state.add_new_pattern(&mut project, &mut undo);
        assert_eq!(state.active_pattern_id, pat_id);
        assert!(project
            .pattern_by_id(pat_id)
            .and_then(|p| p.steps_for_channel(ch_id))
            .is_some());

        let cloned_id = state.clone_active_pattern(&mut project, &mut undo).unwrap();
        assert_ne!(cloned_id, pat_id);

        state.insert_fx_on_bus(
            &mut project,
            &mut undo,
            1,
            StudioState::default_fx_for("Parametric EQ"),
        );
        assert_eq!(project.mixer_buses[1].fx_chain.len(), 1);
    }

    /// Project with one audio clip (tick 0, 4 beats) over a 1 s, 48 kHz file peaking at 0.25.
    fn audio_fixture() -> (Project, UndoStack, StudioState, u32) {
        let mut project = Project::new_empty();
        project.bpm = 120.0;
        project.ppq = 96;
        let undo = UndoStack::new();
        let mut state = StudioState::from_project(&project);
        let samples: Vec<[f32; 2]> = (0..48_000).map(|i| if i == 1000 { [0.25, -0.1] } else { [0.01, 0.01] }).collect();
        let asset = LoadedWavAsset::from_buffer("a.wav".to_string(), 48_000, samples);
        state.loaded_samples.insert("a.wav".to_string(), asset);
        project.clips.push(PlaylistClip {
            id: 1,
            track_index: 0,
            start_tick: 0,
            length_ticks: 384,
            kind: ClipKind::audio("a.wav"),
            muted: false,
        });
        state.selected_track_idx = 0;
        (project, undo, state, 1)
    }

    fn offset_of(project: &Project, id: u32) -> u64 {
        match &project.clips.iter().find(|c| c.id == id).unwrap().kind {
            ClipKind::Audio { offset_samples, .. } => *offset_samples,
            _ => panic!("not audio"),
        }
    }

    #[test]
    fn split_at_playhead_moves_audio_offset_using_file_rate() {
        let (mut project, mut undo, mut state, id) = audio_fixture();
        state.meters.sample_rate = 44_100; // engine rate must not leak into file offsets
        state.meters.playhead_ticks = 96.0;
        state.split_at_playhead(&mut project, &mut undo);
        assert_eq!(project.clips.len(), 2);
        let right = project.clips.iter().find(|c| c.id != id).unwrap();
        assert_eq!((right.start_tick, right.length_ticks), (96, 288));
        // 96 ticks at 120 BPM / 96 PPQ = 0.5 s = 24 000 samples of the 48 kHz file.
        assert_eq!(offset_of(&project, right.id), 24_000);
        assert!(undo.can_undo());
    }

    #[test]
    fn reversed_split_keeps_each_half_on_its_own_file_region() {
        let (mut project, mut undo, mut state, id) = audio_fixture();
        if let ClipKind::Audio { reversed, .. } = &mut project.clips[0].kind {
            *reversed = true;
        }
        let idx = 0;
        state.split_clip_at(&mut project, &mut undo, idx, 96);
        let right_id = project.clips.iter().find(|c| c.id != id).unwrap().id;
        // Heard first, the left half is the end of the region: it starts 288 ticks = 1.5 s in.
        assert_eq!(offset_of(&project, id), 72_000);
        assert_eq!(offset_of(&project, right_id), 0);
    }

    #[test]
    fn trim_to_loop_normalize_and_markers() {
        let (mut project, mut undo, mut state, id) = audio_fixture();
        state.loop_start_tick = 48;
        state.loop_end_tick = 144;
        state.trim_clip_to_loop(&mut project, &mut undo, id);
        assert_eq!(project.clips.len(), 1);
        let kept = &project.clips[0];
        assert_eq!((kept.start_tick, kept.length_ticks), (48, 96));
        assert_eq!(offset_of(&project, kept.id), 12_000);

        // Normalize scans only the clip's region of the file.
        let (mut project, mut undo, mut state, id) = audio_fixture();
        state.normalize_clip(&mut project, &mut undo, id);
        let ClipKind::Audio { gain, .. } = project.clips[0].kind else { panic!() };
        assert!((gain - 0.977 / 0.25).abs() < 1e-3, "gain {gain}");

        state.add_markers_every(&mut project, &mut undo, 1);
        let ticks: Vec<u32> = project.markers.iter().map(|m| m.tick).collect();
        assert_eq!(ticks, vec![0]);
        state.add_marker_at(&mut project, &mut undo, 200);
        state.meters.playhead_ticks = 10.0;
        state.jump_to_marker(&project, true);
        assert_eq!(state.meters.playhead_ticks, 200.0);
        state.apply_rename(&mut project, &mut undo); // no-op without a pending rename
        state.begin_rename(RenameTarget::Marker(200), "Drop");
        state.apply_rename(&mut project, &mut undo);
        assert_eq!(project.markers[1].name, "Drop");
    }

    #[test]
    fn sounds_belong_to_their_track_and_follow_it_when_moved() {
        let mut project = Project::new_empty();
        project.tracks.clear();
        project.channels.clear();
        let mut undo = UndoStack::new();
        let mut state = StudioState::from_project(&project);
        let lead = state.add_instrument_track(&mut project, &mut undo, "Lead", StudioState::default_instrument_for("Tri Osc"));
        let bass = state.add_instrument_track(&mut project, &mut undo, "Bass", StudioState::default_instrument_for("FM Synth"));
        assert_eq!(project.track_channel(0), Some(lead));
        assert_eq!(project.track_channel(1), Some(bass));

        // A lead-only pattern used by two clips on the lead track.
        let pid = project.patterns[0].id;
        {
            let pat = &mut project.patterns[0];
            pat.ensure_channel_rows(lead);
            pat.notes_for_channel_mut(lead).unwrap().push(Note::new(0, 96, 72));
        }
        for (id, start) in [(1, 0), (2, 384)] {
            project.clips.push(PlaylistClip {
                id,
                track_index: 0,
                start_tick: start,
                length_ticks: 384,
                kind: ClipKind::Pattern { pattern_id: pid },
                muted: false,
            });
        }

        // Selecting a clip makes its pattern and instrument the edited ones.
        state.selected_channel_id = bass;
        state.focus_clip_sound(&project, 1);
        assert_eq!((state.active_pattern_id, state.selected_channel_id), (pid, lead));

        // Clip 2 is dropped on the bass track: it gets its own copy, played by the bass.
        project.clips[1].track_index = 1;
        assert!(state.adopt_clip_into_track(&mut project, 2));
        let ClipKind::Pattern { pattern_id: moved_pid } = project.clips[1].kind else { panic!() };
        assert_ne!(moved_pid, pid, "a shared pattern is copied, not changed under the other clip");
        let moved = project.pattern_by_id(moved_pid).unwrap();
        assert_eq!(moved.notes_for_channel(bass).unwrap().len(), 1);
        assert!(moved.notes_for_channel(lead).unwrap().is_empty());
        assert_eq!(moved.color, project.tracks[1].color);
        // The clip left behind still plays the lead.
        assert_eq!(project.pattern_by_id(pid).unwrap().notes_for_channel(lead).unwrap().len(), 1);

        state.focus_clip_sound(&project, 2);
        assert_eq!(state.selected_channel_id, bass);
        state.focus_track(&project, 0);
        assert_eq!(state.selected_channel_id, lead);

        // A pattern holding several instruments is never re-owned.
        project.pattern_by_id(pid).unwrap();
        let multi = &mut project.patterns.iter_mut().find(|p| p.id == pid).unwrap();
        multi.ensure_channel_rows(bass);
        multi.notes_for_channel_mut(bass).unwrap().push(Note::new(0, 96, 40));
        project.clips[0].track_index = 1;
        assert!(!state.adopt_clip_into_track(&mut project, 1));
    }

    #[test]
    fn loaded_wav_asset_computes_envelope_peaks() {
        let samples = vec![[0.5_f32, -0.5], [0.25, 0.25], [-0.8, 0.4]];
        let asset = LoadedWavAsset::from_buffer("kick.wav".to_string(), 48_000, samples);
        assert_eq!(asset.name, "kick.wav");
        assert!(!asset.peaks.is_empty());
        assert!(asset.duration_secs > 0.0);
    }
}
