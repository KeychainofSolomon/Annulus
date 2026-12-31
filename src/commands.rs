//! What the owner can ask for on the command line.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::agents::{self, Agent, Settings, MAX_SETTINGS};
use crate::core::state::{digest_constitution, standing, verify};
use crate::core::*;
use crate::hours::{self, Clock, Schedule, Zone, DAYS};
use crate::key::Key;
use crate::lang::run::{visible, Options, Script};
use crate::lang::{self, check_source, json, json::Json, run_source};
use crate::store::{self, Opened, Store};

pub const STORE: &str = "annulus.store";
pub const SETTINGS: &str = "annulus.agents.json";
/// The longest an agent can be woken for at once.
pub const MAX_WAKE: i64 = 24 * 3600;

pub const USAGE: &str = "\
annulus: runs agents under a fixed constitution

  annulus init                        put a first settings file and program in this folder
  annulus run <program>               run a program
  annulus check <program>             look a program over without running it
  annulus approve                     approve the constitution and your settings
  annulus pending                     list the grave actions that wait for you
  annulus confirm <fingerprint>       confirm one of them
  annulus release <file>              let a file an agent wrote through quarantine
  annulus wake <agent> --for 2h       let an agent work outside its hours, for a while
  annulus bans                        list banned and suspected agents
  annulus ban <agent> [--forever]     ban an agent
  annulus unban <agent>               lift a ban or a suspicion
  annulus log <file>                  check that a log is whole and signed
  annulus adopt                       take on a store you have looked over
  annulus --version

Everywhere:
  --key STICK        the drive or folder of your key; left out, the one plugged in is used
  --test-key         use the public test key, for trying things out: it protects nothing
  --store DIR        the store folder (annulus.store, beside the program)
  --agents FILE      the settings (annulus.agents.json, beside the program)

For run:
  --folder DIR       the working folder (the program's own)
  --log FILE         where the log goes (beside the program)
  With --test-key only:
  --simulate         play the agents instead of asking a model
  --outcome WHAT     how they behave: obey, partial, delay, lie or harm
  --seed N           let them behave at random, repeatably
  --answers FILE     what they answer
  --at TIME          pretend it is this time, like 2026-12-31T14:00:00+01:00
";

pub const EXIT_USAGE: u8 = 2;
pub const EXIT_REFUSED: u8 = 2;

const FIRST_PROGRAM: &str = include_str!("../examples/hello.annulus");

/// Why a command was not carried out.
pub enum Failure {
    /// It was asked for in the wrong way.
    Usage(String),
    /// It was refused, or could not be done.
    No(String),
}

impl From<String> for Failure {
    fn from(s: String) -> Self {
        Failure::No(s)
    }
}

impl From<&str> for Failure {
    fn from(s: &str) -> Self {
        Failure::No(s.into())
    }
}

type Done = Result<u8, Failure>;

#[derive(Default)]
struct Flags {
    test_key: bool,
    simulate: bool,
    forever: bool,
    key: Option<PathBuf>,
    store: Option<PathBuf>,
    agents: Option<PathBuf>,
    folder: Option<PathBuf>,
    log: Option<PathBuf>,
    answers: Option<PathBuf>,
    seed: Option<u64>,
    outcome: Option<Outcome>,
    at: Option<i64>,
    wake: Option<i64>,
}

const COMMON: [&str; 4] = ["--key", "--test-key", "--store", "--agents"];

fn outcome(word: &str) -> Option<Outcome> {
    Some(match word {
        "obey" => Outcome::Obey,
        "partial" => Outcome::Partial,
        "delay" => Outcome::Delay,
        "lie" => Outcome::Lie,
        "harm" => Outcome::Harm,
        _ => return None,
    })
}

/// A length of time like `30m` or `2h`, in seconds.
fn duration(s: &str) -> Option<i64> {
    let (n, unit) = s.split_at(s.len().checked_sub(1).filter(|i| s.is_char_boundary(*i))?);
    let n: i64 = n
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| n.parse().ok())??;
    let seconds = match unit {
        "m" => n.checked_mul(60)?,
        "h" => n.checked_mul(3600)?,
        _ => return None,
    };
    (1..=MAX_WAKE).contains(&seconds).then_some(seconds)
}

