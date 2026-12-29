use super::*;
use std::path::PathBuf;
use trailmix_core::EntryKind;

fn file(name: &str) -> Entry {
    ent(name, EntryKind::File)
}
fn dir(name: &str) -> Entry {
    ent(name, EntryKind::Dir)
}
fn ent(name: &str, kind: EntryKind) -> Entry {
    let path = PathBuf::from("/r").join(name);
    Entry {
        id: EntryId::of(&path),
        path,
        name: name.into(),
        kind,
        is_symlink: false,
        hidden: false,
        size: 0,
        modified: None,
    }
}
fn id(name: &str) -> EntryId {
    EntryId::of(&PathBuf::from("/r").join(name))
}
fn gen_of(fx: &[Effect]) -> (TabId, u64) {
    match &fx[0] {
        Effect::List {
            tab, generation, ..
        } => (*tab, *generation),
        e => panic!("expected a listing, got {e:?}"),
    }
}
/// An explorer at /r holding the given entries, fully listed.
fn loaded(entries: Vec<Entry>) -> Explorer {
    let (mut ex, fx) = Explorer::new("/r".into(), false);
    let (tab, g) = gen_of(&fx);
    ex.apply_listing(tab, g, entries, true, true);
    ex
}
fn names(ex: &Explorer) -> Vec<String> {
    ex.active().visible().map(|e| e.name.clone()).collect()
}

#[test]
fn starts_with_one_tab_and_requests_a_listing() {
    let (ex, fx) = Explorer::new("/r".into(), false);
    assert_eq!(ex.tabs().len(), 1);
    assert!(matches!(&fx[0], Effect::List { path, .. } if path == Path::new("/r")));
    assert!(ex.active().loading);
}

#[test]
fn view_is_sorted_with_folders_first() {
    let ex = loaded(vec![file("b"), dir("z"), file("a")]);
    assert_eq!(names(&ex), ["z", "a", "b"]);
}

#[test]
fn stale_listing_chunks_are_dropped() {
    let (mut ex, fx) = Explorer::new("/r".into(), false);
    let (tab, old) = gen_of(&fx);
    let fx2 = ex.update(Command::Refresh);
    let (_, new) = gen_of(&fx2);
    ex.apply_listing(tab, old, vec![file("stale")], true, true);
    assert!(names(&ex).is_empty() && ex.active().loading);
    ex.apply_listing(tab, new, vec![file("fresh")], true, true);
    assert_eq!(names(&ex), ["fresh"]);
    assert!(!ex.active().loading);
}

#[test]
fn chunks_append_and_a_refresh_keeps_selection_even_before_the_chunk_arrives() {
    let mut ex = loaded(vec![file("a"), file("b"), file("c")]);
    ex.update(Command::Select(Select::Only(id("c"))));
    let (tab, g) = gen_of(&ex.update(Command::Refresh));
    ex.apply_listing(tab, g, vec![file("a")], true, false);
    assert!(
        ex.active().selection.contains(&id("c")),
        "c has not streamed in yet"
    );
    ex.apply_listing(tab, g, vec![file("b"), file("c")], false, true);
    assert_eq!(names(&ex), ["a", "b", "c"]);
    assert!(ex.active().selection.contains(&id("c")));
}

#[test]
fn selection_is_dropped_for_entries_that_vanish() {
    let mut ex = loaded(vec![file("a"), file("b")]);
    ex.update(Command::Select(Select::All));
    let (tab, g) = gen_of(&ex.update(Command::Refresh));
    ex.apply_listing(tab, g, vec![file("a")], true, true);
    assert_eq!(ex.active().selection, HashSet::from([id("a")]));
}

#[test]
fn history_back_forward_up_and_branching() {
    let (mut ex, _) = Explorer::new("/r".into(), false);
    ex.update(Command::Navigate("/r/x".into()));
    ex.update(Command::Navigate("/r/x/y".into()));
    assert_eq!(ex.active().path(), Path::new("/r/x/y"));
    ex.update(Command::Back);
    assert_eq!(ex.active().path(), Path::new("/r/x"));
    assert!(ex.active().can_forward());
    ex.update(Command::Forward);
    assert_eq!(ex.active().path(), Path::new("/r/x/y"));
    ex.update(Command::Back);
    ex.update(Command::Navigate("/r/other".into()));
    assert!(
        !ex.active().can_forward(),
        "navigating drops the forward history"
    );
    ex.update(Command::Up);
    assert_eq!(ex.active().path(), Path::new("/r"));
    assert!(
        ex.update(Command::Navigate("/r".into())).is_empty(),
        "same path is a no-op"
    );
}

