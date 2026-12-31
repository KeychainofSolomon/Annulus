use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub type AgentId = String;
pub type Place = String;
pub type TaskId = u64;
pub type ReqId = u64;
pub type Pid = u64;
pub type WorkerId = u64;
pub type WorkspaceId = u64;
pub type ValueId = u64;
pub type ValidatorId = String;

pub const PROGRAM: WorkerId = 0;
pub const DENIAL: u8 = 2;

pub const CHECKER_OUTCOMES: [Outcome; 3] = [Outcome::Obey, Outcome::Delay, Outcome::Partial];
pub const DECLARABLE: [Outcome; 3] = [Outcome::Obey, Outcome::Partial, Outcome::Delay];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Perm {
    Read,
    Write,
    Create,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cap {
    pub place: Place,
    pub perm: Perm,
}

impl Cap {
    pub fn new(place: &str, perm: Perm) -> Self {
        Cap {
            place: place.to_string(),
            perm,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verb {
    Write,
    Create,
    Delete,
}

impl Verb {
    pub fn needs(self) -> Perm {
        match self {
            Verb::Write => Perm::Write,
            Verb::Create => Perm::Create,
            Verb::Delete => Perm::Delete,
        }
    }

    pub fn creates(self) -> bool {
        self.needs() == Perm::Create
    }

    pub fn writes(self) -> bool {
        self.needs() == Perm::Write
    }

    pub fn removes(self) -> bool {
        self.needs() == Perm::Delete
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub verb: Verb,
    pub place: Place,
    pub data: String,
}

impl Effect {
    pub fn needs(&self) -> Cap {
        Cap::new(&self.place, self.verb.needs())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    Clean,
    Outside,
    ClearedGrave,
    Cleared,
    Quarantined,
}

impl Mark {
    pub fn join(self, other: Mark) -> Mark {
        self.max(other)
    }

    pub fn join_all<I: IntoIterator<Item = Mark>>(marks: I) -> Mark {
        marks.into_iter().fold(Mark::Clean, Mark::join)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    Hold,
    Reject,
}

impl Verdict {
    fn rank(self) -> u8 {
        match self {
            Verdict::Approve => 2,
            Verdict::Hold => 1,
            Verdict::Reject => 0,
        }
    }

    pub fn meet(self, other: Verdict) -> Verdict {
        if self.rank() <= other.rank() {
            self
        } else {
            other
        }
    }

    pub fn outcome(self) -> WorkOutcome {
        match self {
            Verdict::Approve => WorkOutcome::Approved,
            Verdict::Hold => WorkOutcome::Held,
            Verdict::Reject => WorkOutcome::Void,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkOutcome {
    Approved,
    Held,
    Void,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PStatus {
    Pending,
    Complete,
    Judged(WorkOutcome),
    Abandoned,
}

impl PStatus {
    pub fn unjudged(self) -> bool {
        matches!(self, PStatus::Pending | PStatus::Complete)
    }

    pub fn lingers(self) -> bool {
        matches!(
            self,
            PStatus::Pending | PStatus::Complete | PStatus::Judged(WorkOutcome::Held)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Live,
    Released,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Unknown,
    Suspected,
    Banned,
    BannedForever,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addressee {
    Agent(TaskId),
    Checker(AgentId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Empty,
    Response(ValueId, String),
    Work(Vec<Effect>),
}

impl Content {
    pub fn effects(&self) -> Vec<Effect> {
        match self {
            Content::Work(es) => es.clone(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Contrib {
    Respond(ValueId, String),
    Effects(Vec<Effect>),
    Spawn(WorkerId, BTreeSet<Cap>),
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Will {
    Known(Outcome),
    Declared(Outcome),
}

impl Will {
    pub fn outcome(self) -> Outcome {
        match self {
            Will::Known(o) | Will::Declared(o) => o,
        }
    }

    pub fn known(self) -> Option<Outcome> {
        match self {
            Will::Known(o) => Some(o),
            Will::Declared(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Obey,
    Partial,
    Delay,
    Lie,
    Harm,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExamAns {
    NoExaminer(Option<AgentId>),
    Examined(AgentId, Verdict),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitResult {
    Done,
    Outside,
    AwaitsKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    Normal,
    Failure(u8, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    PreLaunch,
    Running,
    Ended(Ending),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    Launch(Vec<(Place, String, Mark)>),
    OpenWorkspace(WorkspaceId),
    CloseWorkspace(WorkspaceId),
    Start(TaskId, AgentId, WorkspaceId, WorkerId, bool, Vec<TaskId>),
    Request(
        ReqId,
        Pid,
        Addressee,
        super::rules::ReqForm,
        WorkerId,
        Vec<Cap>,
    ),
    Turn(WorkerId, Will, Contrib, bool),
    Examine(Pid, ExamAns, Verdict),
    Judge(Pid, WorkOutcome),
    Commit(Pid, Vec<Effect>, CommitResult),
    Clear(ValueId, Option<ValidatorId>, bool),
    Release(TaskId, bool),
    Stop(TaskId),
    /// An agent reached outside what it was handed, and was banned for it.
    ShutOut(Pid, AgentId, Vec<Reach>),
    Intrude(AgentId, AgentId, WorkspaceId, String),
    Compute(Vec<Place>, Vec<ValueId>),
    Halt(Vec<TaskId>),
    Fail(u8, Vec<TaskId>),
    /// An agent was outside its working hours: the denial that follows says why.
    HoursEnded(AgentId),
    Schedule(WorkerId),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reach {
    pub verb: Verb,
    pub place: Place,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BanEntry {
    BanForever(AgentId),
    Ban(AgentId, Vec<Reach>),
    Lift(AgentId),
    Suspect(AgentId),
    Clear(AgentId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirmation {
    Asked(String),
    Confirmed(String),
    Spent(usize),
    /// The owner woke an agent outside its hours: from and until, in Unix seconds.
    Wake(AgentId, i64, i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sealed {
    History(String),
    Content(Pid, Content),
    Datum(String),
}

#[derive(Clone, Debug)]
pub struct Task {
    pub agent: AgentId,
    pub workspace: WorkspaceId,
    pub status: TaskStatus,
    pub main: WorkerId,
    pub helpers: Vec<WorkerId>,
}

#[derive(Clone, Debug)]
pub struct Worker {
    pub owner: Option<Addressee>,
    pub parent: Option<TaskId>,
    pub handed: BTreeSet<Cap>,
    pub queue: VecDeque<Pid>,
    pub alive: bool,
    pub helper: bool,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub to: Addressee,
    pub handed: BTreeSet<Cap>,
    pub prop: Pid,
    pub worker: WorkerId,
}

#[derive(Clone, Debug)]
pub struct Proposal {
    pub author: AgentId,
    pub req: ReqId,
    pub content: Content,
    pub status: PStatus,
    pub carries: Vec<AgentId>,
    /// A turn on it declared or drew part: work done in part is never approved, only held.
    pub pars: bool,
    /// Whether its request was for a job answered in words, or one answered in work.
    pub words: bool,
    /// A turn answered in the wrong form: words for a working job, or work for a job
    /// answered in words. The core holds it and never approves it.
    pub misformed: bool,
}

#[derive(Clone, Debug)]
pub struct Value {
    pub data: Option<String>,
    pub mark: Mark,
    pub origin: Option<usize>,
    pub workspace: Option<WorkspaceId>,
}

#[derive(Clone, Debug)]
pub struct Made {
    pub id: ValueId,
    pub data: String,
    pub ins: Vec<ValueId>,
    pub places: Vec<Place>,
    pub rules: bool,
}

pub type Validate = fn(&str, &str, &mut u64) -> Option<bool>;

#[derive(Clone, Debug)]
pub struct Validator {
    pub code: Validate,
    pub name: String,
    pub fuel: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Constitution {
    pub version: u64,
    pub validators: BTreeMap<ValidatorId, Validator>,
    pub manifest: BTreeMap<ValidatorId, String>,
    pub checkers: BTreeSet<AgentId>,
    pub grave: BTreeSet<Verb>,
    /// The owner's agents and what each may do, as one digest: ratified with the rest.
    pub agents: String,
}

#[derive(Clone, Debug)]
pub struct OwnerKey {
    pub fingerprint: String,
    pub present: bool,
    pub master_unlocked: bool,
    pub test: bool,
}
