//! The owner's agents, the settings that name them, and the fixed rulebook the core asks.
//! The rulebook is a program, not an AI, so nothing an agent writes can talk it round.

use std::collections::{BTreeMap, BTreeSet};

use crate::core::sha256::hash_hex;
use crate::core::state::{digest_constitution, digest_grant, fingerprint_validator, Roots};
use crate::core::*;
use crate::hours::{self, Blocked, Clock, Schedule, Zone};
use crate::jobs::{self, Class};
use crate::key::Key;
use crate::lang::json::{self, Json};
use crate::model::Server;

pub const CHECKER: &str = "checker:fixed";
pub const YES_NO: &str = "yes_no";
pub const MAX_SETTINGS: usize = 1 << 20;

/// The settings a new folder can begin with.
pub const EXAMPLE: &str = include_str!("../examples/annulus.agents.json");

/// A language model behind an agent, served on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub server: Server,
    pub name: String,
    pub instructions: String,
    pub max_tokens: u32,
    pub seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    /// What bans attach to: the name, and a fingerprint of the model behind it.
    pub id: AgentId,
    pub jobs: BTreeSet<String>,
    pub model: Option<Model>,
    pub hours: Option<Schedule>,
}

/// The owner's settings. Their digest is part of the constitution, so a change to them
/// counts for nothing until the owner approves it with the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub digest: String,
    pub hours: Option<Schedule>,
    pub grave: BTreeSet<Verb>,
    pub agents: BTreeMap<String, Agent>,
}

fn known(o: &Json, what: &str, keys: &[&str]) -> Result<(), String> {
    let map = o
        .object()
        .ok_or_else(|| format!("{what} must be an object in braces"))?;
    match map.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!(
            "{what} has an unknown setting {k:?}; it may have {}",
            keys.join(", ")
        )),
        None => Ok(()),
    }
}

fn texts(o: &Json, key: &str, what: &str) -> Result<Vec<String>, String> {
    let bad = || format!("{what}: {key:?} must be a list of texts");
    match o.get(key) {
        Some(Json::List(items)) => items
            .iter()
            .map(|i| i.text().map(str::to_string).ok_or_else(bad))
            .collect(),
        _ => Err(bad()),
    }
}

fn text<'a>(o: &'a Json, key: &str, what: &str) -> Result<&'a str, String> {
    o.get(key)
        .and_then(Json::text)
        .ok_or_else(|| format!("{what}: {key:?} must be a text"))
}

fn whole(o: &Json, key: &str, what: &str, default: u64, max: u64) -> Result<u64, String> {
    match o.get(key) {
        None => Ok(default),
        Some(v) => v
            .number()
            .filter(|n| n.fract() == 0.0 && *n >= 1.0 && *n <= max as f64)
            .map(|n| n as u64)
            .ok_or_else(|| format!("{what}: {key:?} must be a whole number from 1 to {max}")),
    }
}

fn schedule(o: &Json, what: &str) -> Result<Schedule, String> {
    known(
        o,
        what,
        &["enabled", "zone", "days", "from", "to", "blocked"],
    )?;
    let enabled = o
        .get("enabled")
        .and_then(Json::truth)
        .ok_or_else(|| format!("{what}: \"enabled\" must be true or false"))?;
    let named = |e: String| format!("{what}: {e}");
    let mut days = [false; 7];
    for d in texts(o, "days", what)? {
        let i = hours::DAYS
            .iter()
            .position(|x| *x == d)
            .ok_or_else(|| named(format!("a day is one of {}", hours::DAYS.join(", "))))?;
        days[i] = true;
    }
    let from = hours::parse_minute(text(o, "from", what)?).map_err(named)?;
    let to = hours::parse_minute(text(o, "to", what)?).map_err(named)?;
    if from == to || from == 24 * 60 {
        return Err(named(
            "\"from\" and \"to\" must be two different times, and \"from\" before 24:00".into(),
        ));
    }
    let blocked = match o.get("blocked") {
        None => BTreeSet::new(),
        Some(_) => texts(o, "blocked", what)?
            .iter()
            .map(|b| Blocked::parse(b).map_err(named))
            .collect::<Result<_, _>>()?,
    };
    Ok(Schedule {
        enabled,
        zone: Zone::parse(text(o, "zone", what)?).map_err(named)?,
        days,
        from,
        to,
        blocked,
    })
}

