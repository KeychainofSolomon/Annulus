//! The key: making, opening, unlocking, the lineage, and attacks on each.

use annulus_key::{Lineage, Role, Secret, Status, StickKey, Work};
use std::fs;
use std::path::PathBuf;

const LIGHT: Work = Work {
    log_n: 4,
    r: 1,
    p: 1,
};
const M: &str = "the main's own words";
const R: &str = "words for the run alone";

fn stick(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("annulus-key-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn pair(tag: &str) -> (StickKey, StickKey, PathBuf, PathBuf) {
    let (a, b) = (stick(&format!("{tag}-a")), stick(&format!("{tag}-b")));
    let (va, vb) = annulus_key::make(&a, &b, M, R, "test", LIGHT).unwrap();
    (va, vb, a, b)
}

#[test]
fn made_at_once_and_opened() {
    let (va, vb, a, b) = pair("made");
    assert_eq!(va.role, Role::Main);
    assert_eq!(vb.role, Role::Spare);
    assert_ne!(va.fingerprint(), vb.fingerprint());
    assert_eq!(va.lineage, vb.lineage);
    let oa = StickKey::open(&a).unwrap();
    assert_eq!(oa.fingerprint(), va.fingerprint());
    assert_eq!(StickKey::open(&b).unwrap().fingerprint(), vb.fingerprint());
    assert_eq!(oa.status(), Status::Live);
    let k = oa.unlock(Secret::Main, M).unwrap();
    assert_eq!(k.public_key(), oa.main);
    let r = oa.unlock(Secret::Run, R).unwrap();
    assert_eq!(r.public_key(), oa.run);
    assert!(oa.anchors().is_dir());
    assert!(!a.join("ANNULUS-KEY.new").exists());
}

#[test]
fn the_wrong_words_open_nothing() {
    let (va, _, _, _) = pair("words");
    assert!(va.unlock(Secret::Main, R).is_err());
    assert!(va.unlock(Secret::Run, M).is_err());
    assert!(va.unlock(Secret::Main, "the main's own word").is_err());
}

#[test]
fn words_must_be_long_and_different() {
    let (a, b) = (stick("short-a"), stick("short-b"));
    assert!(annulus_key::make(&a, &b, "short", R, "", LIGHT).is_err());
    assert!(annulus_key::make(&a, &b, M, M, "", LIGHT).is_err());
    assert!(!a.join("ANNULUS-KEY").exists() && !b.join("ANNULUS-KEY").exists());
}

#[test]
fn a_key_is_never_overwritten() {
    let (_, _, a, b) = pair("recut");
    let c = stick("recut-c");
    assert!(annulus_key::make(&a, &c, M, R, "", LIGHT).is_err());
    assert!(annulus_key::make(&c, &b, M, R, "", LIGHT).is_err());
    assert!(
        !c.join("ANNULUS-KEY").exists(),
        "a failed making leaves nothing"
    );
    assert!(
        annulus_key::make(&c, &c, M, R, "", LIGHT).is_err(),
        "two sticks are needed"
    );
}

fn rewrite(stick: &std::path::Path, f: impl Fn(&str) -> String) {
    let p = stick.join("ANNULUS-KEY").join("key.txt");
    let t = fs::read_to_string(&p).unwrap();
    fs::write(&p, f(&t)).unwrap();
}

#[test]
fn a_doctored_key_is_refused() {
    let (va, vb, a, _) = pair("doctor");
    // another run key, bound by nobody
    let other = annulus_key::SigningKey::from_seed([9; 32]).public_key();
    rewrite(&a, |t| t.replace(&va.run, &other));
    assert!(StickKey::open(&a).is_err());
    rewrite(&a, |t| t.replace(&other, &va.run));
    assert!(StickKey::open(&a).is_ok());
    // the name and kind are under the bond too
    rewrite(&a, |t| t.replace("role\tmain", "role\tspare"));
    assert!(StickKey::open(&a).is_err());
    rewrite(&a, |t| t.replace("role\tspare", "role\tmain"));
    // the spare's locked main secret moved into the key does not open
    let spare = fs::read_to_string(vb.dir().join("key.txt")).unwrap();
    let spare_locked = spare
        .lines()
        .find(|l| l.starts_with("locked\tmain"))
        .unwrap()
        .to_string();
    rewrite(&a, |t| {
        t.lines()
            .map(|l| {
                if l.starts_with("locked\tmain") {
                    spare_locked.clone()
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    });
    let v = StickKey::open(&a).unwrap();
    assert!(v.unlock(Secret::Main, M).is_err());
    // the run secret moved into the main slot does not open either
    let own = fs::read_to_string(va.dir().join("key.txt")).unwrap();
    let run_locked = own.lines().find(|l| l.starts_with("locked\trun")).unwrap();
    let as_main = run_locked.replacen("locked\trun", "locked\tmain", 1);
    rewrite(&a, |t| {
        t.lines()
            .map(|l| {
                if l.starts_with("locked\tmain") {
                    as_main.clone()
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    });
    assert!(StickKey::open(&a).unwrap().unlock(Secret::Main, R).is_err());
    // a key asking for absurd work is refused before any work is done
    let heavy = own.replacen("locked\tmain\t4\t", "locked\tmain\t30\t", 1);
    fs::write(va.dir().join("key.txt"), heavy).unwrap();
    assert!(StickKey::open(&a).is_err());
}

#[test]
fn the_spare_revokes_a_lost_key() {
    let (va, _, a, b) = pair("revoke");
    let mut spare = StickKey::open(&b).unwrap();
    assert!(
        spare.revoke(va.fingerprint(), R).is_err(),
        "the run passphrase do not revoke"
    );
    spare.revoke(va.fingerprint(), M).unwrap();
    let spare = StickKey::open(&b).unwrap();
    assert!(spare.lineage.is_revoked(va.fingerprint()));
    assert_eq!(
        spare.lineage.live_keys(),
        vec![spare.fingerprint().to_string()]
    );
    // the lost key's own copy is behind; joined with the spare's, the later one wins
    let lost = StickKey::open(&a).unwrap();
    let joined = Lineage::reconcile(&lost.lineage, &spare.lineage).unwrap();
    assert!(joined.is_revoked(va.fingerprint()));
    // once its copy is brought up to date, the lost key is revoked and does nothing
    let mut lost = lost;
    lost.write_lineage(&spare.lineage).unwrap();
    assert_eq!(StickKey::open(&a).unwrap().status(), Status::Revoked);
    assert!(lost.revoke(spare.fingerprint(), M).is_err());
    let c = stick("revoke-c");
    assert!(annulus_key::add_spare(&mut lost, &c, M, R, LIGHT).is_err());
}

#[test]
fn the_last_key_cannot_be_revoked_and_none_revokes_itself() {
    let (va, vb, _, b) = pair("last");
    let mut spare = StickKey::open(&b).unwrap();
    assert!(spare.revoke(vb.fingerprint(), M).is_err());
    spare.revoke(va.fingerprint(), M).unwrap();
    assert!(
        spare.revoke(va.fingerprint(), M).is_err(),
        "a key is revoked once"
    );
}

#[test]
fn a_remaining_key_makes_a_new_spare() {
    let (va, _, a, b) = pair("add_spare");
    let mut spare = StickKey::open(&b).unwrap();
    spare.revoke(va.fingerprint(), M).unwrap();
    let c = stick("add_spare-c");
    assert!(annulus_key::add_spare(&mut spare, &c, "other words entirely", R, LIGHT).is_err());
    assert!(!c.join("ANNULUS-KEY").exists());
    let n = annulus_key::add_spare(&mut spare, &c, M, R, LIGHT).unwrap();
    let n2 = StickKey::open(&c).unwrap();
    assert_eq!(n2.fingerprint(), n.fingerprint());
    assert!(n2.unlock(Secret::Main, M).is_ok());
    let s = StickKey::open(&b).unwrap();
    assert!(s.lineage.is_live(n.fingerprint()));
    assert!(s.lineage.is_revoked(va.fingerprint()));
    // onto an old stick: refused, it already holds a key
    assert!(annulus_key::add_spare(&mut spare, &a, M, R, LIGHT).is_err());
}

#[test]
fn a_doctored_lineage_is_refused() {
    let (va, _, a, b) = pair("lineage");
    let mut spare = StickKey::open(&b).unwrap();
    spare.revoke(va.fingerprint(), M).unwrap();
    let text = fs::read_to_string(b.join("ANNULUS-KEY").join("lineage.txt")).unwrap();
    // drop the revocation: the lineage is shorter, but still a true prefix
    let first: String = text.lines().next().unwrap().to_string() + "\n";
    let short = Lineage::decode(&first).unwrap();
    assert!(
        spare.write_lineage(&short).is_ok(),
        "an older copy changes nothing"
    );
    assert!(StickKey::open(&b)
        .unwrap()
        .lineage
        .is_revoked(va.fingerprint()));
    // a forged act, signed by a stranger, is refused
    let stranger = annulus_key::SigningKey::from_seed([3; 32]);
    let mut forged = StickKey::open(&a).unwrap().lineage;
    assert!(forged.revoke(spare.fingerprint(), &stranger).is_err());
    // editing a line breaks the chain or a signature
    let edited = text.replacen("REVOKED", "REVOKED ", 1);
    assert!(Lineage::decode(&edited).is_err());
    let swapped = text.replace(va.fingerprint(), "x");
    assert!(Lineage::decode(&swapped).is_err());
    // a key from another lineage cannot be joined to this one
    let (_, other, _, _) = pair("lineage-other");
    assert!(Lineage::reconcile(&other.lineage, &spare.lineage).is_err());
}

#[test]
fn diverged_copies_are_refused() {
    let (va, vb, a, b) = pair("diverge");
    let mut key = StickKey::open(&a).unwrap();
    let mut spare = StickKey::open(&b).unwrap();
    let (c, d) = (stick("diverge-c"), stick("diverge-d"));
    annulus_key::add_spare(&mut key, &c, M, R, LIGHT).unwrap();
    annulus_key::add_spare(&mut spare, &d, M, R, LIGHT).unwrap();
    assert!(Lineage::reconcile(&key.lineage, &spare.lineage).is_err());
    let _ = (va, vb);
}

#[test]
fn a_key_asking_for_other_work_is_refused_before_any_work() {
    let (va, _, a, _) = pair("work");
    let own = fs::read_to_string(va.dir().join("key.txt")).unwrap();
    // within the old bounds, but not the work a key is made with (audit V02)
    let heavy = own.replacen("locked\trun\t4\t1\t1\t", "locked\trun\t20\t16\t1\t", 1);
    assert_ne!(heavy, own);
    fs::write(va.dir().join("key.txt"), heavy).unwrap();
    let e = StickKey::open(&a).unwrap_err();
    assert!(e.contains("inadmissible"), "{e}");
    let (c, d) = (stick("work-c"), stick("work-d"));
    let other = Work {
        log_n: 10,
        r: 8,
        p: 1,
    };
    assert!(annulus_key::make(&c, &d, M, R, "", other).is_err());
}

#[test]
fn an_interrupted_making_is_finished() {
    let (_, vb, _, b) = pair("finish");
    // as if the power failed before the spare was put in place
    fs::rename(vb.dir(), b.join("ANNULUS-KEY.new")).unwrap();
    assert!(StickKey::open(&b).is_err());
    let v = annulus_key::finish(&b).unwrap();
    assert_eq!(v.fingerprint(), vb.fingerprint());
    assert!(annulus_key::finish(&b).is_err(), "only once");
    let empty = stick("finish-empty");
    assert!(annulus_key::finish(&empty).is_err());
}

#[cfg(unix)]
#[test]
fn a_planted_link_beside_the_lineage_is_not_followed() {
    // second review: the lineage was rewritten through the fixed name lineage.new
    let (va, _, _, b) = pair("link");
    let victim = stick("link-victim").join("precious.txt");
    fs::write(&victim, "untouched").unwrap();
    std::os::unix::fs::symlink(&victim, b.join("ANNULUS-KEY").join("lineage.new")).unwrap();
    let mut spare = StickKey::open(&b).unwrap();
    spare.revoke(va.fingerprint(), M).unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
    assert!(StickKey::open(&b)
        .unwrap()
        .lineage
        .is_revoked(va.fingerprint()));
}

#[test]
fn a_revoked_key_gives_no_key() {
    let (va, _, a, b) = pair("nokey");
    let mut spare = StickKey::open(&b).unwrap();
    spare.revoke(va.fingerprint(), M).unwrap();
    let mut lost = StickKey::open(&a).unwrap();
    lost.write_lineage(&spare.lineage).unwrap();
    assert!(lost.unlock(Secret::Main, M).is_err());
    assert!(lost.unlock(Secret::Run, R).is_err());
}

#[test]
fn two_acts_on_one_key_cannot_both_be_written() {
    // two copies of the spare, as two programs would hold, each adding a new spare
    let (_, _, _, b) = pair("concurrent");
    let mut one = StickKey::open(&b).unwrap();
    let mut two = StickKey::open(&b).unwrap();
    let (c, d) = (stick("concurrent-c"), stick("concurrent-d"));
    annulus_key::add_spare(&mut one, &c, M, R, LIGHT).unwrap();
    assert!(
        annulus_key::add_spare(&mut two, &d, M, R, LIGHT).is_err(),
        "the second finds the first's act"
    );
    let on_stick = StickKey::open(&b).unwrap().lineage;
    assert_eq!(on_stick.length(), 2);
}
