//! Bulk rename: turn a list of names into new names by rules, check the result, and apply it
//! safely. The planner is pure (names in, names out) so the dialog can show a live preview.

use crate::ops::{self, OpError, Undo, Undos};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseMode {
    #[default]
    Keep,
    Lower,
    Upper,
    /// First letter of each word upper, the rest lower.
    Title,
}

/// Where the running number goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NumberAt {
    #[default]
    Off,
    /// `name 001.ext`
    End,
    /// `001 name.ext`
    Start,
}

/// Everything the dialog can ask for. Rules apply in a fixed order: find/replace, case,
/// prefix/suffix, numbering. The extension is left alone unless `include_extension` is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    pub case: CaseMode,
    pub prefix: String,
    pub suffix: String,
    pub number: NumberAt,
    pub start: u32,
    pub step: u32,
    /// Minimum digits (`3` gives `007`).
    pub digits: u32,
    pub include_extension: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            find: String::new(),
            replace: String::new(),
            match_case: false,
            case: CaseMode::Keep,
            prefix: String::new(),
            suffix: String::new(),
            number: NumberAt::Off,
            start: 1,
            step: 1,
            digits: 1,
            include_extension: false,
        }
    }
}

impl Rules {
    /// Whether any rule would change anything.
    pub fn is_noop(&self) -> bool {
        self.find.is_empty()
            && self.case == CaseMode::Keep
            && self.prefix.is_empty()
            && self.suffix.is_empty()
            && self.number == NumberAt::Off
    }
}

/// Splits `name.ext` into `("name", ".ext")`; a leading dot (`.bashrc`) is part of the stem.
pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn replace_all(hay: &str, find: &str, with: &str, match_case: bool) -> String {
    if find.is_empty() {
        return hay.to_string();
    }
    if match_case {
        return hay.replace(find, with);
    }
    // Case-insensitive on chars (ASCII + simple Unicode lowercase), keeping unmatched text as is.
    let hay_chars: Vec<char> = hay.chars().collect();
    let find_l: Vec<char> = find.chars().flat_map(char::to_lowercase).collect();
    let mut out = String::new();
    let mut i = 0;
    'outer: while i < hay_chars.len() {
        let mut j = i;
        let mut k = 0;
        while k < find_l.len() && j < hay_chars.len() {
            let lower: Vec<char> = hay_chars[j].to_lowercase().collect();
            if find_l[k..].len() < lower.len() || find_l[k..k + lower.len()] != lower[..] {
                out.push(hay_chars[i]);
                i += 1;
                continue 'outer;
            }
            k += lower.len();
            j += 1;
        }
        if k == find_l.len() {
            out.push_str(with);
            i = j;
        } else {
            out.push(hay_chars[i]);
            i += 1;
        }
    }
    out
}

fn recase(s: &str, mode: CaseMode) -> String {
    match mode {
        CaseMode::Keep => s.to_string(),
        CaseMode::Lower => s.to_lowercase(),
        CaseMode::Upper => s.to_uppercase(),
        CaseMode::Title => {
            let mut out = String::new();
            let mut new_word = true;
            for c in s.chars() {
                if c.is_alphanumeric() {
                    if new_word {
                        out.extend(c.to_uppercase());
                    } else {
                        out.extend(c.to_lowercase());
                    }
                    new_word = false;
                } else {
                    out.push(c);
                    new_word = true;
                }
            }
            out
        }
    }
}

/// The new name for item number `index` (0-based).
pub fn apply(name: &str, index: usize, r: &Rules) -> String {
    let (stem, ext) = if r.include_extension {
        (name, "")
    } else {
        split_ext(name)
    };
    let mut s = replace_all(stem, &r.find, &r.replace, r.match_case);
    s = recase(&s, r.case);
    s = format!("{}{}{}", r.prefix, s, r.suffix);
    if r.number != NumberAt::Off {
        let n = r.start as u64 + index as u64 * r.step as u64;
        let num = format!("{n:0width$}", width = r.digits.clamp(1, 12) as usize);
        s = match r.number {
            NumberAt::End => format!("{s} {num}"),
            NumberAt::Start => format!("{num} {s}"),
            NumberAt::Off => s,
        };
    }
    format!("{s}{ext}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Unchanged,
    Ok,
    /// Cannot be applied; the text says why.
    Problem(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub old: String,
    pub new: String,
    pub status: Status,
}

fn fold(s: &str) -> String {
    // Case-insensitive compare: Windows and macOS file systems treat `A.txt` and `a.txt` as one.
    s.to_lowercase()
}

/// Previews renaming `names` (in order) in a folder that also holds `others` (names not being
/// renamed). Flags invalid names, two items ending up with one name, and clashes with an item
/// that stays.
pub fn preview(names: &[String], others: &[String], r: &Rules) -> Vec<Preview> {
    use std::collections::{HashMap, HashSet};
    let news: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, n)| apply(n, i, r))
        .collect();
    let mut new_counts: HashMap<String, usize> = HashMap::with_capacity(news.len());
    for n in &news {
        *new_counts.entry(fold(n)).or_insert(0) += 1;
    }
    let other_set: HashSet<String> = others.iter().map(|o| fold(o)).collect();
    let mut out = Vec::with_capacity(names.len());
    for (old, new) in names.iter().zip(&news) {
        let folded = fold(new);
        let status = if old == new {
            Status::Unchanged
        } else if let Err(why) = ops::validate_name(new) {
            Status::Problem(why)
        } else if new_counts.get(&folded).copied().unwrap_or(0) > 1 {
            Status::Problem(format!("`{new}` would be used twice"))
        } else if other_set.contains(&folded) {
            Status::Problem(format!("`{new}` already exists"))
        } else {
            Status::Ok
        };
        out.push(Preview {
            old: old.clone(),
            new: new.clone(),
            status,
        });
    }
    out
}

