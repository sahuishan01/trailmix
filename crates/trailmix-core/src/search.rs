//! Searching a folder and everything inside it, by name or (opt-in) by file contents. Runs on a
//! worker thread, reports in batches, can be cancelled and never follows links. Content
//! search reads only small text files (see `CONTENT_MAX_BYTES`) and skips anything binary.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    /// For content search: the first matching line (1-based) and its text, trimmed.
    pub line: Option<(usize, String)>,
}

/// Files larger than this are not opened by a content search.
pub const CONTENT_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub show_hidden: bool,
    /// Stop after this many hits and say so.
    pub max_hits: usize,
    /// Match the query inside files (plain text, ignoring case) instead of in names.
    pub contents: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            show_hidden: false,
            max_hits: 5000,
            contents: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchEnd {
    pub scanned: u64,
    /// More matches existed than `max_hits`.
    pub truncated: bool,
    pub cancelled: bool,
}

/// A name matcher: a plain word matches anywhere in the name; `*` and `?` make it a pattern
/// that must match the whole name. Both ignore case.
pub struct Matcher {
    pat: Vec<char>,
    wild: bool,
}

impl Matcher {
    pub fn new(query: &str) -> Option<Matcher> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        Some(Matcher {
            pat: q.chars().flat_map(|c| c.to_lowercase()).collect(),
            wild: q.contains(['*', '?']),
        })
    }

    pub fn is_match(&self, name: &str) -> bool {
        if !self.wild && self.pat.iter().all(|c| c.is_ascii()) && name.is_ascii() {
            let pat_len = self.pat.len();
            let nb = name.as_bytes();
            if pat_len > nb.len() {
                return false;
            }
            return nb.windows(pat_len).any(|w| {
                w.iter()
                    .zip(&self.pat)
                    .all(|(&b, &p)| (b as char).to_ascii_lowercase() == p)
            });
        }
        let n: Vec<char> = name.chars().flat_map(|c| c.to_lowercase()).collect();
        if self.wild {
            glob(&self.pat, &n)
        } else {
            n.windows(self.pat.len()).any(|w| w == self.pat.as_slice())
        }
    }
}

fn glob(p: &[char], n: &[char]) -> bool {
    // Iterative wildcard match with backtracking to the last `*`.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn is_hidden(name: &str, entry: &fs::DirEntry) -> bool {
    // Match `list::is_hidden` on each platform: Windows uses FILE_ATTRIBUTE_HIDDEN from the
    // already-populated `DirEntry::metadata()` (zero extra syscall); Unix uses leading `.`.
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = name;
        entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & 0x2 != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        name.starts_with('.')
    }
}

/// The first line of a small text file containing `needle` (already lowercase).
fn first_line_with(path: &Path, needle: &str) -> Option<(usize, String)> {
    use std::io::Read;
    let f = fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > CONTENT_MAX_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    f.take(CONTENT_MAX_BYTES).read_to_end(&mut buf).ok()?;
    // Binary files (a NUL early on) are skipped, as are ones that are not UTF-8 text.
    if buf[..buf.len().min(8192)].contains(&0) {
        return None;
    }
    let text = std::str::from_utf8(&buf).ok()?;
    text.lines().enumerate().find_map(|(i, l)| {
        l.to_lowercase().contains(needle).then(|| {
            let t: String = l.trim().chars().take(160).collect();
            (i + 1, t)
        })
    })
}

