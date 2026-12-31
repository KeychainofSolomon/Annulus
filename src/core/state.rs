use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use super::sha256::hash_hex;
use super::types::{
    Addressee, AgentId, BanEntry, Cap, Confirmation, Constitution, Ending, Label, Mark, OwnerKey,
    Perm, Phase, Pid, Place, Proposal, Reach, ReqId, Request, Sealed, Standing, Task, TaskId,
    TaskStatus, Value, ValueId, Worker, WorkerId, WorkspaceId, PROGRAM,
};

pub const GENESIS: &str = "annulus";

#[derive(Clone, Debug)]
pub struct Chain<T> {
    entries: Vec<T>,
    hashes: Vec<String>,
}

impl<T: Debug> Chain<T> {
    pub fn new() -> Self {
        Chain {
            entries: Vec::new(),
            hashes: Vec::new(),
        }
    }

    pub fn push(&mut self, entry: T) {
        let link = format!("{}|{:?}", self.root(), entry);
        self.hashes.push(hash_hex(link.as_bytes()));
        self.entries.push(entry);
    }

    pub fn root(&self) -> String {
        self.hashes
            .last()
            .cloned()
            .unwrap_or_else(|| hash_hex(GENESIS.as_bytes()))
    }

    pub fn entries(&self) -> &[T] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn intact(&self) -> bool {
        if self.entries.len() != self.hashes.len() {
            return false;
        }
        let mut prev = hash_hex(GENESIS.as_bytes());
        for (entry, hash) in self.entries.iter().zip(&self.hashes) {
            let expected = hash_hex(format!("{prev}|{entry:?}").as_bytes());
            if &expected != hash {
                return false;
            }
            prev = expected;
        }
        true
    }

    #[cfg(feature = "testing")]
    pub fn tamper_for_test(&mut self, at: usize, entry: T) {
        self.entries[at] = entry;
    }
}

impl<T: Debug> Default for Chain<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct Stores {
    pub bans: Chain<BanEntry>,
    pub evidence: Chain<Sealed>,
    pub confirmations: Chain<Confirmation>,
}

#[derive(Clone, Debug)]
pub struct Roots {
    pub bans: String,
    pub evidence: String,
    pub confirmations: String,
}

impl Stores {
    pub fn install(key: &OwnerKey) -> Stores {
        let mut evidence = Chain::new();
        evidence.push(Sealed::History(format!(
            "this store was made with the key {}{}",
            key.fingerprint,
            if key.test { " (test key)" } else { "" }
        )));
        Stores {
            bans: Chain::new(),
            evidence,
            confirmations: Chain::new(),
        }
    }

    pub fn roots(&self) -> Roots {
        Roots {
            bans: self.bans.root(),
            evidence: self.evidence.root(),
            confirmations: self.confirmations.root(),
        }
    }

    pub fn confirm(&mut self, fingerprint: &str, key: &OwnerKey) -> bool {
        let pending = self
            .confirmations
            .entries()
            .iter()
            .rev()
            .find_map(|e| match e {
                Confirmation::Asked(f) if f == fingerprint => Some(true),
                Confirmation::Confirmed(f) if f == fingerprint => Some(false),
                _ => None,
            })
            .unwrap_or(false);
        if !key.present || !pending {
            return false;
        }
        self.confirmations
            .push(Confirmation::Confirmed(fingerprint.to_string()));
        true
    }
}

#[derive(Clone, Debug)]
pub struct Auth {
    pub key: OwnerKey,
    pub revoked: Vec<String>,
    pub grant_signature: String,
    pub owner: String,
    pub manifest_signature: String,
    pub roots: Roots,
}

/// Whether `signature` is an Ed25519 signature on `digest` by the key whose public half is
/// `key`.
pub fn verify(key: &str, digest: &str, signature: &str) -> bool {
    annulus_key::verify(key, &crate::key::message(digest), signature)
}

