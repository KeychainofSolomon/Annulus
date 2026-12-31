use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::core::sha256::hash_hex;
use crate::core::state::{fingerprint_effects, verify, Chain, Roots, GENESIS};
use crate::core::*;
use crate::key::{Approval, Key};

pub const BANS: &str = "bans.log";
pub const EVIDENCE: &str = "evidence.log";
pub const CONFIRMATIONS: &str = "confirmations.log";
pub const ROOTS: &str = "roots.log";
pub const PENDING: &str = "pending.log";
pub const MARKS: &str = "quarantine.txt";
pub const LOCK: &str = "store.lock";
/// The store's copy of its keys' lineage (a real key's store only).
pub const LINEAGE: &str = "lineage.txt";
/// The owner's approval of the Constitution.
pub const APPROVAL: &str = "approval.txt";
/// The journal of a seal in progress: the stores' lengths before it began, so an
/// interrupted seal is undone at the next opening.
pub const JOURNAL: &str = "sealing.journal";
/// The journal of the world's writes: written before the seal and named by it, so a run cut
/// off after sealing is carried through at the next opening.
pub const WORLD_JOURNAL: &str = "writes.journal";
const STAGED: &str = ".annulus-new";
pub const MAX_STORE: u64 = 64 << 20;
pub const MAX_PLACE: u64 = 8 << 20;

fn read_bounded(path: &Path, max: u64) -> std::io::Result<String> {
    let len = fs::metadata(path)?.len();
    if len > max {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("larger than {max} bytes"),
        ));
    }
    fs::read_to_string(path)
}

pub struct Store {
    pub dir: PathBuf,
    anchors: Option<PathBuf>,
}

/// Whom a store trusts to have sealed its stores.
enum Trust {
    /// No key in hand and no lineage: any valid signature is read (nothing is sealed).
    Any,
    /// A store without a lineage, opened with this (test) key.
    OwnerKey(String),
    /// A real key's store: its lineage decides.
    Lineage(annulus_key::Lineage),
}

pub struct Opened {
    pub stores: Stores,
    pub roots: Option<Roots>,
    pub counts: [usize; 3],
    pub marks: BTreeSet<Place>,
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if crate::lang::run::hidden(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

fn unescape(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('u') => {
                let rest: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let code = rest
                    .strip_prefix('{')
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .and_then(char::from_u32)
                    .ok_or("a broken escape")?;
                out.push(code);
            }
            _ => return Err("a broken escape".into()),
        }
    }
    Ok(out)
}

fn join(fields: &[String]) -> String {
    fields
        .iter()
        .map(|f| escape(f))
        .collect::<Vec<_>>()
        .join("\t")
}

fn split(line: &str) -> Result<Vec<String>, String> {
    line.split('\t').map(unescape).collect()
}

pub fn verb_name(v: Verb) -> &'static str {
    match v {
        Verb::Write => "write",
        Verb::Create => "create",
        Verb::Delete => "delete",
    }
}

fn verb_of(s: &str) -> Result<Verb, String> {
    Ok(match s {
        "write" => Verb::Write,
        "create" => Verb::Create,
        "delete" => Verb::Delete,
        _ => return Err(format!("an unknown action {s}")),
    })
}

fn number(s: &str) -> Result<u64, String> {
    s.parse().map_err(|_| format!("not a number: {s}"))
}

pub trait Record: Sized + Debug {
    fn encode(&self) -> Vec<String>;
    fn decode(fields: &[String]) -> Result<Self, String>;
}

impl Record for BanEntry {
    fn encode(&self) -> Vec<String> {
        match self {
            BanEntry::BanForever(s) => vec!["ban-forever".into(), s.clone()],
            BanEntry::Ban(s, reach) => {
                let mut f = vec!["ban".into(), s.clone()];
                for r in reach {
                    f.push(verb_name(r.verb).into());
                    f.push(r.place.clone());
                }
                f
            }
            BanEntry::Lift(s) => vec!["lift".into(), s.clone()],
            BanEntry::Suspect(s) => vec!["suspect".into(), s.clone()],
            BanEntry::Clear(s) => vec!["clear".into(), s.clone()],
        }
    }

