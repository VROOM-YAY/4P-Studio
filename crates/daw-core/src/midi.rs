//! Standard MIDI File (SMF) export and import.
//!
//! Export writes a format-1 file: a conductor track (tempo, 4/4, project title and timeline
//! markers) followed by one track per instrument channel. Import reads format 0/1 files and
//! returns every note merged into one list, rescaled to the project's PPQ.

use crate::model::{ClipKind, InstrumentConfig, Note, Pattern, Project};

/// What part of the project to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiExportScope {
    /// The playlist arrangement (pattern clips on unmuted tracks).
    Song,
    /// A single pattern, played once.
    Pattern(u32),
}

/// Error returned by [`import_midi_notes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MidiError {
    NotMidi,
    Truncated,
    SmpteTimeUnsupported,
    NoNotes,
}

impl std::fmt::Display for MidiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MidiError::NotMidi => "not a Standard MIDI File",
            MidiError::Truncated => "the MIDI file is truncated or damaged",
            MidiError::SmpteTimeUnsupported => "SMPTE-timed MIDI files are not supported",
            MidiError::NoNotes => "the MIDI file contains no notes",
        })
    }
}

impl std::error::Error for MidiError {}

#[derive(Debug, Clone, Copy)]
struct NoteSpan {
    start: u32,
    end: u32,
    pitch: u8,
    velocity: u8,
}

/// Renders the notes and active steps of one pattern channel row, starting at tick 0.
fn pattern_channel_spans(project: &Project, pattern: &Pattern, channel_id: u32, is_drums: bool, out: &mut Vec<NoteSpan>) {
    let step_ticks = (u32::from(project.ppq.max(4)) / 4).max(1);
    if let Some(steps) = pattern.steps_for_channel(channel_id) {
        let base: i16 = if is_drums { 36 } else { 60 };
        for (i, st) in steps.iter().take(pattern.step_count).enumerate() {
            if !st.active {
                continue;
            }
            let start = i as u32 * step_ticks;
            out.push(NoteSpan {
                start,
                end: start + (step_ticks * 85 / 100).max(1),
                pitch: (base + i16::from(st.pitch_offset)).clamp(0, 127) as u8,
                velocity: st.velocity.clamp(1, 127),
            });
        }
    }
    if let Some(notes) = pattern.notes_for_channel(channel_id) {
        for n in notes {
            out.push(NoteSpan {
                start: n.start_tick,
                end: n.start_tick + n.duration_ticks.max(1),
                pitch: n.pitch.min(127),
                velocity: n.velocity.clamp(1, 127),
            });
        }
    }
}

fn channel_spans(project: &Project, scope: MidiExportScope, channel_id: u32, is_drums: bool) -> Vec<NoteSpan> {
    let mut spans = Vec::new();
    match scope {
        MidiExportScope::Pattern(pid) => {
            if let Some(pat) = project.pattern_by_id(pid) {
                pattern_channel_spans(project, pat, channel_id, is_drums, &mut spans);
            }
        }
        MidiExportScope::Song => {
            let any_solo = project.tracks.iter().any(|t| t.solo);
            let mut one = Vec::new();
            for clip in &project.clips {
                let ClipKind::Pattern { pattern_id } = clip.kind else { continue };
                if clip.muted || clip.length_ticks == 0 {
                    continue;
                }
                if let Some(tr) = project.tracks.get(clip.track_index) {
                    if tr.muted || (any_solo && !tr.solo) {
                        continue;
                    }
                }
                let Some(pat) = project.pattern_by_id(pattern_id) else { continue };
                one.clear();
                pattern_channel_spans(project, pat, channel_id, is_drums, &mut one);
                if one.is_empty() {
                    continue;
                }
                // The pattern repeats for as long as the clip lasts.
                let pat_len = pat.length_ticks(project.ppq).max(1);
                let clip_end = clip.start_tick.saturating_add(clip.length_ticks);
                let mut loop_start = 0_u32;
                while loop_start < clip.length_ticks {
                    for s in &one {
                        let start = clip.start_tick + loop_start + s.start;
                        if s.start >= pat_len || start >= clip_end {
                            continue;
                        }
                        let end = (clip.start_tick + loop_start + s.end).min(clip_end).max(start + 1);
                        spans.push(NoteSpan { start, end, ..*s });
                    }
                    loop_start += pat_len;
                }
            }
        }
    }
    spans
}

