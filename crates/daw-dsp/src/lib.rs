//! Pure-Rust DSP instruments and audio effects (zero-allocation audio-thread ready).

pub mod delay;
pub mod drums;
pub mod dynamics;
pub mod env;
pub mod eq;
pub mod fastmath;
pub mod filter;
pub mod osc;
pub mod reverb;
pub mod sampler;
pub mod saturator;
pub mod synth;
pub mod utility;

pub use delay::{StereoDelay, StereoDelayParams, MAX_DELAY_SAMPLES};
pub use drums::{DrumKind, DrumPad, DrumPadParams, DrumSynthKit, DRUM_PADS};
pub use dynamics::{CompressorLimiter, Limiter};
pub use env::{DahdsrEnvelope, DahdsrParams, EnvelopeStage};
pub use eq::{EqBand, EqBandKind, ParametricEq, EQ_BANDS};
pub use filter::{FilterMode, StateVariableFilter, StereoStateVariableFilter};
pub use osc::{
    db_to_linear, equal_power_pan, linear_to_db, midi_to_hz, midi_to_hz_f32, poly_blamp,
    poly_blep, sanitize_sample, stereo_balance_pan, Oscillator, Waveform, XorShift32,
};
pub use reverb::{AlgorithmicReverb, AlgorithmicReverbParams};
pub use sampler::{ResamplingMode, SamplerParams, SamplerSynth, SAMPLER_VOICES};
pub use saturator::{SaturationMode, SoftSaturator};
pub use synth::{
    FmSynth, FmSynthParams, OscSlotParams, ThreeXOscParams, ThreeXOscSynth, SYNTH_VOICES,
};
pub use utility::{UtilityFx, UtilityParams, UTILITY_MAX_DELAY_MS};

/// Stereo in-place audio processor contract for mixer insert effects.
pub trait AudioEffect: Send {
    fn reset(&mut self);
    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32);
}

/// Polyphonic instrument generator contract for channel generators.
pub trait SynthInstrument: Send {
    fn note_on(&mut self, pitch: u8, velocity: f32, pan: f32);
    fn note_off(&mut self, pitch: u8);
    fn all_notes_off(&mut self);
    fn reset(&mut self);
    fn active_voices(&self) -> usize;
    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn midi_a4_is_440_hz() {
        assert!((midi_to_hz(69) - 440.0).abs() < 1e-4);
    }

    #[test]
    fn oscillator_stays_bounded() {
        let mut osc = Oscillator::new(Waveform::Saw);
        for _ in 0..1024 {
            let s = osc.next_sample(220.0, 48_000.0);
            assert!((-1.0..=1.0).contains(&s));
        }
    }

    #[test]
    fn all_effects_sanitize_nan_inf_inputs_and_stay_bounded() {
        let hostile_l = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e-38, 0.75, -0.75];
        let hostile_r = [f32::NEG_INFINITY, f32::NAN, 0.5, -0.5, f32::INFINITY, 1e-39];

        let mut eq = ParametricEq::default();
        let mut comp = CompressorLimiter::default();
        let mut delay = StereoDelay::new();
        let mut reverb = AlgorithmicReverb::new();
        let mut sat = SoftSaturator::default();

        let effects: [&mut dyn AudioEffect; 5] =
            [&mut eq, &mut comp, &mut delay, &mut reverb, &mut sat];

        for fx in effects {
            let mut l = vec![0.0_f32; 512];
            let mut r = vec![0.0_f32; 512];
            l[..hostile_l.len()].copy_from_slice(&hostile_l);
            r[..hostile_r.len()].copy_from_slice(&hostile_r);

            fx.process_stereo(&mut l, &mut r, 48_000.0);
            for (&sl, &sr) in l.iter().zip(r.iter()) {
                assert!(sl.is_finite(), "non-finite L output");
                assert!(sr.is_finite(), "non-finite R output");
                assert!(sl.abs() <= 2.0 && sr.abs() <= 2.0, "unbounded sample: {sl}, {sr}");
            }
        }
    }

    #[test]
    fn polyphonic_instruments_handle_voice_stealing_without_panics_or_nans() {
        let mut three_x = ThreeXOscSynth::default();
        let mut fm = FmSynth::default();
        let mut drums = DrumSynthKit::new();
        let mut sampler = SamplerSynth::default();
        let smp: Arc<[[f32; 2]]> = Arc::from(vec![[0.25, -0.25]; 512]);
        sampler.set_sample(48_000.0, smp);

        // Trigger 24 notes (> 16 voices) to exercise voice stealing across all synths.
        for n in 48..72 {
            three_x.note_on(n, 0.8, 0.0);
            fm.note_on(n, 0.8, 0.0);
            sampler.note_on(n, 0.8, 0.0);
            drums.note_on(36 + (n % 16), 0.8, 0.0);
        }

        assert!(three_x.active_voices() <= SYNTH_VOICES);
        assert!(fm.active_voices() <= SYNTH_VOICES);
        assert!(sampler.active_voices() <= SAMPLER_VOICES);

        let mut l = [0.0_f32; 1024];
        let mut r = [0.0_f32; 1024];
        let instruments: [&mut dyn SynthInstrument; 4] =
            [&mut three_x, &mut fm, &mut drums, &mut sampler];
        for inst in instruments {
            inst.process_stereo(&mut l, &mut r, 48_000.0);
            assert!(l.iter().chain(r.iter()).all(|s| s.is_finite() && s.abs() < 8.0));
        }
    }
}