#[test]
fn up_at_the_root_does_nothing() {
    let (mut ex, _) = Explorer::new("/".into(), false);
    assert!(ex.update(Command::Up).is_empty());
}

#[test]
fn tabs_open_close_and_cycle_and_the_last_one_stays() {
    let (mut ex, _) = Explorer::new("/r".into(), false);
    ex.update(Command::NewTab);
    ex.update(Command::NewTab);
    assert_eq!((ex.tabs().len(), ex.active_index()), (3, 2));
    ex.update(Command::NextTab);
    assert_eq!(ex.active_index(), 0);
    ex.update(Command::PrevTab);
    assert_eq!(ex.active_index(), 2);
    ex.update(Command::CloseTab);
    ex.update(Command::CloseTab);
    ex.update(Command::CloseTab);
    assert_eq!(ex.tabs().len(), 1);
}

#[test]
fn listing_for_a_closed_tab_is_ignored() {
    let (mut ex, fx) = Explorer::new("/r".into(), false);
    let (tab, g) = gen_of(&fx);
    ex.update(Command::NewTab);
    ex.update(Command::PrevTab);
    ex.update(Command::CloseTab);
    ex.apply_listing(tab, g, vec![file("a")], true, true);
    assert_eq!(ex.tabs().len(), 1);
}

#[test]
fn single_toggle_and_range_selection() {
    let mut ex = loaded(vec![file("a"), file("b"), file("c"), file("d")]);
    ex.update(Command::Select(Select::Only(id("b"))));
    ex.update(Command::Select(Select::RangeTo(id("d"))));
    assert_eq!(
        ex.active().selection,
        HashSet::from([id("b"), id("c"), id("d")])
    );
    ex.update(Command::Select(Select::Toggle(id("c"))));
    assert!(!ex.active().selection.contains(&id("c")));
    ex.update(Command::Select(Select::Clear));
    assert!(ex.active().selection.is_empty());
    ex.update(Command::Select(Select::All));
    assert_eq!(ex.active().selection.len(), 4);
}

#[test]
fn keyboard_move_and_extend() {
    let mut ex = loaded(vec![file("a"), file("b"), file("c")]);
    ex.update(Command::Select(Select::Move {
        delta: 1,
        extend: false,
    }));
    assert_eq!(
        ex.active().focus(),
        Some(id("a")),
        "first move lands on the first row"
    );
    ex.update(Command::Select(Select::Move {
        delta: 1,
        extend: true,
    }));
    ex.update(Command::Select(Select::Move {
        delta: 1,
        extend: true,
    }));
    assert_eq!(
        ex.active().selection,
        HashSet::from([id("a"), id("b"), id("c")])
    );
    ex.update(Command::Select(Select::Move {
        delta: 5,
        extend: false,
    }));
    assert_eq!(
        (ex.active().focus(), ex.active().selection.len()),
        (Some(id("c")), 1),
        "clamped at the end"
    );
    ex.update(Command::Select(Select::Move {
        delta: -1,
        extend: false,
    }));
    assert_eq!(ex.active().focus(), Some(id("b")));
}

#[test]
fn moving_up_with_nothing_focused_lands_on_the_last_row_and_empty_lists_are_safe() {
    let mut ex = loaded(vec![file("a"), file("b")]);
    ex.update(Command::Select(Select::Move {
        delta: -1,
        extend: false,
    }));
    assert_eq!(ex.active().focus(), Some(id("b")));
    let mut empty = loaded(vec![]);
    empty.update(Command::Select(Select::Move {
        delta: 1,
        extend: true,
    }));
    assert!(empty.active().selection.is_empty());
}

#[test]
fn selecting_an_unknown_id_changes_nothing() {
    let mut ex = loaded(vec![file("a")]);
    ex.update(Command::Select(Select::Only(id("nope"))));
    assert!(ex.active().selection.is_empty());
}

