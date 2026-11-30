//! UI-thread project snapshot compiler so the real-time audio callback performs zero allocations or string/map lookups.

use daw_core::{
    AutomationPoint, AutomationTarget, ClipKind, DahdsrConfig, DrumVoiceKind, EqBandConfig,
    EqBandType, FilterType, FmSynthConfig, FxConfig, InstrumentConfig, Note, ParametricEqConfig,
    Project, SamplerConfig, Step, ThreeXOscConfig, TransportMode, Waveform, MAX_CLIP_GAIN,
};
use daw_dsp::{
    DahdsrParams, DrumKind, EqBand, EqBandKind, FilterMode, FmSynthParams, OscSlotParams,
    ResamplingMode, SamplerParams, ThreeXOscParams, UtilityParams, Waveform as DspWaveform,
};
use std::collections::HashMap;

pub const MAX_CHANNELS: usize = 32;
pub const MAX_BUSES: usize = 17;
pub const MAX_FX_SLOTS: usize = 8;
pub const MAX_DRUM_PADS: usize = 16;
pub const MAX_BUS_SENDS: usize = 16;
pub const MAX_AUDIO_CLIPS: usize = 64;

#[derive(Debug, Clone, Copy)]
pub(crate) struct DrumPadSnapshot {
    pub kind: DrumKind,
    pub level: f32,
    pub pan: f32,
    pub tune_semitones: f32,
    pub decay_scale: f32,
    pub mute: bool,
    pub choke_group: Option<u8>,
    pub midi_note: u8,
}

