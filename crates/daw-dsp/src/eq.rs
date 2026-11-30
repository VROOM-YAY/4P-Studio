//! Zero-allocation 7-band RBJ biquad parametric equalizer with live magnitude curve evaluation.

use crate::osc::sanitize_sample;
use crate::AudioEffect;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub const EQ_BANDS: usize = 7;

/// Biquad filter topology per EQ band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EqBandKind {
    LowShelf,
    #[default]
    Bell,
    HighShelf,
    LowPass,
    HighPass,
}

/// Configuration for a single parametric EQ band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub enabled: bool,
    pub kind: EqBandKind,
    pub freq_hz: f32,
    pub q: f32,
    pub gain_db: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: EqBandKind::Bell,
            freq_hz: 1_000.0,
            q: 1.0,
            gain_db: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BiquadCoeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl BiquadCoeffs {
    const fn unity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    /// Exactly the pass-through filter.
    fn is_unity(&self) -> bool {
        self.b0 == 1.0 && self.b1 == 0.0 && self.b2 == 0.0 && self.a1 == 0.0 && self.a2 == 0.0
    }

    /// Smoothed so close to pass-through that the difference is far below audibility.
    fn is_near_unity(&self) -> bool {
        (self.b0 - 1.0).abs() < 1.0e-6
            && self.b1.abs() < 1.0e-6
            && self.b2.abs() < 1.0e-6
            && self.a1.abs() < 1.0e-6
            && self.a2.abs() < 1.0e-6
    }

    /// Coefficient smoothing has finished (difference below f32 output resolution).
    fn is_close_to(&self, other: &Self) -> bool {
        const EPS: f64 = 1.0e-10;
        (self.b0 - other.b0).abs() < EPS
            && (self.b1 - other.b1).abs() < EPS
            && (self.b2 - other.b2).abs() < EPS
            && (self.a1 - other.a1).abs() < EPS
            && (self.a2 - other.a2).abs() < EPS
    }
}

#[derive(Debug, Clone, Copy)]
struct BandState {
    current: BiquadCoeffs,
    target: BiquadCoeffs,
    z1_l: f64,
    z2_l: f64,
    z1_r: f64,
    z2_r: f64,
    last_enabled: bool,
    last_kind: EqBandKind,
    last_freq: f32,
    last_q: f32,
    last_gain: f32,
    last_sr: f32,
    initialized: bool,
}

impl Default for BandState {
    fn default() -> Self {
        Self {
            current: BiquadCoeffs::unity(),
            target: BiquadCoeffs::unity(),
            z1_l: 0.0,
            z2_l: 0.0,
            z1_r: 0.0,
            z2_r: 0.0,
            last_enabled: false,
            last_kind: EqBandKind::Bell,
            last_freq: -1.0,
            last_q: -1.0,
            last_gain: -999.0,
            last_sr: -1.0,
            initialized: false,
        }
    }
}

impl BandState {
    fn reset_memory(&mut self) {
        self.z1_l = 0.0;
        self.z2_l = 0.0;
        self.z1_r = 0.0;
        self.z2_r = 0.0;
        self.initialized = false;
    }
}

/// 7-band RBJ cookbook parametric equalizer (`Fruity Parametric EQ 2` architecture).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParametricEq {
    pub bands: [EqBand; EQ_BANDS],
    pub mix: f32,
    pub bypassed: bool,
    #[serde(skip)]
    states: [BandState; EQ_BANDS],
}

impl Default for ParametricEq {
    fn default() -> Self {
        let bands = [
            EqBand {
                enabled: true,
                kind: EqBandKind::LowShelf,
                freq_hz: 60.0,
                q: 0.707,
                gain_db: 0.0,
            },
            EqBand {
                enabled: true,
                kind: EqBandKind::Bell,
                freq_hz: 180.0,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                enabled: true,
                kind: EqBandKind::Bell,
                freq_hz: 500.0,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                enabled: true,
                kind: EqBandKind::Bell,
                freq_hz: 1_200.0,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                enabled: true,
                kind: EqBandKind::Bell,
                freq_hz: 3_200.0,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                enabled: true,
                kind: EqBandKind::Bell,
                freq_hz: 7_500.0,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                enabled: true,
                kind: EqBandKind::HighShelf,
                freq_hz: 12_000.0,
                q: 0.707,
                gain_db: 0.0,
            },
        ];
        Self {
            bands,
            mix: 1.0,
            bypassed: false,
            states: [BandState::default(); EQ_BANDS],
        }
    }
}