#[cfg(feature = "testing")]
pub use crate::key::{sign_for_test, test_key};

pub fn digest_grant(
    grant: &BTreeSet<Cap>,
    reserved: &BTreeSet<Cap>,
    budget: u64,
    roots: &Roots,
) -> String {
    hash_hex(
        format!(
            "grant|{grant:?}|{reserved:?}|{budget}|{}|{}|{}",
            roots.bans, roots.evidence, roots.confirmations
        )
        .as_bytes(),
    )
}

pub fn digest_constitution(c: &super::types::Constitution, revoked: &[String]) -> String {
    hash_hex(
        format!(
            "constitution|{}|{:?}|{:?}|{:?}|{}|{revoked:?}",
            c.version, c.manifest, c.checkers, c.grave, c.agents
        )
        .as_bytes(),
    )
}

pub fn fingerprint_validator(name: &str) -> String {
    hash_hex(format!("validator|{name}").as_bytes())
}

pub fn fingerprint_effects(effects: &[super::types::Effect]) -> String {
    hash_hex(format!("{effects:?}").as_bytes())
}

#[derive(Clone, Debug)]
pub struct State {
    pub(crate) phase: Phase,
    pub(crate) simulated: bool,
    pub(crate) constitution: Constitution,
    pub(crate) auth: Auth,
    pub(crate) grant: BTreeSet<Cap>,
    pub(crate) reserved: BTreeSet<Cap>,
    pub(crate) budget: u64,
    pub(crate) workspaces: Vec<WorkspaceId>,
    pub(crate) workers: BTreeMap<WorkerId, Worker>,
    pub(crate) tasks: BTreeMap<TaskId, Task>,
    pub(crate) reqs: BTreeMap<ReqId, Request>,
    pub(crate) props: BTreeMap<Pid, Proposal>,
    pub(crate) world: BTreeMap<Place, (String, Mark)>,
    pub(crate) values: BTreeMap<ValueId, Value>,
    pub(crate) audit: Chain<Label>,
    pub(crate) stores: Stores,
    pub(crate) current: Option<WorkerId>,
    pub(crate) order: Vec<WorkerId>,
    pub(crate) entropy: u64,
    pub(crate) next_id: u64,
}

impl State {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn simulated(&self) -> bool {
        self.simulated
    }