/// Breadth-first, so shallow matches arrive first. `emit` gets batches of hits.
pub fn search(
    root: &Path,
    query: &str,
    opts: &SearchOptions,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Vec<Hit>),
) -> SearchEnd {
    let mut end = SearchEnd::default();
    let Some(m) = Matcher::new(query) else {
        return end;
    };
    let needle = query.trim().to_lowercase();
    let mut queue = VecDeque::from([root.to_path_buf()]);
    let mut batch: Vec<Hit> = Vec::new();
    let mut total = 0usize;
    'walk: while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            end.cancelled = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                end.cancelled = true;
                break 'walk;
            }
            end.scanned += 1;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !opts.show_hidden && is_hidden(&name, &entry) {
                continue;
            }
            // `file_type` does not follow links, so a link to a folder is a hit but not descended.
            let Ok(ft) = entry.file_type() else { continue };
            let is_dir = ft.is_dir();
            let mut line = None;
            let matched = if opts.contents {
                ft.is_file() && {
                    line = first_line_with(&entry.path(), &needle);
                    line.is_some()
                }
            } else {
                m.is_match(&name)
            };
            if matched {
                if total >= opts.max_hits {
                    end.truncated = true;
                    break 'walk;
                }
                total += 1;
                batch.push(Hit {
                    path: entry.path(),
                    is_dir,
                    line,
                });
                if batch.len() >= 50 {
                    emit(std::mem::take(&mut batch));
                }
            }
            if is_dir {
                queue.push_back(entry.path());
            }
        }
    }
    if !batch.is_empty() {
        emit(batch);
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn tree(name: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "trailmix-search-{}-{name}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a/deep/deeper")).unwrap();
        fs::create_dir_all(d.join(".hidden")).unwrap();
        for f in [
            "Report.txt",
            "a/report-2.md",
            "a/deep/REPORT.pdf",
            "a/deep/deeper/notes.txt",
            ".hidden/report.txt",
            ".dotreport",
        ] {
            fs::write(d.join(f), "x").unwrap();
        }
        d
    }

    fn run(root: &Path, q: &str, o: &SearchOptions) -> (Vec<Hit>, SearchEnd) {
        let mut hits = Vec::new();
        let end = search(root, q, o, &AtomicBool::new(false), &mut |b| hits.extend(b));
        (hits, end)
    }

    fn rel(root: &Path, hits: &[Hit]) -> Vec<String> {
        let mut v: Vec<String> = hits
            .iter()
            .map(|h| {
                h.path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn finds_by_name_in_subfolders_ignoring_case_and_hidden_by_default() {
        let d = tree("basic");
        let (hits, end) = run(&d, "report", &SearchOptions::default());
        assert!(!end.truncated && !end.cancelled);
        #[cfg(not(windows))]
        assert_eq!(
            rel(&d, &hits),
            ["Report.txt", "a/deep/REPORT.pdf", "a/report-2.md"]
        );
        #[cfg(windows)]
        assert_eq!(
            rel(&d, &hits),
            [
                ".dotreport",
                ".hidden/report.txt",
                "Report.txt",
                "a/deep/REPORT.pdf",
                "a/report-2.md"
            ]
        );
        let (hits, _) = run(
            &d,
            "report",
            &SearchOptions {
                show_hidden: true,
                ..Default::default()
            },
        );
        assert_eq!(hits.len(), 5);
    }

    #[test]
    fn wildcards_match_the_whole_name() {
        let d = tree("wild");
        #[cfg(not(windows))]
        assert_eq!(
            rel(&d, &run(&d, "*.txt", &SearchOptions::default()).0),
            ["Report.txt", "a/deep/deeper/notes.txt"]
        );
        #[cfg(windows)]
        assert_eq!(
            rel(&d, &run(&d, "*.txt", &SearchOptions::default()).0),
            [
                ".hidden/report.txt",
                "Report.txt",
                "a/deep/deeper/notes.txt"
            ]
        );
        assert_eq!(
            rel(&d, &run(&d, "report-?.md", &SearchOptions::default()).0),
            ["a/report-2.md"]
        );
        let expected_plain = if cfg!(windows) { 5 } else { 3 };
        assert_eq!(
            run(&d, "report", &SearchOptions::default()).0.len(),
            expected_plain,
            "plain words match anywhere"
        );
        assert!(
            run(&d, "port*", &SearchOptions::default()).0.is_empty(),
            "patterns must match from the start"
        );
    }

    #[test]
    fn shallow_hits_come_first_and_folders_are_flagged() {
        let d = tree("order");
        let (hits, _) = run(&d, "deep", &SearchOptions::default());
        assert_eq!(hits[0].path, d.join("a/deep"));
        assert!(hits[0].is_dir);
        assert_eq!(hits[1].path, d.join("a/deep/deeper"));
    }

    #[test]
    fn the_hit_limit_truncates_and_cancel_stops() {
        let d = tree("limit");
        let (hits, end) = run(
            &d,
            "t",
            &SearchOptions {
                max_hits: 2,
                ..Default::default()
            },
        );
        assert_eq!(hits.len(), 2);
        assert!(end.truncated);
        let cancel = AtomicBool::new(true);
        let mut got = 0;
        let end = search(&d, "report", &SearchOptions::default(), &cancel, &mut |b| {
            got += b.len()
        });
        assert!(end.cancelled);
        assert_eq!(got, 0);
    }

    #[test]
    fn an_empty_query_and_a_missing_folder_are_harmless() {
        let d = tree("empty");
        assert!(run(&d, "  ", &SearchOptions::default()).0.is_empty());
        assert!(
            run(&d.join("nope"), "x", &SearchOptions::default())
                .0
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_to_folders_are_not_followed() {
        let d = tree("link");
        std::os::unix::fs::symlink(&d, d.join("a/loop")).unwrap();
        let (hits, end) = run(&d, "notes", &SearchOptions::default());
        assert_eq!(hits.len(), 1, "the loop is not walked");
        assert!(end.scanned < 100);
    }

    #[test]
    fn content_search_finds_text_skips_binary_and_big_files_and_reports_the_line() {
        let d = tree("content");
        fs::write(d.join("a/code.rs"), "fn main() {\n    let NeedLe = 1;\n}\n").unwrap();
        fs::write(d.join("bin.dat"), b"needle\0\0\0").unwrap();
        fs::write(d.join("big.txt"), "needle ".repeat(400_000)).unwrap();
        let o = SearchOptions {
            contents: true,
            ..Default::default()
        };
        let (hits, _) = run(&d, "needle", &o);
        assert_eq!(rel(&d, &hits), ["a/code.rs"]);
        assert_eq!(hits[0].line, Some((2, "let NeedLe = 1;".to_string())));
        // Names do not matter in this mode, and an empty query finds nothing.
        assert!(run(&d, "report", &o).0.is_empty());
        assert!(run(&d, "  ", &o).0.is_empty());
    }
}