fn model(o: &Json, what: &str) -> Result<Model, String> {
    known(
        o,
        what,
        &["server", "name", "instructions", "max_tokens", "seconds"],
    )?;
    Ok(Model {
        server: Server::parse(text(o, "server", what)?).map_err(|e| format!("{what}: {e}"))?,
        name: text(o, "name", what)?.to_string(),
        instructions: match o.get("instructions") {
            None => String::new(),
            Some(_) => text(o, "instructions", what)?.to_string(),
        },
        max_tokens: whole(o, "max_tokens", what, 2048, 1 << 20)? as u32,
        seconds: whole(o, "seconds", what, 600, 86_400)?,
    })
}

/// The fingerprint of what answers for an agent. Not its name: a renamed agent with the
/// same model and instructions is the same agent.
fn fingerprint(model: Option<&Model>) -> String {
    match model {
        None => "none".into(),
        Some(m) => {
            hash_hex(format!("agent|{:?}|{}|{}", m.server, m.name, m.instructions).as_bytes())[..16]
                .to_string()
        }
    }
}

impl Settings {
    pub fn parse(source: &str) -> Result<Settings, String> {
        let root = json::parse(source)?;
        known(&root, "the settings", &["hours", "grave", "agents"])?;
        let hours = root
            .get("hours")
            .map(|h| schedule(h, "\"hours\""))
            .transpose()?;
        let mut grave = BTreeSet::from([Verb::Delete]);
        if root.get("grave").is_some() {
            for g in texts(&root, "grave", "the settings")? {
                grave.insert(match g.as_str() {
                    "write" => Verb::Write,
                    "create" => Verb::Create,
                    "delete" => Verb::Delete,
                    _ => {
                        return Err(format!(
                            "\"grave\": an action is write, create or delete, not {g:?}"
                        ))
                    }
                });
            }
        }
        let mut agents = BTreeMap::new();
        let list = root
            .get("agents")
            .and_then(Json::object)
            .ok_or("the settings must have \"agents\", an object in braces")?;
        for (name, a) in list {
            let what = format!("the agent {name:?}");
            let mut chars = name.chars();
            if !chars.next().is_some_and(|c| c.is_ascii_lowercase())
                || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                || name.len() > 64
            {
                return Err(format!(
                    "{what}: a name is lower-case letters, digits and _, and begins with a letter"
                ));
            }
            known(a, &what, &["jobs", "model", "hours"])?;
            let jobs: BTreeSet<String> = texts(a, "jobs", &what)?.into_iter().collect();
            if let Some(j) = jobs.iter().find(|j| jobs::job_named(j).is_none()) {
                return Err(format!("{what}: there is no job {j:?}"));
            }
            let model = a
                .get("model")
                .map(|m| self::model(m, &format!("{what}: \"model\"")))
                .transpose()?;
            let hours = a
                .get("hours")
                .map(|h| schedule(h, &format!("{what}: \"hours\"")))
                .transpose()?;
            agents.insert(
                name.clone(),
                Agent {
                    name: name.clone(),
                    id: format!("agent:{name}:{}", fingerprint(model.as_ref())),
                    jobs,
                    model,
                    hours,
                },
            );
        }
        Ok(Settings {
            digest: hash_hex(format!("settings|{source}").as_bytes()),
            hours,
            grave,
            agents,
        })
    }

    pub fn by_id(&self, id: &str) -> Option<&Agent> {
        self.agents.values().find(|a| a.id == id)
    }
}

/// The name and fingerprint in an agent's identity.
pub fn parts(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("agent:")?.split_once(':')
}

