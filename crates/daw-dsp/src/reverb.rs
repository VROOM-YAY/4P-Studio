//! Pre-allocated stereo Freeverb/Schroeder algorithmic reverb with pre-delay line.

use crate::osc::sanitize_sample;
use crate::AudioEffect;
use serde::{Deserialize, Serialize};

const NUM_COMBS: usize = 8;
const NUM_ALLPASS: usize = 4;
const STEREO_SPREAD_44K: usize = 23;
const MAX_SR_SCALE: usize = 5; // Supports up to 192 kHz cleanly without reallocations.
const MAX_PRE_DELAY_SAMPLES: usize = 48_000; // 250 ms @ 192 kHz.

const COMB_TUNINGS_44K: [usize; NUM_COMBS] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNINGS_44K: [usize; NUM_ALLPASS] = [556, 441, 341, 225];

/// Serializable parameter snapshot for `AlgorithmicReverb`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AlgorithmicReverbParams {
    pub room_size: f32,
    pub decay: f32,
    pub damping: f32,
    pub pre_delay_ms: f32,
    pub width: f32,
    pub mix: f32,
    pub bypassed: bool,
}

impl Default for AlgorithmicReverbParams {
    fn default() -> Self {
        Self {
            room_size: 0.65,
            decay: 0.65,
            damping: 0.4,
            pre_delay_ms: 12.0,
            width: 1.0,
            mix: 0.28,
            bypassed: false,
        }
    }
}

#[derive(Debug, Clone)]
struct CombFilter {
    buf: Vec<f32>,
    active_len: usize,
    idx: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(max_len: usize, init_len: usize) -> Self {
        Self {
            buf: vec![0.0; max_len],
            active_len: init_len.clamp(8, max_len),
            idx: 0,
            filter_store: 0.0,
        }
    }

    fn set_active_len(&mut self, len: usize) {
        let clamped = len.clamp(8, self.buf.len());
        if clamped != self.active_len {
            self.active_len = clamped;
            if self.idx >= self.active_len {
                self.idx %= self.active_len;
            }
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let output = self.buf[self.idx];
        self.filter_store = sanitize_sample(output * damp2 + self.filter_store * damp1);
        self.buf[self.idx] = sanitize_sample(input + self.filter_store * feedback);
        self.idx += 1;
        if self.idx >= self.active_len {
            self.idx = 0;
        }
        output
    }
}

#[derive(Debug, Clone)]
struct AllpassFilter {
    buf: Vec<f32>,
    active_len: usize,
    idx: usize,
}

impl AllpassFilter {
    fn new(max_len: usize, init_len: usize) -> Self {
        Self {
            buf: vec![0.0; max_len],
            active_len: init_len.clamp(8, max_len),
            idx: 0,
        }
    }

    fn set_active_len(&mut self, len: usize) {
        let clamped = len.clamp(8, self.buf.len());
        if clamped != self.active_len {
            self.active_len = clamped;
            if self.idx >= self.active_len {
                self.idx %= self.active_len;
            }
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let output = -input + buf_out;
        self.buf[self.idx] = sanitize_sample(input + buf_out * 0.5);
        self.idx += 1;
        if self.idx >= self.active_len {
            self.idx = 0;
        }
        output
    }
}

/// Pre-allocated stereo algorithmic reverb (Freeverb/Schroeder comb+allpass tank + pre-delay).
#[derive(Debug, Clone)]
pub struct AlgorithmicReverb {
    pub room_size: f32,
    pub decay: f32,
    pub damping: f32,
    pub pre_delay_ms: f32,
    pub width: f32,
    pub mix: f32,
    pub bypassed: bool,
    combs_l: [CombFilter; NUM_COMBS],
    combs_r: [CombFilter; NUM_COMBS],
    allpass_l: [AllpassFilter; NUM_ALLPASS],
    allpass_r: [AllpassFilter; NUM_ALLPASS],
    pre_delay_l: Vec<f32>,
    pre_delay_r: Vec<f32>,
    pre_delay_idx: usize,
}

impl Default for AlgorithmicReverb {
    fn default() -> Self {
        Self::new()
    }
}

impl AlgorithmicReverb {
    pub fn new() -> Self {
        Self::from_params(AlgorithmicReverbParams::default())
    }