    fn decode(f: &[String]) -> Result<Self, String> {
        let seal = f.get(1).cloned().ok_or("an entry without a seal")?;
        Ok(match (f[0].as_str(), f.len()) {
            ("ban-forever", 2) => BanEntry::BanForever(seal),
            ("lift", 2) => BanEntry::Lift(seal),
            ("suspect", 2) => BanEntry::Suspect(seal),
            ("clear", 2) => BanEntry::Clear(seal),
            ("ban", n) if n % 2 == 0 => {
                let reach = f[2..]
                    .chunks(2)
                    .map(|c| {
                        Ok(Reach {
                            verb: verb_of(&c[0])?,
                            place: c[1].clone(),
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                BanEntry::Ban(seal, reach)
            }
            _ => return Err(format!("an unknown entry of the ban list: {}", f[0])),
        })
    }
}

impl Record for Confirmation {
    fn encode(&self) -> Vec<String> {
        match self {
            Confirmation::Asked(s) => vec!["asked".into(), s.clone()],
            Confirmation::Confirmed(s) => vec!["confirmed".into(), s.clone()],
            Confirmation::Spent(n) => vec!["spent".into(), n.to_string()],
            Confirmation::Wake(agent, from, until) => vec![
                "wake".into(),
                agent.clone(),
                from.to_string(),
                until.to_string(),
            ],
        }
    }

    fn decode(f: &[String]) -> Result<Self, String> {
        match (f[0].as_str(), f.get(1), f.len()) {
            ("asked", Some(s), 2) => Ok(Confirmation::Asked(s.clone())),
            ("confirmed", Some(s), 2) => Ok(Confirmation::Confirmed(s.clone())),
            ("spent", Some(n), 2) => Ok(Confirmation::Spent(number(n)? as usize)),
            ("wake", Some(a), 4) => {
                let time = |s: &str| s.parse().map_err(|_| format!("not a time: {s}"));
                Ok(Confirmation::Wake(a.clone(), time(&f[2])?, time(&f[3])?))
            }
            _ => Err(format!("an unknown entry of the confirmations: {}", f[0])),
        }
    }
}

impl Record for Sealed {
    fn encode(&self) -> Vec<String> {
        match self {
            Sealed::History(s) => vec!["history".into(), s.clone()],
            Sealed::Datum(s) => vec!["datum".into(), s.clone()],
            Sealed::Content(pid, content) => {
                let mut f = vec!["content".into(), pid.to_string()];
                match content {
                    Content::Empty => f.push("empty".into()),
                    Content::Response(v, text) => {
                        f.push("response".into());
                        f.push(v.to_string());
                        f.push(text.clone());
                    }
                    Content::Work(effects) => {
                        f.push("work".into());
                        for e in effects {
                            f.push(verb_name(e.verb).into());
                            f.push(e.place.clone());
                            f.push(e.data.clone());
                        }
                    }
                }
                f
            }
        }
    }

    fn decode(f: &[String]) -> Result<Self, String> {
        match (f[0].as_str(), f.len()) {
            ("history", 2) => Ok(Sealed::History(f[1].clone())),
            ("datum", 2) => Ok(Sealed::Datum(f[1].clone())),
            ("content", n) if n >= 3 => {
                let pid = number(&f[1])?;
                let content = match (f[2].as_str(), n) {
                    ("empty", 3) => Content::Empty,
                    ("response", 5) => Content::Response(number(&f[3])?, f[4].clone()),
                    ("work", m) if (m - 3) % 3 == 0 => Content::Work(
                        f[3..]
                            .chunks(3)
                            .map(|c| {
                                Ok(Effect {
                                    verb: verb_of(&c[0])?,
                                    place: c[1].clone(),
                                    data: c[2].clone(),
                                })
                            })
                            .collect::<Result<Vec<_>, String>>()?,
                    ),
                    _ => return Err("a sealed content of unknown form".into()),
                };
                Ok(Sealed::Content(pid, content))
            }
            _ => Err(format!("an unknown entry of the evidence store: {}", f[0])),
        }
    }
}

/// The digest a roots record signs. `seq` is the record's line number, so a signed record
/// copied to the end of the file to replay older stores does not verify there.
fn digest_roots(roots: &Roots, marks: &str, seq: usize) -> String {
    hash_hex(
        format!(
            "roots|2|{seq}|{}|{}|{}|{}",
            roots.bans, roots.evidence, roots.confirmations, marks
        )
        .as_bytes(),
    )
}

/// The seal's digest when it also names the audit of its run (`-` for a seal no run's
/// audit precedes): an audit is then bound to the seal that took it, not to a number a
/// later run might take.
fn digest_roots_log(roots: &Roots, marks: &str, log: &str, seq: usize) -> String {
    hash_hex(
        format!(
            "roots|3|{seq}|{}|{}|{}|{}|{log}",
            roots.bans, roots.evidence, roots.confirmations, marks
        )
        .as_bytes(),
    )
}

/// One line of the record of roots, its signature checked: the roots, the marks' digest,
/// the audit it names (none on a line of the older kind), and the key that sealed it.
struct RootsLine {
    roots: Roots,
    marks: String,
    log: Option<String>,
    writes: Option<String>,
    main: String,
}

fn parse_roots_line(line: &str, seq: usize) -> Result<RootsLine, String> {
    let f = split(line)?;
    let (bans, evidence, confirmations, marks, log, main, signer, bond, signature) = match f
        .as_slice()
    {
        [i, v, k, m, a, ma, si, b, sg] => (i, v, k, m, Some(a), ma, si, b, sg),
        [i, v, k, m, ma, si, b, sg] => (i, v, k, m, None, ma, si, b, sg),
        _ => {
            return Err("the record of the stores' roots is malformed, or of an older kind".into())
        }
    };
    let roots = Roots {
        bans: bans.clone(),
        evidence: evidence.clone(),
        confirmations: confirmations.clone(),
    };
    if signer != main && !annulus_key::bond_holds(main, signer, bond) {
        return Err("the record of the stores' roots is signed by a key no key vouches for".into());
    }
    let digest = match log {
        Some(a) => digest_roots_log(&roots, marks, a, seq),
        None => digest_roots(&roots, marks, seq),
    };
    if !verify(signer, &digest, signature) {
        return Err("the record of the stores' roots is not signed".into());
    }
    // the ninth field names the run's audit and its world plan, `A/W`, `-` for none
    let (a, w) = match log {
        Some(f) => {
            let (a, w) = f
                .split_once('/')
                .ok_or("the record of the stores' roots is malformed")?;
            let some = |x: &str| (x != "-").then(|| x.to_string());
            (some(a), some(w))
        }
        None => (None, None),
    };
    Ok(RootsLine {
        roots,
        marks: marks.clone(),
        log: a,
        writes: w,
        main: main.clone(),
    })
}

fn encode_marks(marks: &BTreeSet<Place>) -> String {
    marks.iter().map(|p| format!("{}\n", escape(p))).collect()
}

fn decode_marks(text: &str) -> Result<BTreeSet<Place>, String> {
    text.lines()
        .map(|l| unescape(l).map_err(|e| format!("{MARKS}: {e}")))
        .collect()
}

/// Test builds only: stops the program right after step `n` of a seal, as a power cut
/// would, when `ANNULUS_TEST_CRASH` is `n` (crash tests).
#[cfg(feature = "testing")]
pub(crate) fn crash_after(n: u32) {
    if std::env::var("ANNULUS_TEST_CRASH")
        .ok()
        .and_then(|v| v.parse().ok())
        == Some(n)
    {
        std::process::exit(99);
    }
}

#[cfg(not(feature = "testing"))]
pub(crate) fn crash_after(_: u32) {}

impl Store {
    pub fn new(dir: &Path) -> Store {
        Store {
            dir: dir.to_path_buf(),
            anchors: anchors_default(),
        }
    }

    pub fn anchored(dir: &Path, anchors: &Path) -> Store {
        Store {
            dir: dir.to_path_buf(),
            anchors: Some(anchors.to_path_buf()),
        }
    }

    fn anchor_path(&self) -> Result<PathBuf, String> {
        let base = self
            .anchors
            .as_ref()
            .ok_or("no place outside the store to keep its anchor: set ANNULUS_ANCHORS")?;
        if !base.is_absolute() {
            return Err("the anchors' folder must be an absolute path".into());
        }
        let real = real_path(&self.dir)?;
        let name = real.to_string_lossy().to_lowercase();
        let base_real = real_path(base)?;
        if folded(&base_real).starts_with(&folded(&real)) {
            return Err("the anchors' folder lies inside the store it guards".into());
        }
        Ok(base.join(hash_hex(name.as_bytes())))
    }

    /// A real key keeps the store's anchor on its own stick; otherwise the anchors'
    /// folder outside the store is used.
    fn anchor_path_for(&self, b: &Key) -> Result<PathBuf, String> {
        match b.anchors() {
            Some(base) => {
                let real = real_path(&self.dir)?;
                let name = real.to_string_lossy().to_lowercase();
                Ok(base.join(hash_hex(name.as_bytes())))
            }
            None => self.anchor_path(),
        }
    }

    fn anchor(&self) -> Result<Option<String>, String> {
        self.anchor_at(&self.anchor_path()?)
    }

    fn anchor_at(&self, path: &Path) -> Result<Option<String>, String> {
        match read_bounded(path, MAX_STORE) {
            Ok(t) => Ok(Some(t.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read the store's anchor: {e}")),
        }
    }

    /// Whether the anchor's line is in the record of roots: an anchor is `n<TAB>hash`,
    /// the number and hash of the last line this key sealed (an older anchor holds only
    /// the hash of the last line).
    fn anchor_holds(&self, anchor: &str) -> Result<bool, String> {
        let path = self.path(ROOTS);
        let text = read_bounded(&path, MAX_STORE)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let lines: Vec<&str> = text.lines().collect();
        let mut f = anchor.split('\t');
        Ok(match (f.next(), f.next()) {
            (Some(n), Some(h)) => n
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| lines.get(i))
                .is_some_and(|l| hash_hex(l.as_bytes()) == h),
            _ => lines
                .last()
                .is_some_and(|l| hash_hex(l.as_bytes()) == anchor),
        })
    }

    fn roots_count(&self) -> Result<usize, String> {
        let path = self.path(ROOTS);
        let text = read_bounded(&path, MAX_STORE)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Ok(text.lines().count())
    }

    /// Writes the anchor: the number and hash of the last roots record, and for a real key
    /// also the length and head of the lineage it has seen, so neither can later be shown
    /// to it rolled back.
    fn write_anchor(&self, b: &Key) -> Result<(), String> {
        let anchor = self.anchor_path_for(b)?;
        if let Some(parent) = anchor.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("cannot keep the anchor: {e}"))?;
        }
        let line = self.last_roots_line()?;
        let n = self.roots_count()?;
        let mut text = format!("{n}\t{}", hash_hex(line.as_bytes()));
        if let Some(st) = &b.lineage {
            let len = st.length();
            text.push_str(&format!("\t{len}\t{}", st.head_at(len).unwrap_or("")));
        }
        replace_file(&anchor, text.as_bytes())
    }

    /// Whether the lineage now known still contains the one the anchor recorded.
    fn anchor_lineage_holds(anchor: &str, st: &annulus_key::Lineage) -> bool {
        let f: Vec<&str> = anchor.split('\t').collect();
        match f.as_slice() {
            [_, _, len, head] => len
                .parse::<usize>()
                .ok()
                .and_then(|n| st.head_at(n))
                .is_some_and(|h| h == *head),
            // a real key's anchor always carries the lineage it saw: a shorter one is
            // malformed or cut down, and never switches the check off
            _ => false,
        }
    }

    fn file_len(&self, name: &str) -> Result<u64, String> {
        match fs::metadata(self.path(name)) {
            Ok(m) => Ok(m.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(format!("cannot read {name}: {e}")),
        }
    }

    /// Undoes a seal that was interrupted: each store is cut back to its length before the
    /// seal, and the quarantine record restored. A journal can only cut back, so a planted
    /// one can at most roll the store back, which the key's anchor then refuses.
    fn recover(&self) -> Result<(), String> {
        self.recover_seal()?;
        self.recover_world()
    }

    /// Carries a sealed run's world writes through, or drops the plan of a run that never
    /// sealed. The plan is acted on only if the seal of its number names it, so a planted
    /// journal writes nothing; a place someone else changed since is not overwritten, and
    /// the store is refused until the owner looks it over.
    fn recover_world(&self) -> Result<(), String> {
        let path = self.path(WORLD_JOURNAL);
        let text = match read_bounded(&path, MAX_STORE) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("cannot read {WORLD_JOURNAL}: {e}")),
        };
        let plan = WorldPlan::decode(&text)?;
        let count = if self.path(ROOTS).exists() {
            self.roots_count()?
        } else {
            0
        };
        if plan.seq == 0 || plan.seq > count {
            // the run never sealed, so it wrote nothing to the world
            return fs::remove_file(&path)
                .map_err(|e| format!("cannot clear {WORLD_JOURNAL}: {e}"));
        }
        let rtext = read_bounded(&self.path(ROOTS), MAX_STORE)
            .map_err(|e| format!("cannot read {ROOTS}: {e}"))?;
        let line = rtext
            .lines()
            .nth(plan.seq - 1)
            .ok_or("the record of roots is short")?;
        let sealed = parse_roots_line(line, plan.seq)?;
        if sealed.writes.as_deref() != Some(hash_hex(text.as_bytes()).as_str()) {
            return Err(format!(
                "{WORLD_JOURNAL} is not the plan seal {} names: it is refused, and nothing in the world is written (look it over, then remove it)",
                plan.seq
            ));
        }
        self.apply_world(&plan).map(|_| ())
    }

    /// Writes a sealed run's world, place by place; a place already as planned is passed
    /// over, so it can be carried through again after a crash. The journal goes at the end.
    pub fn apply_world(&self, plan: &WorldPlan) -> Result<Vec<String>, String> {
        let changed = apply_plan(plan)?;
        match fs::remove_file(self.path(WORLD_JOURNAL)) {
            Ok(()) => {}
            Err(x) if x.kind() == std::io::ErrorKind::NotFound => {}
            Err(x) => return Err(format!("cannot clear {WORLD_JOURNAL}: {x}")),
        }
        Ok(changed)
    }

    /// Keeps the plan in the store before the seal; returns its digest for the seal to name.
    /// A plan that changes nothing is not kept, and the seal names none.
    pub fn keep_world_plan(&self, plan: &WorldPlan) -> Result<Option<String>, String> {
        if plan.entries.is_empty() {
            return Ok(None);
        }
        let text = plan.encode();
        replace_file(&self.path(WORLD_JOURNAL), text.as_bytes())?;
        Ok(Some(hash_hex(text.as_bytes())))
    }

    /// Drops a kept plan whose run did not seal.
    pub fn drop_world_plan(&self) {
        let _ = fs::remove_file(self.path(WORLD_JOURNAL));
    }

    fn recover_seal(&self) -> Result<(), String> {
        let path = self.path(JOURNAL);
        let text = match read_bounded(&path, MAX_STORE) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("cannot read {JOURNAL}: {e}")),
        };
        let mut lines = text.lines();
        let lens: Vec<u64> = lines
            .next()
            .ok_or("the journal of an interrupted seal is empty")?
            .split('\t')
            .map(|n| {
                n.parse()
                    .map_err(|_| "the journal of an interrupted seal is malformed")
            })
            .collect::<Result<_, _>>()?;
        let [li, lv, lk, lr] = lens.as_slice() else {
            return Err("the journal of an interrupted seal is malformed".into());
        };
        let marks = lines
            .next()
            .ok_or("the journal of an interrupted seal is malformed")?;
        for (name, len) in [(BANS, li), (EVIDENCE, lv), (CONFIRMATIONS, lk), (ROOTS, lr)] {
            let now = self.file_len(name)?;
            if now < *len {
                return Err(format!(
                    "{name} is shorter than before the interrupted seal: the store has been changed"
                ));
            }
            if now > *len {
                let f = fs::OpenOptions::new()
                    .write(true)
                    .open(self.path(name))
                    .map_err(|e| format!("cannot repair {name}: {e}"))?;
                f.set_len(*len)
                    .and_then(|_| f.sync_all())
                    .map_err(|e| format!("cannot repair {name}: {e}"))?;
            }
        }
        if marks == "-" {
            let _ = fs::remove_file(self.path(MARKS));
        } else {
            replace_file(&self.path(MARKS), unescape(marks)?.as_bytes())?;
        }
        fs::remove_file(&path).map_err(|e| format!("cannot clear {JOURNAL}: {e}"))
    }

