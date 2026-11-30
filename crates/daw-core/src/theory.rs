//! Music theory helpers and Piano Roll / Step Sequencer generators:
//! scales, chord stamps, Euclidean rhythms, arpeggiator, humanizer, and quantizer.

use crate::model::Note;
use serde::{Deserialize, Serialize};

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Formats a MIDI note number using standard scientific pitch (`60` = `"C4"`).
pub fn midi_note_name(pitch: u8) -> String {
    let name = NOTE_NAMES[usize::from(pitch % 12)];
    let octave = (i16::from(pitch) / 12) - 1;
    format!("{name}{octave}")
}

/// Formats a MIDI note number using FL Studio's octave convention (`60` = `"C5"`).
pub fn fl_note_name(pitch: u8) -> String {
    let name = NOTE_NAMES[usize::from(pitch % 12)];
    let octave = i16::from(pitch) / 12;
    format!("{name}{octave}")
}

/// Musical scales for piano roll highlighting and pitch snapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScaleKind {
    Major,
    NaturalMinor,
    HarmonicMinor,
    MelodicMinor,
    Dorian,
    Phrygian,
    Lydian,
    Mixolydian,
    PentatonicMajor,
    PentatonicMinor,
    Blues,
}

impl ScaleKind {
    pub const ALL: [ScaleKind; 11] = [
        ScaleKind::Major,
        ScaleKind::NaturalMinor,
        ScaleKind::HarmonicMinor,
        ScaleKind::MelodicMinor,
        ScaleKind::Dorian,
        ScaleKind::Phrygian,
        ScaleKind::Lydian,
        ScaleKind::Mixolydian,
        ScaleKind::PentatonicMajor,
        ScaleKind::PentatonicMinor,
        ScaleKind::Blues,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            ScaleKind::Major => "Major (Ionian)",
            ScaleKind::NaturalMinor => "Natural Minor (Aeolian)",
            ScaleKind::HarmonicMinor => "Harmonic Minor",
            ScaleKind::MelodicMinor => "Melodic Minor",
            ScaleKind::Dorian => "Dorian",
            ScaleKind::Phrygian => "Phrygian",
            ScaleKind::Lydian => "Lydian",
            ScaleKind::Mixolydian => "Mixolydian",
            ScaleKind::PentatonicMajor => "Major Pentatonic",
            ScaleKind::PentatonicMinor => "Minor Pentatonic",
            ScaleKind::Blues => "Blues",
        }
    }

    /// Semitone intervals from the root note within a single octave.
    pub const fn intervals(self) -> &'static [u8] {
        match self {
            ScaleKind::Major => &[0, 2, 4, 5, 7, 9, 11],
            ScaleKind::NaturalMinor => &[0, 2, 3, 5, 7, 8, 10],
            ScaleKind::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            ScaleKind::MelodicMinor => &[0, 2, 3, 5, 7, 9, 11],
            ScaleKind::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            ScaleKind::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            ScaleKind::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            ScaleKind::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            ScaleKind::PentatonicMajor => &[0, 2, 4, 7, 9],
            ScaleKind::PentatonicMinor => &[0, 3, 5, 7, 10],
            ScaleKind::Blues => &[0, 3, 5, 6, 7, 10],
        }
    }

    /// Returns true if `pitch` belongs to `scale` rooted at `root_pitch_class` (`0..12`).
    pub fn contains_pitch(self, root_pitch_class: u8, pitch: u8) -> bool {
        let pc = (pitch + 12 - (root_pitch_class % 12)) % 12;
        self.intervals().contains(&pc)
    }
}

/// Generates all MIDI pitches (`<= 127`) in `scale` starting at `root_pitch` across `octaves`.
pub fn scale_pitches(root_pitch: u8, scale: ScaleKind, octaves: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for oct in 0..octaves {
        let base = u16::from(root_pitch) + u16::from(oct) * 12;
        for &iv in scale.intervals() {
            let p = base + u16::from(iv);
            if p <= 127 {
                out.push(p as u8);
            }
        }
    }
    out
}

/// Snaps `pitch` (`0..=127`) to the nearest pitch belonging to `scale` rooted at `root_pitch_class`.
pub fn snap_pitch_to_scale(pitch: u8, root_pitch_class: u8, scale: ScaleKind) -> u8 {
    let p = pitch.min(127);
    if scale.contains_pitch(root_pitch_class, p) {
        return p;
    }
    for dist in 1_u8..=6 {
        if p + dist <= 127 && scale.contains_pitch(root_pitch_class, p + dist) {
            return p + dist;
        }
        if let Some(down) = p.checked_sub(dist) {
            if scale.contains_pitch(root_pitch_class, down) {
                return down;
            }
        }
    }
    p
}

