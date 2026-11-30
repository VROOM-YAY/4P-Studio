//! Zero-allocation polyphonic synthesizers (`ThreeXOscSynth` and `FmSynth`).

use crate::env::{DahdsrEnvelope, DahdsrParams};
use crate::filter::{FilterMode, StereoStateVariableFilter};
use crate::osc::{
    equal_power_pan, midi_to_hz_f32, sanitize_sample, select_voice_slot, Oscillator, Waveform,
};
use crate::SynthInstrument;
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

pub const SYNTH_VOICES: usize = 16;

/// Frames a synth voice renders per pass through its envelope / oscillator / filter loops.
const VOICE_BLOCK: usize = 64;

/// Single oscillator slot configuration for `ThreeXOscSynth`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OscSlotParams {
    pub waveform: Waveform,
    pub coarse_semitones: i8,
    pub fine_cents: f32,
    pub phase: f32,
    /// Stereo detune spread between left and right channels in cents (`-50.0..=50.0`).
    pub stereo_detune: f32,
}

impl Default for OscSlotParams {
    fn default() -> Self {
        Self {
            waveform: Waveform::Saw,
            coarse_semitones: 0,
            fine_cents: 0.0,
            phase: 0.0,
            stereo_detune: 4.0,
        }
    }
}

/// Complete serializable parameters for `ThreeXOscSynth`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ThreeXOscParams {
    pub osc1: OscSlotParams,
    pub osc2: OscSlotParams,
    pub osc3: OscSlotParams,
    pub osc2_mix: f32,
    pub osc3_mix: f32,
    pub am_osc3: bool,
    pub filter_mode: FilterMode,
    pub filter_cutoff_hz: f32,
    pub filter_resonance: f32,
    pub envelope: DahdsrParams,
    pub gain: f32,
}