fn write_vlq(out: &mut Vec<u8>, mut value: u32) {
    let mut buf = [0_u8; 5];
    let mut i = buf.len() - 1;
    buf[i] = (value & 0x7F) as u8;
    value >>= 7;
    while value > 0 {
        i -= 1;
        buf[i] = ((value & 0x7F) as u8) | 0x80;
        value >>= 7;
    }
    out.extend_from_slice(&buf[i..]);
}

fn write_meta_text(track: &mut Vec<u8>, delta: u32, kind: u8, text: &str) {
    let bytes = text.as_bytes();
    let bytes = &bytes[..bytes.len().min(0x0FFF_FFFF)];
    write_vlq(track, delta);
    track.extend_from_slice(&[0xFF, kind]);
    write_vlq(track, bytes.len() as u32);
    track.extend_from_slice(bytes);
}

fn push_chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

/// Writes `project` (or one of its patterns) as a format-1 Standard MIDI File.
pub fn export_midi(project: &Project, scope: MidiExportScope) -> Vec<u8> {
    let ppq = project.ppq.clamp(1, 0x7FFF);
    let mut tracks: Vec<Vec<u8>> = Vec::new();

    // Conductor track: name, tempo, 4/4, markers.
    let mut conductor = Vec::new();
    write_meta_text(&mut conductor, 0, 0x03, &project.title);
    let bpm = if project.bpm.is_finite() { project.bpm.clamp(20.0, 400.0) } else { 120.0 };
    let us_per_beat = (60_000_000.0 / f64::from(bpm)).round() as u32;
    conductor.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03]);
    conductor.extend_from_slice(&us_per_beat.to_be_bytes()[1..]);
    conductor.extend_from_slice(&[0x00, 0xFF, 0x58, 0x04, 0x04, 0x02, 0x18, 0x08]);
    if scope == MidiExportScope::Song {
        let mut markers: Vec<_> = project.markers.iter().collect();
        markers.sort_by_key(|m| m.tick);
        let mut last = 0_u32;
        for m in markers {
            write_meta_text(&mut conductor, m.tick.saturating_sub(last), 0x06, &m.name);
            last = m.tick;
        }
    }
    conductor.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);
    tracks.push(conductor);

    let mut next_melodic = 0_u8;
    for ch in &project.channels {
        let is_drums = matches!(ch.instrument, InstrumentConfig::DrumKit(_));
        let midi_ch = if is_drums {
            9
        } else {
            let c = next_melodic;
            next_melodic = (next_melodic + 1) % 15;
            if c >= 9 { c + 1 } else { c }
        };
        let spans = channel_spans(project, scope, ch.id, is_drums);
        if spans.is_empty() {
            continue;
        }
        // (tick, is_on, pitch, velocity); offs sort before ons at the same tick.
        let mut events: Vec<(u32, bool, u8, u8)> = Vec::with_capacity(spans.len() * 2);
        for s in &spans {
            events.push((s.start, true, s.pitch, s.velocity));
            events.push((s.end, false, s.pitch, 0));
        }
        events.sort_unstable_by_key(|e| (e.0, e.1, e.2));

        let mut trk = Vec::with_capacity(events.len() * 4 + 32);
        write_meta_text(&mut trk, 0, 0x03, &ch.name);
        let mut last = 0_u32;
        for (tick, on, pitch, vel) in events {
            write_vlq(&mut trk, tick - last);
            last = tick;
            if on {
                trk.extend_from_slice(&[0x90 | midi_ch, pitch, vel]);
            } else {
                trk.extend_from_slice(&[0x80 | midi_ch, pitch, 0x40]);
            }
        }
        trk.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);
        tracks.push(trk);
    }

    let mut out = Vec::new();
    let mut header = Vec::with_capacity(6);
    header.extend_from_slice(&1_u16.to_be_bytes());
    header.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    header.extend_from_slice(&ppq.to_be_bytes());
    push_chunk(&mut out, b"MThd", &header);
    for t in &tracks {
        push_chunk(&mut out, b"MTrk", t);
    }
    out
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Result<u8, MidiError> {
        let b = *self.data.get(self.pos).ok_or(MidiError::Truncated)?;
        self.pos += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&[u8], MidiError> {
        let end = self.pos.checked_add(n).ok_or(MidiError::Truncated)?;
        let s = self.data.get(self.pos..end).ok_or(MidiError::Truncated)?;
        self.pos = end;
        Ok(s)
    }

    fn vlq(&mut self) -> Result<u32, MidiError> {
        let mut v = 0_u32;
        for _ in 0..4 {
            let b = self.u8()?;
            v = (v << 7) | u32::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(MidiError::Truncated)
    }
}

/// Reads every note of a format 0/1 Standard MIDI File, rescaled to `target_ppq`, sorted by start.
pub fn import_midi_notes(bytes: &[u8], target_ppq: u16) -> Result<Vec<Note>, MidiError> {
    if bytes.len() < 14 || &bytes[..4] != b"MThd" {
        return Err(MidiError::NotMidi);
    }
    let mut r = Reader { data: bytes, pos: 4 };
    let hlen = u32::from_be_bytes(r.take(4)?.try_into().unwrap_or([0; 4])) as usize;
    let header = r.take(hlen)?;
    if header.len() < 6 {
        return Err(MidiError::Truncated);
    }
    let division = u16::from_be_bytes([header[4], header[5]]);
    if division & 0x8000 != 0 {
        return Err(MidiError::SmpteTimeUnsupported);
    }
    let src_ppq = u64::from(division.max(1));
    let dst_ppq = u64::from(target_ppq.max(1));
    let scale = |t: u64| -> u32 { ((t * dst_ppq + src_ppq / 2) / src_ppq).min(u64::from(u32::MAX)) as u32 };

    let mut notes = Vec::new();
    while r.pos + 8 <= bytes.len() {
        let id: [u8; 4] = r.take(4)?.try_into().unwrap_or([0; 4]);
        let len = u32::from_be_bytes(r.take(4)?.try_into().unwrap_or([0; 4])) as usize;
        let chunk = r.take(len.min(bytes.len() - r.pos))?;
        if &id != b"MTrk" {
            continue;
        }
        let mut t = Reader { data: chunk, pos: 0 };
        let mut tick = 0_u64;
        let mut status = 0_u8;
        // Open notes per (channel, pitch): stack of (start tick, velocity).
        let mut open: Vec<Vec<(u64, u8)>> = vec![Vec::new(); 16 * 128];
        while t.pos < chunk.len() {
            let Ok(delta) = t.vlq() else { break };
            tick += u64::from(delta);
            let Ok(mut b) = t.u8() else { break };
            if b == 0xFF {
                let Ok(_kind) = t.u8() else { break };
                let Ok(len) = t.vlq() else { break };
                if t.take(len as usize).is_err() {
                    break;
                }
                continue;
            }
            if b == 0xF0 || b == 0xF7 {
                let Ok(len) = t.vlq() else { break };
                if t.take(len as usize).is_err() {
                    break;
                }
                continue;
            }
            let first_data = if b & 0x80 != 0 {
                status = b;
                None
            } else {
                // Running status: this byte is already the first data byte.
                Some(std::mem::replace(&mut b, status))
            };
            if status & 0x80 == 0 {
                break;
            }
            let kind = status & 0xF0;
            let chan = usize::from(status & 0x0F);
            let data_len = if kind == 0xC0 || kind == 0xD0 { 1 } else { 2 };
            let d1 = match first_data {
                Some(d) => d,
                None => match t.u8() {
                    Ok(d) => d,
                    Err(_) => break,
                },
            };
            let d2 = if data_len == 2 {
                match t.u8() {
                    Ok(d) => d,
                    Err(_) => break,
                }
            } else {
                0
            };
            let pitch = d1 & 0x7F;
            let slot = chan * 128 + usize::from(pitch);
            match kind {
                0x90 if d2 > 0 => open[slot].push((tick, d2 & 0x7F)),
                0x80 | 0x90 => {
                    if !open[slot].is_empty() {
                        let (start, vel) = open[slot].remove(0);
                        notes.push(make_note(scale(start), scale(tick), pitch, vel));
                    }
                }
                _ => {}
            }
        }
        // Notes never released end where the track ends.
        for (slot, stack) in open.iter().enumerate() {
            for &(start, vel) in stack {
                notes.push(make_note(scale(start), scale(tick.max(start + 1)), (slot % 128) as u8, vel));
            }
        }
    }
    if notes.is_empty() {
        return Err(MidiError::NoNotes);
    }
    notes.sort_by_key(|n| (n.start_tick, n.pitch));
    Ok(notes)
}

fn make_note(start: u32, end: u32, pitch: u8, velocity: u8) -> Note {
    Note::with_velocity(start, end.saturating_sub(start).max(1), pitch, velocity.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Project;

    #[test]
    fn vlq_round_trips() {
        for v in [0_u32, 0x7F, 0x80, 0x3FFF, 0x4000, 0x0FFF_FFFF] {
            let mut buf = Vec::new();
            write_vlq(&mut buf, v);
            let mut r = Reader { data: &buf, pos: 0 };
            assert_eq!(r.vlq().unwrap(), v);
        }
    }

    #[test]
    fn exported_pattern_imports_back_with_same_notes() {
        let mut project = Project::new_empty();
        let ch = project.channels[0].id;
        let pid = project.patterns[0].id;
        let ppq = project.ppq;
        {
            let pat = &mut project.patterns[0];
            pat.ensure_channel_rows(ch);
            for row in &mut pat.steps {
                row.1.iter_mut().for_each(|s| s.active = false);
            }
            let notes = pat.notes_for_channel_mut(ch).unwrap();
            notes.clear();
            notes.push(Note::with_velocity(0, u32::from(ppq), 60, 100));
            notes.push(Note::with_velocity(u32::from(ppq), u32::from(ppq) / 2, 64, 90));
        }
        let bytes = export_midi(&project, MidiExportScope::Pattern(pid));
        assert_eq!(&bytes[..4], b"MThd");
        let back = import_midi_notes(&bytes, ppq).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!((back[0].start_tick, back[0].duration_ticks, back[0].pitch, back[0].velocity), (0, u32::from(ppq), 60, 100));
        assert_eq!((back[1].start_tick, back[1].pitch, back[1].velocity), (u32::from(ppq), 64, 90));
    }

    #[test]
    fn import_rescales_ppq_and_handles_running_status() {
        // Format 0, 480 PPQ, one track using running status and note-on velocity 0 as note-off.
        let trk: Vec<u8> = vec![
            0x00, 0x90, 60, 100, // C4 on
            0x83, 0x60, 60, 0, // +480: running-status note-on vel 0 = off
            0x00, 64, 80, // E4 on (running status)
            0x81, 0x70, 0x80, 64, 0, // +240: E4 off
            0x00, 0xFF, 0x2F, 0x00,
        ];
        let mut bytes = b"MThd".to_vec();
        bytes.extend_from_slice(&6_u32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 1, 0x01, 0xE0]);
        bytes.extend_from_slice(b"MTrk");
        bytes.extend_from_slice(&(trk.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&trk);
        let notes = import_midi_notes(&bytes, 96).unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!((notes[0].start_tick, notes[0].duration_ticks, notes[0].pitch), (0, 96, 60));
        assert_eq!((notes[1].start_tick, notes[1].duration_ticks, notes[1].pitch), (96, 48, 64));
    }

    #[test]
    fn rejects_non_midi() {
        assert_eq!(import_midi_notes(b"RIFF....WAVEfmt ", 96), Err(MidiError::NotMidi));
    }
}