/// Chord stamp intervals matching FL Studio's Piano Roll `Chords.map` stamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChordKind {
    Major,
    Minor,
    Maj7,
    Min7,
    Dom7,
    Sus2,
    Sus4,
    Dim,
    Aug,
    Add9,
}

impl ChordKind {
    pub const ALL: [ChordKind; 10] = [
        ChordKind::Major,
        ChordKind::Minor,
        ChordKind::Maj7,
        ChordKind::Min7,
        ChordKind::Dom7,
        ChordKind::Sus2,
        ChordKind::Sus4,
        ChordKind::Dim,
        ChordKind::Aug,
        ChordKind::Add9,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            ChordKind::Major => "Major",
            ChordKind::Minor => "Minor",
            ChordKind::Maj7 => "Maj7",
            ChordKind::Min7 => "Min7",
            ChordKind::Dom7 => "Dom7",
            ChordKind::Sus2 => "Sus2",
            ChordKind::Sus4 => "Sus4",
            ChordKind::Dim => "Dim",
            ChordKind::Aug => "Aug",
            ChordKind::Add9 => "Add9",
        }
    }

    pub const fn intervals(self) -> &'static [u8] {
        match self {
            ChordKind::Major => &[0, 4, 7],
            ChordKind::Minor => &[0, 3, 7],
            ChordKind::Maj7 => &[0, 4, 7, 11],
            ChordKind::Min7 => &[0, 3, 7, 10],
            ChordKind::Dom7 => &[0, 4, 7, 10],
            ChordKind::Sus2 => &[0, 2, 7],
            ChordKind::Sus4 => &[0, 5, 7],
            ChordKind::Dim => &[0, 3, 6],
            ChordKind::Aug => &[0, 4, 8],
            ChordKind::Add9 => &[0, 4, 7, 14],
        }
    }
}

/// Stamps a chord of `kind` at `start_tick` with `duration_ticks`, `root_pitch`, and `velocity`.
pub fn stamp_chord(
    start_tick: u32,
    duration_ticks: u32,
    root_pitch: u8,
    kind: ChordKind,
    velocity: u8,
) -> Vec<Note> {
    let vel = velocity.min(127);
    kind.intervals()
        .iter()
        .filter_map(|&iv| {
            let pitch = root_pitch.checked_add(iv).filter(|&p| p <= 127)?;
            Some(Note::with_velocity(start_tick, duration_ticks, pitch, vel))
        })
        .collect()
}

/// Generates a maximally even Euclidean rhythm of `pulses` hits over `steps` slots using
/// Bjorklund's algorithm, rotated forward (`rotate_right`) by `rotation` steps.
pub fn generate_euclidean_steps(pulses: usize, steps: usize, rotation: usize) -> Vec<bool> {
    if steps == 0 {
        return Vec::new();
    }
    let pulses = pulses.min(steps);
    if pulses == 0 {
        return vec![false; steps];
    }
    if pulses == steps {
        return vec![true; steps];
    }

    let mut groups: Vec<Vec<bool>> = (0..pulses).map(|_| vec![true]).collect();
    let mut remainder: Vec<Vec<bool>> = (0..(steps - pulses)).map(|_| vec![false]).collect();

    while remainder.len() > 1 {
        let pair_count = groups.len().min(remainder.len());
        let mut next_groups = Vec::with_capacity(pair_count);
        for i in 0..pair_count {
            let mut merged = std::mem::take(&mut groups[i]);
            merged.extend_from_slice(&remainder[i]);
            next_groups.push(merged);
        }

        let next_remainder = if groups.len() > pair_count {
            groups.drain(pair_count..).collect()
        } else {
            remainder.drain(pair_count..).collect()
        };

        groups = next_groups;
        remainder = next_remainder;
    }

    let mut pattern = Vec::with_capacity(steps);
    for g in groups {
        pattern.extend(g);
    }
    for r in remainder {
        pattern.extend(r);
    }

    if rotation > 0 {
        pattern.rotate_right(rotation % steps);
    }
    pattern
}

/// Direction mode for [`arpeggiate_notes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArpMode {
    Up,
    Down,
    UpDown,
    AsPlayed,
    Random,
}