    fn kept_lineage(&self) -> Result<Option<annulus_key::Lineage>, String> {
        match read_bounded(&self.path(LINEAGE), MAX_STORE) {
            Ok(t) => annulus_key::Lineage::decode(&t)
                .map(Some)
                .map_err(|e| format!("the store's copy of the lineage is refused: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {LINEAGE}: {e}")),
        }
    }

    /// Whom this store trusts to have sealed it, given the key in hand. A real key's
    /// lineage is joined with the store's copy, and the later one is written back to both.
    fn trust(&self, b: &mut Key) -> Result<Trust, String> {
        let kept = self.kept_lineage()?;
        if b.is_real() {
            let mine = b.lineage.clone().ok_or("the key has no lineage")?;
            let joined = match &kept {
                Some(h) => annulus_key::Lineage::reconcile(&mine, h).map_err(|e| {
                    if h.origin() != mine.origin() {
                        "this store belongs to another owner's confirmations".to_string()
                    } else {
                        e
                    }
                })?,
                None => {
                    if self.installed() {
                        return Err("this store was set up without a real key (with the test key, or before the key was made): a real key keeps only a store of its own, so make a new store".into());
                    }
                    mine.clone()
                }
            };
            if kept.as_ref() != Some(&joined) {
                fs::create_dir_all(&self.dir)
                    .map_err(|e| format!("cannot make the store folder: {e}"))?;
                replace_file(&self.path(LINEAGE), joined.encode().as_bytes())?;
            }
            if joined != mine {
                if let Some(v) = b.stick.as_mut() {
                    v.write_lineage(&joined)?;
                }
            }
            b.lineage = Some(joined.clone());
            if !joined.is_live(&b.fingerprint) {
                return Err("this key has been revoked: it opens nothing".into());
            }
            Ok(Trust::Lineage(joined))
        } else if let Some(h) = kept {
            if b.present {
                return Err("this store is kept by a real key: the test key is refused".into());
            }
            Ok(Trust::Lineage(h))
        } else if b.present {
            Ok(Trust::OwnerKey(b.fingerprint.clone()))
        } else {
            Ok(Trust::Any)
        }
    }

