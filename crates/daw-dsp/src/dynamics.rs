//! Zero-allocation dynamics processor: soft-knee compressor + soft-clip / brickwall limiter.

use crate::fastmath::{fast_db_to_linear, fast_linear_to_db, tanh_precise};
use crate::osc::{db_to_linear, sanitize_sample};
use crate::AudioEffect;
use serde::{Deserialize, Serialize};

/// Dual-stage dynamics processor modeled after `Fruity Limiter` (Compressor + Soft Clip + Brickwall Ceiling).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressorLimiter {
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
    pub ceiling_db: f32,
    pub limiter_enabled: bool,
    pub soft_clip: f32,
    pub mix: f32,
    pub bypassed: bool,
    #[serde(skip)]
    comp_gr_db: f32,
    #[serde(skip)]
    lim_gain: f32,
    #[serde(skip)]
    last_gr_db: f32,
}

/// Alias matching the initial stub name.
pub type Limiter = CompressorLimiter;

impl Default for CompressorLimiter {
    fn default() -> Self {
        Self {
            threshold_db: -12.0,
            ratio: 4.0,
            knee_db: 3.0,
            attack_ms: 5.0,
            release_ms: 80.0,
            makeup_db: 0.0,
            ceiling_db: -0.3,
            limiter_enabled: true,
            soft_clip: 0.0,
            mix: 1.0,
            bypassed: false,
            comp_gr_db: 0.0,
            lim_gain: 1.0,
            last_gr_db: 0.0,
        }
    }
}

impl CompressorLimiter {
    pub fn new(threshold_db: f32, ratio: f32, ceiling_db: f32) -> Self {
        Self {
            threshold_db,
            ratio,
            ceiling_db,
            ..Self::default()
        }
    }

    /// Returns the most recent total gain reduction in dB (`>= 0.0`, e.g. `6.0` = 6 dB attenuated).
    #[inline]
    pub fn gain_reduction_db(&self) -> f32 {
        self.last_gr_db
    }
}

