//! Soft clipper / saturator with tilt tone control (`Fruity Soft Clipper` style).

use crate::osc::{db_to_linear, sanitize_sample};
use crate::fastmath::tanh_precise;
use crate::AudioEffect;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Waveshaper curve algorithm for `SoftSaturator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SaturationMode {
    #[default]
    Tanh,
    SoftClip,
    Tube,
}

/// Stereo soft clipper and harmonic saturator with tilt tone EQ and dry/wet mix.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftSaturator {
    pub drive: f32,
    /// Tilt tone balance in `-1.0..=1.0` (`-1` = dark/warm, `0` = flat, `+1` = bright).
    pub tone: f32,
    pub mode: SaturationMode,
    pub output_gain_db: f32,
    pub mix: f32,
    pub bypassed: bool,
    #[serde(skip)]
    lp_l: f32,
    #[serde(skip)]
    lp_r: f32,
    #[serde(skip)]
    dc_x_l: f32,
    #[serde(skip)]
    dc_y_l: f32,
    #[serde(skip)]
    dc_x_r: f32,
    #[serde(skip)]
    dc_y_r: f32,
}

impl Default for SoftSaturator {
    fn default() -> Self {
        Self {
            drive: 1.5,
            tone: 0.0,
            mode: SaturationMode::Tanh,
            output_gain_db: 0.0,
            mix: 1.0,
            bypassed: false,
            lp_l: 0.0,
            lp_r: 0.0,
            dc_x_l: 0.0,
            dc_y_l: 0.0,
            dc_x_r: 0.0,
            dc_y_r: 0.0,
        }
    }
}

impl SoftSaturator {
    pub fn new(drive: f32, mix: f32) -> Self {
        Self {
            drive,
            mix,
            ..Self::default()
        }
    }
}

impl AudioEffect for SoftSaturator {
    fn reset(&mut self) {
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.dc_x_l = 0.0;
        self.dc_y_l = 0.0;
        self.dc_x_r = 0.0;
        self.dc_y_r = 0.0;
    }

    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 || self.bypassed {
            return;
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.max(1_000.0)
        } else {
            48_000.0
        };
        let drive = if self.drive.is_finite() {
            self.drive.clamp(0.1, 20.0)
        } else {
            1.5
        };
        let tone = if self.tone.is_finite() {
            self.tone.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let mix = if self.mix.is_finite() {
            self.mix.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let out_gain = db_to_linear(self.output_gain_db.clamp(-24.0, 24.0));

        // 1 kHz tilt crossover
        let lp_coeff = (-TAU * 1_000.0 / sr).exp();
        let low_gain = 1.0 - tone * 0.5;
        let high_gain = 1.0 + tone * 0.5;
        let dc_r = 1.0 - (TAU * 12.0 / sr).min(0.05);

        for i in 0..len {
            let dry_l = sanitize_sample(left[i]);
            let dry_r = sanitize_sample(right[i]);

            self.lp_l = sanitize_sample(dry_l * (1.0 - lp_coeff) + self.lp_l * lp_coeff);
            self.lp_r = sanitize_sample(dry_r * (1.0 - lp_coeff) + self.lp_r * lp_coeff);

            let tilted_l = self.lp_l * low_gain + (dry_l - self.lp_l) * high_gain;
            let tilted_r = self.lp_r * low_gain + (dry_r - self.lp_r) * high_gain;

            let (mut wet_l, mut wet_r) = match self.mode {
                SaturationMode::Tanh => (tanh_precise(tilted_l * drive), tanh_precise(tilted_r * drive)),
                SaturationMode::SoftClip => (
                    cubic_soft_clip(tilted_l * drive),
                    cubic_soft_clip(tilted_r * drive),
                ),
                SaturationMode::Tube => {
                    let ul = tilted_l * drive;
                    let ur = tilted_r * drive;
                    let tl = tanh_precise(ul + 0.18 * ul * ul);
                    let tr = tanh_precise(ur + 0.18 * ur * ur);

                    let y_l = tl - self.dc_x_l + dc_r * self.dc_y_l;
                    self.dc_x_l = tl;
                    self.dc_y_l = sanitize_sample(y_l);

                    let y_r = tr - self.dc_x_r + dc_r * self.dc_y_r;
                    self.dc_x_r = tr;
                    self.dc_y_r = sanitize_sample(y_r);
                    (y_l, y_r)
                }
            };

            wet_l *= out_gain;
            wet_r *= out_gain;

            left[i] = sanitize_sample(dry_l * (1.0 - mix) + wet_l * mix);
            right[i] = sanitize_sample(dry_r * (1.0 - mix) + wet_r * mix);
        }
    }
}

#[inline]
fn cubic_soft_clip(x: f32) -> f32 {
    let u = (x / 1.5).clamp(-1.0, 1.0);
    1.5 * (u - (u * u * u) / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_saturator_bounds_hot_signals_and_supports_bypass() {
        let mut sat = SoftSaturator {
            drive: 6.0,
            tone: 0.5,
            mode: SaturationMode::SoftClip,
            mix: 1.0,
            ..SoftSaturator::default()
        };
        let mut l = [2.5_f32; 128];
        let mut r = [-2.5_f32; 128];
        sat.process_stereo(&mut l, &mut r, 48_000.0);
        assert!(l.iter().all(|&x| x.is_finite() && x <= 1.0001));
        assert!(r.iter().all(|&x| x.is_finite() && x >= -1.0001));

        sat.bypassed = true;
        let orig = [0.42_f32; 32];
        let mut lb = orig;
        let mut rb = orig;
        sat.process_stereo(&mut lb, &mut rb, 48_000.0);
        assert_eq!(lb, orig);
        assert_eq!(rb, orig);
    }
}
