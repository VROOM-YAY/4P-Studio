//! Zero-allocation 16-voice polyphonic stereo sample player with linear/cubic resampling.

use crate::env::{DahdsrEnvelope, DahdsrParams};
use crate::filter::{FilterMode, StereoStateVariableFilter};
use crate::osc::{sanitize_sample, select_voice_slot, stereo_balance_pan};
use crate::SynthInstrument;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const SAMPLER_VOICES: usize = 16;

/// Sample interpolation quality mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ResamplingMode {
    Linear,
    #[default]
    Cubic,
}

/// Serializable configuration for `SamplerSynth`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SamplerParams {
    pub root_note: u8,
    pub tune_semitones: f32,
    pub fine_cents: f32,
    pub trim_start: f32,
    pub trim_end: f32,
    pub loop_enabled: bool,
    pub loop_start: f32,
    pub loop_end: f32,
    pub resampling: ResamplingMode,
    pub filter_mode: FilterMode,
    pub filter_cutoff_hz: f32,
    pub filter_resonance: f32,
    pub envelope: DahdsrParams,
    pub gain: f32,
}

impl Default for SamplerParams {
    fn default() -> Self {
        Self {
            root_note: 60,
            tune_semitones: 0.0,
            fine_cents: 0.0,
            trim_start: 0.0,
            trim_end: 1.0,
            loop_enabled: false,
            loop_start: 0.0,
            loop_end: 1.0,
            resampling: ResamplingMode::Cubic,
            filter_mode: FilterMode::LowPass,
            filter_cutoff_hz: 20_000.0,
            filter_resonance: 0.0,
            envelope: DahdsrParams {
                delay_s: 0.0,
                attack_s: 0.002,
                hold_s: 0.0,
                decay_s: 0.05,
                sustain: 1.0,
                release_s: 0.08,
            },
            gain: 0.85,
        }
    }
}

#[derive(Debug, Clone)]
struct LoadedSample {
    sample_rate: f32,
    samples: Arc<[[f32; 2]]>,
}

#[derive(Debug, Clone, Copy)]
struct SamplerVoice {
    active: bool,
    released: bool,
    pitch: u8,
    velocity: f32,
    pan_l: f32,
    pan_r: f32,
    age: u64,
    pos: f64,
    env: DahdsrEnvelope,
    filter: StereoStateVariableFilter,
}

impl SamplerVoice {
    fn new() -> Self {
        Self {
            active: false,
            released: false,
            pitch: 60,
            velocity: 0.0,
            pan_l: 1.0,
            pan_r: 1.0,
            age: 0,
            pos: 0.0,
            env: DahdsrEnvelope::default(),
            filter: StereoStateVariableFilter::default(),
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.released = false;
        self.velocity = 0.0;
        self.age = 0;
        self.pos = 0.0;
        self.env.reset();
        self.filter.reset();
    }
}

/// 16-voice polyphonic sampler reading pre-loaded stereo `Arc<[[f32; 2]]>` buffers.
#[derive(Debug, Clone)]
pub struct SamplerSynth {
    pub params: SamplerParams,
    sample: Option<LoadedSample>,
    voices: [SamplerVoice; SAMPLER_VOICES],
    age_counter: u64,
}

impl Default for SamplerSynth {
    fn default() -> Self {
        Self::new(SamplerParams::default())
    }
}

impl SamplerSynth {
    pub fn new(params: SamplerParams) -> Self {
        Self {
            params,
            sample: None,
            voices: [SamplerVoice::new(); SAMPLER_VOICES],
            age_counter: 0,
        }
    }

    pub fn set_sample(&mut self, sample_rate: f32, samples: Arc<[[f32; 2]]>) {
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };
        self.reset();
        if samples.is_empty() {
            self.sample = None;
        } else {
            self.sample = Some(LoadedSample {
                sample_rate: sr,
                samples,
            });
        }
    }

    pub fn clear_sample(&mut self) {
        self.reset();
        self.sample = None;
    }