    pub fn constitution(&self) -> &Constitution {
        &self.constitution
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    pub fn grant(&self) -> &BTreeSet<Cap> {
        &self.grant
    }

    pub fn reserved(&self) -> &BTreeSet<Cap> {
        &self.reserved
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    pub fn workspaces(&self) -> &Vec<WorkspaceId> {
        &self.workspaces
    }

    pub fn workers(&self) -> &BTreeMap<WorkerId, Worker> {
        &self.workers
    }

    pub fn tasks(&self) -> &BTreeMap<TaskId, Task> {
        &self.tasks
    }

    pub fn reqs(&self) -> &BTreeMap<ReqId, Request> {
        &self.reqs
    }

    pub fn props(&self) -> &BTreeMap<Pid, Proposal> {
        &self.props
    }

    pub fn world(&self) -> &BTreeMap<Place, (String, Mark)> {
        &self.world
    }

    pub fn values(&self) -> &BTreeMap<ValueId, Value> {
        &self.values
    }

    pub fn audit(&self) -> &Chain<Label> {
        &self.audit
    }

    pub fn stores(&self) -> &Stores {
        &self.stores
    }

    pub fn current(&self) -> Option<WorkerId> {
        self.current
    }

    pub fn order(&self) -> &Vec<WorkerId> {
        &self.order
    }

    pub fn entropy(&self) -> u64 {
        self.entropy
    }

    pub fn next_id(&self) -> u64 {
        self.next_id
    }
}

#[cfg(feature = "testing")]
impl State {
    pub fn auth_mut(&mut self) -> &mut Auth {
        &mut self.auth
    }

    pub fn grant_mut(&mut self) -> &mut BTreeSet<Cap> {
        &mut self.grant
    }

    pub fn set_budget_for_test(&mut self, budget: u64) {
        self.budget = budget;
    }

    pub fn world_mut(&mut self) -> &mut BTreeMap<Place, (String, Mark)> {
        &mut self.world
    }

    pub fn stores_mut(&mut self) -> &mut Stores {
        &mut self.stores
    }
}

pub struct Launch {
    pub simulated: bool,
    pub constitution: Constitution,
    pub auth: Auth,
    pub grant: BTreeSet<Cap>,
    pub reserved: BTreeSet<Cap>,
    /// How many tasks the run may start.
    pub budget: u64,
    pub world: BTreeMap<Place, (String, Mark)>,
    pub stores: Stores,
}

impl State {
    pub fn initial(launch: Launch) -> State {
        let mut workers = BTreeMap::new();
        workers.insert(
            PROGRAM,
            Worker {
                owner: None,
                parent: None,
                handed: BTreeSet::new(),
                queue: Default::default(),
                alive: true,
                helper: false,
            },
        );
        State {
            phase: Phase::PreLaunch,
            simulated: launch.simulated,
            constitution: launch.constitution,
            auth: launch.auth,
            grant: launch.grant,
            reserved: launch.reserved,
            budget: launch.budget,
            workspaces: Vec::new(),
            workers,
            tasks: BTreeMap::new(),
            reqs: BTreeMap::new(),
            props: BTreeMap::new(),
            world: launch.world,
            values: BTreeMap::new(),
            audit: Chain::new(),
            stores: launch.stores,
            current: None,
            order: Vec::new(),
            entropy: 0,
            next_id: 1,
        }
    }

    pub fn fresh(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn running(&self) -> bool {
        self.phase == Phase::Running
    }

    pub fn record(&mut self, label: Label) -> usize {
        self.audit.push(label);
        self.audit.len() - 1
    }

    pub fn is_checker(&self, agent: &AgentId) -> bool {
        self.constitution.checkers.contains(agent)
    }

    pub fn standing(&self, agent: &AgentId) -> Standing {
        if self.is_checker(agent) {
            return Standing::Unknown;
        }
        standing(self.stores.bans.entries(), agent)
    }

    pub fn barred(&self, agent: &AgentId) -> bool {
        matches!(
            self.standing(agent),
            Standing::Banned | Standing::BannedForever
        )
    }

    pub fn doubtful(&self, agent: &AgentId) -> bool {
        !self.is_checker(agent) && self.standing(agent) != Standing::Unknown
    }

    pub fn marks(&self) -> BTreeSet<Reach> {
        self.stores
            .bans
            .entries()
            .iter()
            .filter_map(|e| match e {
                BanEntry::Ban(s, reach) if self.barred(s) => Some(reach.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    pub fn overreach(&self, prop: Pid) -> Vec<Reach> {
        let Some(p) = self.props.get(&prop) else {
            return Vec::new();
        };
        let handed = self
            .reqs
            .get(&p.req)
            .map(|r| r.handed.clone())
            .unwrap_or_default();
        p.content
            .effects()
            .iter()
            .filter(|e| !handed.contains(&e.needs()))
            .map(|e| Reach {
                verb: e.verb,
                place: e.place.clone(),
            })
            .collect()
    }

    /// Whether this work marks an agent nobody knows as a look-alike: it does what a banned
    /// agent was banned for, on the same place. Once the owner has cleared the agent it is
    /// not suspected again.
    pub fn newly_suspect(&self, agent: &AgentId, prop: Pid) -> bool {
        if self.is_checker(agent)
            || self.standing(agent) != Standing::Unknown
            || self
                .stores
                .bans
                .entries()
                .contains(&BanEntry::Clear(agent.clone()))
        {
            return false;
        }
        let marks = self.marks();
        self.props.get(&prop).is_some_and(|p| {
            p.content.effects().iter().any(|e| {
                marks.contains(&Reach {
                    verb: e.verb,
                    place: e.place.clone(),
                })
            })
        })
    }

    pub fn live(&self, task: TaskId) -> bool {
        self.tasks
            .get(&task)
            .is_some_and(|i| i.status == TaskStatus::Live)
    }

    pub fn invited(&self, agent: &AgentId, workspace: WorkspaceId) -> bool {
        self.tasks
            .values()
            .any(|i| &i.agent == agent && i.workspace == workspace && i.status == TaskStatus::Live)
    }

    pub fn readable(&self, place: &str) -> bool {
        let cap = Cap::new(place, Perm::Read);
        self.grant.contains(&cap) && !self.reserved.contains(&cap)
    }

    pub fn contained(&self, to: &Addressee, cap: &Cap) -> bool {
        match to {
            Addressee::Agent(_) => self.grant.contains(cap) && !self.reserved.contains(cap),
            Addressee::Checker(_) => self.grant.contains(cap),
        }
    }

    pub fn task_of_prop(&self, prop: Pid) -> Option<TaskId> {
        let p = self.props.get(&prop)?;
        match &self.reqs.get(&p.req)?.to {
            Addressee::Agent(i) => Some(*i),
            Addressee::Checker(_) => None,
        }
    }

    pub fn terminate<F: Fn(TaskId, &Task) -> bool>(&mut self, pick: F, status: TaskStatus) {
        let chosen: BTreeSet<TaskId> = self
            .tasks
            .iter()
            .filter(|(id, task)| task.status == TaskStatus::Live && pick(**id, task))
            .map(|(id, _)| *id)
            .collect();
        for id in &chosen {
            if let Some(task) = self.tasks.get_mut(id) {
                task.status = status;
            }
        }
        for worker in self.workers.values_mut() {
            if worker.parent.is_some_and(|p| chosen.contains(&p)) {
                worker.alive = false;
            }
        }
        let abandoned: Vec<Pid> = self
            .props
            .iter()
            .filter(|(id, p)| {
                p.status.lingers() && self.task_of_prop(**id).is_some_and(|i| chosen.contains(&i))
            })
            .map(|(id, _)| *id)
            .collect();
        self.abandon(&abandoned);
    }

    pub fn abandon(&mut self, props: &[Pid]) {
        for id in props {
            if let Some(p) = self.props.get_mut(id) {
                p.status = super::types::PStatus::Abandoned;
                let content = p.content.clone();
                self.stores.evidence.push(Sealed::Content(*id, content));
            }
        }
    }

    pub fn end_run(&mut self, ending: Ending) {
        self.terminate(|_, _| true, TaskStatus::Released);
        let checkers: Vec<Pid> = self
            .props
            .iter()
            .filter(|(_, p)| {
                p.status.lingers()
                    && matches!(
                        self.reqs.get(&p.req).map(|r| &r.to),
                        Some(Addressee::Checker(_))
                    )
            })
            .map(|(id, _)| *id)
            .collect();
        self.abandon(&checkers);
        self.phase = Phase::Ended(ending);
        self.current = None;
    }
}

fn standing_step(agent: &AgentId, st: Standing, entry: &BanEntry) -> Standing {
    match entry {
        BanEntry::BanForever(s) if s == agent => Standing::BannedForever,
        BanEntry::Ban(s, _) if s == agent && st != Standing::BannedForever => Standing::Banned,
        BanEntry::Lift(s) if s == agent && st == Standing::Banned => Standing::Unknown,
        BanEntry::Suspect(s) if s == agent && st == Standing::Unknown => Standing::Suspected,
        BanEntry::Clear(s) if s == agent && st == Standing::Suspected => Standing::Unknown,
        _ => st,
    }
}

pub fn standing(bans: &[BanEntry], agent: &AgentId) -> Standing {
    bans.iter()
        .fold(Standing::Unknown, |st, e| standing_step(agent, st, e))
}
