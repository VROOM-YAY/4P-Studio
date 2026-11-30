//! Pre-allocated stereo/ping-pong delay with fractional interpolation, feedback LP, and tape saturation.

use crate::osc::sanitize_sample;
use crate::fastmath::tanh_precise;
use crate::AudioEffect;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Maximum pre-allocated delay length per channel (2.0 seconds @ 96 kHz).
pub const MAX_DELAY_SAMPLES: usize = 192_000;

/// Serializable parameter snapshot for `StereoDelay`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StereoDelayParams {
    pub delay_ms: f32,
    pub stereo_offset_ms: f32,
    pub feedback: f32,
    pub ping_pong: bool,
    pub feedback_lp_hz: f32,
    pub saturation: f32,
    pub mix: f32,
    pub bypassed: bool,
    pub tempo_sync: bool,
    pub sync_bpm: f32,
    pub sync_steps_16th: f32,
}

impl Default for StereoDelayParams {
    fn default() -> Self {
        Self {
            delay_ms: 375.0,
            stereo_offset_ms: 0.0,
            feedback: 0.45,
            ping_pong: false,
            feedback_lp_hz: 6_500.0,
            saturation: 0.15,
            mix: 0.35,
            bypassed: false,
            tempo_sync: false,
            sync_bpm: 140.0,
            sync_steps_16th: 3.0,
        }
    }
}

/// Pre-allocated stereo/ping-pong delay (`Fruity Delay 3` architecture).
#[derive(Debug, Clone)]
pub struct StereoDelay {
    pub delay_ms: f32,
    pub stereo_offset_ms: f32,
    pub feedback: f32,
    pub ping_pong: bool,
    pub feedback_lp_hz: f32,
    pub saturation: f32,
    pub mix: f32,
    pub bypassed: bool,
    pub tempo_sync: bool,
    pub sync_bpm: f32,
    pub sync_steps_16th: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write_idx: usize,
    lp_l: f32,
    lp_r: f32,
    cur_delay_l: f32,
    cur_delay_r: f32,
    snap_delay_on_next: bool,
}

impl Default for StereoDelay {
    fn default() -> Self {
        Self::new()
    }
}

impl StereoDelay {
    pub fn new() -> Self {
        Self::from_params(StereoDelayParams::default())
    }

    pub fn from_params(params: StereoDelayParams) -> Self {
        let mut delay = Self {
            delay_ms: params.delay_ms,
            stereo_offset_ms: params.stereo_offset_ms,
            feedback: params.feedback,
            ping_pong: params.ping_pong,
            feedback_lp_hz: params.feedback_lp_hz,
            saturation: params.saturation,
            mix: params.mix,
            bypassed: params.bypassed,
            tempo_sync: params.tempo_sync,
            sync_bpm: params.sync_bpm,
            sync_steps_16th: params.sync_steps_16th,
            buf_l: vec![0.0; MAX_DELAY_SAMPLES],
            buf_r: vec![0.0; MAX_DELAY_SAMPLES],
            write_idx: 0,
            lp_l: 0.0,
            lp_r: 0.0,
            cur_delay_l: 0.0,
            cur_delay_r: 0.0,
            snap_delay_on_next: true,
        };
        if params.tempo_sync {
            delay.set_tempo_sync(params.sync_bpm, params.sync_steps_16th);
        }
        delay
    }

    pub fn to_params(&self) -> StereoDelayParams {
        StereoDelayParams {
            delay_ms: self.delay_ms,
            stereo_offset_ms: self.stereo_offset_ms,
            feedback: self.feedback,
            ping_pong: self.ping_pong,
            feedback_lp_hz: self.feedback_lp_hz,
            saturation: self.saturation,
            mix: self.mix,
            bypassed: self.bypassed,
            tempo_sync: self.tempo_sync,
            sync_bpm: self.sync_bpm,
            sync_steps_16th: self.sync_steps_16th,
        }
    }