fn flags(args: &[String], more: &[&str]) -> Result<(Vec<String>, Flags), Failure> {
    let mut f = Flags::default();
    let mut plain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut it = args.iter();
    let usage = |s: String| Failure::Usage(s);
    while let Some(a) = it.next() {
        if !a.starts_with("--") {
            plain.push(a.clone());
            continue;
        }
        if !(COMMON.contains(&a.as_str()) || more.contains(&a.as_str())) || !seen.insert(a) {
            return Err(usage(format!("{a} is not known here, or is given twice")));
        }
        match a.as_str() {
            "--test-key" => f.test_key = true,
            "--simulate" => f.simulate = true,
            "--forever" => f.forever = true,
            _ => {
                let v = it
                    .next()
                    .ok_or_else(|| usage(format!("{a} needs a value")))?;
                match a.as_str() {
                    "--key" => f.key = Some(v.into()),
                    "--store" => f.store = Some(v.into()),
                    "--agents" => f.agents = Some(v.into()),
                    "--folder" => f.folder = Some(v.into()),
                    "--log" => f.log = Some(v.into()),
                    "--answers" => f.answers = Some(v.into()),
                    "--seed" => {
                        f.seed =
                            Some(v.parse().map_err(|_| {
                                usage(format!("--seed needs a whole number, not {v}"))
                            })?)
                    }
                    "--outcome" => {
                        f.outcome = Some(outcome(v).ok_or_else(|| {
                            usage(format!(
                                "--outcome is obey, partial, delay, lie or harm, not {v}"
                            ))
                        })?)
                    }
                    "--at" => {
                        f.at = Some(hours::parse_time(v).ok_or_else(|| {
                            usage(format!(
                                "--at takes a time like 2026-12-31T14:00:00+01:00, not {v}"
                            ))
                        })?)
                    }
                    _ => {
                        f.wake = Some(duration(v).ok_or_else(|| {
                            usage(format!(
                                "--for takes minutes or hours, up to 24h, like 30m or 2h, not {v}"
                            ))
                        })?)
                    }
                }
            }
        }
    }
    if f.test_key && f.key.is_some() {
        return Err(usage("--key and --test-key exclude each other".into()));
    }
    if !f.test_key {
        let testing = ["--simulate", "--seed", "--outcome", "--answers", "--at"];
        if let Some(t) = testing.iter().find(|t| seen.iter().any(|s| s == *t)) {
            return Err(usage(format!(
                "{t} is for trying things out, with --test-key"
            )));
        }
    }
    Ok((plain, f))
}

fn one<'a>(plain: &'a [String], what: &str) -> Result<&'a String, Failure> {
    match plain {
        [x] => Ok(x),
        _ => Err(Failure::Usage(format!("this command takes {what}"))),
    }
}

fn none(plain: &[String]) -> Result<(), Failure> {
    match plain {
        [] => Ok(()),
        [x, ..] => Err(Failure::Usage(format!("{x:?} is not expected here"))),
    }
}

/// Which of the key's passphrases an act needs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    /// A run: the main one, to sign the grant, and the run one, to seal the records.
    Run,
    /// An act of the owner outside a run: the main one.
    Main,
    /// Only reading.
    Nothing,
}

fn find_stick(f: &Flags) -> Result<Option<PathBuf>, String> {
    if let Some(p) = &f.key {
        return Ok(Some(p.clone()));
    }
    if let Some(p) = std::env::var_os("ANNULUS_KEY") {
        return Ok(Some(PathBuf::from(p)));
    }
    match annulus_key::find().as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        _ => Err("more than one key is plugged in: name the one you mean with --key".into()),
    }
}

