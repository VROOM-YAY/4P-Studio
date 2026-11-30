//! Offline project renderer and WAV exporter reusing the real-time engine DSP and sequencer core.

use crate::engine::{AudioEngineCore, RtCommand};
use crate::snapshot::{
    AudioProjectSnapshot, MAX_BUSES, MAX_CHANNELS, MAX_DRUM_PADS, MAX_FX_SLOTS,
};
use daw_core::{
    write_interleaved_wav, FxConfig, InstrumentConfig, Project, TransportMode, WavExportConfig,
};
use daw_dsp::{Oscillator, Waveform};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

const OFFLINE_BLOCK_FRAMES: usize = 512;

#[inline]
fn sanitize_output_sample(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Renders an entire `Project` offline (Pattern or Song mode) into stereo `[L, R]` sample frames.
#[allow(clippy::type_complexity)]
pub fn render_project_to_buffers(
    project: &Project,
    sample_rate: u32,
    loaded_samples: &HashMap<String, (u32, Arc<[[f32; 2]]>)>,
) -> Vec<[f32; 2]> {
    let sr = sample_rate.max(8_000);
    let mut clip_path_ids = HashMap::new();
    let snap = AudioProjectSnapshot::from_project(project, &mut clip_path_ids);

    let mut delay_count = 0usize;
    let mut reverb_count = 0usize;
    for bus in project.mixer_buses.iter().take(MAX_BUSES) {
        for slot in bus.fx_chain.iter().take(MAX_FX_SLOTS) {
            match &slot.effect {
                FxConfig::StereoDelay(_) => delay_count += 1,
                FxConfig::AlgorithmicReverb { .. } => reverb_count += 1,
                _ => {}
            }
        }
    }

    let mut core = AudioEngineCore::new(
        sr,
        snap,
        delay_count.max(1),
        reverb_count.max(1),
        None,
        None,
        None,
    );

    // Load audio clip buffers mapped during snapshot compilation.
    for (path, &clip_id) in &clip_path_ids {
        if let Some((clip_sr, samples)) = loaded_samples.get(path) {
            core.handle_command(RtCommand::SetAudioClip {
                clip_id,
                sample_rate: *clip_sr,
                samples: Arc::clone(samples),
            });
        }
    }

    // Load sampler and drum-kit pad sample buffers referenced by project channels.
    for ch in project.channels.iter().take(MAX_CHANNELS) {
        match &ch.instrument {
            InstrumentConfig::Sampler(cfg) => {
                if let Some(ref path) = cfg.sample_path {
                    if let Some((s_sr, samples)) = loaded_samples.get(path) {
                        core.handle_command(RtCommand::SetSamplerAudio {
                            channel_id: ch.id,
                            sample_rate: *s_sr,
                            samples: Arc::clone(samples),
                        });
                    }
                }
            }
            InstrumentConfig::DrumKit(kit) => {
                for (pad_idx, pad) in kit.pads.iter().enumerate().take(MAX_DRUM_PADS) {
                    if let Some(ref path) = pad.sample_path {
                        if let Some((p_sr, samples)) = loaded_samples.get(path) {
                            core.handle_command(RtCommand::SetDrumPadAudio {
                                channel_id: ch.id,
                                pad_idx,
                                sample_rate: *p_sr,
                                samples: Arc::clone(samples),
                            });
                        }
                    }
                }
            }
            InstrumentConfig::ThreeXOsc(_) | InstrumentConfig::FmSynth(_) => {}
        }
    }

    let pass_ticks = match project.transport_mode {
        TransportMode::Pattern => project
            .patterns
            .first()
            .map(|p| p.length_ticks(project.ppq))
            .unwrap_or_else(|| u32::from(project.ppq.max(1)) * 4)
            .max(1),
        TransportMode::Song => project.song_length_ticks().max(1),
    };

    core.clock.single_pass = true;
    core.clock.loop_enabled = false;
    core.clock.seek_ticks(0.0);
    core.handle_command(RtCommand::Play);

    let tps = core.clock.ticks_per_sample().max(1e-9);
    let est_main_frames = ((f64::from(pass_ticks) / tps).ceil() as usize).max(1);
    let max_tail_frames = (sr as usize * 3) / 2;
    let quiet_needed = (sr as usize / 20).max(OFFLINE_BLOCK_FRAMES);

    let mut out = Vec::with_capacity(est_main_frames + (sr as usize / 4));
    let mut tmp_l = vec![0.0_f32; OFFLINE_BLOCK_FRAMES];
    let mut tmp_r = vec![0.0_f32; OFFLINE_BLOCK_FRAMES];

    // Main playback pass (stops cleanly at exact pattern/song end without looping back to tick 0).
    let safety_cap_frames = est_main_frames.saturating_add(sr as usize);
    while core.clock.playing && out.len() < safety_cap_frames {
        core.process_block(&mut tmp_l, &mut tmp_r);
        for i in 0..OFFLINE_BLOCK_FRAMES {
            out.push([
                sanitize_output_sample(tmp_l[i]),
                sanitize_output_sample(tmp_r[i]),
            ]);
        }
    }

    // Ensure transport and lingering notes enter clean release if main cap terminated early.
    core.handle_command(RtCommand::Pause);

    // Render bounded release/reverb/delay tail up to 1.5s, stopping early after 50ms of quiet idle.
    let mut tail_frames = 0usize;
    let mut quiet_frames = 0usize;
    while tail_frames < max_tail_frames {
        let chunk = (max_tail_frames - tail_frames).min(OFFLINE_BLOCK_FRAMES);
        core.process_block(&mut tmp_l[..chunk], &mut tmp_r[..chunk]);
        let mut peak = 0.0_f32;
        for i in 0..chunk {
            let l = sanitize_output_sample(tmp_l[i]);
            let r = sanitize_output_sample(tmp_r[i]);
            peak = peak.max(l.abs()).max(r.abs());
            out.push([l, r]);
        }
        tail_frames += chunk;
        if core.total_active_voices() == 0 && peak < 1e-4 {
            quiet_frames += chunk;
            if quiet_frames >= quiet_needed {
                break;
            }
        } else {
            quiet_frames = 0;
        }
    }

    out
}

/// Renders an entire `Project` offline and writes an interleaved WAV file according to `config`.
#[allow(clippy::type_complexity)]
pub fn render_project_to_wav(
    project: &Project,
    output_path: &Path,
    config: WavExportConfig,
    loaded_samples: &HashMap<String, (u32, Arc<[[f32; 2]]>)>,
) -> Result<(), String> {
    let target_sr = config.sample_rate.max(8_000);
    let export_cfg = WavExportConfig {
        sample_rate: target_sr,
        ..config
    };
    let frames = render_project_to_buffers(project, target_sr, loaded_samples);
    let channels = usize::from(export_cfg.channels.max(1));
    let mut interleaved = Vec::with_capacity(frames.len() * channels);
    for [l, r] in frames {
        if channels == 1 {
            interleaved.push(sanitize_output_sample(0.5 * (l + r)));
        } else {
            interleaved.push(sanitize_output_sample(l));
            interleaved.push(sanitize_output_sample(r));
            if channels > 2 {
                interleaved.extend(std::iter::repeat_n(0.0, channels - 2));
            }
        }
    }
    write_interleaved_wav(output_path, &interleaved, export_cfg).map_err(|e| e.to_string())
}

/// Renders a short offline WAV preview for smoke testing export pipelines.
pub fn render_offline_preview_wav(
    project: &Project,
    output_path: &Path,
    seconds: f32,
    config: WavExportConfig,
) -> Result<(), hound::Error> {
    let sr = config.sample_rate.max(8_000);
    let channels = usize::from(config.channels.max(1));
    let target_frames = (sr as f32 * seconds.max(0.05)).round().max(1.0) as usize;
    let export_cfg = WavExportConfig {
        sample_rate: sr,
        channels: channels as u16,
        ..config
    };

    let empty_samples = HashMap::new();
    let rendered = render_project_to_buffers(project, sr, &empty_samples);
    let peak = rendered
        .iter()
        .fold(0.0_f32, |m, [l, r]| m.max(l.abs()).max(r.abs()));

    let mut interleaved = Vec::with_capacity(target_frames * channels);
    if peak >= 1e-6 {
        for i in 0..target_frames {
            let [l, r] = rendered.get(i).copied().unwrap_or([0.0, 0.0]);
            if channels == 1 {
                interleaved.push(sanitize_output_sample(0.5 * (l + r)));
            } else {
                interleaved.push(sanitize_output_sample(l));
                interleaved.push(sanitize_output_sample(r));
                if channels > 2 {
                    interleaved.extend(std::iter::repeat_n(0.0, channels - 2));
                }
            }
        }
    } else {
        let mut osc = Oscillator::new(Waveform::Sine);
        for i in 0..target_frames {
            let env = 1.0 - (i as f32 / target_frames.max(1) as f32);
            let s = osc.next_sample(440.0, sr as f32) * 0.25 * env;
            for _ in 0..channels {
                interleaved.push(s);
            }
        }
    }
    write_interleaved_wav(output_path, &interleaved, export_cfg)
}