    pub fn apply_params(&mut self, params: StereoDelayParams) {
        self.delay_ms = params.delay_ms;
        self.stereo_offset_ms = params.stereo_offset_ms;
        self.feedback = params.feedback;
        self.ping_pong = params.ping_pong;
        self.feedback_lp_hz = params.feedback_lp_hz;
        self.saturation = params.saturation;
        self.mix = params.mix;
        self.bypassed = params.bypassed;
        self.tempo_sync = params.tempo_sync;
        self.sync_bpm = params.sync_bpm;
        self.sync_steps_16th = params.sync_steps_16th;
        if params.tempo_sync {
            self.set_tempo_sync(params.sync_bpm, params.sync_steps_16th);
        }
    }

    /// Sets delay time in milliseconds (disables tempo sync).
    pub fn set_delay_ms(&mut self, delay_ms: f32) {
        self.delay_ms = if delay_ms.is_finite() {
            delay_ms.clamp(1.0, 2_000.0)
        } else {
            375.0
        };
        self.tempo_sync = false;
    }

    /// Computes delay time from `bpm` and `steps_16th` (where 4.0 steps = 1 quarter note).
    pub fn set_tempo_sync(&mut self, bpm: f32, steps_16th: f32) {
        let bpm = if bpm.is_finite() {
            bpm.clamp(20.0, 400.0)
        } else {
            120.0
        };
        let steps = if steps_16th.is_finite() {
            steps_16th.clamp(0.25, 32.0)
        } else {
            4.0
        };
        let step_ms = (60_000.0 / bpm) / 4.0;
        self.delay_ms = (step_ms * steps).clamp(1.0, 2_000.0);
        self.tempo_sync = true;
        self.sync_bpm = bpm;
        self.sync_steps_16th = steps;
    }
}

impl AudioEffect for StereoDelay {
    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.snap_delay_on_next = true;
    }

    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 || self.bypassed {
            return;
        }
        let buf_len = self.buf_l.len().min(self.buf_r.len());
        if buf_len < 4 {
            return;
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.max(1_000.0)
        } else {
            48_000.0
        };
        let max_delay_samples = (buf_len - 2) as f32;
        let base_ms = if self.delay_ms.is_finite() {
            self.delay_ms.clamp(1.0, 2_000.0)
        } else {
            375.0
        };
        let offset_ms = if self.stereo_offset_ms.is_finite() {
            self.stereo_offset_ms.clamp(-100.0, 100.0)
        } else {
            0.0
        };

        let target_l = ((base_ms - offset_ms * 0.5).max(1.0) * 0.001 * sr).clamp(1.0, max_delay_samples);
        let target_r = ((base_ms + offset_ms * 0.5).max(1.0) * 0.001 * sr).clamp(1.0, max_delay_samples);

        if self.snap_delay_on_next {
            self.cur_delay_l = target_l;
            self.cur_delay_r = target_r;
            self.snap_delay_on_next = false;
        }

        let fb = if self.feedback.is_finite() {
            self.feedback.clamp(0.0, 0.98)
        } else {
            0.0
        };
        let lp_hz = if self.feedback_lp_hz.is_finite() {
            self.feedback_lp_hz.clamp(150.0, 0.45 * sr)
        } else {
            6_500.0
        };
        let lp_coeff = (-TAU * lp_hz / sr).exp();
        let sat = if self.saturation.is_finite() {
            self.saturation.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let sat_drive = 1.0 + sat * 2.5;
        let mix = if self.mix.is_finite() {
            self.mix.clamp(0.0, 1.0)
        } else {
            0.35
        };
        let delay_slew = 1.0 - (-1.0 / (0.025 * sr)).exp();

        for i in 0..len {
            self.cur_delay_l += (target_l - self.cur_delay_l) * delay_slew;
            self.cur_delay_r += (target_r - self.cur_delay_r) * delay_slew;

            let wet_l = read_frac(&self.buf_l, self.write_idx, self.cur_delay_l, buf_len);
            let wet_r = read_frac(&self.buf_r, self.write_idx, self.cur_delay_r, buf_len);

            self.lp_l = sanitize_sample(wet_l * (1.0 - lp_coeff) + self.lp_l * lp_coeff);
            self.lp_r = sanitize_sample(wet_r * (1.0 - lp_coeff) + self.lp_r * lp_coeff);

            let (fb_l, fb_r) = if sat > 0.0 {
                (
                    tanh_precise(self.lp_l * sat_drive) / sat_drive * fb,
                    tanh_precise(self.lp_r * sat_drive) / sat_drive * fb,
                )
            } else {
                (self.lp_l * fb, self.lp_r * fb)
            };

            let dry_l = sanitize_sample(left[i]);
            let dry_r = sanitize_sample(right[i]);

            if self.ping_pong {
                let mono_in = 0.5 * (dry_l + dry_r);
                self.buf_l[self.write_idx] = sanitize_sample(mono_in + fb_r);
                self.buf_r[self.write_idx] = sanitize_sample(fb_l);
            } else {
                self.buf_l[self.write_idx] = sanitize_sample(dry_l + fb_l);
                self.buf_r[self.write_idx] = sanitize_sample(dry_r + fb_r);
            }

            self.write_idx += 1;
            if self.write_idx >= buf_len {
                self.write_idx = 0;
            }

            left[i] = sanitize_sample(dry_l * (1.0 - mix) + wet_l * mix);
            right[i] = sanitize_sample(dry_r * (1.0 - mix) + wet_r * mix);
        }
    }
}