/// Renames every `(path, new name)` in one folder. Safe for swaps and chains (`a→b`, `b→c`,
/// `b→a`): items first move to unique temporary names, then to their final ones. Nothing is
/// overwritten; if a step fails, what was done is rolled back and the error returned. The steps
/// come back as undo entries (apply them in reverse).
pub fn rename_many(renames: &[(PathBuf, String)]) -> Result<Undos, OpError> {
    for (p, n) in renames {
        ops::validate_name(n).map_err(OpError::Invalid)?;
        if p.parent().is_none() {
            return Err(OpError::Invalid("cannot rename a root".into()));
        }
    }
    let todo: Vec<&(PathBuf, String)> = renames
        .iter()
        .filter(|(p, n)| {
            p.file_name()
                .is_none_or(|f| f.to_string_lossy() != n.as_str())
        })
        .collect();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new(); // (original, temp, final)
    let rollback = |staged: &[(PathBuf, PathBuf, PathBuf)], finished: usize| {
        // Phase 1: free every final name before restoring any original name (handles swaps).
        for (_, tmp, fin) in &staged[..finished] {
            let _ = fs::rename(fin, tmp);
        }
        // Phase 2: move every staged item back from its unique temp path.
        for (orig, tmp, _) in staged.iter().rev() {
            let _ = fs::rename(tmp, orig);
        }
    };
    for (n, (path, new)) in todo.iter().map(|t| (&t.0, &t.1)).enumerate() {
        let parent = path.parent().expect("checked above");
        let tmp = ops::unique_path(parent, &format!(".trailmix-rename-{n}.tmp"));
        if let Err(e) = fs::rename(path, &tmp) {
            rollback(&staged, 0);
            return Err(OpError::Io {
                path: path.clone(),
                source: e,
            });
        }
        staged.push((path.clone(), tmp, parent.join(new)));
    }
    for (finished, (_, tmp, fin)) in staged.iter().enumerate() {
        // Never overwrite: a clash with an item outside the batch aborts and rolls back.
        let clash = fs::symlink_metadata(fin).is_ok();
        let res = if clash {
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("`{}` already exists", fin.display()),
            ))
        } else {
            fs::rename(tmp, fin)
        };
        if let Err(e) = res {
            rollback(&staged, finished);
            return Err(OpError::Io {
                path: fin.clone(),
                source: e,
            });
        }
    }
    Ok(vec![Undo::RenameBack(
        staged
            .into_iter()
            .map(|(orig, _, fin)| (fin, orig))
            .collect(),
    )])
}

