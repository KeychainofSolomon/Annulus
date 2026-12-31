//! The real key through the command line: approving, running, sealing, the spare, a
//! revoketion, and attacks on each. Wands are made with light work so the tests are quick;
//! the key's own cryptography is tested in `key`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use annulus::commands::{SETTINGS, STORE};
use annulus::store::{APPROVAL, LINEAGE, ROOTS, SIGNED};

const BINARY: &str = env!("CARGO_BIN_EXE_annulus");
const M: &str = "the master's own words";
const R: &str = "words for the run alone";
const LIGHT: annulus_key::Work = annulus_key::Work {
    log_n: 4,
    r: 1,
    p: 1,
};

const PROGRAM: &str = r#"
GRANT { file "notes.txt" read; budget 1; }
WORKSPACE {
    PURPOSE "count";
    LET t = START reader FOR facts;
    LET p = ASK t("notes.txt");
    SHOW CHECK p;
    FINISH t;
}
"#;

struct Scene {
    dir: PathBuf,
    key: PathBuf,
    spare: PathBuf,
}

fn scene(name: &str) -> Scene {
    let base = std::env::temp_dir().join(format!("annulus-key-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (dir, key, spare) = (base.join("opus"), base.join("E"), base.join("F"));
    for d in [&dir, &key, &spare] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(dir.join("count.annulus"), PROGRAM).unwrap();
    fs::write(dir.join("notes.txt"), "one\ntwo\n").unwrap();
    fs::write(dir.join(SETTINGS), annulus::agents::EXAMPLE).unwrap();
    annulus_key::make(&key, &spare, M, R, "test", LIGHT).unwrap();
    Scene { dir, key, spare }
}

fn annulus(dir: &Path, args: &[&str], words: &[&str]) -> Output {
    annulus_env(dir, args, words, None)
}

fn annulus_env(dir: &Path, args: &[&str], words: &[&str], crash: Option<u32>) -> Output {
    let mut child = Command::new(BINARY)
        .current_dir(dir)
        .args(args)
        .env_remove("ANNULUS_KEY")
        .env(
            "ANNULUS_TEST_CRASH",
            crash.map(|n| n.to_string()).unwrap_or_default(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    let mut input = child.stdin.take().unwrap();
    for w in words {
        let _ = writeln!(input, "{w}");
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

fn approve(s: &Scene, stick: &Path, words: &[&str]) -> Output {
    annulus(
        &s.dir,
        &["approve", "--key", stick.to_str().unwrap()],
        words,
    )
}

fn run(s: &Scene, stick: &Path, words: &[&str]) -> Output {
    annulus(
        &s.dir,
        &["run", "count.annulus", "--key", stick.to_str().unwrap()],
        words,
    )
}

#[test]
fn a_real_key_approves_then_runs_and_seals() {
    let s = scene("run");
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("annulus approve"), "{}", err(&o));

    let o = approve(&s, &s.key, &[M]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(s.dir.join(STORE).join(APPROVAL).exists());

    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "APPROVED\n");
    let log = fs::read_to_string(s.dir.join("count.log")).unwrap();
    assert!(!log.starts_with("# made with the test key"));
    // the roots are signed by the run secret, which the main secret vouches for
    let v = annulus_key::StickKey::open(&s.key).unwrap();
    let roots = fs::read_to_string(s.dir.join(STORE).join(ROOTS)).unwrap();
    let f: Vec<&str> = roots.lines().last().unwrap().split('\t').collect();
    // and the seal names this run's audit
    assert_eq!(
        f[4],
        format!("{}/-", annulus::core::sha256::hash_hex(log.as_bytes()))
    );
    assert_eq!(f[5], v.main);
    assert_eq!(f[6], v.run);
    assert_eq!(f[7], v.bond);
    // the audit is signed the same way
    let last: Vec<&str> = log.lines().last().unwrap().split('\t').collect();
    assert_eq!(last[0], SIGNED);
    assert_eq!(last[3], v.main);
    assert_eq!(last[4], v.run);
    assert_eq!(last[5], v.bond);
    // the store keeps the lineage; the key keeps the anchor
    assert!(s.dir.join(STORE).join(LINEAGE).exists());
    assert_eq!(fs::read_dir(v.anchors()).unwrap().count(), 1);

    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "a second run opens what the first sealed: {}",
        err(&o)
    );
}

#[test]
fn the_wrong_words_or_none_refuse() {
    let s = scene("words");
    assert_eq!(approve(&s, &s.key, &[R]).status.code(), Some(2));
    assert_eq!(approve(&s, &s.key, &[M]).status.code(), Some(0));
    let o = run(&s, &s.key, &[R, M]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("does not open"), "{}", err(&o));
    let o = run(&s, &s.key, &[M, "a wrong run passphrase"]);
    assert_eq!(o.status.code(), Some(2));
    let o = run(&s, &s.key, &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("no passphrase"), "{}", err(&o));
    assert!(
        !s.dir.join(STORE).join(ROOTS).exists(),
        "nothing was sealed"
    );
}

#[test]
fn the_test_key_is_refused_by_a_real_keys_store() {
    let s = scene("probatio");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let o = annulus(&s.dir, &["run", "count.annulus", "--test-key"], &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("test key is refused"), "{}", err(&o));
}

#[test]
fn a_store_of_the_test_key_is_not_taken_over_by_a_real_key() {
    let s = scene("takeover");
    let o = annulus(&s.dir, &["run", "count.annulus", "--test-key"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("make a new store"), "{}", err(&o));
}

#[test]
fn a_key_of_another_owner_is_refused() {
    let s = scene("stranger");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let other = s.dir.parent().unwrap().join("G");
    let other_spare = s.dir.parent().unwrap().join("H");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&other_spare).unwrap();
    annulus_key::make(&other, &other_spare, M, R, "", LIGHT).unwrap();
    let o = run(&s, &other, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("another owner"), "{}", err(&o));
}

#[test]
fn the_spare_works_the_same_store_and_a_rollback_is_caught() {
    let s = scene("spare");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let before = s.dir.parent().unwrap().join("old-store");
    copy_dir(&s.dir.join(STORE), &before);
    // the spare has never seen this store: it is refused until the owner adopts it
    let o = run(&s, &s.spare, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("annulus adopt"), "{}", err(&o));
    let o = annulus(&s.dir, &["adopt", "--key", s.spare.to_str().unwrap()], &[M]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let o = run(&s, &s.spare, &[M, R]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "the spare is of the lineage: {}",
        err(&o)
    );
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    // put back the store as it was two seals ago
    fs::remove_dir_all(s.dir.join(STORE)).unwrap();
    copy_dir(&before, &s.dir.join(STORE));
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("rolled back or replaced"), "{}", err(&o));
    // the store deleted outright
    fs::remove_dir_all(s.dir.join(STORE)).unwrap();
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn a_revoked_key_opens_nothing_and_the_spare_approves_again() {
    let s = scene("revoke");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let lost = annulus_key::StickKey::open(&s.key).unwrap();
    let mut spare = annulus_key::StickKey::open(&s.spare).unwrap();
    spare.revoke(lost.fingerprint(), M).unwrap();
    // what the lost key sealed is no longer trusted until the owner adopts it
    let o = run(&s, &s.spare, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("annulus adopt"), "{}", err(&o));
    assert!(fs::read_to_string(s.dir.join(STORE).join(LINEAGE))
        .unwrap()
        .contains("REVOKED"));
    let o = annulus(&s.dir, &["adopt", "--key", s.spare.to_str().unwrap()], &[M]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    // a revoketion changes the constitution's digest: the old approval no longer holds
    let o = run(&s, &s.spare, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("annulus approve"), "{}", err(&o));
    assert_eq!(approve(&s, &s.spare, &[M]).status.code(), Some(0));
    assert_eq!(run(&s, &s.spare, &[M, R]).status.code(), Some(0));
    // the lost key learns of its revoketion from the store, and is refused
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("revoked"), "{}", err(&o));
    assert_eq!(
        annulus_key::StickKey::open(&s.key).unwrap().status(),
        annulus_key::Status::Revoked
    );
    let o = approve(&s, &s.key, &[M]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn a_forged_roots_record_is_refused() {
    let s = scene("forged");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let path = s.dir.join(STORE).join(ROOTS);
    let line = fs::read_to_string(&path).unwrap();
    let mut f: Vec<String> = line.trim_end().split('\t').map(String::from).collect();
    // a stranger's key, with a bond it made itself
    let stranger = annulus_key::SigningKey::from_seed([5; 32]);
    f[5] = stranger.public_key();
    f[6] = annulus_key::bond_for(&stranger, &f[5]);
    fs::write(&path, f.join("\t") + "\n").unwrap();
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn the_second_key_needs_the_main_passphrase() {
    let s = scene("confirm");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let o = annulus(
        &s.dir,
        &["confirm", "00000000", "--key", s.key.to_str().unwrap()],
        &[R],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("does not open"), "{}", err(&o));
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_file() {
            fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn an_old_signed_record_replayed_at_the_end_is_refused() {
    let s = scene("replay");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let first = s.dir.parent().unwrap().join("first-store");
    copy_dir(&s.dir.join(STORE), &first);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    // the stores of the first run, with the first record appended after the second
    let roots = fs::read_to_string(s.dir.join(STORE).join(ROOTS)).unwrap();
    let line1 = roots.lines().next().unwrap().to_string();
    fs::remove_dir_all(s.dir.join(STORE)).unwrap();
    copy_dir(&first, &s.dir.join(STORE));
    fs::write(s.dir.join(STORE).join(ROOTS), format!("{roots}{line1}\n")).unwrap();
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn an_approval_by_a_stranger_is_refused() {
    let s = scene("lex");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let stranger = annulus_key::SigningKey::from_seed([6; 32]);
    let digest = annulus::core::state::digest_constitution(
        &annulus::agents::constitution(
            &annulus::agents::Settings::parse(annulus::agents::EXAMPLE).unwrap(),
        ),
        &[],
    );
    let sig = annulus::key::sign(&stranger, &digest);
    fs::write(
        s.dir.join(STORE).join(APPROVAL),
        format!("{}\t{sig}\n", stranger.public_key()),
    )
    .unwrap();
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("not approved"), "{}", err(&o));
}

#[test]
fn a_removed_anchor_and_an_older_store_are_refused() {
    // the key saw a later state; its anchor is deleted and an older, validly
    // signed store put back
    let s = scene("noanchor");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let old = s.dir.parent().unwrap().join("old-store");
    copy_dir(&s.dir.join(STORE), &old);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let v = annulus_key::StickKey::open(&s.key).unwrap();
    for e in fs::read_dir(v.anchors()).unwrap().flatten() {
        fs::remove_file(e.path()).unwrap();
    }
    fs::remove_dir_all(s.dir.join(STORE)).unwrap();
    copy_dir(&old, &s.dir.join(STORE));
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("no anchor"), "{}", err(&o));
}

#[test]
fn a_lineage_rolled_back_behind_the_anchor_is_refused() {
    let s = scene("stirps");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let before_store = fs::read_to_string(s.dir.join(STORE).join(LINEAGE)).unwrap();
    let before_stick = fs::read_to_string(s.key.join("ANNULUS-KEY").join("lineage.txt")).unwrap();
    // a new spare is made, and the key sees the longer lineage
    let mut w = annulus_key::StickKey::open(&s.key).unwrap();
    let g = s.dir.parent().unwrap().join("G");
    fs::create_dir_all(&g).unwrap();
    annulus_key::add_spare(&mut w, &g, M, R, LIGHT).unwrap();
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    // both copies put back to the shorter lineage, which is a true, signed prefix
    fs::write(s.dir.join(STORE).join(LINEAGE), before_store).unwrap();
    fs::write(s.key.join("ANNULUS-KEY").join("lineage.txt"), before_stick).unwrap();
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("lineage"), "{}", err(&o));
}

#[test]
fn a_lineage_rolled_back_behind_a_cut_down_anchor_is_refused() {
    // the same rollback as above, with the anchor cut to its first two
    // fields so the lineage it saw is gone
    let s = scene("stirps-cut");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let before_store = fs::read_to_string(s.dir.join(STORE).join(LINEAGE)).unwrap();
    let before_stick = fs::read_to_string(s.key.join("ANNULUS-KEY").join("lineage.txt")).unwrap();
    let mut w = annulus_key::StickKey::open(&s.key).unwrap();
    let g = s.dir.parent().unwrap().join("G");
    fs::create_dir_all(&g).unwrap();
    annulus_key::add_spare(&mut w, &g, M, R, LIGHT).unwrap();
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    fs::write(s.dir.join(STORE).join(LINEAGE), before_store).unwrap();
    fs::write(s.key.join("ANNULUS-KEY").join("lineage.txt"), before_stick).unwrap();
    let v = annulus_key::StickKey::open(&s.key).unwrap();
    let mut cut = 0;
    for e in fs::read_dir(v.anchors()).unwrap().flatten() {
        let a = fs::read_to_string(e.path()).unwrap();
        let f: Vec<&str> = a.trim().split('\t').collect();
        assert_eq!(f.len(), 4, "a real key's anchor records the lineage");
        fs::write(e.path(), format!("{}\t{}", f[0], f[1])).unwrap();
        cut += 1;
    }
    assert_eq!(cut, 1);
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        err(&o).contains("does not record the lineage"),
        "{}",
        err(&o)
    );
}

#[test]
fn an_interrupted_seal_is_undone_at_the_next_opening() {
    // a seal stopped after the stores grew but before the roots were signed
    use annulus::store::{BANS, CONFIRMATIONS, EVIDENCE, JOURNAL, MARKS};
    let s = scene("journal");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let store = s.dir.join(STORE);
    let len = |n: &str| fs::metadata(store.join(n)).map(|m| m.len()).unwrap_or(0);
    let marks = fs::read_to_string(store.join(MARKS)).unwrap_or_default();
    let journal = format!(
        "{}\t{}\t{}\t{}\n{}\n",
        len(BANS),
        len(EVIDENCE),
        len(CONFIRMATIONS),
        len(ROOTS),
        marks.replace('\n', "\\n")
    );
    fs::write(store.join(JOURNAL), journal).unwrap();
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(store.join(BANS))
        .unwrap();
    writeln!(f, "half-written").unwrap();
    drop(f);
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(!store.join(JOURNAL).exists());
}

#[test]
fn a_journal_cannot_roll_the_store_back_past_the_anchor() {
    let s = scene("journal-attack");
    approve(&s, &s.key, &[M]);
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
    let store = s.dir.join(STORE);
    // a planted journal cutting every store back to nothing
    fs::write(store.join(annulus::store::JOURNAL), "0\t0\t0\t0\n-\n").unwrap();
    let o = run(&s, &s.key, &[M, R]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn a_seal_cut_off_after_any_step_leaves_a_store_that_opens() {
    // kill after every write of a seal (outside reviews: crash recovery); the next run
    // must open the store and seal it whole
    for step in 1..=9 {
        let s = scene(&format!("crash-{step}"));
        approve(&s, &s.key, &[M]);
        assert_eq!(run(&s, &s.key, &[M, R]).status.code(), Some(0));
        let args = ["run", "count.annulus", "--key", s.key.to_str().unwrap()];
        let o = annulus_env(&s.dir, &args, &[M, R], Some(step));
        assert_eq!(o.status.code(), Some(99), "step {step}: {}", err(&o));
        let o = run(&s, &s.key, &[M, R]);
        assert_eq!(
            o.status.code(),
            Some(0),
            "after a cut at step {step}: {}",
            err(&o)
        );
        let o = run(&s, &s.key, &[M, R]);
        assert_eq!(
            o.status.code(),
            Some(0),
            "and again, step {step}: {}",
            err(&o)
        );
    }
}
