//! Dedicated Disk & Space Analyzer state and uncapped background graph builder.

use crate::app::{App, Msg};
use std::collections::{HashMap, HashSet};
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
    pub by_path: HashMap<PathBuf, NodeId>,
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
}

#[derive(Default)]
pub struct DiskAnalyzerState {
    pub open: bool,
    pub root: PathBuf,
    pub scanning: bool,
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
pub fn build_graph(root: &Path, cancel: &AtomicBool) -> Option<DiskGraph> {
    let mut nodes: Vec<DiskGraphNode> = Vec::with_capacity(1024);
    let mut by_path: HashMap<PathBuf, NodeId> = HashMap::with_capacity(1024);

    let root_buf = root.to_path_buf();
    let root_id: NodeId = 0;
    nodes.push(DiskGraphNode {
        id: root_id,
        parent: None,
        name: display_name(root),
        path: root_buf.clone(),
        size: 0,
        files: 0,
        dirs: 0,
        is_dir: true,
        children: Vec::new(),
    });
    by_path.insert(root_buf, root_id);

    // BFS queue guarantees every parent has a smaller NodeId than its children,
    // which lets us aggregate sizes bottom-up in a single reverse pass.
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root_id);

    while let Some(dir_id) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let dir_path = nodes[dir_id].path.clone();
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
            let id = nodes.len();
            nodes.push(DiskGraphNode {
                id,
                parent: Some(dir_id),
                name: display_name(&p),
                path: p.clone(),
                size: if is_file { meta.len() } else { 0 },
                files: u64::from(is_file),
                dirs: 0,
                is_dir,
                children: Vec::new(),
            });
            by_path.insert(p, id);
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
        by_path,
    })
}

impl App {
    pub fn open_disk_analyzer(&mut self, path: PathBuf) {
        if let Some(graph) = &self.disk_analyzer.graph
            && let Some(&id) = graph.by_path.get(&path)
        {
            self.disk_analyzer.open = true;
            self.focus_disk_node(id);
            return;
        }
        self.start_disk_scan(path);
    }

    pub fn rescan_disk_analyzer(&mut self) {
        let root = self.disk_analyzer.root.clone();
        self.start_disk_scan(root);
    }

    fn start_disk_scan(&mut self, path: PathBuf) {
        if let Some(prev) = self.disk_analyzer.cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.disk_analyzer.open = true;
        self.disk_analyzer.root = path.clone();
        self.disk_analyzer.scanning = true;
        self.disk_analyzer.graph = None;
        self.disk_analyzer.focused = 0;
        self.disk_analyzer.cancel = Some(cancel.clone());
        self.disk_analyzer.expanded.clear();

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = rune::task::spawn("trailmix-disk-analyzer", move || {
            let Some(graph) = build_graph(&path, &cancel) else {
                return;
            };
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = tx.send(Msg::DiskScanDone { root: path, graph });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn on_disk_scan_done(&mut self, root: PathBuf, graph: DiskGraph) {
        if self.disk_analyzer.open && self.disk_analyzer.root == root {
            let root_id = graph.root;
            self.disk_analyzer.graph = Some(graph);
            self.disk_analyzer.focused = root_id;
            self.disk_analyzer.expanded.clear();
            self.disk_analyzer.expanded.insert(root_id);
            self.disk_analyzer.scanning = false;
            self.disk_analyzer.cancel = None;
        }
    }

    pub fn close_disk_analyzer(&mut self) {
        if let Some(prev) = self.disk_analyzer.cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.disk_analyzer.open = false;
    }

    pub fn focus_disk_node(&mut self, id: NodeId) {
        self.disk_analyzer.focused = id;
        self.disk_analyzer.expanded.insert(id);
    }

    pub fn focus_disk_parent(&mut self) {
        if let Some(graph) = &self.disk_analyzer.graph
            && let Some(parent_id) = graph.node(self.disk_analyzer.focused).parent
        {
            self.focus_disk_node(parent_id);
            return;
        }
        if let Some(parent_path) = self.disk_analyzer.root.parent().map(|p| p.to_path_buf()) {
            self.start_disk_scan(parent_path);
        }
    }

    pub fn toggle_disk_node(&mut self, id: NodeId) {
        if !self.disk_analyzer.expanded.remove(&id) {
            self.disk_analyzer.expanded.insert(id);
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
        let graph = build_graph(&dir, &cancel).expect("graph built");
        let root = graph.node(graph.root);
        assert_eq!(root.size, 550);
        assert_eq!(root.files, 3);
        assert_eq!(root.dirs, 3);
        assert_eq!(root.children.len(), 3);
        // Largest child first: alpha (400) > beta (100) > root.txt (50)
        assert_eq!(graph.node(root.children[0]).name, "alpha");
        assert_eq!(graph.node(root.children[1]).name, "beta");
        assert_eq!(graph.node(root.children[2]).name, "root.txt");

        let nested_id = *graph.by_path.get(&dir.join("alpha/nested")).unwrap();
        let chain = graph.ancestors(nested_id);
        assert_eq!(chain.len(), 3);
        assert_eq!(chain[0], graph.root);
        assert_eq!(chain[2], nested_id);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
