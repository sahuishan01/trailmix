//! Dedicated Disk & Space Analyzer state and uncapped background graph builder.

use crate::app::{App, Msg};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub type NodeId = usize;

#[derive(Clone, Debug)]
pub struct DiskGraphNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub files: u64,
    pub dirs: u64,
    pub is_dir: bool,
    pub children: Vec<NodeId>,
}

#[derive(Clone, Debug)]
pub struct DiskGraph {
    pub nodes: Vec<DiskGraphNode>,
    pub root: NodeId,
}

impl DiskGraph {
    pub fn node(&self, id: NodeId) -> &DiskGraphNode {
        &self.nodes[id]
    }

    pub fn ancestors(&self, mut id: NodeId) -> Vec<NodeId> {
        let mut chain = Vec::new();
        loop {
            chain.push(id);
            match self.nodes[id].parent {
                Some(p) => id = p,
                None => break,
            }
        }
        chain.reverse();
        chain
    }

    pub fn total_nodes(&self) -> usize {
        self.nodes.len()
    }

    /// Removes `id` and its descendants from the graph and updates only `id`'s ancestor chain
    /// (size, file count, dir count, and child sort order) without re-scanning anything.
    /// Returns `Some(parent_id)` on success, or `None` if `id` is the graph root or already detached.
    pub fn remove_subtree(&mut self, id: NodeId) -> Option<NodeId> {
        let parent_id = self.nodes.get(id)?.parent?;
        let delta_size = self.nodes[id].size;
        let delta_files = self.nodes[id].files;
        let delta_dirs = self.nodes[id].dirs + u64::from(self.nodes[id].is_dir);

        self.nodes[parent_id].children.retain(|&c| c != id);

        // Detach the deleted subtree.
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            let kids = std::mem::take(&mut self.nodes[cur].children);
            stack.extend(kids);
            self.nodes[cur].parent = None;
            self.nodes[cur].size = 0;
            self.nodes[cur].files = 0;
            self.nodes[cur].dirs = 0;
        }

        // Update only the ancestor chain from `parent_id` up to `root`.
        let mut anc = Some(parent_id);
        while let Some(pid) = anc {
            self.nodes[pid].size = self.nodes[pid].size.saturating_sub(delta_size);
            self.nodes[pid].files = self.nodes[pid].files.saturating_sub(delta_files);
            self.nodes[pid].dirs = self.nodes[pid].dirs.saturating_sub(delta_dirs);
            if self.nodes[pid].children.len() > 1 {
                let mut kids = std::mem::take(&mut self.nodes[pid].children);
                kids.sort_by(|&a, &b| {
                    self.nodes[b]
                        .size
                        .cmp(&self.nodes[a].size)
                        .then_with(|| self.nodes[a].name.cmp(&self.nodes[b].name))
                });
                self.nodes[pid].children = kids;
            }
            anc = self.nodes[pid].parent;
        }

        Some(parent_id)
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiskScanProgress {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub current_path: String,
}

#[derive(Default)]
pub struct DiskAnalyzerState {
    pub id: u64,
    /// Monotonic generation bumped on every scan/rescan so stale progress, done, and delete
    /// completions from an earlier graph are ignored instead of corrupting a new graph.
    pub scan_id: u64,
    pub root: PathBuf,
    pub scanning: bool,
    pub progress: DiskScanProgress,
    pub graph: Option<DiskGraph>,
    pub focused: NodeId,
    pub expanded: HashSet<NodeId>,
    pub cancel: Option<Arc<AtomicBool>>,
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

/// Walks every accessible entry under `root` (skipping symlinks to avoid cycles) and builds an
/// arena-indexed `DiskGraph` with parent/child edges, path lookup, and aggregated sizes/counts.
///
/// Uses an explicit stack so deeply nested directory trees never overflow the call stack.
/// Returns `None` if cancelled before completion.
pub fn build_graph(
    root: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(DiskScanProgress),
) -> Option<DiskGraph> {
    let mut nodes: Vec<DiskGraphNode> = Vec::with_capacity(1024);

    let root_buf = root.to_path_buf();
    let root_id: NodeId = 0;
    nodes.push(DiskGraphNode {
        id: root_id,
        parent: None,
        name: display_name(root),
        path: root_buf,
        size: 0,
        files: 0,
        dirs: 0,
        is_dir: true,
        children: Vec::new(),
    });

    // BFS queue guarantees every parent has a smaller NodeId than its children,
    // which lets us aggregate sizes bottom-up in a single reverse pass.
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root_id);

