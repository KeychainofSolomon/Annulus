//! What a program is made of, once parsed.

use super::lexer::Pos;
use crate::core::{Perm, WorkOutcome};

#[derive(Clone, Debug)]
pub struct Program {
    pub grants: Vec<Grant>,
    pub body: Vec<Stmt>,
}

/// One line of the `GRANT` block.
#[derive(Clone, Debug)]
pub enum Grant {
    File {
        place: String,
        perms: Vec<Perm>,
        pos: Pos,
    },
    Budget(i64, Pos),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let {
        name: String,
        mutable: bool,
        value: Expr,
        pos: Pos,
    },
    Assign(String, Expr, Pos),
    Show(Expr, Pos),
    If {
        cond: Expr,
        then: Vec<Stmt>,
        otherwise: Vec<Stmt>,
        pos: Pos,
    },
    IfClear {
        value: Expr,
        name: String,
        then: Vec<Stmt>,
        otherwise: Vec<Stmt>,
        pos: Pos,
    },
    While(Expr, Vec<Stmt>, Pos),
    Workspace {
        purpose: String,
        body: Vec<Stmt>,
        pos: Pos,
    },
    Finish(Expr, Pos),
    Stop(Expr, Pos),
    Expr(Expr, Pos),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unary {
    Neg,
    Not,
    Check,
    Answer,
    Clear,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Number(i64, Pos),
    Text(String, Pos),
    Truth(bool, Pos),
    Nothing(Pos),
    Outcome(WorkOutcome, Pos),
    Name(String, Pos),
    Binary(Binary, Box<Expr>, Box<Expr>, Pos),
    Unary(Unary, Box<Expr>, Pos),
    Start {
        agent: String,
        job: String,
        pos: Pos,
    },
    Ask(String, Vec<Expr>, Pos),
}

impl Expr {
    pub fn pos(&self) -> Pos {
        match self {
            Expr::Number(_, p)
            | Expr::Text(_, p)
            | Expr::Truth(_, p)
            | Expr::Nothing(p)
            | Expr::Outcome(_, p)
            | Expr::Name(_, p)
            | Expr::Binary(_, _, _, p)
            | Expr::Unary(_, _, p)
            | Expr::Start { pos: p, .. }
            | Expr::Ask(_, _, p) => *p,
        }
    }
}
