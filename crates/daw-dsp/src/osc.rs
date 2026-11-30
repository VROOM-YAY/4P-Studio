//! Anti-aliased PolyBLEP/PolyBLAMP oscillators, deterministic noise, and pitch/level utilities.

use serde::{Deserialize, Serialize};
use crate::fastmath::{fast_tanh, sin_cycle, wrap01};
use std::f32::consts::{FRAC_PI_4, TAU};

/// Oscillator waveform shapes (matching 3x Osc + standard subtractive shapes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Waveform {
    #[default]
    Sine,
    Triangle,
    Saw,
    Square,
    AnalogSaw,
    Noise,
}

/// Flushes NaN, Inf, and subnormal values to `0.0` to protect the audio thread.
#[inline]
pub fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() {
        if x.abs() < 1.0e-24 {
            0.0
        } else {
            x
        }
    } else {
        0.0
    }
}

/// Converts a MIDI note number (`69` = A4 = 440 Hz) to frequency in Hz.
#[inline]
pub fn midi_to_hz(note: u8) -> f32 {
    440.0 * 2.0_f32.powf((f32::from(note) - 69.0) / 12.0)
}

/// Converts a fractional MIDI note number (with pitch bend/fine detune) to frequency in Hz.
#[inline]
pub fn midi_to_hz_f32(note: f32) -> f32 {
    let clamped = if note.is_finite() {
        note.clamp(-24.0, 140.0)
    } else {
        69.0
    };
    440.0 * 2.0_f32.powf((clamped - 69.0) / 12.0)
}

/// Converts decibels to linear amplitude (`0.0 dB` -> `1.0`, `<= -120 dB` -> `0.0`).
#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    if !db.is_finite() {
        return if db.is_sign_negative() { 0.0 } else { 1.0 };
    }
    if db <= -120.0 {
        0.0
    } else {
        10.0_f32.powf(db.clamp(-120.0, 48.0) / 20.0)
    }
}

/// Converts linear amplitude to decibels (clamped at `-120.0 dB` floor).
#[inline]
pub fn linear_to_db(linear: f32) -> f32 {
    if !linear.is_finite() || linear <= 1.0e-6 {
        -120.0
    } else {
        20.0 * linear.log10()
    }
}

/// Constant-power stereo pan gains `(left, right)` for `pan` in `-1.0..=1.0`.
#[inline]
pub fn equal_power_pan(pan: f32) -> (f32, f32) {
    let p = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let angle = (p + 1.0) * FRAC_PI_4;
    (angle.cos(), angle.sin())
}

/// Polynomial band-limited step correction (PolyBLEP) for step discontinuities of height 2.
///
/// `t` is normalized phase in `[0.0, 1.0)` and `dt` is phase increment per sample.
#[inline]
pub fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 || dt >= 0.5 {
        return 0.0;
    }
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// Polynomial band-limited ramp correction (PolyBLAMP) for derivative discontinuities.
#[inline]
pub fn poly_blamp(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 || dt >= 0.25 {
        return 0.0;
    }
    let fade = ((0.25 - dt) / 0.05).clamp(0.0, 1.0);
    if t < dt {
        let x = 1.0 - t / dt;
        fade * (dt / 6.0) * x * x * x
    } else if t > 1.0 - dt {
        let x = 1.0 + (t - 1.0) / dt;
        fade * (dt / 6.0) * x * x * x
    } else {
        0.0
    }
}

/// Shared polyphonic voice allocation / stealing policy for fixed-size voice arrays.
///
/// `inspect` returns `(active, released, pitch, env_level, age)`.
pub(crate) fn select_voice_slot<T>(
    voices: &[T],
    pitch: u8,
    inspect: impl Fn(&T) -> (bool, bool, u8, f32, u64),
) -> usize {
    if let Some((idx, _)) = voices.iter().enumerate().find(|(_, v)| !inspect(v).0) {
        return idx;
    }
    if let Some((idx, _)) = voices.iter().enumerate().find(|(_, v)| {
        let (active, _, v_pitch, _, _) = inspect(v);
        active && v_pitch == pitch
    }) {
        return idx;
    }
    let mut best_idx = 0;
    let mut best_released = false;
    let mut best_level = f32::MAX;
    let mut best_age = u64::MAX;
    for (i, v) in voices.iter().enumerate() {
        let (_, released, _, level, age) = inspect(v);
        if (released && !best_released)
            || (released == best_released && level < best_level)
            || (released == best_released
                && (level - best_level).abs() < 1e-6
                && age < best_age)
        {
            best_idx = i;
            best_released = released;
            best_level = level;
            best_age = age;
        }
    }
    best_idx
}

