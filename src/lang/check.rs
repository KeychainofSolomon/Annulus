//! What can be found wrong with a program before it runs. The core checks everything
//! again while it runs: this only says it sooner.

use std::collections::{BTreeMap, BTreeSet};

use super::lexer::Pos;
use super::syntax::*;
use super::Error;
use crate::agents::Settings;
use crate::core::{Cap, Perm};
use crate::jobs::{self, Job};

pub const MAX_BUDGET: i64 = 1_000_000;

/// A program found sound, and what it asks the owner for.
#[derive(Clone, Debug)]
pub struct Checked {
    pub grant: BTreeSet<Cap>,
    pub budget: u64,
}

/// The type of a value. `bool` says whether an agent's words had a part in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum T {
    Number,
    Truth(bool),
    Text(bool),
    Nothing,
    Outcome,
    Task(&'static str),
    Proposal(&'static str),
    /// Something already reported.
    Unknown,
}

impl T {
    fn shown(self) -> &'static str {
        match self {
            T::Number => "a number",
            T::Truth(_) => "true or false",
            T::Text(_) => "text",
            T::Nothing => "NOTHING",
            T::Outcome => "an outcome",
            T::Task(_) => "a task",
            T::Proposal(_) => "a proposal",
            T::Unknown => "unknown",
        }
    }

    fn quarantined(self) -> bool {
        matches!(self, T::Truth(true) | T::Text(true))
    }
}

#[derive(Clone, Copy)]
struct Var {
    t: T,
    mutable: bool,
}

struct Checker<'a> {
    settings: &'a Settings,
    grant: BTreeSet<Cap>,
    scopes: Vec<BTreeMap<String, Var>>,
    workspaces: usize,
    errors: Vec<Error>,
}

pub fn check(program: &Program, settings: &Settings) -> Result<Checked, Vec<Error>> {
    let mut c = Checker {
        settings,
        grant: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        workspaces: 0,
        errors: Vec::new(),
    };
    let mut budget = None;
    for g in &program.grants {
        match g {
            Grant::File { place, perms, pos } => {
                if !crate::store::lawful_place(place) {
                    c.error(
                        "A1",
                        *pos,
                        format!("{place:?} is not a plain file name inside the working folder"),
                    );
                }
                c.grant.extend(perms.iter().map(|p| Cap::new(place, *p)));
            }
            Grant::Budget(n, pos) => {
                if budget.is_some() {
                    c.error("A2", *pos, "the budget is given twice".into());
                }
                if !(0..=MAX_BUDGET).contains(n) {
                    c.error("A2", *pos, format!("a budget is 0 to {MAX_BUDGET} tasks"));
                }
                budget = Some((*n).max(0) as u64);
            }
        }
    }
    c.stmts(&program.body);
    if c.errors.is_empty() {
        Ok(Checked {
            grant: c.grant,
            budget: budget.unwrap_or(0),
        })
    } else {
        c.errors.sort_by_key(|e| e.pos);
        Err(c.errors)
    }
}

fn name_of(perm: Perm) -> &'static str {
    match perm {
        Perm::Read => "read",
        Perm::Write => "write",
        Perm::Create => "create",
        Perm::Delete => "delete",
    }
}

