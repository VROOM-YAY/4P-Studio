//! Core DAW domain types: project state, fader math, instruments, mixer FX rack, patterns, and playlist clips.

use serde::{Deserialize, Serialize};

/// Base ticks per quarter note, matching FL Studio `.flp` / `.fsc` PPQ = 96.
pub const DEFAULT_PPQ: u16 = 96;

/// Default channel volume matching FL Studio's `ChannelDefaultVolume` (`1000 / 1280 = 0.78125`).
pub const DEFAULT_CHANNEL_VOLUME: f32 = 0.78125;

/// Maximum number of insert buses in addition to the Master bus (`0`).
pub const MAX_INSERT_BUSES: usize = 16;

/// Eight-color dark studio channel/track palette.
/// Channel / track / bus colors, tuned to the "4P Violet" theme (no orange or amber).
pub const CHANNEL_PALETTE: [ColorRgba; 8] = [
    ColorRgba::from_rgb(0xFF, 0x6F, 0x91), // rose
    ColorRgba::from_rgb(0xE8, 0x79, 0xF9), // orchid
    ColorRgba::from_rgb(0x6E, 0xE7, 0xB7), // mint
    ColorRgba::from_rgb(0x67, 0xE8, 0xF9), // aqua
    ColorRgba::from_rgb(0x8B, 0x9C, 0xFF), // periwinkle
    ColorRgba::from_rgb(0xCE, 0x79, 0xFF), // violet
    ColorRgba::from_rgb(0xFF, 0xD8, 0xC2), // cream
    ColorRgba::from_rgb(0xA7, 0x9F, 0xC2), // lilac grey
];

/// 8-bit RGBA color used across channels, tracks, patterns, and themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Default for ColorRgba {
    fn default() -> Self {
        CHANNEL_PALETTE[0]
    }
}

impl ColorRgba {
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Converts FL Studio's `$BBGGRR` integer color encoding into `ColorRgba`.
    pub const fn from_bbggrr(bbggrr: u32) -> Self {
        let r = (bbggrr & 0xFF) as u8;
        let g = ((bbggrr >> 8) & 0xFF) as u8;
        let b = ((bbggrr >> 16) & 0xFF) as u8;
        Self { r, g, b, a: 255 }
    }