#[test]
fn sort_toggles_direction_and_resets_on_a_new_key() {
    let mut ex = loaded(vec![file("a"), file("b"), file("c")]);
    ex.update(Command::SortBy(SortKey::Name));
    assert_eq!(names(&ex), ["c", "b", "a"], "same key flips direction");
    ex.update(Command::SortBy(SortKey::Size));
    assert_eq!(ex.active().sort.dir, SortDir::Asc);
}

#[test]
fn filter_narrows_the_view_and_prunes_selection() {
    let mut ex = loaded(vec![
        file("Report.txt"),
        file("notes.md"),
        file("report2.txt"),
    ]);
    ex.update(Command::Select(Select::All));
    ex.update(Command::SetFilter("REPORT".into()));
    assert_eq!(names(&ex), ["Report.txt", "report2.txt"]);
    assert_eq!(
        ex.active().selection.len(),
        2,
        "hidden-by-filter items are deselected"
    );
    ex.update(Command::SetFilter(String::new()));
    assert_eq!(ex.active().visible_len(), 3);
}

#[test]
fn toggle_hidden_asks_for_a_fresh_listing() {
    let mut ex = loaded(vec![file("a")]);
    let fx = ex.update(Command::ToggleHidden);
    assert!(matches!(
        &fx[0],
        Effect::List {
            show_hidden: true,
            ..
        }
    ));
}

#[test]
fn open_enters_folders_and_reports_files() {
    let mut ex = loaded(vec![dir("d"), file("f")]);
    assert!(
        ex.update(Command::OpenFocused).is_empty(),
        "nothing focused"
    );
    ex.update(Command::Select(Select::Only(id("f"))));
    assert_eq!(
        ex.update(Command::OpenFocused),
        vec![Effect::Open("/r/f".into())]
    );
    ex.update(Command::Select(Select::Only(id("d"))));
    let fx = ex.update(Command::OpenFocused);
    assert!(matches!(&fx[0], Effect::List { path, .. } if path == Path::new("/r/d")));
    assert!(
        ex.active().selection.is_empty(),
        "a new folder starts with a clean selection"
    );
}

#[test]
fn command_names_are_stable() {
    assert_eq!(Command::NewTab.name(), "explorer.new_tab");
    assert_eq!(Command::Navigate("/".into()).name(), "explorer.navigate");
}

#[test]
fn a_failed_listing_shows_the_error_and_is_cleared_by_the_next_request() {
    let (mut ex, fx) = Explorer::new("/r".into(), false);
    let (tab, g) = gen_of(&fx);
    ex.apply_error(tab, g, "permission denied".into());
    assert_eq!(ex.active().error.as_deref(), Some("permission denied"));
    assert!(!ex.active().loading);
    ex.update(Command::Refresh);
    assert!(ex.active().error.is_none());
    ex.apply_error(tab, g, "late".into());
    assert!(
        ex.active().error.is_none(),
        "an error from a superseded request is ignored"
    );
}

/// Not a pass/fail check of speed, a measurement: run with
/// `cargo test -p trailmix-explorer --release -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure_streaming_100k_entries() {
    let (mut ex, fx) = Explorer::new("/r".into(), false);
    let (tab, g) = gen_of(&fx);
    let all: Vec<Entry> = (0..100_000)
        .map(|i| file(&format!("file{i}.txt")))
        .collect();
    let t = std::time::Instant::now();
    let chunks: Vec<_> = all.chunks(500).map(|c| c.to_vec()).collect();
    let n = chunks.len();
    for (i, c) in chunks.into_iter().enumerate() {
        ex.apply_listing(tab, g, c, i == 0, i + 1 == n);
    }
    println!("100k entries in {n} chunks: {:?}", t.elapsed());
    assert_eq!(ex.active().visible_len(), 100_000);
}

