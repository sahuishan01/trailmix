//! File-operation jobs: each runs on a worker thread and talks to the UI through `Msg`s.

use crate::app::Msg;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use trailmix_core::ops::{self, Conflict, Ctl, OpError, Progress, Resolution, TrashBackend, Undo, Undos};

pub type JobId = u64;
pub type Trash = Arc<dyn TrashBackend + Send + Sync>;

pub enum JobKind {
    Paste { sources: Vec<PathBuf>, dest: PathBuf, cut: bool },
    Trash(Vec<PathBuf>),
    NewFolder { parent: PathBuf },
    Rename { path: PathBuf, new_name: String },
    Undo(Undos),
}

impl JobKind {
    pub fn label(&self) -> String {
        let n = |v: &[PathBuf]| if v.len() == 1 { v[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { format!("{} items", v.len()) };
        match self {
            JobKind::Paste { sources, cut: true, .. } => format!("Moving {}", n(sources)),
            JobKind::Paste { sources, cut: false, .. } => format!("Copying {}", n(sources)),
            JobKind::Trash(p) => format!("Deleting {}", n(p)),
            JobKind::NewFolder { .. } => "Creating folder".into(),
            JobKind::Rename { .. } => "Renaming".into(),
            JobKind::Undo(_) => "Undoing".into(),
        }
    }
}

/// What a finished job tells the UI.
pub struct Outcome {
    /// Steps that undo what was done (also for a job that failed or was cancelled part-way).
    pub undos: Undos,
    /// Folders whose contents changed, so tabs showing them should refresh.
    pub dirs: Vec<PathBuf>,
    /// A new item to select and rename.
    pub reveal: Option<PathBuf>,
    pub error: Option<String>,
}

/// A running job as the UI sees it.
pub struct JobState {
    pub id: JobId,
    pub label: String,
    pub progress: Progress,
    pub cancel: Arc<AtomicBool>,
    pub is_undo: bool,
}

/// A name clash waiting for the user. The worker is blocked on `reply` until it is answered.
pub struct PendingConflict {
    pub job: JobId,
    pub existing: PathBuf,
    pub reply: Sender<(Resolution, bool)>,
}

fn parents(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = paths.iter().filter_map(|p| p.parent().map(PathBuf::from)).collect();
    v.sort();
    v.dedup();
    v
}

fn fail(e: OpError) -> Option<String> {
    match e {
        OpError::Cancelled => None,
        other => Some(other.to_string()),
    }
}

/// The job body. `waker` is poked after every message.
pub fn run(id: JobId, kind: JobKind, cancel: Arc<AtomicBool>, trash: Trash, tx: Sender<Msg>, waker: Arc<dyn Fn() + Send + Sync>) {
    let send = |m: Msg| {
        let _ = tx.send(m);
        waker();
    };
    let out = match kind {
        JobKind::Paste { sources, dest, cut } => {
            let sticky: Mutex<Option<Resolution>> = Mutex::new(None);
            let mut progress = |p: &Progress| send(Msg::JobProgress { job: id, progress: p.clone() });
            let mut resolve = |c: &Conflict| {
                if let Some(r) = *sticky.lock().unwrap() {
                    return r;
                }
                let (reply, answer) = channel();
                send(Msg::JobConflict(PendingConflict { job: id, existing: c.existing.to_path_buf(), reply }));
                // A dropped window or a cancelled job answers Cancel.
                let (r, all) = answer.recv().unwrap_or((Resolution::Cancel, false));
                if all && r != Resolution::Cancel {
                    *sticky.lock().unwrap() = Some(r);
                }
                r
            };
            let mut ctl = Ctl { cancel: &cancel, trash: trash.as_ref(), progress: &mut progress, resolve: &mut resolve };
            let result = if cut { ops::move_into(&sources, &dest, &mut ctl) } else { ops::copy_into(&sources, &dest, &mut ctl) };
            let mut dirs = vec![dest];
            if cut {
                dirs.extend(parents(&sources));
            }
            match result {
                Ok(undos) => Outcome { undos, dirs, reveal: None, error: None },
                Err((undos, e)) => Outcome { undos, dirs, reveal: None, error: fail(e) },
            }
        }
        JobKind::Trash(paths) => {
            let dirs = parents(&paths);
            match ops::trash_all(&paths, trash.as_ref(), &cancel) {
                Ok(undos) => Outcome { undos, dirs, reveal: None, error: None },
                Err((undos, e)) => Outcome { undos, dirs, reveal: None, error: fail(e) },
            }
        }
        JobKind::NewFolder { parent } => match ops::create_dir(&parent, "New folder") {
            Ok((path, undo)) => Outcome { undos: vec![undo], dirs: vec![parent], reveal: Some(path), error: None },
            Err(e) => Outcome { undos: vec![], dirs: vec![parent], reveal: None, error: fail(e) },
        },
        JobKind::Rename { path, new_name } => {
            let dirs = parents(std::slice::from_ref(&path));
            match ops::rename(&path, &new_name) {
                Ok(u) => Outcome { undos: vec![u], dirs, reveal: None, error: None },
                Err(e) => Outcome { undos: vec![], dirs, reveal: None, error: fail(e) },
            }
        }
        JobKind::Undo(steps) => {
            let mut dirs = vec![];
            for step in &steps {
                match step {
                    Undo::MoveBack { from, to } => dirs.extend(parents(&[from.clone(), to.clone()])),
                    Undo::RemoveCreated(p) | Undo::RestoreTrashed(p) => dirs.extend(parents(std::slice::from_ref(p))),
                }
            }
            let error = ops::undo_steps(&steps, trash.as_ref(), &cancel).err().and_then(fail);
            Outcome { undos: vec![], dirs, reveal: None, error }
        }
    };
    send(Msg::JobDone { job: id, out });
}
