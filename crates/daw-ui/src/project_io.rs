//! Project file handling (new / open / save / import), undo-redo entry points and the small
//! settings file that remembers recent projects between sessions.

use crate::state::{PendingAction, StudioState, UiAudioAction};
use daw_core::{export_midi, import_midi_notes, MidiExportScope, Project, ProjectTemplate, UndoStack};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Shown when an edit, undo or redo is attempted while the transport plays.
pub const PLAYBACK_LOCK_MESSAGE: &str = "Editing is locked while playing. Stop playback (Space) to make changes, undo or redo.";

/// Preferences kept in `settings.json` in the per-user settings folder (see `settings_path`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub recent_projects: Vec<PathBuf>,
    pub browser_open: bool,
    pub dock_open: bool,
    pub dock_height: f32,
    pub metronome: bool,
    /// Block edits while the transport plays (off by default: edit live).
    pub lock_while_playing: bool,
    /// Accent colour picked from the File menu; `None` keeps the theme's own.
    pub accent: Option<[u8; 3]>,
    /// The first-launch welcome has been shown.
    pub welcomed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recent_projects: Vec::new(),
            browser_open: true,
            dock_open: true,
            dock_height: 360.0,
            metronome: false,
            lock_while_playing: false,
            accent: None,
            welcomed: false,
        }
    }
}

/// `%APPDATA%\4P Studio` on Windows, `~/Library/Application Support/4P Studio` on macOS,
/// `$XDG_CONFIG_HOME/4P Studio` (usually `~/.config`) on Linux.
fn settings_path() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library").join("Application Support")
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?
    };
    Some(base.join("4P Studio").join("settings.json"))
}

pub fn load_settings() -> Settings {
    settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|txt| serde_json::from_str::<Settings>(&txt).ok())
        .map(|mut s| {
            s.recent_projects.retain(|p| p.is_file());
            s
        })
        .unwrap_or_default()
}

pub fn save_settings(settings: &Settings) {
    let Some(path) = settings_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(path, json);
    }
}

pub fn perform_undo(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    if undo.is_locked() {
        state.status_message = PLAYBACK_LOCK_MESSAGE.to_string();
        return;
    }
    if let Ok(Some(prev)) = undo.undo(project) {
        *project = prev;
        state.ensure_valid_selection(project);
        state.sync_project_audio_assets(project);
        state.mark_mutated();
        state.status_message = "Undid last edit".to_string();
    }
}

pub fn perform_redo(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    if undo.is_locked() {
        state.status_message = PLAYBACK_LOCK_MESSAGE.to_string();
        return;
    }
    if let Ok(Some(next)) = undo.redo(project) {
        *project = next;
        state.ensure_valid_selection(project);
        state.sync_project_audio_assets(project);
        state.mark_mutated();
        state.status_message = "Redid edit".to_string();
    }
}

/// Points every selection at the freshly loaded project and resets the transport.
fn after_project_replaced(project: &Project, undo: &mut UndoStack, state: &mut StudioState) {
    undo.clear();
    state.project_replaced = true;
    state.gesture_snapshot = None;
    state.active_pattern_id = project.patterns.first().map(|p| p.id).unwrap_or(1);
    state.selected_channel_id = project.channels.first().map(|c| c.id).unwrap_or(1);
    state.selected_track_idx = 0;
    state.selected_bus_idx = project.channels.first().map(|c| c.mixer_bus).unwrap_or(1);
    state.selected_clip_id = None;
    state.selected_fx_slot_id = None;
    state.pr_selection.clear();
    state.pr_drag = None;
    state.pr_needs_initial_scroll = true;
    state.auditions.clear();
    state.held_key = None;
    state.rec_held.clear();
    state.push_action(UiAudioAction::Stop);
    state.push_action(UiAudioAction::StopAllNotes);
    state.push_action(UiAudioAction::SetActivePattern(state.active_pattern_id));
    state.push_action(UiAudioAction::SetBpm(project.bpm));
    state.push_action(UiAudioAction::SetSwing(project.swing));
    state.push_action(UiAudioAction::SetTransportMode(project.transport_mode));
    state.sync_project_audio_assets(project);
    state.project_dirty_audio = true;
    state.unsaved_changes = false;
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("project.json")
}