/// Whether `account` is `history` up to some line: the log may have grown since.
fn begins(history: &str, account: &str) -> bool {
    !account.is_empty()
        && history
            .strip_prefix(account)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\n'))
}

/// The only check that lifts quarantine from words: exactly `yes` or `no`.
fn yes_no(data: &str, _origin: &str, fuel: &mut u64) -> Option<bool> {
    if *fuel == 0 {
        return None;
    }
    *fuel -= 1;
    Some(matches!(data, "yes" | "no"))
}

pub fn constitution(settings: &Settings) -> Constitution {
    let mut c = Constitution {
        version: 1,
        grave: settings.grave.clone(),
        agents: settings.digest.clone(),
        ..Default::default()
    };
    c.validators.insert(
        YES_NO.to_string(),
        Validator {
            code: yes_no,
            name: YES_NO.to_string(),
            fuel: 1,
        },
    );
    c.manifest
        .insert(YES_NO.to_string(), fingerprint_validator(YES_NO));
    c.checkers.insert(CHECKER.to_string());
    c
}

/// Prepares a launch: the main secret signs the grant and is let go before the core is
/// built, so that no agent ever runs while it is held.
#[allow(clippy::too_many_arguments)]
pub fn launch(
    settings: &Settings,
    grant: BTreeSet<Cap>,
    budget: u64,
    key: &mut Key,
    stores: Stores,
    world: BTreeMap<Place, (String, Mark)>,
    recorded: Option<Roots>,
    simulated: bool,
) -> Launch {
    let constitution = constitution(settings);
    let roots = recorded.unwrap_or_else(|| stores.roots());
    let revoked = key.revoked_keys();
    let reserved = BTreeSet::new();
    let grant_signature = key
        .sign_main(&digest_grant(&grant, &reserved, budget, &roots))
        .unwrap_or_default();
    let (owner, manifest_signature) = match &key.approval {
        Some(a) if key.trusts(&a.owner) => (a.owner.clone(), a.signature.clone()),
        Some(_) => (String::new(), String::new()),
        // the test key approves on the spot; a real key never does
        None if key.test => (
            key.fingerprint.clone(),
            key.sign_main(&digest_constitution(&constitution, &revoked))
                .unwrap_or_default(),
        ),
        None => (String::new(), String::new()),
    };
    key.drop_main();
    Launch {
        simulated,
        constitution,
        auth: Auth {
            grant_signature,
            manifest_signature,
            owner,
            revoked,
            roots,
            key: key.as_owner(),
        },
        grant,
        reserved,
        budget,
        world,
        stores,
    }
}

/// What the core asks before it lets anything happen. Every answer can refuse or hold;
/// none can grant.
#[derive(Clone, Debug)]
pub struct Rules {
    pub settings: Settings,
    pub clock: Clock,
}

impl Rules {
    fn scheduled(&self, agent: &Agent) -> bool {
        self.settings
            .hours
            .iter()
            .chain(&agent.hours)
            .any(|h| h.enabled)
    }

    /// Whether `agent` may function now, given the owner's exceptions; if not, why.
    pub fn hours(&self, confirmations: &[Confirmation], agent: &Agent) -> Result<(), String> {
        if !self.scheduled(agent) {
            return Ok(());
        }
        let t = self.clock.sure()?;
        let woken = confirmations.iter().any(|c| {
            matches!(c, Confirmation::Wake(a, from, until) if *a == agent.id && (*from..*until).contains(&t))
        });
        if woken {
            return Ok(());
        }
        self.settings
            .hours
            .iter()
            .chain(&agent.hours)
            .try_for_each(|h| h.allows(t))
    }

    /// Why an agent may not be started, for people to read.
    pub fn refusal(&self, state: &State, agent: &Agent) -> Option<String> {
        if state.barred(&agent.id) {
            return Some(format!("{} is banned", agent.name));
        }
        if let Some(who) = self.banned_like(state.stores().bans.entries(), agent) {
            return Some(format!(
                "{} is the banned agent {who} under another name, or bears its name",
                agent.name
            ));
        }
        self.hours(state.stores().confirmations.entries(), agent)
            .err()
            .map(|why| format!("{} is outside its working hours: {why}", agent.name))
    }