impl ParametricEq {
    pub fn new(bands: [EqBand; EQ_BANDS]) -> Self {
        Self {
            bands,
            mix: 1.0,
            bypassed: false,
            states: [BandState::default(); EQ_BANDS],
        }
    }

    /// Evaluates the combined EQ magnitude response in dB at `freq_hz` for UI curve rendering.
    pub fn magnitude_response_db(&self, freq_hz: f32, sample_rate: f32) -> f32 {
        if self.bypassed {
            return 0.0;
        }
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1_000.0)
        } else {
            48_000.0
        };
        let f = if freq_hz.is_finite() {
            freq_hz.clamp(1.0, 0.499 * sr)
        } else {
            1_000.0
        };
        let mix = if self.mix.is_finite() {
            f64::from(self.mix.clamp(0.0, 1.0))
        } else {
            1.0
        };
        if mix <= 0.0 {
            return 0.0;
        }

        let w = TAU * f64::from(f) / f64::from(sr);
        let cos_w = w.cos();
        let sin_w = w.sin();
        let cos_2w = (2.0 * w).cos();
        let sin_2w = (2.0 * w).sin();

        let mut h_re = 1.0_f64;
        let mut h_im = 0.0_f64;

        for band in &self.bands {
            if !band.enabled {
                continue;
            }
            let c = compute_rbj_coeffs(*band, sr);
            let num_re = c.b0 + c.b1 * cos_w + c.b2 * cos_2w;
            let num_im = -c.b1 * sin_w - c.b2 * sin_2w;
            let den_re = 1.0 + c.a1 * cos_w + c.a2 * cos_2w;
            let den_im = -c.a1 * sin_w - c.a2 * sin_2w;
            let den_mag2 = (den_re * den_re + den_im * den_im).max(1.0e-24);

            let b_re = (num_re * den_re + num_im * den_im) / den_mag2;
            let b_im = (num_im * den_re - num_re * den_im) / den_mag2;

            let next_re = h_re * b_re - h_im * b_im;
            let next_im = h_re * b_im + h_im * b_re;
            h_re = next_re;
            h_im = next_im;
        }

        let tot_re = (1.0 - mix) + mix * h_re;
        let tot_im = mix * h_im;
        let mag_sq = (tot_re * tot_re + tot_im * tot_im).max(1.0e-24);
        (10.0 * mag_sq.log10()) as f32
    }
}

