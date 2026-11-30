//! WAV audio file import/export built on `hound`.

use std::io::Read;
use std::path::Path;

/// Configuration for writing PCM WAV files via [`write_interleaved_wav`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavExportConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

impl Default for WavExportConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            bits_per_sample: 24,
        }
    }
}

/// Normalized stereo floating-point audio buffer decoded from a WAV file.
#[derive(Debug, Clone, PartialEq)]
pub struct WavBuffer {
    pub sample_rate: u32,
    pub samples: Vec<[f32; 2]>,
}

/// Writes normalized `f32` interleaved audio samples (`[-1.0, 1.0]`) to a PCM WAV file.
pub fn write_interleaved_wav(
    path: &Path,
    samples: &[f32],
    config: WavExportConfig,
) -> Result<(), hound::Error> {
    if config.channels == 0 || config.bits_per_sample == 0 || config.bits_per_sample > 32 {
        return Err(hound::Error::Unsupported);
    }

    let spec = hound::WavSpec {
        channels: config.channels,
        sample_rate: config.sample_rate.max(1),
        bits_per_sample: config.bits_per_sample,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    let scale = ((1_i64 << (config.bits_per_sample - 1)) - 1) as f64;

    for &sample in samples {
        let clamped = if sample.is_finite() {
            f64::from(sample.clamp(-1.0, 1.0))
        } else {
            0.0
        };
        let quantized = (clamped * scale)
            .round()
            .clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        writer.write_sample(quantized)?;
    }

    writer.finalize()
}

/// Reads a WAV file from disk (16/24/32-bit int or 32-bit float, mono/stereo/multi-channel)
/// and returns normalized stereo frames (`[-1.0, 1.0]` nominal) with its sample rate.
pub fn read_wav_stereo(path: &Path) -> Result<WavBuffer, hound::Error> {
    let file = std::fs::File::open(path)?;
    read_wav_stereo_from_reader(std::io::BufReader::new(file))
}

/// Reads a WAV stream from any `std::io::Read` source into a normalized stereo [`WavBuffer`].
pub fn read_wav_stereo_from_reader<R: Read>(reader: R) -> Result<WavBuffer, hound::Error> {
    let mut wav = hound::WavReader::new(reader)?;
    let spec = wav.spec();
    let channels = usize::from(spec.channels);
    if channels == 0 || spec.bits_per_sample == 0 {
        return Err(hound::Error::Unsupported);
    }

    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => wav
            .samples::<f32>()
            .map(|r| r.map(|s| if s.is_finite() { s } else { 0.0 }))
            .collect::<Result<Vec<f32>, _>>()?,
        hound::SampleFormat::Int => {
            let shift = spec.bits_per_sample.saturating_sub(1).min(31);
            let scale = (1_i64 << shift) as f64;
            wav.samples::<i32>()
                .map(|r| r.map(|s| (f64::from(s) / scale) as f32))
                .collect::<Result<Vec<f32>, _>>()?
        }
    };

    let mut stereo = Vec::with_capacity(interleaved.len() / channels);
    if channels == 1 {
        for &s in &interleaved {
            stereo.push([s, s]);
        }
    } else {
        for frame in interleaved.chunks_exact(channels) {
            stereo.push([frame[0], frame[1]]);
        }
    }

    Ok(WavBuffer {
        sample_rate: spec.sample_rate,
        samples: stereo,
    })
}
