//! Zero-allocation 16-pad polyphonic/choke-capable drum synthesizer and sample-kit player (`FPC`-style).

use crate::fastmath::{fast_exp, fast_tanh, sin_cycle, wrap01};
use crate::filter::{FilterMode, StateVariableFilter};
use crate::osc::{equal_power_pan, sanitize_sample, stereo_balance_pan, XorShift32};
use crate::SynthInstrument;
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};
use std::sync::Arc;

pub const DRUM_PADS: usize = 16;
const DRUM_VOICES: usize = 32;

/// Synthesized drum voice architectures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DrumKind {
    #[default]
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

#[derive(Debug, Clone)]
struct LoadedPadSample {
    sample_rate: f32,
    samples: Arc<[[f32; 2]]>,
}

/// Configuration and optional sample override for one pad of `DrumSynthKit`.
#[derive(Debug, Clone)]
pub struct DrumPad {
    pub kind: DrumKind,
    pub level: f32,
    pub pan: f32,
    pub tune_semitones: f32,
    pub decay: f32,
    pub mute: bool,
    pub choke_group: Option<u8>,
    pub midi_note: u8,
    sample: Option<LoadedPadSample>,
}

impl DrumPad {
    pub fn new(kind: DrumKind, midi_note: u8) -> Self {
        let choke_group = match kind {
            DrumKind::ClosedHat | DrumKind::OpenHat => Some(1),
            _ => None,
        };
        Self {
            kind,
            level: 0.85,
            pan: 0.0,
            tune_semitones: 0.0,
            decay: 1.0,
            mute: false,
            choke_group,
            midi_note,
            sample: None,
        }
    }

    pub fn has_sample(&self) -> bool {
        self.sample.is_some()
    }
}

/// Serializable snapshot of pad settings (excluding `Arc` sample buffers).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrumPadParams {
    pub kind: DrumKind,
    pub level: f32,
    pub pan: f32,
    pub tune_semitones: f32,
    pub decay: f32,
    pub mute: bool,
    pub choke_group: Option<u8>,
    pub midi_note: u8,
}

