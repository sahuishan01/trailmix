//! Explorer state: tabs, history, selection, sorting and filtering, with no UI and no I/O.
//!
//! It is a pure state machine in the Elm style: `Explorer::update(Command)` changes state and
//! returns `Effect`s for the caller to run (for example "list this directory"). Results come
//! back through `apply_listing`. That keeps every behaviour unit-testable and lets the keymap,
//! command palette and plugins all drive the explorer through the same `Command`s.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use trailmix_core::group::{GroupBy, group_of};
use trailmix_core::{Entry, EntryId, EntryKind, SortDir, SortKey, SortSpec, compare_entries};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    Navigate(PathBuf),
    Back,
    Forward,
    Up,
    Refresh,
    /// Activates the focused entry: enters a folder; files are left to the caller (`Effect::Open`).
    OpenFocused,
    Select(Select),
    SortBy(SortKey),
    /// Show the entries under headings.
    SetGroup(trailmix_core::group::GroupBy),
    /// Folds or unfolds the group with this heading.
    ToggleGroup(String),
    ToggleHidden,
    SetFilter(String),
    /// Shows only these paths (a colour label filter); `None` shows everything.
    SetOnly(Option<HashSet<PathBuf>>),
    /// Remember the selection for a later `Paste`.
    Copy,
    Cut,
    Paste,
    /// Move the selection to the trash.
    Trash,
    /// Create a folder here, then select it and start renaming it.
    NewFolder,
    /// Create an empty file here, then select it and start renaming it.
    NewFile,
    /// Start renaming the focused entry.
    BeginRename,
    CommitRename(String),
    CancelRename,
    Undo,
    Redo,
    /// Once `path` appears in this tab's listing, select it and start renaming it.
    RevealAndRename(PathBuf),
    /// Once `path` appears in this tab's listing, select it.
    RevealAndSelect(PathBuf),
    /// Open the focused folder in a new tab.
    OpenInNewTab,
    /// Copy the selected paths (or this folder's) as text.
    CopyPath,
    /// Compress the selection into a new zip next to it.
    Compress,
    /// Extract the selected zip into a new folder next to it.
    Extract,
    /// Show details for the selection (or this folder).
    Properties,
    /// Turn the second pane on (a copy of this tab) or off.
    ToggleSplit,
    /// Move focus to the other pane.
    SwapPane,
    /// Copy or move the selection into the other pane's folder.
    CopyToOther,
    MoveToOther,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Select {
    Only(EntryId),
    Toggle(EntryId),
    /// From the anchor to this entry, in the current view order.
    RangeTo(EntryId),
    All,
    Clear,
    /// Moves focus by `delta` rows. With `extend`, selects the range from the anchor.
    Move {
        delta: i32,
        extend: bool,
    },
}

impl Command {
    /// Stable name used by the keymap, palette and plugins.
    pub fn name(&self) -> &'static str {
        match self {
            Command::NewTab => "explorer.new_tab",
            Command::CloseTab => "explorer.close_tab",
            Command::NextTab => "explorer.next_tab",
            Command::PrevTab => "explorer.prev_tab",
            Command::Navigate(_) => "explorer.navigate",
            Command::Back => "explorer.back",
            Command::Forward => "explorer.forward",
            Command::Up => "explorer.up",
            Command::Refresh => "explorer.refresh",
            Command::OpenFocused => "explorer.open",
            Command::Select(_) => "explorer.select",
            Command::SortBy(_) => "explorer.sort_by",
            Command::SetGroup(_) => "explorer.group",
            Command::ToggleGroup(_) => "explorer.toggle_group",
            Command::ToggleHidden => "explorer.toggle_hidden",
            Command::SetFilter(_) => "explorer.filter",
            Command::SetOnly(_) => "explorer.only",
            Command::Copy => "explorer.copy",
            Command::Cut => "explorer.cut",
            Command::Paste => "explorer.paste",
            Command::Trash => "explorer.trash",
            Command::NewFolder => "explorer.new_folder",
            Command::NewFile => "explorer.new_file",
            Command::BeginRename => "explorer.rename",
            Command::CommitRename(_) => "explorer.commit_rename",
            Command::CancelRename => "explorer.cancel_rename",
            Command::Undo => "explorer.undo",
            Command::Redo => "explorer.redo",
            Command::RevealAndRename(_) => "explorer.reveal_and_rename",
            Command::RevealAndSelect(_) => "explorer.reveal_and_select",
            Command::OpenInNewTab => "explorer.open_in_new_tab",
            Command::CopyPath => "explorer.copy_path",
            Command::Compress => "explorer.compress",
            Command::Extract => "explorer.extract",
            Command::Properties => "explorer.properties",
            Command::ToggleSplit => "explorer.toggle_split",
            Command::SwapPane => "explorer.swap_pane",
            Command::CopyToOther => "explorer.copy_to_other",
            Command::MoveToOther => "explorer.move_to_other",
        }
    }
}