/// Folder and names of `paths`, for building a preview: the sibling names not in `paths`.
pub fn siblings_not_in(dir: &Path, paths: &[PathBuf]) -> Vec<String> {
    let mine: std::collections::HashSet<_> = paths.iter().collect();
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| !mine.contains(&e.path()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn find_replace_keeps_the_extension_and_ignores_case_unless_asked() {
        let r = Rules {
            find: "img".into(),
            replace: "photo".into(),
            ..Default::default()
        };
        assert_eq!(apply("IMG_001.jpg", 0, &r), "photo_001.jpg");
        assert_eq!(apply("my.img.png", 0, &r), "my.photo.png");
        let strict = Rules {
            match_case: true,
            ..r.clone()
        };
        assert_eq!(apply("IMG_001.jpg", 0, &strict), "IMG_001.jpg");
        // The extension is only touched on request.
        let all = Rules {
            find: "jpg".into(),
            replace: "jpeg".into(),
            include_extension: true,
            ..Default::default()
        };
        assert_eq!(apply("a.jpg", 0, &all), "a.jpeg");
        assert_eq!(
            apply(
                "a.jpg",
                0,
                &Rules {
                    find: "jpg".into(),
                    replace: "x".into(),
                    ..Default::default()
                }
            ),
            "a.jpg"
        );
    }

    #[test]
    fn case_prefix_suffix_and_numbering_compose_in_order() {
        let r = Rules {
            case: CaseMode::Title,
            prefix: "trip-".into(),
            suffix: "-final".into(),
            number: NumberAt::End,
            start: 7,
            step: 3,
            digits: 3,
            ..Default::default()
        };
        assert_eq!(apply("beach DAY", 0, &r), "trip-Beach Day-final 007");
        assert_eq!(apply("x.png", 2, &r), "trip-X-final 013.png");
        let front = Rules {
            number: NumberAt::Start,
            digits: 2,
            ..Default::default()
        };
        assert_eq!(apply("a.txt", 4, &front), "05 a.txt");
        assert_eq!(
            apply(
                ".bashrc",
                0,
                &Rules {
                    case: CaseMode::Upper,
                    ..Default::default()
                }
            ),
            ".BASHRC"
        );
    }

    #[test]
    fn preview_flags_duplicates_clashes_and_bad_names() {
        let r = Rules {
            find: "a".into(),
            replace: "b".into(),
            ..Default::default()
        };
        let p = preview(&names(&["a.txt", "b.txt", "c.txt"]), &names(&["z"]), &r);
        assert_eq!(
            p[0].status,
            Status::Problem("`b.txt` would be used twice".into())
        );
        assert_eq!(p[1].status, Status::Unchanged);
        assert_eq!(p[2].status, Status::Unchanged);
        // A clash with an item that is not being renamed (compared without case).
        let q = preview(&names(&["a.txt"]), &names(&["B.TXT"]), &r);
        assert!(matches!(&q[0].status, Status::Problem(m) if m.contains("already exists")));
        // Characters a file name cannot hold.
        let bad = Rules {
            replace: "x/y".into(),
            find: "a".into(),
            ..Default::default()
        };
        let p = preview(&names(&["a.txt"]), &[], &bad);
        assert!(matches!(&p[0].status, Status::Problem(_)));
        assert!(Rules::default().is_noop());
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trailmix-bulk-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn rename_many_handles_swaps_and_undo_restores_them() {
        let d = scratch("swap");
        fs::write(d.join("a.txt"), "A").unwrap();
        fs::write(d.join("b.txt"), "B").unwrap();
        let undos = rename_many(&[
            (d.join("a.txt"), "b.txt".into()),
            (d.join("b.txt"), "a.txt".into()),
        ])
        .unwrap();
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "B");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "A");
        assert_eq!(undos.len(), 1, "a single undo step");
        struct NoTrash;
        impl ops::TrashBackend for NoTrash {
            fn trash(&self, _: &Path) -> std::io::Result<()> {
                unreachable!()
            }
            fn restore(&self, _: &Path) -> std::io::Result<()> {
                unreachable!()
            }
        }
        ops::undo(&undos[0], &NoTrash).unwrap();
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "B");
    }

    #[test]
    fn rename_many_never_overwrites_and_rolls_back_on_a_clash() {
        let d = scratch("clash");
        fs::write(d.join("a.txt"), "A").unwrap();
        fs::write(d.join("b.txt"), "B").unwrap();
        fs::write(d.join("keep.txt"), "K").unwrap();
        let err = rename_many(&[
            (d.join("a.txt"), "x.txt".into()),
            (d.join("b.txt"), "keep.txt".into()),
        ]);
        assert!(err.is_err());
        // Everything is back where it was, and nothing was overwritten.
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "B");
        assert_eq!(fs::read_to_string(d.join("keep.txt")).unwrap(), "K");
        assert!(!d.join("x.txt").exists());
        let leftovers: Vec<_> = fs::read_dir(&d).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 3, "no temp files are left behind");
    }

    #[test]
    fn rename_many_rolls_back_swap_when_later_item_clashes() {
        let d = scratch("swap-clash");
        fs::write(d.join("a.txt"), "A").unwrap();
        fs::write(d.join("b.txt"), "B").unwrap();
        fs::write(d.join("c.txt"), "C").unwrap();
        fs::write(d.join("keep.txt"), "K").unwrap();
        let err = rename_many(&[
            (d.join("a.txt"), "b.txt".into()),
            (d.join("b.txt"), "a.txt".into()),
            (d.join("c.txt"), "keep.txt".into()),
        ]);
        assert!(err.is_err());
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "B");
        assert_eq!(fs::read_to_string(d.join("c.txt")).unwrap(), "C");
        assert_eq!(fs::read_to_string(d.join("keep.txt")).unwrap(), "K");
        assert_eq!(fs::read_dir(&d).unwrap().flatten().count(), 4);
    }

    #[test]
    fn siblings_exclude_the_renamed_items() {
        let d = scratch("sib");
        for n in ["a", "b", "c"] {
            fs::write(d.join(n), "").unwrap();
        }
        let mut s = siblings_not_in(&d, &[d.join("a")]);
        s.sort();
        assert_eq!(s, ["b", "c"]);
    }
}
