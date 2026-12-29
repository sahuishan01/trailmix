//! Search: a bar that filters the open folder as you type, and a "subfolders" mode that walks
//! everything below it on a worker thread and lists the matches.

use crate::app::{App, Msg};
use rune::TextEdit;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use trailmix_core::search::{Hit, SearchEnd, SearchOptions, search};
use trailmix_explorer::Command;

/// How many matches the results panel keeps; the walk itself stops at `SearchOptions::max_hits`.
pub const MAX_SHOWN: usize = 300;

pub struct SearchUi {
    pub query: TextEdit,
    /// Search below this folder too.
    pub deep: bool,
    /// Look inside files instead of at names (implies `deep`).
    pub contents: bool,
    pub(crate) token: u64,
    cancel: Arc<AtomicBool>,
    pub hits: Vec<Hit>,
    pub running: bool,
    pub end: Option<SearchEnd>,
    /// The query the folder filter / walk currently reflects.
    applied: String,
    pub root: PathBuf,
}

impl SearchUi {
    fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.running = false;
    }
}

impl App {
    pub fn begin_search(&mut self) {
        self.want_focus = Some(("search-input".into(), 0));
        if self.search.is_none() {
            self.search = Some(SearchUi {
                query: TextEdit::new(""),
                deep: false,
                contents: false,
                token: 0,
                cancel: Arc::new(AtomicBool::new(false)),
                hits: Vec::new(),
                running: false,
                end: None,
                applied: String::new(),
                root: self.explorer.active().path().to_path_buf(),
            });
        }
    }

    pub fn close_search(&mut self) {
        if let Some(mut s) = self.search.take() {
            s.stop();
            self.dispatch(Command::SetFilter(String::new()));
        }
    }

    pub fn set_search_deep(&mut self, deep: bool) {
        if let Some(s) = self.search.as_mut() {
            s.deep = deep;
            s.applied = "\u{0}force".into();
        }
        self.sync_search();
    }

    pub fn set_search_contents(&mut self, on: bool) {
        if let Some(s) = self.search.as_mut() {
            s.contents = on;
            s.deep = s.deep || on;
            s.applied = "\u{0}force".into();
        }
        self.sync_search();
    }

    /// Brings the filter and the walk in line with what is typed. Called every frame.
    pub fn sync_search(&mut self) -> bool {
        let Some(s) = self.search.as_mut() else {
            return false;
        };
        let typed = s.query.text.clone();
        let here = self.explorer.active().path().to_path_buf();
        let moved = here != s.root;
        if typed == s.applied && !moved {
            return false;
        }
        if moved {
            // The user went to another folder: the old results no longer apply.
            s.root = here.clone();
            s.stop();
            s.hits.clear();
            s.end = None;
        }
        s.applied = typed.clone();
        let (deep, token, contents) = (s.deep, s.token + 1, s.contents);
        s.token = token;
        s.stop();
        s.hits.clear();
        s.end = None;
        // The folder view always filters by the same text, so the list narrows at once.
        // (Content search leaves the list alone: names are not what is being matched.)
        self.dispatch(Command::SetFilter(if contents {
            String::new()
        } else {
            typed.clone()
        }));
        if !deep || typed.trim().is_empty() {
            return true;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let show_hidden = self.explorer.active().show_hidden;
        let s = self.search.as_mut().expect("search is open");
        s.cancel = cancel.clone();
        s.running = true;
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let notify = move || {
            if let Some(w) = &waker {
                w();
            }
        };
        let spawned = rune::task::spawn("trailmix-search", move || {
            let opts = SearchOptions {
                show_hidden,
                contents,
                ..Default::default()
            };
            let end = search(&here, &typed, &opts, &cancel, &mut |hits| {
                let _ = tx.send(Msg::SearchBatch { token, hits });
                notify();
            });
            let _ = tx.send(Msg::SearchDone { token, end });
            notify();
        });
        if spawned.is_err() {
            if let Some(s) = self.search.as_mut() {
                s.running = false;
            }
            self.notice = Some("Could not start the search".into());
        }
        true
    }

    pub(crate) fn search_batch(&mut self, token: u64, hits: Vec<Hit>) {
        if let Some(s) = self.search.as_mut().filter(|s| s.token == token) {
            let room = MAX_SHOWN.saturating_sub(s.hits.len());
            s.hits.extend(hits.into_iter().take(room));
        }
    }

    pub(crate) fn search_done(&mut self, token: u64, end: SearchEnd) {
        if let Some(s) = self.search.as_mut().filter(|s| s.token == token) {
            s.running = false;
            s.end = Some(end);
        }
    }

    /// Opens a result: shows its folder and selects it. Closes the search.
    pub fn open_hit(&mut self, i: usize) {
        let Some(path) = self
            .search
            .as_ref()
            .and_then(|s| s.hits.get(i))
            .map(|h| h.path.clone())
        else {
            return;
        };
        self.close_search();
        if let Some(parent) = path.parent() {
            if parent != self.explorer.active().path() {
                self.dispatch(Command::Navigate(parent.to_path_buf()));
                self.explorer.queue_select(path);
            } else {
                self.dispatch(Command::RevealAndSelect(path));
            }
        }
    }
}
