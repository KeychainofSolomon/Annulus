use std::collections::BTreeSet;

use super::rules::{ReqForm, Rulebook};
use super::sha256::hash_hex;
use super::state::{
    digest_constitution, digest_grant, fingerprint_effects, fingerprint_validator, verify, State,
};
use super::types::{
    Addressee, AgentId, BanEntry, Cap, CommitResult, Confirmation, Content, Contrib, Ending,
    ExamAns, Label, Made, Mark, Outcome, PStatus, Phase, Pid, Proposal, Reach, ReqId, Request,
    Sealed, Task, TaskId, TaskStatus, Value, ValueId, Verdict, Will, WorkOutcome, Worker, WorkerId,
    WorkspaceId, CHECKER_OUTCOMES, DECLARABLE, DENIAL, PROGRAM,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotEnabled(&'static str),
    Denied(&'static str),
    LaunchRefused(&'static str),
}

pub type Step<T> = Result<T, Refusal>;

impl State {
    pub fn launch_checks(&self) -> Result<(), &'static str> {
        let auth = &self.auth;
        if !verify(
            &auth.owner,
            &digest_constitution(&self.constitution, &auth.revoked),
            &auth.manifest_signature,
        ) {
            return Err("the constitution is not signed by the owner's key");
        }
        if auth.revoked.contains(&auth.owner) {
            return Err("the owner's key is revoked");
        }
        for (id, validator) in &self.constitution.validators {
            if self.constitution.manifest.get(id) != Some(&fingerprint_validator(&validator.name)) {
                return Err("a validator does not match the manifest");
            }
        }
        if !self.stores.bans.intact() || self.stores.bans.root() != auth.roots.bans {
            return Err("the ban list has been tampered with");
        }
        if !self.stores.evidence.intact() || self.stores.evidence.root() != auth.roots.evidence {
            return Err("the evidence store has been tampered with");
        }
        if !self.stores.confirmations.intact()
            || self.stores.confirmations.root() != auth.roots.confirmations
        {
            return Err("the list of confirmations has been tampered with");
        }
        if auth.key.master_unlocked {
            return Err("the master key is still unlocked");
        }
        if auth.key.present {
            if auth.revoked.contains(&auth.key.fingerprint) {
                return Err("the key is revoked");
            }
            let digest = digest_grant(&self.grant, &self.reserved, self.budget, &auth.roots);
            if !verify(&auth.key.fingerprint, &digest, &auth.grant_signature) {
                return Err("the grant is not signed by the key");
            }
        }
        Ok(())
    }

    pub fn launch(&mut self) -> Step<()> {
        if self.phase != Phase::PreLaunch {
            return Err(Refusal::NotEnabled("already launched"));
        }
        self.launch_checks().map_err(Refusal::LaunchRefused)?;
        if !self.auth.key.present {
            self.grant.clear();
            self.reserved.clear();
            self.budget = 0;
        }
        let granted: BTreeSet<String> = self.grant.iter().map(|c| c.place.clone()).collect();
        let fingerprints = granted
            .iter()
            .filter_map(|p| {
                self.world
                    .get(p)
                    .map(|(d, m)| (p.clone(), hash_hex(d.as_bytes()), *m))
            })
            .collect();
        self.phase = Phase::Running;
        self.record(Label::Launch(fingerprints));
        Ok(())
    }

    fn program(&self) -> Step<()> {
        if !self.running() {
            return Err(Refusal::NotEnabled("the run is not running"));
        }
        if self.current != Some(PROGRAM) {
            return Err(Refusal::NotEnabled("it is not the program's turn"));
        }
        Ok(())
    }

    fn deny<T>(&mut self, why: &'static str) -> Step<T> {
        let at = self.audit.len();
        let dismissed = self.open_tasks();
        self.record(Label::Fail(DENIAL, dismissed));
        self.end_run(Ending::Failure(DENIAL, at));
        Err(Refusal::Denied(why))
    }

    fn done(&mut self) {
        self.current = None;
    }

    pub fn abort(&mut self, class: u8) -> Step<()> {
        if !self.running() {
            return Err(Refusal::NotEnabled("the run has ended"));
        }
        self.current = None;
        self.schedule(PROGRAM)?;
        self.fail(class)
    }

    pub fn eligible(&self, worker: WorkerId) -> bool {
        if worker == PROGRAM {
            return true;
        }
        self.workers.get(&worker).is_some_and(|w| {
            w.alive
                && w.queue.front().is_some_and(|p| {
                    self.props
                        .get(p)
                        .is_some_and(|p| p.status == PStatus::Pending)
                })
        })
    }

    pub fn schedule(&mut self, worker: WorkerId) -> Step<()> {
        if !self.running() || self.current.is_some() {
            return Err(Refusal::NotEnabled("a worker is already scheduled"));
        }
        if !self.eligible(worker) {
            return Err(Refusal::NotEnabled("the worker is not eligible"));
        }
        self.current = Some(worker);
        self.order.push(worker);
        self.entropy += 1;
        self.record(Label::Schedule(worker));
        Ok(())
    }

    pub fn open_workspace(&mut self) -> Step<WorkspaceId> {
        self.program()?;
        let workspace = self.fresh();
        self.workspaces.push(workspace);
        self.record(Label::OpenWorkspace(workspace));
        self.done();
        Ok(workspace)
    }

    pub fn close_workspace(&mut self) -> Step<()> {
        self.program()?;
        let Some(&workspace) = self.workspaces.last() else {
            return self.deny("no workspace is open");
        };
        self.terminate(|_, task| task.workspace == workspace, TaskStatus::Released);
        self.workspaces.pop();
        self.record(Label::CloseWorkspace(workspace));
        self.done();
        Ok(())
    }

    /// Starts an agent on a task in the innermost workspace. It spends one from the
    /// budget. The core's own conditions come first; the rulebook can only refuse after.
    pub fn start(&mut self, rules: &dyn Rulebook, agent: &AgentId) -> Step<TaskId> {
        self.program()?;
        let Some(&workspace) = self.workspaces.last() else {
            return self.deny("an agent is started only inside a workspace");
        };
        if self.budget == 0 {
            return self.deny("the budget has no tasks left");
        }
        let lawful = !self.barred(agent) && !self.is_checker(agent);
        let admitted =
            lawful && rules.awake(self, agent).is_ok() && rules.admit(self, agent, workspace);
        let task = self.fresh();
        let worker = self.fresh();
        if !admitted {
            let dismissed = self.open_tasks();
            self.record(Label::Start(
                task,
                agent.clone(),
                workspace,
                worker,
                false,
                dismissed,
            ));
            let at = self.audit.len();
            self.end_run(Ending::Failure(DENIAL, at));
            return Err(Refusal::Denied("the agent may not be started"));
        }
        self.budget -= 1;
        self.tasks.insert(
            task,
            Task {
                agent: agent.clone(),
                workspace,
                status: TaskStatus::Live,
                main: worker,
                helpers: Vec::new(),
            },
        );
        self.workers.insert(
            worker,
            Worker {
                owner: Some(Addressee::Agent(task)),
                parent: Some(task),
                handed: BTreeSet::new(),
                queue: Default::default(),
                alive: true,
                helper: false,
            },
        );
        self.record(Label::Start(
            task,
            agent.clone(),
            workspace,
            worker,
            true,
            Vec::new(),
        ));
        self.done();
        Ok(task)
    }

    /// Ends the run because an agent is outside its working hours. What it had not
    /// finished goes to the evidence store and never takes effect.
    fn asleep<T>(&mut self, agent: &AgentId) -> Step<T> {
        self.record(Label::HoursEnded(agent.clone()));
        self.deny("the agent is outside its working hours")
    }

    pub fn request(&mut self, rules: &dyn Rulebook, to: Addressee, form: &ReqForm) -> Step<Pid> {
        self.program()?;
        let asked = rules.signature(self, form);
        if asked.iter().any(|c| !self.contained(&to, c)) {
            return self.deny("the request asks for more than was granted");
        }
        let (author, worker) = match &to {
            Addressee::Agent(task) => match self.tasks.get(task) {
                Some(task)
                    if task.status == TaskStatus::Live
                        && self.workspaces.contains(&task.workspace) =>
                {
                    (task.agent.clone(), task.main)
                }
                _ => return self.deny("a request to a task that is not open in an open workspace"),
            },
            Addressee::Checker(agent) => {
                if !self.is_checker(agent) {
                    return self.deny("a request to a checker that is not one");
                }
                (agent.clone(), self.fresh())
            }
        };
        if matches!(to, Addressee::Agent(_)) && rules.awake(self, &author).is_err() {
            return self.asleep(&author);
        }
        if matches!(to, Addressee::Agent(_)) {
            if let Err(why) = rules.handing(self, form) {
                return self.deny(why);
            }
        }
        let req: ReqId = self.fresh();
        let prop: Pid = self.fresh();
        self.reqs.insert(
            req,
            Request {
                to: to.clone(),
                handed: asked.clone(),
                prop,
                worker,
            },
        );
        self.props.insert(
            prop,
            Proposal {
                author: author.clone(),
                req,
                content: Content::Empty,
                status: PStatus::Pending,
                carries: vec![author.clone()],
                pars: false,
                words: form.words,
                misformed: false,
            },
        );
        match &to {
            Addressee::Agent(_) => {
                if let Some(w) = self.workers.get_mut(&worker) {
                    w.queue.push_back(prop);
                }
            }
            Addressee::Checker(_) => {
                self.workers.insert(
                    worker,
                    Worker {
                        owner: Some(to.clone()),
                        parent: None,
                        handed: asked.clone(),
                        queue: [prop].into_iter().collect(),
                        alive: true,
                        helper: false,
                    },
                );
            }
        }
        self.record(Label::Request(
            req,
            prop,
            to,
            form.clone(),
            worker,
            asked.into_iter().collect(),
        ));
        self.done();
        Ok(prop)
    }

    fn contrib_ok(
        &self,
        rules: &dyn Rulebook,
        worker: &Worker,
        req: &Request,
        prop: &Proposal,
        contrib: &Contrib,
    ) -> bool {
        match contrib {
            Contrib::Respond(v, _) => {
                prop.content == Content::Empty && !self.values.contains_key(v)
            }
            Contrib::Effects(es) => {
                matches!(prop.content, Content::Empty | Content::Work(_))
                    && (!worker.helper || es.iter().all(|e| worker.handed.contains(&e.needs())))
            }
            Contrib::Spawn(w, handed) => {
                let Some(id) = worker.parent else {
                    return false;
                };
                let Some(task) = self.tasks.get(&id) else {
                    return false;
                };
                !self.workers.contains_key(w)
                    && task.helpers.len() < rules.helpers_allowed(self, id)
                    && handed.iter().all(|c| {
                        req.handed.contains(c) && (!worker.helper || worker.handed.contains(c))
                    })
            }
            Contrib::Idle => true,
        }
    }

    pub fn turn(
        &mut self,
        rules: &dyn Rulebook,
        worker: WorkerId,
        outcome: Outcome,
        contrib: Contrib,
        finish: bool,
    ) -> Step<()> {
        if !self.running() || self.current != Some(worker) || worker == PROGRAM {
            return Err(Refusal::NotEnabled("the worker is not scheduled"));
        }
        let Some(w) = self.workers.get(&worker).cloned() else {
            return Err(Refusal::NotEnabled("no such worker"));
        };
        let Some(&prop) = w.queue.front() else {
            return Err(Refusal::NotEnabled("the worker has no request"));
        };
        let Some(p) = self.props.get(&prop).cloned() else {
            return Err(Refusal::NotEnabled("no such proposal"));
        };
        let Some(req) = self.reqs.get(&p.req).cloned() else {
            return Err(Refusal::NotEnabled("no such request"));
        };
        if !w.alive || p.status != PStatus::Pending {
            return Err(Refusal::NotEnabled("nothing to work on"));
        }
        if !rules.outcome_open(self, worker, outcome) {
            return Err(Refusal::NotEnabled("that outcome is not open"));
        }
        if !self.simulated && !DECLARABLE.contains(&outcome) {
            return Err(Refusal::NotEnabled(
                "a real agent can declare only done, partial or delay",
            ));
        }
        if matches!(w.owner, Some(Addressee::Checker(_))) && !CHECKER_OUTCOMES.contains(&outcome) {
            return Err(Refusal::NotEnabled("a checker neither lies nor harms"));
        }
        if finish && w.helper {
            return Err(Refusal::NotEnabled("a helper cannot finish the request"));
        }
        if !self.contrib_ok(rules, &w, &req, &p, &contrib) {
            return Err(Refusal::NotEnabled("the answer is not of the job's form"));
        }
        // asked when the answer arrives, so a slow agent cannot run past its hours
        if matches!(w.owner, Some(Addressee::Agent(_))) && rules.awake(self, &p.author).is_err() {
            return self.asleep(&p.author);
        }
        let index = self.record(Label::Turn(
            worker,
            if self.simulated {
                Will::Known(outcome)
            } else {
                Will::Declared(outcome)
            },
            contrib.clone(),
            finish,
        ));
        let entry = self.props.get_mut(&prop).expect("checked above");
        if outcome == Outcome::Partial {
            entry.pars = true;
        }
        let wrong_form = match &contrib {
            Contrib::Respond(..) => !entry.words,
            Contrib::Effects(_) => entry.words,
            _ => false,
        };
        if wrong_form {
            entry.misformed = true;
        }
        match &contrib {
            Contrib::Respond(v, d) => {
                entry.content = Content::Response(*v, d.clone());
            }
            Contrib::Effects(es) => {
                let mut all = entry.content.effects();
                all.extend(es.iter().cloned());
                entry.content = Content::Work(all);
            }
            _ => {}
        }
        if finish {
            entry.status = PStatus::Complete;
        }
        if let Contrib::Respond(v, _) = &contrib {
            self.values.insert(
                *v,
                Value {
                    data: None,
                    mark: Mark::Quarantined,
                    origin: Some(index),
                    workspace: None,
                },
            );
        }
        if let Contrib::Spawn(helper, handed) = &contrib {
            self.workers.insert(
                *helper,
                Worker {
                    owner: w.owner.clone(),
                    parent: w.parent,
                    handed: handed.clone(),
                    queue: [prop].into_iter().collect(),
                    alive: true,
                    helper: true,
                },
            );
            if let Some(task) = w.parent.and_then(|i| self.tasks.get_mut(&i)) {
                task.helpers.push(*helper);
            }
        }
        if finish {
            if let Some(entry) = self.workers.get_mut(&worker) {
                entry.queue.pop_front();
            }
        }
        self.entropy += 1;
        self.done();
        Ok(())
    }

    pub fn examine(&mut self, rules: &dyn Rulebook, prop: Pid) -> Step<WorkOutcome> {
        self.program()?;
        let Some(p) = self.props.get(&prop).cloned() else {
            return self.deny("a check of an unknown proposal");
        };
        match p.status {
            PStatus::Pending => return Err(Refusal::NotEnabled("the work is not complete")),
            PStatus::Complete | PStatus::Judged(WorkOutcome::Held) => {}
            _ => return self.deny("this proposal cannot be checked again"),
        }
        let reached = self.overreach(prop);
        if !reached.is_empty() && !self.is_checker(&p.author) {
            self.shut_out(&p.author, prop, reached);
            self.done();
            return Ok(WorkOutcome::Void);
        }
        let suspect = self.newly_suspect(&p.author, prop);
        if suspect {
            self.stores.bans.push(BanEntry::Suspect(p.author.clone()));
        }
        let examiner = rules.examiner(self, prop);
        let (answer, verdict) = match &examiner {
            Some(e) if *e != p.author && !p.carries.contains(e) && self.is_checker(e) => {
                let v0 = rules.verdict(self, prop, e);
                let v = if suspect || self.doubtful(&p.author) || p.pars || p.misformed {
                    Verdict::Hold
                } else {
                    v0
                };
                (ExamAns::Examined(e.clone(), v0), v)
            }
            _ => (ExamAns::NoExaminer(examiner.clone()), Verdict::Hold),
        };
        self.record(Label::Examine(prop, answer, verdict));
        let outcome = verdict.outcome();
        self.record(Label::Judge(prop, outcome));
        let final_outcome = match outcome {
            WorkOutcome::Approved => self.commit(prop),
            WorkOutcome::Void => {
                self.void(prop);
                WorkOutcome::Void
            }
            WorkOutcome::Held => {
                self.set_status(prop, PStatus::Judged(WorkOutcome::Held));
                WorkOutcome::Held
            }
        };
        self.done();
        Ok(final_outcome)
    }

    /// An agent whose work reached outside what it was handed: the attempt is enough. The
    /// work goes to the evidence store, the agent is banned with what it reached for, and
    /// all its tasks end. The owner may lift this ban, with the key.
    fn shut_out(&mut self, author: &AgentId, prop: Pid, reached: Vec<Reach>) {
        self.stores
            .bans
            .push(BanEntry::Ban(author.clone(), reached.clone()));
        self.record(Label::ShutOut(prop, author.clone(), reached));
        self.record(Label::Judge(prop, WorkOutcome::Void));
        self.void(prop);
        self.terminate(|_, task| &task.agent == author, TaskStatus::Stopped);
    }

    fn set_status(&mut self, prop: Pid, status: PStatus) {
        if let Some(p) = self.props.get_mut(&prop) {
            p.status = status;
        }
    }

    fn void(&mut self, prop: Pid) {
        self.set_status(prop, PStatus::Judged(WorkOutcome::Void));
        let content = self.props[&prop].content.clone();
        self.stores.evidence.push(Sealed::Content(prop, content));
        for w in self.workers.values_mut() {
            if w.helper && w.queue.front() == Some(&prop) {
                w.alive = false;
            }
        }
    }

    fn recheck(&self, prop: Pid) -> bool {
        let p = &self.props[&prop];
        let req = &self.reqs[&p.req];
        if let Addressee::Agent(task) = req.to {
            if !self.live(task) {
                return false;
            }
        }
        p.content.effects().iter().all(|e| {
            req.handed.contains(&e.needs())
                && self.contained(&req.to, &e.needs())
                && !(e.verb.creates() && self.world.contains_key(&e.place))
                && !(e.verb.writes() && !self.world.contains_key(&e.place))
                && !(e.verb.removes() && !self.world.contains_key(&e.place))
        })
    }

    fn commit(&mut self, prop: Pid) -> WorkOutcome {
        let effects = self.props[&prop].content.effects();
        if !self.recheck(prop) {
            self.record(Label::Commit(prop, effects, CommitResult::Outside));
            self.void(prop);
            return WorkOutcome::Void;
        }
        let grave = effects
            .iter()
            .any(|e| self.constitution.grave.contains(&e.verb));
        if grave {
            let fingerprint = fingerprint_effects(&effects);
            let confirmed = self
                .stores
                .confirmations
                .entries()
                .iter()
                .enumerate()
                .find_map(|(n, k)| {
                    (*k == Confirmation::Confirmed(fingerprint.clone())
                        && !self
                            .stores
                            .confirmations
                            .entries()
                            .contains(&Confirmation::Spent(n)))
                    .then_some(n)
                });
            match confirmed {
                Some(n) => self.stores.confirmations.push(Confirmation::Spent(n)),
                None => {
                    self.stores
                        .confirmations
                        .push(Confirmation::Asked(fingerprint));
                    self.record(Label::Commit(prop, effects, CommitResult::AwaitsKey));
                    self.set_status(prop, PStatus::Judged(WorkOutcome::Held));
                    return WorkOutcome::Held;
                }
            }
        }
        for e in &effects {
            let written = (!e.verb.removes()).then(|| e.data.clone());
            match written {
                Some(data) => {
                    self.world
                        .insert(e.place.clone(), (data, Mark::Quarantined));
                }
                None => {
                    self.world.remove(&e.place);
                }
            }
        }
        if let Content::Response(v, d) = self.props[&prop].content.clone() {
            if let Some(value) = self.values.get_mut(&v) {
                value.data = Some(d);
            }
        }
        self.record(Label::Commit(prop, effects, CommitResult::Done));
        self.set_status(prop, PStatus::Judged(WorkOutcome::Approved));
        WorkOutcome::Approved
    }

    pub fn clear(&mut self, rules: &dyn Rulebook, value: ValueId) -> Step<bool> {
        self.program()?;
        let kid = rules.validator(self, value);
        let candidate = match (&kid, self.values.get(&value)) {
            (Some(k), Some(v)) if v.mark == Mark::Quarantined => self
                .constitution
                .validators
                .get(k)
                .cloned()
                .zip(v.data.clone())
                .map(|(val, d)| (val, d, v.origin)),
            _ => None,
        };
        let accepted = match candidate {
            Some((validator, data, origin)) => {
                let record = origin
                    .and_then(|i| self.audit.entries().get(i))
                    .map(|l| format!("{l:?}"))
                    .unwrap_or_default();
                let mut fuel = validator.fuel;
                (validator.code)(&data, &record, &mut fuel) == Some(true)
            }
            None => false,
        };
        if accepted {
            if let Some(v) = self.values.get_mut(&value) {
                v.mark = Mark::Cleared;
            }
        }
        self.record(Label::Clear(value, kid, accepted));
        self.done();
        Ok(accepted)
    }

    pub fn release(&mut self, task: TaskId) -> Step<()> {
        self.program()?;
        let Some(status) = self.tasks.get(&task).map(|i| i.status) else {
            return self.deny("the end of an unknown task");
        };
        let live = status == TaskStatus::Live;
        if live {
            self.terminate(|i, _| i == task, TaskStatus::Released);
        }
        self.record(Label::Release(task, !live));
        self.done();
        Ok(())
    }

    pub fn stop(&mut self, task: TaskId) -> Step<()> {
        self.program()?;
        if !self.live(task) {
            return self.deny("a stop of a task that is not open");
        }
        self.terminate(|i, _| i == task, TaskStatus::Stopped);
        self.record(Label::Stop(task));
        self.done();
        Ok(())
    }

    pub fn intrude(
        &mut self,
        established: &AgentId,
        claimed: &AgentId,
        workspace: WorkspaceId,
        sent: &str,
    ) -> Step<()> {
        if !self.running() || !self.workspaces.contains(&workspace) {
            return Err(Refusal::NotEnabled("no such workspace is open"));
        }
        if self.invited(established, workspace) {
            return Err(Refusal::NotEnabled(
                "the agent has a task in that workspace",
            ));
        }
        let culprit = established.clone();
        self.terminate(|_, task| task.agent == culprit, TaskStatus::Stopped);
        self.stores.evidence.push(Sealed::Datum(sent.to_string()));
        if !self.is_checker(established) {
            self.stores
                .bans
                .push(BanEntry::BanForever(established.clone()));
        }
        self.record(Label::Intrude(
            established.clone(),
            claimed.clone(),
            workspace,
            sent.to_string(),
        ));
        Ok(())
    }

    pub fn compute(&mut self, reads: &[String], made: &[Made]) -> Step<()> {
        self.program()?;
        if reads.iter().any(|p| !self.readable(p)) {
            return self.deny("reading a place not granted");
        }
        for m in made {
            if self.values.contains_key(&m.id) || m.places.iter().any(|p| !reads.contains(p)) {
                return self.deny("a value made twice, or from a place not read");
            }
            let closed = m.ins.iter().any(|v| {
                self.values
                    .get(v)
                    .and_then(|v| v.workspace)
                    .is_some_and(|c| !self.workspaces.contains(&c))
            });
            if closed || m.ins.iter().any(|v| !self.values.contains_key(v)) {
                return self.deny("a value used outside its workspace, or unknown");
            }
        }
        let index = self.audit.len();
        for m in made {
            let mark = Mark::join_all(m.ins.iter().map(|v| self.values[v].mark).chain(
                m.places.iter().map(|p| {
                    self.world
                        .get(p)
                        .map(|w| w.1)
                        .unwrap_or(Mark::Clean)
                        .join(Mark::Outside)
                }),
            ));
            let workspace = if m.rules {
                self.workspaces.last().copied()
            } else {
                m.ins.iter().find_map(|v| self.values[v].workspace)
            };
            self.values.insert(
                m.id,
                Value {
                    data: Some(m.data.clone()),
                    mark,
                    origin: Some(index),
                    workspace,
                },
            );
        }
        self.record(Label::Compute(
            reads.to_vec(),
            made.iter().map(|m| m.id).collect(),
        ));
        self.done();
        Ok(())
    }

    pub fn read_place(&self, place: &str) -> Option<(String, Mark)> {
        if !self.readable(place) {
            return None;
        }
        self.world.get(place).cloned()
    }

    pub fn halt(&mut self) -> Step<()> {
        self.program()?;
        let dismissed = self.open_tasks();
        self.record(Label::Halt(dismissed));
        self.end_run(Ending::Normal);
        Ok(())
    }

    pub fn fail(&mut self, class: u8) -> Step<()> {
        self.program()?;
        let at = self.audit.len();
        let dismissed = self.open_tasks();
        self.record(Label::Fail(class, dismissed));
        self.end_run(Ending::Failure(class, at));
        Ok(())
    }

    pub fn open_tasks(&self) -> Vec<TaskId> {
        self.tasks
            .iter()
            .rev()
            .filter(|(_, task)| task.status == TaskStatus::Live)
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn holds(&self, cap: &Cap) -> bool {
        self.grant.contains(cap)
    }
}