    /// Encodes RGB channels into FL Studio's `$00BBGGRR` integer representation.
    pub const fn to_bbggrr(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    /// Converts a signed 32-bit `0xAARRGGBB` integer (as used in `.flstheme` INI files) into `ColorRgba`.
    /// When the top alpha byte is `0` (24-bit color integers), alpha defaults to `255`.
    pub const fn from_argb_i32(argb: i32) -> Self {
        let u = argb as u32;
        let raw_a = ((u >> 24) & 0xFF) as u8;
        let r = ((u >> 16) & 0xFF) as u8;
        let g = ((u >> 8) & 0xFF) as u8;
        let b = (u & 0xFF) as u8;
        Self {
            r,
            g,
            b,
            a: if raw_a == 0 { 255 } else { raw_a },
        }
    }
}

/// Converts FL Studio's normalized fader position `v` (`0.0..=1.25`) to decibels using
/// the exact exponential taper from `Shared/Python/Lib/utils.py`:
/// `log10((exp(v * ln(11)) - 1) * 0.1) * 20`.
/// Returns `f32::NEG_INFINITY` for `v <= 0.0` or non-finite inputs.
pub fn vol_to_db(v: f32) -> f32 {
    if !v.is_finite() || v <= 0.0 {
        return f32::NEG_INFINITY;
    }
    let linear = (11.0_f64.powf(f64::from(v)) - 1.0) * 0.1;
    if linear <= 0.0 {
        f32::NEG_INFINITY
    } else {
        (20.0 * linear.log10()) as f32
    }
}

/// Converts FL Studio's normalized fader position `v` directly to a linear gain multiplier.
pub fn vol_to_linear(v: f32) -> f32 {
    if !v.is_finite() || v <= 0.0 {
        return 0.0;
    }
    let linear = ((11.0_f64.powf(f64::from(v)) - 1.0) * 0.1) as f32;
    linear.max(0.0)
}

/// Converts decibels to a linear amplitude multiplier (`10^(db / 20)`).
/// Returns `0.0` for `f32::NEG_INFINITY` or `NaN`.
pub fn db_to_linear(db: f32) -> f32 {
    if db.is_nan() || db == f32::NEG_INFINITY {
        return 0.0;
    }
    10.0_f32.powf(db / 20.0)
}

/// Converts a linear amplitude multiplier to decibels (`20 * log10(lin)`).
/// Returns `f32::NEG_INFINITY` for `lin <= 0.0` or non-finite inputs.
pub fn linear_to_db(lin: f32) -> f32 {
    if !lin.is_finite() || lin <= 0.0 {
        return f32::NEG_INFINITY;
    }
    20.0 * lin.log10()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportMode {
    Pattern,
    Song,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapMode {
    Line,
    Cell,
    Step,
    HalfStep,
    Beat,
    Bar,
    None,
}

impl SnapMode {
    /// Returns the grid quantum in ticks for the given `ppq` (always `>= 1`).
    pub fn ticks_per_snap(self, ppq: u16) -> u32 {
        let ppq = u32::from(ppq.max(1));
        match self {
            SnapMode::Bar => ppq * 4,
            SnapMode::Beat | SnapMode::Cell => ppq,
            SnapMode::Line | SnapMode::Step => (ppq / 4).max(1),
            SnapMode::HalfStep => (ppq / 8).max(1),
            SnapMode::None => 1,
        }
    }

    /// Snaps `tick` to the nearest grid line for the given `ppq`.
    pub fn snap_tick(self, tick: u32, ppq: u16) -> u32 {
        let quantum = self.ticks_per_snap(ppq);
        if quantum <= 1 {
            return tick;
        }
        ((tick.saturating_add(quantum / 2)) / quantum) * quantum
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditTool {
    Draw,
    Erase,
    Slice,
    Select,
}

/// Piano roll note event (96 PPQ base resolution by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub start_tick: u32,
    pub duration_ticks: u32,
    /// MIDI note number (`60` = middle C / FL C5).
    pub pitch: u8,
    pub velocity: u8,
    pub pan: u8,
    pub mod_x: u8,
    pub mod_y: u8,
    pub release: u8,
    #[serde(default)]
    pub slide: bool,
    #[serde(default)]
    pub color_group: u8,
}

impl Note {
    pub fn new(start_tick: u32, duration_ticks: u32, pitch: u8) -> Self {
        Self {
            start_tick,
            duration_ticks,
            pitch,
            velocity: 100,
            pan: 64,
            mod_x: 128,
            mod_y: 80,
            release: 64,
            slide: false,
            color_group: 0,
        }
    }

    pub fn with_velocity(start_tick: u32, duration_ticks: u32, pitch: u8, velocity: u8) -> Self {
        let mut note = Self::new(start_tick, duration_ticks, pitch);
        note.velocity = velocity.min(127);
        note
    }
}

/// Single step in a channel's step-sequencer row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub active: bool,
    pub velocity: u8,
    pub pan: u8,
    pub pitch_offset: i8,
    #[serde(default)]
    pub filter_cutoff_offset: i8,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            active: false,
            velocity: 100,
            pan: 64,
            pitch_offset: 0,
            filter_cutoff_offset: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Waveform {
    Sine,
    Triangle,
    Saw,
    Square,
    AnalogSaw,
    Noise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterType {
    LowPass,
    HighPass,
    BandPass,
}

/// DAHDSR (Delay, Attack, Hold, Decay, Sustain, Release) envelope parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DahdsrConfig {
    pub delay_s: f32,
    pub attack_s: f32,
    pub hold_s: f32,
    pub decay_s: f32,
    pub sustain: f32,
    pub release_s: f32,
}

impl Default for DahdsrConfig {
    fn default() -> Self {
        Self {
            delay_s: 0.0,
            attack_s: 0.005,
            hold_s: 0.0,
            decay_s: 0.25,
            sustain: 0.75,
            release_s: 0.15,
        }
    }
}

/// Configuration for one oscillator inside `ThreeXOscConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OscConfig {
    pub waveform: Waveform,
    /// Coarse pitch offset in semitones (`-24..=24`).
    pub coarse_semitones: i8,
    /// Fine pitch offset in cents (`-50..=50`).
    pub fine_cents: i8,
    /// Normalized initial phase (`0.0..=1.0`).
    pub phase: f32,
    /// Stereo phase detune amount (`0.0..=1.0`).
    pub stereo_detune: f32,
}

impl Default for OscConfig {
    fn default() -> Self {
        Self {
            waveform: Waveform::Saw,
            coarse_semitones: 0,
            fine_cents: 0,
            phase: 0.0,
            stereo_detune: 0.0,
        }
    }
}

/// 3-oscillator subtractive synthesizer configuration (inspired by FL `3x Osc`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreeXOscConfig {
    pub oscs: [OscConfig; 3],
    pub osc2_mix: f32,
    pub osc3_mix: f32,
    pub am_osc3: bool,
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub filter_type: FilterType,
    pub dahdsr: DahdsrConfig,
}

impl Default for ThreeXOscConfig {
    fn default() -> Self {
        Self {
            oscs: [
                OscConfig {
                    waveform: Waveform::Saw,
                    coarse_semitones: 0,
                    fine_cents: 0,
                    phase: 0.0,
                    stereo_detune: 0.08,
                },
                OscConfig {
                    waveform: Waveform::Saw,
                    coarse_semitones: 0,
                    fine_cents: 7,
                    phase: 0.25,
                    stereo_detune: 0.12,
                },
                OscConfig {
                    waveform: Waveform::Sine,
                    coarse_semitones: -12,
                    fine_cents: 0,
                    phase: 0.0,
                    stereo_detune: 0.0,
                },
            ],
            osc2_mix: 0.5,
            osc3_mix: 0.35,
            am_osc3: false,
            cutoff_hz: 6_500.0,
            resonance: 0.2,
            filter_type: FilterType::LowPass,
            dahdsr: DahdsrConfig::default(),
        }
    }
}

/// 2-operator FM synthesizer configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FmSynthConfig {
    pub carrier_ratio: f32,
    pub mod_ratio: f32,
    pub mod_index: f32,
    pub feedback: f32,
    pub mod_decay_s: f32,
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub dahdsr: DahdsrConfig,
}

impl Default for FmSynthConfig {
    fn default() -> Self {
        Self {
            carrier_ratio: 1.0,
            mod_ratio: 2.0,
            mod_index: 2.5,
            feedback: 0.12,
            mod_decay_s: 0.35,
            cutoff_hz: 11_000.0,
            resonance: 0.15,
            dahdsr: DahdsrConfig {
                delay_s: 0.0,
                attack_s: 0.003,
                hold_s: 0.0,
                decay_s: 0.4,
                sustain: 0.3,
                release_s: 0.2,
            },
        }
    }
}

/// Synthesized drum voice types for pads without an external WAV sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrumVoiceKind {
    Kick,
    Snare,
    Clap,
    ClosedHat,
    OpenHat,
    Rim,
    LowTom,
    MidTom,
    HighTom,
    Crash,
    Ride,
    Perc,
    Sub808,
}

