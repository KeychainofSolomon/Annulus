use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use annulus::core::*;
use annulus::key::Key;
use annulus::store::*;

fn store(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("annulus-audit-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn drop_last_line(p: &PathBuf) {
    let t = fs::read_to_string(p).unwrap();
    let mut l: Vec<&str> = t.lines().collect();
    l.pop();
    fs::write(p, l.iter().map(|x| format!("{x}\n")).collect::<String>()).unwrap();
}

fn unspent_confirmed(s: &Stores, fp: &str) -> bool {
    let e = s.confirmations.entries();
    e.iter().enumerate().any(|(n, k)| {
        *k == Confirmation::Confirmed(fp.into()) && !e.contains(&Confirmation::Spent(n))
    })
}

#[test]
fn a_rollback_cannot_revive_a_spent_second_key() {
    let mut w = Key::test();
    let dir = store("rollback");
    let d = Store::new(&dir);
    let fp = "f00d".to_string();
    let none = BTreeSet::new();
    let mut o = d.open(&mut w).unwrap();
    o.stores.confirmations.push(Confirmation::Asked(fp.clone()));
    d.seal(&o.stores, o.counts, &none, &w).unwrap();
    let mut o = d.open(&mut w).unwrap();
    assert!(o.stores.confirm(&fp, &w));
    d.seal(&o.stores, o.counts, &none, &w).unwrap();
    let mut o = d.open(&mut w).unwrap();
    let n = o
        .stores
        .confirmations
        .entries()
        .iter()
        .position(|k| *k == Confirmation::Confirmed(fp.clone()))
        .unwrap();
    o.stores.confirmations.push(Confirmation::Spent(n));
    d.seal(&o.stores, o.counts, &none, &w).unwrap();
    assert!(!unspent_confirmed(&d.open(&mut w).unwrap().stores, &fp));
    drop_last_line(&dir.join(CONFIRMATIONS));
    drop_last_line(&dir.join(ROOTS));
    let e = d.open(&mut w).err().expect("a rollback is refused");
    assert!(e.contains("rolled back or replaced"), "{e}");
}

#[test]
fn a_deleted_store_is_refused_not_started_afresh() {
    let mut w = Key::test();
    let dir = store("wipe");
    let d = Store::new(&dir);
    let mut o = d.open(&mut w).unwrap();
    o.stores
        .bans
        .push(BanEntry::BanForever("agent:one:aa".into()));
    let marks: BTreeSet<String> = ["agent.txt".to_string()].into();
    d.seal(&o.stores, o.counts, &marks, &w).unwrap();
    for f in [BANS, EVIDENCE, CONFIRMATIONS, ROOTS, MARKS] {
        fs::remove_file(dir.join(f)).unwrap();
    }
    let e = d.open(&mut w).err().expect("a deleted store is refused");
    assert!(e.contains("refusing to start afresh"), "{e}");
}

#[test]
fn a_rolled_back_ban_list_cannot_lift_a_ban() {
    let mut w = Key::test();
    let dir = store("lift");
    let d = Store::new(&dir);
    let o = d.open(&mut w).unwrap();
    d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    let mut o = d.open(&mut w).unwrap();
    o.stores
        .bans
        .push(BanEntry::BanForever("agent:one:aa".into()));
    d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    drop_last_line(&dir.join(BANS));
    drop_last_line(&dir.join(ROOTS));
    let e = d.open(&mut w).err().expect("refused");
    assert!(e.contains("rolled back or replaced"), "{e}");
}

#[test]
fn an_unchanged_store_opens_and_seals_across_runs() {
    let mut w = Key::test();
    let dir = store("steady");
    let d = Store::new(&dir);
    for _ in 0..3 {
        let o = d.open(&mut w).unwrap();
        d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    }
    assert!(d.open(&mut w).unwrap().roots.is_some());
}

#[test]
fn a_request_is_confirmed_once() {
    let w = Key::test();
    let mut s = Stores::install(&w);
    assert!(!s.confirm("f00d", &w));
    s.confirmations.push(Confirmation::Asked("f00d".into()));
    assert!(s.confirm("f00d", &w));
    assert!(!s.confirm("f00d", &w));
    s.confirmations.push(Confirmation::Spent(1));
    assert!(!s.confirm("f00d", &w));
    s.confirmations.push(Confirmation::Asked("f00d".into()));
    assert!(s.confirm("f00d", &w));
}

#[cfg(unix)]
#[test]
fn a_link_to_the_store_finds_the_same_anchor() {
    let mut w = Key::test();
    let dir = store("alias");
    let d = Store::new(&dir);
    let o = d.open(&mut w).unwrap();
    d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    let mut o = d.open(&mut w).unwrap();
    o.stores
        .bans
        .push(BanEntry::BanForever("agent:one:aa".into()));
    d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    drop_last_line(&dir.join(BANS));
    drop_last_line(&dir.join(ROOTS));
    let alias = dir.with_extension("alias");
    let _ = fs::remove_file(&alias);
    std::os::unix::fs::symlink(&dir, &alias).unwrap();
    let e = Store::new(&alias)
        .open(&mut w)
        .err()
        .expect("a rollback through a link is refused");
    assert!(e.contains("rolled back or replaced"), "{e}");
}

#[test]
fn a_store_without_its_anchor_is_refused_until_adopted() {
    let mut w = Key::test();
    let dir = store("adopt");
    let d = Store::new(&dir);
    let o = d.open(&mut w).unwrap();
    d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    let elsewhere = std::env::temp_dir().join(format!("annulus-elsewhere-{}", std::process::id()));
    let _ = fs::remove_dir_all(&elsewhere);
    let moved = Store::anchored(&dir, &elsewhere);
    let e = moved.open(&mut w).err().expect("refused");
    assert!(e.contains("no anchor"), "{e}");
    moved.adopt(&mut w, annulus::hours::now()).unwrap();
    assert!(moved.open(&mut w).is_ok());
    drop_last_line(&dir.join(EVIDENCE));
    drop_last_line(&dir.join(ROOTS));
    assert!(moved.adopt(&mut w, annulus::hours::now()).is_err());
}

#[test]
fn only_one_run_holds_the_store() {
    let dir = store("lock");
    let d = Store::new(&dir);
    let first = d.lock().unwrap();
    let e = d.lock().expect_err("a second holder is refused");
    assert!(e.contains("another run holds this store"), "{e}");
    drop(first);
    assert!(d.lock().is_ok());
}

#[test]
fn an_anchor_kept_inside_its_store_or_by_a_relative_path_is_refused() {
    let mut w = Key::test();
    let dir = store("inside");
    let e = Store::anchored(&dir, &dir.join("anchors"))
        .open(&mut w)
        .err()
        .expect("inside");
    assert!(e.contains("inside the store"), "{e}");
    let e = Store::anchored(&dir, std::path::Path::new("anchors"))
        .open(&mut w)
        .err()
        .expect("relative");
    assert!(e.contains("absolute"), "{e}");
}

#[test]
fn a_stale_staging_file_does_not_block_the_next_seal() {
    let mut w = Key::test();
    let dir = store("stale");
    let d = Store::new(&dir);
    let o = d.open(&mut w).unwrap();
    d.seal(&o.stores, o.counts, &BTreeSet::new(), &w).unwrap();
    fs::write(dir.join(format!("{MARKS}.annulus-new")), "half").unwrap();
    let o = d.open(&mut w).unwrap();
    d.seal(&o.stores, o.counts, &["x.txt".to_string()].into(), &w)
        .unwrap();
    assert!(d.open(&mut w).unwrap().marks.contains("x.txt"));
}

#[test]
fn an_oversized_place_is_refused_before_it_is_read() {
    let dir = store("huge");
    let f = fs::File::create(dir.join("huge.txt")).unwrap();
    f.set_len(MAX_PLACE + 1).unwrap();
    let places: BTreeSet<String> = ["huge.txt".to_string()].into();
    let e = read_world(&dir, &places, &BTreeSet::new()).expect_err("too large");
    assert!(e.contains("larger than"), "{e}");
}
