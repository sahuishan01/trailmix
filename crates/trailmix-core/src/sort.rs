use crate::list::{Entry, EntryKind};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Kind,
}

impl SortKey {
    /// The name used in saved files.
    pub fn id(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Modified => "modified",
            SortKey::Kind => "kind",
        }
    }

    pub fn from_id(id: &str) -> Option<SortKey> {
        Some(match id {
            "name" => SortKey::Name,
            "size" => SortKey::Size,
            "modified" => SortKey::Modified,
            "kind" => SortKey::Kind,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub key: SortKey,
    pub dir: SortDir,
}

impl Default for SortSpec {
    fn default() -> Self {
        SortSpec {
            key: SortKey::Name,
            dir: SortDir::Asc,
        }
    }
}

/// Case-insensitive comparison where digit runs compare by value (`file2` < `file10`),
/// without allocating during comparisons.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.chars(), b.chars());
    loop {
        let (sa, sb) = (ai.as_str(), bi.as_str());
        match (sa.chars().next(), sb.chars().next()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let da_len = sa.bytes().take_while(|b| b.is_ascii_digit()).count();
                let db_len = sb.bytes().take_while(|b| b.is_ascii_digit()).count();
                let na = sa[..da_len].trim_start_matches('0');
                let nb = sb[..db_len].trim_start_matches('0');
                let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if o != Ordering::Equal {
                    return o;
                }
                ai = sa[da_len..].chars();
                bi = sb[db_len..].chars();
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn ext(name: &str) -> &str {
    name.rsplit_once('.').map(|(_, e)| e).unwrap_or("")
}

/// Total order for `spec`: folders first whatever the key or direction, then the key, then name.
pub fn compare_entries(a: &Entry, b: &Entry, spec: SortSpec) -> Ordering {
    let dir_first = (b.kind == EntryKind::Dir).cmp(&(a.kind == EntryKind::Dir));
    if dir_first != Ordering::Equal {
        return dir_first;
    }
    let by_key = match spec.key {
        SortKey::Name => natural_cmp(&a.name, &b.name),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Modified => a.modified.cmp(&b.modified),
        SortKey::Kind => natural_cmp(ext(&a.name), ext(&b.name)),
    };
    let by_key = if spec.dir == SortDir::Desc {
        by_key.reverse()
    } else {
        by_key
    };
    by_key
        .then_with(|| natural_cmp(&a.name, &b.name))
        .then_with(|| a.path.cmp(&b.path))
}

/// Sorts in place. Folders always come first, whatever the key or direction.
pub fn sort_entries(entries: &mut [Entry], spec: SortSpec) {
    entries.sort_by(|a, b| compare_entries(a, b, spec));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::EntryId;
    use std::path::PathBuf;

    fn e(name: &str, kind: EntryKind, size: u64) -> Entry {
        let path = PathBuf::from(name);
        Entry {
            id: EntryId::of(&path),
            path,
            name: name.into(),
            kind,
            is_symlink: false,
            hidden: false,
            size,
            modified: None,
        }
    }
    fn names(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|x| x.name.as_str()).collect()
    }

    #[test]
    fn natural_order_and_case_insensitivity() {
        let mut v = vec![
            e("file10", EntryKind::File, 0),
            e("File2", EntryKind::File, 0),
            e("file1", EntryKind::File, 0),
        ];
        sort_entries(&mut v, SortSpec::default());
        assert_eq!(names(&v), ["file1", "File2", "file10"]);
    }

    #[test]
    fn folders_first_in_both_directions() {
        let base = vec![
            e("b", EntryKind::File, 1),
            e("a", EntryKind::Dir, 0),
            e("c", EntryKind::File, 9),
        ];
        for dir in [SortDir::Asc, SortDir::Desc] {
            let mut v = base.clone();
            sort_entries(
                &mut v,
                SortSpec {
                    key: SortKey::Size,
                    dir,
                },
            );
            assert_eq!(v[0].name, "a");
        }
        let mut v = base;
        sort_entries(
            &mut v,
            SortSpec {
                key: SortKey::Size,
                dir: SortDir::Desc,
            },
        );
        assert_eq!(names(&v), ["a", "c", "b"]);
    }

    #[test]
    fn leading_zeros_and_empty_strings_do_not_panic() {
        assert_eq!(natural_cmp("a7", "a10"), Ordering::Less);
        assert_ne!(
            natural_cmp("a007", "a7"),
            Ordering::Equal,
            "distinct names never tie"
        );
        assert_eq!(natural_cmp("", ""), Ordering::Equal);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
    }
}