/// Stereo balance pan gains `(left, right)` in `0.0..=1.0` for pre-recorded stereo buffers.
#[inline]
pub fn stereo_balance_pan(pan: f32) -> (f32, f32) {
    let p = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (1.0 - p.max(0.0), 1.0 + p.min(0.0))
}

/// Fast deterministic XorShift32 PRNG for audio-thread noise synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct XorShift32 {
    state: u32,
}

impl Default for XorShift32 {
    fn default() -> Self {
        Self::new(0x9E37_79B9)
    }
}

impl XorShift32 {
    #[inline]
    pub fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9 } else { seed },
        }
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = if x == 0 { 0x9E37_79B9 } else { x };
        self.state
    }

    /// Generates a deterministic sample in `[-1.0, 1.0]`.
    #[inline]
    pub fn next_bipolar(&mut self) -> f32 {
        // Use top 24 bits for uniform mantissa precision in [-1.0, 1.0].
        let bits = (self.next_u32() >> 8) as f32;
        (bits / 8_388_607.5) - 1.0
    }
}

/// Anti-aliased PolyBLEP / PolyBLAMP audio oscillator.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Oscillator {
    phase: f32,
    waveform: Waveform,
    pulse_width: f32,
    anti_aliased: bool,
    analog_lp: f32,
    rng: XorShift32,
    seed: u32,
}

impl Default for Oscillator {
    fn default() -> Self {
        Self::new(Waveform::Sine)
    }
}

impl Oscillator {
    pub fn new(waveform: Waveform) -> Self {
        Self::with_seed(waveform, 0x9E37_79B9)
    }

    pub fn with_seed(waveform: Waveform, seed: u32) -> Self {
        let s = if seed == 0 { 0x9E37_79B9 } else { seed };
        Self {
            phase: 0.0,
            waveform,
            pulse_width: 0.5,
            anti_aliased: true,
            analog_lp: 0.0,
            rng: XorShift32::new(s),
            seed: s,
        }
    }

    #[inline]
    pub fn set_waveform(&mut self, waveform: Waveform) {
        self.waveform = waveform;
    }

    #[inline]
    pub fn waveform(&self) -> Waveform {
        self.waveform
    }

    #[inline]
    pub fn set_phase(&mut self, phase: f32) {
        self.phase = if phase.is_finite() {
            phase.rem_euclid(1.0)
        } else {
            0.0
        };
    }

    #[inline]
    pub fn phase(&self) -> f32 {
        self.phase
    }

    #[inline]
    pub fn set_pulse_width(&mut self, pulse_width: f32) {
        self.pulse_width = if pulse_width.is_finite() {
            pulse_width.clamp(0.05, 0.95)
        } else {
            0.5
        };
    }

    #[inline]
    pub fn set_anti_aliased(&mut self, enabled: bool) {
        self.anti_aliased = enabled;
    }