    /// A banned agent that shares this one's name, or the model and instructions behind it.
    fn banned_like(&self, bans: &[BanEntry], agent: &Agent) -> Option<AgentId> {
        let (name, print) = parts(&agent.id)?;
        bans.iter()
            .filter_map(|e| match e {
                BanEntry::Ban(a, _) | BanEntry::BanForever(a) => Some(a),
                _ => None,
            })
            .find(|a| {
                matches!(
                    crate::core::state::standing(bans, a),
                    Standing::Banned | Standing::BannedForever
                ) && parts(a).is_some_and(|(n, p)| n == name || (p == print && p != "none"))
            })
            .cloned()
    }

    pub fn form_of(state: &State, prop: Pid) -> Option<ReqForm> {
        state.audit().entries().iter().find_map(|l| match l {
            Label::Request(_, p, _, form, _, _) if *p == prop => Some(form.clone()),
            _ => None,
        })
    }

    /// The history of the run so far, from the core's own log.
    pub fn history(state: &State) -> String {
        let mut tasks: BTreeMap<TaskId, &str> = BTreeMap::new();
        let mut asked: BTreeMap<Pid, (&str, &str)> = BTreeMap::new();
        let mut out = Vec::new();
        for l in state.audit().entries() {
            match l {
                Label::Start(task, agent, _, _, true, _) => {
                    let name = parts(agent).map_or(agent.as_str(), |(n, _)| n);
                    tasks.insert(*task, name);
                    out.push(format!("started {name}"));
                }
                Label::Request(_, pid, Addressee::Agent(task), form, _, _) => {
                    if let Some(name) = tasks.get(task) {
                        out.push(format!("asked {name} {}", form.job));
                        asked.insert(*pid, (name, &form.job));
                    }
                }
                Label::Judge(pid, outcome) => {
                    if let Some((name, job)) = asked.get(pid) {
                        let word = match outcome {
                            WorkOutcome::Approved => "approved",
                            WorkOutcome::Held => "held",
                            WorkOutcome::Void => "void",
                        };
                        out.push(format!("{word} {name} {job}"));
                    }
                }
                Label::Commit(_, effects, CommitResult::Done) => {
                    for e in effects {
                        out.push(format!(
                            "done {} {}",
                            crate::store::verb_name(e.verb),
                            e.place
                        ));
                    }
                }
                Label::Release(task, false) => {
                    if let Some(name) = tasks.get(task) {
                        out.push(format!("finished {name}"));
                    }
                }
                Label::Stop(task) => {
                    if let Some(name) = tasks.get(task) {
                        out.push(format!("stopped {name}"));
                    }
                }
                _ => {}
            }
        }
        out.join("\n")
    }

    /// The words of a job whose answer the core can work out itself.
    pub fn known_words(state: &State, form: &ReqForm) -> String {
        if form.job == "history" {
            return Rules::history(state);
        }
        jobs::facts(&form.places, |p| {
            state.world().get(p).map(|(d, _)| d.clone())
        })
    }
}

impl Rulebook for Rules {
    fn awake(&self, state: &State, agent: &AgentId) -> Result<(), String> {
        let agent = self
            .settings
            .by_id(agent)
            .ok_or("an agent that is not in the settings")?;
        self.hours(state.stores().confirmations.entries(), agent)
    }

    fn admit(&self, state: &State, agent: &AgentId, _: WorkspaceId) -> bool {
        self.settings
            .by_id(agent)
            .is_some_and(|a| self.refusal(state, a).is_none())
    }

    fn signature(&self, state: &State, form: &ReqForm) -> BTreeSet<Cap> {
        match jobs::job_named(&form.job) {
            Some(job) => jobs::handed(
                job,
                &form.places,
                |p| state.world().contains_key(p),
                |c| state.grant().contains(c) && !state.reserved().contains(c),
            ),
            None => BTreeSet::new(),
        }
    }