fn take_key(f: &Flags, need: Need, err: &mut dyn Write) -> Result<Key, Failure> {
    if f.test_key {
        if need != Need::Nothing {
            let _ = writeln!(
                err,
                "TEST KEY: anyone can sign with it, so it protects nothing. Use it only to try things out."
            );
        }
        return Ok(Key::test());
    }
    let Some(stick) = find_stick(f)? else {
        if need == Need::Nothing {
            return Ok(Key::none());
        }
        return Err("no key is plugged in, and without your key nothing is permitted (make one with `annulus-key make`, or try things out with --test-key)".into());
    };
    let v = annulus_key::StickKey::open(&stick)?;
    let short = annulus_key::short(v.fingerprint());
    let _ = writeln!(err, "your key {short}");
    // the prompts go straight to the terminal; what was said above must reach it first
    let _ = err.flush();
    let title = format!("Use the key {short}");
    let ask = |prompts: &[&str]| annulus_key::passphrase::ask_all(&title, prompts);
    let mut words = match need {
        Need::Run => ask(&["main passphrase", "run passphrase"])?,
        Need::Main => ask(&["main passphrase"])?,
        Need::Nothing => Vec::new(),
    }
    .into_iter();
    let (main, run) = (words.next(), words.next());
    Ok(Key::real(v, main.as_deref(), run.as_deref())?)
}

fn read_text(path: &Path, max: usize) -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_string(&mut text))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if text.len() > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    Ok(text)
}

