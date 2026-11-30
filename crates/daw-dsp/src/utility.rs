//! Compact mixer insert effects modelled on LMMS's built-in effect set:
//! Bitcrush, Flanger, Stereo Enhancer and Bass Booster.
//!
//! One [`UtilityFx`] instance serves whichever of the four kinds its slot holds. It owns a
//! single short stereo delay line allocated up front, so processing never allocates.

use crate::osc::sanitize_sample;
use crate::fastmath::tanh_precise;
use std::f32::consts::TAU;

/// Longest modulated delay any utility effect needs (flanger delay + depth, enhancer width).
pub const UTILITY_MAX_DELAY_MS: f32 = 25.0;

/// Parameters for one utility effect, already range-checked by the caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UtilityParams {
    Bitcrusher { bits: f32, downsample: f32, drive_db: f32 },
    Flanger { rate_hz: f32, depth_ms: f32, delay_ms: f32, feedback: f32 },
    StereoEnhancer { width: f32 },
    BassBooster { freq_hz: f32, gain: f32, ratio: f32 },
}

impl UtilityParams {
    fn kind_id(&self) -> u8 {
        match self {
            UtilityParams::Bitcrusher { .. } => 1,
            UtilityParams::Flanger { .. } => 2,
            UtilityParams::StereoEnhancer { .. } => 3,
            UtilityParams::BassBooster { .. } => 4,
        }
    }
}

/// Real-time state for one utility effect slot.
#[derive(Debug, Clone)]
pub struct UtilityFx {
    buf_l: Box<[f32]>,
    buf_r: Box<[f32]>,
    mask: usize,
    write: usize,
    lfo_phase: f32,
    hold: [f32; 2],
    hold_count: f32,
    lp: [f32; 2],
    fb: [f32; 2],
    last_kind: u8,
}