impl Default for ThreeXOscParams {
    fn default() -> Self {
        Self {
            osc1: OscSlotParams {
                waveform: Waveform::Saw,
                coarse_semitones: 0,
                fine_cents: 0.0,
                phase: 0.0,
                stereo_detune: 6.0,
            },
            osc2: OscSlotParams {
                waveform: Waveform::Saw,
                coarse_semitones: -12,
                fine_cents: 7.0,
                phase: 0.25,
                stereo_detune: 8.0,
            },
            osc3: OscSlotParams {
                waveform: Waveform::Triangle,
                coarse_semitones: -24,
                fine_cents: -5.0,
                phase: 0.5,
                stereo_detune: 0.0,
            },
            osc2_mix: 0.5,
            osc3_mix: 0.35,
            am_osc3: false,
            filter_mode: FilterMode::LowPass,
            filter_cutoff_hz: 8_500.0,
            filter_resonance: 0.15,
            envelope: DahdsrParams {
                delay_s: 0.0,
                attack_s: 0.005,
                hold_s: 0.0,
                decay_s: 0.25,
                sustain: 0.75,
                release_s: 0.18,
            },
            gain: 0.35,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ThreeXOscVoice {
    active: bool,
    released: bool,
    pitch: u8,
    velocity: f32,
    pan_l: f32,
    pan_r: f32,
    age: u64,
    oscs_l: [Oscillator; 3],
    oscs_r: [Oscillator; 3],
    filter: StereoStateVariableFilter,
    env: DahdsrEnvelope,
}

impl ThreeXOscVoice {
    fn new(seed_base: u32) -> Self {
        Self {
            active: false,
            released: false,
            pitch: 60,
            velocity: 0.0,
            pan_l: FRAC_1_SQRT_2,
            pan_r: FRAC_1_SQRT_2,
            age: 0,
            oscs_l: [
                Oscillator::with_seed(Waveform::Saw, seed_base + 1),
                Oscillator::with_seed(Waveform::Saw, seed_base + 2),
                Oscillator::with_seed(Waveform::Triangle, seed_base + 3),
            ],
            oscs_r: [
                Oscillator::with_seed(Waveform::Saw, seed_base + 101),
                Oscillator::with_seed(Waveform::Saw, seed_base + 102),
                Oscillator::with_seed(Waveform::Triangle, seed_base + 103),
            ],
            filter: StereoStateVariableFilter::default(),
            env: DahdsrEnvelope::default(),
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.released = false;
        self.velocity = 0.0;
        self.age = 0;
        for o in &mut self.oscs_l {
            o.reset();
        }
        for o in &mut self.oscs_r {
            o.reset();
        }
        self.filter.reset();
        self.env.reset();
    }
}

/// 16-voice polyphonic 3-oscillator subtractive synthesizer modeled after FL Studio's `3x Osc`.
///
/// Uses fixed-size voice arrays (`[ThreeXOscVoice; 16]`) with zero heap allocations in `process_stereo`.
#[derive(Debug, Clone)]
pub struct ThreeXOscSynth {
    pub params: ThreeXOscParams,
    voices: [ThreeXOscVoice; SYNTH_VOICES],
    age_counter: u64,
}

impl Default for ThreeXOscSynth {
    fn default() -> Self {
        Self::new(ThreeXOscParams::default())
    }
}

impl ThreeXOscSynth {
    pub fn new(params: ThreeXOscParams) -> Self {
        let voices = std::array::from_fn(|i| ThreeXOscVoice::new((i as u32 + 1) * 1009));
        Self {
            params,
            voices,
            age_counter: 0,
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    pub fn note_on(&mut self, pitch: u8, vel: f32, pan: f32) {
        let velocity = if vel.is_finite() {
            vel.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if velocity <= 0.0 {
            self.note_off(pitch);
            return;
        }

        let idx = self.allocate_voice(pitch);
        self.age_counter = self.age_counter.wrapping_add(1);
        let age = self.age_counter;
        let (pan_l, pan_r) = equal_power_pan(pan);
        let slots = [self.params.osc1, self.params.osc2, self.params.osc3];

        let v = &mut self.voices[idx];
        v.active = true;
        v.released = false;
        v.pitch = pitch;
        v.velocity = velocity;
        v.pan_l = pan_l;
        v.pan_r = pan_r;
        v.age = age;

        for (s_idx, slot) in slots.iter().enumerate() {
            v.oscs_l[s_idx].set_waveform(slot.waveform);
            v.oscs_r[s_idx].set_waveform(slot.waveform);
            v.oscs_l[s_idx].reset_phase(slot.phase);
            v.oscs_r[s_idx].reset_phase(slot.phase);
        }

        v.filter.reset();
        v.filter.set_params(
            self.params.filter_mode,
            self.params.filter_cutoff_hz,
            self.params.filter_resonance,
        );
        v.env.set_params(self.params.envelope);
        v.env.note_on();
    }

    pub fn note_off(&mut self, pitch: u8) {
        for v in &mut self.voices {
            if v.active && !v.released && v.pitch == pitch {
                v.released = true;
                v.env.note_off();
            }
        }
    }

    pub fn all_notes_off(&mut self) {
        for v in &mut self.voices {
            if v.active {
                v.released = true;
                v.env.note_off();
            }
        }
    }

    pub fn reset(&mut self) {
        for v in &mut self.voices {
            v.reset();
        }
        self.age_counter = 0;
    }

    /// Renders stereo audio, overwriting `left` and `right` up to `left.len().min(right.len())`.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        left[..len].fill(0.0);
        right[..len].fill(0.0);
        self.process_stereo_add(&mut left[..len], &mut right[..len], sample_rate);
    }

    /// Renders stereo audio and sums into existing `left` and `right` buffers.
    pub fn process_stereo_add(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 {
            return;
        }
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };

        let osc2_mix = self.params.osc2_mix.clamp(0.0, 1.0);
        let osc3_mix = self.params.osc3_mix.clamp(0.0, 1.0);
        let am_osc3 = self.params.am_osc3;
        let master_gain = if self.params.gain.is_finite() {
            self.params.gain.clamp(0.0, 2.0)
        } else {
            0.35
        };
        let slots = [self.params.osc1, self.params.osc2, self.params.osc3];

        for v in &mut self.voices {
            if !v.active {
                continue;
            }

            v.filter.set_params(
                self.params.filter_mode,
                self.params.filter_cutoff_hz,
                self.params.filter_resonance,
            );
            v.env.set_params(self.params.envelope);
            for (s_idx, slot) in slots.iter().enumerate() {
                v.oscs_l[s_idx].set_waveform(slot.waveform);
                v.oscs_r[s_idx].set_waveform(slot.waveform);
            }

            let base_note = f32::from(v.pitch);
            let mut freqs_l = [0.0_f32; 3];
            let mut freqs_r = [0.0_f32; 3];
            for (s_idx, slot) in slots.iter().enumerate() {
                let fine = if slot.fine_cents.is_finite() {
                    slot.fine_cents.clamp(-100.0, 100.0)
                } else {
                    0.0
                };
                let detune = if slot.stereo_detune.is_finite() {
                    slot.stereo_detune.clamp(-50.0, 50.0)
                } else {
                    0.0
                };
                let center_note = base_note + f32::from(slot.coarse_semitones) + fine / 100.0;
                freqs_l[s_idx] = midi_to_hz_f32(center_note - (detune * 0.5) / 100.0);
                freqs_r[s_idx] = midi_to_hz_f32(center_note + (detune * 0.5) / 100.0);
            }

            let norm_add = 1.0 / (1.0 + osc2_mix + osc3_mix);
            let norm_12 = 1.0 / (1.0 + osc2_mix);
            let amp_scale = v.velocity * master_gain;

            // The voice is rendered in short blocks: envelope, then each oscillator, the
            // mix, the filter and the output sum as separate tight loops over small stack
            // buffers. Same samples as the one-sample-at-a-time form, far less overhead.
            let mut pos = 0;
            while pos < len && v.active {
                let want = (len - pos).min(VOICE_BLOCK);
                let mut env = [0.0_f32; VOICE_BLOCK];
                let mut n = want;
                for (i, e) in env[..want].iter_mut().enumerate() {
                    let level = v.env.next_sample(sr);
                    if !v.env.is_active() {
                        v.active = false;
                        n = i;
                        break;
                    }
                    *e = level;
                }
                if n == 0 {
                    break;
                }

                let mut raw_l = [0.0_f32; VOICE_BLOCK];
                let mut raw_r = [0.0_f32; VOICE_BLOCK];
                let mut o2_l = [0.0_f32; VOICE_BLOCK];
                let mut o2_r = [0.0_f32; VOICE_BLOCK];
                let mut o3_l = [0.0_f32; VOICE_BLOCK];
                let mut o3_r = [0.0_f32; VOICE_BLOCK];
                v.oscs_l[0].render_block(freqs_l[0], sr, &mut raw_l[..n]);
                v.oscs_r[0].render_block(freqs_r[0], sr, &mut raw_r[..n]);
                if osc2_mix > 0.0 {
                    v.oscs_l[1].render_block(freqs_l[1], sr, &mut o2_l[..n]);
                    v.oscs_r[1].render_block(freqs_r[1], sr, &mut o2_r[..n]);
                }
                if osc3_mix > 0.0 {
                    v.oscs_l[2].render_block(freqs_l[2], sr, &mut o3_l[..n]);
                    v.oscs_r[2].render_block(freqs_r[2], sr, &mut o3_r[..n]);
                }

                if am_osc3 {
                    for i in 0..n {
                        let mix12_l = (raw_l[i] + osc2_mix * o2_l[i]) * norm_12;
                        let mix12_r = (raw_r[i] + osc2_mix * o2_r[i]) * norm_12;
                        let am_l = (1.0 - osc3_mix) + osc3_mix * (0.5 + 0.5 * o3_l[i]);
                        let am_r = (1.0 - osc3_mix) + osc3_mix * (0.5 + 0.5 * o3_r[i]);
                        raw_l[i] = mix12_l * am_l;
                        raw_r[i] = mix12_r * am_r;
                    }
                } else {
                    for i in 0..n {
                        raw_l[i] = (raw_l[i] + osc2_mix * o2_l[i] + osc3_mix * o3_l[i]) * norm_add;
                        raw_r[i] = (raw_r[i] + osc2_mix * o2_r[i] + osc3_mix * o3_r[i]) * norm_add;
                    }
                }

                v.filter.process_block(&mut raw_l[..n], &mut raw_r[..n], sr);

                let out_l = &mut left[pos..pos + n];
                let out_r = &mut right[pos..pos + n];
                for i in 0..n {
                    let amp = env[i] * amp_scale;
                    out_l[i] = sanitize_sample(out_l[i] + raw_l[i] * amp * v.pan_l);
                    out_r[i] = sanitize_sample(out_r[i] + raw_r[i] * amp * v.pan_r);
                }
                pos += n;
            }
        }
    }

    fn allocate_voice(&self, pitch: u8) -> usize {
        select_voice_slot(&self.voices, pitch, |v| {
            (v.active, v.released, v.pitch, v.env.level(), v.age)
        })
    }
}

impl SynthInstrument for ThreeXOscSynth {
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

/// Serializable parameters for `FmSynth` (2-operator FM with mod envelope & feedback).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FmSynthParams {
    pub carrier_ratio: f32,
    pub modulator_ratio: f32,
    /// Peak modulation index in radians (`0.0..=16.0`).
    pub mod_index: f32,
    /// Modulator self-feedback (`0.0..=1.0`).
    pub feedback: f32,
    pub mod_envelope: DahdsrParams,
    pub amp_envelope: DahdsrParams,
    pub filter_mode: FilterMode,
    pub filter_cutoff_hz: f32,
    pub filter_resonance: f32,
    pub gain: f32,
}

impl Default for FmSynthParams {
    fn default() -> Self {
        Self {
            carrier_ratio: 1.0,
            modulator_ratio: 2.0,
            mod_index: 2.5,
            feedback: 0.15,
            mod_envelope: DahdsrParams {
                delay_s: 0.0,
                attack_s: 0.002,
                hold_s: 0.0,
                decay_s: 0.35,
                sustain: 0.25,
                release_s: 0.15,
            },
            amp_envelope: DahdsrParams {
                delay_s: 0.0,
                attack_s: 0.004,
                hold_s: 0.0,
                decay_s: 0.3,
                sustain: 0.7,
                release_s: 0.2,
            },
            filter_mode: FilterMode::LowPass,
            filter_cutoff_hz: 14_000.0,
            filter_resonance: 0.1,
            gain: 0.35,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct FmVoice {
    active: bool,
    released: bool,
    pitch: u8,
    velocity: f32,
    pan_l: f32,
    pan_r: f32,
    age: u64,
    carrier: Oscillator,
    modulator: Oscillator,
    prev_mod: f32,
    prev_mod2: f32,
    mod_env: DahdsrEnvelope,
    amp_env: DahdsrEnvelope,
    filter: StereoStateVariableFilter,
}

impl FmVoice {
    fn new() -> Self {
        Self {
            active: false,
            released: false,
            pitch: 60,
            velocity: 0.0,
            pan_l: FRAC_1_SQRT_2,
            pan_r: FRAC_1_SQRT_2,
            age: 0,
            carrier: Oscillator::new(Waveform::Sine),
            modulator: Oscillator::new(Waveform::Sine),
            prev_mod: 0.0,
            prev_mod2: 0.0,
            mod_env: DahdsrEnvelope::default(),
            amp_env: DahdsrEnvelope::default(),
            filter: StereoStateVariableFilter::default(),
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.released = false;
        self.velocity = 0.0;
        self.age = 0;
        self.carrier.reset();
        self.modulator.reset();
        self.prev_mod = 0.0;
        self.prev_mod2 = 0.0;
        self.mod_env.reset();
        self.amp_env.reset();
        self.filter.reset();
    }
}

/// 16-voice polyphonic 2-operator FM synthesizer with mod envelope, feedback, and SVF filter.
#[derive(Debug, Clone)]
pub struct FmSynth {
    pub params: FmSynthParams,
    voices: [FmVoice; SYNTH_VOICES],
    age_counter: u64,
}

impl Default for FmSynth {
    fn default() -> Self {
        Self::new(FmSynthParams::default())
    }
}

impl FmSynth {
    pub fn new(params: FmSynthParams) -> Self {
        Self {
            params,
            voices: [FmVoice::new(); SYNTH_VOICES],
            age_counter: 0,
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    pub fn note_on(&mut self, pitch: u8, vel: f32, pan: f32) {
        let velocity = if vel.is_finite() {
            vel.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if velocity <= 0.0 {
            self.note_off(pitch);
            return;
        }

        let idx = self.allocate_voice(pitch);
        self.age_counter = self.age_counter.wrapping_add(1);
        let age = self.age_counter;
        let (pan_l, pan_r) = equal_power_pan(pan);

        let v = &mut self.voices[idx];
        v.active = true;
        v.released = false;
        v.pitch = pitch;
        v.velocity = velocity;
        v.pan_l = pan_l;
        v.pan_r = pan_r;
        v.age = age;
        v.carrier.reset();
        v.modulator.reset();
        v.prev_mod = 0.0;
        v.prev_mod2 = 0.0;
        v.mod_env.set_params(self.params.mod_envelope);
        v.amp_env.set_params(self.params.amp_envelope);
        v.mod_env.note_on();
        v.amp_env.note_on();
        v.filter.reset();
        v.filter.set_params(
            self.params.filter_mode,
            self.params.filter_cutoff_hz,
            self.params.filter_resonance,
        );
    }

    pub fn note_off(&mut self, pitch: u8) {
        for v in &mut self.voices {
            if v.active && !v.released && v.pitch == pitch {
                v.released = true;
                v.mod_env.note_off();
                v.amp_env.note_off();
            }
        }
    }

    pub fn all_notes_off(&mut self) {
        for v in &mut self.voices {
            if v.active {
                v.released = true;
                v.mod_env.note_off();
                v.amp_env.note_off();
            }
        }
    }

    pub fn reset(&mut self) {
        for v in &mut self.voices {
            v.reset();
        }
        self.age_counter = 0;
    }

    /// Renders stereo audio, overwriting `left` and `right` up to `left.len().min(right.len())`.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        left[..len].fill(0.0);
        right[..len].fill(0.0);
        self.process_stereo_add(&mut left[..len], &mut right[..len], sample_rate);
    }

    /// Renders stereo audio and sums into existing `left` and `right` buffers.
    pub fn process_stereo_add(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 {
            return;
        }
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };

        let c_ratio = self.params.carrier_ratio.clamp(0.125, 16.0);
        let m_ratio = self.params.modulator_ratio.clamp(0.125, 16.0);
        let mod_index = self.params.mod_index.clamp(0.0, 24.0);
        let feedback = self.params.feedback.clamp(0.0, 1.0) * 0.35;
        let master_gain = if self.params.gain.is_finite() {
            self.params.gain.clamp(0.0, 2.0)
        } else {
            0.35
        };

        for v in &mut self.voices {
            if !v.active {
                continue;
            }

            v.filter.set_params(
                self.params.filter_mode,
                self.params.filter_cutoff_hz,
                self.params.filter_resonance,
            );
            v.mod_env.set_params(self.params.mod_envelope);
            v.amp_env.set_params(self.params.amp_envelope);

            let base_hz = midi_to_hz_f32(f32::from(v.pitch));
            let car_hz = base_hz * c_ratio;
            let mod_hz = base_hz * m_ratio;

            for i in 0..len {
                let amp_env = v.amp_env.next_sample(sr);
                if !v.amp_env.is_active() {
                    v.active = false;
                    break;
                }
                let mod_env = v.mod_env.next_sample(sr);

                let fb_cycles = (v.prev_mod + v.prev_mod2) * 0.5 * feedback;
                let mod_sig = v.modulator.next_sample_pm(mod_hz, fb_cycles, sr);
                v.prev_mod2 = v.prev_mod;
                v.prev_mod = mod_sig;

                let pm_cycles = (mod_sig * mod_index * mod_env) / TAU;
                let car_sig = v.carrier.next_sample_pm(car_hz, pm_cycles, sr);

                let (filt_l, filt_r) = v.filter.process_frame(car_sig, car_sig, sr);
                let amp = amp_env * v.velocity * master_gain;
                left[i] = sanitize_sample(left[i] + filt_l * amp * v.pan_l);
                right[i] = sanitize_sample(right[i] + filt_r * amp * v.pan_r);
            }
        }
    }

    fn allocate_voice(&self, pitch: u8) -> usize {
        select_voice_slot(&self.voices, pitch, |v| {
            (v.active, v.released, v.pitch, v.amp_env.level(), v.age)
        })
    }
}

impl SynthInstrument for FmSynth {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_x_osc_renders_stereo_and_releases_cleanly() {
        let mut synth = ThreeXOscSynth::default();
        synth.params.am_osc3 = true;
        synth.note_on(60, 0.9, -0.3);
        synth.note_on(64, 0.8, 0.3);
        assert_eq!(synth.active_voices(), 2);

        let mut l = [0.0_f32; 1024];
        let mut r = [0.0_f32; 1024];
        synth.process_stereo(&mut l, &mut r, 48_000.0);

        let energy: f32 = l.iter().chain(r.iter()).map(|x| x * x).sum();
        assert!(energy > 0.1);
        for &s in l.iter().chain(r.iter()) {
            assert!(s.is_finite() && s.abs() <= 1.5);
        }

        synth.all_notes_off();
        for _ in 0..30 {
            synth.process_stereo(&mut l, &mut r, 48_000.0);
        }
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn fm_synth_renders_finite_harmonics() {
        let mut fm = FmSynth::default();
        fm.params.feedback = 0.7;
        fm.note_on(57, 1.0, 0.0);

        let mut l = [0.0_f32; 2048];
        let mut r = [0.0_f32; 2048];
        fm.process_stereo(&mut l, &mut r, 48_000.0);

        let energy: f32 = l.iter().map(|x| x * x).sum();
        assert!(energy > 0.1);
        assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 1.5));
        assert!(r.iter().all(|x| x.is_finite() && x.abs() <= 1.5));
    }
}