pub fn new_project(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    *project = Project::new_empty();
    state.project_path = None;
    after_project_replaced(project, undo, state);
    state.status_message = "New project".to_string();
}

/// Replaces the project with one of the "New project" templates.
pub fn load_template(template: ProjectTemplate, project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    *project = template.build();
    state.project_path = None;
    after_project_replaced(project, undo, state);
    state.toast(match template {
        ProjectTemplate::Blank => "New project".to_string(),
        _ => format!("Loaded {}. Press Space to play", template.name()),
    });
}

pub fn load_demo(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    *project = Project::demo_studio_beat();
    state.project_path = None;
    after_project_replaced(project, undo, state);
    state.status_message = "Loaded the demo song".to_string();
}

pub fn open_project_path(path: &Path, project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    match std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|txt| Project::from_json(&txt).map_err(|e| e.to_string()))
    {
        Ok(loaded) => {
            *project = loaded;
            state.project_path = Some(path.to_path_buf());
            state.remember_recent(path);
            after_project_replaced(project, undo, state);
            state.status_message = format!("Opened '{}'", file_name(path));
        }
        Err(err) => {
            state.recent_projects.retain(|p| p != path);
            state.status_message = format!("Could not open '{}': {err}", file_name(path));
        }
    }
}

fn open_project_dialog(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    if let Some(path) = rfd::FileDialog::new()
        .add_filter("4P Studio Project", &["json"])
        .pick_file()
    {
        open_project_path(&path, project, undo, state);
    }
}

fn write_project(path: &Path, project: &Project, state: &mut StudioState) -> bool {
    match project
        .to_json_pretty()
        .map_err(|e| e.to_string())
        .and_then(|json| std::fs::write(path, json).map_err(|e| e.to_string()))
    {
        Ok(()) => {
            state.project_path = Some(path.to_path_buf());
            state.remember_recent(path);
            state.unsaved_changes = false;
            state.status_message = format!("Saved '{}'", file_name(path));
            true
        }
        Err(err) => {
            state.status_message = format!("Save failed: {err}");
            false
        }
    }
}

/// Saves to the project's file, asking for a location the first time. Returns false when the
/// user cancelled or the write failed.
pub fn save_project(project: &Project, state: &mut StudioState) -> bool {
    match state.project_path.clone() {
        Some(path) => write_project(&path, project, state),
        None => save_project_as(project, state),
    }
}

pub fn save_project_as(project: &Project, state: &mut StudioState) -> bool {
    let suggested = format!("{}.json", state.project_display_name(project));
    let mut dialog = rfd::FileDialog::new()
        .add_filter("4P Studio Project", &["json"])
        .set_file_name(suggested);
    if let Some(dir) = state.project_path.as_deref().and_then(Path::parent) {
        dialog = dialog.set_directory(dir);
    }
    match dialog.save_file() {
        Some(path) => {
            let path = if path.extension().is_none() { path.with_extension("json") } else { path };
            write_project(&path, project, state)
        }
        None => false,
    }
}

fn import_fl_dialog(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("FL Studio project / score", &["flp", "fsc"])
        .pick_file()
    else {
        return;
    };
    import_fl_path(&path, project, undo, state);
}

/// Imports a `.flp` project (replaces the current one) or a `.fsc` score (into the selected
/// instrument of the current pattern).
pub fn import_fl_path(path: &Path, project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    let replaces_project = !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fsc"));
    match state.import_fl_file(path, project, undo) {
        Ok(()) => {
            if replaces_project {
                let message = std::mem::take(&mut state.status_message);
                state.project_path = None;
                after_project_replaced(project, undo, state);
                state.unsaved_changes = true;
                state.status_message = message;
            }
        }
        Err(err) => state.status_message = err,
    }
}

