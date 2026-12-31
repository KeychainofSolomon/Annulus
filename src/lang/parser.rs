//! From words to a program. Anything not listed here is an error.

use super::lexer::{Kind, Pos, Token};
use super::syntax::*;
use super::Error;
use crate::core::{Perm, WorkOutcome};

pub const MAX_DEPTH: usize = 128;

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

type Parse<T> = Result<T, Error>;

pub fn parse(tokens: Vec<Token>) -> Parse<Program> {
    let mut p = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    let mut grants = Vec::new();
    if p.word("GRANT") {
        p.punct('{')?;
        while !p.eat('}') {
            grants.push(p.grant()?);
        }
    }
    let mut body = Vec::new();
    while p.kind() != &Kind::End {
        body.push(p.stmt()?);
    }
    Ok(Program { grants, body })
}

impl Parser {
    fn kind(&self) -> &Kind {
        &self.tokens[self.at].kind
    }

    fn pos(&self) -> Pos {
        self.tokens[self.at].pos
    }

    fn next(&mut self) -> Kind {
        let kind = self.tokens[self.at].kind.clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        kind
    }

    fn error<T>(&self, wanted: &str) -> Parse<T> {
        Err(Error::new(
            "P1",
            self.pos(),
            format!("expected {wanted}, found {}", self.kind().shown()),
        ))
    }

    fn word(&mut self, word: &str) -> bool {
        let found = matches!(self.kind(), Kind::Keyword(k) if *k == word);
        if found {
            self.next();
        }
        found
    }

    fn need(&mut self, word: &str) -> Parse<()> {
        if self.word(word) {
            Ok(())
        } else {
            self.error(word)
        }
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.kind() == &Kind::Punctuation(c);
        if found {
            self.next();
        }
        found
    }

    fn punct(&mut self, c: char) -> Parse<()> {
        if self.eat(c) {
            Ok(())
        } else {
            self.error(&format!("{c:?}"))
        }
    }

    fn operator(&mut self, op: &str) -> bool {
        let found = matches!(self.kind(), Kind::Operator(o) if *o == op);
        if found {
            self.next();
        }
        found
    }

    fn name(&mut self, what: &str) -> Parse<String> {
        match self.kind().clone() {
            Kind::Identifier(s) => {
                self.next();
                Ok(s)
            }
            _ => self.error(what),
        }
    }

    fn text(&mut self, what: &str) -> Parse<String> {
        match self.kind().clone() {
            Kind::Text(s) => {
                self.next();
                Ok(s)
            }
            _ => self.error(what),
        }
    }