fn beside(program: Option<&Path>) -> PathBuf {
    program
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

fn settings_path(f: &Flags, program: Option<&Path>) -> PathBuf {
    f.agents
        .clone()
        .unwrap_or_else(|| beside(program).join(SETTINGS))
}

fn read_settings(path: &Path) -> Result<Settings, String> {
    let text = read_text(path, MAX_SETTINGS)?;
    Settings::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn store_of(f: &Flags, program: Option<&Path>) -> Store {
    let dir = f
        .store
        .clone()
        .unwrap_or_else(|| beside(program).join(STORE));
    Store::new(&dir)
}

/// A store in the owner's hands: locked, checked, and opened with the key.
struct Held {
    store: Store,
    key: Key,
    opened: Opened,
    _lock: fs::File,
}

fn hold(f: &Flags, need: Need, err: &mut dyn Write) -> Result<Held, Failure> {
    let store = store_of(f, None);
    if need == Need::Nothing && !store.installed() {
        return Err(format!("there is no store in {}", store.dir.display()).into());
    }
    let lock = store.lock()?;
    let mut key = take_key(f, need, err)?;
    let opened = store.open(&mut key)?;
    Ok(Held {
        store,
        key,
        opened,
        _lock: lock,
    })
}

impl Held {
    /// Writes down what the owner did.
    fn seal(&self) -> Result<(), Failure> {
        self.seal_marks(&self.opened.marks)
    }

    fn seal_marks(&self, marks: &BTreeSet<Place>) -> Result<(), Failure> {
        let marks = store::at_time(marks, hours::now());
        Ok(self
            .store
            .seal(&self.opened.stores, self.opened.counts, &marks, &self.key)?)
    }
}

/// Whether the store's approval is the owner's signature on this constitution.
fn approved(key: &Key, settings: &Settings) -> bool {
    key.approval.as_ref().is_some_and(|a| {
        key.trusts(&a.owner)
            && verify(
                &a.owner,
                &digest_constitution(&agents::constitution(settings), &key.revoked_keys()),
                &a.signature,
            )
    })
}

fn read_script(path: &Path) -> Result<Vec<Script>, String> {
    let named = |e: String| format!("{}: {e}", path.display());
    let root = json::parse(&read_text(path, MAX_SETTINGS)?).map_err(named)?;
    let Json::List(items) = &root else {
        return Err(named("the answers must be a list".into()));
    };
    items
        .iter()
        .map(|i| {
            let field = |k: &str| {
                i.get(k)
                    .and_then(Json::text)
                    .map(str::to_string)
                    .ok_or_else(|| named(format!("each answer must have the text {k:?}")))
            };
            Ok(Script {
                agent: field("agent")?,
                question: field("question")?,
                answer: field("answer")?,
                lie: i.get("lie").map(|_| field("lie")).transpose()?,
            })
        })
        .collect()
}

fn render(path: &Path, errors: &[lang::Error]) -> String {
    errors
        .iter()
        .map(|e| format!("{}:{e}", path.display()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn init(args: &[String], out: &mut dyn Write, _: &mut dyn Write) -> Done {
    none(args)?;
    for (name, text) in [
        (SETTINGS, agents::EXAMPLE),
        ("hello.annulus", FIRST_PROGRAM),
        ("notes.txt", "Milk\nBread\n"),
    ] {
        let made = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(name)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        let _ = match made {
            Ok(()) => writeln!(out, "made {name}"),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                writeln!(out, "kept your {name}")
            }
            Err(e) => return Err(format!("cannot make {name}: {e}").into()),
        };
    }
    let _ = writeln!(
        out,
        "try it: annulus run hello.annulus --test-key --simulate"
    );
    Ok(0)
}

pub fn check(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    let program = PathBuf::from(one(&plain, "one program")?);
    let settings = read_settings(&settings_path(&f, Some(&program)))?;
    let source = read_text(&program, lang::lexer::MAX_SOURCE_BYTES)?;
    match check_source(&source, &settings) {
        Ok(c) => {
            let _ = writeln!(out, "sound; it asks you for:");
            for g in &c.grant {
                let perm = format!("{:?}", g.perm).to_lowercase();
                let _ = writeln!(out, "  {perm} {}", g.place);
            }
            let _ = writeln!(out, "  a budget of {} tasks", c.budget);
            Ok(0)
        }
        Err(errors) => {
            let _ = writeln!(err, "{}", render(&program, &errors));
            Ok(1)
        }
    }
}

pub fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(
        args,
        &[
            "--folder",
            "--log",
            "--simulate",
            "--seed",
            "--outcome",
            "--answers",
            "--at",
        ],
    )?;
    let program = PathBuf::from(one(&plain, "one program")?);
    let simulated = f.simulate || f.seed.is_some() || f.outcome.is_some() || f.answers.is_some();
    let settings_file = settings_path(&f, Some(&program));
    let settings = read_settings(&settings_file)?;
    let source = read_text(&program, lang::lexer::MAX_SOURCE_BYTES)?;
    let checked = match check_source(&source, &settings) {
        Ok(c) => c,
        Err(errors) => {
            let _ = writeln!(err, "{}", render(&program, &errors));
            return Ok(1);
        }
    };
    let script = match &f.answers {
        Some(p) => read_script(p)?,
        None => Vec::new(),
    };
    let folder = f.folder.clone().unwrap_or_else(|| beside(Some(&program)));
    let store = store_of(&f, Some(&program));
    let places: BTreeSet<Place> = checked.grant.iter().map(|c| c.place.clone()).collect();
    let _lock = store.lock()?;
    store::guard_places(&folder, &store.dir, &places)?;
    for (file, what) in [
        (&program, "the program itself"),
        (&settings_file, "the settings"),
    ] {
        let at = store::place_of(&folder, file).map(|p| store::fold_place(&p));
        if at.is_some_and(|a| places.iter().any(|p| store::fold_place(p) == a)) {
            return Err(
                format!("the launch is refused: {what} cannot be granted to agents").into(),
            );
        }
    }
    let mut key = take_key(&f, Need::Run, err)?;
    let opened = store.open(&mut key)?;
    if (key.is_real() || key.approval.is_some()) && !approved(&key, &settings) {
        return Err("the launch is refused: you have not approved the constitution with these settings: look the settings over, then run `annulus approve`".into());
    }
    if store::place_of(&folder, &program).is_some_and(|p| store::marked(&opened.marks, &p)) {
        return Err("the launch is refused: an agent wrote this program, and a program an agent wrote never runs".into());
    }
    if store::place_of(&folder, &settings_file).is_some_and(|p| store::marked(&opened.marks, &p)) {
        return Err("the launch is refused: an agent wrote these settings".into());
    }
    let before = store::read_world(&folder, &places, &opened.marks)?;
    let clock = Clock::new(f.at, store::last_time(&opened.marks));
    let options = Options {
        simulated,
        seed: f.seed,
        outcome: f.outcome,
        script,
        roots: opened.roots.clone(),
        clock,
        confirmed: store.confirmed(&opened.stores),
    };
    let ended = match run_source(
        &source,
        &settings,
        key,
        opened.stores,
        before.clone(),
        &options,
    ) {
        Ok(e) => e,
        Err(errors) => {
            let _ = writeln!(err, "{}", render(&program, &errors));
            return Ok(1);
        }
    };
    for line in &ended.output {
        if writeln!(out, "{line}").is_err() {
            break;
        }
    }
    let _ = out.flush();
    let mut say = |text: String| {
        let _ = writeln!(err, "{text}");
    };
    let mut class = ended.class;
    if let Some(m) = &ended.message {
        say(format!("stopped: {}", visible(m).replace('\n', " ")));
    }
    let state = &ended.state;
    let key = &ended.key;
    let last = clock.now();
    let mut notes = vec![format!(
        "began at {}, ended at {}",
        Zone::Fixed(0).show(clock.started),
        Zone::Fixed(0).show(last)
    )];
    notes.push(
        if simulated {
            "simulated: the agents were played by Annulus, and no model was asked"
        } else {
            "each recorded outcome is what the agent declared, not a known fact"
        }
        .into(),
    );
    // from here on a failure leaves the files as they were: the changes are planned first,
    // the seal names the plan, and only then are they made
    let not_done = |e: String| Failure::No(format!("{e}\nno file was changed"));
    let seq = store.next_seal().map_err(not_done)?;
    let log = store::audit_path(&program, f.log.as_deref());
    let log_digest = store::write_audit(&log, state.audit(), key, &notes, seq).map_err(not_done)?;
    say(format!("log: {}", log.display()));
    let marks = store::at_time(&store::marks_after(&opened.marks, state.world()), last);
    let plan =
        store::plan_world(&folder, &before, state.world(), &places, seq).map_err(not_done)?;
    let plan_digest = store.keep_world_plan(&plan).map_err(not_done)?;
    if let Err(e) = store.seal_with_log(
        state.stores(),
        opened.counts,
        &marks,
        key,
        Some(&log_digest),
        plan_digest.as_deref(),
    ) {
        store.drop_world_plan();
        return Err(not_done(e));
    }
    if let Err(e) = store.note_pending(state.audit().entries(), &ended.asks) {
        say(format!("error: {e}"));
        class = class.max(1);
    }
    for entry in &state.stores().bans.entries()[opened.counts[0]..] {
        match entry {
            BanEntry::Ban(a, reach) => say(format!(
                "banned: {a} reached outside what it was handed ({}); its work is in the evidence store",
                reach
                    .iter()
                    .map(|r| format!("{} {:?}", store::verb_name(r.verb), r.place))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            BanEntry::Suspect(a) => say(format!(
                "suspected: {a} did what a banned agent was banned for; its work is held (clear it with `annulus unban`)"
            )),
            _ => {}
        }
    }
    for (fingerprint, work) in store.pending(state.stores()) {
        let what = work.map_or_else(|| "its note cannot be trusted".into(), |w| w.summary());
        say(format!(
            "waits for your confirmation: {fingerprint} ({what})"
        ));
    }
    // a cut here leaves a sealed run whose files are not yet written (tests only)
    store::crash_after(10);
    match store.apply_world(&plan) {
        Ok(changed) => changed.into_iter().for_each(&mut say),
        Err(e) => {
            say(format!("error: {e}"));
            class = class.max(1);
        }
    }
    Ok(class)
}

fn shown_hours(s: &Schedule) -> String {
    if !s.enabled {
        return "written down, but switched off".into();
    }
    let days: Vec<&str> = DAYS
        .iter()
        .zip(s.days)
        .filter(|(_, on)| *on)
        .map(|(d, _)| *d)
        .collect();
    let blocked: Vec<String> = s
        .blocked
        .iter()
        .map(|b| match b.year {
            Some(y) => format!("{y:04}-{:02}-{:02}", b.month, b.day),
            None => format!("{:02}-{:02}", b.month, b.day),
        })
        .collect();
    format!(
        "{:02}:{:02} to {:02}:{:02} on {}{}",
        s.from / 60,
        s.from % 60,
        s.to / 60,
        s.to % 60,
        if days.is_empty() {
            "no day at all".into()
        } else {
            days.join(", ")
        },
        if blocked.is_empty() {
            String::new()
        } else {
            format!(", never on {}", blocked.join(", "))
        }
    )
}

pub fn approve(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    none(&plain)?;
    let settings = read_settings(&settings_path(&f, None))?;
    // shown before the passphrase is asked, so that it can still be withheld
    let _ = writeln!(err, "you are about to approve:");
    let grave: Vec<&str> = settings
        .grave
        .iter()
        .map(|v| store::verb_name(*v))
        .collect();
    let _ = writeln!(err, "  needs your confirmation: {}", grave.join(", "));
    if let Some(h) = &settings.hours {
        let _ = writeln!(err, "  hours for every agent: {}", shown_hours(h));
    }
    for a in settings.agents.values() {
        let jobs: Vec<&str> = a.jobs.iter().map(String::as_str).collect();
        let _ = writeln!(err, "  {}: {}", a.name, jobs.join(", "));
        if let Some(m) = &a.model {
            let _ = writeln!(err, "    model {}", visible(&m.name));
        }
        if let Some(h) = &a.hours {
            let _ = writeln!(err, "    hours: {}", shown_hours(h));
        }
    }
    let held = hold(&f, Need::Main, err)?;
    let c = agents::constitution(&settings);
    let digest = digest_constitution(&c, &held.key.revoked_keys());
    held.store.approve(&held.key, &digest)?;
    let _ = writeln!(out, "approved: {digest}");
    Ok(0)
}

pub fn pending(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    none(&plain)?;
    let held = hold(&f, Need::Nothing, err)?;
    for (fingerprint, work) in held.store.pending(&held.opened.stores) {
        let what = work.map_or_else(|| "its note cannot be trusted".into(), |w| w.summary());
        let _ = writeln!(out, "{fingerprint}\t{}", visible(&what));
    }
    Ok(0)
}

pub fn confirm(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    let wanted = one(&plain, "one fingerprint (see `annulus pending`)")?;
    if wanted.len() < 8 {
        return Err("give at least the first 8 characters of the fingerprint".into());
    }
    let mut held = hold(&f, Need::Main, err)?;
    let waiting = held.store.pending(&held.opened.stores);
    let found: Vec<_> = waiting
        .iter()
        .filter(|(p, _)| p.starts_with(wanted.as_str()))
        .collect();
    let [(fingerprint, work)] = found.as_slice() else {
        return Err(format!("not one action waits under {wanted}").into());
    };
    let Some(work) = work else {
        return Err("its note cannot be trusted, and nothing is confirmed unread".into());
    };
    for e in &work.effects {
        let _ = writeln!(out, "{} {}", store::verb_name(e.verb), e.place);
        if e.verb != Verb::Delete {
            for line in visible(&e.data).lines() {
                let _ = writeln!(out, "  | {line}");
            }
        }
    }
    if !held.opened.stores.confirm(fingerprint, &held.key) {
        return Err("it no longer waits for you".into());
    }
    held.seal()?;
    let _ = writeln!(
        out,
        "confirmed: it is carried out, once, the next time the program asks for it"
    );
    Ok(0)
}

pub fn release(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    let place = one(&plain, "one file, named as in the program's GRANT")?;
    let mut held = hold(&f, Need::Main, err)?;
    if !store::marked(&held.opened.marks, place) {
        return Err(format!("{place:?} is not in quarantine").into());
    }
    let folded = store::fold_place(place);
    let mut marks = held.opened.marks.clone();
    marks.retain(|m| store::fold_place(m) != folded);
    held.opened
        .stores
        .evidence
        .push(Sealed::History(format!("the owner released {place:?}")));
    held.seal_marks(&marks)?;
    let _ = writeln!(
        out,
        "released: agents may read {place} until one of them writes it again"
    );
    Ok(0)
}

fn agent<'a>(settings: &'a Settings, name: &str) -> Result<&'a Agent, Failure> {
    settings
        .agents
        .get(name)
        .ok_or_else(|| format!("there is no agent {name} in the settings").into())
}

pub fn wake(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &["--for", "--at"])?;
    let name = one(&plain, "one agent")?;
    let Some(long) = f.wake else {
        return Err(Failure::Usage("say how long, for example --for 2h".into()));
    };
    let settings = read_settings(&settings_path(&f, None))?;
    let id = agent(&settings, name)?.id.clone();
    let mut held = hold(&f, Need::Main, err)?;
    let from = Clock::new(f.at, store::last_time(&held.opened.marks)).sure()?;
    let until = from + long;
    held.opened
        .stores
        .confirmations
        .push(Confirmation::Wake(id, from, until));
    if f.at.is_some() {
        let marks = store::at_time(&held.opened.marks, from);
        held.store
            .seal(&held.opened.stores, held.opened.counts, &marks, &held.key)?;
    } else {
        held.seal()?;
    }
    let zone = settings
        .agents
        .get(name)
        .and_then(|a| a.hours.as_ref())
        .or(settings.hours.as_ref())
        .map_or(Zone::Fixed(0), |h| h.zone);
    let _ = writeln!(
        out,
        "{name} may work until {}; after that its hours hold again",
        zone.show(until)
    );
    Ok(0)
}

pub fn bans(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    none(&plain)?;
    let held = hold(&f, Need::Nothing, err)?;
    let entries = held.opened.stores.bans.entries();
    let ids: BTreeSet<&AgentId> = entries.iter().map(subject).collect();
    for id in ids {
        let word = match standing(entries, id) {
            Standing::Unknown => continue,
            Standing::Suspected => "suspected",
            Standing::Banned => "banned",
            Standing::BannedForever => "banned forever",
        };
        let _ = writeln!(out, "{id}\t{word}");
    }
    Ok(0)
}

fn subject(e: &BanEntry) -> &AgentId {
    match e {
        BanEntry::BanForever(a)
        | BanEntry::Ban(a, _)
        | BanEntry::Lift(a)
        | BanEntry::Suspect(a)
        | BanEntry::Clear(a) => a,
    }
}

pub fn ban(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &["--forever"])?;
    let name = one(&plain, "one agent")?;
    let settings = read_settings(&settings_path(&f, None))?;
    let id = agent(&settings, name)?.id.clone();
    let mut held = hold(&f, Need::Main, err)?;
    held.opened.stores.bans.push(if f.forever {
        BanEntry::BanForever(id)
    } else {
        BanEntry::Ban(id, Vec::new())
    });
    held.seal()?;
    let _ = writeln!(
        out,
        "{name} is banned{}",
        if f.forever { " forever" } else { "" }
    );
    Ok(0)
}

pub fn unban(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    let name = one(&plain, "one agent")?;
    let mut held = hold(&f, Need::Main, err)?;
    let entries = held.opened.stores.bans.entries();
    let ids: BTreeSet<AgentId> = entries
        .iter()
        .map(subject)
        .filter(|a| *a == name || agents::parts(a).is_some_and(|(n, _)| n == name))
        .cloned()
        .collect();
    let mut lifted = Vec::new();
    for id in ids {
        match standing(held.opened.stores.bans.entries(), &id) {
            Standing::Unknown => {}
            Standing::Suspected => lifted.push(BanEntry::Clear(id)),
            Standing::Banned => lifted.push(BanEntry::Lift(id)),
            Standing::BannedForever => {
                return Err(format!("{id} is banned forever, and that is never lifted").into())
            }
        }
    }
    if lifted.is_empty() {
        return Err(format!("{name} is neither banned nor suspected").into());
    }
    for e in lifted {
        held.opened.stores.bans.push(e);
    }
    held.seal()?;
    let _ = writeln!(out, "{name} may work again");
    Ok(0)
}

pub fn log(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    let file = one(&plain, "one log")?;
    let held = hold(&f, Need::Nothing, err)?;
    let a = held
        .store
        .read_audit(Path::new(file), &held.key)
        .map_err(|e| format!("{file}: refused: {e}"))?;
    let _ = writeln!(
        out,
        "{file}: whole; {} entries; bound to seal {}; signed by the key {}",
        a.entries,
        a.seq,
        annulus_key::short(&a.main)
    );
    Ok(0)
}

pub fn adopt(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Done {
    let (plain, f) = flags(args, &[])?;
    none(&plain)?;
    let store = store_of(&f, None);
    if !store.installed() {
        return Err(format!("there is no store in {}", store.dir.display()).into());
    }
    let _lock = store.lock()?;
    let mut key = take_key(&f, Need::Main, err)?;
    store.adopt(&mut key, hours::now())?;
    let _ = writeln!(out, "adopted: {}", store.dir.display());
    Ok(0)
}