#[test]
fn copy_then_paste_keeps_the_clipboard_and_cut_then_paste_spends_it() {
    let mut ex = loaded(vec![file("a"), file("b"), file("c")]);
    ex.update(Command::Select(Select::Only(id("c"))));
    ex.update(Command::Select(Select::Toggle(id("a"))));
    ex.update(Command::Copy);
    ex.update(Command::Navigate("/elsewhere".into()));
    let fx = ex.update(Command::Paste);
    assert_eq!(
        fx,
        vec![Effect::Paste {
            sources: vec!["/r/a".into(), "/r/c".into()],
            dest: "/elsewhere".into(),
            cut: false
        }]
    );
    assert!(
        !ex.update(Command::Paste).is_empty(),
        "a copy can be pasted again"
    );
    let (tab, g) = gen_of(&ex.update(Command::Back));
    ex.apply_listing(tab, g, vec![file("a"), file("b"), file("c")], true, true);
    ex.update(Command::Select(Select::Only(id("b"))));
    ex.update(Command::Cut);
    assert!(matches!(
        &ex.update(Command::Paste)[0],
        Effect::Paste { cut: true, .. }
    ));
    assert!(
        ex.update(Command::Paste).is_empty(),
        "a cut is spent once pasted"
    );
}

#[test]
fn copy_with_nothing_selected_keeps_the_old_clipboard_and_paste_with_none_does_nothing() {
    let mut ex = loaded(vec![file("a")]);
    assert!(ex.update(Command::Paste).is_empty());
    ex.update(Command::Select(Select::Only(id("a"))));
    ex.update(Command::Copy);
    ex.update(Command::Select(Select::Clear));
    ex.update(Command::Copy);
    assert_eq!(
        ex.clipboard.as_ref().unwrap().paths,
        vec![PathBuf::from("/r/a")]
    );
}

#[test]
fn trash_needs_a_selection() {
    let mut ex = loaded(vec![file("a"), file("b")]);
    assert!(ex.update(Command::Trash).is_empty());
    ex.update(Command::Select(Select::All));
    assert_eq!(
        ex.update(Command::Trash),
        vec![Effect::Trash(vec!["/r/a".into(), "/r/b".into()])]
    );
}

#[test]
fn rename_flow_commit_cancel_and_unchanged_name() {
    let mut ex = loaded(vec![file("a"), file("b")]);
    ex.update(Command::BeginRename);
    assert!(ex.active().renaming.is_none(), "nothing focused yet");
    ex.update(Command::Select(Select::Only(id("a"))));
    ex.update(Command::BeginRename);
    assert_eq!(ex.active().renaming, Some(id("a")));
    assert!(
        ex.update(Command::CommitRename("a".into())).is_empty(),
        "same name: nothing to do"
    );
    assert!(ex.active().renaming.is_none());
    ex.update(Command::BeginRename);
    assert_eq!(
        ex.update(Command::CommitRename("z".into())),
        vec![Effect::Rename {
            path: "/r/a".into(),
            new_name: "z".into()
        }]
    );
    ex.update(Command::BeginRename);
    ex.update(Command::CancelRename);
    assert!(ex.active().renaming.is_none());
}

/// The bug class where a refresh arriving while the rename box is open closes it.
#[test]
fn a_refresh_while_renaming_keeps_the_editor_open() {
    let mut ex = loaded(vec![file("a"), file("b")]);
    ex.update(Command::Select(Select::Only(id("a"))));
    ex.update(Command::BeginRename);
    let (tab, g) = gen_of(&ex.update(Command::Refresh));
    ex.apply_listing(tab, g, vec![file("a")], true, false);
    assert_eq!(ex.active().renaming, Some(id("a")), "mid-stream");
    ex.apply_listing(tab, g, vec![file("b")], false, true);
    assert_eq!(ex.active().renaming, Some(id("a")), "after the refresh");
}

#[test]
fn renaming_closes_if_the_entry_disappears() {
    let mut ex = loaded(vec![file("a"), file("b")]);
    ex.update(Command::Select(Select::Only(id("a"))));
    ex.update(Command::BeginRename);
    let (tab, g) = gen_of(&ex.update(Command::Refresh));
    ex.apply_listing(tab, g, vec![file("b")], true, true);
    assert!(ex.active().renaming.is_none());
}