/// Single pad inside a 16-pad `DrumKitConfig` (FPC-style).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrumPadConfig {
    pub name: String,
    pub midi_note: u8,
    pub sample_path: Option<String>,
    pub synth_voice: DrumVoiceKind,
    pub level: f32,
    pub pan: f32,
    pub tune_semitones: f32,
    pub decay: f32,
    pub muted: bool,
    #[serde(default)]
    pub choke_group: Option<u8>,
}

/// 16-pad drum machine configuration mapped starting at MIDI note 36.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrumKitConfig {
    pub pads: Vec<DrumPadConfig>,
}

impl Default for DrumKitConfig {
    fn default() -> Self {
        let specs = [
            ("Kick", DrumVoiceKind::Kick, 0.95, 0.0, 0.45, None),
            ("Rim", DrumVoiceKind::Rim, 0.75, -0.1, 0.18, None),
            ("Snare", DrumVoiceKind::Snare, 0.9, 0.0, 0.35, None),
            ("Clap", DrumVoiceKind::Clap, 0.85, 0.05, 0.38, None),
            ("Sub 808", DrumVoiceKind::Sub808, 0.9, 0.0, 0.75, None),
            ("Low Tom", DrumVoiceKind::LowTom, 0.8, -0.25, 0.42, None),
            ("Closed Hat", DrumVoiceKind::ClosedHat, 0.72, 0.18, 0.12, Some(1)),
            ("Low-Mid Tom", DrumVoiceKind::LowTom, 0.78, -0.12, 0.38, None),
            ("Pedal Hat", DrumVoiceKind::ClosedHat, 0.65, 0.18, 0.10, Some(1)),
            ("Mid Tom", DrumVoiceKind::MidTom, 0.78, 0.1, 0.35, None),
            ("Open Hat", DrumVoiceKind::OpenHat, 0.76, 0.22, 0.55, Some(1)),
            ("High-Mid Tom", DrumVoiceKind::MidTom, 0.76, 0.2, 0.32, None),
            ("High Tom", DrumVoiceKind::HighTom, 0.76, 0.3, 0.30, None),
            ("Crash", DrumVoiceKind::Crash, 0.7, -0.35, 1.2, None),
            ("Perc", DrumVoiceKind::Perc, 0.75, -0.2, 0.25, None),
            ("Ride", DrumVoiceKind::Ride, 0.68, 0.35, 0.95, None),
        ];

        let pads = specs
            .into_iter()
            .enumerate()
            .map(|(i, (name, synth_voice, level, pan, decay, choke_group))| {
                DrumPadConfig {
                    name: name.to_string(),
                    midi_note: 36 + i as u8,
                    sample_path: None,
                    synth_voice,
                    level,
                    pan,
                    tune_semitones: 0.0,
                    decay,
                    muted: false,
                    choke_group,
                }
            })
            .collect();

        Self { pads }
    }
}

