//! New-project templates offered by the "New project" picker: a blank starting point and a few
//! short, ready-to-play songs built only from the built-in synths and the 16-pad drum kit.

use crate::model::{
    AlgorithmicReverbConfig, BusSend, Channel, ClipKind, DahdsrConfig, DrumKitConfig, FilterType,
    FmSynthConfig, FxConfig, FxSlot, InstrumentConfig, Note, OscConfig, Pattern, PlaylistClip,
    Project, SnapMode, StereoDelayConfig, ThreeXOscConfig, Track, TransportMode, Waveform,
    CHANNEL_PALETTE, DEFAULT_CHANNEL_VOLUME, DEFAULT_PPQ,
};

/// Ticks per 16th step and per 4/4 bar at the default resolution.
const STEP: u32 = DEFAULT_PPQ as u32 / 4;
const BAR: u32 = DEFAULT_PPQ as u32 * 4;

/// General MIDI notes of the default 16-pad drum kit (pads are mapped from note 36 up).
pub mod drum_note {
    pub const KICK: u8 = 36;
    pub const RIM: u8 = 37;
    pub const SNARE: u8 = 38;
    pub const CLAP: u8 = 39;
    pub const LOW_TOM: u8 = 41;
    pub const CLOSED_HAT: u8 = 42;
    pub const MID_TOM: u8 = 45;
    pub const OPEN_HAT: u8 = 46;
    pub const HIGH_TOM: u8 = 48;
    pub const CRASH: u8 = 49;
    pub const PERC: u8 = 50;
    pub const RIDE: u8 = 51;
}
use drum_note::*;

/// Starting points listed in the "New project" picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTemplate {
    Blank,
    Demo,
    Warehouse,
    RainyWindow,
}