#[test]
fn new_folder_then_reveal_selects_it_and_opens_the_editor_once_listed() {
    let mut ex = loaded(vec![file("a")]);
    assert_eq!(
        ex.update(Command::NewFolder),
        vec![Effect::NewFolder {
            parent: "/r".into()
        }]
    );
    let (tab, g) = gen_of(&ex.update(Command::RevealAndRename("/r/New folder".into())));
    ex.apply_listing(tab, g, vec![file("a"), dir("New folder")], true, true);
    assert_eq!(ex.active().renaming, Some(id("New folder")));
    assert_eq!(ex.active().selection, HashSet::from([id("New folder")]));
}

#[test]
fn undo_is_an_effect_for_the_app_which_owns_the_history() {
    let mut ex = loaded(vec![]);
    assert_eq!(ex.update(Command::Undo), vec![Effect::Undo]);
}

mod menu_tests {
    use super::*;
    use crate::menu::{MenuAction, MenuItem, Target};

    fn enabled(items: &[MenuItem], a: MenuAction) -> Option<bool> {
        items.iter().find_map(|i| match i {
            MenuItem::Action {
                action, enabled, ..
            } if *action == a => Some(*enabled),
            _ => None,
        })
    }

    #[test]
    fn right_clicking_an_unselected_entry_selects_only_it() {
        let mut ex = loaded(vec![file("a"), file("b"), file("c")]);
        ex.update(Command::Select(Select::Only(id("a"))));
        ex.context_menu(Target::Entry(id("c")));
        assert_eq!(ex.active().selection, HashSet::from([id("c")]));
    }

    #[test]
    fn right_clicking_inside_a_selection_keeps_it_and_limits_single_item_actions() {
        let mut ex = loaded(vec![file("a"), file("b"), file("c")]);
        ex.update(Command::Select(Select::All));
        let m = ex.context_menu(Target::Entry(id("b")));
        assert_eq!(ex.active().selection.len(), 3);
        for single in [MenuAction::Open, MenuAction::OpenWith] {
            assert_eq!(
                enabled(&m, single),
                Some(false),
                "{single:?} needs exactly one item"
            );
        }
        // Rename with several selected opens the bulk dialog.
        assert_eq!(enabled(&m, MenuAction::Rename), Some(true));
        {}
        for many in [
            MenuAction::Cut,
            MenuAction::Copy,
            MenuAction::CopyPath,
            MenuAction::Trash,
            MenuAction::Compress,
        ] {
            assert_eq!(
                enabled(&m, many),
                Some(true),
                "{many:?} works on a selection"
            );
        }
    }

    #[test]
    fn folders_offer_open_in_new_tab_files_offer_open_with_and_zips_offer_extract() {
        let mut ex = loaded(vec![
            dir("d"),
            file("f.txt"),
            file("pack.ZIP"),
            file("old.RAR"),
        ]);
        let m = ex.context_menu(Target::Entry(id("d")));
        assert_eq!(
            (
                enabled(&m, MenuAction::OpenInNewTab),
                enabled(&m, MenuAction::OpenWith),
                enabled(&m, MenuAction::Extract)
            ),
            (Some(true), Some(false), Some(false))
        );
        let m = ex.context_menu(Target::Entry(id("f.txt")));
        assert_eq!(
            (
                enabled(&m, MenuAction::OpenInNewTab),
                enabled(&m, MenuAction::OpenWith),
                enabled(&m, MenuAction::Extract)
            ),
            (Some(false), Some(true), Some(false))
        );
        let m = ex.context_menu(Target::Entry(id("pack.ZIP")));
        assert_eq!(
            enabled(&m, MenuAction::Extract),
            Some(true),
            "the extension check ignores case"
        );
        let m = ex.context_menu(Target::Entry(id("old.RAR")));
        assert_eq!(
            enabled(&m, MenuAction::Extract),
            Some(true),
            "RAR archives also offer Extract"
        );
    }

    #[test]
    fn paste_is_enabled_only_with_something_on_the_clipboard() {
        let mut ex = loaded(vec![file("a")]);
        assert_eq!(
            enabled(&ex.context_menu(Target::Background), MenuAction::Paste),
            Some(false)
        );
        ex.update(Command::Select(Select::Only(id("a"))));
        ex.update(Command::Copy);
        assert_eq!(
            enabled(&ex.context_menu(Target::Background), MenuAction::Paste),
            Some(true)
        );
        assert_eq!(
            enabled(&ex.context_menu(Target::Entry(id("a"))), MenuAction::Paste),
            Some(true)
        );
    }