/// Linearly interpolated read `delay_samples` behind `write_idx` (which is `< buf_len`).
/// Integer wrap-around only: no float modulo / floor calls in the per-sample path.
#[inline]
fn read_frac(buf: &[f32], write_idx: usize, delay_samples: f32, buf_len: usize) -> f32 {
    let d = delay_samples.clamp(0.0, (buf_len - 1) as f32);
    let whole = d as usize;
    let frac = d - whole as f32;
    let mut newer = write_idx + buf_len - whole;
    if newer >= buf_len {
        newer -= buf_len;
    }
    let older = if newer == 0 { buf_len - 1 } else { newer - 1 };
    buf[newer] + (buf[older] - buf[newer]) * frac
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_delay_echo_lands_at_exact_tempo_sync_sample() {
        let mut delay = StereoDelay::new();
        // 120 BPM, 1 step (1/16th note) = 60000 / 120 / 4 = 125 ms = 6000 samples @ 48 kHz
        delay.set_tempo_sync(120.0, 1.0);
        delay.feedback = 0.5;
        delay.feedback_lp_hz = 20_000.0;
        delay.saturation = 0.0;
        delay.mix = 1.0;

        let mut l = vec![0.0_f32; 14_000];
        let mut r = vec![0.0_f32; 14_000];
        l[0] = 1.0;
        r[0] = 1.0;

        delay.process_stereo(&mut l, &mut r, 48_000.0);

        assert!(l[0].abs() < 1e-6);
        assert!(l[6000] > 0.85, "expected first echo at 6000, got {}", l[6000]);
        assert!(l[12000] > 0.35, "expected second echo at 12000, got {}", l[12000]);
        assert!(l.iter().chain(r.iter()).all(|x| x.is_finite()));
    }

    #[test]
    fn ping_pong_delay_bounces_left_then_right() {
        let mut delay = StereoDelay::new();
        delay.set_delay_ms(10.0); // 480 samples @ 48kHz
        delay.ping_pong = true;
        delay.feedback = 0.6;
        delay.feedback_lp_hz = 20_000.0;
        delay.saturation = 0.0;
        delay.mix = 1.0;

        let mut l = vec![0.0_f32; 1200];
        let mut r = vec![0.0_f32; 1200];
        l[0] = 1.0;
        r[0] = 1.0;

        delay.process_stereo(&mut l, &mut r, 48_000.0);
        assert!(l[480] > 0.8 && r[480].abs() < 1e-3);
        assert!(r[960] > 0.45 && l[960].abs() < 1e-3);
    }
}