    /// The owner's approval of the Constitution, if the store has one.
    pub fn approval(&self) -> Result<Option<Approval>, String> {
        match read_bounded(&self.path(APPROVAL), MAX_STORE) {
            Ok(t) => {
                let (owner, signature) = t
                    .trim()
                    .split_once('\t')
                    .ok_or("the approval of the Constitution is malformed")?;
                Ok(Some(Approval {
                    owner: owner.to_string(),
                    signature: signature.to_string(),
                }))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {APPROVAL}: {e}")),
        }
    }

    /// Approves the Constitution: the main key signs its digest (outside any run).
    pub fn approve(&self, b: &Key, digest: &str) -> Result<(), String> {
        let signature = b.sign_main(digest)?;
        fs::create_dir_all(&self.dir).map_err(|e| format!("cannot make the store folder: {e}"))?;
        replace_file(
            &self.path(APPROVAL),
            format!("{}\t{signature}\n", b.fingerprint).as_bytes(),
        )
    }

    fn last_roots_line(&self) -> Result<String, String> {
        let path = self.path(ROOTS);
        let text = read_bounded(&path, MAX_STORE)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        text.lines()
            .last()
            .map(str::to_string)
            .ok_or_else(|| "the record of the stores' roots is empty".into())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn read_chain<T: Record>(&self, name: &str) -> Result<Chain<T>, String> {
        let mut chain = Chain::new();
        let path = self.path(name);
        let text = read_bounded(&path, MAX_STORE)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        for (n, line) in text.lines().enumerate() {
            let (hash, rest) = line
                .split_once('\t')
                .ok_or_else(|| format!("{name}, line {}: no hash", n + 1))?;
            let fields = split(rest).map_err(|e| format!("{name}, line {}: {e}", n + 1))?;
            let entry = T::decode(&fields).map_err(|e| format!("{name}, line {}: {e}", n + 1))?;
            chain.push(entry);
            if chain.root() != hash {
                return Err(format!(
                    "{name} has been tampered with: line {} does not match its chain",
                    n + 1
                ));
            }
        }
        Ok(chain)
    }

    fn last_roots(&self, trust: &Trust, adopting: bool) -> Result<(Roots, String), String> {
        let path = self.path(ROOTS);
        let text = read_bounded(&path, MAX_STORE)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let line = text
            .lines()
            .last()
            .ok_or("the record of the stores' roots is empty")?;
        let RootsLine {
            roots, marks, main, ..
        } = parse_roots_line(line, text.lines().count())?;
        let main = &main;
        match trust {
            Trust::Any => {}
            Trust::OwnerKey(w) => {
                if main != w {
                    return Err("the stores were sealed by another key".into());
                }
            }
            Trust::Lineage(s) => {
                if !s.is_live(main) && !(adopting && s.is_revoked(main)) {
                    return Err(if s.is_revoked(main) {
                        "the stores were last sealed by a revoked key: look them over, then adopt them with a remaining key (`annulus adopt`)".into()
                    } else {
                        "the stores were sealed by a key that is not of this store's lineage".into()
                    });
                }
            }
        }
        Ok((roots, marks))
    }

    pub fn installed(&self) -> bool {
        [BANS, EVIDENCE, CONFIRMATIONS, ROOTS, MARKS]
            .iter()
            .any(|n| self.path(n).exists())
    }

    pub fn lock(&self) -> Result<fs::File, String> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("cannot make the store folder: {e}"))?;
        let path = self.path(LOCK);
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        file.try_lock()
            .map_err(|_| "another run holds this store; wait for it to end".to_string())?;
        Ok(file)
    }

    /// Adopts a store the owner has looked over: its stores are checked, then anchored
    /// to this key. A real key re-seals them with its main key, which also takes back
    /// a store last sealed by a key since revoked.
    /// The time of the last run is set to `now`, which settles a clock in doubt.
    pub fn adopt(&self, key: &mut Key, now: i64) -> Result<(), String> {
        self.recover()?;
        if !self.installed() {
            return Err("there are no stores here to adopt".into());
        }
        let trust = self.trust(key)?;
        if !key.is_real() {
            if let Some(a) = self.anchor()? {
                if !self.anchor_holds(&a)? {
                    return Err("the stores are not the last ones sealed: they have been rolled back or replaced".into());
                }
            }
        }
        let opened = self.verified(&trust, key.is_real())?;
        self.seal(
            &opened.stores,
            opened.counts,
            &set_time(&opened.marks, now),
            key,
        )
    }

    pub fn open(&self, key: &mut Key) -> Result<Opened, String> {
        self.recover()?;
        let trust = self.trust(key)?;
        key.approval = self.approval()?;
        if key.is_real() {
            let anchor = self.anchor_at(&self.anchor_path_for(key)?)?;
            if !self.installed() {
                if anchor.is_some() {
                    return Err("this store was sealed before, and its stores are gone: refusing to start afresh".into());
                }
                return Ok(Opened {
                    stores: Stores::install(key),
                    roots: None,
                    counts: [0, 0, 0],
                    marks: BTreeSet::new(),
                });
            }
            // a store this key has never seen, or whose anchor is gone, is not taken on
            // trust: the owner looks it over and adopts it
            let a = anchor.ok_or(
                "this key has no anchor for this store (it has not seen it before, or its anchor was removed): look the store over, then adopt it with `annulus adopt`",
            )?;
            if !self.anchor_holds(&a)? {
                return Err("the stores are not the ones this key last saw: they have been rolled back or replaced".into());
            }
            let st = key
                .lineage
                .as_ref()
                .ok_or("a real key without its lineage cannot open a store")?;
            if a.split('\t').count() != 4 {
                return Err("this key's anchor for the store does not record the lineage it saw (cut down or malformed): look the store over, then adopt it with `annulus adopt`".into());
            }
            if !Self::anchor_lineage_holds(&a, st) {
                return Err(
                    "the keys' lineage is older than this key last saw: it has been rolled back"
                        .into(),
                );
            }
            let opened = self.verified(&trust, false)?;
            // the key remembers the latest stores it has seen, whoever sealed them
            self.write_anchor(key)?;
            return Ok(opened);
        }
        if matches!(trust, Trust::Lineage(_)) {
            // a real key's store, opened without the key: its anchors are on the key,
            // and nothing will be sealed
            if !self.installed() {
                return Err("a real key's store is opened only with the key".into());
            }
            return self.verified(&trust, false);
        }
        let anchor = self.anchor()?;
        if self.installed() && anchor.is_none() {
            return Err(
                "this store has no anchor: if it is yours and untouched, adopt it once with `annulus adopt`"
                    .into(),
            );
        }
        if !self.installed() && anchor.is_some() {
            return Err(
                "this store was sealed before, and its stores are gone: refusing to start afresh"
                    .into(),
            );
        }
        if let Some(a) = &anchor {
            if !self.anchor_holds(a)? {
                return Err(
                    "the stores are not the last ones sealed: they have been rolled back or replaced"
                        .into(),
                );
            }
        }
        if !self.installed() {
            let stores = Stores::install(key);
            return Ok(Opened {
                stores,
                roots: None,
                counts: [0, 0, 0],
                marks: BTreeSet::new(),
            });
        }
        self.verified(&trust, false)
    }