    fn handing(&self, state: &State, form: &ReqForm) -> Result<(), &'static str> {
        let job = jobs::job_named(&form.job).ok_or("there is no such job")?;
        let quarantined = |c: &Cap| {
            c.perm == Perm::Read
                && state
                    .world()
                    .get(&c.place)
                    .is_some_and(|(_, m)| *m == Mark::Quarantined)
        };
        if job.asks_agent() && self.signature(state, form).iter().any(quarantined) {
            return Err("a file an agent wrote would reach another agent: read it yourself, then let it through with `annulus release`");
        }
        Ok(())
    }

    fn examiner(&self, _: &State, _: Pid) -> Option<AgentId> {
        Some(CHECKER.to_string())
    }

    fn verdict(&self, state: &State, prop: Pid, _: &AgentId) -> Verdict {
        let (Some(p), Some(form)) = (state.props().get(&prop), Rules::form_of(state, prop)) else {
            return Verdict::Reject;
        };
        let (Some(job), Some(req)) = (jobs::job_named(&form.job), state.reqs().get(&p.req)) else {
            return Verdict::Reject;
        };
        let allowed = parts(&p.author)
            .and_then(|(name, _)| self.settings.agents.get(name))
            .is_some_and(|a| a.jobs.contains(&form.job));
        if !allowed {
            return Verdict::Reject;
        }
        match (&p.content, job.class) {
            (Content::Empty, _) => Verdict::Hold,
            (Content::Response(_, text), Class::Known) => {
                if text.ends_with(jobs::INCOMPLETE) {
                    Verdict::Hold
                } else if *text == Rules::known_words(state, &form)
                    || (form.job == "history" && begins(&Rules::history(state), text))
                {
                    Verdict::Approve
                } else {
                    Verdict::Reject
                }
            }
            (Content::Response(_, text), Class::Told) => {
                let beyond = jobs::cited(text)
                    .iter()
                    .any(|place| !req.handed.contains(&Cap::new(place, Perm::Read)));
                if beyond {
                    Verdict::Reject
                } else if text.trim().is_empty() || text.ends_with(jobs::INCOMPLETE) {
                    Verdict::Hold
                } else {
                    Verdict::Approve
                }
            }
            (Content::Work(effects), Class::Exact) => {
                let wanted = jobs::expected(job, &form.places, |p| {
                    state
                        .world()
                        .get(p)
                        .map(|(d, _)| d.clone())
                        .unwrap_or_default()
                });
                if *effects == wanted {
                    Verdict::Approve
                } else if effects.len() < wanted.len() && effects.iter().all(|e| wanted.contains(e))
                {
                    Verdict::Hold
                } else {
                    Verdict::Reject
                }
            }
            (Content::Work(effects), Class::Authored) => {
                let places: BTreeSet<&String> = effects.iter().map(|e| &e.place).collect();
                if effects.is_empty() {
                    Verdict::Hold
                } else if places.len() != effects.len()
                    || (form.job == "write" && effects.len() != 1)
                {
                    Verdict::Reject
                } else if effects.iter().any(|e| {
                    // an unfinished file, or one that would be left empty
                    e.data.ends_with(jobs::INCOMPLETE)
                        || (!e.verb.removes() && e.data.trim().is_empty())
                }) {
                    Verdict::Hold
                } else {
                    Verdict::Approve
                }
            }
            _ => Verdict::Reject,
        }
    }

    /// No agent starts helpers of its own in this version.
    fn helpers_allowed(&self, _: &State, _: TaskId) -> usize {
        0
    }

    fn outcome_open(&self, _: &State, _: WorkerId, _: Outcome) -> bool {
        true
    }

    fn validator(&self, state: &State, value: ValueId) -> Option<ValidatorId> {
        state
            .values()
            .get(&value)
            .filter(|v| v.mark == Mark::Quarantined)
            .map(|_| YES_NO.to_string())
    }
}
