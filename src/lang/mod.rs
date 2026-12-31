//! The language owners write programs in (see `LANGUAGE.md`).

pub mod check;
pub mod json;
pub mod lexer;
pub mod parser;
pub mod run;
pub mod syntax;

use std::collections::BTreeMap;

use crate::agents::Settings;
use crate::core::{Mark, Place, Stores};
use crate::key::Key;
use lexer::Pos;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub pos: Pos,
    pub message: String,
}

impl Error {
    pub fn new(code: &'static str, pos: Pos, message: String) -> Self {
        Error { code, pos, message }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}: {}", self.pos, self.code, self.message)
    }
}

/// Deeply nested programs are bounded by the parser; this leaves room for all of them.
const STACK_BYTES: usize = 16 * 1024 * 1024;

fn on_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, work)
            .expect("a thread for the program")
            .join()
            .expect("the program's thread does not panic")
    })
}

fn sound(
    source: &str,
    settings: &Settings,
) -> Result<(syntax::Program, check::Checked), Vec<Error>> {
    let tokens = lexer::tokenize(source).map_err(|e| vec![e])?;
    let program = parser::parse(tokens).map_err(|e| vec![e])?;
    let checked = check::check(&program, settings)?;
    Ok((program, checked))
}

pub fn check_source(source: &str, settings: &Settings) -> Result<check::Checked, Vec<Error>> {
    on_stack(|| sound(source, settings).map(|(_, c)| c))
}

pub fn run_source(
    source: &str,
    settings: &Settings,
    key: Key,
    stores: Stores,
    world: BTreeMap<Place, (String, Mark)>,
    options: &run::Options,
) -> Result<run::Ended, Vec<Error>> {
    on_stack(|| {
        let (program, checked) = sound(source, settings)?;
        Ok(run::run(
            &program, &checked, settings, key, stores, world, options,
        ))
    })
}