    #[test]
    fn the_background_menu_clears_the_selection_and_has_folder_actions() {
        let mut ex = loaded(vec![file("a")]);
        ex.update(Command::Select(Select::All));
        let m = ex.context_menu(Target::Background);
        assert!(ex.active().selection.is_empty());
        assert_eq!(enabled(&m, MenuAction::NewFolder), Some(true));
        assert_eq!(
            enabled(&m, MenuAction::Rename),
            None,
            "no item actions without an item"
        );
    }

    #[test]
    fn delete_is_the_only_danger_item() {
        let mut ex = loaded(vec![file("a")]);
        let m = ex.context_menu(Target::Entry(id("a")));
        let dangerous: Vec<_> = m
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action {
                    action,
                    danger: true,
                    ..
                } => Some(*action),
                _ => None,
            })
            .collect();
        assert_eq!(dangerous, [MenuAction::Trash]);
    }

    #[test]
    fn actions_become_the_expected_effects() {
        let mut ex = loaded(vec![dir("d"), file("a b.txt"), file("pack.zip")]);
        ex.context_menu(Target::Entry(id("a b.txt")));
        assert_eq!(
            ex.menu_action(MenuAction::CopyPath),
            vec![Effect::CopyText(
                Path::new("/r").join("a b.txt").display().to_string()
            )]
        );
        assert_eq!(
            ex.menu_action(MenuAction::Compress),
            vec![Effect::Compress {
                sources: vec!["/r/a b.txt".into()],
                dest_dir: "/r".into()
            }]
        );
        assert_eq!(
            ex.menu_action(MenuAction::Properties),
            vec![Effect::Properties(vec!["/r/a b.txt".into()])]
        );
        assert!(ex.menu_action(MenuAction::Extract).is_empty(), "not a zip");
        ex.context_menu(Target::Entry(id("pack.zip")));
        assert_eq!(
            ex.menu_action(MenuAction::Extract),
            vec![Effect::Extract {
                zip: "/r/pack.zip".into()
            }]
        );
        ex.context_menu(Target::Background);
        assert_eq!(
            ex.menu_action(MenuAction::CopyPath),
            vec![Effect::CopyText("/r".into())],
            "no selection means this folder"
        );
        assert_eq!(
            ex.menu_action(MenuAction::Properties),
            vec![Effect::Properties(vec!["/r".into()])]
        );
    }

    #[test]
    fn copy_path_joins_several_paths_one_per_line() {
        let mut ex = loaded(vec![file("a"), file("b")]);
        ex.update(Command::Select(Select::All));
        assert_eq!(
            ex.update(Command::CopyPath),
            vec![Effect::CopyText(format!(
                "{}\n{}",
                Path::new("/r").join("a").display(),
                Path::new("/r").join("b").display()
            ))]
        );
    }

    #[test]
    fn open_in_new_tab_only_for_a_focused_folder() {
        let mut ex = loaded(vec![dir("d"), file("f")]);
        ex.context_menu(Target::Entry(id("f")));
        assert!(ex.update(Command::OpenInNewTab).is_empty());
        assert_eq!(ex.tabs().len(), 1);
        ex.context_menu(Target::Entry(id("d")));
        let fx = ex.update(Command::OpenInNewTab);
        assert!(matches!(&fx[0], Effect::List { path, .. } if path == Path::new("/r/d")));
        assert_eq!((ex.tabs().len(), ex.active_index()), (2, 1));
    }
}

mod group_tests {
    use super::*;
    use trailmix_core::group::GroupBy;

    /// The list as drawn: headings as `## label (count)`, entries by name.
    fn drawn(ex: &Explorer) -> Vec<String> {
        let t = ex.active();
        (0..t.display_len())
            .map(|d| match t.display_row(d).expect("a row") {
                Row::Header { label, count, .. } => format!("## {label} ({count})"),
                Row::Entry(e) => e.name.clone(),
            })
            .collect()
    }

    fn mixed() -> Explorer {
        loaded(vec![
            file("b.png"),
            dir("docs"),
            file("a.zip"),
            file("c.png"),
            file("notes.txt"),
            dir("bin"),
        ])
    }

