//! Zero-allocation per-sample DAHDSR envelope generator.

use serde::{Deserialize, Serialize};

/// Current lifecycle stage of a `DahdsrEnvelope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EnvelopeStage {
    #[default]
    Idle,
    Delay,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

/// DAHDSR envelope timings (seconds) and sustain level (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DahdsrParams {
    pub delay_s: f32,
    pub attack_s: f32,
    pub hold_s: f32,
    pub decay_s: f32,
    pub sustain: f32,
    pub release_s: f32,
}

impl Default for DahdsrParams {
    fn default() -> Self {
        Self {
            delay_s: 0.0,
            attack_s: 0.005,
            hold_s: 0.0,
            decay_s: 0.2,
            sustain: 0.7,
            release_s: 0.15,
        }
    }
}

impl DahdsrParams {
    pub fn sanitized(self) -> Self {
        let clamp_time = |t: f32| {
            if t.is_finite() {
                t.clamp(0.0, 60.0)
            } else {
                0.0
            }
        };
        Self {
            delay_s: clamp_time(self.delay_s),
            attack_s: clamp_time(self.attack_s),
            hold_s: clamp_time(self.hold_s),
            decay_s: clamp_time(self.decay_s),
            sustain: if self.sustain.is_finite() {
                self.sustain.clamp(0.0, 1.0)
            } else {
                0.7
            },
            release_s: clamp_time(self.release_s),
        }
    }
}

/// Per-sample Delay -> Attack -> Hold -> Decay -> Sustain -> Release envelope.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct DahdsrEnvelope {
    pub params: DahdsrParams,
    #[serde(skip)]
    stage: EnvelopeStage,
    #[serde(skip)]
    stage_elapsed_s: f32,
    #[serde(skip)]
    level: f32,
    #[serde(skip)]
    attack_start_level: f32,
    #[serde(skip)]
    release_start_level: f32,
}

impl Default for DahdsrEnvelope {
    fn default() -> Self {
        Self::new(DahdsrParams::default())
    }
}

impl DahdsrEnvelope {
    pub fn new(params: DahdsrParams) -> Self {
        Self {
            params: params.sanitized(),
            stage: EnvelopeStage::Idle,
            stage_elapsed_s: 0.0,
            level: 0.0,
            attack_start_level: 0.0,
            release_start_level: 0.0,
        }
    }

    #[inline]
    pub fn set_params(&mut self, params: DahdsrParams) {
        self.params = params.sanitized();
    }

    #[inline]
    pub fn reset(&mut self) {
        self.stage = EnvelopeStage::Idle;
        self.stage_elapsed_s = 0.0;
        self.level = 0.0;
        self.attack_start_level = 0.0;
        self.release_start_level = 0.0;
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.stage != EnvelopeStage::Idle
    }

    #[inline]
    pub fn stage(&self) -> EnvelopeStage {
        self.stage
    }

    #[inline]
    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn note_on(&mut self) {
        let p = self.params.sanitized();
        self.params = p;
        self.stage_elapsed_s = 0.0;
        if self.stage == EnvelopeStage::Idle {
            self.level = 0.0;
        }
        if p.delay_s > 0.0 {
            self.stage = EnvelopeStage::Delay;
            self.level = 0.0;
        } else if p.attack_s > 0.0 {
            self.attack_start_level = self.level;
            self.stage = EnvelopeStage::Attack;
        } else {
            self.level = 1.0;
            if p.hold_s > 0.0 {
                self.stage = EnvelopeStage::Hold;
            } else if p.decay_s > 0.0 {
                self.stage = EnvelopeStage::Decay;
            } else {
                self.level = p.sustain;
                self.stage = EnvelopeStage::Sustain;
            }
        }
    }

    pub fn note_off(&mut self) {
        if self.stage == EnvelopeStage::Idle {
            return;
        }
        let p = self.params.sanitized();
        self.params = p;
        if self.stage == EnvelopeStage::Delay || p.release_s <= 0.0 || self.level <= 1e-6 {
            self.level = 0.0;
            self.stage = EnvelopeStage::Idle;
            self.stage_elapsed_s = 0.0;
        } else {
            self.release_start_level = self.level;
            self.stage_elapsed_s = 0.0;
            self.stage = EnvelopeStage::Release;
        }
    }

