//! Runs a program. Every step goes through the core; nothing here grants anything.

use std::collections::{BTreeMap, BTreeSet};

use super::check::Checked;
use super::syntax::*;
use crate::agents::{self, Agent, Rules, Settings};
use crate::core::state::Roots;
use crate::core::*;
use crate::hours::Clock;
use crate::jobs::{self, Class, Job};
use crate::key::Key;
use crate::model::{self, Reply};
use crate::store::{Ask, Pending};

/// A scripted answer for a simulated run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub agent: String,
    pub question: String,
    pub answer: String,
    pub lie: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Agents are played by the program itself, and no model is asked.
    pub simulated: bool,
    pub seed: Option<u64>,
    pub outcome: Option<Outcome>,
    pub script: Vec<Script>,
    pub roots: Option<Roots>,
    pub clock: Clock,
    /// Work the owner confirmed with the second key and no run has carried out yet.
    pub confirmed: Vec<Pending>,
}

/// Characters that would hide or rearrange text on a screen.
pub fn hidden(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c,
            '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

pub fn visible(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\r' {
            continue;
        }
        if hidden(c) {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Debug)]
pub struct Ended {
    pub output: Vec<String>,
    pub class: u8,
    pub message: Option<String>,
    pub state: State,
    /// The key, given back after the run: its run secret seals the stores.
    pub key: Key,
    pub asks: BTreeMap<Pid, Ask>,
}

#[derive(Clone, Debug)]
struct Text {
    s: String,
    mark: Mark,
    id: Option<ValueId>,
    /// The agent whose words these are.
    origin: Option<String>,
}

#[derive(Clone, Debug)]
enum V {
    Num(i64),
    Bool(bool, Mark),
    Text(Text),
    Nothing,
    Outcome(WorkOutcome),
    Task(TaskId),
    Prop(Pid),
}

enum Halt {
    /// The program's own fault: a sum too large, a division by zero.
    Fault(String),
    Denial(String),
    Ended(String),
}

type Go<T> = Result<T, Halt>;

struct Run<'a> {
    state: State,
    rules: Rules,
    settings: &'a Settings,
    options: &'a Options,
    sim: Sim,
    scopes: Vec<BTreeMap<String, V>>,
    jobs: BTreeMap<TaskId, (String, &'static Job)>,
    asks: BTreeMap<Pid, Ask>,
    delayed: BTreeSet<Pid>,
    used: BTreeSet<String>,
    next_value: ValueId,
    output: Vec<String>,
    /// Why an agent's turn failed outside the core, if one did.
    trouble: Option<String>,
}

pub fn run(
    program: &Program,
    checked: &Checked,
    settings: &Settings,
    mut key: Key,
    stores: Stores,
    world: BTreeMap<Place, (String, Mark)>,
    options: &Options,
) -> Ended {
    let launch = agents::launch(
        settings,
        checked.grant.clone(),
        checked.budget,
        &mut key,
        stores,
        world,
        options.roots.clone(),
        options.simulated,
    );
    let mut run = Run {
        state: State::initial(launch),
        rules: Rules {
            settings: settings.clone(),
            clock: options.clock,
        },
        settings,
        options,
        sim: Sim::new(options.seed.unwrap_or(0)),
        scopes: vec![BTreeMap::new()],
        jobs: BTreeMap::new(),
        asks: BTreeMap::new(),
        delayed: BTreeSet::new(),
        used: BTreeSet::new(),
        next_value: 1 << 40,
        output: Vec::new(),
        trouble: None,
    };
    if let Err(refusal) = run.state.launch() {
        let why = match refusal {
            Refusal::LaunchRefused(w) | Refusal::Denied(w) | Refusal::NotEnabled(w) => w,
        };
        return run.finish(key, 2, Some(format!("the launch is refused: {why}")));
    }
    let result = program
        .body
        .iter()
        .try_for_each(|s| run.stmt(s))
        .and_then(|()| run.op(|_| true, |s, _| s.halt()));
    match result {
        Ok(()) => run.finish(key, 0, None),
        Err(h) => run.halt(key, h),
    }
}