impl DrumKitConfig {
    /// Finds the pad index and configuration matching a MIDI pitch.
    pub fn pad_for_note(&self, midi_note: u8) -> Option<(usize, &DrumPadConfig)> {
        self.pads
            .iter()
            .enumerate()
            .find(|(_, pad)| pad.midi_note == midi_note)
    }
}

/// Audio sampler instrument configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamplerConfig {
    pub sample_path: Option<String>,
    pub root_note: u8,
    pub trim_start: f32,
    pub trim_end: f32,
    pub loop_enabled: bool,
    pub gain: f32,
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub dahdsr: DahdsrConfig,
}

impl Default for SamplerConfig {
    fn default() -> Self {
        Self {
            sample_path: None,
            root_note: 60,
            trim_start: 0.0,
            trim_end: 1.0,
            loop_enabled: false,
            gain: 1.0,
            cutoff_hz: 18_000.0,
            resonance: 0.1,
            dahdsr: DahdsrConfig {
                delay_s: 0.0,
                attack_s: 0.002,
                hold_s: 0.0,
                decay_s: 0.1,
                sustain: 1.0,
                release_s: 0.08,
            },
        }
    }
}

/// Generator instrument attached to a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InstrumentConfig {
    ThreeXOsc(ThreeXOscConfig),
    FmSynth(FmSynthConfig),
    DrumKit(DrumKitConfig),
    Sampler(SamplerConfig),
}

impl Default for InstrumentConfig {
    fn default() -> Self {
        Self::ThreeXOsc(ThreeXOscConfig::default())
    }
}

impl InstrumentConfig {
    pub fn kind_name(&self) -> &'static str {
        match self {
            InstrumentConfig::ThreeXOsc(_) => "Tri Osc",
            InstrumentConfig::FmSynth(_) => "FM Synth",
            InstrumentConfig::DrumKit(_) => "16-Pad Drum Kit",
            InstrumentConfig::Sampler(_) => "Sampler",
        }
    }
}

fn default_instrument() -> InstrumentConfig {
    InstrumentConfig::default()
}

/// Channel Rack generator slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub id: u32,
    pub name: String,
    pub color: ColorRgba,
    pub mixer_bus: usize,
    pub volume: f32,
    pub pan: f32,
    pub muted: bool,
    pub solo: bool,
    #[serde(default = "default_instrument")]
    pub instrument: InstrumentConfig,
}

/// Pattern containing per-channel step-sequencer rows and piano-roll note lists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub id: u32,
    pub name: String,
    pub color: ColorRgba,
    pub step_count: usize,
    /// Per-channel step rows keyed by `channel.id`.
    pub steps: Vec<(u32, Vec<Step>)>,
    /// Per-channel piano roll notes keyed by `channel.id`.
    pub notes: Vec<(u32, Vec<Note>)>,
}

impl Pattern {
    pub fn new(id: u32, name: impl Into<String>, color: ColorRgba, step_count: usize) -> Self {
        Self {
            id,
            name: name.into(),
            color,
            step_count: step_count.max(1),
            steps: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub fn steps_for_channel(&self, channel_id: u32) -> Option<&[Step]> {
        self.steps
            .iter()
            .find(|(id, _)| *id == channel_id)
            .map(|(_, row)| row.as_slice())
    }

    pub fn steps_for_channel_mut(&mut self, channel_id: u32) -> Option<&mut Vec<Step>> {
        self.steps
            .iter_mut()
            .find(|(id, _)| *id == channel_id)
            .map(|(_, row)| row)
    }

    pub fn notes_for_channel(&self, channel_id: u32) -> Option<&[Note]> {
        self.notes
            .iter()
            .find(|(id, _)| *id == channel_id)
            .map(|(_, notes)| notes.as_slice())
    }

    pub fn notes_for_channel_mut(&mut self, channel_id: u32) -> Option<&mut Vec<Note>> {
        self.notes
            .iter_mut()
            .find(|(id, _)| *id == channel_id)
            .map(|(_, notes)| notes)
    }

    /// Ensures step and note containers exist for `channel_id`.
    pub fn ensure_channel_rows(&mut self, channel_id: u32) {
        if !self.steps.iter().any(|(id, _)| *id == channel_id) {
            self.steps
                .push((channel_id, vec![Step::default(); self.step_count.max(1)]));
        }
        if !self.notes.iter().any(|(id, _)| *id == channel_id) {
            self.notes.push((channel_id, Vec::new()));
        }
    }

    /// Computes total pattern length in ticks based on `step_count` and any trailing notes.
    pub fn length_ticks(&self, ppq: u16) -> u32 {
        let step_ticks = u32::from(ppq.max(1)) / 4;
        let step_len = (self.step_count.max(1) as u32).saturating_mul(step_ticks.max(1));
        let max_note_end = self
            .notes
            .iter()
            .flat_map(|(_, notes)| notes.iter())
            .map(|n| n.start_tick.saturating_add(n.duration_ticks))
            .max()
            .unwrap_or(0);
        step_len.max(max_note_end)
    }
}

/// Parameter target driven by an automation clip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutomationTarget {
    MasterVolume,
    ChannelVolume { channel_id: u32 },
    ChannelPan { channel_id: u32 },
    ChannelCutoff { channel_id: u32 },
    ChannelResonance { channel_id: u32 },
    MixerVolume { bus_index: usize },
    MixerPan { bus_index: usize },
    FxMix { bus_index: usize, slot_id: u32 },
    Custom { param_name: String },
}

/// Single breakpoint inside an automation clip (`tick` relative to clip start).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AutomationPoint {
    pub tick: u32,
    pub value: f32,
}