    fn verified(&self, trust: &Trust, adopting: bool) -> Result<Opened, String> {
        let bans: Chain<BanEntry> = self.read_chain(BANS)?;
        let evidence: Chain<Sealed> = self.read_chain(EVIDENCE)?;
        let confirmations: Chain<Confirmation> = self.read_chain(CONFIRMATIONS)?;
        let (roots, marks_digest) = self.last_roots(trust, adopting)?;
        let marks_text = match read_bounded(&self.path(MARKS), MAX_STORE) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read {MARKS}: {e}")),
        };
        if hash_hex(marks_text.as_bytes()) != marks_digest {
            return Err("the record of quarantined places has been tampered with".into());
        }
        let marks = decode_marks(&marks_text)?;
        if bans.root() != roots.bans
            || evidence.root() != roots.evidence
            || confirmations.root() != roots.confirmations
        {
            return Err("the stores do not match the last signed record of their roots".into());
        }
        let counts = [bans.len(), evidence.len(), confirmations.len()];
        Ok(Opened {
            stores: Stores {
                bans,
                evidence,
                confirmations,
            },
            roots: Some(roots),
            counts,
            marks,
        })
    }

    fn append_chain<T: Record>(
        &self,
        name: &str,
        chain: &Chain<T>,
        from: usize,
    ) -> Result<(), String> {
        let mut prefix: Chain<T> = Chain::new();
        let mut lines = String::new();
        for (n, entry) in chain.entries().iter().enumerate() {
            let encoded = join(&entry.encode());
            let decoded = T::decode(&split(&encoded)?)?;
            prefix.push(decoded);
            if n >= from {
                lines.push_str(&format!("{}\t{}\n", prefix.root(), encoded));
            }
        }
        if prefix.root() != chain.root() {
            return Err(format!("{name}: an entry cannot be written faithfully"));
        }
        let path = self.path(name);
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        file.write_all(lines.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    pub fn seal(
        &self,
        stores: &Stores,
        counts: [usize; 3],
        marks: &BTreeSet<Place>,
        key: &Key,
    ) -> Result<(), String> {
        self.seal_with_log(stores, counts, marks, key, None, None)
    }

    /// Seals, naming the audit of the run (its digest, as `write_audit` returns it), so the
    /// audit is bound to this very seal.
    pub fn seal_with_log(
        &self,
        stores: &Stores,
        counts: [usize; 3],
        marks: &BTreeSet<Place>,
        key: &Key,
        log: Option<&str>,
        writes: Option<&str>,
    ) -> Result<(), String> {
        if !key.present {
            return Err("without the key the stores cannot be sealed".into());
        }
        fs::create_dir_all(&self.dir).map_err(|e| format!("cannot make the store folder: {e}"))?;
        let old_marks = match read_bounded(&self.path(MARKS), MAX_STORE) {
            Ok(t) => escape(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "-".to_string(),
            Err(e) => return Err(format!("cannot read {MARKS}: {e}")),
        };
        let journal = format!(
            "{}\t{}\t{}\t{}\n{old_marks}\n",
            self.file_len(BANS)?,
            self.file_len(EVIDENCE)?,
            self.file_len(CONFIRMATIONS)?,
            self.file_len(ROOTS)?
        );
        replace_file(&self.path(JOURNAL), journal.as_bytes())?;
        crash_after(1);
        self.append_chain(BANS, &stores.bans, counts[0])?;
        crash_after(2);
        self.append_chain(EVIDENCE, &stores.evidence, counts[1])?;
        crash_after(3);
        self.append_chain(CONFIRMATIONS, &stores.confirmations, counts[2])?;
        crash_after(4);
        let marks_text = encode_marks(marks);
        let marks_digest = hash_hex(marks_text.as_bytes());
        replace_file(&self.path(MARKS), marks_text.as_bytes())?;
        crash_after(5);
        let roots = stores.roots();
        let seq = match self.roots_count() {
            Ok(n) => n + 1,
            Err(_) if !self.path(ROOTS).exists() => 1,
            Err(e) => return Err(e),
        };
        let log = format!("{}/{}", log.unwrap_or("-"), writes.unwrap_or("-"));
        let (signer, signature) =
            key.sign_run(&digest_roots_log(&roots, &marks_digest, &log, seq))?;
        let bond = if signer == key.fingerprint {
            "-".to_string()
        } else {
            key.bond().to_string()
        };
        let line = join(&[
            roots.bans,
            roots.evidence,
            roots.confirmations,
            marks_digest,
            log,
            key.fingerprint.clone(),
            signer,
            bond,
            signature,
        ]);
        let path = self.path(ROOTS);
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        file.write_all(format!("{line}\n").as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        crash_after(6);
        // the seal is whole: the journal goes
        fs::remove_file(self.path(JOURNAL)).map_err(|e| format!("cannot clear {JOURNAL}: {e}"))?;
        crash_after(7);
        if let Some(s) = &key.lineage {
            replace_file(&self.path(LINEAGE), s.encode().as_bytes())?;
        }
        crash_after(8);
        self.write_anchor(key)?;
        crash_after(9);
        Ok(())
    }

    /// The number the next seal of this store will carry.
    pub fn next_seal(&self) -> Result<usize, String> {
        match self.roots_count() {
            Ok(n) => Ok(n + 1),
            Err(_) if !self.path(ROOTS).exists() => Ok(1),
            Err(e) => Err(e),
        }
    }

    /// Reads an audit back (`annulus log`): every entry must match its chain, the last
    /// line must be the signature of a key this store trusts, and the seal it was bound to
    /// must exist. Open the store with the same key first, so its lineage is known.
    pub fn read_audit(&self, path: &Path, key: &Key) -> Result<Log, String> {
        let text = read_bounded(path, MAX_STORE)
            .map_err(|e| format!("cannot read the audit {}: {e}", path.display()))?;
        let body_end = text
            .trim_end_matches('\n')
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let (body, last) = text.split_at(body_end);
        let last = last
            .strip_suffix('\n')
            .ok_or("the audit is cut off: its last line is unfinished")?;
        let fields = last
            .strip_prefix(SIGNED)
            .and_then(|r| r.strip_prefix('\t'))
            .ok_or("the audit is not signed")?;
        let f = split(fields)?;
        let [version, seq, main, signer, bond, signature] = f.as_slice() else {
            return Err("the audit's signature is malformed".into());
        };
        if version != "1" {
            return Err("the audit's signature is of an unknown kind".into());
        }
        let seq = number(seq)? as usize;
        if signer != main && !annulus_key::bond_holds(main, signer, bond) {
            return Err("the audit is signed by a key no key vouches for".into());
        }
        if !verify(signer, &digest_log(seq, main, body), signature) {
            return Err("the audit has been tampered with: its signature does not hold".into());
        }
        match &key.lineage {
            Some(s) if !s.is_live(main) => {
                return Err(if s.is_revoked(main) {
                    "the audit was signed by a revoked key".into()
                } else {
                    "the audit was signed by a key that is not of this store's lineage".into()
                })
            }
            Some(_) => {}
            None if key.test && *main == key.fingerprint => {}
            None => return Err("the audit was signed by another key".into()),
        }
        if seq == 0 || seq > self.roots_count()? {
            return Err(format!(
                "the audit is bound to seal {seq}, which this store has not made"
            ));
        }
        // the seal must name this very audit: a run that wrote its audit and failed to seal
        // leaves an audit that the next run's seal of the same number does not name
        let rpath = self.path(ROOTS);
        let rtext = read_bounded(&rpath, MAX_STORE)
            .map_err(|e| format!("cannot read {}: {e}", rpath.display()))?;
        let line = rtext.lines().nth(seq - 1).ok_or_else(|| {
            format!("the audit is bound to seal {seq}, which this store has not made")
        })?;
        let sealed = parse_roots_line(line, seq)?;
        match sealed.log {
            Some(a) if a == hash_hex(text.as_bytes()) => {}
            Some(_) => {
                return Err(format!(
                    "seal {seq} names another audit: this one belongs to a run that was never sealed, or has been altered"
                ))
            }
            None => {
                return Err(format!(
                    "seal {seq} names no audit (it was made before seals named their audits, or by a run with none): this audit cannot be bound to it"
                ))
            }
        }
        let mut entries = 0usize;
        let mut root = hash_hex(GENESIS.as_bytes());
        for (n, line) in body.lines().enumerate() {
            if line.starts_with('#') {
                if entries > 0 {
                    return Err(format!(
                        "the audit, line {}: a note among the entries",
                        n + 1
                    ));
                }
                continue;
            }
            let (hash, entry) = line
                .split_once('\t')
                .ok_or_else(|| format!("the audit, line {}: malformed", n + 1))?;
            let entry = unescape(entry).map_err(|e| format!("the audit, line {}: {e}", n + 1))?;
            root = hash_hex(format!("{root}|{entry}").as_bytes());
            entries += 1;
            if root != hash {
                return Err(format!(
                    "the audit has been tampered with: line {} does not match its chain",
                    n + 1
                ));
            }
        }
        Ok(Log {
            seq,
            main: main.clone(),
            entries,
            root,
        })
    }

    /// Notes what the owner is asked to confirm: the request it came from and every change,
    /// in full, so nothing has to be confirmed unread.
    pub fn note_pending(&self, audit: &[Label], asks: &BTreeMap<Pid, Ask>) -> Result<(), String> {
        let mut lines = String::new();
        for label in audit {
            if let Label::Commit(pid, effects, CommitResult::AwaitsKey) = label {
                let ask = asks.get(pid).cloned().unwrap_or_default();
                let mut fields = vec![
                    fingerprint_effects(effects),
                    ask.agent,
                    ask.job,
                    ask.question,
                    ask.places.join("\n"),
                ];
                for e in effects {
                    fields.push(verb_name(e.verb).to_string());
                    fields.push(e.place.clone());
                    fields.push(e.data.clone());
                }
                lines.push_str(&format!("{}\n", join(&fields)));
            }
        }
        if lines.is_empty() {
            return Ok(());
        }
        let path = self.path(PENDING);
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(lines.as_bytes()).and_then(|_| f.sync_all()))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    fn noted(&self) -> Vec<Pending> {
        read_bounded(&self.path(PENDING), MAX_STORE)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| described(l).ok())
            .collect()
    }

    /// The work behind a fingerprint, if its note is faithful to it.
    pub fn work_of(&self, fingerprint: &str) -> Option<Pending> {
        self.noted()
            .into_iter()
            .rev()
            .find(|p| p.fingerprint == fingerprint)
    }

    /// What still waits for the owner's second key: each fingerprint, with its work if the
    /// note of it can be trusted.
    pub fn pending(&self, stores: &Stores) -> Vec<(String, Option<Pending>)> {
        let mut last: BTreeMap<&String, (usize, bool)> = BTreeMap::new();
        for (n, e) in stores.confirmations.entries().iter().enumerate() {
            match e {
                Confirmation::Asked(f) => {
                    last.insert(f, (n, true));
                }
                Confirmation::Confirmed(f) => {
                    last.insert(f, (n, false));
                }
                Confirmation::Spent(_) | Confirmation::Wake(..) => {}
            }
        }
        let mut open: Vec<(usize, &String)> = last
            .into_iter()
            .filter(|(_, (_, open))| *open)
            .map(|(f, (n, _))| (n, f))
            .collect();
        open.sort();
        open.into_iter()
            .map(|(_, f)| (f.clone(), self.work_of(f)))
            .collect()
    }

    /// Work the owner has confirmed and no run has used yet: it is carried out as it was
    /// confirmed, and the agent is not asked to write it again.
    pub fn confirmed(&self, stores: &Stores) -> Vec<Pending> {
        let entries = stores.confirmations.entries();
        entries
            .iter()
            .enumerate()
            .filter_map(|(n, e)| match e {
                Confirmation::Confirmed(f) if !entries.contains(&Confirmation::Spent(n)) => {
                    self.work_of(f)
                }
                _ => None,
            })
            .collect()
    }
}

/// The request a piece of work answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    pub agent: AgentId,
    pub job: String,
    pub question: String,
    pub places: Vec<Place>,
}

/// Work that waits for the owner's second key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub fingerprint: String,
    pub ask: Ask,
    pub effects: Vec<Effect>,
}