impl UtilityFx {
    /// Allocates the delay line for `sample_rate`; call once, off the audio thread.
    pub fn new(sample_rate: u32) -> Self {
        let need = (f64::from(sample_rate.max(8_000)) * f64::from(UTILITY_MAX_DELAY_MS) / 1000.0).ceil() as usize + 4;
        let len = need.next_power_of_two();
        Self {
            buf_l: vec![0.0; len].into_boxed_slice(),
            buf_r: vec![0.0; len].into_boxed_slice(),
            mask: len - 1,
            write: 0,
            lfo_phase: 0.0,
            hold: [0.0; 2],
            hold_count: 0.0,
            lp: [0.0; 2],
            fb: [0.0; 2],
            last_kind: 0,
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write = 0;
        self.lfo_phase = 0.0;
        self.hold = [0.0; 2];
        self.hold_count = 0.0;
        self.lp = [0.0; 2];
        self.fb = [0.0; 2];
    }

    #[inline]
    fn read_frac(buf: &[f32], mask: usize, write: usize, delay: f32) -> f32 {
        let d = delay.max(1.0);
        let di = d as usize;
        let frac = d - di as f32;
        let a = buf[write.wrapping_sub(di) & mask];
        let b = buf[write.wrapping_sub(di + 1) & mask];
        a + (b - a) * frac
    }

    /// Processes a block in place. `mix` is the slot's dry/wet amount.
    pub fn process(&mut self, params: &UtilityParams, mix: f32, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let kind = params.kind_id();
        if kind != self.last_kind {
            self.reset();
            self.last_kind = kind;
        }
        let sr = sample_rate.max(1.0);
        let wet = mix.clamp(0.0, 1.0);
        let dry = 1.0 - wet;
        let n = left.len().min(right.len());
        let max_delay = (self.mask as f32 - 2.0).max(1.0);

        match *params {
            UtilityParams::Bitcrusher { bits, downsample, drive_db } => {
                let levels = 2.0_f32.powf(bits.clamp(1.0, 16.0) - 1.0);
                let step = downsample.clamp(1.0, 32.0);
                let drive = 10.0_f32.powf(drive_db.clamp(-24.0, 24.0) / 20.0);
                for i in 0..n {
                    if self.hold_count <= 0.0 {
                        for (c, x) in [left[i], right[i]].into_iter().enumerate() {
                            let driven = (x * drive).clamp(-1.0, 1.0);
                            self.hold[c] = (driven * levels).round() / levels;
                        }
                        self.hold_count += step;
                    }
                    self.hold_count -= 1.0;
                    left[i] = dry * left[i] + wet * self.hold[0];
                    right[i] = dry * right[i] + wet * self.hold[1];
                }
            }
            UtilityParams::Flanger { rate_hz, depth_ms, delay_ms, feedback } => {
                let inc = rate_hz.clamp(0.01, 10.0) / sr;
                let base = (delay_ms.clamp(0.1, 10.0) * 0.001 * sr).min(max_delay);
                let depth = (depth_ms.clamp(0.0, 10.0) * 0.001 * sr).min(max_delay - base);
                let fbk = feedback.clamp(-0.95, 0.95);
                for i in 0..n {
                    // Left and right LFOs a quarter cycle apart for a wide sweep.
                    let lfo_l = 0.5 + 0.5 * (self.lfo_phase * TAU).sin();
                    let lfo_r = 0.5 + 0.5 * ((self.lfo_phase + 0.25) * TAU).sin();
                    self.lfo_phase += inc;
                    if self.lfo_phase >= 1.0 {
                        self.lfo_phase -= 1.0;
                    }
                    self.buf_l[self.write] = sanitize_sample(left[i] + self.fb[0] * fbk);
                    self.buf_r[self.write] = sanitize_sample(right[i] + self.fb[1] * fbk);
                    let dl = Self::read_frac(&self.buf_l, self.mask, self.write, base + depth * lfo_l);
                    let dr = Self::read_frac(&self.buf_r, self.mask, self.write, base + depth * lfo_r);
                    self.fb = [dl, dr];
                    self.write = (self.write + 1) & self.mask;
                    left[i] = dry * left[i] + wet * 0.5 * (left[i] + dl);
                    right[i] = dry * right[i] + wet * 0.5 * (right[i] + dr);
                }
            }
            UtilityParams::StereoEnhancer { width } => {
                // Haas widening: the side signal is delayed relative to the mid.
                let w = width.clamp(0.0, 1.0);
                let delay = (w * 0.020 * sr).clamp(1.0, max_delay);
                for i in 0..n {
                    let mid = 0.5 * (left[i] + right[i]);
                    let side = 0.5 * (left[i] - right[i]);
                    self.buf_l[self.write] = sanitize_sample(mid);
                    let delayed = Self::read_frac(&self.buf_l, self.mask, self.write, delay);
                    self.write = (self.write + 1) & self.mask;
                    let new_side = side + w * 0.7 * delayed;
                    let l = mid + new_side;
                    let r = mid - new_side;
                    left[i] = dry * left[i] + wet * l;
                    right[i] = dry * right[i] + wet * r;
                }
            }
            UtilityParams::BassBooster { freq_hz, gain, ratio } => {
                let a = 1.0 - (-TAU * freq_hz.clamp(20.0, 400.0) / sr).exp();
                let g = gain.clamp(0.0, 10.0);
                let drive = ratio.clamp(0.1, 10.0);
                let norm = 1.0 / drive.tanh().max(1e-3);
                for i in 0..n {
                    for (c, s) in [&mut left[i], &mut right[i]].into_iter().enumerate() {
                        self.lp[c] += a * (*s - self.lp[c]);
                        self.lp[c] = sanitize_sample(self.lp[c]);
                        let boosted = tanh_precise(self.lp[c] * drive) * norm * g;
                        *s = dry * *s + wet * (*s + boosted);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(n: usize, hz: f32, sr: f32) -> Vec<f32> {
        (0..n).map(|i| (TAU * hz * i as f32 / sr).sin() * 0.5).collect()
    }

    #[test]
    fn bitcrusher_quantizes_to_bit_depth() {
        let mut fx = UtilityFx::new(48_000);
        let mut l = sine(512, 220.0, 48_000.0);
        let mut r = l.clone();
        fx.process(&UtilityParams::Bitcrusher { bits: 2.0, downsample: 1.0, drive_db: 0.0 }, 1.0, &mut l, &mut r, 48_000.0);
        // 2 bits => values on a grid of 1/2.
        assert!(l.iter().all(|v| ((v * 2.0).round() - v * 2.0).abs() < 1e-5));
    }

    #[test]
    fn effects_stay_finite_and_bounded() {
        let sr = 44_100.0;
        let all = [
            UtilityParams::Bitcrusher { bits: 6.0, downsample: 8.0, drive_db: 6.0 },
            UtilityParams::Flanger { rate_hz: 0.5, depth_ms: 3.0, delay_ms: 2.0, feedback: 0.9 },
            UtilityParams::StereoEnhancer { width: 1.0 },
            UtilityParams::BassBooster { freq_hz: 80.0, gain: 3.0, ratio: 4.0 },
        ];
        let mut fx = UtilityFx::new(44_100);
        for p in all {
            let mut l = sine(4096, 110.0, sr);
            let mut r = sine(4096, 165.0, sr);
            fx.process(&p, 1.0, &mut l, &mut r, sr);
            assert!(l.iter().chain(&r).all(|v| v.is_finite() && v.abs() < 8.0), "{p:?}");
        }
    }

    #[test]
    fn enhancer_widens_mono_input() {
        let mut fx = UtilityFx::new(48_000);
        let mut l = sine(4800, 300.0, 48_000.0);
        let mut r = l.clone();
        fx.process(&UtilityParams::StereoEnhancer { width: 0.6 }, 1.0, &mut l, &mut r, 48_000.0);
        let side: f32 = l.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum();
        assert!(side > 1.0, "mono input should gain a side component");
    }

    #[test]
    fn zero_mix_is_transparent() {
        let mut fx = UtilityFx::new(48_000);
        let src = sine(256, 440.0, 48_000.0);
        let (mut l, mut r) = (src.clone(), src.clone());
        fx.process(&UtilityParams::BassBooster { freq_hz: 100.0, gain: 5.0, ratio: 2.0 }, 0.0, &mut l, &mut r, 48_000.0);
        assert_eq!(l, src);
        assert_eq!(r, src);
    }
}