impl AutomationPoint {
    pub const fn new(tick: u32, value: f32) -> Self {
        Self { tick, value }
    }
}

/// Evaluates a piecewise-linear automation curve at `local_tick` (ticks relative to clip start).
/// Returns `0.0` if `points` is empty, clamps outside endpoint ticks, and handles vertical step points
/// and unsorted point slices safely without allocating.
pub fn eval_automation(points: &[AutomationPoint], local_tick: u32) -> f32 {
    if points.is_empty() {
        return 0.0;
    }
    if points.len() == 1 {
        return points[0].value;
    }

    let is_sorted = points.windows(2).all(|w| w[0].tick <= w[1].tick);
    if is_sorted {
        if local_tick <= points[0].tick {
            return points[0].value;
        }
        let last = &points[points.len() - 1];
        if local_tick >= last.tick {
            return last.value;
        }
        for pair in points.windows(2) {
            let a = pair[0];
            let b = pair[1];
            if local_tick <= b.tick {
                let span = b.tick.saturating_sub(a.tick);
                if span == 0 {
                    return b.value;
                }
                let t = local_tick.saturating_sub(a.tick) as f32 / span as f32;
                return a.value + (b.value - a.value) * t;
            }
        }
        return last.value;
    }

    let mut left: Option<AutomationPoint> = None;
    let mut right: Option<AutomationPoint> = None;
    for &p in points {
        if p.tick <= local_tick && left.is_none_or(|l| p.tick >= l.tick) {
            left = Some(p);
        }
        if p.tick >= local_tick && right.is_none_or(|r| p.tick < r.tick) {
            right = Some(p);
        }
    }

    match (left, right) {
        (Some(a), Some(b)) => {
            let span = b.tick.saturating_sub(a.tick);
            if span == 0 {
                a.value
            } else {
                let t = local_tick.saturating_sub(a.tick) as f32 / span as f32;
                a.value + (b.value - a.value) * t
            }
        }
        (Some(a), None) => a.value,
        (None, Some(b)) => b.value,
        (None, None) => 0.0,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClipKind {
    Pattern {
        pattern_id: u32,
    },
    Audio {
        sample_path: String,
        #[serde(default)]
        offset_samples: u64,
        #[serde(default = "default_one")]
        gain: f32,
        /// Linear fade-in length at the clip start (Audacity-style clip fade).
        #[serde(default)]
        fade_in_ticks: u32,
        /// Linear fade-out length at the clip end.
        #[serde(default)]
        fade_out_ticks: u32,
        /// Plays the clip's region backwards (non-destructive Reverse).
        #[serde(default)]
        reversed: bool,
        /// Flips the polarity (non-destructive Invert).
        #[serde(default)]
        inverted: bool,
    },
    Automation {
        target: AutomationTarget,
        points: Vec<AutomationPoint>,
    },
}

impl ClipKind {
    /// Audio clip playing `sample_path` from its start at unity gain with no edits applied.
    pub fn audio(sample_path: impl Into<String>) -> Self {
        ClipKind::Audio {
            sample_path: sample_path.into(),
            offset_samples: 0,
            gain: 1.0,
            fade_in_ticks: 0,
            fade_out_ticks: 0,
            reversed: false,
            inverted: false,
        }
    }
}

/// Maximum clip gain (+18 dB), reachable through Normalize on quiet audio.
pub const MAX_CLIP_GAIN: f32 = 8.0;

fn default_one() -> f32 {
    1.0
}

/// Named position on the timeline (Audacity label / LMMS-style song marker).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub tick: u32,
    pub name: String,
}

/// Clip placed on a playlist track lane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistClip {
    pub id: u32,
    pub track_index: usize,
    pub start_tick: u32,
    pub length_ticks: u32,
    pub kind: ClipKind,
    pub muted: bool,
}

