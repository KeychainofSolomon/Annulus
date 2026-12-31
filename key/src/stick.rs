//! The key on its stick: making it, opening it, unlocking its secrets.

use crate::lineage::Lineage;
use crate::scrypt::{scrypt, Work};
use crate::{aead, hex, os, unhex, unhex_n, verify, wipe, SigningKey};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The key's folder on the stick.
pub const DIR: &str = "ANNULUS-KEY";
/// The key itself: its public keys and its two locked secrets.
pub const FILE: &str = "key.txt";
/// The lineage.
pub const LINEAGE: &str = "lineage.txt";
/// Where stores keep their anchors on the key.
pub const ANCHORS: &str = "anchors";
/// The fewest characters the owner's passphrases may have.
pub const MIN_PASSPHRASE: usize = 12;
/// The most characters the owner's passphrases may have.
pub const MAX_PASSPHRASE: usize = 256;
const STAGED: &str = "ANNULUS-KEY.new";
const LOCK: &str = "lock";
const MAX_FILE: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The key made first with the main key, for daily use.
    Main,
    /// A spare: made with the main key, or later by a remaining key.
    Spare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secret {
    Main,
    Run,
}

impl Secret {
    fn name(self) -> &'static str {
        match self {
            Secret::Main => "main",
            Secret::Run => "run",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Live,
    Revoked,
}

#[derive(Clone, Debug)]
struct Locked {
    work: Work,
    salt: [u8; 16],
    nonce: [u8; 12],
    sealed: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct StickKey {
    dir: PathBuf,
    pub name: String,
    pub role: Role,
    pub made_at: u64,
    pub main: String,
    pub run: String,
    pub bond: String,
    title: String,
    locked: [Locked; 2],
    pub lineage: Lineage,
}

fn bond_msg(main: &str, run: &str) -> Vec<u8> {
    format!("annulus-key-bond|1|{main}|{run}").into_bytes()
}

fn title_msg(main: &str, name: &str, role: Role, made_at: u64) -> Vec<u8> {
    format!("annulus-key-title|1|{main}|{name}|{role:?}|{made_at}").into_bytes()
}

/// Whether `bond` is the main `main`'s bond on the run key `run`: the proof,
/// checkable by anyone, that a signature by `run` speaks for that key.
pub fn bond_holds(main: &str, run: &str, bond: &str) -> bool {
    verify(main, &bond_msg(main, run), bond)
}

fn aad(which: Secret, main: &str, own: &str) -> Vec<u8> {
    format!("annulus-key-locked|1|{}|{main}|{own}", which.name()).into_bytes()
}

fn derive(words: &str, salt: &[u8; 16], work: Work) -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    scrypt(words.as_bytes(), salt, work, &mut key)?;
    Ok(key)
}

fn lock(
    key: &SigningKey,
    words: &str,
    work: Work,
    which: Secret,
    main: &str,
) -> Result<Locked, String> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    os::random(&mut salt)?;
    os::random(&mut nonce)?;
    let mut k = derive(words, &salt, work)?;
    let sealed = aead::seal(&k, &nonce, &aad(which, main, &key.public_key()), key.seed());
    wipe(&mut k);
    Ok(Locked {
        work,
        salt,
        nonce,
        sealed,
    })
}

fn valid_name(name: &str) -> Result<(), String> {
    if name.chars().count() > 64 || name.chars().any(|c| c.is_control()) {
        return Err("a key's name is at most 64 plain characters".into());
    }
    Ok(())
}

fn valid_passphrases(main_pass: &str, run: &str) -> Result<(), String> {
    for w in [main_pass, run] {
        if w.chars().count() > MAX_PASSPHRASE {
            return Err(format!(
                "a passphrase must be at most {MAX_PASSPHRASE} characters"
            ));
        }
        if w.chars().count() < MIN_PASSPHRASE {
            return Err(format!(
                "a passphrase must be at least {MIN_PASSPHRASE} characters; a short sentence is best"
            ));
        }
    }
    if main_pass == run {
        return Err(
            "the main and run passphrases must differ: the one typed for a run must never open the main secret"
                .into(),
        );
    }
    Ok(())
}

