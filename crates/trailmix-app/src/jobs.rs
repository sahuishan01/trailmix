//! File-operation jobs: each runs on a worker thread and talks to the UI through `Msg`s.

use crate::app::Msg;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trailmix_core::ops::{
    self, Conflict, Ctl, OpError, Progress, Resolution, TrashBackend, Undo, Undos,
};

pub type JobId = u64;
pub type Trash = Arc<dyn TrashBackend + Send + Sync>;

pub enum JobKind {
    Paste {
        sources: Vec<PathBuf>,
        dest: PathBuf,
        cut: bool,
    },
    Trash(Vec<PathBuf>),
    NewFolder {
        parent: PathBuf,
    },
    NewFile {
        parent: PathBuf,
    },
    BulkRename {
        renames: Vec<(PathBuf, String)>,
    },
    Rename {
        path: PathBuf,
        new_name: String,
    },
    /// Steps to apply; `true` when this is a redo (so the inverse goes on the undo stack).
    Undo(Undos, bool),
    Compress {
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    },
    Extract {
        zip: PathBuf,
    },
}

impl JobKind {
    pub fn label(&self) -> String {
        let n = |v: &[PathBuf]| {
            if v.len() == 1 {
                v[0].file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                format!("{} items", v.len())
            }
        };
        match self {
            JobKind::Paste {
                sources, cut: true, ..
            } => format!("Moving {}", n(sources)),
            JobKind::Paste {
                sources,
                cut: false,
                ..
            } => format!("Copying {}", n(sources)),
            JobKind::Trash(p) => format!("Deleting {}", n(p)),
            JobKind::NewFolder { .. } => "Creating folder".into(),
            JobKind::NewFile { .. } => "Creating file".into(),
            JobKind::BulkRename { renames } => format!("Renaming {} items", renames.len()),
            JobKind::Rename { .. } => "Renaming".into(),
            JobKind::Undo(_, false) => "Undoing".into(),
            JobKind::Undo(_, true) => "Redoing".into(),
            JobKind::Compress { sources, .. } => format!("Compressing {}", n(sources)),
            JobKind::Extract { zip } => format!(
                "Extracting {}",
                zip.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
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
    /// A new item to select (not rename).
    pub select: Option<PathBuf>,
    pub error: Option<String>,
    /// Something worth saying that is not an error ("Skipped 2 links").
    pub info: Option<String>,
}

/// A running job as the UI sees it.
pub struct JobState {
    pub id: JobId,
    pub label: String,
    pub progress: Progress,
    pub cancel: Arc<AtomicBool>,
    /// `Some(redo)` for an undo or redo job.
    pub undo_kind: Option<bool>,
}

/// A name clash waiting for the user. The worker is blocked on `reply` until it is answered.
pub struct PendingConflict {
    pub job: JobId,
    pub existing: PathBuf,
    /// Both sides are folders, so Merge is offered.
    pub dirs: bool,
    pub reply: Sender<(Resolution, bool)>,
}

fn parents(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = paths
        .iter()
        .filter_map(|p| p.parent().map(PathBuf::from))
        .collect();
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
pub fn run(
    id: JobId,
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    trash: Trash,
    tx: Sender<Msg>,
    waker: Arc<dyn Fn() + Send + Sync>,
) {
    let send = |m: Msg| {
        let _ = tx.send(m);
        waker();
    };
    let out = match kind {
        JobKind::Paste { sources, dest, cut } => {
            let sticky: Mutex<Option<Resolution>> = Mutex::new(None);
            let mut last_progress_emit: Option<Instant> = None;
            let mut progress = |p: &Progress| {
                let now = Instant::now();
                let is_done = p.bytes_total > 0 && p.bytes_done >= p.bytes_total;
                if is_done
                    || last_progress_emit
                        .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(33))
                {
                    last_progress_emit = Some(now);
                    send(Msg::JobProgress {
                        job: id,
                        progress: p.clone(),
                    });
                }
            };
            let mut resolve = |c: &Conflict| {
                if let Some(r) = *sticky.lock().unwrap() {
                    // "Merge all" only answers folder clashes; clashing files inside still ask.
                    if r != Resolution::Merge || c.dirs {
                        return r;
                    }
                }
                let (reply, answer) = channel();
                send(Msg::JobConflict(PendingConflict {
                    job: id,
                    existing: c.existing.to_path_buf(),
                    dirs: c.dirs,
                    reply,
                }));
                // A dropped window or a cancelled job answers Cancel.
                let (r, all) = answer.recv().unwrap_or((Resolution::Cancel, false));
                if all && r != Resolution::Cancel {
                    *sticky.lock().unwrap() = Some(r);
                }
                r
            };
            let mut ctl = Ctl {
                cancel: &cancel,
                trash: trash.as_ref(),
                progress: &mut progress,
                resolve: &mut resolve,
            };
            let result = if cut {
                ops::move_into(&sources, &dest, &mut ctl)
            } else {
                ops::copy_into(&sources, &dest, &mut ctl)
            };
            let mut dirs = vec![dest];
            if cut {
                dirs.extend(parents(&sources));
            }
            match result {
                Ok(undos) => Outcome {
                    undos,
                    dirs,
                    reveal: None,
                    error: None,
                    select: None,
                    info: None,
                },
                Err((undos, e)) => Outcome {
                    undos,
                    dirs,
                    reveal: None,
                    error: fail(e),
                    select: None,
                    info: None,
                },
            }
        }
        JobKind::Trash(paths) => {
            let dirs = parents(&paths);
            match ops::trash_all(&paths, trash.as_ref(), &cancel) {
                Ok(undos) => Outcome {
                    undos,
                    dirs,
                    reveal: None,
                    error: None,
                    select: None,
                    info: None,
                },
                Err((undos, e)) => Outcome {
                    undos,
                    dirs,
                    reveal: None,
                    error: fail(e),
                    select: None,
                    info: None,
                },
            }
        }
        JobKind::NewFolder { parent } => match ops::create_dir(&parent, "New folder") {
            Ok((path, undo)) => Outcome {
                undos: vec![undo],
                dirs: vec![parent],
                reveal: Some(path),
                error: None,
                select: None,
                info: None,
            },
            Err(e) => Outcome {
                undos: vec![],
                dirs: vec![parent],
                reveal: None,
                error: fail(e),
                select: None,
                info: None,
            },
        },
        JobKind::NewFile { parent } => match ops::create_file(&parent, "New file.txt") {
            Ok((path, undo)) => Outcome {
                undos: vec![undo],
                dirs: vec![parent],
                reveal: Some(path),
                error: None,
                select: None,
                info: None,
            },
            Err(e) => Outcome {
                undos: vec![],
                dirs: vec![parent],
                reveal: None,
                error: fail(e),
                select: None,
                info: None,
            },
        },
        JobKind::BulkRename { renames } => {
            let dirs = parents(&renames.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>());
            match trailmix_core::bulk::rename_many(&renames) {
                Ok(undos) => Outcome {
                    undos,
                    dirs,
                    reveal: None,
                    error: None,
                    select: None,
                    info: Some(format!("Renamed {} items", renames.len())),
                },
                Err(e) => Outcome {
                    undos: vec![],
                    dirs,
                    reveal: None,
                    error: fail(e),
                    select: None,
                    info: None,
                },
            }
        }
        JobKind::Rename { path, new_name } => {
            let dirs = parents(std::slice::from_ref(&path));
            match ops::rename(&path, &new_name) {
                Ok(u) => Outcome {
                    undos: vec![u],
                    dirs,
                    reveal: None,
                    error: None,
                    select: None,
                    info: None,
                },
                Err(e) => Outcome {
                    undos: vec![],
                    dirs,
                    reveal: None,
                    error: fail(e),
                    select: None,
                    info: None,
                },
            }
        }
        JobKind::Compress { sources, dest_dir } => {
            let dest = ops::unique_path(&dest_dir, &trailmix_archive::default_zip_name(&sources));
            let mut progress = |p: &Progress| {
                send(Msg::JobProgress {
                    job: id,
                    progress: p.clone(),
                })
            };
            match trailmix_archive::compress(&sources, &dest, &cancel, &mut progress) {
                Ok(skipped) => Outcome {
                    undos: vec![Undo::RemoveCreated(dest.clone())],
                    dirs: vec![dest_dir],
                    reveal: None,
                    select: Some(dest),
                    error: None,
                    info: (skipped > 0).then(|| {
                        format!("Skipped {skipped} symbolic link(s): links are not stored in zips")
                    }),
                },
                Err(e) => Outcome {
                    undos: vec![],
                    dirs: vec![dest_dir],
                    reveal: None,
                    select: None,
                    error: fail(e),
                    info: None,
                },
            }
        }
        JobKind::Extract { zip } => {
            let parent = zip.parent().map(PathBuf::from).unwrap_or_default();
            let dest = trailmix_archive::extraction_dir(&zip, &parent);
            let mut progress = |p: &Progress| {
                send(Msg::JobProgress {
                    job: id,
                    progress: p.clone(),
                })
            };
            match trailmix_archive::extract(&zip, &dest, &cancel, &mut progress) {
                Ok(r) => {
                    let mut notes = vec![];
                    if r.skipped_unsafe > 0 {
                        notes.push(format!(
                            "skipped {} entries that tried to write outside the folder",
                            r.skipped_unsafe
                        ));
                    }
                    if r.skipped_links > 0 {
                        notes.push(format!("skipped {} symbolic link(s)", r.skipped_links));
                    }
                    Outcome {
                        undos: vec![Undo::RemoveCreated(dest.clone())],
                        dirs: vec![parent],
                        reveal: None,
                        select: Some(dest),
                        error: None,
                        info: (!notes.is_empty())
                            .then(|| format!("Extracted, but {}", notes.join(" and "))),
                    }
                }
                Err(e) => Outcome {
                    undos: vec![],
                    dirs: vec![parent],
                    reveal: None,
                    select: None,
                    error: fail(e),
                    info: None,
                },
            }
        }
        JobKind::Undo(steps, _) => {
            let mut dirs = vec![];
            for step in &steps {
                match step {
                    Undo::MoveBack { from, to } => {
                        dirs.extend(parents(&[from.clone(), to.clone()]))
                    }
                    Undo::RemoveCreated(p) | Undo::RestoreTrashed(p) => {
                        dirs.extend(parents(std::slice::from_ref(p)))
                    }
                    Undo::RenameBack(pairs) => {
                        for (a, b) in pairs {
                            dirs.extend(parents(&[a.clone(), b.clone()]));
                        }
                    }
                }
            }
            let (done, error) = match ops::undo_steps(&steps, trash.as_ref(), &cancel) {
                Ok(()) => (steps, None),
                Err((done, e)) => (done, fail(e)),
            };
            Outcome {
                // What puts it back again: the other of Undo and Redo replays it.
                undos: invert(&done),
                dirs,
                reveal: None,
                error,
                select: None,
                info: None,
            }
        }
    };
    send(Msg::JobDone { job: id, out });
}

/// The steps that redo what `steps` undoes (or undo what a redo did), in an order
/// `ops::undo_steps` applies them in: it walks backwards, so the list is reversed.
pub fn invert(steps: &[Undo]) -> Undos {
    steps
        .iter()
        .rev()
        .map(|u| match u {
            Undo::MoveBack { from, to } => Undo::MoveBack {
                from: to.clone(),
                to: from.clone(),
            },
            Undo::RemoveCreated(p) => Undo::RestoreTrashed(p.clone()),
            Undo::RestoreTrashed(p) => Undo::RemoveCreated(p.clone()),
            Undo::RenameBack(pairs) => {
                Undo::RenameBack(pairs.iter().map(|(a, b)| (b.clone(), a.clone())).collect())
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invert_reverses_and_flips_every_undo_variant() {
        let a = PathBuf::from("/a");
        let b = PathBuf::from("/b");
        let steps = vec![
            Undo::MoveBack {
                from: a.clone(),
                to: b.clone(),
            },
            Undo::RemoveCreated(a.clone()),
            Undo::RestoreTrashed(b.clone()),
            Undo::RenameBack(vec![(a.clone(), b.clone())]),
        ];
        assert_eq!(
            invert(&steps),
            vec![
                Undo::RenameBack(vec![(b.clone(), a.clone())]),
                Undo::RemoveCreated(b.clone()),
                Undo::RestoreTrashed(a.clone()),
                Undo::MoveBack { from: b, to: a },
            ]
        );
    }
}