/// Work for the caller to do after a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// List `path` and feed the chunks back with `apply_listing(tab, generation, ..)`.
    List {
        tab: TabId,
        generation: u64,
        path: PathBuf,
        show_hidden: bool,
    },
    /// The user activated a file.
    Open(PathBuf),
    /// Copy (or move, when `cut`) `sources` into `dest`.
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
    /// Rename several items at once, as one undoable step: `(path, new name)`.
    BulkRename(Vec<(PathBuf, String)>),
    Rename {
        path: PathBuf,
        new_name: String,
    },
    Undo,
    Redo,
    CopyText(String),
    Compress {
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    },
    Extract {
        zip: PathBuf,
    },
    Properties(Vec<PathBuf>),
}

/// What Copy or Cut remembered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

pub struct Tab {
    pub id: TabId,
    history: Vec<PathBuf>,
    cursor: usize,
    entries: Vec<Entry>,
    /// Indices into `entries`, filtered and sorted.
    view: Vec<usize>,
    pub selection: HashSet<EntryId>,
    anchor: Option<EntryId>,
    focus: Option<EntryId>,
    pub sort: SortSpec,
    pub group: trailmix_core::group::GroupBy,
    /// Where each heading goes; empty when not grouping. See `display_row`.
    groups: Vec<GroupHeader>,
    /// Headings of the groups folded shut (their entries are left out of the view).
    collapsed: HashSet<String>,
    pub filter: String,
    /// When set, only these paths are listed.
    pub only: Option<HashSet<PathBuf>>,
    pub show_hidden: bool,
    /// Incremented per listing request; chunks from older requests are dropped.
    generation: u64,
    pub loading: bool,
    /// The entry being renamed in place, if any.
    pub renaming: Option<EntryId>,
    pending_rename: Option<(PathBuf, bool)>,
    /// How many entries the view was last built from; see `apply_listing`.
    built_len: usize,
    /// Why the last listing failed (permission denied, folder deleted); cleared on the next request.
    pub error: Option<String>,
}

/// A heading before the entry at view index `start`.
#[derive(Clone, Debug)]
struct GroupHeader {
    /// Position of the heading itself among the drawn lines.
    at: usize,
    label: String,
    count: usize,
    collapsed: bool,
}

/// One line of the list as drawn: a group heading or an entry.
pub enum Row<'a> {
    Header {
        label: &'a str,
        count: usize,
        collapsed: bool,
    },
    Entry(&'a Entry),
}