    #[inline]
    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.analog_lp = 0.0;
        self.rng = XorShift32::new(self.seed);
    }

    #[inline]
    pub fn reset_phase(&mut self, phase: f32) {
        self.set_phase(phase);
        self.analog_lp = 0.0;
    }

    #[inline]
    pub fn next_sample(&mut self, freq_hz: f32, sample_rate: f32) -> f32 {
        self.next_sample_pm(freq_hz, 0.0, sample_rate)
    }

    /// Evaluates the next sample with an instantaneous phase modulation offset (in cycles `[0..1)`).
    #[inline]
    pub fn next_sample_pm(&mut self, freq_hz: f32, phase_offset_cycles: f32, sample_rate: f32) -> f32 {
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };
        let freq = if freq_hz.is_finite() {
            freq_hz.clamp(0.0, 0.48 * sr)
        } else {
            0.0
        };
        let dt = (freq / sr).clamp(0.0, 0.48);
        let offset = if phase_offset_cycles.is_finite() {
            phase_offset_cycles
        } else {
            0.0
        };
        // `self.phase` is always kept in [0, 1), so the (slow) float modulo is only needed
        // when a phase-modulation offset is applied.
        let p = if offset == 0.0 {
            self.phase
        } else {
            wrap01(self.phase + offset)
        };

        let out = match self.waveform {
            Waveform::Sine => sin_cycle(p),
            Waveform::Triangle => {
                let naive = 1.0 - 4.0 * (p - 0.5).abs();
                if self.anti_aliased {
                    let corr = 8.0 * poly_blamp(p, dt)
                        - 8.0 * poly_blamp(wrap_unit(p - 0.5), dt);
                    (naive + corr).clamp(-1.0, 1.0)
                } else {
                    naive
                }
            }
            Waveform::Saw => {
                let mut s = 2.0 * p - 1.0;
                if self.anti_aliased {
                    s -= poly_blep(p, dt);
                }
                s.clamp(-1.0, 1.0)
            }
            Waveform::Square => {
                let pw = self.pulse_width;
                let mut s = if p < pw { 1.0 } else { -1.0 };
                if self.anti_aliased {
                    s += poly_blep(p, dt);
                    s -= poly_blep(wrap_unit(p - pw), dt);
                }
                s.clamp(-1.0, 1.0)
            }
            Waveform::AnalogSaw => {
                // Warm rounded sawtooth combining PolyBLEP saw, gentle capacitor rolloff, and fundamental warmth.
                let mut saw = 2.0 * p - 1.0;
                if self.anti_aliased {
                    saw -= poly_blep(p, dt);
                }
                let coeff = (TAU * (freq * 6.0).clamp(400.0, 0.42 * sr) / sr).clamp(0.05, 0.9);
                self.analog_lp += coeff * (saw - self.analog_lp);
                let warm = self.analog_lp * 0.88 + sin_cycle(p) * 0.18;
                (fast_tanh(warm * 1.25) * ANALOG_SAW_NORM).clamp(-1.0, 1.0)
            }
            Waveform::Noise => self.rng.next_bipolar().clamp(-1.0, 1.0),
        };

        // dt <= 0.48, so a single conditional subtraction wraps the phase.
        let mut next = self.phase + dt;
        if next >= 1.0 {
            next -= 1.0;
        }
        self.phase = if next.is_finite() { next } else { 0.0 };
        sanitize_sample(out)
    }
}

impl Oscillator {
    /// Fills `out` with the next `out.len()` samples at a constant frequency: the same values
    /// as calling [`Self::next_sample`] once per sample, but with the waveform dispatch and
    /// the per-note constants hoisted out of the loop and the math arranged in simple passes
    /// the compiler can vectorize. This is the path the polyphonic synth voices use.
    pub fn render_block(&mut self, freq_hz: f32, sample_rate: f32, out: &mut [f32]) {
        let sr = if sample_rate.is_finite() {
            sample_rate.max(1.0)
        } else {
            48_000.0
        };
        let freq = if freq_hz.is_finite() {
            freq_hz.clamp(0.0, 0.48 * sr)
        } else {
            0.0
        };
        let dt = (freq / sr).clamp(0.0, 0.48);

        match self.waveform {
            Waveform::Sine | Waveform::Saw | Waveform::AnalogSaw => {}
            Waveform::Triangle | Waveform::Square | Waveform::Noise => {
                for o in out.iter_mut() {
                    *o = self.next_sample_pm(freq_hz, 0.0, sample_rate);
                }
                return;
            }
        }

        // Pass 1: the phase ramp (the only serial dependency shared by these shapes).
        let mut phase = self.phase;
        for o in out.iter_mut() {
            *o = phase;
            let mut next = phase + dt;
            if next >= 1.0 {
                next -= 1.0;
            }
            phase = if next.is_finite() { next } else { 0.0 };
        }
        self.phase = phase;

        let anti_aliased = self.anti_aliased;
        match self.waveform {
            Waveform::Sine => {
                for o in out.iter_mut() {
                    *o = sanitize_sample(sin_cycle(*o));
                }
            }
            Waveform::Saw => {
                for o in out.iter_mut() {
                    let p = *o;
                    let mut s = 2.0 * p - 1.0;
                    if anti_aliased {
                        s -= poly_blep(p, dt);
                    }
                    *o = sanitize_sample(s.clamp(-1.0, 1.0));
                }
            }
            _ => {
                // AnalogSaw: band-limited saw -> one-pole rolloff -> soft clip.
                const CHUNK: usize = 64;
                let coeff = (TAU * (freq * 6.0).clamp(400.0, 0.42 * sr) / sr).clamp(0.05, 0.9);
                let mut lp = self.analog_lp;
                let mut tmp = [0.0_f32; CHUNK];
                for block in out.chunks_mut(CHUNK) {
                    let tmp = &mut tmp[..block.len()];
                    for (t, &p) in tmp.iter_mut().zip(block.iter()) {
                        let mut saw = 2.0 * p - 1.0;
                        if anti_aliased {
                            saw -= poly_blep(p, dt);
                        }
                        *t = saw;
                    }
                    for t in tmp.iter_mut() {
                        lp += coeff * (*t - lp);
                        *t = lp;
                    }
                    for (o, &l) in block.iter_mut().zip(tmp.iter()) {
                        let warm = l * 0.88 + sin_cycle(*o) * 0.18;
                        *o = sanitize_sample(
                            (fast_tanh(warm * 1.25) * ANALOG_SAW_NORM).clamp(-1.0, 1.0),
                        );
                    }
                }
                self.analog_lp = lp;
            }
        }
    }
}