/// Playlist lane metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub color: ColorRgba,
    pub mixer_bus: usize,
    pub muted: bool,
    pub solo: bool,
    pub armed: bool,
}

/// Post/pre-fader auxiliary send from one mixer bus to another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusSend {
    pub target_bus: usize,
    pub amount: f32,
    pub pre_fader: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EqBandType {
    LowShelf,
    Bell,
    HighShelf,
    LowPass,
    HighPass,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqBandConfig {
    pub enabled: bool,
    pub band_type: EqBandType,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

/// 5-band parametric equalizer configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParametricEqConfig {
    pub bands: [EqBandConfig; 5],
}

impl Default for ParametricEqConfig {
    fn default() -> Self {
        Self {
            bands: [
                EqBandConfig {
                    enabled: true,
                    band_type: EqBandType::Bell,
                    freq_hz: 60.0,
                    gain_db: 0.0,
                    q: 1.0,
                },
                EqBandConfig {
                    enabled: true,
                    band_type: EqBandType::Bell,
                    freq_hz: 180.0,
                    gain_db: 0.0,
                    q: 1.0,
                },
                EqBandConfig {
                    enabled: true,
                    band_type: EqBandType::Bell,
                    freq_hz: 650.0,
                    gain_db: 0.0,
                    q: 1.0,
                },
                EqBandConfig {
                    enabled: true,
                    band_type: EqBandType::Bell,
                    freq_hz: 3_200.0,
                    gain_db: 0.0,
                    q: 1.0,
                },
                EqBandConfig {
                    enabled: true,
                    band_type: EqBandType::Bell,
                    freq_hz: 9_500.0,
                    gain_db: 0.0,
                    q: 1.0,
                },
            ],
        }
    }
}

/// Compressor + brickwall/soft-clip limiter configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompressorLimiterConfig {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub ceiling_db: f32,
    pub makeup_db: f32,
    pub soft_clip: bool,
}

impl Default for CompressorLimiterConfig {
    fn default() -> Self {
        Self {
            threshold_db: -14.0,
            ratio: 3.0,
            attack_ms: 8.0,
            release_ms: 120.0,
            ceiling_db: -0.5,
            makeup_db: 0.0,
            soft_clip: true,
        }
    }
}

/// Tempo-syncable stereo / ping-pong / tape delay configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StereoDelayConfig {
    pub time_ms: f32,
    pub tempo_sync_16ths: Option<u8>,
    pub ping_pong: bool,
    pub feedback: f32,
    pub lp_cutoff_hz: f32,
    pub saturation: f32,
}

impl Default for StereoDelayConfig {
    fn default() -> Self {
        Self {
            time_ms: 320.0,
            tempo_sync_16ths: Some(3),
            ping_pong: true,
            feedback: 0.35,
            lp_cutoff_hz: 5_200.0,
            saturation: 0.15,
        }
    }
}

/// Stereo algorithmic reverb configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlgorithmicReverbConfig {
    pub room_size: f32,
    pub decay: f32,
    pub damping: f32,
    pub pre_delay_ms: f32,
    pub width: f32,
}

impl Default for AlgorithmicReverbConfig {
    fn default() -> Self {
        Self {
            room_size: 0.65,
            decay: 0.55,
            damping: 0.45,
            pre_delay_ms: 18.0,
            width: 0.9,
        }
    }
}

/// Soft saturation / clipper configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoftSaturatorConfig {
    pub drive: f32,
    pub tone: f32,
}

impl Default for SoftSaturatorConfig {
    fn default() -> Self {
        Self {
            drive: 1.5,
            tone: 0.0,
        }
    }
}

/// Bit depth + sample-rate reducer (LMMS "Bitcrush").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BitcrusherConfig {
    /// Output resolution in bits (`1.0..=16.0`).
    pub bits: f32,
    /// Sample-and-hold factor (`1.0` = off, `32.0` = 1/32 of the sample rate).
    pub downsample: f32,
    /// Input drive in dB applied before quantizing.
    pub drive_db: f32,
}

impl Default for BitcrusherConfig {
    fn default() -> Self {
        Self {
            bits: 8.0,
            downsample: 4.0,
            drive_db: 0.0,
        }
    }
}