    let mut total_files = 0u64;
    let mut total_dirs = 0u64;
    let mut total_bytes = 0u64;
    let mut last_report = std::time::Instant::now();
    let report_interval = std::time::Duration::from_millis(100);

    while let Some(dir_id) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let dir_path = nodes[dir_id].path.clone();
        if last_report.elapsed() >= report_interval {
            on_progress(DiskScanProgress {
                files: total_files,
                dirs: total_dirs,
                bytes: total_bytes,
                current_path: dir_path.display().to_string(),
            });
            last_report = std::time::Instant::now();
        }
        let Ok(rd) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        let mut child_ids = Vec::new();
        for entry in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let p = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let is_dir = meta.is_dir();
            let is_file = meta.is_file();
            if !is_dir && !is_file {
                continue;
            }
            let len = if is_file { meta.len() } else { 0 };
            if is_file {
                total_files = total_files.saturating_add(1);
                total_bytes = total_bytes.saturating_add(len);
            } else {
                total_dirs = total_dirs.saturating_add(1);
            }
            let id = nodes.len();
            nodes.push(DiskGraphNode {
                id,
                parent: Some(dir_id),
                name: display_name(&p),
                path: p.clone(),
                size: len,
                files: u64::from(is_file),
                dirs: 0,
                is_dir,
                children: Vec::new(),
            });
            child_ids.push(id);
            if is_dir {
                queue.push_back(id);
            }
        }
        nodes[dir_id].children = child_ids;
    }

    // Bottom-up aggregation: since BFS assigns parent_id < child_id, reverse order
    // guarantees all children are finalized before their parent.
    for id in (0..nodes.len()).rev() {
        if let Some(parent_id) = nodes[id].parent {
            let sz = nodes[id].size;
            let fl = nodes[id].files;
            let dr = nodes[id].dirs + u64::from(nodes[id].is_dir);
            nodes[parent_id].size = nodes[parent_id].size.saturating_add(sz);
            nodes[parent_id].files = nodes[parent_id].files.saturating_add(fl);
            nodes[parent_id].dirs = nodes[parent_id].dirs.saturating_add(dr);
        }
    }

    // Sort each directory's children by descending size, then ascending name.
    for id in 0..nodes.len() {
        if nodes[id].children.len() > 1 {
            let mut kids = std::mem::take(&mut nodes[id].children);
            kids.sort_by(|&a, &b| {
                nodes[b]
                    .size
                    .cmp(&nodes[a].size)
                    .then_with(|| nodes[a].name.cmp(&nodes[b].name))
            });
            nodes[id].children = kids;
        }
    }

    Some(DiskGraph {
        nodes,
        root: root_id,
    })
}

impl App {
    pub fn disk_analyzer_by_id(&self, id: u64) -> Option<&DiskAnalyzerState> {
        self.disk_analyzers.iter().find(|da| da.id == id)
    }

    pub(crate) fn disk_analyzer_mut(&mut self, id: u64) -> Option<&mut DiskAnalyzerState> {
        self.disk_analyzers.iter_mut().find(|da| da.id == id)
    }

    pub fn open_disk_analyzer(&mut self, path: PathBuf) {
        // Reuse an already-open tab for the exact same root; otherwise open a new tab so
        // multiple folders can be analyzed and compared side by side.
        if let Some(id) = self
            .disk_analyzers
            .iter()
            .find(|da| da.root == path)
            .map(|da| da.id)
        {
            self.show_pane(crate::app::ActivePane::DiskAnalyzer(id));
            return;
        }
        let id = self.next_disk_analyzer_id;
        self.next_disk_analyzer_id = self.next_disk_analyzer_id.saturating_add(1);
        self.disk_analyzers.push(DiskAnalyzerState {
            id,
            root: path.clone(),
            ..Default::default()
        });
        self.start_disk_scan(id, path);
    }