/// `1 / tanh(1.25)`: normalizes the analog-saw soft clipper back to full scale.
const ANALOG_SAW_NORM: f32 = 1.178_839_3;

/// Wraps a value known to lie in `(-1, 1)` into `[0, 1)` without a float modulo.
#[inline]
fn wrap_unit(x: f32) -> f32 {
    if x < 0.0 {
        x + 1.0
    } else {
        x
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn db_linear_conversions_roundtrip() {
        assert!((db_to_linear(0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_linear(-6.0) - 0.5011872).abs() < 1e-4);
        assert_eq!(db_to_linear(-130.0), 0.0);
        assert!((linear_to_db(1.0) - 0.0).abs() < 1e-6);
        assert!((linear_to_db(db_to_linear(-18.5)) - (-18.5)).abs() < 1e-4);
    }

    #[test]
    fn all_waveforms_bounded_and_finite() {
        let waveforms = [
            Waveform::Sine,
            Waveform::Triangle,
            Waveform::Saw,
            Waveform::Square,
            Waveform::AnalogSaw,
            Waveform::Noise,
        ];
        for wf in waveforms {
            let mut osc = Oscillator::new(wf);
            for i in 0..4096 {
                let freq = 55.0 + (i as f32) * 2.5;
                let s = osc.next_sample(freq, 48_000.0);
                assert!(s.is_finite(), "non-finite sample for {wf:?}");
                assert!((-1.0..=1.0).contains(&s), "out of bounds {s} for {wf:?}");
            }
        }
    }

    #[test]
    fn render_block_matches_per_sample_rendering() {
        for wf in [
            Waveform::Sine,
            Waveform::Triangle,
            Waveform::Saw,
            Waveform::Square,
            Waveform::AnalogSaw,
            Waveform::Noise,
        ] {
            for freq in [27.5_f32, 440.0, 3_520.0, 19_000.0] {
                let mut a = Oscillator::with_seed(wf, 7);
                let mut b = Oscillator::with_seed(wf, 7);
                a.reset_phase(0.37);
                b.reset_phase(0.37);
                let expected: Vec<f32> = (0..301).map(|_| a.next_sample(freq, 48_000.0)).collect();
                let mut got = vec![0.0_f32; 301];
                // Uneven block sizes, as the engine produces around note events.
                let (first, rest) = got.split_at_mut(77);
                b.render_block(freq, 48_000.0, first);
                let (second, third) = rest.split_at_mut(1);
                b.render_block(freq, 48_000.0, second);
                b.render_block(freq, 48_000.0, third);
                assert_eq!(expected, got, "{wf:?} at {freq} Hz");
            }
        }
    }

    #[test]
    fn noise_is_deterministic_on_reset() {
        let mut osc = Oscillator::with_seed(Waveform::Noise, 42);
        let a: Vec<f32> = (0..16).map(|_| osc.next_sample(440.0, 48_000.0)).collect();
        osc.reset();
        let b: Vec<f32> = (0..16).map(|_| osc.next_sample(440.0, 48_000.0)).collect();
        assert_eq!(a, b);
    }
}
