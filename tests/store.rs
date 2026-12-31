use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use annulus::core::*;
use annulus::key::Key;
use annulus::store::*;

fn store(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("annulus-tab-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn awkward(s: &str) -> String {
    format!("{s}\t\\n\n\r\\\\ ünï\u{1b}]52;c;x\u{7}\u{202e}\\u{{41}}")
}

fn every_kind() -> Stores {
    let mut stores = Stores::install(&Key::test());
    let reach = |verb, place: &str| Reach {
        verb,
        place: place.to_string(),
    };
    stores
        .bans
        .push(BanEntry::BanForever(awkward("agent:one:aa")));
    stores
        .bans
        .push(BanEntry::Ban(awkward("agent:two:bb"), vec![]));
    stores.bans.push(BanEntry::Ban(
        "agent:three:cc".into(),
        vec![
            reach(Verb::Delete, "a.txt"),
            reach(Verb::Delete, &awkward("b")),
        ],
    ));
    stores.bans.push(BanEntry::Lift("agent:two:bb".into()));
    stores.bans.push(BanEntry::Suspect("agent:four:dd".into()));
    stores.bans.push(BanEntry::Clear("agent:four:dd".into()));
    stores.evidence.push(Sealed::Datum(awkward("datum")));
    stores.evidence.push(Sealed::Content(7, Content::Empty));
    stores
        .evidence
        .push(Sealed::Content(8, Content::Response(9, awkward("words"))));
    stores.evidence.push(Sealed::Content(
        10,
        Content::Work(
            [Verb::Write, Verb::Create, Verb::Delete]
                .into_iter()
                .map(|verb| Effect {
                    verb,
                    place: "x.txt".into(),
                    data: awkward("data"),
                })
                .collect(),
        ),
    ));
    stores
        .evidence
        .push(Sealed::Content(11, Content::Work(vec![])));
    stores.confirmations.push(Confirmation::Asked("f1".into()));
    stores
        .confirmations
        .push(Confirmation::Confirmed("f1".into()));
    stores.confirmations.push(Confirmation::Spent(1));
    stores
        .confirmations
        .push(Confirmation::Wake("agent:one:aa".into(), -5, 1 << 40));
    stores
}

fn seal_fresh(dir: &Path, stores: &Stores, marks: &BTreeSet<Place>) {
    Store::new(dir)
        .seal(stores, [0, 0, 0], marks, &Key::test())
        .unwrap();
}

#[test]
fn every_entry_kind_survives_the_round_trip() {
    let dir = store("round");
    let stores = every_kind();
    let marks: BTreeSet<Place> = [awkward("q.txt")].into();
    seal_fresh(&dir, &stores, &marks);
    let opened = Store::new(&dir).open(&mut Key::test()).unwrap();
    assert_eq!(opened.stores.bans.entries(), stores.bans.entries());
    assert_eq!(opened.stores.evidence.entries(), stores.evidence.entries());
    assert_eq!(
        opened.stores.confirmations.entries(),
        stores.confirmations.entries()
    );
    assert_eq!(opened.stores.roots().bans, stores.roots().bans);
    assert_eq!(opened.marks, marks);
    assert_eq!(opened.counts, [6, 6, 4]);
}

#[test]
fn appending_keeps_earlier_entries_and_their_chain() {
    let dir = store("append");
    let mut stores = every_kind();
    seal_fresh(&dir, &stores, &BTreeSet::new());
    let store = Store::new(&dir);
    let opened = store.open(&mut Key::test()).unwrap();
    stores.bans.push(BanEntry::Suspect("agent:five:ee".into()));
    store
        .seal(&stores, opened.counts, &BTreeSet::new(), &Key::test())
        .unwrap();
    let again = store.open(&mut Key::test()).unwrap();
    assert_eq!(again.stores.bans.entries(), stores.bans.entries());
    assert_eq!(
        fs::read_to_string(dir.join(BANS)).unwrap().lines().count(),
        7
    );
}

fn refused(dir: &Path) -> String {
    match Store::new(dir).open(&mut Key::test()) {
        Ok(_) => panic!("tampered stores were opened"),
        Err(e) => e,
    }
}

fn edit(path: PathBuf, from: &str, to: &str) {
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{from:?} not in {}", path.display());
    fs::write(&path, text.replacen(from, to, 1)).unwrap();
}

#[test]
fn a_tampered_line_in_any_store_refuses() {
    for (name, from, to) in [
        (BANS, "three", "threE"),
        (EVIDENCE, "words", "Verba"),
        (CONFIRMATIONS, "spent\t1", "spent\t0"),
    ] {
        let dir = store(&format!("tamper-{name}"));
        seal_fresh(&dir, &every_kind(), &BTreeSet::new());
        edit(dir.join(name), from, to);
        assert!(refused(&dir).contains("tampered"), "{name}");
    }
}

#[test]
fn a_removed_or_appended_line_refuses() {
    let dir = store("removed");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    let path = dir.join(BANS);
    let text = fs::read_to_string(&path).unwrap();
    let shorter: Vec<&str> = text.lines().skip(1).collect();
    fs::write(&path, shorter.join("\n") + "\n").unwrap();
    refused(&dir);

    let dir = store("appended");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    let path = dir.join(BANS);
    let text = fs::read_to_string(&path).unwrap();
    let last = text.lines().last().unwrap().to_string();
    fs::write(&path, format!("{text}{last}\n")).unwrap();
    refused(&dir);
}

#[test]
fn a_truncated_store_matching_its_own_chain_still_refuses() {
    let dir = store("truncated");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    let path = dir.join(BANS);
    let text = fs::read_to_string(&path).unwrap();
    let kept: Vec<&str> = text.lines().take(2).collect();
    fs::write(&path, kept.join("\n") + "\n").unwrap();
    assert!(refused(&dir).contains("last signed record"));
}

#[test]
fn a_missing_roots_record_refuses() {
    let dir = store("noroots");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    fs::remove_file(dir.join(ROOTS)).unwrap();
    refused(&dir);
    fs::write(dir.join(ROOTS), "").unwrap();
    refused(&dir);
}

#[test]
fn a_missing_store_beside_the_others_refuses() {
    let dir = store("nostore");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    fs::remove_file(dir.join(CONFIRMATIONS)).unwrap();
    refused(&dir);
}

#[test]
fn a_forged_or_unsigned_roots_record_refuses() {
    let dir = store("forged");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    let path = dir.join(ROOTS);
    let line = fs::read_to_string(&path).unwrap();
    let mut f: Vec<String> = line.trim_end().split('\t').map(String::from).collect();
    let last = f.len() - 1;
    f[last] = "0".repeat(128);
    fs::write(&path, f.join("\t") + "\n").unwrap();
    assert!(refused(&dir).contains("rolled back or replaced"));
    let unanchored =
        std::env::temp_dir().join(format!("annulus-unanchored-{}", std::process::id()));
    let e = Store::anchored(&dir, &unanchored)
        .adopt(&mut Key::test(), annulus::hours::now())
        .expect_err("an unsigned record cannot be adopted");
    assert!(e.contains("not signed"), "{e}");
}

#[test]
fn stores_sealed_by_another_key_refuse() {
    let dir = store("otherwand");
    let mut other = Key::test_named("alia-virga");
    Store::new(&dir)
        .seal(&every_kind(), [0, 0, 0], &BTreeSet::new(), &other)
        .unwrap();
    assert!(refused(&dir).contains("another key"));
    assert!(Store::new(&dir).open(&mut other).is_ok());
}

#[test]
fn the_quarantine_record_cannot_be_edited() {
    let dir = store("marks");
    let marks: BTreeSet<Place> = ["b.txt".to_string()].into();
    seal_fresh(&dir, &every_kind(), &marks);
    fs::write(dir.join(MARKS), "").unwrap();
    assert!(refused(&dir).contains("quarantined"));
    fs::remove_file(dir.join(MARKS)).unwrap();
    assert!(refused(&dir).contains("quarantined"));
}

#[test]
fn without_the_key_nothing_is_sealed() {
    let dir = store("nowand");
    assert!(Store::new(&dir)
        .seal(&every_kind(), [0, 0, 0], &BTreeSet::new(), &Key::none())
        .is_err());
    assert!(!Store::new(&dir).installed());
}

#[test]
fn a_fresh_store_records_its_key() {
    let dir = store("fresh");
    let opened = Store::new(&dir).open(&mut Key::test()).unwrap();
    assert!(opened.roots.is_none());
    assert_eq!(opened.stores.evidence.len(), 1);
}

#[test]
fn pending_work_is_what_is_not_yet_confirmed() {
    let mut stores = Stores::install(&Key::test());
    stores.confirmations.push(Confirmation::Asked("a".into()));
    stores.confirmations.push(Confirmation::Asked("b".into()));
    stores
        .confirmations
        .push(Confirmation::Confirmed("a".into()));
    stores.confirmations.push(Confirmation::Spent(2));
    stores.confirmations.push(Confirmation::Asked("a".into()));
    stores.confirmations.push(Confirmation::Asked("b".into()));
    let dir = store("pending");
    let listed: Vec<String> = Store::new(&dir)
        .pending(&stores)
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    assert_eq!(listed, vec!["a", "b"]);
    stores
        .confirmations
        .push(Confirmation::Confirmed("b".into()));
    let listed: Vec<String> = Store::new(&dir)
        .pending(&stores)
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    assert_eq!(listed, vec!["a"]);
}

fn places(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn unlawful_places_are_refused() {
    for place in [
        "",
        "../a.txt",
        "a/../../b.txt",
        "./a.txt",
        "/etc/passwd",
        "C:\\x.txt",
        "c:x.txt",
        "a\\b.txt",
        "a.txt.annulus-new",
        "annulus.store./confirmations.log",
        "a.txt ",
        " a.txt",
        "ANNULU~1/confirmations.log",
        "con",
        "NUL.txt",
        "com1.log",
        "a?.txt",
        "a|b",
        "a\u{7}b",
    ] {
        assert!(!lawful_place(place), "{place:?}");
    }
    for place in [
        "a.txt",
        "libri/a.txt",
        "..a.txt",
        "a..txt",
        "console.txt",
        "comma.txt",
    ] {
        assert!(lawful_place(place), "{place:?}");
    }
    let dir = store("unlawful");
    assert!(read_world(&dir, &places(&["../x"]), &BTreeSet::new()).is_err());
    let inner = dir.join("annulus.store");
    fs::create_dir_all(&inner).unwrap();
    for place in [
        "annulus.store/confirmations.log",
        "ANNULUS.STORE/confirmations.log",
        "Annulus.Store/x",
    ] {
        assert!(
            guard_places(&dir, &inner, &places(&[place])).is_err(),
            "{place:?}"
        );
    }
    assert!(guard_places(&dir, &inner, &places(&["annulus.store2/x"])).is_ok());
}

#[cfg(unix)]
#[test]
fn links_anywhere_on_the_path_are_refused() {
    let dir = store("links");
    let outside = store("links-outside");
    fs::write(outside.join("secret.txt"), "arcanum").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("libri")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.txt"), dir.join("s.txt")).unwrap();
    for place in ["libri/secret.txt", "s.txt"] {
        let e = read_world(&dir, &places(&[place]), &BTreeSet::new()).unwrap_err();
        assert!(e.contains("link"), "{place}: {e}");
    }
    let after: BTreeMap<Place, (String, Mark)> = [(
        "libri/new.txt".to_string(),
        ("x".to_string(), Mark::Quarantined),
    )]
    .into();
    assert!(write_world(&dir, &BTreeMap::new(), &after, &places(&["libri/new.txt"])).is_err());
    assert!(!outside.join("new.txt").exists());
}

#[test]
fn places_in_the_store_are_refused() {
    let dir = store("inhouse");
    let store = dir.join("annulus.store");
    fs::create_dir_all(&store).unwrap();
    let e = guard_places(&dir, &store, &places(&["annulus.store/evidence.log"])).unwrap_err();
    assert!(e.contains("store"));
    assert!(guard_places(&dir, &dir, &places(&["a.txt"])).is_err());
    assert!(guard_places(&dir, &store, &places(&["a.txt"])).is_ok());
}

#[test]
fn quarantine_is_read_back_from_the_record() {
    let dir = store("readmarks");
    fs::write(dir.join("a.txt"), "x").unwrap();
    fs::write(dir.join("b.txt"), "y").unwrap();
    let marks: BTreeSet<Place> = ["b.txt".to_string()].into();
    let world = read_world(&dir, &places(&["a.txt", "b.txt", "c.txt"]), &marks).unwrap();
    assert_eq!(world["a.txt"].1, Mark::Outside);
    assert_eq!(world["b.txt"].1, Mark::Quarantined);
    assert!(!world.contains_key("c.txt"));
    let after: BTreeMap<Place, (String, Mark)> = [
        ("a.txt".to_string(), ("x".to_string(), Mark::Outside)),
        ("c.txt".to_string(), ("z".to_string(), Mark::Quarantined)),
    ]
    .into();
    let next = marks_after(&marks, &after);
    assert_eq!(next, places(&["b.txt", "c.txt"]));
}

#[test]
fn a_place_changed_during_the_run_is_left_alone() {
    let dir = store("changed");
    let before = read_world(&dir, &places(&["a.txt"]), &BTreeSet::new()).unwrap();
    fs::write(dir.join("a.txt"), "the owner's").unwrap();
    let after: BTreeMap<Place, (String, Mark)> = [(
        "a.txt".to_string(),
        ("the agent's".to_string(), Mark::Quarantined),
    )]
    .into();
    let e = write_world(&dir, &before, &after, &places(&["a.txt"])).unwrap_err();
    assert!(e.contains("changed on disk"));
    assert_eq!(
        fs::read_to_string(dir.join("a.txt")).unwrap(),
        "the owner's"
    );
}

#[test]
fn writes_are_staged_and_leave_no_stray_file() {
    let dir = store("staged");
    fs::write(dir.join("a.md"), "unrelated").unwrap();
    let after: BTreeMap<Place, (String, Mark)> = [(
        "libri/a.txt".to_string(),
        ("novum".to_string(), Mark::Quarantined),
    )]
    .into();
    let changed = write_world(&dir, &BTreeMap::new(), &after, &places(&["libri/a.txt"])).unwrap();
    assert_eq!(changed, vec!["written: libri/a.txt"]);
    assert_eq!(
        fs::read_to_string(dir.join("libri/a.txt")).unwrap(),
        "novum"
    );
    assert_eq!(fs::read_to_string(dir.join("a.md")).unwrap(), "unrelated");
    assert!(!dir.join("libri/a.txt.annulus-new").exists());
}

#[test]
fn audits_are_never_overwritten() {
    let dir = store("log");
    let program = dir.join("work.annulus");
    let first = audit_path(&program, None);
    assert_eq!(first, dir.join("work.log"));
    let audit: Chain<Label> = Chain::new();
    write_audit(&first, &audit, &Key::test(), &[], 1).unwrap();
    assert!(write_audit(&first, &audit, &Key::test(), &[], 1).is_err());
    assert_eq!(audit_path(&program, None), dir.join("work.2.log"));
    assert!(fs::read_to_string(&first)
        .unwrap()
        .starts_with("# made with the test key"));
}

fn sealed_with_audit(name: &str) -> (PathBuf, PathBuf) {
    let dir = store(name);
    let mut audit: Chain<Label> = Chain::new();
    audit.push(Label::OpenWorkspace(1));
    audit.push(Label::CloseWorkspace(1));
    let log = dir.join("work.log");
    let store = Store::new(&dir);
    let seq = store.next_seal().unwrap();
    assert_eq!(seq, 1);
    let d = write_audit(&log, &audit, &Key::test(), &[awkward("nota")], seq).unwrap();
    store
        .seal_with_log(
            &every_kind(),
            [0, 0, 0],
            &BTreeSet::new(),
            &Key::test(),
            Some(&d),
            None,
        )
        .unwrap();
    (dir, log)
}

fn read_back(dir: &Path, log: &Path) -> Result<Log, String> {
    let mut key = Key::test();
    let store = Store::new(dir);
    store.open(&mut key).unwrap();
    store.read_audit(log, &key)
}

#[test]
fn a_signed_audit_reads_back_whole() {
    let (dir, log) = sealed_with_audit("log-whole");
    let a = read_back(&dir, &log).unwrap();
    assert_eq!((a.seq, a.entries), (1, 2));
    assert_eq!(a.main, Key::test().fingerprint);
}

#[test]
fn a_tampered_audit_is_refused() {
    let (dir, log) = sealed_with_audit("log-tamper");
    let text = fs::read_to_string(&log).unwrap();
    let cases = [
        text.replace("OpenWorkspace(1)", "OpenWorkspace(2)"),
        text.replace("# nota", "# alia nota"),
        text.lines()
            .filter(|l| !l.contains("CloseWorkspace"))
            .map(|l| format!("{l}\n"))
            .collect(),
        text.lines()
            .filter(|l| !l.starts_with(SIGNED))
            .map(|l| format!("{l}\n"))
            .collect(),
        text.replace(&format!("{SIGNED}\t1\t1\t"), &format!("{SIGNED}\t1\t2\t")),
        text.trim_end_matches('\n').to_string(),
    ];
    for (n, forged) in cases.iter().enumerate() {
        assert_ne!(*forged, text, "case {n} changed nothing");
        let path = dir.join(format!("forged{n}.log"));
        fs::write(&path, forged).unwrap();
        assert!(read_back(&dir, &path).is_err(), "case {n} was accepted");
    }
}

#[test]
fn an_audit_bound_to_an_unmade_seal_is_refused() {
    let (dir, _) = sealed_with_audit("log-unmade");
    let log = dir.join("later.log");
    write_audit(&log, &Chain::new(), &Key::test(), &[], 2).unwrap();
    let e = read_back(&dir, &log).unwrap_err();
    assert!(e.contains("seal 2"), "{e}");
}

#[test]
fn an_audit_without_the_key_says_it_is_unsigned() {
    let (dir, _) = sealed_with_audit("log-nullum");
    let log = dir.join("sine.log");
    write_audit(&log, &Chain::new(), &Key::none(), &[], 1).unwrap();
    assert!(fs::read_to_string(&log).unwrap().contains("# not signed"));
    assert!(read_back(&dir, &log).unwrap_err().contains("not signed"));
}

#[test]
fn no_store_holds_a_hidden_character() {
    let dir = store("hidden");
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    for name in [BANS, EVIDENCE, CONFIRMATIONS] {
        let text = fs::read_to_string(dir.join(name)).unwrap();
        assert!(
            !text
                .chars()
                .any(|c| c != '\n' && c != '\t' && annulus::lang::run::hidden(c)),
            "{name}"
        );
    }
}

#[test]
fn an_audit_whose_run_never_sealed_is_not_bound_to_the_next_seal() {
    // audit 3, #5: a run writes its audit for seal 2 and fails before sealing; the next
    // run takes seal 2 with its own audit. The first audit must not read as seal 2's.
    let (dir, _) = sealed_with_audit("log-orphan");
    let store = Store::new(&dir);
    let mut audit: Chain<Label> = Chain::new();
    audit.push(Label::OpenWorkspace(7));
    let orphan = dir.join("orphan.log");
    write_audit(&orphan, &audit, &Key::test(), &[], 2).unwrap();
    let next = dir.join("next.log");
    let d = write_audit(&next, &Chain::new(), &Key::test(), &[], 2).unwrap();
    let mut key = Key::test();
    let o = store.open(&mut key).unwrap();
    store
        .seal_with_log(&o.stores, o.counts, &o.marks, &key, Some(&d), None)
        .unwrap();
    assert_eq!(read_back(&dir, &next).unwrap().seq, 2);
    let e = read_back(&dir, &orphan).unwrap_err();
    assert!(e.contains("names another audit"), "{e}");
}

#[test]
fn an_audit_against_a_seal_that_names_none_is_refused() {
    let dir = store("log-none");
    let log = dir.join("work.log");
    write_audit(&log, &Chain::new(), &Key::test(), &[], 1).unwrap();
    seal_fresh(&dir, &every_kind(), &BTreeSet::new());
    let e = read_back(&dir, &log).unwrap_err();
    assert!(e.contains("names no audit"), "{e}");
}

/// The look-alike name: a file a agent wrote, read back under another capitalisation.
#[test]
fn quarantine_follows_a_file_under_another_capitalisation() {
    let dir = std::env::temp_dir().join(format!("annulus-fold-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("store")).unwrap();
    fs::write(dir.join("NOTES.TXT"), "the agent's words").unwrap();
    let marks: BTreeSet<String> = ["notes.txt".to_string()].into_iter().collect();
    let places: BTreeSet<String> = ["NOTES.TXT".to_string()].into_iter().collect();
    let world = read_world(&dir, &places, &marks).unwrap();
    assert_eq!(world["NOTES.TXT"].1, Mark::Quarantined);
    let twice: BTreeSet<String> = ["a.txt".to_string(), "A.TXT".to_string()]
        .into_iter()
        .collect();
    assert!(guard_places(&dir, &dir.join("store"), &twice).is_err());
    assert!(guard_places(&dir, &dir.join("store"), &places).is_ok());
}