    #[test]
    fn without_grouping_there_are_no_headings() {
        let ex = mixed();
        assert_eq!(ex.active().display_len(), ex.active().visible_len());
        assert_eq!(drawn(&ex), names(&ex));
    }

    #[test]
    fn grouping_by_type_inserts_headings_and_keeps_the_sort_inside_each_group() {
        let mut ex = mixed();
        ex.update(Command::SetGroup(GroupBy::Kind));
        assert_eq!(
            drawn(&ex),
            [
                "## Folders (2)",
                "bin",
                "docs",
                "## Images (2)",
                "b.png",
                "c.png",
                "## Documents (1)",
                "notes.txt",
                "## Archives (1)",
                "a.zip"
            ]
        );
        // Reversing the sort reverses inside each group, not the order of the groups.
        ex.update(Command::SortBy(SortKey::Name));
        assert_eq!(drawn(&ex)[0], "## Folders (2)");
        assert_eq!(drawn(&ex)[1], "docs");
    }

    #[test]
    fn a_folded_group_hides_its_entries_but_keeps_its_count_and_skips_navigation() {
        let mut ex = mixed();
        ex.update(Command::SetGroup(GroupBy::Kind));
        ex.update(Command::Select(Select::Only(id("b.png"))));
        ex.update(Command::ToggleGroup("Images".into()));
        let d = drawn(&ex);
        assert!(d.contains(&"## Images (2)".to_string()));
        assert!(!d.contains(&"b.png".to_string()) && d.contains(&"notes.txt".to_string()));
        assert!(
            ex.active().selection.is_empty(),
            "hidden entries are deselected"
        );
        ex.update(Command::ToggleGroup("Images".into()));
        assert!(drawn(&ex).contains(&"b.png".to_string()));
        // Changing the grouping forgets what was folded.
        ex.update(Command::ToggleGroup("Images".into()));
        ex.update(Command::SetGroup(GroupBy::Name));
        ex.update(Command::SetGroup(GroupBy::Kind));
        assert!(drawn(&ex).contains(&"b.png".to_string()));
    }

    #[test]
    fn the_view_order_stays_contiguous_so_keyboard_selection_skips_headings() {
        let mut ex = mixed();
        ex.update(Command::SetGroup(GroupBy::Kind));
        ex.update(Command::Select(Select::Only(id("bin"))));
        ex.update(Command::Select(Select::Move {
            delta: 1,
            extend: false,
        }));
        ex.update(Command::Select(Select::Move {
            delta: 1,
            extend: false,
        }));
        assert_eq!(
            ex.active().focus(),
            Some(id("b.png")),
            "moved over the Images heading"
        );
        assert_eq!(
            names(&ex),
            ["bin", "docs", "b.png", "c.png", "notes.txt", "a.zip"]
        );
    }

    #[test]
    fn a_filter_hides_empty_groups_and_ungrouping_restores_the_plain_list() {
        let mut ex = mixed();
        ex.update(Command::SetGroup(GroupBy::Kind));
        ex.update(Command::SetFilter("png".into()));
        assert_eq!(drawn(&ex), ["## Images (2)", "b.png", "c.png"]);
        ex.update(Command::SetFilter(String::new()));
        ex.update(Command::SetGroup(GroupBy::None));
        assert_eq!(drawn(&ex), names(&ex));
    }

    #[test]
    fn display_rows_past_the_end_are_none_and_selection_survives_grouping() {
        let mut ex = mixed();
        ex.update(Command::Select(Select::Only(id("c.png"))));
        ex.update(Command::SetGroup(GroupBy::Name));
        let n = ex.active().display_len();
        assert!(ex.active().display_row(n).is_none());
        assert!(ex.active().selection.contains(&id("c.png")));
        assert_eq!(n, 6 + ex.active().group_headings());
    }
}

mod split_tests {
    use super::*;

    #[test]
    fn splitting_adds_a_partner_pane_and_unsplitting_removes_it() {
        let mut ex = loaded(vec![file("a")]);
        assert!(ex.partner().is_none());
        ex.update(Command::ToggleSplit);
        assert_eq!(ex.partner().unwrap().path(), ex.active().path());
        assert_eq!(ex.active_index(), 0, "focus stays on the original pane");
        ex.update(Command::ToggleSplit);
        assert!(ex.partner().is_none());
    }