fn read_bounded(path: &Path) -> Result<String, String> {
    let len = fs::metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .len();
    if len > MAX_FILE {
        return Err(format!(
            "{} is too large to be part of a key",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Writes a new file. Never through an existing name: a planted link or file at `path`
/// makes the write fail instead of being followed.
fn write_synced(path: &Path, text: &str) -> Result<(), String> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Replaces a file through a fresh temporary file with an unpredictable name beside it,
/// created new (never following a planted link), then renamed into place.
fn replace_file(path: &Path, text: &str) -> Result<(), String> {
    let mut r = [0u8; 12];
    os::random(&mut r)?;
    let name = format!(
        ".{}.{}.new",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("annulus_key"),
        hex(&r)
    );
    let tmp = path.with_file_name(name);
    if let Err(e) = write_synced(&tmp, text) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl StickKey {
    /// Opens the key on a stick: `path` is the stick (holding `ANNULUS-KEY`) or the `ANNULUS-KEY`
    /// folder itself. Its bond and its lineage are checked; nothing is unlocked.
    pub fn open(path: &Path) -> Result<StickKey, String> {
        let dir = if path.join(DIR).join(FILE).is_file() {
            path.join(DIR)
        } else if path.join(FILE).is_file() {
            path.to_path_buf()
        } else {
            return Err(format!("there is no key at {}", path.display()));
        };
        let text = read_bounded(&dir.join(FILE))?;
        let lineage = Lineage::decode(&read_bounded(&dir.join(LINEAGE))?)?;
        let mut v = StickKey::decode(&text, dir, lineage)?;
        if !v.lineage.is_live(&v.main) && !v.lineage.is_revoked(&v.main) {
            return Err("this key is not in its own lineage".into());
        }
        v.dir = v.dir.canonicalize().unwrap_or(v.dir.clone());
        Ok(v)
    }

    fn decode(text: &str, dir: PathBuf, lineage: Lineage) -> Result<StickKey, String> {
        let bad = |what: &str| format!("the key file is malformed: {what}");
        let mut lines = text.lines();
        if lines.next() != Some("ANNULUS-KEY\t1") {
            return Err(bad("not a key of this kind"));
        }
        let mut field = |name: &str| -> Result<Vec<String>, String> {
            let line = lines.next().ok_or_else(|| bad(name))?;
            let f: Vec<String> = line.split('\t').map(str::to_string).collect();
            if f.first().map(String::as_str) != Some(name) {
                return Err(bad(name));
            }
            Ok(f[1..].to_vec())
        };
        let one = |f: Vec<String>, name: &str| -> Result<String, String> {
            match f.as_slice() {
                [x] => Ok(x.clone()),
                _ => Err(bad(name)),
            }
        };
        let name = one(field("name")?, "name")?;
        let role = match one(field("role")?, "role")?.as_str() {
            "main" => Role::Main,
            "spare" => Role::Spare,
            _ => return Err(bad("role")),
        };
        let made_at: u64 = one(field("made_at")?, "made_at")?
            .parse()
            .map_err(|_| bad("made_at"))?;
        let main = one(field("main")?, "main")?;
        let run = one(field("run")?, "run")?;
        let bond = one(field("bond")?, "bond")?;
        let title = one(field("title")?, "title")?;
        let mut locked = |which: Secret| -> Result<Locked, String> {
            let f = field("locked")?;
            let [w, log_n, r, p, salt, nonce, sealed] = f.as_slice() else {
                return Err(bad("locked"));
            };
            if w != which.name() {
                return Err(bad("locked"));
            }
            let work = Work {
                log_n: log_n.parse().map_err(|_| bad("locked"))?,
                r: r.parse().map_err(|_| bad("locked"))?,
                p: p.parse().map_err(|_| bad("locked"))?,
            };
            if !work.allowed() {
                return Err(bad("the work it asks for is inadmissible"));
            }
            Ok(Locked {
                work,
                salt: unhex_n(salt).ok_or_else(|| bad("salt"))?,
                nonce: unhex_n(nonce).ok_or_else(|| bad("nonce"))?,
                sealed: unhex(sealed)
                    .filter(|s| s.len() == 48)
                    .ok_or_else(|| bad("sealed secret"))?,
            })
        };
        let locked = [locked(Secret::Main)?, locked(Secret::Run)?];
        if lines.next().is_some() {
            return Err(bad("trailing lines"));
        }
        valid_name(&name)?;
        if !crate::valid_public_key(&main) || !crate::valid_public_key(&run) {
            return Err(bad("a public key"));
        }
        if !bond_holds(&main, &run, &bond) {
            return Err("the key's run secret is not bound to its main secret: refused".into());
        }
        if !verify(&main, &title_msg(&main, &name, role, made_at), &title) {
            return Err("the key's name or kind has been altered: refused".into());
        }
        Ok(StickKey {
            dir,
            name,
            role,
            made_at,
            main,
            run,
            bond,
            title,
            locked,
            lineage,
        })
    }

    fn encode(&self) -> String {
        let mut out = format!(
            "ANNULUS-KEY\t1\nname\t{}\nrole\t{}\nmade_at\t{}\nmain\t{}\nrun\t{}\nbond\t{}\ntitle\t{}\n",
            self.name,
            match self.role {
                Role::Main => "main",
                Role::Spare => "spare",
            },
            self.made_at,
            self.main,
            self.run,
            self.bond,
            self.title
        );
        for (which, a) in [Secret::Main, Secret::Run].iter().zip(&self.locked) {
            out.push_str(&format!(
                "locked\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                which.name(),
                a.work.log_n,
                a.work.r,
                a.work.p,
                hex(&a.salt),
                hex(&a.nonce),
                hex(&a.sealed)
            ));
        }
        out
    }

    /// The key's fingerprint: its main public key.
    pub fn fingerprint(&self) -> &str {
        &self.main
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The folder on the key where stores keep their anchors.
    pub fn anchors(&self) -> PathBuf {
        self.dir.join(ANCHORS)
    }

    pub fn status(&self) -> Status {
        if self.lineage.is_live(&self.main) {
            Status::Live
        } else {
            Status::Revoked
        }
    }

    /// Unlocks one secret with its passphrase. The key is returned for one act and wiped when
    /// dropped. A wrong passphrase, or a secret moved from another key or slot, fail alike.
    pub fn unlock(&self, which: Secret, words: &str) -> Result<SigningKey, String> {
        // unlocking is not authority, but a revoked key gives no key at all
        if self.status() != Status::Live {
            return Err("this key has been revoked: its secrets open nothing".into());
        }
        let (a, own) = match which {
            Secret::Main => (&self.locked[0], &self.main),
            Secret::Run => (&self.locked[1], &self.run),
        };
        let mut k = derive(words, &a.salt, a.work)?;
        let opened = aead::open(&k, &a.nonce, &aad(which, &self.main, own), &a.sealed);
        wipe(&mut k);
        let mut seed = opened.ok_or("the passphrase does not open this secret")?;
        let arr: [u8; 32] = seed
            .as_slice()
            .try_into()
            .map_err(|_| "a secret is malformed")?;
        wipe(&mut seed);
        let key = SigningKey::from_seed(arr);
        if key.public_key() != *own {
            return Err("the secret does not match its key".into());
        }
        Ok(key)
    }

    /// Writes a later copy of the lineage onto this key. Never shortens or rewrites it.
    /// Under the key's lock, the copy on the stick is read again and joined, so two acts
    /// at once can never leave the lineage inconsistent: the second finds the first's act
    /// and is refused as diverged.
    pub fn write_lineage(&mut self, s: &Lineage) -> Result<(), String> {
        let _held = self.lock()?;
        let on_stick = Lineage::decode(&read_bounded(&self.dir.join(LINEAGE))?)?;
        let known = Lineage::reconcile(&on_stick, &self.lineage)?;
        let later = Lineage::reconcile(&known, s)?;
        if later != on_stick {
            replace_file(&self.dir.join(LINEAGE), &later.encode())?;
        }
        self.lineage = later;
        Ok(())
    }

    /// The key's lock: one act that writes to it at a time.
    fn lock(&self) -> Result<fs::File, String> {
        let f = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(LOCK))
            .map_err(|e| format!("cannot lock the key: {e}"))?;
        f.try_lock()
            .map_err(|_| "another act is using this key; wait for it to finish".to_string())?;
        Ok(f)
    }

    /// This key revokes the lost key `lost`, with this key's main passphrase.
    pub fn revoke(&mut self, lost: &str, main_pass: &str) -> Result<(), String> {
        if self.status() != Status::Live {
            return Err("a revoked key revokes nothing".into());
        }
        let key = self.unlock(Secret::Main, main_pass)?;
        let mut s = self.lineage.clone();
        s.revoke(lost, &key)?;
        self.write_lineage(&s)
    }
}

#[allow(clippy::too_many_arguments)]
fn forge(
    main_key: &SigningKey,
    run_key: &SigningKey,
    main_pass: &str,
    run_pass: &str,
    name: &str,
    role: Role,
    made_at: u64,
    work: Work,
    lineage: Lineage,
) -> Result<StickKey, String> {
    let main = main_key.public_key();
    let run = run_key.public_key();
    let bond = main_key.sign(&bond_msg(&main, &run));
    let title = main_key.sign(&title_msg(&main, name, role, made_at));
    let locked = [
        lock(main_key, main_pass, work, Secret::Main, &main)?,
        lock(run_key, run_pass, work, Secret::Run, &main)?,
    ];
    Ok(StickKey {
        dir: PathBuf::new(),
        name: name.to_string(),
        role,
        made_at,
        main,
        run,
        bond,
        title,
        locked,
        lineage,
    })
}

/// Checks that `stick` can take a new key: it exists, and holds no key.
fn unused(stick: &Path) -> Result<PathBuf, String> {
    let real = stick
        .canonicalize()
        .map_err(|e| format!("cannot find {}: {e}", stick.display()))?;
    if !real.is_dir() {
        return Err(format!("{} is not a folder or a drive", stick.display()));
    }
    if real.join(DIR).exists() {
        return Err(format!(
            "{} already holds a key: a key is made once and never overwritten",
            stick.display()
        ));
    }
    Ok(real)
}

/// Writes the key into `<stick>/ANNULUS-KEY.new`, ready to be put in place.
fn stage(stick: &Path, v: &StickKey) -> Result<PathBuf, String> {
    let staged = stick.join(STAGED);
    if staged.exists() {
        fs::remove_dir_all(&staged).map_err(|e| {
            format!(
                "cannot clear an unfinished key at {}: {e}",
                staged.display()
            )
        })?;
    }
    fs::create_dir(&staged).map_err(|e| format!("cannot write to {}: {e}", stick.display()))?;
    fs::create_dir(staged.join(ANCHORS))
        .map_err(|e| format!("cannot write to {}: {e}", stick.display()))?;
    write_synced(&staged.join(FILE), &v.encode())?;
    write_synced(&staged.join(LINEAGE), &v.lineage.encode())?;
    Ok(staged)
}

/// Makes the key and its spare together, on two unused sticks. Both are written in
/// full, then both are put in place; if a step fails, what was put in place is taken back.
/// Two sticks cannot be changed in one indivisible act: if the power fails between the two
/// last steps, the spare's stick holds a finished but unplaced key (`ANNULUS-KEY.new`), and
/// [`finish`] puts it in place .
pub fn make(
    first: &Path,
    second: &Path,
    main_pass: &str,
    run_pass: &str,
    name: &str,
    work: Work,
) -> Result<(StickKey, StickKey), String> {
    valid_passphrases(main_pass, run_pass)?;
    valid_name(name)?;
    if !work.allowed() {
        return Err("a key is made only with the standard amount of work".into());
    }
    let a = unused(first)?;
    let b = unused(second)?;
    if a == b || a.starts_with(&b) || b.starts_with(&a) {
        return Err("the key and its spare must be made on two different sticks".into());
    }
    let (ma, ra, mb, rb) = (
        SigningKey::generate()?,
        SigningKey::generate()?,
        SigningKey::generate()?,
        SigningKey::generate()?,
    );
    let lineage = Lineage::begin(&ma, &mb)?;
    let made_at = now();
    let mut va = forge(
        &ma,
        &ra,
        main_pass,
        run_pass,
        name,
        Role::Main,
        made_at,
        work,
        lineage.clone(),
    )?;
    let mut vb = forge(
        &mb,
        &rb,
        main_pass,
        run_pass,
        name,
        Role::Spare,
        made_at,
        work,
        lineage,
    )?;
    let sa = stage(&a, &va)?;
    let sb = match stage(&b, &vb) {
        Ok(s) => s,
        Err(e) => {
            let _ = fs::remove_dir_all(&sa);
            return Err(e);
        }
    };
    if let Err(e) = fs::rename(&sa, a.join(DIR)) {
        let _ = fs::remove_dir_all(&sa);
        let _ = fs::remove_dir_all(&sb);
        return Err(format!("cannot put the key in place: {e}"));
    }
    if let Err(e) = fs::rename(&sb, b.join(DIR)) {
        let _ = fs::remove_dir_all(a.join(DIR));
        let _ = fs::remove_dir_all(&sb);
        return Err(format!(
            "cannot put the spare in place: {e}; neither was made"
        ));
    }
    sync_dir(&a);
    sync_dir(&b);
    va.dir = a.join(DIR);
    vb.dir = b.join(DIR);
    Ok((va, vb))
}

/// A remaining key makes a new spare on an unused stick. The owner's words must open
/// both of the remaining key's secrets; the new spare is locked with the same ones.
pub fn add_spare(
    remaining: &mut StickKey,
    stick: &Path,
    main_pass: &str,
    run_pass: &str,
    work: Work,
) -> Result<StickKey, String> {
    if remaining.status() != Status::Live {
        return Err("a revoked key makes nothing".into());
    }
    valid_passphrases(main_pass, run_pass)?;
    if !work.allowed() {
        return Err("a key is made only with the standard amount of work".into());
    }
    let target = unused(stick)?;
    let main = remaining.unlock(Secret::Main, main_pass)?;
    remaining.unlock(Secret::Run, run_pass)?;
    let (mn, rn) = (SigningKey::generate()?, SigningKey::generate()?);
    let mut lineage = remaining.lineage.clone();
    lineage.add_spare(&mn, &main)?;
    let mut v = forge(
        &mn,
        &rn,
        main_pass,
        run_pass,
        &remaining.name.clone(),
        Role::Spare,
        now(),
        work,
        lineage.clone(),
    )?;
    // The order matters : the new spare is written in full first, then the
    // remaining key records it, then the spare is put in place. If the last step is
    // interrupted, the spare waits finished as `ANNULUS-KEY.new` and `finish` places it.
    let staged = stage(&target, &v)?;
    if let Err(e) = remaining.write_lineage(&lineage) {
        let _ = fs::remove_dir_all(&staged);
        return Err(e);
    }
    fs::rename(&staged, target.join(DIR)).map_err(|e| {
        format!(
            "the spare is made but not yet in place ({e}): run `annulus-key finish {}`",
            target.display()
        )
    })?;
    sync_dir(&target);
    v.dir = target.join(DIR);
    Ok(v)
}

/// Makes sure a renamed folder is on the stick, where the system allows it.
fn sync_dir(dir: &Path) {
    if let Ok(f) = fs::File::open(dir) {
        let _ = f.sync_all();
    }
}

/// Finishes an interrupted making: a stick holding a complete key in `ANNULUS-KEY.new` and no
/// `ANNULUS-KEY` has it put in place, once it is checked to be whole and of its lineage.
pub fn finish(stick: &Path) -> Result<StickKey, String> {
    let staged = stick.join(STAGED);
    if stick.join(DIR).exists() {
        return Err(format!("{} already holds a key", stick.display()));
    }
    if !staged.join(FILE).is_file() {
        return Err(format!("there is no unfinished key on {}", stick.display()));
    }
    StickKey::open(&staged).map_err(|e| format!("the unfinished key is not whole: {e}"))?;
    fs::rename(&staged, stick.join(DIR))
        .map_err(|e| format!("cannot put the key in place: {e}"))?;
    sync_dir(stick);
    StickKey::open(stick)
}

/// Where a plugged-in key may be: every drive letter on Windows, the usual mount points
/// elsewhere. Returns each folder that holds a `ANNULUS-KEY`.
pub fn find() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for l in b'A'..=b'Z' {
            roots.push(PathBuf::from(format!("{}:\\", l as char)));
        }
    } else {
        for base in ["/media", "/run/media", "/mnt", "/Volumes"] {
            let Ok(rd) = fs::read_dir(base) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                roots.push(p.clone());
                if let Ok(inner) = fs::read_dir(&p) {
                    roots.extend(inner.flatten().map(|e| e.path()));
                }
            }
        }
    }
    roots
        .into_iter()
        .filter(|r| r.join(DIR).join(FILE).is_file())
        .collect()
}
