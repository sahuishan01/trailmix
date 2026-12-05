//! Grouping the entries of a folder under headings (by type, date, size or first letter).
//! Pure functions of one entry, so the order of groups never depends on the other entries.

use crate::kind::{Category, category_of_name};
use crate::list::{Entry, EntryKind};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    None,
    Kind,
    Modified,
    Size,
    Name,
}

impl GroupBy {
    pub const ALL: [GroupBy; 5] = [
        GroupBy::None,
        GroupBy::Kind,
        GroupBy::Modified,
        GroupBy::Size,
        GroupBy::Name,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GroupBy::None => "None",
            GroupBy::Kind => "Type",
            GroupBy::Modified => "Date modified",
            GroupBy::Size => "Size",
            GroupBy::Name => "Name",
        }
    }

    /// The name used in saved files.
    pub fn id(self) -> &'static str {
        match self {
            GroupBy::None => "none",
            GroupBy::Kind => "kind",
            GroupBy::Modified => "modified",
            GroupBy::Size => "size",
            GroupBy::Name => "name",
        }
    }

    pub fn from_id(id: &str) -> Option<GroupBy> {
        GroupBy::ALL.into_iter().find(|g| g.id() == id)
    }

    /// The next choice, wrapping: for a button that cycles.
    pub fn next(self) -> GroupBy {
        let i = Self::ALL.iter().position(|g| *g == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Whole days since 1970-01-01 in the system time zone.
pub fn local_day(t: SystemTime) -> Option<i64> {
    let ts = jiff::Timestamp::try_from(t).ok()?;
    let offset = crate::fmt::system_zone().to_offset(ts).seconds() as i64;
    Some((ts.as_second() + offset).div_euclid(86_400))
}

/// `(position, heading)` of the group `e` belongs to. Groups are shown in ascending position.
/// `today` is `local_day(now)`.
pub fn group_of(by: GroupBy, e: &Entry, today: i64) -> (u16, String) {
    match by {
        GroupBy::None => (0, String::new()),
        GroupBy::Kind => {
            let c = if e.kind == EntryKind::Dir {
                Category::Folder
            } else {
                category_of_name(&e.name)
            };
            (c as u16, c.plural().to_string())
        }
        GroupBy::Modified => {
            let Some(day) = e.modified.and_then(local_day) else {
                return (9, "Unknown date".into());
            };
            match today - day {
                d if d <= 0 => (0, "Today".into()),
                1 => (1, "Yesterday".into()),
                2..=6 => (2, "Earlier this week".into()),
                7..=29 => (3, "Earlier this month".into()),
                30..=364 => (4, "Earlier this year".into()),
                _ => (5, "Older".into()),
            }
        }
        GroupBy::Size => {
            if e.kind == EntryKind::Dir {
                return (0, "Folders".into());
            }
            const KB: u64 = 1024;
            const MB: u64 = KB * KB;
            match e.size {
                0 => (1, "Empty".into()),
                s if s < 16 * KB => (2, "Tiny (under 16 KB)".into()),
                s if s < MB => (3, "Small (under 1 MB)".into()),
                s if s < 128 * MB => (4, "Medium (under 128 MB)".into()),
                s if s < 1024 * MB => (5, "Large (under 1 GB)".into()),
                _ => (6, "Huge (1 GB or more)".into()),
            }
        }
        GroupBy::Name => {
            let first = e.name.chars().next().unwrap_or('#');
            if first.is_alphabetic() {
                let up: String = first.to_uppercase().collect();
                // Letters in alphabetical order, after the symbols/digits group.
                (
                    1 + (up.chars().next().unwrap_or('Z') as u32).min(0xFFFE) as u16,
                    up,
                )
            } else {
                (0, "0-9 and symbols".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::EntryId;
    use std::path::PathBuf;
    use std::time::Duration;

    fn entry(name: &str, kind: EntryKind, size: u64, modified: Option<SystemTime>) -> Entry {
        Entry {
            id: EntryId::of(&PathBuf::from(name)),
            path: PathBuf::from(name),
            name: name.into(),
            kind,
            is_symlink: false,
            hidden: false,
            size,
            modified,
        }
    }

    fn file(name: &str, size: u64, modified: Option<SystemTime>) -> Entry {
        entry(name, EntryKind::File, size, modified)
    }

    #[test]
    fn kind_groups_put_folders_first_then_by_category() {
        let f = group_of(GroupBy::Kind, &entry("d", EntryKind::Dir, 0, None), 0);
        let i = group_of(GroupBy::Kind, &file("a.png", 1, None), 0);
        let o = group_of(GroupBy::Kind, &file("a.zzz", 1, None), 0);
        assert!(f.0 < i.0 && i.0 < o.0);
        assert_eq!(f.1, "Folders");
        assert_eq!(i.1, "Images");
    }

    #[test]
    fn date_groups_are_relative_to_today_and_newest_first() {
        let now = SystemTime::now();
        let today = local_day(now).unwrap();
        let ago = |d: u64| Some(now - Duration::from_secs(d * 86_400));
        let g = |d: u64| group_of(GroupBy::Modified, &file("x", 1, ago(d)), today);
        assert_eq!(g(0).1, "Today");
        assert_eq!(g(1).1, "Yesterday");
        assert_eq!(g(3).1, "Earlier this week");
        assert_eq!(g(15).1, "Earlier this month");
        assert_eq!(g(100).1, "Earlier this year");
        assert_eq!(g(800).1, "Older");
        assert!(g(0).0 < g(1).0 && g(1).0 < g(3).0 && g(3).0 < g(800).0);
        assert_eq!(
            group_of(GroupBy::Modified, &file("x", 1, None), today).1,
            "Unknown date"
        );
        // A file dated in the future is "today", not a crash or a negative group.
        assert_eq!(
            group_of(
                GroupBy::Modified,
                &file("x", 1, Some(now + Duration::from_secs(5 * 86_400))),
                today
            )
            .1,
            "Today"
        );
    }

    #[test]
    fn size_groups_follow_the_thresholds() {
        let g = |s| group_of(GroupBy::Size, &file("x", s, None), 0);
        assert_eq!(g(0).1, "Empty");
        assert_eq!(g(100).1, "Tiny (under 16 KB)");
        assert_eq!(g(100_000).1, "Small (under 1 MB)");
        assert_eq!(g(10 * 1024 * 1024).1, "Medium (under 128 MB)");
        assert_eq!(g(2 * 1024 * 1024 * 1024).1, "Huge (1 GB or more)");
        assert_eq!(
            group_of(GroupBy::Size, &entry("d", EntryKind::Dir, 0, None), 0).1,
            "Folders"
        );
    }

    #[test]
    fn name_groups_use_the_first_letter_ignoring_case() {
        let g = |n: &str| group_of(GroupBy::Name, &file(n, 1, None), 0);
        assert_eq!(g("apple").1, "A");
        assert_eq!(g("Avocado").1, "A");
        assert_eq!(g("apple").0, g("Avocado").0);
        assert!(g("apple").0 < g("banana").0);
        assert_eq!(g("2024.txt").1, "0-9 and symbols");
        assert!(g("2024.txt").0 < g("apple").0);
    }

    #[test]
    fn none_means_one_nameless_group_and_the_choices_cycle() {
        assert_eq!(
            group_of(GroupBy::None, &file("x", 1, None), 0),
            (0, String::new())
        );
        let mut g = GroupBy::None;
        for _ in 0..GroupBy::ALL.len() {
            g = g.next();
        }
        assert_eq!(g, GroupBy::None);
    }
}
