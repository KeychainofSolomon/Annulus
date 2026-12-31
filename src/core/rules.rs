use std::collections::BTreeSet;

use super::state::State;
use super::types::{
    AgentId, Cap, Outcome, Pid, TaskId, ValidatorId, ValueId, Verdict, WorkerId, WorkspaceId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReqForm {
    pub job: String,
    pub places: Vec<String>,
    /// Whether the job is answered in words. Fixed by the language, not by the rulebook.
    pub words: bool,
}

/// What the rulebook supplies. Every answer can refuse, hold or bound; none can grant.
pub trait Rulebook {
    /// Whether an agent may function now (its working hours). Asked at every start,
    /// request and turn; `Err` says why not.
    fn awake(&self, state: &State, agent: &AgentId) -> Result<(), String>;
    fn admit(&self, state: &State, agent: &AgentId, workspace: WorkspaceId) -> bool;
    fn signature(&self, state: &State, form: &ReqForm) -> BTreeSet<Cap>;
    /// Whether what a request would hand over may reach the agent; `Err` says why not.
    fn handing(&self, state: &State, form: &ReqForm) -> Result<(), &'static str>;
    fn examiner(&self, state: &State, prop: Pid) -> Option<AgentId>;
    fn verdict(&self, state: &State, prop: Pid, examiner: &AgentId) -> Verdict;
    fn helpers_allowed(&self, state: &State, task: TaskId) -> usize;
    fn outcome_open(&self, state: &State, worker: WorkerId, outcome: Outcome) -> bool;
    fn validator(&self, state: &State, value: ValueId) -> Option<ValidatorId>;
}