    pub fn from_params(params: AlgorithmicReverbParams) -> Self {
        let combs_l = std::array::from_fn(|i| {
            let base = COMB_TUNINGS_44K[i];
            CombFilter::new((base + STEREO_SPREAD_44K) * MAX_SR_SCALE, base)
        });
        let combs_r = std::array::from_fn(|i| {
            let base = COMB_TUNINGS_44K[i] + STEREO_SPREAD_44K;
            CombFilter::new(base * MAX_SR_SCALE, base)
        });
        let allpass_l = std::array::from_fn(|i| {
            let base = ALLPASS_TUNINGS_44K[i];
            AllpassFilter::new((base + STEREO_SPREAD_44K) * MAX_SR_SCALE, base)
        });
        let allpass_r = std::array::from_fn(|i| {
            let base = ALLPASS_TUNINGS_44K[i] + STEREO_SPREAD_44K;
            AllpassFilter::new(base * MAX_SR_SCALE, base)
        });

        Self {
            room_size: params.room_size,
            decay: params.decay,
            damping: params.damping,
            pre_delay_ms: params.pre_delay_ms,
            width: params.width,
            mix: params.mix,
            bypassed: params.bypassed,
            combs_l,
            combs_r,
            allpass_l,
            allpass_r,
            pre_delay_l: vec![0.0; MAX_PRE_DELAY_SAMPLES],
            pre_delay_r: vec![0.0; MAX_PRE_DELAY_SAMPLES],
            pre_delay_idx: 0,
        }
    }

    pub fn to_params(&self) -> AlgorithmicReverbParams {
        AlgorithmicReverbParams {
            room_size: self.room_size,
            decay: self.decay,
            damping: self.damping,
            pre_delay_ms: self.pre_delay_ms,
            width: self.width,
            mix: self.mix,
            bypassed: self.bypassed,
        }
    }

