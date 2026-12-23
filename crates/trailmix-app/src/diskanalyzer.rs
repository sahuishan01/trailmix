//! Dedicated Disk & Space Analyzer state and bounded background tree scanner.

use crate::app::{App, Msg};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const MAX_SCAN_ENTRIES: usize = 100_000;

#[derive(Clone, Debug)]
pub struct DiskNode {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub files: u64,
    pub is_dir: bool,
    pub children: Vec<DiskNode>,
}

#[derive(Default)]
pub struct DiskAnalyzerState {
    pub open: bool,
    pub root: PathBuf,
    pub scanning: bool,
    pub tree: Option<DiskNode>,
    pub expanded: HashSet<PathBuf>,
    pub truncated: bool,
}

/// Scans `root` into a size-sorted tree of files and folders, skipping symlinks and capping
/// total entries visited at `MAX_SCAN_ENTRIES`.
pub fn scan_tree(root: &Path) -> (DiskNode, bool) {
    let mut seen = 0usize;
    let mut truncated = false;
    let node = scan_node(root, &mut seen, &mut truncated);
    (node, truncated)
}

fn scan_node(path: &Path, seen: &mut usize, truncated: &mut bool) -> DiskNode {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string());
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return DiskNode {
            name,
            path: path.to_path_buf(),
            size: 0,
            files: 0,
            is_dir: false,
            children: Vec::new(),
        };
    };
    if meta.file_type().is_symlink() {
        return DiskNode {
            name,
            path: path.to_path_buf(),
            size: 0,
            files: 0,
            is_dir: false,
            children: Vec::new(),
        };
    }
    if meta.is_file() {
        return DiskNode {
            name,
            path: path.to_path_buf(),
            size: meta.len(),
            files: 1,
            is_dir: false,
            children: Vec::new(),
        };
    }
    if !meta.is_dir() {
        return DiskNode {
            name,
            path: path.to_path_buf(),
            size: 0,
            files: 0,
            is_dir: false,
            children: Vec::new(),
        };
    }

    let mut children = Vec::new();
    let mut total_size = 0u64;
    let mut total_files = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for entry in rd.flatten() {
            if *seen >= MAX_SCAN_ENTRIES {
                *truncated = true;
                break;
            }
            *seen += 1;
            let child = scan_node(&entry.path(), seen, truncated);
            total_size = total_size.saturating_add(child.size);
            total_files = total_files.saturating_add(child.files);
            children.push(child);
        }
    }
    children.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    DiskNode {
        name,
        path: path.to_path_buf(),
        size: total_size,
        files: total_files,
        is_dir: true,
        children,
    }
}

impl App {
    pub fn open_disk_analyzer(&mut self, path: PathBuf) {
        self.disk_analyzer.open = true;
        self.disk_analyzer.root = path.clone();
        self.disk_analyzer.scanning = true;
        self.disk_analyzer.tree = None;
        self.disk_analyzer.truncated = false;
        self.disk_analyzer.expanded.clear();
        self.disk_analyzer.expanded.insert(path.clone());

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = rune::task::spawn("trailmix-disk-analyzer", move || {
            let (tree, truncated) = scan_tree(&path);
            let _ = tx.send(Msg::DiskScanDone {
                root: path,
                tree,
                truncated,
            });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn on_disk_scan_done(&mut self, root: PathBuf, tree: DiskNode, truncated: bool) {
        if self.disk_analyzer.open && self.disk_analyzer.root == root {
            self.disk_analyzer.tree = Some(tree);
            self.disk_analyzer.scanning = false;
            self.disk_analyzer.truncated = truncated;
        }
    }

    pub fn close_disk_analyzer(&mut self) {
        self.disk_analyzer.open = false;
    }

    pub fn toggle_disk_node(&mut self, path: PathBuf) {
        if !self.disk_analyzer.expanded.remove(&path) {
            self.disk_analyzer.expanded.insert(path);
        }
    }
}