impl ProjectTemplate {
    pub const ALL: [ProjectTemplate; 4] = [
        ProjectTemplate::Blank,
        ProjectTemplate::Demo,
        ProjectTemplate::Warehouse,
        ProjectTemplate::RainyWindow,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            ProjectTemplate::Blank => "Blank",
            ProjectTemplate::Demo => "Midnight Studio",
            ProjectTemplate::Warehouse => "Warehouse",
            ProjectTemplate::RainyWindow => "Rainy Window",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            ProjectTemplate::Blank => "Drums and keys, nothing written yet.",
            ProjectTemplate::Demo => "Trap-soul beat with plucks, pads and an 808.",
            ProjectTemplate::Warehouse => "House groove with organ stabs and an acid line.",
            ProjectTemplate::RainyWindow => "Swung lo-fi beat, dusty keys and bells.",
        }
    }

    pub const fn bpm(self) -> u32 {
        match self {
            ProjectTemplate::Blank => 120,
            ProjectTemplate::Demo => 140,
            ProjectTemplate::Warehouse => 124,
            ProjectTemplate::RainyWindow => 82,
        }
    }

    pub fn build(self) -> Project {
        match self {
            ProjectTemplate::Blank => blank_project(),
            ProjectTemplate::Demo => Project::demo_studio_beat(),
            ProjectTemplate::Warehouse => warehouse_project(),
            ProjectTemplate::RainyWindow => rainy_window_project(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Small builders

fn osc(waveform: Waveform, coarse: i8, fine: i8, detune: f32) -> OscConfig {
    OscConfig {
        waveform,
        coarse_semitones: coarse,
        fine_cents: fine,
        phase: 0.0,
        stereo_detune: detune,
    }
}

fn env(attack: f32, decay: f32, sustain: f32, release: f32) -> DahdsrConfig {
    DahdsrConfig {
        delay_s: 0.0,
        attack_s: attack,
        hold_s: 0.0,
        decay_s: decay,
        sustain,
        release_s: release,
    }
}

#[allow(clippy::too_many_arguments)]
fn synth(
    oscs: [OscConfig; 3],
    osc2_mix: f32,
    osc3_mix: f32,
    cutoff_hz: f32,
    resonance: f32,
    dahdsr: DahdsrConfig,
) -> InstrumentConfig {
    InstrumentConfig::ThreeXOsc(ThreeXOscConfig {
        oscs,
        osc2_mix,
        osc3_mix,
        am_osc3: false,
        cutoff_hz,
        resonance,
        filter_type: FilterType::LowPass,
        dahdsr,
    })
}

fn channel(id: u32, name: &str, color: usize, volume: f32, instrument: InstrumentConfig) -> Channel {
    Channel {
        id,
        name: name.to_string(),
        color: CHANNEL_PALETTE[color % CHANNEL_PALETTE.len()],
        mixer_bus: id as usize,
        volume,
        pan: 0.0,
        muted: false,
        solo: false,
        instrument,
    }
}

fn track(name: &str, color: usize, bus: usize) -> Track {
    Track {
        name: name.to_string(),
        color: CHANNEL_PALETTE[color % CHANNEL_PALETTE.len()],
        mixer_bus: bus,
        muted: false,
        solo: false,
        armed: false,
    }
}

/// A pattern of `bars` bars holding `notes` for one channel, with empty rows for the others.
fn pattern(id: u32, name: &str, color: usize, bars: u32, channel_ids: &[u32], owner: u32, notes: Vec<Note>) -> Pattern {
    let mut p = Pattern::new(id, name, CHANNEL_PALETTE[color % CHANNEL_PALETTE.len()], (bars * 16) as usize);
    for &ch in channel_ids {
        p.ensure_channel_rows(ch);
    }
    if let Some(dst) = p.notes_for_channel_mut(owner) {
        *dst = notes;
    }
    p
}

/// Places pattern clips one after another: `(pattern_id, start_bar, length_bars)`.
fn clips_on(track_index: usize, next_id: &mut u32, parts: &[(u32, u32, u32)]) -> Vec<PlaylistClip> {
    parts
        .iter()
        .map(|&(pattern_id, start_bar, bars)| {
            *next_id += 1;
            PlaylistClip {
                id: *next_id,
                track_index,
                start_tick: start_bar * BAR,
                length_ticks: bars * BAR,
                kind: ClipKind::Pattern { pattern_id },
                muted: false,
            }
        })
        .collect()
}

/// Drum hits from `(pitch, steps, velocity)` rows, repeated for `bars` bars.
fn drum_hits(rows: &[(u8, &[u32], u8)], bars: u32) -> Vec<Note> {
    let mut out = Vec::new();
    for bar in 0..bars {
        for &(pitch, steps, vel) in rows {
            for &s in steps {
                out.push(Note::with_velocity(bar * BAR + s * STEP, STEP, pitch, vel));
            }
        }
    }
    out.sort_by_key(|n| (n.start_tick, n.pitch));
    out
}

fn base_project(title: &str, bpm: f32, swing: f32, channels: Vec<Channel>, patterns: Vec<Pattern>, tracks: Vec<Track>, clips: Vec<PlaylistClip>) -> Project {
    let mut mixer_buses = Project::default_mixer_buses();
    for ch in &channels {
        if let Some(bus) = mixer_buses.get_mut(ch.mixer_bus) {
            bus.name = ch.name.clone();
            bus.color = ch.color;
        }
    }
    Project {
        title: title.to_string(),
        bpm,
        ppq: DEFAULT_PPQ,
        swing,
        transport_mode: if clips.is_empty() { TransportMode::Pattern } else { TransportMode::Song },
        snap: SnapMode::Step,
        channels,
        patterns,
        tracks,
        clips,
        mixer_buses,
        markers: Vec::new(),
        notes: String::new(),
    }
}

/// Adds a shared reverb return on bus 9 and sends the given buses to it.
fn add_reverb_return(project: &mut Project, sends: &[(usize, f32)]) {
    const RETURN: usize = 9;
    if let Some(bus) = project.mixer_buses.get_mut(RETURN) {
        bus.name = "Reverb".to_string();
        bus.color = CHANNEL_PALETTE[6];
        bus.fx_chain = vec![FxSlot::new(
            900,
            FxConfig::AlgorithmicReverb(AlgorithmicReverbConfig {
                room_size: 0.82,
                decay: 0.7,
                damping: 0.45,
                pre_delay_ms: 20.0,
                width: 1.0,
            }),
        )];
    }
    for &(bus, amount) in sends {
        if let Some(b) = project.mixer_buses.get_mut(bus) {
            b.sends.push(BusSend {
                target_bus: RETURN,
                amount,
                pre_fader: false,
            });
        }
    }
}

fn add_delay(project: &mut Project, bus: usize, sixteenths: u8, feedback: f32, mix: f32) {
    if let Some(b) = project.mixer_buses.get_mut(bus) {
        b.fx_chain.push(
            FxSlot::new(
                800 + bus as u32,
                FxConfig::StereoDelay(StereoDelayConfig {
                    time_ms: 300.0,
                    tempo_sync_16ths: Some(sixteenths),
                    ping_pong: true,
                    feedback,
                    lp_cutoff_hz: 4_500.0,
                    saturation: 0.1,
                }),
            )
            .with_mix(mix),
        );
    }
}

fn keys_synth() -> InstrumentConfig {
    synth(
        [
            osc(Waveform::Triangle, 0, 0, 0.05),
            osc(Waveform::Sine, 0, 3, 0.1),
            osc(Waveform::Sine, -12, 0, 0.0),
        ],
        0.5,
        0.15,
        3_800.0,
        0.1,
        env(0.004, 0.9, 0.25, 0.35),
    )
}

// ---------------------------------------------------------------------------------------------
// Blank

fn blank_project() -> Project {
    let channels = vec![
        channel(1, "Drums", 0, DEFAULT_CHANNEL_VOLUME, InstrumentConfig::DrumKit(DrumKitConfig::default())),
        channel(2, "Keys", 3, DEFAULT_CHANNEL_VOLUME, keys_synth()),
    ];
    let patterns = vec![pattern(1, "Pattern 1", 0, 1, &[1, 2], 1, Vec::new())];
    let tracks = vec![track("Drums", 0, 1), track("Keys", 3, 2), track("Track 3", 5, 3), track("Track 4", 6, 4)];
    let mut p = base_project("Untitled project", 120.0, 0.0, channels, patterns, tracks, Vec::new());
    p.transport_mode = TransportMode::Pattern;
    p
}

// ---------------------------------------------------------------------------------------------
// Warehouse: four-on-the-floor house in F minor, 124 BPM

fn warehouse_project() -> Project {
    let ids = [1, 2, 3, 4];
    let channels = vec![
        channel(1, "Drums", 0, DEFAULT_CHANNEL_VOLUME, InstrumentConfig::DrumKit(DrumKitConfig::default())),
        channel(
            2,
            "Bass",
            1,
            0.74,
            synth(
                [
                    osc(Waveform::Saw, 0, 0, 0.0),
                    osc(Waveform::Square, 0, 4, 0.02),
                    osc(Waveform::Sine, -12, 0, 0.0),
                ],
                0.4,
                0.5,
                520.0,
                0.35,
                env(0.004, 0.25, 0.5, 0.08),
            ),
        ),
        channel(
            3,
            "Organ",
            4,
            0.62,
            synth(
                [
                    osc(Waveform::Sine, 0, 0, 0.0),
                    osc(Waveform::Sine, 12, 2, 0.05),
                    osc(Waveform::Square, -12, 0, 0.0),
                ],
                0.45,
                0.25,
                5_000.0,
                0.1,
                env(0.006, 0.12, 0.9, 0.08),
            ),
        ),
        channel(
            4,
            "Acid",
            2,
            0.55,
            synth(
                [
                    osc(Waveform::Saw, 0, 0, 0.0),
                    osc(Waveform::Square, 0, 0, 0.0),
                    osc(Waveform::Sine, -12, 0, 0.0),
                ],
                0.15,
                0.2,
                420.0,
                0.82,
                env(0.002, 0.18, 0.15, 0.06),
            ),
        ),
    ];

    let groove = drum_hits(
        &[
            (KICK, &[0, 4, 8, 12], 118),
            (CLAP, &[4, 12], 104),
            (OPEN_HAT, &[2, 6, 10, 14], 70),
            (CLOSED_HAT, &[0, 1, 3, 5, 7, 8, 9, 11, 13, 15], 58),
        ],
        1,
    );
    let intro = drum_hits(&[(KICK, &[0, 4, 8, 12], 112), (CLOSED_HAT, &[2, 6, 10, 14], 76)], 1);
    let mut build = drum_hits(&[(KICK, &[0, 4, 8, 12], 116), (CLAP, &[4, 12], 100)], 1);
    build.extend(drum_hits(&[(SNARE, &[0, 2, 4, 6, 8, 9, 10, 11], 70), (SNARE, &[12, 13, 14, 15], 110)], 1));
    build.sort_by_key(|n| (n.start_tick, n.pitch));

    let roots = [41_u8, 37, 44, 39];
    let mut bass = Vec::new();
    for (b, &r) in roots.iter().enumerate() {
        for (i, s) in [2_u32, 6, 10, 14].iter().enumerate() {
            let pitch = r - 12 + if i == 3 { 12 } else { 0 };
            bass.push(Note::with_velocity(b as u32 * BAR + s * STEP, STEP * 2 - 4, pitch, 112));
        }
    }

    let stab_chords: [[u8; 3]; 4] = [[65, 68, 72], [65, 68, 73], [63, 68, 72], [63, 67, 70]];
    let mut stabs = Vec::new();
    for (b, chord) in stab_chords.iter().enumerate() {
        for s in [3_u32, 6, 11, 14] {
            for &p in chord {
                stabs.push(Note::with_velocity(b as u32 * BAR + s * STEP, STEP + 6, p, 98));
            }
        }
    }

    let acid: Vec<Note> = [
        (0, 53, 120),
        (2, 53, 80),
        (3, 65, 110),
        (5, 53, 80),
        (6, 56, 120),
        (8, 53, 90),
        (10, 63, 120),
        (11, 53, 80),
        (13, 60, 110),
        (14, 53, 90),
    ]
    .iter()
    .map(|&(s, p, v)| Note::with_velocity(s * STEP, STEP - 4, p, v))
    .collect();

    let patterns = vec![
        pattern(1, "Groove", 0, 1, &ids, 1, groove),
        pattern(2, "Intro beat", 0, 1, &ids, 1, intro),
        pattern(3, "Build", 0, 1, &ids, 1, build),
        pattern(4, "Offbeat bass", 1, 4, &ids, 2, bass),
        pattern(5, "Stabs", 4, 4, &ids, 3, stabs),
        pattern(6, "Squelch", 2, 1, &ids, 4, acid),
    ];

    let tracks = vec![track("Drums", 0, 1), track("Bass", 1, 2), track("Organ", 4, 3), track("Acid", 2, 4)];
    let mut id = 0;
    let mut clips = clips_on(0, &mut id, &[(2, 0, 4), (1, 4, 7), (3, 11, 1), (1, 12, 4)]);
    clips.extend(clips_on(1, &mut id, &[(4, 4, 4), (4, 8, 4), (4, 12, 4)]));
    clips.extend(clips_on(2, &mut id, &[(5, 8, 4), (5, 12, 4)]));
    clips.extend(clips_on(3, &mut id, &[(6, 12, 1), (6, 13, 1), (6, 14, 1), (6, 15, 1)]));

    let mut p = base_project("Warehouse", 124.0, 0.0, channels, patterns, tracks, clips);
    add_delay(&mut p, 3, 3, 0.3, 0.22);
    add_delay(&mut p, 4, 3, 0.35, 0.25);
    add_reverb_return(&mut p, &[(1, 0.05), (3, 0.25), (4, 0.12)]);
    p
}

// ---------------------------------------------------------------------------------------------
// Rainy Window: swung lo-fi in D dorian, 82 BPM

fn rainy_window_project() -> Project {
    let ids = [1, 2, 3, 4];
    let mut kit = DrumKitConfig::default();
    for pad in &mut kit.pads {
        pad.tune_semitones -= 3.0;
        pad.decay *= 0.85;
        pad.level *= 0.9;
    }
    let channels = vec![
        channel(1, "Drums", 0, DEFAULT_CHANNEL_VOLUME, InstrumentConfig::DrumKit(kit)),
        channel(
            2,
            "Keys",
            3,
            0.66,
            synth(
                [
                    osc(Waveform::Triangle, 0, -4, 0.12),
                    osc(Waveform::Sine, 0, 5, 0.2),
                    osc(Waveform::Sine, -12, 0, 0.0),
                ],
                0.55,
                0.2,
                2_200.0,
                0.1,
                env(0.006, 1.1, 0.35, 0.45),
            ),
        ),
        channel(
            3,
            "Bass",
            1,
            0.72,
            synth(
                [
                    osc(Waveform::Triangle, 0, 0, 0.0),
                    osc(Waveform::Sine, 0, 0, 0.0),
                    osc(Waveform::Sine, -12, 0, 0.0),
                ],
                0.5,
                0.3,
                600.0,
                0.1,
                env(0.008, 0.5, 0.7, 0.18),
            ),
        ),
        channel(
            4,
            "Bell",
            5,
            0.5,
            InstrumentConfig::FmSynth(FmSynthConfig {
                carrier_ratio: 1.0,
                mod_ratio: 3.5,
                mod_index: 2.4,
                feedback: 0.05,
                mod_decay_s: 0.9,
                cutoff_hz: 7_000.0,
                resonance: 0.1,
                dahdsr: env(0.002, 1.4, 0.0, 1.0),
            }),
        ),
    ];

    let mut beat = drum_hits(
        &[
            (KICK, &[0, 7, 10], 112),
            (SNARE, &[4, 12], 100),
            (RIM, &[15], 60),
            (CLOSED_HAT, &[0, 2, 4, 6, 8, 10, 12, 14], 84),
            (CLOSED_HAT, &[3, 11], 52),
            (PERC, &[5, 13], 50),
        ],
        1,
    );
    beat.sort_by_key(|n| (n.start_tick, n.pitch));

    let chords: [[u8; 4]; 4] = [[53, 57, 60, 64], [52, 55, 59, 62], [50, 53, 57, 60], [48, 52, 55, 59]];
    let mut keys = Vec::new();
    for (b, chord) in chords.iter().enumerate() {
        for (i, &p) in chord.iter().enumerate() {
            let vel = if i == 0 { 96 } else { 80 };
            keys.push(Note::with_velocity(b as u32 * BAR + i as u32 * 6, BAR - 30, p, vel));
        }
    }

    let mut bass = Vec::new();
    for (b, &r) in [41_u8, 40, 38, 36].iter().enumerate() {
        bass.push(Note::with_velocity(b as u32 * BAR, STEP * 6, r, 112));
        bass.push(Note::with_velocity(b as u32 * BAR + STEP * 10, STEP * 3, r + 7, 84));
    }

    let melody: Vec<Note> = [(0, 69), (3, 72), (6, 74), (16, 72), (20, 67), (32, 69), (35, 65), (40, 64), (48, 62), (54, 64)]
        .iter()
        .map(|&(s, p)| Note::with_velocity(s * STEP, STEP * 2 + 6, p, 90))
        .collect();

    let patterns = vec![
        pattern(1, "Dusty beat", 0, 1, &ids, 1, beat),
        pattern(2, "Chords", 3, 4, &ids, 2, keys),
        pattern(3, "Walk", 1, 4, &ids, 3, bass),
        pattern(4, "Melody", 5, 4, &ids, 4, melody),
    ];

    let tracks = vec![track("Drums", 0, 1), track("Keys", 3, 2), track("Bass", 1, 3), track("Bell", 5, 4)];
    let mut id = 0;
    let mut clips = clips_on(0, &mut id, &[(1, 2, 14)]);
    clips.extend(clips_on(1, &mut id, &[(2, 0, 4), (2, 4, 4), (2, 8, 4), (2, 12, 4)]));
    clips.extend(clips_on(2, &mut id, &[(3, 2, 4), (3, 6, 4), (3, 10, 4)]));
    clips.extend(clips_on(3, &mut id, &[(4, 6, 4), (4, 10, 4)]));

    let mut p = base_project("Rainy Window", 82.0, 0.3, channels, patterns, tracks, clips);
    add_delay(&mut p, 4, 6, 0.4, 0.3);
    add_reverb_return(&mut p, &[(1, 0.1), (2, 0.32), (4, 0.4)]);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_builds_a_consistent_project() {
        for t in ProjectTemplate::ALL {
            let p = t.build();
            assert!(!p.channels.is_empty(), "{}", t.name());
            assert!(!p.patterns.is_empty(), "{}", t.name());
            for clip in &p.clips {
                assert!(clip.track_index < p.tracks.len(), "{}: clip on a missing track", t.name());
                if let ClipKind::Pattern { pattern_id } = clip.kind {
                    assert!(p.pattern_by_id(pattern_id).is_some(), "{}: clip of a missing pattern", t.name());
                }
            }
            for ch in &p.channels {
                assert!(ch.mixer_bus < p.mixer_buses.len());
            }
            // Survives a save / load round trip.
            let json = p.to_json_pretty().unwrap();
            assert_eq!(Project::from_json(&json).unwrap(), p);
        }
    }

    #[test]
    fn song_templates_have_notes_and_an_arrangement() {
        for t in [ProjectTemplate::Warehouse, ProjectTemplate::RainyWindow] {
            let p = t.build();
            assert!(p.patterns.iter().all(|pat| pat.notes.iter().any(|(_, n)| !n.is_empty())));
            assert!(p.song_length_ticks() >= BAR * 12);
        }
    }
}