impl Tab {
    fn new(id: TabId, path: PathBuf, show_hidden: bool) -> Tab {
        Tab {
            id,
            history: vec![trailmix_core::places::plain(&path)],
            cursor: 0,
            entries: Vec::new(),
            view: Vec::new(),
            selection: HashSet::new(),
            anchor: None,
            focus: None,
            sort: SortSpec::default(),
            group: Default::default(),
            groups: Vec::new(),
            collapsed: HashSet::new(),
            filter: String::new(),
            only: None,
            show_hidden,
            generation: 0,
            loading: false,
            built_len: 0,
            renaming: None,
            pending_rename: None,
            error: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.history[self.cursor]
    }
    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }
    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }
    pub fn focus(&self) -> Option<EntryId> {
        self.focus
    }
    /// The rows to draw, in order.
    pub fn visible(&self) -> impl ExactSizeIterator<Item = &Entry> {
        self.view.iter().map(|&i| &self.entries[i])
    }
    pub fn group_headings(&self) -> usize {
        self.groups.len()
    }
    /// Every entry of the folder, whatever the filters hide.
    pub fn all_paths(&self) -> Vec<PathBuf> {
        self.entries.iter().map(|e| e.path.clone()).collect()
    }

    /// Every group heading in the current view, in order.
    pub fn group_headings_labels(&self) -> Vec<String> {
        self.groups.iter().map(|g| g.label.clone()).collect()
    }

    /// Headings of the groups folded shut.
    pub fn collapsed_groups(&self) -> Vec<String> {
        self.collapsed.iter().cloned().collect()
    }

    pub fn visible_len(&self) -> usize {
        self.view.len()
    }
    /// Lines to draw: entries plus one heading per group.
    pub fn display_len(&self) -> usize {
        self.view.len() + self.groups.len()
    }
    pub fn display_row(&self, d: usize) -> Option<Row<'_>> {
        let before = self.groups.partition_point(|g| g.at <= d);
        if before > 0 {
            let g = &self.groups[before - 1];
            if g.at == d {
                return Some(Row::Header {
                    label: &g.label,
                    count: g.count,
                    collapsed: g.collapsed,
                });
            }
        }
        self.visible_at(d.checked_sub(before)?).map(Row::Entry)
    }
    pub fn visible_at(&self, row: usize) -> Option<&Entry> {
        self.view.get(row).map(|&i| &self.entries[i])
    }
    /// Selected paths in view order.
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.view
            .iter()
            .map(|&i| &self.entries[i])
            .filter(|e| self.selection.contains(&e.id))
            .map(|e| e.path.clone())
            .collect()
    }
    fn row_of(&self, id: EntryId) -> Option<usize> {
        self.view.iter().position(|&i| self.entries[i].id == id)
    }

    fn rebuild_view(&mut self) {
        // Same rules as the subfolder search: a word matches anywhere, `*` and `?` make a pattern.
        let matcher = trailmix_core::search::Matcher::new(&self.filter);
        let entries = &self.entries;
        let only = &self.only;
        let mut view: Vec<usize> = (0..entries.len())
            .filter(|&i| {
                matcher
                    .as_ref()
                    .is_none_or(|m| m.is_match(&entries[i].name))
                    && only.as_ref().is_none_or(|o| o.contains(&entries[i].path))
            })
            .collect();
        let spec = self.sort;
        self.groups.clear();
        if self.group == GroupBy::None {
            view.sort_by(|&a, &b| compare_entries(&entries[a], &entries[b], spec));
        } else {
            let today = trailmix_core::group::local_day(std::time::SystemTime::now()).unwrap_or(0);
            let by = self.group;
            let mut keyed: Vec<(u16, String, usize)> = view
                .iter()
                .map(|&i| {
                    let (o, l) = group_of(by, &entries[i], today);
                    (o, l, i)
                })
                .collect();
            // Groups in their own order; tie-break by label so shared keys (e.g. `S` / `SS`) stay contiguous.
            keyed.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| compare_entries(&entries[a.2], &entries[b.2], spec))
            });
            let mut shown: Vec<usize> = Vec::with_capacity(keyed.len());
            for (_, label, i) in keyed {
                if self.groups.last().is_none_or(|g| g.label != label) {
                    let at = shown.len() + self.groups.len();
                    self.groups.push(GroupHeader {
                        at,
                        collapsed: self.collapsed.contains(&label),
                        label,
                        count: 0,
                    });
                }
                let g = self.groups.last_mut().expect("just pushed");
                g.count += 1;
                if !g.collapsed {
                    shown.push(i);
                }
            }
            view = shown;
        }
        self.view = view;
        self.built_len = self.entries.len();
        // While a listing is still streaming in, an id that has not arrived yet may be about to:
        // keep selection and focus until the listing ends.
        if self.loading {
            return;
        }
        // Entries that left the view can no longer be selected or focused.
        let live: HashSet<EntryId> = self.view.iter().map(|&i| self.entries[i].id).collect();
        self.selection.retain(|id| live.contains(id));
        if self.focus.is_some_and(|f| !live.contains(&f)) {
            self.focus = None;
        }
        if self.anchor.is_some_and(|a| !live.contains(&a)) {
            self.anchor = None;
        }
        if self.renaming.is_some_and(|r| !live.contains(&r)) {
            self.renaming = None;
        }
    }

    /// After a "new folder", the listing that finally contains it selects it and opens the editor.
    fn apply_pending_rename(&mut self) {
        let Some((path, rename)) = self.pending_rename.take() else {
            return;
        };
        if let Some(id) = self
            .view
            .iter()
            .map(|&i| &self.entries[i])
            .find(|e| e.path == path)
            .map(|e| e.id)
        {
            self.select(Select::Only(id));
            if rename {
                self.renaming = Some(id);
            }
        }
    }

    fn request_listing(&mut self) -> Effect {
        self.generation += 1;
        self.loading = true;
        self.error = None;
        Effect::List {
            tab: self.id,
            generation: self.generation,
            path: self.path().to_path_buf(),
            show_hidden: self.show_hidden,
        }
    }

    fn select(&mut self, s: Select) {
        match s {
            Select::Only(id) => {
                if self.row_of(id).is_some() {
                    self.selection = HashSet::from([id]);
                    self.anchor = Some(id);
                    self.focus = Some(id);
                }
            }
            Select::Toggle(id) => {
                if self.row_of(id).is_some() {
                    if self.selection.remove(&id) {
                        if self.focus == Some(id) {
                            self.focus = self
                                .view
                                .iter()
                                .map(|&i| self.entries[i].id)
                                .find(|e| self.selection.contains(e));
                        }
                    } else {
                        self.selection.insert(id);
                        self.anchor = Some(id);
                        self.focus = Some(id);
                    }
                }
            }
            Select::RangeTo(id) => self.select_range_to(id),
            Select::All => {
                self.selection = self.view.iter().map(|&i| self.entries[i].id).collect();
                if self.focus.is_none_or(|f| self.row_of(f).is_none()) {
                    self.focus = self.view.first().map(|&i| self.entries[i].id);
                }
            }
            Select::Clear => self.selection.clear(),
            Select::Move { delta, extend } => {
                if self.view.is_empty() {
                    return;
                }
                let last = self.view.len() as i64 - 1;
                let cur = self.focus.and_then(|f| self.row_of(f)).map(|r| r as i64);
                // With nothing focused, moving down lands on the first row and up on the last.
                let next = match cur {
                    Some(c) => (c + delta as i64).clamp(0, last),
                    None => {
                        if delta >= 0 {
                            0
                        } else {
                            last
                        }
                    }
                } as usize;
                let id = self.entries[self.view[next]].id;
                if extend {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.focus.unwrap_or(id));
                    }
                    self.select_range_to(id);
                } else {
                    self.selection = HashSet::from([id]);
                    self.anchor = Some(id);
                    self.focus = Some(id);
                }
            }
        }
    }

    fn select_range_to(&mut self, id: EntryId) {
        let Some(to) = self.row_of(id) else { return };
        let from = self.anchor.and_then(|a| self.row_of(a)).unwrap_or(to);
        let (lo, hi) = (from.min(to), from.max(to));
        self.selection = self.view[lo..=hi]
            .iter()
            .map(|&i| self.entries[i].id)
            .collect();
        self.focus = Some(id);
        if self.anchor.is_none() {
            self.anchor = Some(id);
        }
    }

    fn go(&mut self, path: PathBuf) {
        self.history.truncate(self.cursor + 1);
        self.history.push(trailmix_core::places::plain(&path));
        self.cursor += 1;
        self.reset_view_state();
    }

    fn reset_view_state(&mut self) {
        self.entries.clear();
        self.view.clear();
        self.selection.clear();
        self.anchor = None;
        self.focus = None;
        self.filter.clear();
        self.only = None;
    }
}