    #[inline]
    pub fn next_sample(&mut self, sample_rate: f32) -> f32 {
        if self.stage == EnvelopeStage::Idle {
            return 0.0;
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };
        let dt = 1.0 / sr;
        let p = self.params;

        let mut remaining_dt = dt;

        // Loop at most once per stage transition to avoid multi-sample dead air on 0-length stages.
        for _ in 0..6 {
            match self.stage {
                EnvelopeStage::Idle => {
                    self.level = 0.0;
                    return 0.0;
                }
                EnvelopeStage::Delay => {
                    self.stage_elapsed_s += remaining_dt;
                    if self.stage_elapsed_s < p.delay_s {
                        self.level = 0.0;
                        return 0.0;
                    }
                    remaining_dt = self.stage_elapsed_s - p.delay_s;
                    self.stage_elapsed_s = 0.0;
                    if p.attack_s > 0.0 {
                        self.attack_start_level = 0.0;
                        self.stage = EnvelopeStage::Attack;
                    } else {
                        self.level = 1.0;
                        self.stage = EnvelopeStage::Hold;
                    }
                }
                EnvelopeStage::Attack => {
                    if p.attack_s <= 0.0 {
                        self.level = 1.0;
                        self.stage_elapsed_s = 0.0;
                        self.stage = EnvelopeStage::Hold;
                        continue;
                    }
                    self.stage_elapsed_s += remaining_dt;
                    if self.stage_elapsed_s < p.attack_s {
                        let t = (self.stage_elapsed_s / p.attack_s).clamp(0.0, 1.0);
                        self.level = self.attack_start_level + (1.0 - self.attack_start_level) * t;
                        return self.level;
                    }
                    remaining_dt = self.stage_elapsed_s - p.attack_s;
                    self.stage_elapsed_s = 0.0;
                    self.level = 1.0;
                    self.stage = EnvelopeStage::Hold;
                }
                EnvelopeStage::Hold => {
                    if p.hold_s <= 0.0 {
                        self.stage_elapsed_s = 0.0;
                        self.stage = EnvelopeStage::Decay;
                        continue;
                    }
                    self.stage_elapsed_s += remaining_dt;
                    if self.stage_elapsed_s < p.hold_s {
                        self.level = 1.0;
                        return 1.0;
                    }
                    remaining_dt = self.stage_elapsed_s - p.hold_s;
                    self.stage_elapsed_s = 0.0;
                    self.stage = EnvelopeStage::Decay;
                }
                EnvelopeStage::Decay => {
                    if p.decay_s <= 0.0 {
                        self.level = p.sustain;
                        self.stage_elapsed_s = 0.0;
                        self.stage = EnvelopeStage::Sustain;
                        continue;
                    }
                    self.stage_elapsed_s += remaining_dt;
                    if self.stage_elapsed_s < p.decay_s {
                        let t = (self.stage_elapsed_s / p.decay_s).clamp(0.0, 1.0);
                        let curve = (1.0 - t) * (1.0 - t);
                        self.level = p.sustain + (1.0 - p.sustain) * curve;
                        return self.level;
                    }
                    self.stage_elapsed_s = 0.0;
                    self.level = p.sustain;
                    self.stage = EnvelopeStage::Sustain;
                    return self.level;
                }
                EnvelopeStage::Sustain => {
                    self.level = p.sustain;
                    return self.level;
                }
                EnvelopeStage::Release => {
                    if p.release_s <= 0.0 {
                        self.level = 0.0;
                        self.stage = EnvelopeStage::Idle;
                        return 0.0;
                    }
                    self.stage_elapsed_s += remaining_dt;
                    if self.stage_elapsed_s < p.release_s {
                        let t = (self.stage_elapsed_s / p.release_s).clamp(0.0, 1.0);
                        let curve = (1.0 - t) * (1.0 - t);
                        self.level = self.release_start_level * curve;
                        return self.level;
                    }
                    self.level = 0.0;
                    self.stage_elapsed_s = 0.0;
                    self.stage = EnvelopeStage::Idle;
                    return 0.0;
                }
            }
        }

        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dahdsr_full_lifecycle() {
        let sr = 1_000.0;
        let mut env = DahdsrEnvelope::new(DahdsrParams {
            delay_s: 0.01,
            attack_s: 0.02,
            hold_s: 0.01,
            decay_s: 0.02,
            sustain: 0.5,
            release_s: 0.02,
        });

        assert!(!env.is_active());
        env.note_on();
        assert!(env.is_active());
        assert_eq!(env.stage(), EnvelopeStage::Delay);

        // 10 ms delay = 10 samples (0..9 should be 0.0)
        for _ in 0..9 {
            assert_eq!(env.next_sample(sr), 0.0);
        }
        // Sample 10 crosses into Attack
        let a0 = env.next_sample(sr);
        assert_eq!(env.stage(), EnvelopeStage::Attack);
        assert!((0.0..=0.1).contains(&a0));

        // Finish remaining 20 ms attack
        for _ in 0..20 {
            env.next_sample(sr);
        }
        assert_eq!(env.stage(), EnvelopeStage::Hold);
        assert!((env.level() - 1.0).abs() < 1e-4);

        // Pass hold (10 ms) + decay (20 ms) -> reach Sustain at 0.5
        for _ in 0..35 {
            env.next_sample(sr);
        }
        assert_eq!(env.stage(), EnvelopeStage::Sustain);
        assert!((env.level() - 0.5).abs() < 1e-4);

        // Trigger note_off -> Release -> Idle
        env.note_off();
        assert_eq!(env.stage(), EnvelopeStage::Release);
        for _ in 0..25 {
            env.next_sample(sr);
        }
        assert!(!env.is_active());
        assert_eq!(env.stage(), EnvelopeStage::Idle);
        assert_eq!(env.level(), 0.0);
    }
}
