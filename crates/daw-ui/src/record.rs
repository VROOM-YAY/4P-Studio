//! Live recording (Loopwave style): arm with the record button or R, press play and play the
//! computer keyboard. Each note lands in the pattern under the playhead, quantized to the grid.

use crate::state::{RecordingNote, StudioState};
use daw_core::{ClipKind, Note, PlaylistClip, Project, TransportMode, UndoStack};

/// Where a recorded note goes: the pattern and the tick inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordTarget {
    pub pattern_id: u32,
    pub local_tick: u32,
    pub pattern_len: u32,
}

/// Arms or disarms recording. Arming also turns the typing keyboard on so notes can be played.
pub fn toggle_record(state: &mut StudioState) {
    if !state.rec_armed && state.lock_while_playing {
        state.toast("Recording needs live editing: turn off File > Lock editing while playing");
        return;
    }
    state.rec_armed = !state.rec_armed;
    if state.rec_armed {
        state.typing_keys = true;
        state.toast("Recording armed: press Space and play A W S E D F G H J K");
    } else {
        state.rec_held.clear();
        state.toast("Recording off");
    }
}

/// Finds (or, in Song mode, creates) the pattern under the playhead for a note at `abs_tick`.
pub fn find_target(project: &mut Project, state: &mut StudioState, abs_tick: u32) -> Option<RecordTarget> {
    let ppq = project.ppq.max(1);
    let bar = u32::from(ppq) * 4;
    match project.transport_mode {
        TransportMode::Pattern => {
            let pat = project.pattern_by_id(state.active_pattern_id)?;
            let len = pat.length_ticks(ppq).max(1);
            Some(RecordTarget {
                pattern_id: pat.id,
                local_tick: abs_tick % len,
                pattern_len: len,
            })
        }
        TransportMode::Song => {
            let covers = |c: &PlaylistClip| {
                !c.muted && c.start_tick <= abs_tick && abs_tick < c.start_tick.saturating_add(c.length_ticks)
            };
            let pattern_of = |c: &PlaylistClip| match c.kind {
                ClipKind::Pattern { pattern_id } => Some(pattern_id),
                _ => None,
            };
            // Prefer a clip of the pattern being edited, then one on the selected track.
            let hit = project
                .clips
                .iter()
                .filter(|c| covers(c))
                .filter_map(|c| pattern_of(c).map(|p| (c, p)))
                .min_by_key(|(c, p)| {
                    (*p != state.active_pattern_id, c.track_index != state.selected_track_idx)
                })
                .map(|(c, p)| (c.start_tick, p));
            let (clip_start, pattern_id) = match hit {
                Some(found) => found,
                None => {
                    // No clip here yet: drop one of the current pattern at this bar.
                    let pat = project.pattern_by_id(state.active_pattern_id)?;
                    let len = pat.length_ticks(ppq).max(1);
                    let start = abs_tick / bar * bar;
                    let id = project.clips.iter().map(|c| c.id).max().unwrap_or(0) + 1;
                    let track_index = state.selected_track_idx.min(project.tracks.len().saturating_sub(1));
                    project.clips.push(PlaylistClip {
                        id,
                        track_index,
                        start_tick: start,
                        length_ticks: len.div_ceil(bar).max(1) * bar,
                        kind: ClipKind::Pattern { pattern_id: pat.id },
                        muted: false,
                    });
                    state.selected_clip_id = Some(id);
                    (start, state.active_pattern_id)
                }
            };
            let len = project.pattern_by_id(pattern_id)?.length_ticks(ppq).max(1);
            Some(RecordTarget {
                pattern_id,
                local_tick: (abs_tick - clip_start) % len,
                pattern_len: len,
            })
        }
    }
}

/// Writes one recorded note. `end_ticks` is the playhead when the key came up.
pub fn commit_note(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState, rn: RecordingNote, end_ticks: f64) {
    let before = project.clone();
    let ppq = project.ppq.max(1);
    let grid = project.snap.ticks_per_snap(ppq).max(1);
    let start = rn.start_ticks.max(0.0).round() as u32;
    let Some(target) = find_target(project, state, start) else {
        return;
    };

    // Quantize the start to the nearest grid line (wrapping past the end back to the top).
    let mut local = ((target.local_tick + grid / 2) / grid) * grid;
    if local >= target.pattern_len {
        local = 0;
    }
    // Held length, rounded to the grid; a key released after the loop wrapped still counts.
    let mut held = end_ticks - rn.start_ticks;
    if held < 0.0 {
        held += f64::from(target.pattern_len);
    }
    let mut len = (((held / f64::from(grid)).round() as u32).max(1)) * grid;
    // Keep the note inside the pattern so recording never makes it longer.
    let room = target.pattern_len.saturating_sub(local).max(grid);
    len = len.min(room);

    let Some(pat) = project.patterns.iter_mut().find(|p| p.id == target.pattern_id) else {
        return;
    };
    pat.ensure_channel_rows(rn.channel_id);
    if let Some(notes) = pat.notes_for_channel_mut(rn.channel_id) {
        // Replace a note already sitting on the same key and grid line.
        notes.retain(|n| !(n.pitch == rn.pitch && n.start_tick == local));
        notes.push(Note::with_velocity(local, len, rn.pitch, rn.velocity));
        notes.sort_by_key(|n| (n.start_tick, n.pitch));
    }
    if state.active_pattern_id != target.pattern_id {
        state.active_pattern_id = target.pattern_id;
    }
    state.pr_selection.clear();
    state.commit_if_changed(undo, &before, project);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rn(pitch: u8, start: f64) -> RecordingNote {
        RecordingNote {
            key_id: 1,
            channel_id: 1,
            pitch,
            velocity: 100,
            start_ticks: start,
        }
    }

    #[test]
    fn pattern_mode_quantizes_into_the_active_pattern() {
        let mut project = Project::new_empty();
        project.transport_mode = TransportMode::Pattern;
        let mut undo = UndoStack::new();
        let mut state = StudioState::from_project(&project);
        // 16 steps of 24 ticks: a note at tick 50 snaps to 48, held ~one step.
        commit_note(&mut project, &mut undo, &mut state, rn(64, 50.0), 70.0);
        let notes = project.patterns[0].notes_for_channel(1).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].start_tick, notes[0].duration_ticks, notes[0].pitch), (48, 24, 64));
        assert!(undo.can_undo());
        // Pattern length did not grow.
        assert_eq!(project.patterns[0].length_ticks(project.ppq), 384);
    }

    #[test]
    fn song_mode_creates_a_clip_when_none_is_under_the_playhead() {
        let mut project = Project::new_empty();
        project.transport_mode = TransportMode::Song;
        let mut undo = UndoStack::new();
        let mut state = StudioState::from_project(&project);
        let bar = 384.0;
        commit_note(&mut project, &mut undo, &mut state, rn(60, bar * 2.0 + 30.0), bar * 2.0 + 60.0);
        assert_eq!(project.clips.len(), 1);
        assert_eq!(project.clips[0].start_tick, 384 * 2);
        let notes = project.patterns[0].notes_for_channel(1).unwrap();
        assert_eq!(notes[0].start_tick, 24);
    }
}