impl Default for DrumPadSnapshot {
    fn default() -> Self {
        Self {
            kind: DrumKind::Kick,
            level: 0.85,
            pan: 0.0,
            tune_semitones: 0.0,
            decay_scale: 1.0,
            mute: false,
            choke_group: None,
            midi_note: 36,
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum InstrumentSnapshot {
    ThreeXOsc(ThreeXOscParams),
    FmSynth(FmSynthParams),
    DrumKit {
        pads: [DrumPadSnapshot; MAX_DRUM_PADS],
        pad_count: usize,
    },
    Sampler(SamplerParams),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ChannelSnapshot {
    pub id: u32,
    pub mixer_bus: usize,
    pub volume: f32,
    pub pan: f32,
    pub muted: bool,
    pub solo: bool,
    pub instrument: InstrumentSnapshot,
}

#[derive(Debug, Clone)]
pub(crate) struct PatternChannelSnapshot {
    pub channel_slot: usize,
    pub is_drum_kit: bool,
    pub steps: Vec<Step>,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone)]
pub(crate) struct PatternSnapshot {
    pub id: u32,
    pub step_count: usize,
    pub length_ticks: u32,
    pub channel_rows: Vec<PatternChannelSnapshot>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TrackSnapshot {
    pub mixer_bus: usize,
    pub muted: bool,
    pub solo: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutomationTargetSnap {
    MasterVolume,
    ChannelVolume { channel_slot: usize },
    ChannelPan { channel_slot: usize },
    ChannelCutoff { channel_slot: usize },
    ChannelResonance { channel_slot: usize },
    MixerVolume { bus_index: usize },
    MixerPan { bus_index: usize },
    FxMix { bus_index: usize, slot_id: u32 },
    Unsupported,
}

#[derive(Debug, Clone)]
pub(crate) enum ClipKindSnapshot {
    Pattern {
        pattern_idx: Option<usize>,
    },
    Audio {
        clip_id: Option<usize>,
        offset_samples: u64,
        gain: f32,
        fade_in_ticks: u32,
        fade_out_ticks: u32,
        reversed: bool,
        inverted: bool,
    },
    Automation {
        target: AutomationTargetSnap,
        points: Vec<AutomationPoint>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct ClipSnapshot {
    pub track_index: usize,
    pub start_tick: u32,
    pub length_ticks: u32,
    pub kind: ClipKindSnapshot,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FxKindTag {
    ParametricEq,
    CompressorLimiter,
    StereoDelay,
    AlgorithmicReverb,
    SoftSaturator,
    Utility,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BusSendSnap {
    pub target_bus: usize,
    pub amount: f32,
    pub pre_fader: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CompLimSnap {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub ceiling_db: f32,
    pub makeup_db: f32,
    pub soft_clip: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct StereoDelaySnap {
    pub time_ms: f32,
    pub tempo_sync_16ths: Option<u8>,
    pub ping_pong: bool,
    pub feedback: f32,
    pub lp_cutoff_hz: f32,
    pub saturation: f32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SoftSatSnap {
    pub drive: f32,
    pub tone: f32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum FxConfigSnap {
    ParametricEq([EqBand; 5]),
    CompressorLimiter(CompLimSnap),
    StereoDelay(StereoDelaySnap),
    AlgorithmicReverb {
        room_size: f32,
        decay: f32,
        damping: f32,
        pre_delay_ms: f32,
        width: f32,
    },
    SoftSaturator(SoftSatSnap),
    /// LMMS-style Bitcrusher / Flanger / Stereo Enhancer / Bass Booster.
    Utility(UtilityParams),
}

impl FxConfigSnap {
    pub(crate) fn kind_tag(&self) -> FxKindTag {
        match self {
            FxConfigSnap::ParametricEq(_) => FxKindTag::ParametricEq,
            FxConfigSnap::CompressorLimiter(_) => FxKindTag::CompressorLimiter,
            FxConfigSnap::StereoDelay(_) => FxKindTag::StereoDelay,
            FxConfigSnap::AlgorithmicReverb { .. } => FxKindTag::AlgorithmicReverb,
            FxConfigSnap::SoftSaturator(_) => FxKindTag::SoftSaturator,
            FxConfigSnap::Utility(_) => FxKindTag::Utility,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FxSlotSnapshot {
    pub id: u32,
    pub enabled: bool,
    pub mix: f32,
    pub effect: FxConfigSnap,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MixerBusSnapshot {
    pub volume: f32,
    pub pan: f32,
    pub stereo_separation: f32,
    pub muted: bool,
    pub solo: bool,
    pub sends: [BusSendSnap; MAX_BUS_SENDS],
    pub send_count: usize,
    pub fx_chain: [Option<FxSlotSnapshot>; MAX_FX_SLOTS],
}

impl Default for MixerBusSnapshot {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pan: 0.0,
            stereo_separation: 0.0,
            muted: false,
            solo: false,
            sends: [BusSendSnap {
                target_bus: 0,
                amount: 0.0,
                pre_fader: false,
            }; MAX_BUS_SENDS],
            send_count: 0,
            fx_chain: [None; MAX_FX_SLOTS],
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AudioProjectSnapshot {
    pub bpm: f32,
    pub ppq: u16,
    pub swing: f32,
    pub transport_mode: TransportMode,
    pub song_length_ticks: u32,
    pub channels: Vec<ChannelSnapshot>,
    pub patterns: Vec<PatternSnapshot>,
    pub tracks: Vec<TrackSnapshot>,
    pub clips: Vec<ClipSnapshot>,
    pub mixer_buses: [MixerBusSnapshot; MAX_BUSES],
}

impl AudioProjectSnapshot {
    /// Compiles a UI `Project` into an allocation-free RT snapshot on the calling (UI/offline) thread.
    pub(crate) fn from_project(
        project: &Project,
        clip_path_ids: &mut HashMap<String, usize>,
    ) -> Box<Self> {
        let ppq = project.ppq.max(1);
        let bpm = if project.bpm.is_finite() {
            project.bpm.clamp(20.0, 400.0)
        } else {
            120.0
        };
        let swing = if project.swing.is_finite() {
            project.swing.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let mut channel_id_to_slot = HashMap::with_capacity(project.channels.len().min(MAX_CHANNELS));
        let mut channels = Vec::with_capacity(project.channels.len().min(MAX_CHANNELS));
        for ch in project.channels.iter().take(MAX_CHANNELS) {
            let slot_idx = channels.len();
            channel_id_to_slot.insert(ch.id, slot_idx);
            channels.push(ChannelSnapshot {
                id: ch.id,
                mixer_bus: ch.mixer_bus.min(MAX_BUSES - 1),
                volume: sanitize_finite(ch.volume, 0.78125).clamp(0.0, 1.5),
                pan: sanitize_finite(ch.pan, 0.0).clamp(-1.0, 1.0),
                muted: ch.muted,
                solo: ch.solo,
                instrument: convert_instrument(&ch.instrument),
            });
        }

        let mut pattern_id_to_idx = HashMap::with_capacity(project.patterns.len());
        let mut patterns = Vec::with_capacity(project.patterns.len());
        for (p_idx, pat) in project.patterns.iter().enumerate() {
            pattern_id_to_idx.insert(pat.id, p_idx);
            let mut channel_rows = Vec::with_capacity(channels.len());
            for (slot_idx, ch_snap) in channels.iter().enumerate() {
                let steps = pat
                    .steps_for_channel(ch_snap.id)
                    .map(|s| s.to_vec())
                    .unwrap_or_default();
                let mut notes = pat
                    .notes_for_channel(ch_snap.id)
                    .map(|n| n.to_vec())
                    .unwrap_or_default();
                notes.sort_unstable_by_key(|n| (n.start_tick, n.pitch));
                if !steps.is_empty() || !notes.is_empty() {
                    channel_rows.push(PatternChannelSnapshot {
                        channel_slot: slot_idx,
                        is_drum_kit: matches!(ch_snap.instrument, InstrumentSnapshot::DrumKit { .. }),
                        steps,
                        notes,
                    });
                }
            }
            patterns.push(PatternSnapshot {
                id: pat.id,
                step_count: pat.step_count.max(1),
                length_ticks: pat.length_ticks(ppq).max(1),
                channel_rows,
            });
        }

        let tracks = project
            .tracks
            .iter()
            .map(|t| TrackSnapshot {
                mixer_bus: t.mixer_bus.min(MAX_BUSES - 1),
                muted: t.muted,
                solo: t.solo,
            })
            .collect();

        let mut clips = Vec::with_capacity(project.clips.len());
        for clip in &project.clips {
            let kind = match &clip.kind {
                ClipKind::Pattern { pattern_id } => ClipKindSnapshot::Pattern {
                    pattern_idx: pattern_id_to_idx.get(pattern_id).copied(),
                },
                ClipKind::Audio {
                    sample_path,
                    offset_samples,
                    gain,
                    fade_in_ticks,
                    fade_out_ticks,
                    reversed,
                    inverted,
                } => {
                    let clip_id = resolve_or_assign_clip_id(clip_path_ids, sample_path);
                    ClipKindSnapshot::Audio {
                        clip_id,
                        offset_samples: *offset_samples,
                        gain: sanitize_finite(*gain, 1.0).clamp(0.0, MAX_CLIP_GAIN),
                        fade_in_ticks: (*fade_in_ticks).min(clip.length_ticks),
                        fade_out_ticks: (*fade_out_ticks).min(clip.length_ticks),
                        reversed: *reversed,
                        inverted: *inverted,
                    }
                }
                ClipKind::Automation { target, points } => {
                    let mut sorted_pts = points.clone();
                    sorted_pts.sort_unstable_by_key(|p| p.tick);
                    ClipKindSnapshot::Automation {
                        target: convert_automation_target(target, &channel_id_to_slot),
                        points: sorted_pts,
                    }
                }
            };
            clips.push(ClipSnapshot {
                track_index: clip.track_index,
                start_tick: clip.start_tick,
                length_ticks: clip.length_ticks,
                kind,
                muted: clip.muted,
            });
        }

        let mut mixer_buses = [MixerBusSnapshot::default(); MAX_BUSES];
        for (bus_idx, bus) in project.mixer_buses.iter().take(MAX_BUSES).enumerate() {
            let mut snap = MixerBusSnapshot {
                volume: sanitize_finite(bus.volume, 1.0).clamp(0.0, 1.25),
                pan: sanitize_finite(bus.pan, 0.0).clamp(-1.0, 1.0),
                stereo_separation: sanitize_finite(bus.stereo_separation, 0.0).clamp(-1.0, 1.0),
                muted: bus.muted,
                solo: bus.solo,
                ..MixerBusSnapshot::default()
            };
            for send in bus.sends.iter().take(MAX_BUS_SENDS) {
                snap.sends[snap.send_count] = BusSendSnap {
                    target_bus: send.target_bus.min(MAX_BUSES - 1),
                    amount: sanitize_finite(send.amount, 0.0).clamp(0.0, 1.5),
                    pre_fader: send.pre_fader,
                };
                snap.send_count += 1;
            }
            for (slot_idx, slot) in bus.fx_chain.iter().take(MAX_FX_SLOTS).enumerate() {
                snap.fx_chain[slot_idx] = Some(FxSlotSnapshot {
                    id: slot.id,
                    enabled: slot.enabled,
                    mix: sanitize_finite(slot.mix, 1.0).clamp(0.0, 1.0),
                    effect: convert_fx(&slot.effect),
                });
            }
            mixer_buses[bus_idx] = snap;
        }

        Box::new(Self {
            bpm,
            ppq,
            swing,
            transport_mode: project.transport_mode,
            song_length_ticks: project.song_length_ticks().max(1),
            channels,
            patterns,
            tracks,
            clips,
            mixer_buses,
        })
    }
}

pub(crate) fn resolve_or_assign_clip_id(
    clip_path_ids: &mut HashMap<String, usize>,
    path: &str,
) -> Option<usize> {
    if path.is_empty() {
        return None;
    }
    if let Some(&id) = clip_path_ids.get(path) {
        return Some(id);
    }
    let next_id = clip_path_ids.len();
    if next_id >= MAX_AUDIO_CLIPS {
        return None;
    }
    clip_path_ids.insert(path.to_string(), next_id);
    Some(next_id)
}

#[inline]
fn sanitize_finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn convert_waveform(wf: Waveform) -> DspWaveform {
    match wf {
        Waveform::Sine => DspWaveform::Sine,
        Waveform::Triangle => DspWaveform::Triangle,
        Waveform::Saw => DspWaveform::Saw,
        Waveform::Square => DspWaveform::Square,
        Waveform::AnalogSaw => DspWaveform::AnalogSaw,
        Waveform::Noise => DspWaveform::Noise,
    }
}

fn convert_filter_type(ft: FilterType) -> FilterMode {
    match ft {
        FilterType::LowPass => FilterMode::LowPass,
        FilterType::HighPass => FilterMode::HighPass,
        FilterType::BandPass => FilterMode::BandPass,
    }
}

fn convert_dahdsr(d: DahdsrConfig) -> DahdsrParams {
    DahdsrParams {
        delay_s: d.delay_s,
        attack_s: d.attack_s,
        hold_s: d.hold_s,
        decay_s: d.decay_s,
        sustain: d.sustain,
        release_s: d.release_s,
    }
    .sanitized()
}

fn convert_drum_kind(kind: DrumVoiceKind) -> DrumKind {
    match kind {
        DrumVoiceKind::Kick => DrumKind::Kick,
        DrumVoiceKind::Snare => DrumKind::Snare,
        DrumVoiceKind::Clap => DrumKind::Clap,
        DrumVoiceKind::ClosedHat => DrumKind::ClosedHat,
        DrumVoiceKind::OpenHat => DrumKind::OpenHat,
        DrumVoiceKind::Rim => DrumKind::Rim,
        DrumVoiceKind::LowTom => DrumKind::LowTom,
        DrumVoiceKind::MidTom => DrumKind::MidTom,
        DrumVoiceKind::HighTom => DrumKind::HighTom,
        DrumVoiceKind::Crash => DrumKind::Crash,
        DrumVoiceKind::Ride => DrumKind::Ride,
        DrumVoiceKind::Perc => DrumKind::Perc,
        DrumVoiceKind::Sub808 => DrumKind::Sub808,
    }
}

fn nominal_drum_decay(kind: DrumKind) -> f32 {
    match kind {
        DrumKind::Kick => 0.45,
        DrumKind::Rim => 0.18,
        DrumKind::Snare => 0.35,
        DrumKind::Clap => 0.38,
        DrumKind::Sub808 => 0.75,
        DrumKind::LowTom => 0.40,
        DrumKind::MidTom => 0.34,
        DrumKind::HighTom => 0.30,
        DrumKind::ClosedHat => 0.12,
        DrumKind::OpenHat => 0.55,
        DrumKind::Crash => 1.20,
        DrumKind::Ride => 0.95,
        DrumKind::Perc => 0.25,
    }
}

fn convert_instrument(inst: &InstrumentConfig) -> InstrumentSnapshot {
    match inst {
        InstrumentConfig::ThreeXOsc(ThreeXOscConfig {
            oscs,
            osc2_mix,
            osc3_mix,
            am_osc3,
            cutoff_hz,
            resonance,
            filter_type,
            dahdsr,
        }) => {
            let map_osc = |c: daw_core::OscConfig| OscSlotParams {
                waveform: convert_waveform(c.waveform),
                coarse_semitones: c.coarse_semitones,
                fine_cents: f32::from(c.fine_cents),
                phase: sanitize_finite(c.phase, 0.0).clamp(0.0, 1.0),
                stereo_detune: sanitize_finite(c.stereo_detune, 0.0).clamp(0.0, 1.0) * 50.0,
            };
            InstrumentSnapshot::ThreeXOsc(ThreeXOscParams {
                osc1: map_osc(oscs[0]),
                osc2: map_osc(oscs[1]),
                osc3: map_osc(oscs[2]),
                osc2_mix: sanitize_finite(*osc2_mix, 0.5).clamp(0.0, 1.0),
                osc3_mix: sanitize_finite(*osc3_mix, 0.35).clamp(0.0, 1.0),
                am_osc3: *am_osc3,
                filter_mode: convert_filter_type(*filter_type),
                filter_cutoff_hz: sanitize_finite(*cutoff_hz, 6_500.0).clamp(20.0, 20_000.0),
                filter_resonance: sanitize_finite(*resonance, 0.2).clamp(0.0, 0.98),
                envelope: convert_dahdsr(*dahdsr),
                gain: 0.35,
            })
        }
        InstrumentConfig::FmSynth(FmSynthConfig {
            carrier_ratio,
            mod_ratio,
            mod_index,
            feedback,
            mod_decay_s,
            cutoff_hz,
            resonance,
            dahdsr,
        }) => InstrumentSnapshot::FmSynth(FmSynthParams {
            carrier_ratio: sanitize_finite(*carrier_ratio, 1.0).clamp(0.125, 16.0),
            modulator_ratio: sanitize_finite(*mod_ratio, 2.0).clamp(0.125, 16.0),
            mod_index: sanitize_finite(*mod_index, 2.5).clamp(0.0, 24.0),
            feedback: sanitize_finite(*feedback, 0.12).clamp(0.0, 1.0),
            mod_envelope: DahdsrParams {
                delay_s: 0.0,
                attack_s: 0.002,
                hold_s: 0.0,
                decay_s: sanitize_finite(*mod_decay_s, 0.35).clamp(0.005, 10.0),
                sustain: 0.15,
                release_s: 0.15,
            },
            amp_envelope: convert_dahdsr(*dahdsr),
            filter_mode: FilterMode::LowPass,
            filter_cutoff_hz: sanitize_finite(*cutoff_hz, 11_000.0).clamp(20.0, 20_000.0),
            filter_resonance: sanitize_finite(*resonance, 0.15).clamp(0.0, 0.98),
            gain: 0.35,
        }),
        InstrumentConfig::DrumKit(kit) => {
            let mut pads = [DrumPadSnapshot::default(); MAX_DRUM_PADS];
            let pad_count = kit.pads.len().min(MAX_DRUM_PADS);
            for (idx, p) in kit.pads.iter().take(pad_count).enumerate() {
                let kind = convert_drum_kind(p.synth_voice);
                let nominal = nominal_drum_decay(kind);
                let decay_raw = sanitize_finite(p.decay, nominal);
                pads[idx] = DrumPadSnapshot {
                    kind,
                    level: sanitize_finite(p.level, 0.85).clamp(0.0, 2.0),
                    pan: sanitize_finite(p.pan, 0.0).clamp(-1.0, 1.0),
                    tune_semitones: sanitize_finite(p.tune_semitones, 0.0).clamp(-24.0, 24.0),
                    decay_scale: (decay_raw / nominal).clamp(0.1, 4.0),
                    mute: p.muted,
                    choke_group: p.choke_group,
                    midi_note: p.midi_note,
                };
            }
            InstrumentSnapshot::DrumKit { pads, pad_count }
        }
        InstrumentConfig::Sampler(SamplerConfig {
            sample_path: _,
            root_note,
            trim_start,
            trim_end,
            loop_enabled,
            gain,
            cutoff_hz,
            resonance,
            dahdsr,
        }) => InstrumentSnapshot::Sampler(SamplerParams {
            root_note: *root_note,
            tune_semitones: 0.0,
            fine_cents: 0.0,
            trim_start: sanitize_finite(*trim_start, 0.0).clamp(0.0, 0.999),
            trim_end: sanitize_finite(*trim_end, 1.0).clamp(0.001, 1.0),
            loop_enabled: *loop_enabled,
            loop_start: sanitize_finite(*trim_start, 0.0).clamp(0.0, 0.999),
            loop_end: sanitize_finite(*trim_end, 1.0).clamp(0.001, 1.0),
            resampling: ResamplingMode::Cubic,
            filter_mode: FilterMode::LowPass,
            filter_cutoff_hz: sanitize_finite(*cutoff_hz, 18_000.0).clamp(20.0, 20_000.0),
            filter_resonance: sanitize_finite(*resonance, 0.1).clamp(0.0, 0.98),
            envelope: convert_dahdsr(*dahdsr),
            gain: sanitize_finite(*gain, 1.0).clamp(0.0, 2.0),
        }),
    }
}

fn convert_eq_band(band: &EqBandConfig) -> EqBand {
    let kind = match band.band_type {
        EqBandType::LowShelf => EqBandKind::LowShelf,
        EqBandType::Bell => EqBandKind::Bell,
        EqBandType::HighShelf => EqBandKind::HighShelf,
        EqBandType::LowPass => EqBandKind::LowPass,
        EqBandType::HighPass => EqBandKind::HighPass,
    };
    EqBand {
        enabled: band.enabled,
        kind,
        freq_hz: sanitize_finite(band.freq_hz, 1_000.0).clamp(10.0, 20_000.0),
        q: sanitize_finite(band.q, 1.0).clamp(0.1, 24.0),
        gain_db: sanitize_finite(band.gain_db, 0.0).clamp(-24.0, 24.0),
    }
}

fn convert_fx(fx: &FxConfig) -> FxConfigSnap {
    match fx {
        FxConfig::ParametricEq(ParametricEqConfig { bands }) => {
            let mut out = [EqBand::default(); 5];
            for (dst, src) in out.iter_mut().zip(bands.iter()) {
                *dst = convert_eq_band(src);
            }
            FxConfigSnap::ParametricEq(out)
        }
        FxConfig::CompressorLimiter(cfg) => FxConfigSnap::CompressorLimiter(CompLimSnap {
            threshold_db: sanitize_finite(cfg.threshold_db, -14.0).clamp(-60.0, 0.0),
            ratio: sanitize_finite(cfg.ratio, 3.0).clamp(1.0, 100.0),
            attack_ms: sanitize_finite(cfg.attack_ms, 8.0).clamp(0.05, 500.0),
            release_ms: sanitize_finite(cfg.release_ms, 120.0).clamp(1.0, 3_000.0),
            ceiling_db: sanitize_finite(cfg.ceiling_db, -0.5).clamp(-36.0, 0.0),
            makeup_db: sanitize_finite(cfg.makeup_db, 0.0).clamp(-24.0, 36.0),
            soft_clip: cfg.soft_clip,
        }),
        FxConfig::StereoDelay(cfg) => FxConfigSnap::StereoDelay(StereoDelaySnap {
            time_ms: sanitize_finite(cfg.time_ms, 320.0).clamp(1.0, 2_000.0),
            tempo_sync_16ths: cfg.tempo_sync_16ths,
            ping_pong: cfg.ping_pong,
            feedback: sanitize_finite(cfg.feedback, 0.35).clamp(0.0, 0.98),
            lp_cutoff_hz: sanitize_finite(cfg.lp_cutoff_hz, 5_200.0).clamp(150.0, 20_000.0),
            saturation: sanitize_finite(cfg.saturation, 0.15).clamp(0.0, 1.0),
        }),
        FxConfig::AlgorithmicReverb(cfg) => FxConfigSnap::AlgorithmicReverb {
            room_size: sanitize_finite(cfg.room_size, 0.65).clamp(0.0, 1.0),
            decay: sanitize_finite(cfg.decay, 0.55).clamp(0.0, 1.0),
            damping: sanitize_finite(cfg.damping, 0.45).clamp(0.0, 1.0),
            pre_delay_ms: sanitize_finite(cfg.pre_delay_ms, 18.0).clamp(0.0, 250.0),
            width: sanitize_finite(cfg.width, 0.9).clamp(0.0, 1.0),
        },
        FxConfig::SoftSaturator(cfg) => FxConfigSnap::SoftSaturator(SoftSatSnap {
            drive: sanitize_finite(cfg.drive, 1.5).clamp(0.1, 20.0),
            tone: sanitize_finite(cfg.tone, 0.0).clamp(-1.0, 1.0),
        }),
        FxConfig::Bitcrusher(cfg) => FxConfigSnap::Utility(UtilityParams::Bitcrusher {
            bits: sanitize_finite(cfg.bits, 8.0).clamp(1.0, 16.0),
            downsample: sanitize_finite(cfg.downsample, 1.0).clamp(1.0, 32.0),
            drive_db: sanitize_finite(cfg.drive_db, 0.0).clamp(-24.0, 24.0),
        }),
        FxConfig::Flanger(cfg) => FxConfigSnap::Utility(UtilityParams::Flanger {
            rate_hz: sanitize_finite(cfg.rate_hz, 0.25).clamp(0.01, 10.0),
            depth_ms: sanitize_finite(cfg.depth_ms, 2.5).clamp(0.0, 10.0),
            delay_ms: sanitize_finite(cfg.delay_ms, 1.5).clamp(0.1, 10.0),
            feedback: sanitize_finite(cfg.feedback, 0.45).clamp(-0.95, 0.95),
        }),
        FxConfig::StereoEnhancer(cfg) => FxConfigSnap::Utility(UtilityParams::StereoEnhancer {
            width: sanitize_finite(cfg.width, 0.4).clamp(0.0, 1.0),
        }),
        FxConfig::BassBooster(cfg) => FxConfigSnap::Utility(UtilityParams::BassBooster {
            freq_hz: sanitize_finite(cfg.freq_hz, 100.0).clamp(20.0, 400.0),
            gain: sanitize_finite(cfg.gain, 1.0).clamp(0.0, 10.0),
            ratio: sanitize_finite(cfg.ratio, 2.0).clamp(0.1, 10.0),
        }),
    }
}

fn convert_automation_target(
    target: &AutomationTarget,
    channel_id_to_slot: &HashMap<u32, usize>,
) -> AutomationTargetSnap {
    match target {
        AutomationTarget::MasterVolume => AutomationTargetSnap::MasterVolume,
        AutomationTarget::ChannelVolume { channel_id } => channel_id_to_slot
            .get(channel_id)
            .copied()
            .map(|channel_slot| AutomationTargetSnap::ChannelVolume { channel_slot })
            .unwrap_or(AutomationTargetSnap::Unsupported),
        AutomationTarget::ChannelPan { channel_id } => channel_id_to_slot
            .get(channel_id)
            .copied()
            .map(|channel_slot| AutomationTargetSnap::ChannelPan { channel_slot })
            .unwrap_or(AutomationTargetSnap::Unsupported),
        AutomationTarget::ChannelCutoff { channel_id } => channel_id_to_slot
            .get(channel_id)
            .copied()
            .map(|channel_slot| AutomationTargetSnap::ChannelCutoff { channel_slot })
            .unwrap_or(AutomationTargetSnap::Unsupported),
        AutomationTarget::ChannelResonance { channel_id } => channel_id_to_slot
            .get(channel_id)
            .copied()
            .map(|channel_slot| AutomationTargetSnap::ChannelResonance { channel_slot })
            .unwrap_or(AutomationTargetSnap::Unsupported),
        AutomationTarget::MixerVolume { bus_index } => {
            if *bus_index < MAX_BUSES {
                AutomationTargetSnap::MixerVolume {
                    bus_index: *bus_index,
                }
            } else {
                AutomationTargetSnap::Unsupported
            }
        }
        AutomationTarget::MixerPan { bus_index } => {
            if *bus_index < MAX_BUSES {
                AutomationTargetSnap::MixerPan {
                    bus_index: *bus_index,
                }
            } else {
                AutomationTargetSnap::Unsupported
            }
        }
        AutomationTarget::FxMix { bus_index, slot_id } => {
            if *bus_index < MAX_BUSES {
                AutomationTargetSnap::FxMix {
                    bus_index: *bus_index,
                    slot_id: *slot_id,
                }
            } else {
                AutomationTargetSnap::Unsupported
            }
        }
        AutomationTarget::Custom { .. } => AutomationTargetSnap::Unsupported,
    }
}