    pub fn has_sample(&self) -> bool {
        self.sample.is_some()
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
        let Some(ref smp) = self.sample else {
            return;
        };
        let n = smp.samples.len();
        if n == 0 {
            return;
        }

        let (start_idx, end_idx) = trim_bounds(n, self.params.trim_start, self.params.trim_end);
        if end_idx <= start_idx {
            return;
        }

        let idx = self.allocate_voice(pitch);
        self.age_counter = self.age_counter.wrapping_add(1);
        let age = self.age_counter;
        let (pan_l, pan_r) = stereo_balance_pan(pan);

        let v = &mut self.voices[idx];
        v.active = true;
        v.released = false;
        v.pitch = pitch;
        v.velocity = velocity;
        v.pan_l = pan_l;
        v.pan_r = pan_r;
        v.age = age;
        v.pos = start_idx as f64;
        v.env.set_params(self.params.envelope);
        v.env.note_on();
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
        let Some(ref smp) = self.sample else {
            return;
        };
        let data = &smp.samples;
        let n = data.len();
        if n == 0 {
            return;
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };
        let (trim_s, trim_e) = trim_bounds(n, self.params.trim_start, self.params.trim_end);
        if trim_e <= trim_s {
            return;
        }
        let (loop_s, loop_e) = if self.params.loop_enabled {
            let (ls, le) = trim_bounds(n, self.params.loop_start, self.params.loop_end);
            (ls.max(trim_s), le.min(trim_e))
        } else {
            (trim_s, trim_e)
        };
        let can_loop = self.params.loop_enabled && loop_e > loop_s + 1;
        let master_gain = if self.params.gain.is_finite() {
            self.params.gain.clamp(0.0, 2.0)
        } else {
            0.85
        };

        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            v.env.set_params(self.params.envelope);
            v.filter.set_params(
                self.params.filter_mode,
                self.params.filter_cutoff_hz,
                self.params.filter_resonance,
            );

            let semis = (f32::from(v.pitch) - f32::from(self.params.root_note))
                + self.params.tune_semitones.clamp(-48.0, 48.0)
                + self.params.fine_cents.clamp(-100.0, 100.0) / 100.0;
            let step = f64::from(smp.sample_rate / sr) * 2.0_f64.powf(f64::from(semis) / 12.0);

            for i in 0..len {
                if can_loop && v.pos >= loop_e as f64 {
                    let span = (loop_e - loop_s) as f64;
                    v.pos = loop_s as f64 + (v.pos - loop_e as f64).rem_euclid(span);
                } else if v.pos >= trim_e as f64 {
                    v.active = false;
                    break;
                }

                let env = v.env.next_sample(sr);
                if !v.env.is_active() {
                    v.active = false;
                    break;
                }

                let (raw_l, raw_r) = match self.params.resampling {
                    ResamplingMode::Linear => {
                        read_linear(data, v.pos, trim_s, trim_e, can_loop, loop_s, loop_e)
                    }
                    ResamplingMode::Cubic => {
                        read_cubic(data, v.pos, trim_s, trim_e, can_loop, loop_s, loop_e)
                    }
                };

                let (filt_l, filt_r) = v.filter.process_frame(raw_l, raw_r, sr);
                let amp = env * v.velocity * master_gain;
                left[i] = sanitize_sample(left[i] + filt_l * amp * v.pan_l);
                right[i] = sanitize_sample(right[i] + filt_r * amp * v.pan_r);
                v.pos += step;
            }
        }
    }

    fn allocate_voice(&self, pitch: u8) -> usize {
        select_voice_slot(&self.voices, pitch, |v| {
            (v.active, v.released, v.pitch, v.env.level(), v.age)
        })
    }
}

