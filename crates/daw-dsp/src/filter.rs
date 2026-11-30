//! Zero-allocation Cytomic TPT State Variable Filter (SVF).

use crate::osc::sanitize_sample;
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

/// Filter response modes for `StateVariableFilter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FilterMode {
    #[default]
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

/// Cytomic Topology-Preserving Transform (TPT) State Variable Filter.
///
/// Unconditionally stable across audio-rate modulation with `cutoff_hz` in `20..=20000`
/// and `resonance` in `0.0..=0.98`. Zero heap allocations.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct StateVariableFilter {
    pub mode: FilterMode,
    pub cutoff_hz: f32,
    pub resonance: f32,
    #[serde(skip)]
    ic1eq: f32,
    #[serde(skip)]
    ic2eq: f32,
    #[serde(skip)]
    cached_cutoff: f32,
    #[serde(skip)]
    cached_res: f32,
    #[serde(skip)]
    cached_sr: f32,
    #[serde(skip)]
    a1: f32,
    #[serde(skip)]
    a2: f32,
    #[serde(skip)]
    a3: f32,
    #[serde(skip)]
    k: f32,
}

impl Default for StateVariableFilter {
    fn default() -> Self {
        Self::new(FilterMode::LowPass, 12_000.0, 0.1)
    }
}

impl StateVariableFilter {
    pub fn new(mode: FilterMode, cutoff_hz: f32, resonance: f32) -> Self {
        let safe_cutoff = if cutoff_hz.is_finite() {
            cutoff_hz.clamp(20.0, 20_000.0)
        } else {
            12_000.0
        };
        let safe_res = if resonance.is_finite() {
            resonance.clamp(0.0, 0.98)
        } else {
            0.0
        };
        let mut f = Self {
            mode,
            cutoff_hz: safe_cutoff,
            resonance: safe_res,
            ic1eq: 0.0,
            ic2eq: 0.0,
            cached_cutoff: -1.0,
            cached_res: -1.0,
            cached_sr: -1.0,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            k: 1.8,
        };
        f.update_coeffs(48_000.0);
        f
    }

    #[inline]
    pub fn set_params(&mut self, mode: FilterMode, cutoff_hz: f32, resonance: f32) {
        self.mode = mode;
        self.cutoff_hz = if cutoff_hz.is_finite() {
            cutoff_hz.clamp(20.0, 20_000.0)
        } else {
            12_000.0
        };
        self.resonance = if resonance.is_finite() {
            resonance.clamp(0.0, 0.98)
        } else {
            0.0
        };
    }

    #[inline]
    pub fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }

    #[inline]
    fn update_coeffs(&mut self, sample_rate: f32) {
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1_000.0)
        } else {
            48_000.0
        };
        let cutoff = if self.cutoff_hz.is_finite() {
            self.cutoff_hz.clamp(20.0, (0.45 * sr).min(20_000.0))
        } else {
            12_000.0
        };
        let res = if self.resonance.is_finite() {
            self.resonance.clamp(0.0, 0.98)
        } else {
            0.0
        };

        if (cutoff - self.cached_cutoff).abs() < 1e-4
            && (res - self.cached_res).abs() < 1e-5
            && (sr - self.cached_sr).abs() < 0.5
        {
            return;
        }

        let g = (PI * cutoff / sr).tan();
        let k = 2.0 * (1.0 - res);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;

        self.cached_cutoff = cutoff;
        self.cached_res = res;
        self.cached_sr = sr;
        self.k = k;
        self.a1 = a1;
        self.a2 = a2;
        self.a3 = a3;
    }

    #[inline]
    pub fn process(&mut self, input: f32, sample_rate: f32) -> f32 {
        self.update_coeffs(sample_rate);
        let v0 = sanitize_sample(input);
        let v3 = v0 - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;
        self.ic1eq = sanitize_sample(2.0 * v1 - self.ic1eq);
        self.ic2eq = sanitize_sample(2.0 * v2 - self.ic2eq);

        let out = match self.mode {
            FilterMode::LowPass => v2,
            FilterMode::HighPass => v0 - self.k * v1 - v2,
            FilterMode::BandPass => v1,
            FilterMode::Notch => v0 - self.k * v1,
        };
        sanitize_sample(out)
    }

    /// Filters `buf` in place with the current (constant) parameters: the same output as
    /// calling [`Self::process`] per sample, with the coefficient check done once.
    pub fn process_block(&mut self, buf: &mut [f32], sample_rate: f32) {
        self.update_coeffs(sample_rate);
        let (a1, a2, a3, k, mode) = (self.a1, self.a2, self.a3, self.k, self.mode);
        let mut ic1eq = self.ic1eq;
        let mut ic2eq = self.ic2eq;
        for x in buf.iter_mut() {
            let v0 = sanitize_sample(*x);
            let v3 = v0 - ic2eq;
            let v1 = a1 * ic1eq + a2 * v3;
            let v2 = ic2eq + a2 * ic1eq + a3 * v3;
            ic1eq = sanitize_sample(2.0 * v1 - ic1eq);
            ic2eq = sanitize_sample(2.0 * v2 - ic2eq);
            let out = match mode {
                FilterMode::LowPass => v2,
                FilterMode::HighPass => v0 - k * v1 - v2,
                FilterMode::BandPass => v1,
                FilterMode::Notch => v0 - k * v1,
            };
            *x = sanitize_sample(out);
        }
        self.ic1eq = ic1eq;
        self.ic2eq = ic2eq;
    }

    /// Processes a single sample with temporary modulated cutoff and resonance.
    #[inline]
    pub fn process_modulated(
        &mut self,
        input: f32,
        cutoff_hz: f32,
        resonance: f32,
        sample_rate: f32,
    ) -> f32 {
        self.cutoff_hz = if cutoff_hz.is_finite() {
            cutoff_hz.clamp(20.0, 20_000.0)
        } else {
            12_000.0
        };
        self.resonance = if resonance.is_finite() {
            resonance.clamp(0.0, 0.98)
        } else {
            0.0
        };
        self.process(input, sample_rate)
    }
}