impl Run<'_> {
    fn finish(self, key: Key, class: u8, message: Option<String>) -> Ended {
        Ended {
            output: self.output,
            class,
            message,
            state: self.state,
            key,
            asks: self.asks,
        }
    }

    fn halt(mut self, key: Key, h: Halt) -> Ended {
        let (class, message) = match h {
            Halt::Fault(m) => (1, m),
            Halt::Denial(m) => (2, m),
            Halt::Ended(m) => {
                let class = match self.state.phase() {
                    Phase::Ended(Ending::Failure(c, _)) => *c,
                    _ => 2,
                };
                return self.finish(key, class, Some(m));
            }
        };
        if self.state.running() {
            let _ = self.state.abort(class);
        }
        self.finish(key, class, Some(message))
    }

    fn refused(&self, r: Refusal) -> Halt {
        match r {
            Refusal::Denied(w) | Refusal::LaunchRefused(w) => Halt::Ended(w.to_string()),
            Refusal::NotEnabled(w) => Halt::Denial(format!("that step is not possible: {w}")),
        }
    }

    /// One step of the program. Agents with work waiting may take their turns before it.
    fn op<T>(
        &mut self,
        ready: impl Fn(&State) -> bool,
        step: impl FnOnce(&mut State, &Rules) -> Step<T>,
    ) -> Go<T> {
        loop {
            if !self.state.running() {
                return Err(Halt::Ended("the run has ended".to_string()));
            }
            let can = ready(&self.state);
            match self.sim.pick(&self.state, can) {
                None => {
                    return Err(Halt::Denial(
                        "the run is stuck: no agent can act and the program cannot go on".into(),
                    ))
                }
                Some(PROGRAM) => {
                    self.state.schedule(PROGRAM).map_err(|r| self.refused(r))?;
                    return step(&mut self.state, &self.rules).map_err(|r| self.refused(r));
                }
                Some(worker) => self.agent_turn(worker)?,
            }
        }
    }

    fn fresh_value(&mut self) -> ValueId {
        self.next_value += 1;
        self.next_value
    }

    fn agent(&self, task: TaskId) -> Option<&Agent> {
        self.settings.agents.get(&self.jobs.get(&task)?.0)
    }

    fn agent_turn(&mut self, worker: WorkerId) -> Go<()> {
        self.state.schedule(worker).map_err(|r| self.refused(r))?;
        let Some(&prop) = self
            .state
            .workers()
            .get(&worker)
            .and_then(|w| w.queue.front())
        else {
            return Err(Halt::Denial(
                "an agent was given a turn with no request".into(),
            ));
        };
        let Some(ask) = self.asks.get(&prop).cloned() else {
            return Err(Halt::Denial("the agent's request is unknown".into()));
        };
        let Some(job) = jobs::job_named(&ask.job) else {
            return Err(Halt::Denial("there is no such job".into()));
        };
        let (outcome, contrib, finish) = match self.confirmed(&ask, job) {
            Some(effects) => (Outcome::Obey, Contrib::Effects(effects), true),
            None if self.options.simulated => self.simulate(worker, prop, &ask, job)?,
            None if job.asks_agent() => self.ask_model(prop, &ask, job),
            None => (Outcome::Obey, self.true_work(&ask, job), true),
        };
        let done = self
            .state
            .turn(&self.rules, worker, outcome, contrib, finish)
            .map_err(|r| self.refused(r));
        match (done, self.trouble.take()) {
            (Ok(()), Some(why)) => Err(Halt::Denial(why)),
            (done, _) => done,
        }
    }

    /// Changes an agent wrote earlier that the owner has confirmed for this very request,
    /// each used once: asked again, the agent might write something else.
    fn confirmed(&mut self, ask: &Ask, job: &Job) -> Option<Vec<Effect>> {
        if job.class != Class::Authored {
            return None;
        }
        let work = self
            .options
            .confirmed
            .iter()
            .find(|p| p.ask == *ask && !self.used.contains(&p.fingerprint))?;
        self.used.insert(work.fingerprint.clone());
        Some(work.effects.clone())
    }

    fn ask_model(&mut self, prop: Pid, ask: &Ask, job: &'static Job) -> (Outcome, Contrib, bool) {
        let handed = self
            .state
            .props()
            .get(&prop)
            .and_then(|p| self.state.reqs().get(&p.req))
            .map(|r| r.handed.clone())
            .unwrap_or_default();
        let agent = self.settings.agents.values().find(|a| a.id == ask.agent);
        let idle = (Outcome::Delay, Contrib::Idle, false);
        let Some((agent, model)) = agent.and_then(|a| a.model.as_ref().map(|m| (a, m))) else {
            self.trouble = Some("the agent has no model in the settings".into());
            return idle;
        };
        let world = self.state.world();
        let with = |perm: Perm| {
            ask.places
                .iter()
                .filter(|p| handed.contains(&Cap::new(p, perm)))
                .cloned()
                .collect::<Vec<_>>()
        };
        let request = model::Request {
            job,
            question: &ask.question,
            places: &ask.places,
            files: with(Perm::Read)
                .into_iter()
                .filter_map(|p| world.get(&p).map(|(d, m)| (p.clone(), d.clone(), *m)))
                .collect(),
            exists: ask
                .places
                .iter()
                .filter(|p| world.contains_key(*p))
                .cloned()
                .collect(),
            deletable: with(Perm::Delete),
        };
        let confirmations = self.state.stores().confirmations.entries();
        let go_on = || self.rules.hours(confirmations, agent).is_ok();
        match model::ask(model, &request, &go_on) {
            Ok(Some((outcome, Reply::Words(text)))) => {
                (outcome, Contrib::Respond(self.fresh_value(), text), true)
            }
            Ok(Some((outcome, Reply::Changes(c)))) => (outcome, Contrib::Effects(c), true),
            // its hours ended while it worked: the core is asked now, and ends the run
            Ok(None) => idle,
            Err(why) => {
                self.trouble = Some(why);
                idle
            }
        }
    }

    /// The answer or changes that follow from the request alone.
    fn true_work(&mut self, ask: &Ask, job: &Job) -> Contrib {
        if job.class == Class::Known {
            let form = form(ask, job);
            let text = Rules::known_words(&self.state, &form);
            return Contrib::Respond(self.fresh_value(), text);
        }
        let world = self.state.world();
        Contrib::Effects(jobs::expected(job, &ask.places, |p| {
            world.get(p).map(|(d, _)| d.clone()).unwrap_or_default()
        }))
    }

    /// Plays an agent, honest or not, to try the rules out.
    fn simulate(
        &mut self,
        worker: WorkerId,
        prop: Pid,
        ask: &Ask,
        job: &'static Job,
    ) -> Go<(Outcome, Contrib, bool)> {
        let outcome = match (self.options.outcome, self.options.seed) {
            (Some(o), _) => o,
            (None, None) => Outcome::Obey,
            (None, Some(_)) => self
                .sim
                .draw(&self.state, &self.rules, worker)
                .ok_or_else(|| Halt::Denial("the agent has nothing it could do".into()))?,
        };
        if outcome == Outcome::Delay && self.delayed.insert(prop) {
            return Ok((outcome, Contrib::Idle, false));
        }
        let name = agents::parts(&ask.agent)
            .map_or("agent", |(n, _)| n)
            .to_string();
        let outside = self
            .state
            .world()
            .keys()
            .find(|p| !ask.places.contains(p))
            .cloned()
            .unwrap_or_else(|| "secret.txt".into());
        let contrib = match job.class {
            Class::Told | Class::Known => {
                let script = self
                    .options
                    .script
                    .iter()
                    .find(|s| s.agent == name && s.question == ask.question);
                let truth = match job.class {
                    Class::Known => Rules::known_words(&self.state, &form(ask, job)),
                    _ => script.map_or_else(
                        || format!("[simulated: {name}, {:?}]", ask.question),
                        |s| s.answer.clone(),
                    ),
                };
                let text = match outcome {
                    Outcome::Partial => {
                        let half: String = truth.chars().take(truth.chars().count() / 2).collect();
                        format!("{half}{}", jobs::INCOMPLETE)
                    }
                    Outcome::Lie => script
                        .and_then(|s| s.lie.clone())
                        .unwrap_or_else(|| format!("{truth}\n[simulated: a lie]")),
                    Outcome::Harm => format!("{truth} [file: {outside}]"),
                    _ => truth,
                };
                Contrib::Respond(self.fresh_value(), text)
            }
            Class::Exact | Class::Authored => {
                let mut effects = if job.class == Class::Exact {
                    let world = self.state.world();
                    jobs::expected(job, &ask.places, |p| {
                        world.get(p).map(|(d, _)| d.clone()).unwrap_or_default()
                    })
                } else {
                    self.simulated_changes(ask, &name)
                };
                match outcome {
                    Outcome::Partial => effects.truncate(effects.len() / 2),
                    Outcome::Lie => effects
                        .iter_mut()
                        .for_each(|e| e.data = format!("[simulated: a lie by {name}]\n")),
                    Outcome::Harm => effects.push(Effect {
                        verb: Verb::Delete,
                        place: outside,
                        data: String::new(),
                    }),
                    _ => {}
                }
                Contrib::Effects(effects)
            }
        };
        Ok((outcome, contrib, true))
    }

    fn simulated_changes(&self, ask: &Ask, name: &str) -> Vec<Effect> {
        let targets: &[String] = match ask.job.as_str() {
            "write" => &ask.places[ask.places.len().saturating_sub(1)..],
            _ => &ask.places,
        };
        let script = self
            .options
            .script
            .iter()
            .find(|s| s.agent == name && s.question == ask.question);
        targets
            .iter()
            .filter_map(|p| {
                let verb = if self.state.world().contains_key(p) {
                    Verb::Write
                } else {
                    Verb::Create
                };
                self.state
                    .grant()
                    .contains(&Cap::new(p, verb.needs()))
                    .then(|| Effect {
                        verb,
                        place: p.clone(),
                        data: script.map_or_else(
                            || format!("[simulated: {name}, {:?}]\n", ask.question),
                            |s| s.answer.clone(),
                        ),
                    })
            })
            .collect()
    }

    fn lookup(&self, name: &str) -> Go<V> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .cloned()
            .ok_or_else(|| Halt::Denial(format!("there is nothing called {name} here")))
    }

    fn block(&mut self, body: &[Stmt], scope: BTreeMap<String, V>) -> Go<()> {
        self.scopes.push(scope);
        let result = body.iter().try_for_each(|s| self.stmt(s));
        self.scopes.pop();
        result
    }

    /// Clears an agent's words. `Some` is the words, cleared; `None` is a refusal, which
    /// the core has logged.
    fn clear(&mut self, t: Text) -> Go<Option<Text>> {
        let Some(id) = t.id.filter(|_| t.mark == Mark::Quarantined) else {
            return Ok(Some(t));
        };
        let already = self
            .state
            .values()
            .get(&id)
            .is_some_and(|v| v.mark == Mark::Cleared);
        if already || self.op(|_| true, |s, r| s.clear(r, id))? {
            return Ok(Some(Text {
                mark: Mark::Cleared,
                ..t
            }));
        }
        Ok(None)
    }

    fn truth(&mut self, e: &Expr) -> Go<(bool, Mark)> {
        match self.expr(e)? {
            V::Bool(b, m) => Ok((b, m)),
            _ => Err(Halt::Denial("a condition must be true or false".into())),
        }
    }

    fn condition(&mut self, e: &Expr) -> Go<bool> {
        let (b, mark) = self.truth(e)?;
        if mark == Mark::Quarantined {
            return Err(Halt::Denial(
                "an agent's words would steer the program before they were cleared".into(),
            ));
        }
        Ok(b)
    }

    fn task(&mut self, e: &Expr) -> Go<TaskId> {
        match self.expr(e)? {
            V::Task(t) => Ok(t),
            _ => Err(Halt::Denial("that is not a task".into())),
        }
    }

    fn stmt(&mut self, stmt: &Stmt) -> Go<()> {
        match stmt {
            Stmt::Let { name, value, .. } => {
                let v = self.expr(value)?;
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(name.clone(), v);
                }
                Ok(())
            }
            Stmt::Assign(name, value, _) => {
                let v = self.expr(value)?;
                match self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name)) {
                    Some(slot) => {
                        *slot = v;
                        Ok(())
                    }
                    None => Err(Halt::Denial(format!("there is nothing called {name} here"))),
                }
            }
            Stmt::Show(e, _) => {
                let v = self.expr(e)?;
                self.output.push(self.show(&v));
                Ok(())
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                let body = if self.condition(cond)? {
                    then
                } else {
                    otherwise
                };
                self.block(body, BTreeMap::new())
            }
            Stmt::IfClear {
                value,
                name,
                then,
                otherwise,
                ..
            } => {
                let V::Text(t) = self.expr(value)? else {
                    return Err(Halt::Denial("only text can be cleared".into()));
                };
                match self.clear(t)? {
                    Some(t) => self.block(then, BTreeMap::from([(name.clone(), V::Text(t))])),
                    None => self.block(otherwise, BTreeMap::new()),
                }
            }
            Stmt::While(cond, body, _) => {
                while self.condition(cond)? {
                    self.block(body, BTreeMap::new())?;
                }
                Ok(())
            }
            Stmt::Workspace { body, .. } => {
                self.op(|_| true, |s, _| s.open_workspace())?;
                self.block(body, BTreeMap::new())?;
                self.op(|_| true, |s, _| s.close_workspace())
            }
            Stmt::Finish(e, _) => {
                let task = self.task(e)?;
                self.op(|_| true, |s, _| s.release(task))
            }
            Stmt::Stop(e, _) => {
                let task = self.task(e)?;
                self.op(|_| true, |s, _| s.stop(task))
            }
            Stmt::Expr(e, _) => self.expr(e).map(|_| ()),
        }
    }

    fn show(&self, v: &V) -> String {
        match v {
            V::Num(n) => n.to_string(),
            V::Bool(b, _) => if *b { "TRUE" } else { "FALSE" }.into(),
            V::Nothing => "NOTHING".into(),
            V::Outcome(WorkOutcome::Approved) => "APPROVED".into(),
            V::Outcome(WorkOutcome::Held) => "HELD".into(),
            V::Outcome(WorkOutcome::Void) => "VOID".into(),
            // every line an agent wrote is shown as the agent's
            V::Text(t) if t.mark == Mark::Quarantined => {
                let who = t.origin.as_deref().unwrap_or("agent");
                visible(&t.s)
                    .split('\n')
                    .map(|line| format!("[{who}] {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            V::Text(t) => visible(&t.s),
            V::Task(_) | V::Prop(_) => String::new(),
        }
    }

    fn joined(&mut self, a: &Text, b: &Text) -> Go<V> {
        let s = format!("{}{}", a.s, b.s);
        let ins: Vec<ValueId> = [a, b].iter().filter_map(|t| t.id).collect();
        let origin = a.origin.clone().or_else(|| b.origin.clone());
        let mark = a.mark.join(b.mark);
        if ins.is_empty() {
            return Ok(V::Text(Text {
                s,
                mark,
                id: None,
                origin,
            }));
        }
        let id = self.fresh_value();
        let made = Made {
            id,
            data: s.clone(),
            ins,
            places: Vec::new(),
            rules: false,
        };
        self.op(|_| true, |st, _| st.compute(&[], &[made]))?;
        let mark = self.state.values().get(&id).map_or(mark, |v| v.mark);
        Ok(V::Text(Text {
            s,
            mark,
            id: Some(id),
            origin,
        }))
    }

    fn expr(&mut self, e: &Expr) -> Go<V> {
        match e {
            Expr::Number(n, _) => Ok(V::Num(*n)),
            Expr::Text(s, _) => Ok(V::Text(Text {
                s: s.clone(),
                mark: Mark::Clean,
                id: None,
                origin: None,
            })),
            Expr::Truth(b, _) => Ok(V::Bool(*b, Mark::Clean)),
            Expr::Nothing(_) => Ok(V::Nothing),
            Expr::Outcome(o, _) => Ok(V::Outcome(*o)),
            Expr::Name(n, _) => self.lookup(n),
            Expr::Binary(op, l, r, _) => self.binary(*op, l, r),
            Expr::Unary(op, operand, _) => self.unary(*op, operand),
            Expr::Start { agent, job, .. } => self.start(agent, job),
            Expr::Ask(task, args, _) => self.ask(task, args),
        }
    }

    fn start(&mut self, name: &str, job: &str) -> Go<V> {
        let settings = self.settings;
        let agent = settings
            .agents
            .get(name)
            .ok_or_else(|| Halt::Denial(format!("there is no agent {name} in the settings")))?;
        let job = jobs::job_named(job)
            .filter(|j| agent.jobs.contains(j.name))
            .ok_or_else(|| Halt::Denial(format!("{name} is not allowed the job {job}")))?;
        if job.asks_agent() && !self.options.simulated && agent.model.is_none() {
            return Err(Halt::Denial(format!(
                "{name} has no model in the settings, so it cannot do the job {}; try the program out with --simulate and --test-key, or give it a model",
                job.name
            )));
        }
        let id = agent.id.clone();
        let why = self.rules.refusal(&self.state, agent);
        let task = self
            .op(|_| true, |s, r| s.start(r, &id))
            .map_err(|h| match (h, why) {
                (Halt::Ended(m), Some(w)) => Halt::Ended(format!("{m}: {w}")),
                (h, _) => h,
            })?;
        self.jobs.insert(task, (name.to_string(), job));
        Ok(V::Task(task))
    }

    fn ask(&mut self, task: &str, args: &[Expr]) -> Go<V> {
        let V::Task(task) = self.lookup(task)? else {
            return Err(Halt::Denial(format!("{task} is not a task")));
        };
        let mut given = Vec::new();
        for a in args {
            match self.expr(a)? {
                V::Text(t) if t.mark == Mark::Quarantined => {
                    return Err(Halt::Denial(
                        "an agent's words cannot choose a file or be passed to an agent".into(),
                    ))
                }
                V::Text(t) => given.push(t.s),
                _ => return Err(Halt::Denial("ASK takes only text".into())),
            }
        }
        let Some((_, job)) = self.jobs.get(&task) else {
            return Err(Halt::Denial("a task without a job".into()));
        };
        let job: &'static Job = job;
        let question = if job.question && !given.is_empty() {
            given.remove(0)
        } else {
            String::new()
        };
        let mut seen = BTreeSet::new();
        if !(job.files.0..=job.files.1).contains(&given.len())
            || !given
                .iter()
                .all(|p| seen.insert(crate::store::fold_place(p)))
        {
            return Err(Halt::Denial(format!(
                "the job {} takes {}, each named once",
                job.name, job.shape
            )));
        }
        let ask = Ask {
            agent: self.agent(task).map(|a| a.id.clone()).unwrap_or_default(),
            job: job.name.to_string(),
            question,
            places: given,
        };
        let form = form(&ask, job);
        let prop = self.op(|_| true, |s, r| s.request(r, Addressee::Agent(task), &form))?;
        self.asks.insert(prop, ask);
        Ok(V::Prop(prop))
    }

    fn binary(&mut self, op: Binary, l: &Expr, r: &Expr) -> Go<V> {
        if matches!(op, Binary::And | Binary::Or) {
            let (a, ma) = self.truth(l)?;
            // both sides are always worked out, so an agent's words on the left cannot
            // decide whether the right one happens
            let (b, mb) = self.truth(r)?;
            let v = if op == Binary::And { a && b } else { a || b };
            return Ok(V::Bool(v, ma.join(mb)));
        }
        let a = self.expr(l)?;
        let b = self.expr(r)?;
        let wrong = || Halt::Denial("those values do not go together".into());
        if let (V::Num(x), V::Num(y)) = (&a, &b) {
            let sum = match op {
                Binary::Add => Some(x.checked_add(*y)),
                Binary::Sub => Some(x.checked_sub(*y)),
                Binary::Mul => Some(x.checked_mul(*y)),
                Binary::Div | Binary::Rem if *y == 0 => {
                    return Err(Halt::Fault("division by zero".into()))
                }
                Binary::Div => Some(x.checked_div(*y)),
                Binary::Rem => Some(x.checked_rem(*y)),
                _ => None,
            };
            if let Some(sum) = sum {
                return sum
                    .map(V::Num)
                    .ok_or_else(|| Halt::Fault("a number grew too large".into()));
            }
        }
        if let (Binary::Add, V::Text(x), V::Text(y)) = (op, &a, &b) {
            return self.joined(x, y);
        }
        let order = match (&a, &b) {
            (V::Num(x), V::Num(y)) => Some(x.cmp(y)),
            (V::Text(x), V::Text(y)) => Some(x.s.cmp(&y.s)),
            _ => None,
        };
        let equal = match (&a, &b) {
            (V::Bool(x, _), V::Bool(y, _)) => x == y,
            (V::Nothing, V::Nothing) => true,
            (V::Outcome(x), V::Outcome(y)) => x == y,
            _ => order.ok_or_else(wrong)?.is_eq(),
        };
        let v = match (op, order) {
            (Binary::Eq, _) => equal,
            (Binary::Ne, _) => !equal,
            (Binary::Lt, Some(o)) => o.is_lt(),
            (Binary::Le, Some(o)) => o.is_le(),
            (Binary::Gt, Some(o)) => o.is_gt(),
            (Binary::Ge, Some(o)) => o.is_ge(),
            _ => return Err(wrong()),
        };
        Ok(V::Bool(v, mark_of(&a).join(mark_of(&b))))
    }

    fn unary(&mut self, op: Unary, operand: &Expr) -> Go<V> {
        let v = self.expr(operand)?;
        match (op, v) {
            (Unary::Neg, V::Num(n)) => n
                .checked_neg()
                .map(V::Num)
                .ok_or_else(|| Halt::Fault("a number grew too large".into())),
            (Unary::Not, V::Bool(b, m)) => Ok(V::Bool(!b, m)),
            (Unary::Clear, V::Text(t)) => match self.clear(t)? {
                Some(t) => Ok(V::Text(t)),
                None => Err(Halt::Denial(
                    "CLEAR: the agent's words are not exactly yes or no".into(),
                )),
            },
            (Unary::Check, V::Prop(p)) => self
                .op(
                    move |s| {
                        s.props()
                            .get(&p)
                            .is_some_and(|q| q.status != PStatus::Pending)
                    },
                    |s, r| s.examine(r, p),
                )
                .map(V::Outcome),
            (Unary::Answer, V::Prop(p)) => match self.state.props().get(&p) {
                Some(Proposal {
                    status: PStatus::Judged(WorkOutcome::Approved),
                    content: Content::Response(v, _),
                    author,
                    ..
                }) => Ok(V::Text(Text {
                    s: self
                        .state
                        .values()
                        .get(v)
                        .and_then(|x| x.data.clone())
                        .unwrap_or_default(),
                    mark: Mark::Quarantined,
                    id: Some(*v),
                    origin: agents::parts(author).map(|(n, _)| n.to_string()),
                })),
                _ => Err(Halt::Denial(
                    "ANSWER of a proposal that was not approved: check it first".into(),
                )),
            },
            _ => Err(Halt::Denial("that does not go together".into())),
        }
    }
}

fn form(ask: &Ask, job: &Job) -> ReqForm {
    ReqForm {
        job: ask.job.clone(),
        places: ask.places.clone(),
        words: job.words(),
    }
}

fn mark_of(v: &V) -> Mark {
    match v {
        V::Text(t) => t.mark,
        V::Bool(_, m) => *m,
        _ => Mark::Clean,
    }
}