/// LFO-modulated short delay with feedback (LMMS "Flanger").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlangerConfig {
    pub rate_hz: f32,
    pub depth_ms: f32,
    pub delay_ms: f32,
    /// Feedback in `-0.95..=0.95`.
    pub feedback: f32,
}

impl Default for FlangerConfig {
    fn default() -> Self {
        Self {
            rate_hz: 0.25,
            depth_ms: 2.5,
            delay_ms: 1.5,
            feedback: 0.45,
        }
    }
}

/// Haas-delay stereo widener (LMMS "Stereo Enhancer").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StereoEnhancerConfig {
    /// Width in `0.0..=1.0` (maps to a 0-20 ms inter-channel delay).
    pub width: f32,
}

impl Default for StereoEnhancerConfig {
    fn default() -> Self {
        Self { width: 0.4 }
    }
}

/// Low-frequency saturating booster (LMMS "Bass Booster").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BassBoosterConfig {
    pub freq_hz: f32,
    /// Boost amount (`0.0..=10.0`).
    pub gain: f32,
    /// Saturation of the boosted band (`0.1..=10.0`).
    pub ratio: f32,
}

impl Default for BassBoosterConfig {
    fn default() -> Self {
        Self {
            freq_hz: 100.0,
            gain: 1.0,
            ratio: 2.0,
        }
    }
}

/// Audio effect processor configuration inside a mixer `FxSlot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FxConfig {
    ParametricEq(ParametricEqConfig),
    CompressorLimiter(CompressorLimiterConfig),
    StereoDelay(StereoDelayConfig),
    AlgorithmicReverb(AlgorithmicReverbConfig),
    SoftSaturator(SoftSaturatorConfig),
    Bitcrusher(BitcrusherConfig),
    Flanger(FlangerConfig),
    StereoEnhancer(StereoEnhancerConfig),
    BassBooster(BassBoosterConfig),
}

impl FxConfig {
    /// Display names of every insert effect, in menu order.
    pub const ALL_NAMES: [&'static str; 9] = [
        "Parametric EQ",
        "Compressor / Limiter",
        "Stereo Delay",
        "Algorithmic Reverb",
        "Soft Saturator",
        "Bitcrusher",
        "Flanger",
        "Stereo Enhancer",
        "Bass Booster",
    ];

    pub fn default_name(&self) -> &'static str {
        match self {
            FxConfig::ParametricEq(_) => "Parametric EQ",
            FxConfig::CompressorLimiter(_) => "Compressor / Limiter",
            FxConfig::StereoDelay(_) => "Stereo Delay",
            FxConfig::AlgorithmicReverb(_) => "Algorithmic Reverb",
            FxConfig::SoftSaturator(_) => "Soft Saturator",
            FxConfig::Bitcrusher(_) => "Bitcrusher",
            FxConfig::Flanger(_) => "Flanger",
            FxConfig::StereoEnhancer(_) => "Stereo Enhancer",
            FxConfig::BassBooster(_) => "Bass Booster",
        }
    }

    /// Default-configured effect for a display name from [`FxConfig::ALL_NAMES`].
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Parametric EQ" => FxConfig::ParametricEq(ParametricEqConfig::default()),
            "Compressor / Limiter" => FxConfig::CompressorLimiter(CompressorLimiterConfig::default()),
            "Stereo Delay" => FxConfig::StereoDelay(StereoDelayConfig::default()),
            "Algorithmic Reverb" => FxConfig::AlgorithmicReverb(AlgorithmicReverbConfig::default()),
            "Soft Saturator" => FxConfig::SoftSaturator(SoftSaturatorConfig::default()),
            "Bitcrusher" => FxConfig::Bitcrusher(BitcrusherConfig::default()),
            "Flanger" => FxConfig::Flanger(FlangerConfig::default()),
            "Stereo Enhancer" => FxConfig::StereoEnhancer(StereoEnhancerConfig::default()),
            "Bass Booster" => FxConfig::BassBooster(BassBoosterConfig::default()),
            _ => return None,
        })
    }
}

/// One insert slot in a mixer bus FX chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FxSlot {
    pub id: u32,
    pub name: String,
    pub enabled: bool,
    pub mix: f32,
    pub effect: FxConfig,
}

impl FxSlot {
    pub fn new(id: u32, effect: FxConfig) -> Self {
        let name = effect.default_name().to_string();
        Self {
            id,
            name,
            enabled: true,
            mix: 1.0,
            effect,
        }
    }

    pub fn with_mix(mut self, mix: f32) -> Self {
        self.mix = mix.clamp(0.0, 1.0);
        self
    }
}

fn default_bus_color() -> ColorRgba {
    ColorRgba::from_rgb(0x4A, 0x44, 0x60)
}