/// Arpeggiates `notes` across their combined time span at `step_ticks` intervals over `octaves`.
pub fn arpeggiate_notes(
    notes: &[Note],
    step_ticks: u32,
    octaves: u8,
    mode: ArpMode,
) -> Vec<Note> {
    if notes.is_empty() || step_ticks == 0 || octaves == 0 {
        return Vec::new();
    }

    let min_start = notes.iter().map(|n| n.start_tick).min().unwrap_or(0);
    let max_end = notes
        .iter()
        .map(|n| n.start_tick.saturating_add(n.duration_ticks))
        .max()
        .unwrap_or(min_start)
        .max(min_start.saturating_add(step_ticks));

    let mut base: Vec<Note> = notes.to_vec();
    match mode {
        ArpMode::Up | ArpMode::UpDown => {
            base.sort_by_key(|n| (n.pitch, n.start_tick));
        }
        ArpMode::Down => {
            base.sort_by(|a, b| b.pitch.cmp(&a.pitch).then(a.start_tick.cmp(&b.start_tick)));
        }
        ArpMode::AsPlayed | ArpMode::Random => {
            base.sort_by_key(|n| (n.start_tick, n.pitch));
        }
    }

    let mut expanded = Vec::with_capacity(base.len() * usize::from(octaves));
    let oct_iter: Vec<u8> = match mode {
        ArpMode::Down => (0..octaves).rev().collect(),
        _ => (0..octaves).collect(),
    };

    for oct in oct_iter {
        for template in &base {
            if let Some(pitch) = template.pitch.checked_add(oct.saturating_mul(12)) {
                if pitch <= 127 {
                    let mut n = template.clone();
                    n.pitch = pitch;
                    expanded.push(n);
                }
            }
        }
    }

    if expanded.is_empty() {
        return Vec::new();
    }

    if mode == ArpMode::UpDown && expanded.len() > 2 {
        let mut back = expanded[1..expanded.len() - 1].to_vec();
        back.reverse();
        expanded.extend(back);
    }

    let mut rng_state = notes.iter().fold(0x9E37_79B9_7F4A_7C15_u64, |acc, n| {
        acc.wrapping_mul(6_364_136_223_846_793_005)
            ^ u64::from(n.pitch)
            ^ (u64::from(n.start_tick) << 16)
    });

    let mut out = Vec::new();
    let mut t = min_start;
    let mut idx = 0usize;
    while t < max_end {
        let pick = if mode == ArpMode::Random {
            rng_state = splitmix64_next(&mut rng_state);
            (rng_state as usize) % expanded.len()
        } else {
            idx % expanded.len()
        };

        let mut note = expanded[pick].clone();
        note.start_tick = t;
        note.duration_ticks = step_ticks.min(max_end - t).max(1);
        out.push(note);

        t = t.saturating_add(step_ticks);
        idx += 1;
    }

    out
}

/// Applies deterministic timing and velocity humanization to `notes` using `seed`.
pub fn humanize_notes(
    notes: &mut [Note],
    timing_jitter_ticks: u32,
    vel_jitter: u8,
    seed: u64,
) {
    if timing_jitter_ticks == 0 && vel_jitter == 0 {
        return;
    }

    let mut state = seed ^ 0xA076_1D64_78BD_642F;
    for note in notes.iter_mut() {
        if timing_jitter_ticks > 0 {
            let r = splitmix64_next(&mut state);
            let span = i64::from(timing_jitter_ticks) * 2 + 1;
            let offset = (r % (span as u64)) as i64 - i64::from(timing_jitter_ticks);
            let shifted = (i64::from(note.start_tick) + offset).max(0);
            note.start_tick = shifted.min(i64::from(u32::MAX)) as u32;
        }

        if vel_jitter > 0 {
            let r = splitmix64_next(&mut state);
            let span = i32::from(vel_jitter) * 2 + 1;
            let offset = (r % (span as u64)) as i32 - i32::from(vel_jitter);
            let vel = (i32::from(note.velocity) + offset).clamp(1, 127);
            note.velocity = vel as u8;
        }
    }
}

/// Quantizes note start ticks toward the nearest `grid_ticks` boundary by `strength` (`0.0..=1.0`).
pub fn quantize_notes(notes: &mut [Note], grid_ticks: u32, strength: f32) {
    if grid_ticks <= 1 {
        return;
    }
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }

    for note in notes.iter_mut() {
        let nearest = ((note.start_tick.saturating_add(grid_ticks / 2)) / grid_ticks) * grid_ticks;
        let delta = f64::from(nearest) - f64::from(note.start_tick);
        let quantized = (f64::from(note.start_tick) + delta * f64::from(strength))
            .round()
            .clamp(0.0, f64::from(u32::MAX));
        note.start_tick = quantized as u32;
    }
}

fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