impl AudioEffect for ParametricEq {
    fn reset(&mut self) {
        for state in &mut self.states {
            state.reset_memory();
        }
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
        let mix = if self.mix.is_finite() {
            self.mix.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if mix <= 0.0 {
            return;
        }

        // Smooth coefficient transitions over ~4 ms to prevent zipper noise.
        let smooth = 1.0 - (-1.0_f64 / (0.004 * f64::from(sr))).exp();

        for (band_idx, band) in self.bands.iter().enumerate() {
            let st = &mut self.states[band_idx];
            if !st.initialized
                || st.last_enabled != band.enabled
                || st.last_kind != band.kind
                || (st.last_freq - band.freq_hz).abs() > 1e-3
                || (st.last_q - band.q).abs() > 1e-4
                || (st.last_gain - band.gain_db).abs() > 1e-3
                || (st.last_sr - sr).abs() > 0.5
            {
                // A bell / shelf at 0 dB is a mathematically flat filter: treat it like a
                // disabled band so it costs nothing (most bands of a typical EQ are flat).
                let flat = !band.enabled
                    || (matches!(
                        band.kind,
                        EqBandKind::Bell | EqBandKind::LowShelf | EqBandKind::HighShelf
                    ) && !(band.gain_db.abs() >= 1.0e-4));
                st.target = if flat {
                    BiquadCoeffs::unity()
                } else {
                    compute_rbj_coeffs(*band, sr)
                };
                if !st.initialized {
                    st.current = st.target;
                    st.initialized = true;
                }
                st.last_enabled = band.enabled;
                st.last_kind = band.kind;
                st.last_freq = band.freq_hz;
                st.last_q = band.q;
                st.last_gain = band.gain_db;
                st.last_sr = sr;
            }
        }

        // Band-major processing: each chunk runs through one band at a time (the bands are
        // serial stages, so the result is the same as sample-major order). That lets idle
        // bands be skipped outright and settled bands run without coefficient smoothing.
        const CHUNK: usize = 128;
        let mut wet_l = [0.0_f64; CHUNK];
        let mut wet_r = [0.0_f64; CHUNK];
        let mut start = 0;
        while start < len {
            let n = (len - start).min(CHUNK);
            let l = &mut left[start..start + n];
            let r = &mut right[start..start + n];
            for i in 0..n {
                wet_l[i] = f64::from(sanitize_sample(l[i]));
                wet_r[i] = f64::from(sanitize_sample(r[i]));
            }

            for st in &mut self.states {
                if st.target.is_unity() && st.current.is_near_unity() {
                    st.current = BiquadCoeffs::unity();
                    st.z1_l = 0.0;
                    st.z2_l = 0.0;
                    st.z1_r = 0.0;
                    st.z2_r = 0.0;
                    continue;
                }

                if st.current.is_close_to(&st.target) {
                    st.current = st.target;
                    let c = st.current;
                    for i in 0..n {
                        // Transposed Direct Form II (TDF-II) in f64
                        let out_l = c.b0 * wet_l[i] + st.z1_l;
                        st.z1_l = flush_f64(c.b1 * wet_l[i] - c.a1 * out_l + st.z2_l);
                        st.z2_l = flush_f64(c.b2 * wet_l[i] - c.a2 * out_l);
                        wet_l[i] = out_l;

                        let out_r = c.b0 * wet_r[i] + st.z1_r;
                        st.z1_r = flush_f64(c.b1 * wet_r[i] - c.a1 * out_r + st.z2_r);
                        st.z2_r = flush_f64(c.b2 * wet_r[i] - c.a2 * out_r);
                        wet_r[i] = out_r;
                    }
                } else {
                    for i in 0..n {
                        st.current.b0 += (st.target.b0 - st.current.b0) * smooth;
                        st.current.b1 += (st.target.b1 - st.current.b1) * smooth;
                        st.current.b2 += (st.target.b2 - st.current.b2) * smooth;
                        st.current.a1 += (st.target.a1 - st.current.a1) * smooth;
                        st.current.a2 += (st.target.a2 - st.current.a2) * smooth;
                        let c = st.current;

                        let out_l = c.b0 * wet_l[i] + st.z1_l;
                        st.z1_l = flush_f64(c.b1 * wet_l[i] - c.a1 * out_l + st.z2_l);
                        st.z2_l = flush_f64(c.b2 * wet_l[i] - c.a2 * out_l);
                        wet_l[i] = out_l;

                        let out_r = c.b0 * wet_r[i] + st.z1_r;
                        st.z1_r = flush_f64(c.b1 * wet_r[i] - c.a1 * out_r + st.z2_r);
                        st.z2_r = flush_f64(c.b2 * wet_r[i] - c.a2 * out_r);
                        wet_r[i] = out_r;
                    }
                }
            }

            for i in 0..n {
                let dry_l = sanitize_sample(l[i]);
                let dry_r = sanitize_sample(r[i]);
                l[i] = sanitize_sample(dry_l * (1.0 - mix) + (wet_l[i] as f32) * mix);
                r[i] = sanitize_sample(dry_r * (1.0 - mix) + (wet_r[i] as f32) * mix);
            }
            start += n;
        }
    }
}

#[inline]
fn flush_f64(x: f64) -> f64 {
    if x.is_finite() && x.abs() >= 1.0e-30 {
        x
    } else {
        0.0
    }
}

fn compute_rbj_coeffs(band: EqBand, sample_rate: f32) -> BiquadCoeffs {
    if !band.enabled {
        return BiquadCoeffs::unity();
    }
    let sr = f64::from(sample_rate.max(1_000.0));
    let fc = if band.freq_hz.is_finite() {
        f64::from(band.freq_hz).clamp(10.0, 0.48 * sr)
    } else {
        1_000.0
    };
    let q = if band.q.is_finite() {
        f64::from(band.q).clamp(0.1, 24.0)
    } else {
        1.0
    };
    let gain_db = if band.gain_db.is_finite() {
        f64::from(band.gain_db).clamp(-36.0, 36.0)
    } else {
        0.0
    };

    let w0 = TAU * fc / sr;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);
    let a = 10.0_f64.powf(gain_db / 40.0);