impl From<&DrumPad> for DrumPadParams {
    fn from(pad: &DrumPad) -> Self {
        Self {
            kind: pad.kind,
            level: pad.level,
            pan: pad.pan,
            tune_semitones: pad.tune_semitones,
            decay: pad.decay,
            mute: pad.mute,
            choke_group: pad.choke_group,
            midi_note: pad.midi_note,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct DrumVoice {
    active: bool,
    pad_idx: usize,
    kind: DrumKind,
    velocity: f32,
    pan_l: f32,
    pan_r: f32,
    bal_l: f32,
    bal_r: f32,
    age: u64,
    elapsed_s: f32,
    phase: f32,
    phase_b: f32,
    hat_phases: [f32; 6],
    sample_pos: f64,
    choke_gain: f32,
    choking: bool,
    rng: XorShift32,
    filter: StateVariableFilter,
}

impl DrumVoice {
    fn new(seed: u32) -> Self {
        Self {
            active: false,
            pad_idx: 0,
            kind: DrumKind::Kick,
            velocity: 0.0,
            pan_l: FRAC_1_SQRT_2,
            pan_r: FRAC_1_SQRT_2,
            bal_l: 1.0,
            bal_r: 1.0,
            age: 0,
            elapsed_s: 0.0,
            phase: 0.0,
            phase_b: 0.0,
            hat_phases: [0.0; 6],
            sample_pos: 0.0,
            choke_gain: 1.0,
            choking: false,
            rng: XorShift32::new(seed),
            filter: StateVariableFilter::default(),
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.elapsed_s = 0.0;
        self.phase = 0.0;
        self.phase_b = 0.0;
        self.hat_phases = [0.0; 6];
        self.sample_pos = 0.0;
        self.choke_gain = 1.0;
        self.choking = false;
        self.filter.reset();
    }
}

/// 16-pad polyphonic drum kit with synthesized voices, sample overrides, and choke groups.
#[derive(Debug, Clone)]
pub struct DrumSynthKit {
    pub pads: [DrumPad; DRUM_PADS],
    pub master_gain: f32,
    voices: [DrumVoice; DRUM_VOICES],
    age_counter: u64,
}

impl Default for DrumSynthKit {
    fn default() -> Self {
        Self::new()
    }
}

impl DrumSynthKit {
    pub fn new() -> Self {
        let pads = [
            DrumPad::new(DrumKind::Kick, 36),
            DrumPad::new(DrumKind::Rim, 37),
            DrumPad::new(DrumKind::Snare, 38),
            DrumPad::new(DrumKind::Clap, 39),
            DrumPad::new(DrumKind::Sub808, 40),
            DrumPad::new(DrumKind::LowTom, 41),
            DrumPad::new(DrumKind::ClosedHat, 42),
            {
                let mut p = DrumPad::new(DrumKind::LowTom, 43);
                p.tune_semitones = 3.0;
                p
            },
            DrumPad::new(DrumKind::ClosedHat, 44),
            DrumPad::new(DrumKind::MidTom, 45),
            DrumPad::new(DrumKind::OpenHat, 46),
            DrumPad::new(DrumKind::HighTom, 47),
            DrumPad::new(DrumKind::Perc, 48),
            DrumPad::new(DrumKind::Crash, 49),
            {
                let mut p = DrumPad::new(DrumKind::Perc, 50);
                p.tune_semitones = 5.0;
                p
            },
            DrumPad::new(DrumKind::Ride, 51),
        ];
        let voices = std::array::from_fn(|i| DrumVoice::new((i as u32 + 1) * 7919));
        Self {
            pads,
            master_gain: 1.0,
            voices,
            age_counter: 0,
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    /// Assigns a pre-loaded stereo sample buffer (`Arc<[[f32; 2]]>`) to `pad_idx` (`0..16`).
    pub fn set_pad_sample(&mut self, pad_idx: usize, sample_rate: f32, samples: Arc<[[f32; 2]]>) {
        if pad_idx >= DRUM_PADS {
            return;
        }
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };
        for v in &mut self.voices {
            if v.active && v.pad_idx == pad_idx {
                v.reset();
            }
        }
        if samples.is_empty() {
            self.pads[pad_idx].sample = None;
        } else {
            self.pads[pad_idx].sample = Some(LoadedPadSample {
                sample_rate: sr,
                samples,
            });
        }
    }

    /// Clears any pre-loaded sample on `pad_idx`, reverting that pad to synthesis.
    pub fn clear_pad_sample(&mut self, pad_idx: usize) {
        if pad_idx < DRUM_PADS {
            self.pads[pad_idx].sample = None;
        }
    }

    pub fn pad_for_note(&self, pitch: u8) -> Option<usize> {
        if let Some(idx) = self.pads.iter().position(|p| p.midi_note == pitch) {
            return Some(idx);
        }
        if pitch < DRUM_PADS as u8 {
            return Some(usize::from(pitch));
        }
        None
    }

    /// Triggers a specific pad (`0..16`) with `velocity` in `0.0..=1.0` and extra stereo `pan` offset.
    pub fn trigger_pad(&mut self, pad_idx: usize, velocity: f32, pan_offset: f32) {
        if pad_idx >= DRUM_PADS {
            return;
        }
        let vel = if velocity.is_finite() {
            velocity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if vel <= 0.0 || self.pads[pad_idx].mute {
            return;
        }

        let pad_choke = self.pads[pad_idx].choke_group;
        let pad_kind = self.pads[pad_idx].kind;
        let pad_pan = (self.pads[pad_idx].pan + pan_offset).clamp(-1.0, 1.0);

        if let Some(group) = pad_choke {
            for v in &mut self.voices {
                if v.active && self.pads[v.pad_idx].choke_group == Some(group) && v.pad_idx != pad_idx
                {
                    v.choking = true;
                }
            }
        }

        let voice_idx = self.allocate_voice();
        self.age_counter = self.age_counter.wrapping_add(1);
        let age = self.age_counter;
        let (pan_l, pan_r) = equal_power_pan(pad_pan);
        let (bal_l, bal_r) = stereo_balance_pan(pad_pan);

        let v = &mut self.voices[voice_idx];
        v.reset();
        v.active = true;
        v.pad_idx = pad_idx;
        v.kind = pad_kind;
        v.velocity = vel;
        v.pan_l = pan_l;
        v.pan_r = pan_r;
        v.bal_l = bal_l;
        v.bal_r = bal_r;
        v.age = age;

        match pad_kind {
            DrumKind::Snare => v.filter.set_params(FilterMode::HighPass, 1_800.0, 0.2),
            DrumKind::Clap => v.filter.set_params(FilterMode::BandPass, 1_250.0, 0.55),
            DrumKind::ClosedHat | DrumKind::OpenHat => {
                v.filter.set_params(FilterMode::HighPass, 7_200.0, 0.25)
            }
            DrumKind::Crash => v.filter.set_params(FilterMode::HighPass, 4_200.0, 0.2),
            DrumKind::Ride => v.filter.set_params(FilterMode::BandPass, 5_600.0, 0.35),
            DrumKind::Rim => v.filter.set_params(FilterMode::BandPass, 1_650.0, 0.45),
            _ => v.filter.set_params(FilterMode::LowPass, 18_000.0, 0.0),
        }
    }

    pub fn note_on(&mut self, pitch: u8, velocity: f32, pan: f32) {
        if let Some(idx) = self.pad_for_note(pitch) {
            self.trigger_pad(idx, velocity, pan);
        }
    }

    pub fn note_off(&mut self, _pitch: u8) {
        // Drum hits are one-shot triggers.
    }

    pub fn all_notes_off(&mut self) {
        for v in &mut self.voices {
            if v.active {
                v.choking = true;
            }
        }
    }

    pub fn reset(&mut self) {
        for v in &mut self.voices {
            v.reset();
        }
        self.age_counter = 0;
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        left[..len].fill(0.0);
        right[..len].fill(0.0);
        self.process_stereo_add(&mut left[..len], &mut right[..len], sample_rate);
    }

    pub fn process_stereo_add(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 {
            return;
        }
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1_000.0)
        } else {
            48_000.0
        };
        let dt = 1.0 / sr;
        let master = if self.master_gain.is_finite() {
            self.master_gain.clamp(0.0, 2.0)
        } else {
            1.0
        };

        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            let pad = &self.pads[v.pad_idx];
            if pad.mute {
                v.active = false;
                continue;
            }

            let level = pad.level.clamp(0.0, 2.0);
            let tune_ratio = 2.0_f32.powf(pad.tune_semitones.clamp(-24.0, 24.0) / 12.0);
            let decay_scale = pad.decay.clamp(0.05, 4.0);
            let choke_step = 1.0 / (0.004 * sr).max(1.0); // 4ms fast anti-click choke fade

            if let Some(ref smp) = pad.sample {
                let step = f64::from(smp.sample_rate / sr) * f64::from(tune_ratio);
                let data = &smp.samples;
                let n = data.len();
                let amp_base = v.velocity * level * master;
                let decay_rate = if decay_scale < 0.99 {
                    Some(1.0 / (0.6 * decay_scale))
                } else {
                    None
                };

                for i in 0..len {
                    let idx0 = v.sample_pos as usize;
                    if idx0 >= n {
                        v.active = false;
                        break;
                    }
                    let idx1 = (idx0 + 1).min(n - 1);
                    let frac = (v.sample_pos - (idx0 as f64)) as f32;
                    let sl = data[idx0][0] + (data[idx1][0] - data[idx0][0]) * frac;
                    let sr_smp = data[idx0][1] + (data[idx1][1] - data[idx0][1]) * frac;

                    if v.choking {
                        v.choke_gain = (v.choke_gain - choke_step).max(0.0);
                        if v.choke_gain <= 0.0 {
                            v.active = false;
                            break;
                        }
                    }

                    let env = if let Some(rate) = decay_rate {
                        fast_exp(-v.elapsed_s * rate)
                    } else {
                        1.0
                    };
                    if env < 1.0e-4 {
                        v.active = false;
                        break;
                    }

                    let gain = amp_base * env * v.choke_gain;
                    left[i] = sanitize_sample(left[i] + sl * gain * v.bal_l);
                    right[i] = sanitize_sample(right[i] + sr_smp * gain * v.bal_r);

                    v.sample_pos += step;
                    v.elapsed_s += dt;
                }
                continue;
            }

            // Synthesized drum voice
            for i in 0..len {
                if v.choking {
                    v.choke_gain = (v.choke_gain - choke_step).max(0.0);
                    if v.choke_gain <= 0.0 {
                        v.active = false;
                        break;
                    }
                }

                let t = v.elapsed_s;
                let (sample, still_alive) =
                    synth_drum_sample(v, tune_ratio, decay_scale, t, dt, sr);
                if !still_alive {
                    v.active = false;
                    break;
                }

                let out = sanitize_sample(sample) * v.velocity * level * master * v.choke_gain;
                left[i] = sanitize_sample(left[i] + out * v.pan_l);
                right[i] = sanitize_sample(right[i] + out * v.pan_r);
                v.elapsed_s += dt;
            }
        }
    }

    fn allocate_voice(&self) -> usize {
        if let Some((idx, _)) = self.voices.iter().enumerate().find(|(_, v)| !v.active) {
            return idx;
        }
        let mut oldest_idx = 0;
        let mut oldest_age = u64::MAX;
        for (i, v) in self.voices.iter().enumerate() {
            if v.age < oldest_age {
                oldest_age = v.age;
                oldest_idx = i;
            }
        }
        oldest_idx
    }
}

impl SynthInstrument for DrumSynthKit {
    fn note_on(&mut self, pitch: u8, velocity: f32, pan: f32) {
        self.note_on(pitch, velocity, pan);
    }

    fn note_off(&mut self, pitch: u8) {
        self.note_off(pitch);
    }

    fn all_notes_off(&mut self) {
        self.all_notes_off();
    }

    fn reset(&mut self) {
        self.reset();
    }

    fn active_voices(&self) -> usize {
        self.active_voices()
    }

    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        self.process_stereo(left, right, sample_rate);
    }
}

#[inline]
fn synth_drum_sample(
    v: &mut DrumVoice,
    tune_ratio: f32,
    decay_scale: f32,
    t: f32,
    dt: f32,
    sr: f32,
) -> (f32, bool) {
    match v.kind {
        DrumKind::Kick => {
            let max_t = 0.45 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            let pitch_env = fast_exp(-t / 0.028);
            let freq = (48.0 + 135.0 * pitch_env) * tune_ratio;
            v.phase = wrap01(v.phase + freq * dt);
            let body = sin_cycle(v.phase);
            let click = (1.0 - (t / 0.004).min(1.0)) * v.rng.next_bipolar() * 0.35;
            let amp = fast_exp(-t / (0.14 * decay_scale));
            let out = fast_tanh((body * amp + click) * 1.45);
            (out, amp > 1e-4)
        }
        DrumKind::Sub808 => {
            let max_t = 1.4 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            let pitch_env = fast_exp(-t / 0.022);
            let freq = (46.0 + 90.0 * pitch_env) * tune_ratio;
            v.phase = wrap01(v.phase + freq * dt);
            let sub = sin_cycle(v.phase);
            let click = fast_exp(-t / 0.002) * 0.25;
            let amp = fast_exp(-t / (0.48 * decay_scale));
            let out = fast_tanh((sub * amp + click) * 1.3);
            (out, amp > 1e-4)
        }
        DrumKind::Snare => {
            let max_t = 0.4 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            let pitch_env = fast_exp(-t / 0.025);
            let freq = (175.0 + 140.0 * pitch_env) * tune_ratio;
            v.phase = wrap01(v.phase + freq * dt);
            let body = sin_cycle(v.phase) * fast_exp(-t / (0.075 * decay_scale));
            let noise = v.filter.process(v.rng.next_bipolar(), sr)
                * fast_exp(-t / (0.11 * decay_scale));
            let out = fast_tanh((body * 0.65 + noise * 0.85) * 1.25);
            (out, t < max_t && fast_exp(-t / (0.11 * decay_scale)) > 1e-4)
        }
        DrumKind::Clap => {
            let max_t = 0.45 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            // 4-burst clap transient followed by resonant noise tail.
            let mut burst = 0.0_f32;
            for offset in [0.0_f32, 0.011, 0.022, 0.033] {
                if t >= offset {
                    burst += fast_exp(-(t - offset) / 0.008);
                }
            }
            let tail = if t >= 0.033 {
                fast_exp(-(t - 0.033) / (0.11 * decay_scale))
            } else {
                0.0
            };
            let filtered = v.filter.process(v.rng.next_bipolar(), sr);
            let out = (filtered * (burst * 0.45 + tail * 0.7)).clamp(-1.0, 1.0);
            (out, (burst + tail) > 1e-4 || t < 0.04)
        }
        DrumKind::ClosedHat | DrumKind::OpenHat => {
            let is_open = v.kind == DrumKind::OpenHat;
            let tau = if is_open { 0.24 } else { 0.032 } * decay_scale;
            let max_t = tau * 5.0;
            if t > max_t {
                return (0.0, false);
            }
            const RATIOS: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];
            let mut metal = 0.0_f32;
            for (idx, base_f) in RATIOS.iter().enumerate() {
                v.hat_phases[idx] = wrap01(v.hat_phases[idx] + base_f * tune_ratio * dt);
                metal += if v.hat_phases[idx] < 0.5 { 1.0 } else { -1.0 };
            }
            metal /= 6.0;
            let raw = metal * 0.65 + v.rng.next_bipolar() * 0.35;
            let filtered = v.filter.process(raw, sr);
            let amp = fast_exp(-t / tau);
            ((filtered * amp * 0.9).clamp(-1.0, 1.0), amp > 1e-4)
        }
        DrumKind::Rim => {
            let max_t = 0.09 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            v.phase = wrap01(v.phase + 440.0 * tune_ratio * dt);
            v.phase_b = wrap01(v.phase_b + 1680.0 * tune_ratio * dt);
            let tone = sin_cycle(v.phase) * 0.5 + sin_cycle(v.phase_b) * 0.5;
            let snap = v.filter.process(v.rng.next_bipolar(), sr) * fast_exp(-t / 0.008);
            let amp = fast_exp(-t / (0.022 * decay_scale));
            (fast_tanh((tone * amp + snap * 0.5) * 1.2), amp > 1e-4)
        }
        DrumKind::LowTom | DrumKind::MidTom | DrumKind::HighTom => {
            let base = match v.kind {
                DrumKind::LowTom => 82.0,
                DrumKind::MidTom => 122.0,
                _ => 172.0,
            };
            let max_t = 0.65 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            let pitch_env = fast_exp(-t / 0.045);
            let freq = base * (1.0 + 0.85 * pitch_env) * tune_ratio;
            v.phase = wrap01(v.phase + freq * dt);
            let body = sin_cycle(v.phase);
            let attack = v.rng.next_bipolar() * fast_exp(-t / 0.006) * 0.18;
            let amp = fast_exp(-t / (0.18 * decay_scale));
            (fast_tanh((body * amp + attack) * 1.2), amp > 1e-4)
        }
        DrumKind::Crash | DrumKind::Ride => {
            let is_crash = v.kind == DrumKind::Crash;
            let tau = if is_crash { 0.55 } else { 0.35 } * decay_scale;
            if t > tau * 5.0 {
                return (0.0, false);
            }
            const RATIOS: [f32; 6] = [243.0, 357.0, 489.0, 617.0, 791.0, 1043.0];
            let mut metal = 0.0_f32;
            for (idx, base_f) in RATIOS.iter().enumerate() {
                v.hat_phases[idx] = wrap01(v.hat_phases[idx] + base_f * tune_ratio * dt);
                metal += if v.hat_phases[idx] < 0.5 { 1.0 } else { -1.0 };
            }
            metal /= 6.0;
            let ping = if !is_crash {
                v.phase = wrap01(v.phase + 920.0 * tune_ratio * dt);
                sin_cycle(v.phase) * fast_exp(-t / 0.06) * 0.35
            } else {
                0.0
            };
            let filtered = v.filter.process(metal * 0.5 + v.rng.next_bipolar() * 0.5, sr);
            let amp = fast_exp(-t / tau);
            (((filtered * amp + ping) * 0.85).clamp(-1.0, 1.0), amp > 1e-4)
        }
        DrumKind::Perc => {
            let max_t = 0.25 * decay_scale;
            if t > max_t {
                return (0.0, false);
            }
            v.phase_b = wrap01(v.phase_b + 510.0 * tune_ratio * dt);
            let mod_sig = sin_cycle(v.phase_b) * fast_exp(-t / 0.025) * 1.5;
            v.phase = wrap01(v.phase + 330.0 * tune_ratio * dt);
            let sig = sin_cycle(v.phase + mod_sig / TAU);
            let amp = fast_exp(-t / (0.075 * decay_scale));
            ((sig * amp).clamp(-1.0, 1.0), amp > 1e-4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drum_kit_synthesizes_all_kinds_and_chokes_open_hat() {
        let mut kit = DrumSynthKit::new();
        let all_kinds = [
            DrumKind::Kick,
            DrumKind::Snare,
            DrumKind::Clap,
            DrumKind::ClosedHat,
            DrumKind::OpenHat,
            DrumKind::Rim,
            DrumKind::LowTom,
            DrumKind::MidTom,
            DrumKind::HighTom,
            DrumKind::Crash,
            DrumKind::Ride,
            DrumKind::Perc,
            DrumKind::Sub808,
        ];

        for kind in all_kinds {
            kit.reset();
            kit.pads[0].kind = kind;
            kit.trigger_pad(0, 0.95, 0.0);
            let mut l = [0.0_f32; 1024];
            let mut r = [0.0_f32; 1024];
            kit.process_stereo(&mut l, &mut r, 48_000.0);
            let energy: f32 = l.iter().map(|x| x * x).sum();
            assert!(energy > 0.01, "expected sound for {kind:?}");
            assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 1.5));
        }

        // Verify choke group: OpenHat (pad 10) choked by ClosedHat (pad 6).
        kit.reset();
        kit.trigger_pad(10, 1.0, 0.0);
        let mut l = [0.0_f32; 512];
        let mut r = [0.0_f32; 512];
        kit.process_stereo(&mut l, &mut r, 48_000.0);
        assert_eq!(kit.active_voices(), 1);

        kit.trigger_pad(6, 1.0, 0.0);
        for _ in 0..8 {
            kit.process_stereo(&mut l, &mut r, 48_000.0);
        }
        // ClosedHat also decayed quickly; OpenHat was choked within 4ms (192 samples).
        assert!(kit.voices.iter().filter(|v| v.active && v.pad_idx == 10).count() == 0);
    }

    #[test]
    fn drum_kit_plays_preloaded_pad_sample() {
        let mut kit = DrumSynthKit::new();
        let sample: Arc<[[f32; 2]]> = Arc::from(vec![[0.5, -0.5]; 256]);
        kit.set_pad_sample(0, 48_000.0, sample);
        kit.trigger_pad(0, 1.0, 0.0);

        let mut l = [0.0_f32; 512];
        let mut r = [0.0_f32; 512];
        kit.process_stereo(&mut l, &mut r, 48_000.0);
        assert!(l[0].abs() > 0.1);
        assert!(r[0] < -0.1);
        assert_eq!(l[400], 0.0);
    }
}