impl Pending {
    pub fn summary(&self) -> String {
        self.effects
            .iter()
            .map(|e| format!("{} {}", verb_name(e.verb), e.place))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn described(line: &str) -> Result<Pending, String> {
    let fields = split(line)?;
    let [fingerprint, agent, job, question, places, rest @ ..] = fields.as_slice() else {
        return Err("a malformed note".into());
    };
    if rest.is_empty() || rest.len() % 3 != 0 {
        return Err("a malformed note".into());
    }
    let effects = rest
        .chunks(3)
        .map(|c| {
            Ok(Effect {
                verb: verb_of(&c[0])?,
                place: c[1].clone(),
                data: c[2].clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if fingerprint_effects(&effects) != *fingerprint {
        return Err("a note does not match its fingerprint".into());
    }
    Ok(Pending {
        fingerprint: fingerprint.clone(),
        ask: Ask {
            agent: agent.clone(),
            job: job.clone(),
            question: question.clone(),
            places: places
                .split('\n')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect(),
        },
        effects,
    })
}

pub fn audit_path(program: &Path, chosen: Option<&Path>) -> PathBuf {
    if let Some(p) = chosen {
        return p.to_path_buf();
    }
    let stem = program
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "annulus".into());
    let dir = program.parent().unwrap_or(Path::new("."));
    let first = dir.join(format!("{stem}.log"));
    if !first.exists() {
        return first;
    }
    (2u64..)
        .map(|n| dir.join(format!("{stem}.{n}.log")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// The first field of an audit's signature line.
pub const SIGNED: &str = "#signed";

/// The digest an audit's signature covers: its number among the store's seals, the key,
/// and the hash of every line above the signature, comments included.
fn digest_log(seq: usize, main: &str, body: &str) -> String {
    hash_hex(format!("log|1|{seq}|{main}|{}", hash_hex(body.as_bytes())).as_bytes())
}

/// Writes the audit of a run, never over an existing file. With the key present it is
/// signed with the run key, bound to `seq`, the number of the seal that follows the run
/// (`Store::next_seal`); without it the audit says it is unsigned.
pub fn write_audit(
    path: &Path,
    audit: &Chain<Label>,
    key: &Key,
    notes: &[String],
    seq: usize,
) -> Result<String, String> {
    let mut text = String::new();
    if key.test {
        text.push_str("# made with the test key (test key): not valid for a real installation\n");
    }
    for note in notes {
        text.push_str(&format!("# {}\n", escape(note)));
    }
    let mut replay: Chain<&Label> = Chain::new();
    for label in audit.entries() {
        replay.push(label);
        text.push_str(&format!(
            "{}\t{}\n",
            replay.root(),
            escape(&format!("{label:?}"))
        ));
    }
    if key.present {
        let (signer, signature) = key.sign_run(&digest_log(seq, &key.fingerprint, &text))?;
        let bond = if signer == key.fingerprint {
            "-".to_string()
        } else {
            key.bond().to_string()
        };
        let fields = join(&[
            "1".into(),
            seq.to_string(),
            key.fingerprint.clone(),
            signer,
            bond,
            signature,
        ]);
        text.push_str(&format!("{SIGNED}\t{fields}\n"));
    } else {
        text.push_str("# not signed: the run had no key\n");
    }
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("cannot create the audit {}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("cannot write the audit {}: {e}", path.display()))?;
    Ok(hash_hex(text.as_bytes()))
}

/// An audit read back and found whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Log {
    /// The number of the store's seal the run was bound to.
    pub seq: usize,
    /// The key that signed it.
    pub main: String,
    /// The number of audit entries, each checked against its chain.
    pub entries: usize,
    /// The root of the audit's chain.
    pub root: String,
}

/// One spelling for every name a case-blind file system (Windows, macOS) takes for the
/// same file.
pub fn fold_place(place: &str) -> String {
    place.to_lowercase()
}

/// Whether the record says an agent wrote this place, under any capitalisation: a
/// quarantined file must not come back clean under a look-alike name.
pub fn marked(marks: &BTreeSet<Place>, place: &str) -> bool {
    let folded = fold_place(place);
    marks.iter().any(|m| fold_place(m) == folded)
}

/// The place a file is, seen from the working folder, if it lies in it.
pub fn place_of(root: &Path, file: &Path) -> Option<String> {
    let root = fs::canonicalize(root).ok()?;
    let file = fs::canonicalize(file).ok()?;
    let inside = file.strip_prefix(&root).ok()?;
    Some(
        inside
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

pub fn lawful_place(place: &str) -> bool {
    let path = Path::new(place);
    !place.is_empty()
        && !place.contains(':')
        && !place.contains('\\')
        && !place.ends_with(STAGED)
        && path.components().all(|c| matches!(c, Component::Normal(_)))
        && place.split('/').all(plain_name)
}

fn plain_name(name: &str) -> bool {
    const DEVICES: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    !name.is_empty()
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && !name.starts_with(' ')
        && !name
            .chars()
            .any(|c| c.is_control() || "~*?\"<>|".contains(c))
        && !DEVICES.contains(&stem.as_str())
}

fn folded(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

fn through_link(root: &Path, place: &str) -> bool {
    let mut path = root.to_path_buf();
    Path::new(place).components().any(|c| {
        path.push(c);
        fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
    })
}

fn guard(root: &Path, place: &str) -> Result<PathBuf, String> {
    if !lawful_place(place) {
        return Err(format!(
            "the place {place:?} leaves the working folder or is not a plain relative path"
        ));
    }
    if through_link(root, place) {
        return Err(format!(
            "the place {place:?} passes through a link and is refused"
        ));
    }
    Ok(root.join(place))
}

pub fn guard_places(root: &Path, store: &Path, places: &BTreeSet<String>) -> Result<(), String> {
    let root = fs::canonicalize(root)
        .map_err(|e| format!("cannot find the working folder {}: {e}", root.display()))?;
    let store = fs::canonicalize(store)
        .map_err(|e| format!("cannot find the store {}: {e}", store.display()))?;
    let mut spellings = BTreeSet::new();
    for place in places {
        if !spellings.insert(fold_place(place)) {
            return Err(format!(
                "the place {place:?} is named twice, in two capitalisations"
            ));
        }
    }
    for place in places {
        let path = guard(&root, place)?;
        if path.starts_with(&store) || folded(&path).starts_with(&folded(&store)) {
            return Err(format!("the place {place:?} lies in the store folder"));
        }
    }
    Ok(())
}

fn read_place(path: &Path, place: &str) -> Result<Option<String>, String> {
    if path.is_dir() {
        return Err(format!("the place {place:?} is a directory"));
    }
    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_PLACE) {
        return Err(format!(
            "the place {place:?} is larger than {MAX_PLACE} bytes"
        ));
    }
    match fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("the place {place:?} is not UTF-8 text")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read the place {place:?}: {e}")),
    }
}

fn real_path(path: &Path) -> Result<PathBuf, String> {
    let absolute =
        std::path::absolute(path).map_err(|e| format!("cannot name {}: {e}", path.display()))?;
    let mut rest = Vec::new();
    let mut cur = absolute.as_path();
    loop {
        if let Ok(real) = fs::canonicalize(cur) {
            return Ok(rest.iter().rev().fold(real, |acc: PathBuf, n| acc.join(n)));
        }
        let name = cur
            .file_name()
            .ok_or_else(|| format!("cannot find any part of {}", path.display()))?;
        rest.push(name.to_os_string());
        cur = cur
            .parent()
            .ok_or_else(|| format!("cannot find any part of {}", path.display()))?;
    }
}

pub fn anchors_default() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ANNULUS_ANCHORS") {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(d).join("Annulus").join("anchors"));
    }
    std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".annulus").join("anchors"))
}

fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(STAGED);
    let staged = PathBuf::from(staged);
    if fs::symlink_metadata(&staged).is_ok() {
        fs::remove_file(&staged).map_err(|e| {
            format!(
                "cannot clear a stale staging file for {}: {e}",
                path.display()
            )
        })?;
    }
    let written = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&staged)
        .and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()));
    if let Err(e) = written {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = fs::remove_file(&staged);
        }
        return Err(format!("cannot stage {}: {e}", path.display()));
    }
    fs::rename(&staged, path).map_err(|e| {
        let _ = fs::remove_file(&staged);
        format!("cannot write {}: {e}", path.display())
    })
}