impl Checker<'_> {
    fn error(&mut self, code: &'static str, pos: Pos, message: String) {
        self.errors.push(Error { code, pos, message });
    }

    fn wrong(&mut self, pos: Pos, wanted: &str, found: T) {
        if found != T::Unknown {
            self.error(
                "T1",
                pos,
                format!("this must be {wanted}, but it is {}", found.shown()),
            );
        }
    }

    fn stmts(&mut self, body: &[Stmt]) {
        body.iter().for_each(|s| self.stmt(s));
    }

    fn block(&mut self, body: &[Stmt], with: Option<(&str, T)>) {
        let mut scope = BTreeMap::new();
        if let Some((name, t)) = with {
            scope.insert(name.to_string(), Var { t, mutable: false });
        }
        self.scopes.push(scope);
        self.stmts(body);
        self.scopes.pop();
    }

    fn lookup(&mut self, name: &str, pos: Pos) -> Var {
        let found = self.scopes.iter().rev().find_map(|s| s.get(name)).copied();
        found.unwrap_or_else(|| {
            self.error("N1", pos, format!("there is nothing called {name} here"));
            Var {
                t: T::Unknown,
                mutable: true,
            }
        })
    }

    fn condition(&mut self, e: &Expr) {
        match self.expr(e) {
            T::Truth(false) | T::Unknown => {}
            T::Truth(true) => self.error(
                "Q1",
                e.pos(),
                "an agent's words would steer the program: clear them first".into(),
            ),
            t => self.wrong(e.pos(), "true or false", t),
        }
    }

    fn task(&mut self, e: &Expr) {
        match self.expr(e) {
            T::Task(_) => {}
            t => self.wrong(e.pos(), "a task", t),
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let {
                name,
                mutable,
                value,
                pos,
            } => {
                let t = self.expr(value);
                if self.scopes.iter().any(|s| s.contains_key(name)) {
                    self.error("N2", *pos, format!("{name} is already in use"));
                }
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        Var {
                            t,
                            mutable: *mutable,
                        },
                    );
                }
            }
            Stmt::Assign(name, value, pos) => {
                let t = self.expr(value);
                let var = self.lookup(name, *pos);
                if !var.mutable {
                    self.error(
                        "N3",
                        *pos,
                        format!("{name} cannot change: it was not made with LET MUTABLE"),
                    );
                }
                let same = match (var.t, t) {
                    (T::Unknown, _) | (_, T::Unknown) => true,
                    (T::Text(a), T::Text(b)) | (T::Truth(a), T::Truth(b)) => {
                        if b && !a {
                            self.error(
                                "Q2",
                                *pos,
                                format!("{name} began without an agent's words and cannot take them on: use another name"),
                            );
                        }
                        true
                    }
                    (a, b) => a == b,
                };
                if !same {
                    self.wrong(value.pos(), var.t.shown(), t);
                }
            }
            Stmt::Show(e, _) => {
                let t = self.expr(e);
                if matches!(t, T::Task(_) | T::Proposal(_)) {
                    self.wrong(e.pos(), "something to show", t);
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                self.condition(cond);
                self.block(then, None);
                self.block(otherwise, None);
            }
            Stmt::IfClear {
                value,
                name,
                then,
                otherwise,
                pos,
            } => {
                match self.expr(value) {
                    T::Text(_) | T::Unknown => {}
                    t => self.wrong(value.pos(), "an agent's words", t),
                }
                if self.scopes.iter().any(|s| s.contains_key(name)) {
                    self.error("N2", *pos, format!("{name} is already in use"));
                }
                self.block(then, Some((name, T::Text(false))));
                self.block(otherwise, None);
            }
            Stmt::While(cond, body, _) => {
                self.condition(cond);
                self.block(body, None);
            }
            Stmt::Workspace { body, .. } => {
                self.workspaces += 1;
                self.block(body, None);
                self.workspaces -= 1;
            }
            Stmt::Finish(e, _) | Stmt::Stop(e, _) => self.task(e),
            Stmt::Expr(e, pos) => {
                self.expr(e);
                if !matches!(
                    e,
                    Expr::Unary(Unary::Check, ..) | Expr::Ask(..) | Expr::Start { .. }
                ) {
                    self.error("T2", *pos, "this does nothing on its own".into());
                }
            }
        }
    }

    fn expr(&mut self, e: &Expr) -> T {
        match e {
            Expr::Number(..) => T::Number,
            Expr::Text(..) => T::Text(false),
            Expr::Truth(..) => T::Truth(false),
            Expr::Nothing(_) => T::Nothing,
            Expr::Outcome(..) => T::Outcome,
            Expr::Name(n, pos) => self.lookup(n, *pos).t,
            Expr::Binary(op, l, r, pos) => self.binary(*op, l, r, *pos),
            Expr::Unary(op, operand, _) => {
                let t = self.expr(operand);
                let pos = operand.pos();
                match (op, t) {
                    (_, T::Unknown) => T::Unknown,
                    (Unary::Neg, T::Number) => T::Number,
                    (Unary::Not, T::Truth(q)) => T::Truth(q),
                    (Unary::Check, T::Proposal(_)) => T::Outcome,
                    (Unary::Clear, T::Text(_)) => T::Text(false),
                    (Unary::Answer, T::Proposal(job)) => {
                        if jobs::job_named(job).is_some_and(Job::words) {
                            T::Text(true)
                        } else {
                            self.error(
                                "T1",
                                pos,
                                format!("the job {job} makes changes; it has no answer"),
                            );
                            T::Unknown
                        }
                    }
                    (op, t) => {
                        let wanted = match op {
                            Unary::Neg => "a number",
                            Unary::Not => "true or false",
                            Unary::Clear => "text",
                            _ => "a proposal",
                        };
                        self.wrong(pos, wanted, t);
                        T::Unknown
                    }
                }
            }
            Expr::Start { agent, job, pos } => self.start(agent, job, *pos),
            Expr::Ask(task, args, pos) => self.ask(task, args, *pos),
        }
    }

    fn start(&mut self, agent: &str, job: &str, pos: Pos) -> T {
        if self.workspaces == 0 {
            self.error(
                "A3",
                pos,
                "an agent is started only inside a WORKSPACE".into(),
            );
        }
        let settings = self.settings;
        match settings.agents.get(agent) {
            None => self.error(
                "A4",
                pos,
                format!("there is no agent {agent} in the settings"),
            ),
            Some(a) if jobs::job_named(job).is_some() && !a.jobs.contains(job) => self.error(
                "A4",
                pos,
                format!("{agent} is not allowed the job {job} in the settings"),
            ),
            _ => {}
        }
        match jobs::job_named(job) {
            Some(j) => T::Task(j.name),
            None => {
                self.error("A4", pos, format!("there is no job {job}"));
                T::Unknown
            }
        }
    }

    fn ask(&mut self, task: &str, args: &[Expr], pos: Pos) -> T {
        let types: Vec<T> = args.iter().map(|a| self.expr(a)).collect();
        for (a, t) in args.iter().zip(&types) {
            match t {
                T::Text(false) | T::Unknown => {}
                T::Text(true) => self.error(
                    "Q3",
                    a.pos(),
                    "an agent's words cannot choose a file or be passed to an agent: clear them first".into(),
                ),
                t => self.wrong(a.pos(), "text", *t),
            }
        }
        let job = match self.lookup(task, pos).t {
            T::Task(job) => job,
            t => {
                self.wrong(pos, "a task", t);
                return T::Unknown;
            }
        };
        let Some(job) = jobs::job_named(job) else {
            return T::Unknown;
        };
        let files = args.len().checked_sub(usize::from(job.question));
        let Some(files) = files.filter(|n| (job.files.0..=job.files.1).contains(n)) else {
            self.error(
                "A5",
                pos,
                format!("the job {} takes {}", job.name, job.shape),
            );
            return T::Proposal(job.name);
        };
        let places: Vec<String> = args[args.len() - files..]
            .iter()
            .filter_map(|a| match a {
                Expr::Text(s, _) => Some(s.clone()),
                _ => None,
            })
            .collect();
        if places.len() == files {
            self.covered(job, &places, pos);
        }
        T::Proposal(job.name)
    }

    /// Whether the grant covers a request whose files are written out in the program.
    fn covered(&mut self, job: &Job, places: &[String], pos: Pos) {
        let mut seen = BTreeSet::new();
        for p in places {
            if !seen.insert(crate::store::fold_place(p)) {
                self.error("A5", pos, format!("the file {p:?} is named twice"));
            }
        }
        let missing = |exists: bool| -> Vec<Cap> {
            jobs::handed(job, places, |_| exists, |c| self.grant.contains(c))
                .into_iter()
                .filter(|c| !self.grant.contains(c))
                .collect()
        };
        // the file to write may be there or not: only a run can tell which is needed
        let least = [missing(true), missing(false)]
            .into_iter()
            .min_by_key(Vec::len)
            .unwrap_or_default();
        for c in least {
            self.error(
                "A6",
                pos,
                format!(
                    "the GRANT does not give {} on {:?}",
                    name_of(c.perm),
                    c.place
                ),
            );
        }
        if job.name == "work" {
            for p in places {
                if !self.grant.iter().any(|c| c.place == *p) {
                    self.error("A6", pos, format!("the GRANT gives nothing on {p:?}"));
                }
            }
        }
    }

    fn binary(&mut self, op: Binary, l: &Expr, r: &Expr, pos: Pos) -> T {
        let (a, b) = (self.expr(l), self.expr(r));
        if a == T::Unknown || b == T::Unknown {
            return T::Unknown;
        }
        let q = a.quarantined() || b.quarantined();
        let same = match (a, b) {
            (T::Truth(_), T::Truth(_)) | (T::Text(_), T::Text(_)) => true,
            (T::Task(_) | T::Proposal(_), _) => false,
            _ => a == b,
        };
        match op {
            Binary::And | Binary::Or if matches!((a, b), (T::Truth(_), T::Truth(_))) => T::Truth(q),
            Binary::Eq | Binary::Ne if same => T::Truth(q),
            Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge
                if matches!((a, b), (T::Number, T::Number) | (T::Text(_), T::Text(_))) =>
            {
                T::Truth(q)
            }
            Binary::Add if matches!((a, b), (T::Text(_), T::Text(_))) => T::Text(q),
            Binary::Add | Binary::Sub | Binary::Mul | Binary::Div | Binary::Rem
                if (a, b) == (T::Number, T::Number) =>
            {
                T::Number
            }
            _ => {
                self.error(
                    "T1",
                    pos,
                    format!("{} and {} do not go together here", a.shown(), b.shown()),
                );
                T::Unknown
            }
        }
    }
}