impl SynthInstrument for SamplerSynth {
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
fn trim_bounds(len: usize, start_norm: f32, end_norm: f32) -> (usize, usize) {
    if len == 0 {
        return (0, 0);
    }
    let s = if start_norm.is_finite() {
        start_norm.clamp(0.0, 0.999)
    } else {
        0.0
    };
    let e = if end_norm.is_finite() {
        end_norm.clamp(s, 1.0)
    } else {
        1.0
    };
    let start_idx = ((s * len as f32).floor() as usize).min(len - 1);
    let end_idx = ((e * len as f32).round() as usize).clamp(start_idx, len);
    (start_idx, end_idx)
}

#[inline]
fn wrap_or_clamp_idx(
    idx: isize,
    trim_s: usize,
    trim_e: usize,
    can_loop: bool,
    loop_s: usize,
    loop_e: usize,
) -> usize {
    if can_loop {
        let span = (loop_e - loop_s) as isize;
        let rel = (idx - loop_s as isize).rem_euclid(span);
        loop_s + rel as usize
    } else {
        idx.clamp(trim_s as isize, (trim_e - 1) as isize) as usize
    }
}

#[inline]
fn read_linear(
    data: &[[f32; 2]],
    pos: f64,
    trim_s: usize,
    trim_e: usize,
    can_loop: bool,
    loop_s: usize,
    loop_e: usize,
) -> (f32, f32) {
    let base = pos.floor() as isize;
    let frac = (pos - pos.floor()) as f32;
    let i0 = wrap_or_clamp_idx(base, trim_s, trim_e, can_loop, loop_s, loop_e);
    let i1 = wrap_or_clamp_idx(base + 1, trim_s, trim_e, can_loop, loop_s, loop_e);
    let l = data[i0][0] + (data[i1][0] - data[i0][0]) * frac;
    let r = data[i0][1] + (data[i1][1] - data[i0][1]) * frac;
    (l, r)
}

#[inline]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

#[inline]
fn read_cubic(
    data: &[[f32; 2]],
    pos: f64,
    trim_s: usize,
    trim_e: usize,
    can_loop: bool,
    loop_s: usize,
    loop_e: usize,
) -> (f32, f32) {
    let base = pos.floor() as isize;
    let t = (pos - pos.floor()) as f32;
    let i0 = wrap_or_clamp_idx(base - 1, trim_s, trim_e, can_loop, loop_s, loop_e);
    let i1 = wrap_or_clamp_idx(base, trim_s, trim_e, can_loop, loop_s, loop_e);
    let i2 = wrap_or_clamp_idx(base + 1, trim_s, trim_e, can_loop, loop_s, loop_e);
    let i3 = wrap_or_clamp_idx(base + 2, trim_s, trim_e, can_loop, loop_s, loop_e);

    let l = catmull_rom(data[i0][0], data[i1][0], data[i2][0], data[i3][0], t);
    let r = catmull_rom(data[i0][1], data[i1][1], data[i2][1], data[i3][1], t);
    (l, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn sampler_pitch_shifts_and_loops() {
        let len = 480;
        let sine: Vec<[f32; 2]> = (0..len)
            .map(|i| {
                let s = ((i as f32 / len as f32) * TAU * 4.0).sin();
                [s, s]
            })
            .collect();
        let mut sampler = SamplerSynth::default();
        sampler.set_sample(48_000.0, Arc::from(sine));
        sampler.params.loop_enabled = true;
        sampler.note_on(72, 1.0, 0.0); // +1 octave -> 2x speed, must wrap cleanly past 480 samples!

        let mut l = [0.0_f32; 1024];
        let mut r = [0.0_f32; 1024];
        sampler.process_stereo(&mut l, &mut r, 48_000.0);
        assert_eq!(sampler.active_voices(), 1);
        let energy: f32 = l[600..].iter().map(|x| x * x).sum();
        assert!(energy > 1.0, "looped sample should continue past original length");
        assert!(l.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn sampler_respects_trim_window_and_linear_mode() {
        let len = 400;
        let data: Vec<[f32; 2]> = (0..len)
            .map(|i| {
                let v = if i < 200 { 0.0 } else { 0.6 };
                [v, -v]
            })
            .collect();
        let mut sampler = SamplerSynth::default();
        sampler.set_sample(48_000.0, Arc::from(data));
        sampler.params.resampling = ResamplingMode::Linear;
        sampler.params.trim_start = 0.5;
        sampler.params.trim_end = 0.75;
        sampler.params.envelope.attack_s = 0.0;
        sampler.note_on(60, 1.0, 0.0);

        let mut l = [0.0_f32; 256];
        let mut r = [0.0_f32; 256];
        sampler.process_stereo(&mut l, &mut r, 48_000.0);
        // Plays 100 samples (indices 200..300) then stops cleanly.
        assert!(l[10] > 0.3 && r[10] < -0.3);
        assert_eq!(l[150], 0.0);
        assert_eq!(sampler.active_voices(), 0);
    }
}
