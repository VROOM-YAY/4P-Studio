//! Project templates (`demo_studio_beat`, `new_empty`) and Browser factory presets.

use crate::model::{
    AlgorithmicReverbConfig, AutomationPoint, AutomationTarget, BusSend, Channel, ClipKind,
    ColorRgba, CompressorLimiterConfig, DahdsrConfig, DrumKitConfig, DrumVoiceKind, FilterType,
    FmSynthConfig, FxConfig, FxSlot, InstrumentConfig, Note, OscConfig, ParametricEqConfig,
    Pattern, PlaylistClip, Project, SamplerConfig, SnapMode, SoftSaturatorConfig, Step,
    StereoDelayConfig, ThreeXOscConfig, Track, TransportMode, Waveform, CHANNEL_PALETTE,
    DEFAULT_CHANNEL_VOLUME, DEFAULT_PPQ,
};
use crate::theory::{arpeggiate_notes, stamp_chord, ArpMode, ChordKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresetCategory {
    Instrument,
    DrumKit,
    Effect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PresetPayload {
    Instrument(InstrumentConfig),
    Effect(FxConfig),
}

/// Searchable factory preset entry displayed in the left Browser drawer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryPreset {
    pub id: String,
    pub name: String,
    pub category: PresetCategory,
    pub tags: Vec<String>,
    pub payload: PresetPayload,
}

impl Project {
    /// Creates a clean blank project with one default `3x Osc` channel, one pattern, and 17 mixer buses.
    pub fn new_empty() -> Self {
        let channels = vec![Channel {
            id: 1,
            name: "Tri Osc".to_string(),
            color: CHANNEL_PALETTE[4],
            mixer_bus: 1,
            volume: DEFAULT_CHANNEL_VOLUME,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(ThreeXOscConfig::default()),
        }];

        let mut p1 = Pattern::new(1, "Pattern 1", CHANNEL_PALETTE[4], 16);
        p1.ensure_channel_rows(1);

        let tracks = (0..4)
            .map(|i| Track {
                name: format!("Track {}", i + 1),
                color: CHANNEL_PALETTE[i % CHANNEL_PALETTE.len()],
                mixer_bus: i + 1,
                muted: false,
                solo: false,
                armed: false,
            })
            .collect();

        Self {
            title: "Untitled Project".to_string(),
            bpm: 130.0,
            ppq: DEFAULT_PPQ,
            swing: 0.0,
            transport_mode: TransportMode::Pattern,
            snap: SnapMode::Step,
            channels,
            patterns: vec![p1],
            tracks,
            clips: Vec::new(),
            mixer_buses: Self::default_mixer_buses(),
            markers: Vec::new(),
            notes: String::new(),
        }
    }

    /// Creates a multi-track studio beat demo with Drum Kit, 808/Bass 3x Osc, FM Pluck,
    /// Warm Chord Pad, mixer FX chains/sends, and arranged Playlist + Automation clips.
    pub fn demo_studio_beat() -> Self {
        let bar_ticks = u32::from(DEFAULT_PPQ) * 4; // 384 ticks at 96 PPQ
        let step_ticks = u32::from(DEFAULT_PPQ) / 4; // 24 ticks

        // 1. Instruments & Channels
        let bass_3x = ThreeXOscConfig {
            oscs: [
                OscConfig {
                    waveform: Waveform::Sine,
                    coarse_semitones: 0,
                    fine_cents: 0,
                    phase: 0.0,
                    stereo_detune: 0.0,
                },
                OscConfig {
                    waveform: Waveform::AnalogSaw,
                    coarse_semitones: 0,
                    fine_cents: 5,
                    phase: 0.1,
                    stereo_detune: 0.04,
                },
                OscConfig {
                    waveform: Waveform::Triangle,
                    coarse_semitones: 12,
                    fine_cents: -4,
                    phase: 0.0,
                    stereo_detune: 0.0,
                },
            ],
            osc2_mix: 0.45,
            osc3_mix: 0.2,
            am_osc3: false,
            cutoff_hz: 920.0,
            resonance: 0.25,
            filter_type: FilterType::LowPass,
            dahdsr: DahdsrConfig {
                delay_s: 0.0,
                attack_s: 0.004,
                hold_s: 0.02,
                decay_s: 0.35,
                sustain: 0.72,
                release_s: 0.12,
            },
        };

        let fm_pluck = FmSynthConfig {
            carrier_ratio: 1.0,
            mod_ratio: 2.0,
            mod_index: 3.2,
            feedback: 0.15,
            mod_decay_s: 0.22,
            cutoff_hz: 9_800.0,
            resonance: 0.18,
            dahdsr: DahdsrConfig {
                delay_s: 0.0,
                attack_s: 0.002,
                hold_s: 0.0,
                decay_s: 0.28,
                sustain: 0.15,
                release_s: 0.22,
            },
        };

        let warm_pad = ThreeXOscConfig {
            oscs: [
                OscConfig {
                    waveform: Waveform::AnalogSaw,
                    coarse_semitones: 0,
                    fine_cents: -8,
                    phase: 0.0,
                    stereo_detune: 0.32,
                },
                OscConfig {
                    waveform: Waveform::Saw,
                    coarse_semitones: 0,
                    fine_cents: 8,
                    phase: 0.33,
                    stereo_detune: 0.38,
                },
                OscConfig {
                    waveform: Waveform::Triangle,
                    coarse_semitones: 12,
                    fine_cents: 0,
                    phase: 0.5,
                    stereo_detune: 0.15,
                },
            ],
            osc2_mix: 0.85,
            osc3_mix: 0.4,
            am_osc3: false,
            cutoff_hz: 2_600.0,
            resonance: 0.22,
            filter_type: FilterType::LowPass,
            dahdsr: DahdsrConfig {
                delay_s: 0.0,
                attack_s: 0.18,
                hold_s: 0.05,
                decay_s: 0.5,
                sustain: 0.78,
                release_s: 0.55,
            },
        };

        let channels = vec![
            Channel {
                id: 1,
                name: "Drum Kit".to_string(),
                color: CHANNEL_PALETTE[0],
                mixer_bus: 1,
                volume: DEFAULT_CHANNEL_VOLUME,
                pan: 0.0,
                muted: false,
                solo: false,
                instrument: InstrumentConfig::DrumKit(DrumKitConfig::default()),
            },
            Channel {
                id: 2,
                name: "808 / Bass 3x".to_string(),
                color: CHANNEL_PALETTE[1],
                mixer_bus: 2,
                volume: DEFAULT_CHANNEL_VOLUME,
                pan: 0.0,
                muted: false,
                solo: false,
                instrument: InstrumentConfig::ThreeXOsc(bass_3x),
            },
            Channel {
                id: 3,
                name: "FM Pluck".to_string(),
                color: CHANNEL_PALETTE[3],
                mixer_bus: 3,
                volume: 0.72,
                pan: 0.08,
                muted: false,
                solo: false,
                instrument: InstrumentConfig::FmSynth(fm_pluck),
            },
            Channel {
                id: 4,
                name: "Warm Pad".to_string(),
                color: CHANNEL_PALETTE[5],
                mixer_bus: 4,
                volume: 0.68,
                pan: -0.06,
                muted: false,
                solo: false,
                instrument: InstrumentConfig::ThreeXOsc(warm_pad),
            },
        ];

        // 2. Mixer Buses & Studio FX Chains
        let mut mixer_buses = Self::default_mixer_buses();
        mixer_buses[0].fx_chain = vec![
            FxSlot::new(1, FxConfig::ParametricEq(master_eq_config())),
            FxSlot::new(
                2,
                FxConfig::CompressorLimiter(CompressorLimiterConfig {
                    threshold_db: -10.0,
                    ratio: 2.5,
                    attack_ms: 15.0,
                    release_ms: 140.0,
                    ceiling_db: -0.3,
                    makeup_db: 1.5,
                    soft_clip: true,
                }),
            ),
        ];

        mixer_buses[1].name = "Drums".to_string();
        mixer_buses[1].color = CHANNEL_PALETTE[0];
        mixer_buses[1].fx_chain = vec![
            FxSlot::new(
                10,
                FxConfig::SoftSaturator(SoftSaturatorConfig {
                    drive: 1.35,
                    tone: 0.1,
                }),
            )
            .with_mix(0.45),
            FxSlot::new(
                11,
                FxConfig::CompressorLimiter(CompressorLimiterConfig {
                    threshold_db: -12.0,
                    ratio: 4.0,
                    attack_ms: 12.0,
                    release_ms: 90.0,
                    ceiling_db: -0.5,
                    makeup_db: 2.0,
                    soft_clip: true,
                }),
            ),
        ];
        mixer_buses[1].sends.push(BusSend {
            target_bus: 5,
            amount: 0.16,
            pre_fader: false,
        });

        mixer_buses[2].name = "Bass".to_string();
        mixer_buses[2].color = CHANNEL_PALETTE[1];
        mixer_buses[2].fx_chain = vec![
            FxSlot::new(20, FxConfig::ParametricEq(bass_eq_config())),
            FxSlot::new(
                21,
                FxConfig::SoftSaturator(SoftSaturatorConfig {
                    drive: 1.65,
                    tone: -0.15,
                }),
            )
            .with_mix(0.5),
        ];

        mixer_buses[3].name = "FM Pluck".to_string();
        mixer_buses[3].color = CHANNEL_PALETTE[3];
        mixer_buses[3].fx_chain = vec![
            FxSlot::new(30, FxConfig::ParametricEq(ParametricEqConfig::default())),
            FxSlot::new(
                31,
                FxConfig::StereoDelay(StereoDelayConfig {
                    time_ms: 320.0,
                    tempo_sync_16ths: Some(3),
                    ping_pong: true,
                    feedback: 0.36,
                    lp_cutoff_hz: 4_800.0,
                    saturation: 0.15,
                }),
            )
            .with_mix(0.32),
        ];
        mixer_buses[3].sends.push(BusSend {
            target_bus: 5,
            amount: 0.28,
            pre_fader: false,
        });

        mixer_buses[4].name = "Warm Pad".to_string();
        mixer_buses[4].color = CHANNEL_PALETTE[5];
        mixer_buses[4].fx_chain = vec![
            FxSlot::new(40, FxConfig::ParametricEq(ParametricEqConfig::default())),
            FxSlot::new(
                41,
                FxConfig::AlgorithmicReverb(AlgorithmicReverbConfig {
                    room_size: 0.78,
                    decay: 0.65,
                    damping: 0.4,
                    pre_delay_ms: 24.0,
                    width: 0.95,
                }),
            )
            .with_mix(0.42),
        ];

        mixer_buses[5].name = "Reverb Aux".to_string();
        mixer_buses[5].color = CHANNEL_PALETTE[6];
        mixer_buses[5].fx_chain = vec![FxSlot::new(
            50,
            FxConfig::AlgorithmicReverb(AlgorithmicReverbConfig {
                room_size: 0.85,
                decay: 0.72,
                damping: 0.45,
                pre_delay_ms: 18.0,
                width: 1.0,
            }),
        )];

        // 3. Patterns
        let p1 = build_main_groove_pattern(1, "Main Groove", CHANNEL_PALETTE[0], step_ticks, bar_ticks, false);
        let p2 = build_main_groove_pattern(2, "Turnaround Fill", CHANNEL_PALETTE[2], step_ticks, bar_ticks, true);
        let p3 = build_chord_progression_pattern(3, "4-Bar Chords", CHANNEL_PALETTE[5], bar_ticks, step_ticks);

        // 4. Tracks & Playlist Clips
        let tracks = vec![
            Track {
                name: "Drums".to_string(),
                color: CHANNEL_PALETTE[0],
                mixer_bus: 1,
                muted: false,
                solo: false,
                armed: false,
            },
            Track {
                name: "808 / Bass".to_string(),
                color: CHANNEL_PALETTE[1],
                mixer_bus: 2,
                muted: false,
                solo: false,
                armed: false,
            },
            Track {
                name: "Pluck & Chords".to_string(),
                color: CHANNEL_PALETTE[3],
                mixer_bus: 3,
                muted: false,
                solo: false,
                armed: false,
            },
            Track {
                name: "Pad Filter Auto".to_string(),
                color: CHANNEL_PALETTE[5],
                mixer_bus: 4,
                muted: false,
                solo: false,
                armed: false,
            },
        ];

        let clips = vec![
            PlaylistClip {
                id: 1,
                track_index: 0,
                start_tick: 0,
                length_ticks: bar_ticks,
                kind: ClipKind::Pattern { pattern_id: 1 },
                muted: false,
            },
            PlaylistClip {
                id: 2,
                track_index: 0,
                start_tick: bar_ticks,
                length_ticks: bar_ticks,
                kind: ClipKind::Pattern { pattern_id: 1 },
                muted: false,
            },
            PlaylistClip {
                id: 3,
                track_index: 0,
                start_tick: bar_ticks * 2,
                length_ticks: bar_ticks,
                kind: ClipKind::Pattern { pattern_id: 1 },
                muted: false,
            },
            PlaylistClip {
                id: 4,
                track_index: 0,
                start_tick: bar_ticks * 3,
                length_ticks: bar_ticks,
                kind: ClipKind::Pattern { pattern_id: 2 },
                muted: false,
            },
            PlaylistClip {
                id: 5,
                track_index: 2,
                start_tick: 0,
                length_ticks: bar_ticks * 4,
                kind: ClipKind::Pattern { pattern_id: 3 },
                muted: false,
            },
            PlaylistClip {
                id: 6,
                track_index: 3,
                start_tick: 0,
                length_ticks: bar_ticks * 4,
                kind: ClipKind::Automation {
                    target: AutomationTarget::ChannelCutoff { channel_id: 4 },
                    points: vec![
                        AutomationPoint::new(0, 0.25),
                        AutomationPoint::new(bar_ticks * 2, 0.85),
                        AutomationPoint::new(bar_ticks * 3, 0.95),
                        AutomationPoint::new(bar_ticks * 4, 0.35),
                    ],
                },
                muted: false,
            },
        ];

        Self {
            title: "Midnight Studio Demo".to_string(),
            bpm: 140.0,
            ppq: DEFAULT_PPQ,
            swing: 0.12,
            transport_mode: TransportMode::Song,
            snap: SnapMode::Step,
            channels,
            patterns: vec![p1, p2, p3],
            tracks,
            clips,
            mixer_buses,
            markers: Vec::new(),
            notes: String::new(),
        }
    }
}

fn build_main_groove_pattern(
    id: u32,
    name: &str,
    color: ColorRgba,
    step_ticks: u32,
    bar_ticks: u32,
    fill_ending: bool,
) -> Pattern {
    let mut kick_steps = vec![Step::default(); 16];
    for idx in [0, 3, 6, 10, 12] {
        kick_steps[idx].active = true;
        kick_steps[idx].velocity = if idx == 0 || idx == 12 { 116 } else { 98 };
    }

    let mut drum_notes = vec![
        // Snare + Clap backbeat on beats 2 & 4
        Note::with_velocity(step_ticks * 4, step_ticks * 2, 38, 112),
        Note::with_velocity(step_ticks * 12, step_ticks * 2, 38, 116),
        Note::with_velocity(step_ticks * 4, step_ticks * 2, 39, 96),
        Note::with_velocity(step_ticks * 12, step_ticks * 2, 39, 102),
        // Rim syncopation
        Note::with_velocity(step_ticks * 7, step_ticks, 37, 74),
        // Open hat on off-beat near bar end
        Note::with_velocity(step_ticks * 14, step_ticks * 2, 46, 92),
    ];

    // 16th-note closed hats (skip step 14 where open hat rings)
    for step in 0..16_u32 {
        if step == 14 {
            continue;
        }
        let vel = if step % 2 == 0 { 92 } else { 62 };
        drum_notes.push(Note::with_velocity(step * step_ticks, step_ticks / 2, 42, vel));
    }

    if fill_ending {
        drum_notes.push(Note::with_velocity(step_ticks * 13, step_ticks, 48, 95));
        drum_notes.push(Note::with_velocity(step_ticks * 14, step_ticks, 45, 98));
        drum_notes.push(Note::with_velocity(step_ticks * 15, step_ticks, 41, 105));
    }

    let bass_notes = vec![
        Note::with_velocity(0, step_ticks * 3, 36, 110),
        Note::with_velocity(step_ticks * 3, step_ticks * 3, 36, 98),
        Note::with_velocity(step_ticks * 6, step_ticks * 4, 39, 104),
        Note::with_velocity(step_ticks * 10, step_ticks * 2, 41, 100),
        Note::with_velocity(step_ticks * 12, step_ticks * 4, if fill_ending { 43 } else { 36 }, 108),
    ];

    let chord_seed = stamp_chord(0, bar_ticks, 60, ChordKind::Min7, 88);
    let pluck_notes = arpeggiate_notes(&chord_seed, step_ticks * 2, 2, ArpMode::UpDown);
    let pad_notes = stamp_chord(0, bar_ticks, 48, ChordKind::Min7, 80);

    Pattern {
        id,
        name: name.to_string(),
        color,
        step_count: 16,
        steps: vec![
            (1, kick_steps),
            (2, vec![Step::default(); 16]),
            (3, vec![Step::default(); 16]),
            (4, vec![Step::default(); 16]),
        ],
        notes: vec![
            (1, drum_notes),
            (2, bass_notes),
            (3, pluck_notes),
            (4, pad_notes),
        ],
    }
}

fn build_chord_progression_pattern(
    id: u32,
    name: &str,
    color: ColorRgba,
    bar_ticks: u32,
    step_ticks: u32,
) -> Pattern {
    let prog = [
        (0, 48_u8, 36_u8, ChordKind::Min7),
        (bar_ticks, 44, 32, ChordKind::Maj7),
        (bar_ticks * 2, 41, 29, ChordKind::Min7),
        (bar_ticks * 3, 43, 31, ChordKind::Dom7),
    ];

    let mut pad_notes = Vec::new();
    let mut pluck_notes = Vec::new();
    let mut bass_notes = Vec::new();

    for (start, pad_root, bass_root, kind) in prog {
        pad_notes.extend(stamp_chord(start, bar_ticks, pad_root, kind, 80));
        let arp_seed = stamp_chord(start, bar_ticks, pad_root + 12, kind, 86);
        pluck_notes.extend(arpeggiate_notes(&arp_seed, step_ticks * 2, 1, ArpMode::Up));
        bass_notes.push(Note::with_velocity(start, step_ticks * 6, bass_root, 108));
        bass_notes.push(Note::with_velocity(
            start + step_ticks * 6,
            step_ticks * 4,
            bass_root,
            96,
        ));
        bass_notes.push(Note::with_velocity(
            start + step_ticks * 10,
            step_ticks * 6,
            bass_root + 7,
            102,
        ));
    }

    Pattern {
        id,
        name: name.to_string(),
        color,
        step_count: 16,
        steps: vec![
            (1, vec![Step::default(); 16]),
            (2, vec![Step::default(); 16]),
            (3, vec![Step::default(); 16]),
            (4, vec![Step::default(); 16]),
        ],
        notes: vec![
            (1, Vec::new()),
            (2, bass_notes),
            (3, pluck_notes),
            (4, pad_notes),
        ],
    }
}

fn master_eq_config() -> ParametricEqConfig {
    let mut eq = ParametricEqConfig::default();
    eq.bands[0].freq_hz = 26.0;
    eq.bands[4].gain_db = 1.5;
    eq
}

fn bass_eq_config() -> ParametricEqConfig {
    let mut eq = ParametricEqConfig::default();
    eq.bands[0].freq_hz = 24.0;
    eq.bands[1].freq_hz = 68.0;
    eq.bands[1].gain_db = 2.5;
    eq.bands[3].freq_hz = 2_400.0;
    eq.bands[3].gain_db = -2.0;
    eq
}

/// Returns built-in instrument, drum kit, and effect presets for the left Browser drawer.
pub fn factory_presets() -> Vec<FactoryPreset> {
    let mut house_kit = DrumKitConfig::default();
    if let Some(sub) = house_kit
        .pads
        .iter_mut()
        .find(|p| p.synth_voice == DrumVoiceKind::Sub808)
    {
        sub.decay = 0.35;
        sub.tune_semitones = 2.0;
    }

    vec![
        FactoryPreset {
            id: "3xosc-supersaw".to_string(),
            name: "Tri Osc — Supersaw Lead".to_string(),
            category: PresetCategory::Instrument,
            tags: vec!["Lead".into(), "Bright".into(), "Synth".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::ThreeXOsc(
                ThreeXOscConfig::default(),
            )),
        },
        FactoryPreset {
            id: "3xosc-sub808".to_string(),
            name: "Tri Osc — Deep Sub 808".to_string(),
            category: PresetCategory::Instrument,
            tags: vec!["Bass".into(), "808".into(), "Sub".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::ThreeXOsc(ThreeXOscConfig {
                oscs: [
                    OscConfig {
                        waveform: Waveform::Sine,
                        coarse_semitones: 0,
                        fine_cents: 0,
                        phase: 0.0,
                        stereo_detune: 0.0,
                    },
                    OscConfig {
                        waveform: Waveform::Triangle,
                        coarse_semitones: 0,
                        fine_cents: 3,
                        phase: 0.0,
                        stereo_detune: 0.02,
                    },
                    OscConfig {
                        waveform: Waveform::AnalogSaw,
                        coarse_semitones: 12,
                        fine_cents: 0,
                        phase: 0.0,
                        stereo_detune: 0.0,
                    },
                ],
                osc2_mix: 0.35,
                osc3_mix: 0.12,
                am_osc3: false,
                cutoff_hz: 480.0,
                resonance: 0.2,
                filter_type: FilterType::LowPass,
                dahdsr: DahdsrConfig {
                    delay_s: 0.0,
                    attack_s: 0.003,
                    hold_s: 0.02,
                    decay_s: 0.65,
                    sustain: 0.4,
                    release_s: 0.25,
                },
            })),
        },
        FactoryPreset {
            id: "3xosc-acid".to_string(),
            name: "Tri Osc — Acid Resonant Bass".to_string(),
            category: PresetCategory::Instrument,
            tags: vec!["Bass".into(), "Acid".into(), "Modulated".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::ThreeXOsc(ThreeXOscConfig {
                oscs: [
                    OscConfig {
                        waveform: Waveform::Square,
                        coarse_semitones: 0,
                        fine_cents: 0,
                        phase: 0.0,
                        stereo_detune: 0.0,
                    },
                    OscConfig {
                        waveform: Waveform::Saw,
                        coarse_semitones: -12,
                        fine_cents: 4,
                        phase: 0.2,
                        stereo_detune: 0.06,
                    },
                    OscConfig {
                        waveform: Waveform::Noise,
                        coarse_semitones: 0,
                        fine_cents: 0,
                        phase: 0.0,
                        stereo_detune: 0.0,
                    },
                ],
                osc2_mix: 0.5,
                osc3_mix: 0.04,
                am_osc3: false,
                cutoff_hz: 1_150.0,
                resonance: 0.68,
                filter_type: FilterType::LowPass,
                dahdsr: DahdsrConfig {
                    delay_s: 0.0,
                    attack_s: 0.002,
                    hold_s: 0.0,
                    decay_s: 0.22,
                    sustain: 0.35,
                    release_s: 0.09,
                },
            })),
        },
        FactoryPreset {
            id: "fm-glass-pluck".to_string(),
            name: "FM Synth — Glass Pluck".to_string(),
            category: PresetCategory::Instrument,
            tags: vec!["Pluck".into(), "Bell".into(), "Bright".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::FmSynth(FmSynthConfig::default())),
        },
        FactoryPreset {
            id: "fm-epiano".to_string(),
            name: "FM Synth — Electric Tine Keys".to_string(),
            category: PresetCategory::Instrument,
            tags: vec!["Keys".into(), "Piano".into(), "Soft".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::FmSynth(FmSynthConfig {
                carrier_ratio: 1.0,
                mod_ratio: 14.0,
                mod_index: 1.4,
                feedback: 0.05,
                mod_decay_s: 0.14,
                cutoff_hz: 8_500.0,
                resonance: 0.1,
                dahdsr: DahdsrConfig {
                    delay_s: 0.0,
                    attack_s: 0.004,
                    hold_s: 0.0,
                    decay_s: 0.85,
                    sustain: 0.45,
                    release_s: 0.35,
                },
            })),
        },
        FactoryPreset {
            id: "drumkit-trap".to_string(),
            name: "16-Pad Drum Kit — Studio Trap".to_string(),
            category: PresetCategory::DrumKit,
            tags: vec!["Drum".into(), "808".into(), "Trap".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::DrumKit(DrumKitConfig::default())),
        },
        FactoryPreset {
            id: "drumkit-house".to_string(),
            name: "16-Pad Drum Kit — Tight House".to_string(),
            category: PresetCategory::DrumKit,
            tags: vec!["Drum".into(), "House".into(), "Punch".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::DrumKit(house_kit)),
        },
        FactoryPreset {
            id: "sampler-default".to_string(),
            name: "Sampler — One-Shot / Loop".to_string(),
            category: PresetCategory::Instrument,
            tags: vec!["Sampler".into(), "Audio".into()],
            payload: PresetPayload::Instrument(InstrumentConfig::Sampler(SamplerConfig::default())),
        },
        FactoryPreset {
            id: "fx-peq-clarity".to_string(),
            name: "Parametric EQ — Studio Clarity".to_string(),
            category: PresetCategory::Effect,
            tags: vec!["EQ".into(), "Clean".into()],
            payload: PresetPayload::Effect(FxConfig::ParametricEq(master_eq_config())),
        },
        FactoryPreset {
            id: "fx-limiter-master".to_string(),
            name: "Compressor/Limiter — Max Glue".to_string(),
            category: PresetCategory::Effect,
            tags: vec!["Dynamics".into(), "Master".into()],
            payload: PresetPayload::Effect(FxConfig::CompressorLimiter(
                CompressorLimiterConfig::default(),
            )),
        },
        FactoryPreset {
            id: "fx-delay-pingpong".to_string(),
            name: "Stereo Delay — 3/16 Ping Pong".to_string(),
            category: PresetCategory::Effect,
            tags: vec!["Delay".into(), "Ping Pong".into(), "Space".into()],
            payload: PresetPayload::Effect(FxConfig::StereoDelay(StereoDelayConfig::default())),
        },
        FactoryPreset {
            id: "fx-reverb-hall".to_string(),
            name: "Algorithmic Reverb — Studio Hall".to_string(),
            category: PresetCategory::Effect,
            tags: vec!["Reverb".into(), "Hall".into()],
            payload: PresetPayload::Effect(FxConfig::AlgorithmicReverb(
                AlgorithmicReverbConfig::default(),
            )),
        },
        FactoryPreset {
            id: "fx-saturator-tape".to_string(),
            name: "Soft Saturator — Warm Tape".to_string(),
            category: PresetCategory::Effect,
            tags: vec!["Saturation".into(), "Warm".into()],
            payload: PresetPayload::Effect(FxConfig::SoftSaturator(SoftSaturatorConfig::default())),
        },
    ]
}