    let (b0, b1, b2, a0, a1, a2) = match band.kind {
        EqBandKind::LowPass => (
            (1.0 - cos_w0) * 0.5,
            1.0 - cos_w0,
            (1.0 - cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqBandKind::HighPass => (
            (1.0 + cos_w0) * 0.5,
            -(1.0 + cos_w0),
            (1.0 + cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqBandKind::Bell => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqBandKind::LowShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        EqBandKind::HighShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
    };

    let inv_a0 = 1.0 / a0;
    BiquadCoeffs {
        b0: b0 * inv_a0,
        b1: b1 * inv_a0,
        b2: b2 * inv_a0,
        a1: a1 * inv_a0,
        a2: a2 * inv_a0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::{Oscillator, Waveform};

    #[test]
    fn eq_magnitude_curve_matches_band_gains() {
        let mut eq = ParametricEq::default();
        eq.bands[3] = EqBand {
            enabled: true,
            kind: EqBandKind::Bell,
            freq_hz: 1_000.0,
            q: 1.4,
            gain_db: 6.0,
        };
        let peak_db = eq.magnitude_response_db(1_000.0, 48_000.0);
        assert!((peak_db - 6.0).abs() < 0.05, "got {peak_db}");
        let far_db = eq.magnitude_response_db(50.0, 48_000.0);
        assert!(far_db.abs() < 0.15, "got {far_db}");

        // High-pass cut below cutoff
        eq.bands[0] = EqBand {
            enabled: true,
            kind: EqBandKind::HighPass,
            freq_hz: 500.0,
            q: 0.707,
            gain_db: 0.0,
        };
        assert!(eq.magnitude_response_db(40.0, 48_000.0) < -30.0);
    }

    #[test]
    fn eq_processes_audio_matches_curve_and_stays_finite() {
        let mut eq = ParametricEq::default();
        eq.bands[3] = EqBand {
            enabled: true,
            kind: EqBandKind::Bell,
            freq_hz: 1_000.0,
            q: 1.0,
            gain_db: 6.0,
        };
        let mut osc = Oscillator::new(Waveform::Sine);
        let mut l = vec![0.0_f32; 4096];
        for s in &mut l {
            *s = osc.next_sample(1_000.0, 48_000.0) * 0.25;
        }
        let mut r = l.clone();
        let in_rms: f32 = (l.iter().map(|x| x * x).sum::<f32>() / l.len() as f32).sqrt();

        eq.process_stereo(&mut l, &mut r, 48_000.0);
        let out_rms: f32 =
            (l[2048..].iter().map(|x| x * x).sum::<f32>() / 2048.0).sqrt();
        let measured_db = 20.0 * (out_rms / in_rms).log10();
        assert!((measured_db - 6.0).abs() < 0.25, "measured {measured_db} dB");
        assert!(l.iter().chain(r.iter()).all(|x| x.is_finite()));
    }

    #[test]
    fn rbj_corner_gain_handles_full_18db_range_for_all_band_types() {
        for (kind, gain_db, q, expected_db) in [
            (EqBandKind::Bell, 18.0_f32, 1.0_f32, 18.0_f32),
            (EqBandKind::Bell, -18.0, 1.0, -18.0),
            (EqBandKind::LowShelf, 36.0, 0.707, 18.0),
            (EqBandKind::LowShelf, -36.0, 0.707, -18.0),
            (EqBandKind::HighShelf, 36.0, 0.707, 18.0),
            (EqBandKind::HighShelf, -36.0, 0.707, -18.0),
            (EqBandKind::HighPass, 0.0, 4.0, 20.0 * 4.0_f32.log10()),
            (EqBandKind::LowPass, 0.0, 0.5, 20.0 * 0.5_f32.log10()),
        ] {
            let mut eq = ParametricEq::default();
            eq.bands.iter_mut().for_each(|b| b.enabled = false);
            eq.bands[0] = EqBand {
                enabled: true,
                kind,
                freq_hz: 1_000.0,
                q,
                gain_db,
            };
            let actual = eq.magnitude_response_db(1_000.0, 48_000.0);
            assert!(
                (actual - expected_db).abs() < 0.05,
                "{kind:?} expected {expected_db} dB at fc, got {actual} dB"
            );
        }
    }
}