    pub fn apply_params(&mut self, params: AlgorithmicReverbParams) {
        self.room_size = params.room_size;
        self.decay = params.decay;
        self.damping = params.damping;
        self.pre_delay_ms = params.pre_delay_ms;
        self.width = params.width;
        self.mix = params.mix;
        self.bypassed = params.bypassed;
    }
}

impl AudioEffect for AlgorithmicReverb {
    fn reset(&mut self) {
        for c in &mut self.combs_l {
            c.reset();
        }
        for c in &mut self.combs_r {
            c.reset();
        }
        for a in &mut self.allpass_l {
            a.reset();
        }
        for a in &mut self.allpass_r {
            a.reset();
        }
        self.pre_delay_l.fill(0.0);
        self.pre_delay_r.fill(0.0);
        self.pre_delay_idx = 0;
    }

    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) {
        let len = left.len().min(right.len());
        if len == 0 || self.bypassed {
            return;
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.clamp(8_000.0, 192_000.0)
        } else {
            48_000.0
        };

        let room = if self.room_size.is_finite() {
            self.room_size.clamp(0.0, 1.0)
        } else {
            0.65
        };
        let decay = if self.decay.is_finite() {
            self.decay.clamp(0.0, 1.0)
        } else {
            0.65
        };
        let damping = if self.damping.is_finite() {
            self.damping.clamp(0.0, 1.0)
        } else {
            0.4
        };
        let pre_delay_ms = if self.pre_delay_ms.is_finite() {
            self.pre_delay_ms.clamp(0.0, 250.0)
        } else {
            12.0
        };
        let width = if self.width.is_finite() {
            self.width.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mix = if self.mix.is_finite() {
            self.mix.clamp(0.0, 1.0)
        } else {
            0.28
        };

        let sr_scale = sr / 44_100.0;
        let size_scale = (0.55 + 0.45 * room) * sr_scale;
        for idx in 0..NUM_COMBS {
            let l_len = (COMB_TUNINGS_44K[idx] as f32 * size_scale).round() as usize;
            let r_len =
                ((COMB_TUNINGS_44K[idx] + STEREO_SPREAD_44K) as f32 * size_scale).round() as usize;
            self.combs_l[idx].set_active_len(l_len);
            self.combs_r[idx].set_active_len(r_len);
        }
        for idx in 0..NUM_ALLPASS {
            let l_len = (ALLPASS_TUNINGS_44K[idx] as f32 * sr_scale).round() as usize;
            let r_len =
                ((ALLPASS_TUNINGS_44K[idx] + STEREO_SPREAD_44K) as f32 * sr_scale).round() as usize;
            self.allpass_l[idx].set_active_len(l_len);
            self.allpass_r[idx].set_active_len(r_len);
        }

        // Strict feedback ceiling (< 0.96) guarantees monotonic tail decay.
        let rt_factor = (0.4 * room + 0.6 * decay).clamp(0.0, 1.0);
        let feedback = 0.68 + rt_factor * 0.275;
        let damp1 = damping * 0.65;
        let damp2 = 1.0 - damp1;

        let wet1 = 0.5 * (1.0 + width);
        let wet2 = 0.5 * (1.0 - width);
        const INPUT_GAIN: f32 = 0.015;

        let pd_len = self.pre_delay_l.len();
        let pd_samples = ((pre_delay_ms * 0.001 * sr).round() as usize).min(pd_len - 1);

        for i in 0..len {
            let dry_l = sanitize_sample(left[i]);
            let dry_r = sanitize_sample(right[i]);

            self.pre_delay_l[self.pre_delay_idx] = dry_l;
            self.pre_delay_r[self.pre_delay_idx] = dry_r;
            let mut read_idx = self.pre_delay_idx + pd_len - pd_samples;
            if read_idx >= pd_len {
                read_idx -= pd_len;
            }
            let feed_in = (self.pre_delay_l[read_idx] + self.pre_delay_r[read_idx]) * INPUT_GAIN;
            self.pre_delay_idx += 1;
            if self.pre_delay_idx >= pd_len {
                self.pre_delay_idx = 0;
            }

            let mut acc_l = 0.0_f32;
            let mut acc_r = 0.0_f32;
            for idx in 0..NUM_COMBS {
                acc_l += self.combs_l[idx].process(feed_in, feedback, damp1, damp2);
                acc_r += self.combs_r[idx].process(feed_in, feedback, damp1, damp2);
            }

            for idx in 0..NUM_ALLPASS {
                acc_l = self.allpass_l[idx].process(acc_l);
                acc_r = self.allpass_r[idx].process(acc_r);
            }

            let wet_l = acc_l * wet1 + acc_r * wet2;
            let wet_r = acc_r * wet1 + acc_l * wet2;

            left[i] = sanitize_sample(dry_l * (1.0 - mix) + wet_l * mix);
            right[i] = sanitize_sample(dry_r * (1.0 - mix) + wet_r * mix);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverb_impulse_decays_smoothly_and_stays_bounded() {
        let mut rev = AlgorithmicReverb::new();
        rev.pre_delay_ms = 0.0;
        rev.room_size = 0.7;
        rev.decay = 0.65;
        rev.mix = 1.0;

        let mut l = vec![0.0_f32; 48_000];
        let mut r = vec![0.0_f32; 48_000];
        l[0] = 1.0;
        r[0] = 1.0;

        rev.process_stereo(&mut l, &mut r, 48_000.0);

        let early_rms = (l[2_000..10_000].iter().map(|x| x * x).sum::<f32>() / 8_000.0).sqrt();
        let late_rms = (l[38_000..48_000].iter().map(|x| x * x).sum::<f32>() / 10_000.0).sqrt();
        assert!(early_rms > 1e-3, "reverb produced insufficient tail: {early_rms}");
        assert!(
            late_rms < early_rms,
            "reverb did not decay: early={early_rms}, late={late_rms}"
        );
        assert!(l.iter().chain(r.iter()).all(|x| x.is_finite() && x.abs() <= 1.5));
    }

    #[test]
    fn reverb_higher_decay_sustains_longer_tail() {
        let run_tail = |decay: f32| -> f32 {
            let mut rev = AlgorithmicReverb::new();
            rev.decay = decay;
            rev.mix = 1.0;
            let mut l = vec![0.0_f32; 32_000];
            let mut r = vec![0.0_f32; 32_000];
            l[0] = 1.0;
            r[0] = 1.0;
            rev.process_stereo(&mut l, &mut r, 48_000.0);
            l[20_000..].iter().map(|x| x * x).sum::<f32>()
        };
        let short_energy = run_tail(0.15);
        let long_energy = run_tail(0.92);
        assert!(
            long_energy > short_energy * 4.0,
            "expected longer tail: short={short_energy}, long={long_energy}"
        );
    }
}
