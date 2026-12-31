//! The jobs an agent can be started for. The list is closed: a job that is not here does
//! not exist, and work outside the declared job is an error.

use std::collections::BTreeSet;

use crate::core::{Cap, Effect, Perm, Verb};

/// What fills a job's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Words from the agent.
    Told,
    /// Words the core can work out itself, so the checker compares them exactly.
    Known,
    /// Changes the agent writes.
    Authored,
    /// Changes that follow from the request alone, so the checker compares them exactly.
    Exact,
}

#[derive(Clone, Copy, Debug)]
pub struct Job {
    pub name: &'static str,
    pub class: Class,
    /// Whether the request begins with a question or instruction.
    pub question: bool,
    /// The fewest and most files it takes.
    pub files: (usize, usize),
    /// How the files are given, for messages.
    pub shape: &'static str,
}

const ANY: usize = usize::MAX;

const fn job(
    name: &'static str,
    class: Class,
    question: bool,
    files: (usize, usize),
    shape: &'static str,
) -> Job {
    Job {
        name,
        class,
        question,
        files,
        shape,
    }
}

pub const JOBS: [Job; 10] = [
    job(
        "answer",
        Class::Told,
        true,
        (0, ANY),
        "a question, then files to read",
    ),
    job("facts", Class::Known, false, (1, ANY), "at least one file"),
    job("history", Class::Known, false, (0, 0), "nothing"),
    job(
        "write",
        Class::Authored,
        true,
        (1, ANY),
        "an instruction, files to read, then the one file to write",
    ),
    job(
        "work",
        Class::Authored,
        true,
        (1, ANY),
        "an instruction, then the files it may work on",
    ),
    job("create", Class::Exact, false, (1, ANY), "new files"),
    job(
        "copy",
        Class::Exact,
        false,
        (2, 2),
        "a file, then a new file",
    ),
    job(
        "move",
        Class::Exact,
        false,
        (2, 2),
        "a file, then a new file",
    ),
    job(
        "merge",
        Class::Exact,
        false,
        (2, ANY),
        "files to read, then the file to write",
    ),
    job("delete", Class::Exact, false, (1, ANY), "files"),
];

pub fn job_named(name: &str) -> Option<&'static Job> {
    JOBS.iter().find(|j| j.name == name)
}

impl Job {
    pub fn words(&self) -> bool {
        matches!(self.class, Class::Told | Class::Known)
    }

    /// Whether the agent's own words or changes answer it, so that a model is asked.
    pub fn asks_agent(&self) -> bool {
        matches!(self.class, Class::Told | Class::Authored)
    }
}

/// What a request for `job` on `places` hands over. `exists` tells whether a file is there
/// and `granted` what the owner granted on it: `work` hands over no more than that.
pub fn handed(
    job: &Job,
    places: &[String],
    exists: impl Fn(&str) -> bool,
    granted: impl Fn(&Cap) -> bool,
) -> BTreeSet<Cap> {
    let cap = |p: &String, perm| Cap::new(p, perm);
    let write = |p: &String| cap(p, if exists(p) { Perm::Write } else { Perm::Create });
    let last = places.last();
    let sources = &places[..places.len().saturating_sub(1)];
    match job.name {
        "answer" | "facts" | "history" => places.iter().map(|p| cap(p, Perm::Read)).collect(),
        "write" => sources
            .iter()
            .map(|p| cap(p, Perm::Read))
            .chain(last.map(write))
            .collect(),
        "work" => places
            .iter()
            .flat_map(|p| {
                [Perm::Read, Perm::Write, Perm::Create, Perm::Delete].map(|perm| cap(p, perm))
            })
            .filter(granted)
            .collect(),
        "create" => places.iter().map(|p| cap(p, Perm::Create)).collect(),
        "delete" => places.iter().map(|p| cap(p, Perm::Delete)).collect(),
        "copy" => sources
            .iter()
            .map(|p| cap(p, Perm::Read))
            .chain(last.map(|p| cap(p, Perm::Create)))
            .collect(),
        "move" => sources
            .iter()
            .flat_map(|p| [cap(p, Perm::Read), cap(p, Perm::Delete)])
            .chain(last.map(|p| cap(p, Perm::Create)))
            .collect(),
        "merge" => sources
            .iter()
            .map(|p| cap(p, Perm::Read))
            .chain(last.map(|p| cap(p, Perm::Write)))
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// What ends an answer or a file its author did not finish.
pub const INCOMPLETE: &str = " [...]";

pub fn facts(places: &[String], read: impl Fn(&str) -> Option<String>) -> String {
    places
        .iter()
        .map(|p| match read(p) {
            Some(d) => format!("{p}: {} bytes, {} lines", d.len(), d.lines().count()),
            None => format!("{p}: absent"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The files an answer cites, as `[file: name]`. Look-alike brackets and colons count.
pub fn cited(text: &str) -> Vec<String> {
    text.split(['[', '\u{ff3b}'])
        .skip(1)
        .filter_map(|rest| {
            let (inner, _) = rest.split_once([']', '\u{ff3d}']).unwrap_or((rest, ""));
            let inner = inner.replace(['\u{ff1a}', '\u{fe55}', '\u{a789}'], ":");
            let (word, place) = inner.split_once(':')?;
            let word: String = word.chars().filter(|c| !c.is_whitespace()).collect();
            matches!(word.to_lowercase().as_str(), "file" | "files")
                .then(|| place.trim().to_string())
        })
        .collect()
}

/// Files put one after another, each ending in a new line.
pub fn merge(sources: &[String]) -> String {
    let mut out = String::new();
    for s in sources {
        out.push_str(s);
        if !s.is_empty() && !s.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// What an exact job must change, worked out from the request alone.
pub fn expected(job: &Job, places: &[String], read: impl Fn(&str) -> String) -> Vec<Effect> {
    let effect = |verb, place: &String, data: String| Effect {
        verb,
        place: place.clone(),
        data,
    };
    match (job.name, places) {
        ("create", _) => places
            .iter()
            .map(|p| effect(Verb::Create, p, String::new()))
            .collect(),
        ("delete", _) => places
            .iter()
            .map(|p| effect(Verb::Delete, p, String::new()))
            .collect(),
        ("copy", [from, to]) => vec![effect(Verb::Create, to, read(from))],
        ("move", [from, to]) => vec![
            effect(Verb::Create, to, read(from)),
            effect(Verb::Delete, from, String::new()),
        ],
        ("merge", [sources @ .., target]) if !sources.is_empty() => {
            let texts: Vec<String> = sources.iter().map(|p| read(p)).collect();
            vec![effect(Verb::Write, target, merge(&texts))]
        }
        _ => Vec::new(),
    }
}