    pub fn rescan_disk_analyzer(&mut self, tab_id: u64) {
        let Some(root) = self.disk_analyzer_by_id(tab_id).map(|da| da.root.clone()) else {
            return;
        };
        self.start_disk_scan(tab_id, root);
    }

    fn start_disk_scan(&mut self, tab_id: u64, path: PathBuf) {
        let Some(da) = self.disk_analyzer_mut(tab_id) else {
            return;
        };
        if let Some(prev) = da.cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        da.scan_id = da.scan_id.wrapping_add(1);
        let scan_id = da.scan_id;
        da.root = path.clone();
        da.scanning = true;
        da.progress = DiskScanProgress {
            current_path: path.display().to_string(),
            ..Default::default()
        };
        da.graph = None;
        da.focused = 0;
        da.cancel = Some(cancel.clone());
        da.expanded.clear();
        self.show_pane(crate::app::ActivePane::DiskAnalyzer(tab_id));

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = rune::task::spawn("trailmix-disk-analyzer", move || {
            let root_for_prog = path.clone();
            let tx_prog = tx.clone();
            let waker_prog = waker.clone();
            let Some(graph) = build_graph(&path, &cancel, |progress| {
                let _ = tx_prog.send(Msg::DiskScanProgress {
                    tab_id,
                    scan_id,
                    root: root_for_prog.clone(),
                    progress,
                });
                if let Some(w) = &waker_prog {
                    w();
                }
            }) else {
                return;
            };
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = tx.send(Msg::DiskScanDone {
                tab_id,
                scan_id,
                root: path,
                graph,
            });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn on_disk_scan_progress(
        &mut self,
        tab_id: u64,
        scan_id: u64,
        root: PathBuf,
        progress: DiskScanProgress,
    ) {
        if let Some(da) = self.disk_analyzer_mut(tab_id)
            && da.scanning
            && da.scan_id == scan_id
            && da.root == root
        {
            da.progress = progress;
        }
    }

    pub fn on_disk_scan_done(
        &mut self,
        tab_id: u64,
        scan_id: u64,
        root: PathBuf,
        graph: DiskGraph,
    ) {
        if let Some(da) = self.disk_analyzer_mut(tab_id)
            && da.scan_id == scan_id
            && da.root == root
        {
            let root_id = graph.root;
            da.graph = Some(graph);
            da.focused = root_id;
            da.expanded.clear();
            da.expanded.insert(root_id);
            da.scanning = false;
            da.cancel = None;
        }
    }

    pub fn close_disk_analyzer(&mut self, tab_id: u64) {
        if let Some(idx) = self.disk_analyzers.iter().position(|da| da.id == tab_id) {
            let mut da = self.disk_analyzers.remove(idx);
            if let Some(prev) = da.cancel.take() {
                prev.store(true, Ordering::Relaxed);
            }
            da.graph = None;
        }
        if self.active_pane == crate::app::ActivePane::DiskAnalyzer(tab_id) {
            let next = self
                .disk_analyzers
                .last()
                .map(|da| crate::app::ActivePane::DiskAnalyzer(da.id))
                .unwrap_or(crate::app::ActivePane::Files);
            self.show_pane(next);
        }
    }

    pub fn focus_disk_node(&mut self, tab_id: u64, id: NodeId) {
        if let Some(da) = self.disk_analyzer_mut(tab_id) {
            da.focused = id;
            da.expanded.insert(id);
        }
    }

    pub fn focus_disk_parent(&mut self, tab_id: u64) {
        let Some(da) = self.disk_analyzer_by_id(tab_id) else {
            return;
        };
        if let Some(graph) = &da.graph
            && let Some(parent_id) = graph.node(da.focused).parent
        {
            self.focus_disk_node(tab_id, parent_id);
            return;
        }
        if let Some(parent_path) = da.root.parent().map(|p| p.to_path_buf()) {
            self.start_disk_scan(tab_id, parent_path);
        }
    }

    pub fn toggle_disk_node(&mut self, tab_id: u64, id: NodeId) {
        if let Some(da) = self.disk_analyzer_mut(tab_id)
            && !da.expanded.remove(&id)
        {
            da.expanded.insert(id);
        }
    }

    pub fn delete_disk_node(&mut self, tab_id: u64, id: NodeId) {
        let Some(da) = self.disk_analyzer_by_id(tab_id) else {
            return;
        };
        let Some(graph) = &da.graph else {
            return;
        };
        if id == graph.root || graph.nodes.get(id).and_then(|n| n.parent).is_none() {
            return;
        }
        let scan_id = da.scan_id;
        let path = graph.node(id).path.clone();
        let root = da.root.clone();
        let trash = self.trash.clone();
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = rune::task::spawn("trailmix-disk-delete", move || {
            let result = trash.trash(&path).map_err(|e| e.to_string());
            let _ = tx.send(Msg::DiskDeleteDone {
                tab_id,
                scan_id,
                root,
                node_id: id,
                result,
            });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn on_disk_delete_done(
        &mut self,
        tab_id: u64,
        scan_id: u64,
        root: PathBuf,
        node_id: NodeId,
        result: Result<(), String>,
    ) {
        match result {
            Ok(()) => {
                let mut deleted_name = None;
                if let Some(da) = self.disk_analyzer_mut(tab_id)
                    && da.scan_id == scan_id
                    && da.root == root
                    && let Some(graph) = &mut da.graph
                    && node_id < graph.nodes.len()
                {
                    deleted_name = Some(graph.node(node_id).name.clone());
                    if let Some(parent_id) = graph.remove_subtree(node_id) {
                        da.expanded.remove(&node_id);
                        if da.focused == node_id {
                            da.focused = parent_id;
                        }
                    }
                }
                if let Some(name) = deleted_name {
                    self.info = Some(format!("Moved {name} to Trash"));
                }
                self.refresh_drive_space_debounced(std::time::Duration::ZERO);
            }
            Err(e) => {
                self.notice = Some(format!("Could not delete: {e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_graph_with_parent_child_edges_and_aggregated_sizes() {
        let dir =
            std::env::temp_dir().join(format!("trailmix-diskgraph-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("alpha/nested")).unwrap();
        std::fs::create_dir_all(dir.join("beta")).unwrap();
        std::fs::write(dir.join("alpha/nested/a.bin"), vec![0u8; 400]).unwrap();
        std::fs::write(dir.join("beta/b.bin"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("root.txt"), vec![0u8; 50]).unwrap();

        let cancel = AtomicBool::new(false);
        let graph = build_graph(&dir, &cancel, |_| {}).expect("graph built");
        let root = graph.node(graph.root);
        assert_eq!(root.size, 550);
        assert_eq!(root.files, 3);
        assert_eq!(root.dirs, 3);
        assert_eq!(root.children.len(), 3);
        // Largest child first: alpha (400) > beta (100) > root.txt (50)
        assert_eq!(graph.node(root.children[0]).name, "alpha");
        assert_eq!(graph.node(root.children[1]).name, "beta");
        assert_eq!(graph.node(root.children[2]).name, "root.txt");

        let find_id =
            |g: &DiskGraph, p: &Path| g.nodes.iter().find(|n| n.path == p).map(|n| n.id).unwrap();
        let nested_id = find_id(&graph, &dir.join("alpha/nested"));
        let chain = graph.ancestors(nested_id);
        assert_eq!(chain.len(), 3);
        assert_eq!(chain[0], graph.root);
        assert_eq!(chain[2], nested_id);

        // Delete `alpha/nested` and verify only its ancestors (`alpha` and `root`) are updated.
        let mut graph = graph;
        let alpha_id = find_id(&graph, &dir.join("alpha"));
        let beta_id = find_id(&graph, &dir.join("beta"));
        assert_eq!(graph.remove_subtree(nested_id), Some(alpha_id));
        assert!(graph.node(nested_id).parent.is_none());
        assert_eq!(graph.node(alpha_id).size, 0);
        assert_eq!(graph.node(alpha_id).files, 0);
        assert_eq!(graph.node(alpha_id).dirs, 0);
        assert_eq!(graph.node(beta_id).size, 100);
        assert_eq!(graph.node(graph.root).size, 150);
        assert_eq!(graph.node(graph.root).files, 2);
        assert_eq!(graph.node(graph.root).dirs, 2);
        // `beta` (100) is now sorted ahead of `root.txt` (50) and `alpha` (0).
        assert_eq!(graph.node(graph.node(graph.root).children[0]).name, "beta");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