impl AudioEffect for CompressorLimiter {
    fn reset(&mut self) {
        self.comp_gr_db = 0.0;
        self.lim_gain = 1.0;
        self.last_gr_db = 0.0;
    }

    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 {
            return;
        }
        if self.bypassed {
            self.last_gr_db = 0.0;
            return;
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.max(1_000.0)
        } else {
            48_000.0
        };
        let threshold_db = if self.threshold_db.is_finite() {
            self.threshold_db.clamp(-60.0, 0.0)
        } else {
            -12.0
        };
        let ratio = if self.ratio.is_finite() {
            self.ratio.clamp(1.0, 100.0)
        } else {
            4.0
        };
        let knee_db = if self.knee_db.is_finite() {
            self.knee_db.clamp(0.0, 24.0)
        } else {
            0.0
        };
        let attack_ms = if self.attack_ms.is_finite() {
            self.attack_ms.clamp(0.05, 500.0)
        } else {
            5.0
        };
        let release_ms = if self.release_ms.is_finite() {
            self.release_ms.clamp(1.0, 3_000.0)
        } else {
            80.0
        };
        let makeup_db = if self.makeup_db.is_finite() {
            self.makeup_db.clamp(-24.0, 36.0)
        } else {
            0.0
        };
        let ceiling_db = if self.ceiling_db.is_finite() {
            self.ceiling_db.clamp(-36.0, 0.0)
        } else {
            -0.3
        };
        let ceiling_lin = db_to_linear(ceiling_db).max(1.0e-4);
        let soft_clip = if self.soft_clip.is_finite() {
            self.soft_clip.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mix = if self.mix.is_finite() {
            self.mix.clamp(0.0, 1.0)
        } else {
            1.0
        };

        let att_coeff = (-1.0 / (attack_ms * 0.001 * sr)).exp();
        let rel_coeff = (-1.0 / (release_ms * 0.001 * sr)).exp();
        let lim_rel_coeff = (-1.0 / (0.045 * sr)).exp();
        let slope = 1.0 - 1.0 / ratio;
        let half_knee = 0.5 * knee_db;

        // Everything below the knee needs no gain computer at all, so the level detector
        // compares in the linear domain and only converts to dB while compressing.
        let knee_on = knee_db > 0.01;
        let knee_start_lin =
            db_to_linear(threshold_db - if knee_on { half_knee } else { 0.0 }).max(1.0e-6);
        let makeup_lin = db_to_linear(makeup_db);
        let sat_drive = 1.0 + soft_clip * 1.5;
        let sat_norm = ceiling_lin / tanh_precise(sat_drive);
        let sat_in = sat_drive / ceiling_lin;
        let limiter_enabled = self.limiter_enabled;

        let mut comp_gr_db = self.comp_gr_db;
        let mut lim_gain = self.lim_gain;
        let mut peak_comp_gr_db = 0.0_f32;
        let mut min_lim_gain = 1.0_f32;

        for i in 0..len {
            let dry_l = sanitize_sample(left[i]);
            let dry_r = sanitize_sample(right[i]);

            let in_peak = dry_l.abs().max(dry_r.abs());
            let target_gr_db = if in_peak <= knee_start_lin {
                0.0
            } else {
                let over_db = fast_linear_to_db(in_peak) - threshold_db;
                if !knee_on {
                    (over_db * slope).max(0.0)
                } else if over_db >= half_knee {
                    over_db * slope
                } else {
                    let x = (over_db + half_knee).max(0.0);
                    slope * (x * x) / (2.0 * knee_db)
                }
            };

            let coeff = if target_gr_db > comp_gr_db { att_coeff } else { rel_coeff };
            comp_gr_db = (target_gr_db + coeff * (comp_gr_db - target_gr_db)).max(0.0);
            if comp_gr_db < 1.0e-5 {
                // Fully released: settle exactly so the idle path stays branch-cheap.
                comp_gr_db = 0.0;
            }
            if comp_gr_db > peak_comp_gr_db {
                peak_comp_gr_db = comp_gr_db;
            }

            let comp_gain = if comp_gr_db == 0.0 {
                makeup_lin
            } else {
                fast_db_to_linear(makeup_db - comp_gr_db)
            };
            let mut wet_l = dry_l * comp_gain;
            let mut wet_r = dry_r * comp_gain;

            if soft_clip > 0.0 {
                let shaped_l = sat_norm * tanh_precise(wet_l * sat_in);
                let shaped_r = sat_norm * tanh_precise(wet_r * sat_in);
                wet_l = wet_l * (1.0 - soft_clip) + shaped_l * soft_clip;
                wet_r = wet_r * (1.0 - soft_clip) + shaped_r * soft_clip;
            }

            if limiter_enabled {
                let post_peak = wet_l.abs().max(wet_r.abs());
                let target_lim_gain = if post_peak > ceiling_lin && post_peak > 1.0e-9 {
                    ceiling_lin / post_peak
                } else {
                    1.0
                };
                if target_lim_gain < lim_gain {
                    // Instantaneous brickwall catch
                    lim_gain = target_lim_gain;
                } else {
                    lim_gain = target_lim_gain + lim_rel_coeff * (lim_gain - target_lim_gain);
                }
                lim_gain = lim_gain.clamp(1.0e-5, 1.0);
                if lim_gain < min_lim_gain {
                    min_lim_gain = lim_gain;
                }
                wet_l = (wet_l * lim_gain).clamp(-ceiling_lin, ceiling_lin);
                wet_r = (wet_r * lim_gain).clamp(-ceiling_lin, ceiling_lin);
            } else {
                lim_gain = 1.0;
            }

            left[i] = sanitize_sample(dry_l * (1.0 - mix) + wet_l * mix);
            right[i] = sanitize_sample(dry_r * (1.0 - mix) + wet_r * mix);
        }

        self.comp_gr_db = if comp_gr_db.is_finite() { comp_gr_db } else { 0.0 };
        self.lim_gain = if lim_gain.is_finite() { lim_gain } else { 1.0 };
        // Metering only: the block's deepest compressor and limiter reduction, in dB.
        let lim_gr_db = if min_lim_gain < 1.0 { (-fast_linear_to_db(min_lim_gain)).max(0.0) } else { 0.0 };
        let peak_gr_db = peak_comp_gr_db + lim_gr_db;

        self.last_gr_db = peak_gr_db;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::linear_to_db;

    #[test]
    fn limiter_enforces_ceiling_and_reports_gain_reduction() {
        let mut comp = CompressorLimiter {
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 0.5,
            release_ms: 40.0,
            makeup_db: 6.0,
            ceiling_db: -3.0,
            limiter_enabled: true,
            ..CompressorLimiter::default()
        };
        let ceiling_lin = db_to_linear(-3.0);

        let mut l = vec![0.9_f32; 1024];
        let mut r = vec![0.9_f32; 1024];
        comp.process_stereo(&mut l, &mut r, 48_000.0);

        assert!(comp.gain_reduction_db() > 5.0);
        for &s in l.iter().chain(r.iter()) {
            assert!(s.is_finite());
            assert!(s.abs() <= ceiling_lin + 1e-5, "exceeded ceiling: {s}");
        }
    }

    #[test]
    fn compressor_steady_state_gain_reduction_matches_ratio() {
        let mut comp = CompressorLimiter {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 0.1,
            release_ms: 50.0,
            makeup_db: 0.0,
            ceiling_db: 0.0,
            limiter_enabled: false,
            soft_clip: 0.0,
            mix: 1.0,
            bypassed: false,
            ..CompressorLimiter::default()
        };
        // Input at 0.5 (-6.02 dBFS) -> 13.98 dB above -20 dB -> 4:1 reduces by 10.485 dB
        let mut l = vec![0.5_f32; 4096];
        let mut r = vec![0.5_f32; 4096];
        comp.process_stereo(&mut l, &mut r, 48_000.0);
        assert!((comp.gain_reduction_db() - 10.485).abs() < 0.2, "gr={}", comp.gain_reduction_db());
        let out_db = linear_to_db(l[4095]);
        assert!((out_db - (-16.505)).abs() < 0.2, "out_db={out_db}");
    }
}