pub fn read_world(
    root: &Path,
    places: &BTreeSet<String>,
    marks: &BTreeSet<Place>,
) -> Result<BTreeMap<Place, (String, Mark)>, String> {
    let mut world = BTreeMap::new();
    for place in places {
        let path = guard(root, place)?;
        if let Some(text) = read_place(&path, place)? {
            let mark = if marked(marks, place) {
                Mark::Quarantined
            } else {
                Mark::Outside
            };
            world.insert(place.clone(), (text, mark));
        }
    }
    Ok(world)
}

/// The time of the last sealed run, kept among the sealed marks under a name no place can
/// take (a place never holds `:`): `time:<Unix seconds>`. A clock that reads earlier has
/// jumped backwards.
const TIME: &str = "time:";

pub fn last_time(marks: &BTreeSet<Place>) -> Option<i64> {
    marks
        .iter()
        .filter_map(|m| m.strip_prefix(TIME)?.parse().ok())
        .max()
}

/// The marks with their time moved on to `now`, and never back.
pub fn at_time(marks: &BTreeSet<Place>, now: i64) -> BTreeSet<Place> {
    let latest = last_time(marks).map_or(now, |t| t.max(now));
    set_time(marks, latest)
}

/// The marks with their time set to `now`, even if that is earlier: the owner's act alone.
pub fn set_time(marks: &BTreeSet<Place>, now: i64) -> BTreeSet<Place> {
    let mut next: BTreeSet<Place> = marks
        .iter()
        .filter(|m| !m.starts_with(TIME))
        .cloned()
        .collect();
    next.insert(format!("{TIME}{now}"));
    next
}

