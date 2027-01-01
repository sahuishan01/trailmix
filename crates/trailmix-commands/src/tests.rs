use super::*;

fn none() -> BTreeMap<String, Vec<String>> {
    BTreeMap::new()
}

#[test]
fn chords_parse_in_any_spelling_and_round_trip() {
    let a = Chord::parse("ctrl+shift+n").unwrap();
    assert_eq!(a, Chord::parse("Mod+Shift+N").unwrap());
    assert_eq!(a, Chord::parse("Shift+Cmd+n").unwrap());
    assert_eq!(a.to_config(), "Mod+Shift+N");
    assert_eq!(a.display(false), "Ctrl+Shift+N");
    assert_eq!(a.display(true), "Cmd+Shift+N");
    assert_eq!(Chord::parse("F2").unwrap().display(false), "F2");
    assert_eq!(Chord::parse("Mod+,").unwrap().key, ",");
    assert_eq!(Chord::parse("Mod++").unwrap().key, "+");
}

#[test]
fn bad_chords_are_rejected_with_a_reason() {
    for bad in ["", "Mod+Shift", "a+b", "Mod+Wibble", "F99", "Mod++a"] {
        assert!(Chord::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn every_builtin_default_parses_and_none_clash() {
    let km = Keymap::build(&none(), &[]);
    assert!(km.problems.is_empty(), "{:?}", km.problems);
    let mut ids: Vec<_> = BUILTIN.iter().map(|c| c.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), BUILTIN.len(), "ids are unique");
    assert_eq!(
        km.lookup(&Chord::parse("Mod+C").unwrap()),
        Some("file.copy")
    );
    assert_eq!(km.chords_for("nav.up").len(), 2);
}

#[test]
fn a_user_binding_replaces_the_defaults_and_can_steal_a_chord() {
    let mut o = none();
    let taken = rebind(&mut o, &[], "file.paste", &Chord::parse("Mod+C").unwrap());
    assert_eq!(taken.as_deref(), Some("file.copy"));
    let km = Keymap::build(&o, &[]);
    assert_eq!(
        km.lookup(&Chord::parse("Mod+C").unwrap()),
        Some("file.paste")
    );
    assert_eq!(
        km.lookup(&Chord::parse("Mod+V").unwrap()),
        None,
        "old default is gone"
    );
    assert!(
        km.chords_for("file.copy").is_empty(),
        "copy lost its only chord"
    );
}

#[test]
fn unbind_and_reset() {
    let mut o = none();
    unbind(&mut o, "file.copy");
    assert!(Keymap::build(&o, &[]).chords_for("file.copy").is_empty());
    reset(&mut o, "file.copy");
    assert_eq!(Keymap::build(&o, &[]).chords_for("file.copy").len(), 1);
}

#[test]
fn bad_or_unknown_overrides_are_reported_not_fatal() {
    let mut o = none();
    o.insert("file.copy".into(), vec!["Mod+Wibble".into()]);
    o.insert("no.such".into(), vec!["Mod+Q".into()]);
    let km = Keymap::build(&o, &[]);
    assert_eq!(km.problems.len(), 2);
    assert_eq!(km.lookup(&Chord::parse("Mod+X").unwrap()), Some("file.cut"));
}

#[test]
fn plugin_commands_join_the_keymap_but_cannot_steal_defaults() {
    let extra = vec![ExtraCommand {
        id: "plug.hello".into(),
        title: "Hello".into(),
        keys: vec!["Mod+C".into(), "Mod+Alt+H".into()],
        menu: None,
        when: None,
    }];
    let km = Keymap::build(&none(), &extra);
    assert_eq!(
        km.lookup(&Chord::parse("Mod+C").unwrap()),
        Some("file.copy")
    );
    assert_eq!(
        km.lookup(&Chord::parse("Mod+Alt+H").unwrap()),
        Some("plug.hello")
    );
    assert_eq!(km.problems.len(), 1);
}

#[test]
fn fuzzy_matches_subsequences_and_ranks_word_starts() {
    assert!(fuzzy("zzz", "Copy as path").is_none());
    assert!(fuzzy("", "anything").is_some());
    let a = fuzzy("cap", "Copy as path").unwrap();
    let b = fuzzy("cap", "Escape").unwrap();
    assert!(a.score > b.score, "{a:?} {b:?}");
    let tight = fuzzy("new", "New folder").unwrap();
    let loose = fuzzy("new", "Show or hide hidden files, new").unwrap();
    assert!(tight.score > loose.score);
    assert_eq!(fuzzy("NF", "New folder").unwrap().at, vec![0, 4]);
}

#[test]
fn rebind_stealing_from_later_overridden_command_sticks() {
    let mut overrides = BTreeMap::new();
    let chord = Chord::parse("Mod+X").unwrap();
    rebind(&mut overrides, &[], "file.paste", &chord);
    let stolen = rebind(&mut overrides, &[], "file.copy", &chord);
    assert_eq!(stolen.as_deref(), Some("file.paste"));
    let km = Keymap::build(&overrides, &[]);
    assert_eq!(km.lookup(&chord), Some("file.copy"));
}

#[test]
fn context_menu_chord_round_trips_through_config() {
    let chord = Chord::parse("ContextMenu").unwrap();
    let saved = chord.to_config();
    assert_eq!(Chord::parse(&saved).unwrap(), chord);
}
