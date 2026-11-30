//! Unlimited project snapshot undo/redo history.
//!
//! Every entry is the project's JSON, deflate-compressed, so the history has no fixed cap:
//! a typical snapshot shrinks to a few kilobytes and thousands of steps stay cheap.
//! The stack can be locked (while the transport plays) so nothing is recorded, undone or redone.

use crate::model::Project;
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec;

/// Deflate level used for snapshots: fast enough to run on every edit, still ~10x smaller.
const COMPRESSION_LEVEL: u8 = 3;

/// Error produced while recording or restoring a snapshot.
#[derive(Debug)]
pub enum UndoError {
    Json(serde_json::Error),
    Corrupt,
}

impl std::fmt::Display for UndoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UndoError::Json(e) => write!(f, "snapshot JSON error: {e}"),
            UndoError::Corrupt => write!(f, "snapshot data is corrupt"),
        }
    }
}

impl std::error::Error for UndoError {}

impl From<serde_json::Error> for UndoError {
    fn from(e: serde_json::Error) -> Self {
        UndoError::Json(e)
    }
}

/// One compressed project snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot(Box<[u8]>);

impl Snapshot {
    fn capture(project: &Project) -> Result<Self, UndoError> {
        let json = serde_json::to_vec(project)?;
        Ok(Self(compress_to_vec(&json, COMPRESSION_LEVEL).into_boxed_slice()))
    }

    fn restore(&self) -> Result<Project, UndoError> {
        let json = decompress_to_vec(&self.0).map_err(|_| UndoError::Corrupt)?;
        Ok(serde_json::from_slice(&json)?)
    }
}

/// Unlimited undo/redo history of compressed project snapshots.
#[derive(Debug, Default, Clone)]
pub struct UndoStack {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    locked: bool,
}

impl UndoStack {
    pub fn new() -> Self {
        Self::default()
    }

    /// While locked (e.g. during playback) edits are not recorded and undo/redo do nothing.
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn can_undo(&self) -> bool {
        !self.locked && !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.locked && !self.redo.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Total compressed bytes held by the history.
    pub fn memory_bytes(&self) -> usize {
        self.undo.iter().chain(&self.redo).map(|s| s.0.len()).sum()
    }

    /// Drops all history. Allowed even while locked (used when a project is replaced).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Captures a snapshot of `project` before an edit and clears the redo stack.
    /// There is no entry limit. Ignored while locked; a snapshot identical to the
    /// latest one is not stored twice.
    pub fn push_snapshot(&mut self, project: &Project) -> Result<(), UndoError> {
        if self.locked {
            return Ok(());
        }
        let snap = Snapshot::capture(project)?;
        if self.undo.last() != Some(&snap) {
            self.undo.push(snap);
        }
        self.redo.clear();
        Ok(())
    }

    /// Pops the previous snapshot and pushes `current` onto the redo stack.
    /// Returns `Ok(None)` when there is nothing to undo or the stack is locked.
    pub fn undo(&mut self, current: &Project) -> Result<Option<Project>, UndoError> {
        if self.locked {
            return Ok(None);
        }
        let Some(prev) = self.undo.last() else {
            return Ok(None);
        };
        let prev_project = prev.restore()?;
        let current_snap = Snapshot::capture(current)?;
        self.undo.pop();
        self.redo.push(current_snap);
        Ok(Some(prev_project))
    }

    /// Pops the next redo snapshot and pushes `current` onto the undo stack.
    /// Returns `Ok(None)` when there is nothing to redo or the stack is locked.
    pub fn redo(&mut self, current: &Project) -> Result<Option<Project>, UndoError> {
        if self.locked {
            return Ok(None);
        }
        let Some(next) = self.redo.last() else {
            return Ok(None);
        };
        let next_project = next.restore()?;
        let current_snap = Snapshot::capture(current)?;
        self.redo.pop();
        self.undo.push(current_snap);
        Ok(Some(next_project))
    }
}