pub fn marks_after(
    marks: &BTreeSet<Place>,
    after: &BTreeMap<Place, (String, Mark)>,
) -> BTreeSet<Place> {
    let mut next = marks.clone();
    next.extend(
        after
            .iter()
            .filter(|(_, (_, m))| *m == Mark::Quarantined)
            .map(|(p, _)| p.clone()),
    );
    next
}

/// Writes the world of a run at once, with no store to keep its plan (tests and tools).
pub fn write_world(
    root: &Path,
    before: &BTreeMap<Place, (String, Mark)>,
    after: &BTreeMap<Place, (String, Mark)>,
    places: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    apply_plan(&plan_world(root, before, after, places, 0)?)
}

fn apply_plan(plan: &WorldPlan) -> Result<Vec<String>, String> {
    // first every place is checked, then written: one place changed by someone else and
    // none is written, so the world is never left half done by this program
    let mut todo = Vec::new();
    let mut left = Vec::new();
    for e in &plan.entries {
        let path = guard(&plan.root, &e.place)?;
        let disk = read_place(&path, &e.place)?;
        let disk_h = disk.as_ref().map(|d| hash_hex(d.as_bytes()));
        if disk_h == e.after.as_ref().map(|d| hash_hex(d.as_bytes())) {
            continue;
        }
        if disk_h != e.before {
            left.push(format!("{:?}", e.place));
            continue;
        }
        todo.push((e, path));
    }
    if !left.is_empty() {
        return Err(format!(
            "sealed run {} could not finish its world: {} changed on disk since, so nothing more was written; the plan is kept in {WORLD_JOURNAL} (look it over, then remove it)",
            plan.seq,
            left.join(", ")
        ));
    }
    let mut changed = Vec::new();
    for (e, path) in todo {
        match &e.after {
            Some(data) => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|x| format!("cannot make the folder for {:?}: {x}", e.place))?;
                }
                replace_file(&path, data.as_bytes())?;
                changed.push(format!("written: {}", e.place));
            }
            None => {
                fs::remove_file(&path)
                    .map_err(|x| format!("cannot delete the place {:?}: {x}", e.place))?;
                changed.push(format!("deleted: {}", e.place));
            }
        }
    }
    Ok(changed)
}

/// One place a sealed run changes: its hash before (none if it was absent) and its text
/// after (none if it goes).
pub struct WorldEntry {
    pub place: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// The world writes of a run, planned before the seal.
pub struct WorldPlan {
    pub seq: usize,
    pub root: PathBuf,
    pub entries: Vec<WorldEntry>,
}

impl WorldPlan {
    fn encode(&self) -> String {
        let mut t = join(&[
            "writes".into(),
            "1".into(),
            self.seq.to_string(),
            self.root.to_string_lossy().into_owned(),
        ]);
        t.push('\n');
        for e in &self.entries {
            t.push_str(&join(&[
                e.place.clone(),
                e.before.clone().unwrap_or_else(|| "-".into()),
                if e.after.is_some() {
                    "+".into()
                } else {
                    "-".into()
                },
                e.after.clone().unwrap_or_default(),
            ]));
            t.push('\n');
        }
        t
    }

    fn decode(text: &str) -> Result<WorldPlan, String> {
        let bad = || format!("{WORLD_JOURNAL} is malformed");
        let mut lines = text.lines();
        let head = split(lines.next().ok_or_else(bad)?)?;
        let [kind, version, seq, root] = head.as_slice() else {
            return Err(bad());
        };
        if kind != "writes" || version != "1" {
            return Err(bad());
        }
        let seq = seq.parse::<usize>().map_err(|_| bad())?;
        let root = PathBuf::from(root);
        let mut entries = Vec::new();
        for line in lines {
            let f = split(line)?;
            let [place, before, has, after] = f.as_slice() else {
                return Err(bad());
            };
            entries.push(WorldEntry {
                place: place.clone(),
                before: (before != "-").then(|| before.clone()),
                after: match has.as_str() {
                    "+" => Some(after.clone()),
                    "-" => None,
                    _ => return Err(bad()),
                },
            });
        }
        Ok(WorldPlan { seq, root, entries })
    }
}

/// Plans the world writes of a run before it seals: every place that changes must still
/// be on disk as the run read it, or nothing is sealed and nothing is written.
pub fn plan_world(
    root: &Path,
    before: &BTreeMap<Place, (String, Mark)>,
    after: &BTreeMap<Place, (String, Mark)>,
    places: &BTreeSet<String>,
    seq: usize,
) -> Result<WorldPlan, String> {
    let root =
        std::path::absolute(root).map_err(|e| format!("cannot name the working folder: {e}"))?;
    let mut entries = Vec::new();
    for place in places {
        let was = before.get(place).map(|(d, _)| d);
        let now = after.get(place).map(|(d, _)| d);
        if was == now {
            continue;
        }
        let path = guard(&root, place)?;
        if read_place(&path, place)?.as_ref() != was {
            return Err(format!(
                "the place {place:?} changed on disk during the run and was left as it is"
            ));
        }
        entries.push(WorldEntry {
            place: place.clone(),
            before: was.map(|d| hash_hex(d.as_bytes())),
            after: now.cloned(),
        });
    }
    Ok(WorldPlan { seq, root, entries })
}