pub fn import_theme_dialog(state: &mut StudioState) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("FL Studio theme", &["flstheme"])
        .pick_file()
    else {
        return;
    };
    if let Err(err) = state.import_fl_theme_file(&path) {
        state.status_message = err;
    }
}

/// Runs `action` right away when nothing would be lost, otherwise parks it until the user
/// answers the "unsaved changes" question.
pub fn request_action(
    action: PendingAction,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
) {
    if state.unsaved_changes {
        state.pending_action = Some(action);
    } else {
        run_action(action, project, undo, state);
    }
}

pub fn run_action(
    action: PendingAction,
    project: &mut Project,
    undo: &mut UndoStack,
    state: &mut StudioState,
) {
    match action {
        PendingAction::NewProject => new_project(project, undo, state),
        PendingAction::LoadDemo => load_demo(project, undo, state),
        PendingAction::OpenDialog => open_project_dialog(project, undo, state),
        PendingAction::OpenPath(path) => open_project_path(&path, project, undo, state),
        PendingAction::ImportFl => import_fl_dialog(project, undo, state),
        PendingAction::Quit => state.quit_confirmed = true,
        PendingAction::NewFromTemplate(t) => load_template(t, project, undo, state),
    }
}

/// Writes the arrangement (or the current pattern when the playlist has no pattern clips) as a
/// Standard MIDI File chosen through a save dialog.
pub fn export_midi_dialog(project: &Project, state: &mut StudioState) {
    let has_song = project
        .clips
        .iter()
        .any(|c| matches!(c.kind, daw_core::ClipKind::Pattern { .. }));
    let scope = if has_song {
        MidiExportScope::Song
    } else {
        MidiExportScope::Pattern(state.active_pattern_id)
    };
    let Some(path) = rfd::FileDialog::new()
        .add_filter("MIDI file", &["mid", "midi"])
        .set_file_name(format!("{}.mid", state.project_display_name(project)))
        .save_file()
    else {
        return;
    };
    let path = if path.extension().is_none() { path.with_extension("mid") } else { path };
    match std::fs::write(&path, export_midi(project, scope)) {
        Ok(()) => {
            let what = if has_song { "song" } else { "pattern" };
            state.status_message = format!("Exported the {what} to '{}'", file_name(&path));
        }
        Err(err) => state.status_message = format!("MIDI export failed: {err}"),
    }
}

/// Imports every note of a MIDI file into the selected instrument of the current pattern.
pub fn import_midi_path(path: &Path, project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    let notes = match std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| import_midi_notes(&b, project.ppq).map_err(|e| e.to_string()))
    {
        Ok(n) => n,
        Err(err) => {
            state.status_message = format!("MIDI import failed: {err}");
            return;
        }
    };
    let before = project.clone();
    let ch_id = state.selected_channel_id;
    let count = notes.len();
    if let Some(pat) = state.active_pattern_mut(project) {
        pat.ensure_channel_rows(ch_id);
        if let Some(dst) = pat.notes_for_channel_mut(ch_id) {
            *dst = notes;
        }
    }
    state.pr_selection.clear();
    let ch_name = project.channel_by_id(ch_id).map(|c| c.name.clone()).unwrap_or_default();
    state.status_message = format!("Imported {count} notes from '{}' into {ch_name}", file_name(path));
    state.commit_if_changed(undo, &before, project);
}

pub fn import_midi_dialog(project: &mut Project, undo: &mut UndoStack, state: &mut StudioState) {
    if let Some(path) = rfd::FileDialog::new().add_filter("MIDI file", &["mid", "midi"]).pick_file() {
        import_midi_path(&path, project, undo, state);
    }
}