/// Mixer console bus (bus `0` = Master, `1..=16` = Insert buses).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerBus {
    pub name: String,
    pub volume: f32,
    pub pan: f32,
    pub stereo_separation: f32,
    pub muted: bool,
    pub solo: bool,
    #[serde(default = "default_bus_color")]
    pub color: ColorRgba,
    #[serde(default)]
    pub sends: Vec<BusSend>,
    #[serde(default)]
    pub fx_chain: Vec<FxSlot>,
}

impl MixerBus {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            volume: 1.0,
            pan: 0.0,
            stereo_separation: 0.0,
            muted: false,
            solo: false,
            color: default_bus_color(),
            sends: Vec::new(),
            fx_chain: Vec::new(),
        }
    }

    pub fn with_color(mut self, color: ColorRgba) -> Self {
        self.color = color;
        self
    }
}

/// Complete DAW project document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub title: String,
    pub bpm: f32,
    pub ppq: u16,
    pub swing: f32,
    pub transport_mode: TransportMode,
    pub snap: SnapMode,
    pub channels: Vec<Channel>,
    pub patterns: Vec<Pattern>,
    pub tracks: Vec<Track>,
    pub clips: Vec<PlaylistClip>,
    pub mixer_buses: Vec<MixerBus>,
    /// Timeline markers, kept sorted by tick.
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// Free-form project notes (LMMS "Project Notes").
    #[serde(default)]
    pub notes: String,
}

impl Default for Project {
    fn default() -> Self {
        Self::demo_studio_beat()
    }
}

impl Project {
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    pub fn channel_by_id(&self, channel_id: u32) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == channel_id)
    }

    pub fn pattern_by_id(&self, pattern_id: u32) -> Option<&Pattern> {
        self.patterns.iter().find(|p| p.id == pattern_id)
    }

    /// Instrument a playlist track belongs to: the first channel routed to the track's mixer
    /// channel. Tracks made with "+ Add Track" always share their instrument's mixer channel.
    pub fn track_channel(&self, track_idx: usize) -> Option<u32> {
        let bus = self.tracks.get(track_idx)?.mixer_bus;
        self.channels.iter().find(|c| c.mixer_bus == bus).map(|c| c.id)
    }

    /// Channels that have notes or active steps in pattern `pattern_id`, in channel order.
    pub fn pattern_content_channels(&self, pattern_id: u32) -> Vec<u32> {
        let Some(pat) = self.pattern_by_id(pattern_id) else {
            return Vec::new();
        };
        self.channels
            .iter()
            .map(|c| c.id)
            .filter(|&id| {
                pat.notes_for_channel(id).is_some_and(|n| !n.is_empty())
                    || pat.steps_for_channel(id).is_some_and(|s| s.iter().any(|st| st.active))
            })
            .collect()
    }

    /// Adds a marker at `tick` (replacing the name of one already there) and keeps the list sorted.
    pub fn add_marker(&mut self, tick: u32, name: impl Into<String>) {
        let name = name.into();
        match self.markers.binary_search_by_key(&tick, |m| m.tick) {
            Ok(i) => self.markers[i].name = name,
            Err(i) => self.markers.insert(i, Marker { tick, name }),
        }
    }

    /// First marker strictly after `tick`.
    pub fn next_marker_after(&self, tick: u32) -> Option<&Marker> {
        self.markers.iter().find(|m| m.tick > tick)
    }

    /// Last marker strictly before `tick`.
    pub fn prev_marker_before(&self, tick: u32) -> Option<&Marker> {
        self.markers.iter().rev().find(|m| m.tick < tick)
    }

    /// Returns the end tick of the latest playlist clip (or 4 bars if empty).
    pub fn song_length_ticks(&self) -> u32 {
        let bar_ticks = u32::from(self.ppq.max(1)) * 4;
        self.clips
            .iter()
            .map(|c| c.start_tick.saturating_add(c.length_ticks))
            .max()
            .unwrap_or(bar_ticks * 4)
            .max(bar_ticks)
    }

    /// Creates a standard 17-bus mixer bank: 1 Master bus (`0`) + 16 Insert buses (`1..=16`).
    pub fn default_mixer_buses() -> Vec<MixerBus> {
        let mut mixer_buses =
            Vec::with_capacity(1 + MAX_INSERT_BUSES);
        mixer_buses.push(
            MixerBus::new("Master").with_color(ColorRgba::from_rgb(0xCE, 0x79, 0xFF)),
        );
        for i in 1..=MAX_INSERT_BUSES {
            let color = CHANNEL_PALETTE[(i - 1) % CHANNEL_PALETTE.len()];
            mixer_buses.push(MixerBus::new(format!("Insert {i}")).with_color(color));
        }
        mixer_buses
    }
}