pub struct Explorer {
    pub clipboard: Option<Clipboard>,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u32,
    /// The tab shown in the second pane, if split.
    partner: Option<TabId>,
    /// Tabs the user pinned: they refuse to close.
    pinned: HashSet<TabId>,
}

impl Explorer {
    /// Starts with one tab at `start`. Returns the initial listing effect too.
    pub fn new(start: PathBuf, show_hidden: bool) -> (Explorer, Vec<Effect>) {
        let mut ex = Explorer {
            clipboard: None,
            tabs: vec![],
            active: 0,
            next_id: 0,
            partner: None,
            pinned: HashSet::new(),
        };
        let fx = ex.open_tab(start, show_hidden);
        (ex, fx)
    }

    fn open_tab(&mut self, path: PathBuf, show_hidden: bool) -> Vec<Effect> {
        let id = TabId(self.next_id);
        self.next_id += 1;
        let mut tab = Tab::new(id, path, show_hidden);
        let fx = tab.request_listing();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        vec![fx]
    }

    /// Opens `paths` as tabs after the first one (which `new` already holds), then picks the
    /// active tab and the split partner by index. Returns the listings to run.
    /// Sets how one tab is sorted and grouped (not through the active-tab commands), e.g. to
    /// apply a folder's remembered view. Folds are forgotten when the grouping changes.
    pub fn set_view(
        &mut self,
        id: TabId,
        sort: trailmix_core::SortSpec,
        group: trailmix_core::group::GroupBy,
    ) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            if t.sort == sort && t.group == group {
                return;
            }
            if t.group != group {
                t.collapsed.clear();
            }
            t.sort = sort;
            t.group = group;
            t.rebuild_view();
        }
    }

    /// Folds the groups named in `collapsed` shut in tab `id`.
    pub fn set_collapsed(&mut self, id: TabId, collapsed: HashSet<String>) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
            && t.collapsed != collapsed
        {
            t.collapsed = collapsed;
            t.rebuild_view();
        }
    }

    pub fn restore_tabs(
        &mut self,
        paths: &[PathBuf],
        active: usize,
        partner: Option<usize>,
    ) -> Vec<Effect> {
        let hidden = self.active().show_hidden;
        let mut fx = Vec::new();
        for p in paths {
            fx.extend(self.open_tab(p.clone(), hidden));
        }
        self.active = active.min(self.tabs.len() - 1);
        self.partner = partner
            .filter(|&i| i < self.tabs.len() && i != self.active)
            .map(|i| self.tabs[i].id);
        fx
    }

    pub fn is_pinned(&self, id: TabId) -> bool {
        self.pinned.contains(&id)
    }

    /// Pins or unpins a tab; a pinned tab is not closed by `CloseTab`.
    pub fn toggle_pin(&mut self, id: TabId) {
        if !self.pinned.remove(&id) {
            self.pinned.insert(id);
        }
    }

    pub fn set_pinned(&mut self, indices: &[usize]) {
        self.pinned = indices
            .iter()
            .filter_map(|&i| self.tabs.get(i).map(|t| t.id))
            .collect();
    }

    /// Moves the tab at `from` to position `to`; the active tab stays the active tab.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let active = self.tabs[self.active].id;
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        self.active = self.tabs.iter().position(|t| t.id == active).unwrap_or(0);
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active_index(&self) -> usize {
        self.active
    }
    /// The other pane's tab, when split.
    pub fn partner(&self) -> Option<&Tab> {
        let id = self.partner?;
        self.tabs
            .iter()
            .find(|t| t.id == id)
            .filter(|t| t.id != self.active().id)
    }
    pub fn partner_index(&self) -> Option<usize> {
        let p = self.partner()?.id;
        self.tabs.iter().position(|t| t.id == p)
    }
    pub fn active(&self) -> &Tab {
        &self.tabs[self.active]
    }
    /// Asks for a fresh listing of every tab showing one of `dirs` (after a file operation
    /// changed them). Selection survives, since entries keep their ids.
    pub fn refresh_dirs(&mut self, dirs: &[PathBuf]) -> Vec<Effect> {
        self.tabs
            .iter_mut()
            .filter(|t| dirs.iter().any(|d| d == t.path()))
            .map(Tab::request_listing)
            .collect()
    }

    /// Switches to the tab at `index`; out-of-range indices are ignored.
    pub fn set_active(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }
    fn active_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn update(&mut self, cmd: Command) -> Vec<Effect> {
        let cmd_is_cut = matches!(cmd, Command::Cut);
        let cmd_kind = if matches!(cmd, Command::RevealAndRename(_)) {
            Reveal::Rename
        } else {
            Reveal::Select
        };
        match cmd {
            Command::NewTab => {
                let (path, hidden) = (
                    self.active().path().to_path_buf(),
                    self.active().show_hidden,
                );
                self.open_tab(path, hidden)
            }
            Command::CloseTab => {
                // The last tab never closes: the window always has somewhere to be.
                if self.tabs.len() > 1 && !self.pinned.contains(&self.tabs[self.active].id) {
                    let gone = self.tabs.remove(self.active).id;
                    self.pinned.remove(&gone);
                    self.active = self.active.min(self.tabs.len() - 1);
                }
                vec![]
            }
            Command::ToggleSplit => {
                if self.partner().is_some() {
                    self.partner = None;
                    return vec![];
                }
                let (path, hidden) = (
                    self.active().path().to_path_buf(),
                    self.active().show_hidden,
                );
                let keep = self.active;
                let fx = self.open_tab(path, hidden);
                self.partner = Some(self.tabs.last().expect("just opened").id);
                self.active = keep;
                fx
            }
            Command::SwapPane => {
                if let Some(i) = self.partner_index() {
                    self.partner = Some(self.active().id);
                    self.active = i;
                }
                vec![]
            }
            Command::CopyToOther | Command::MoveToOther => {
                let Some(dest) = self.partner().map(|t| t.path().to_path_buf()) else {
                    return vec![];
                };
                let sources = self.active().selected_paths();
                if sources.is_empty() || dest == self.active().path() {
                    return vec![];
                }
                vec![Effect::Paste {
                    sources,
                    dest,
                    cut: matches!(cmd, Command::MoveToOther),
                }]
            }
            Command::NextTab => {
                self.active = (self.active + 1) % self.tabs.len();
                vec![]
            }
            Command::PrevTab => {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
                vec![]
            }
            Command::Navigate(p) => {
                let t = self.active_mut();
                if p == t.path() {
                    return vec![];
                }
                t.go(p);
                vec![t.request_listing()]
            }
            Command::Back => {
                let t = self.active_mut();
                if !t.can_back() {
                    return vec![];
                }
                t.cursor -= 1;
                t.reset_view_state();
                vec![t.request_listing()]
            }
            Command::Forward => {
                let t = self.active_mut();
                if !t.can_forward() {
                    return vec![];
                }
                t.cursor += 1;
                t.reset_view_state();
                vec![t.request_listing()]
            }
            Command::Up => {
                let t = self.active_mut();
                match t.path().parent().map(Path::to_path_buf) {
                    Some(parent) => {
                        t.go(parent);
                        vec![t.request_listing()]
                    }
                    None => vec![],
                }
            }
            Command::Refresh => vec![self.active_mut().request_listing()],
            Command::OpenFocused => {
                let t = self.active_mut();
                let Some(e) = t
                    .focus
                    .and_then(|f| t.row_of(f))
                    .and_then(|r| t.visible_at(r))
                    .cloned()
                else {
                    return vec![];
                };
                if e.kind == EntryKind::Dir {
                    t.go(e.path);
                    vec![t.request_listing()]
                } else {
                    vec![Effect::Open(e.path)]
                }
            }
            Command::Select(s) => {
                self.active_mut().select(s);
                vec![]
            }
            Command::SortBy(key) => {
                let t = self.active_mut();
                t.sort = if t.sort.key == key {
                    SortSpec {
                        key,
                        dir: if t.sort.dir == SortDir::Asc {
                            SortDir::Desc
                        } else {
                            SortDir::Asc
                        },
                    }
                } else {
                    SortSpec {
                        key,
                        dir: SortDir::Asc,
                    }
                };
                t.rebuild_view();
                vec![]
            }
            Command::SetGroup(g) => {
                let t = self.active_mut();
                t.group = g;
                t.collapsed.clear();
                t.rebuild_view();
                vec![]
            }
            Command::ToggleGroup(label) => {
                let t = self.active_mut();
                if !t.collapsed.remove(&label) {
                    t.collapsed.insert(label);
                }
                t.rebuild_view();
                vec![]
            }
            Command::ToggleHidden => {
                let t = self.active_mut();
                t.show_hidden = !t.show_hidden;
                // Hidden entries are filtered at listing time, so this needs a fresh listing.
                vec![t.request_listing()]
            }
            Command::SetOnly(only) => {
                let t = self.active_mut();
                t.only = only;
                t.rebuild_view();
                vec![]
            }
            Command::SetFilter(f) => {
                let t = self.active_mut();
                t.filter = f;
                t.rebuild_view();
                vec![]
            }
            Command::Copy | Command::Cut => {
                let paths = self.active().selected_paths();
                if !paths.is_empty() {
                    self.clipboard = Some(Clipboard {
                        paths,
                        cut: cmd_is_cut,
                    });
                }
                vec![]
            }
            Command::Paste => {
                let dest = self.active().path().to_path_buf();
                let Some(cb) = self.clipboard.clone() else {
                    return vec![];
                };
                if cb.cut {
                    // A cut is spent by pasting it; a copy can be pasted again.
                    self.clipboard = None;
                }
                vec![Effect::Paste {
                    sources: cb.paths,
                    dest,
                    cut: cb.cut,
                }]
            }
            Command::Trash => {
                let paths = self.active().selected_paths();
                if paths.is_empty() {
                    vec![]
                } else {
                    vec![Effect::Trash(paths)]
                }
            }
            Command::NewFile => vec![Effect::NewFile {
                parent: self.active().path().to_path_buf(),
            }],
            Command::NewFolder => vec![Effect::NewFolder {
                parent: self.active().path().to_path_buf(),
            }],
            Command::BeginRename => {
                let t = self.active_mut();
                if let Some(f) = t.focus.filter(|f| t.row_of(*f).is_some()) {
                    t.renaming = Some(f);
                }
                vec![]
            }
            Command::CommitRename(new_name) => {
                let t = self.active_mut();
                let Some(id) = t.renaming.take() else {
                    return vec![];
                };
                let Some(e) = t.row_of(id).and_then(|r| t.visible_at(r)) else {
                    return vec![];
                };
                if e.name == new_name {
                    return vec![];
                }
                vec![Effect::Rename {
                    path: e.path.clone(),
                    new_name,
                }]
            }
            Command::CancelRename => {
                self.active_mut().renaming = None;
                vec![]
            }
            Command::Undo => vec![Effect::Undo],
            Command::Redo => vec![Effect::Redo],
            Command::OpenInNewTab => {
                let t = self.active();
                let Some(e) = t
                    .focus
                    .and_then(|f| t.row_of(f))
                    .and_then(|r| t.visible_at(r))
                    .cloned()
                else {
                    return vec![];
                };
                if e.kind != EntryKind::Dir {
                    return vec![];
                }
                let hidden = t.show_hidden;
                self.open_tab(e.path, hidden)
            }
            Command::CopyPath => {
                let t = self.active();
                let paths = t.selected_paths();
                let paths = if paths.is_empty() {
                    vec![t.path().to_path_buf()]
                } else {
                    paths
                };
                vec![Effect::CopyText(
                    paths
                        .iter()
                        .map(|p| p.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("\n"),
                )]
            }
            Command::Compress => {
                let t = self.active();
                let sources = t.selected_paths();
                if sources.is_empty() {
                    vec![]
                } else {
                    vec![Effect::Compress {
                        sources,
                        dest_dir: t.path().to_path_buf(),
                    }]
                }
            }
            Command::Extract => match self.active().selected_paths().as_slice() {
                [one] if is_zip_name(one) => vec![Effect::Extract { zip: one.clone() }],
                _ => vec![],
            },
            Command::Properties => {
                let t = self.active();
                let paths = t.selected_paths();
                vec![Effect::Properties(if paths.is_empty() {
                    vec![t.path().to_path_buf()]
                } else {
                    paths
                })]
            }
            Command::RevealAndRename(path) | Command::RevealAndSelect(path) => {
                let rename = matches!(cmd_kind, Reveal::Rename);
                let t = self.active_mut();
                t.pending_rename = Some((path, rename));
                vec![t.request_listing()]
            }
        }
    }

    /// Remembers `path` to select once the currently loading listing finishes, without starting
    /// a second listing.
    pub fn queue_select(&mut self, path: PathBuf) {
        self.active_mut().pending_rename = Some((path, false));
    }

    /// Feeds one chunk of a listing. Chunks from a superseded request, or for a closed tab, are
    /// ignored. `first` replaces the entries (keeping selection for ids that are still there);
    /// later chunks append. `last` marks the end of the listing.
    pub fn apply_listing(
        &mut self,
        tab: TabId,
        generation: u64,
        chunk: Vec<Entry>,
        first: bool,
        last: bool,
    ) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) else {
            return;
        };
        if generation != t.generation {
            return;
        }
        if first {
            t.entries.clear();
        }
        t.entries.extend(chunk);
        if last {
            t.loading = false;
        }
        // While streaming, re-sorting after every chunk would cost O(n²) overall. Rebuild when the
        // list has grown by a quarter (and on the first and last chunk), which is O(n log n) in
        // total while still showing rows soon after they arrive.
        let grown = t.entries.len().saturating_sub(t.built_len);
        if first || last || grown * 4 >= t.built_len {
            t.rebuild_view();
        }
        if last {
            t.apply_pending_rename();
        }
    }
}

impl Explorer {
    /// A listing failed. Ignored if it has been superseded. The tab shows the error and an empty
    /// folder instead of the previous folder's entries.
    pub fn apply_error(&mut self, tab: TabId, generation: u64, message: String) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) else {
            return;
        };
        if generation != t.generation {
            return;
        }
        t.loading = false;
        t.error = Some(message);
        t.entries.clear();
        t.selection.clear();
        t.focus = None;
        t.anchor = None;
        t.rebuild_view();
    }
}

enum Reveal {
    Rename,
    Select,
}

fn is_zip_name(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("rar"))
}

pub mod menu;

#[cfg(test)]
mod tests;