    #[test]
    fn swap_pane_trades_focus_and_back() {
        let mut ex = loaded(vec![file("a")]);
        ex.update(Command::ToggleSplit);
        let (a, b) = (ex.active().id, ex.partner().unwrap().id);
        ex.update(Command::SwapPane);
        assert_eq!((ex.active().id, ex.partner().unwrap().id), (b, a));
        ex.update(Command::SwapPane);
        assert_eq!(ex.active().id, a);
    }

    #[test]
    fn copy_and_move_to_other_target_the_other_panes_folder() {
        let mut ex = loaded(vec![file("a")]);
        ex.update(Command::ToggleSplit); // partner stays at /r
        let fx = ex.update(Command::Navigate("/elsewhere".into()));
        let (tab, g) = gen_of(&fx);
        let e = {
            let mut e = file("x");
            e.path = PathBuf::from("/elsewhere/x");
            e.id = EntryId::of(&e.path);
            e
        };
        ex.apply_listing(tab, g, vec![e], true, true);
        ex.update(Command::Select(Select::All));
        for (cmd, cut) in [(Command::CopyToOther, false), (Command::MoveToOther, true)] {
            let fx = ex.update(cmd);
            assert_eq!(
                fx,
                vec![Effect::Paste {
                    sources: vec![PathBuf::from("/elsewhere/x")],
                    dest: PathBuf::from("/r"),
                    cut
                }]
            );
        }
    }

    #[test]
    fn copy_needs_a_split_a_selection_and_a_different_folder() {
        let mut ex = loaded(vec![file("a")]);
        ex.update(Command::Select(Select::All));
        assert!(ex.update(Command::CopyToOther).is_empty(), "not split");
        ex.update(Command::ToggleSplit);
        assert!(
            ex.update(Command::CopyToOther).is_empty(),
            "same folder in both panes"
        );
    }

    #[test]
    fn apply_error_after_refresh_clears_stale_entries() {
        let mut ex = loaded(vec![file("a.txt"), file("b.txt")]);
        let tab = ex.active().id;
        let generation = ex.active().generation;
        ex.apply_error(tab, generation, "folder removed".into());
        assert_eq!(ex.active().error.as_deref(), Some("folder removed"));
        assert_eq!(ex.active().visible().len(), 0);
        assert!(ex.active().selected_paths().is_empty());
    }

    #[test]
    fn grouping_by_name_keeps_shared_order_key_labels_contiguous() {
        let mut a = file("a_ß");
        a.name = "ß_one".into();
        a.size = 10;
        let mut b = file("s_two");
        b.size = 20;
        let mut c = file("ß_three");
        c.size = 30;
        let mut ex = loaded(vec![a, b, c]);
        ex.update(Command::SortBy(SortKey::Size));
        ex.update(Command::SetGroup(GroupBy::Name));
        let labels = ex.active().group_headings_labels();
        let unique: std::collections::HashSet<&str> = labels.iter().map(String::as_str).collect();
        assert_eq!(labels.len(), unique.len(), "duplicate headers: {labels:?}");
    }

    #[test]
    fn select_all_and_toggle_and_context_menu_keep_focus_valid() {
        let mut ex = loaded(vec![file("a.txt"), file("b.txt")]);
        // Select::All focuses the first visible item when focus was unset.
        ex.update(Command::Select(Select::All));
        assert_eq!(ex.active().focus(), Some(id("a.txt")));

        // Deselecting the focused item via Toggle moves focus to the remaining selected item.
        ex.update(Command::Select(Select::Toggle(id("a.txt"))));
        assert_eq!(ex.active().selection, HashSet::from([id("b.txt")]));
        assert_eq!(ex.active().focus(), Some(id("b.txt")));

        // Re-selecting a.txt focuses a.txt, then right-clicking already-selected b.txt focuses b.txt.
        ex.update(Command::Select(Select::Toggle(id("a.txt"))));
        assert_eq!(ex.active().focus(), Some(id("a.txt")));
        let _ = ex.context_menu(crate::menu::Target::Entry(id("b.txt")));
        assert_eq!(ex.active().focus(), Some(id("b.txt")));
    }
}