    fn grant(&mut self) -> Parse<Grant> {
        let pos = self.pos();
        match self.name("file or budget")?.as_str() {
            "file" => {
                let place = self.text("a file name in quotes")?;
                let mut perms = Vec::new();
                loop {
                    let at = self.pos();
                    perms.push(match self.name("read, write, create or delete")?.as_str() {
                        "read" => Perm::Read,
                        "write" => Perm::Write,
                        "create" => Perm::Create,
                        "delete" => Perm::Delete,
                        other => {
                            return Err(Error::new(
                                "P1",
                                at,
                                format!("expected read, write, create or delete, found {other}"),
                            ))
                        }
                    });
                    if !self.eat(',') {
                        break;
                    }
                }
                self.punct(';')?;
                Ok(Grant::File { place, perms, pos })
            }
            "budget" => {
                let Kind::Integer(n) = self.kind().clone() else {
                    return self.error("a number of tasks");
                };
                self.next();
                self.punct(';')?;
                Ok(Grant::Budget(n, pos))
            }
            other => Err(Error::new(
                "P1",
                pos,
                format!("a grant is a file or a budget, not {other}"),
            )),
        }
    }

    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Parse<T>) -> Parse<T> {
        if self.depth >= MAX_DEPTH {
            return Err(Error::new(
                "P2",
                self.pos(),
                format!("nested more than {MAX_DEPTH} deep"),
            ));
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn block(&mut self) -> Parse<Vec<Stmt>> {
        self.punct('{')?;
        self.deeper(|p| {
            let mut body = Vec::new();
            while !p.eat('}') {
                body.push(p.stmt()?);
            }
            Ok(body)
        })
    }

    fn end<T>(&mut self, stmt: T) -> Parse<T> {
        self.punct(';')?;
        Ok(stmt)
    }

    fn stmt(&mut self) -> Parse<Stmt> {
        let pos = self.pos();
        if self.word("LET") {
            let mutable = self.word("MUTABLE");
            let name = self.name("a name")?;
            if !self.operator("=") {
                return self.error("=");
            }
            let value = self.expr()?;
            return self.end(Stmt::Let {
                name,
                mutable,
                value,
                pos,
            });
        }
        if self.word("SHOW") {
            let e = self.expr()?;
            return self.end(Stmt::Show(e, pos));
        }
        if self.word("IF") {
            return self.deeper(|p| p.branch(pos));
        }
        if self.word("WHILE") {
            let cond = self.expr()?;
            return Ok(Stmt::While(cond, self.block()?, pos));
        }
        if self.word("WORKSPACE") {
            self.punct('{')?;
            self.need("PURPOSE")?;
            let purpose = self.text("the purpose, in quotes")?;
            self.punct(';')?;
            let body = self.deeper(|p| {
                let mut body = Vec::new();
                while !p.eat('}') {
                    body.push(p.stmt()?);
                }
                Ok(body)
            })?;
            return Ok(Stmt::Workspace { purpose, body, pos });
        }
        if self.word("FINISH") {
            let e = self.expr()?;
            return self.end(Stmt::Finish(e, pos));
        }
        if self.word("STOP") {
            let e = self.expr()?;
            return self.end(Stmt::Stop(e, pos));
        }
        let e = self.expr()?;
        if self.operator("=") {
            let Expr::Name(name, _) = e else {
                return Err(Error::new("P1", pos, "only a name can be changed".into()));
            };
            let value = self.expr()?;
            return self.end(Stmt::Assign(name, value, pos));
        }
        self.end(Stmt::Expr(e, pos))
    }

    fn branch(&mut self, pos: Pos) -> Parse<Stmt> {
        if self.word("CLEAR") {
            let value = self.unary()?;
            self.need("AS")?;
            let name = self.name("a name")?;
            let then = self.block()?;
            self.need("ELSE")?;
            let otherwise = self.block()?;
            return Ok(Stmt::IfClear {
                value,
                name,
                then,
                otherwise,
                pos,
            });
        }
        let cond = self.expr()?;
        let then = self.block()?;
        let mut otherwise = Vec::new();
        if self.word("ELSE") {
            let at = self.pos();
            otherwise = if self.word("IF") {
                vec![self.deeper(|p| p.branch(at))?]
            } else {
                self.block()?
            };
        }
        Ok(Stmt::If {
            cond,
            then,
            otherwise,
            pos,
        })
    }

    fn expr(&mut self) -> Parse<Expr> {
        self.deeper(|p| p.level(0))
    }

    fn level(&mut self, level: usize) -> Parse<Expr> {
        const WORDS: [(&str, Binary); 2] = [("OR", Binary::Or), ("AND", Binary::And)];
        const COMPARE: &[(&str, Binary)] = &[
            ("==", Binary::Eq),
            ("!=", Binary::Ne),
            ("<=", Binary::Le),
            (">=", Binary::Ge),
            ("<", Binary::Lt),
            (">", Binary::Gt),
        ];
        const SUM: &[(&str, Binary)] = &[("+", Binary::Add), ("-", Binary::Sub)];
        const PRODUCT: &[(&str, Binary)] =
            &[("*", Binary::Mul), ("/", Binary::Div), ("%", Binary::Rem)];
        if level == 5 {
            return self.unary();
        }
        let mut left = self.level(level + 1)?;
        let mut length = 0usize;
        loop {
            let pos = self.pos();
            let op = match level {
                0 | 1 => self.word(WORDS[level].0).then_some(WORDS[level].1),
                2 => COMPARE.iter().find(|(o, _)| self.operator(o)).map(|x| x.1),
                3 => SUM.iter().find(|(o, _)| self.operator(o)).map(|x| x.1),
                _ => PRODUCT.iter().find(|(o, _)| self.operator(o)).map(|x| x.1),
            };
            let Some(op) = op else {
                return Ok(left);
            };
            length += 1;
            if length > MAX_DEPTH {
                return Err(Error::new("P2", pos, "too long an expression".into()));
            }
            let right = self.level(level + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right), pos);
            if level == 2 {
                // a comparison does not chain
                return Ok(left);
            }
        }
    }

    fn unary(&mut self) -> Parse<Expr> {
        let pos = self.pos();
        for (word, op) in [
            ("NOT", Unary::Not),
            ("CHECK", Unary::Check),
            ("ANSWER", Unary::Answer),
            ("CLEAR", Unary::Clear),
        ] {
            if self.word(word) {
                let e = self.deeper(|p| p.unary())?;
                return Ok(Expr::Unary(op, Box::new(e), pos));
            }
        }
        if self.operator("-") {
            let e = self.deeper(|p| p.unary())?;
            return Ok(Expr::Unary(Unary::Neg, Box::new(e), pos));
        }
        self.atom()
    }

    fn atom(&mut self) -> Parse<Expr> {
        let pos = self.pos();
        match self.kind().clone() {
            Kind::Integer(n) => {
                self.next();
                Ok(Expr::Number(n, pos))
            }
            Kind::Text(s) => {
                self.next();
                Ok(Expr::Text(s, pos))
            }
            Kind::Identifier(s) => {
                self.next();
                Ok(Expr::Name(s, pos))
            }
            Kind::Punctuation('(') => {
                self.next();
                let e = self.expr()?;
                self.punct(')')?;
                Ok(e)
            }
            Kind::Keyword(k) => {
                let e = match k {
                    "TRUE" => Expr::Truth(true, pos),
                    "FALSE" => Expr::Truth(false, pos),
                    "NOTHING" => Expr::Nothing(pos),
                    "APPROVED" => Expr::Outcome(WorkOutcome::Approved, pos),
                    "HELD" => Expr::Outcome(WorkOutcome::Held, pos),
                    "VOID" => Expr::Outcome(WorkOutcome::Void, pos),
                    "START" => {
                        self.next();
                        let agent = self.name("the name of an agent")?;
                        self.need("FOR")?;
                        let job = self.name("the name of a job")?;
                        return Ok(Expr::Start { agent, job, pos });
                    }
                    "ASK" => {
                        self.next();
                        let task = self.name("the name of a task")?;
                        self.punct('(')?;
                        let mut args = Vec::new();
                        if !self.eat(')') {
                            loop {
                                args.push(self.expr()?);
                                if self.eat(')') {
                                    break;
                                }
                                self.punct(',')?;
                            }
                        }
                        return Ok(Expr::Ask(task, args, pos));
                    }
                    _ => return self.error("a value"),
                };
                self.next();
                Ok(e)
            }
            _ => self.error("a value"),
        }
    }
}