/// Stereo pair of `StateVariableFilter`s sharing parameters.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct StereoStateVariableFilter {
    left: StateVariableFilter,
    right: StateVariableFilter,
}

impl Default for StereoStateVariableFilter {
    fn default() -> Self {
        Self::new(FilterMode::LowPass, 12_000.0, 0.1)
    }
}

impl StereoStateVariableFilter {
    pub fn new(mode: FilterMode, cutoff_hz: f32, resonance: f32) -> Self {
        Self {
            left: StateVariableFilter::new(mode, cutoff_hz, resonance),
            right: StateVariableFilter::new(mode, cutoff_hz, resonance),
        }
    }

    #[inline]
    pub fn set_params(&mut self, mode: FilterMode, cutoff_hz: f32, resonance: f32) {
        self.left.set_params(mode, cutoff_hz, resonance);
        self.right.set_params(mode, cutoff_hz, resonance);
    }

    #[inline]
    pub fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
    }

    /// Block version of [`Self::process_frame`] for constant parameters.
    pub fn process_block(&mut self, l: &mut [f32], r: &mut [f32], sample_rate: f32) {
        self.left.process_block(l, sample_rate);
        self.right.process_block(r, sample_rate);
    }

    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32, sample_rate: f32) -> (f32, f32) {
        (
            self.left.process(l, sample_rate),
            self.right.process(r, sample_rate),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::{Oscillator, Waveform};

    #[test]
    fn svf_attenuates_highs_in_lowpass_mode() {
        let mut svf = StateVariableFilter::new(FilterMode::LowPass, 300.0, 0.1);
        let mut osc_low = Oscillator::new(Waveform::Sine);
        let mut osc_high = Oscillator::new(Waveform::Sine);

        let mut rms_low = 0.0_f32;
        let mut rms_high = 0.0_f32;
        for _ in 0..2048 {
            let y = svf.process(osc_low.next_sample(100.0, 48_000.0), 48_000.0);
            rms_low += y * y;
        }
        svf.reset();
        for _ in 0..2048 {
            let y = svf.process(osc_high.next_sample(6_000.0, 48_000.0), 48_000.0);
            rms_high += y * y;
        }
        assert!(rms_low > rms_high * 50.0);
    }

    #[test]
    fn svf_remains_stable_at_extremes() {
        for mode in [
            FilterMode::LowPass,
            FilterMode::HighPass,
            FilterMode::BandPass,
            FilterMode::Notch,
        ] {
            let mut svf = StateVariableFilter::new(mode, 20_000.0, 0.98);
            for i in 0..4096 {
                let x = if i % 64 == 0 { 1.0 } else { 0.0 };
                let cutoff = if i % 2 == 0 { 20.0 } else { 20_000.0 };
                let y = svf.process_modulated(x, cutoff, 0.98, 44_100.0);
                assert!(y.is_finite());
                assert!(y.abs() < 100.0);
            }
        }
    }
}
