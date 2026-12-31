//! The lineage (`lineage`): the signed, hash-chained log of which keys are the owner's.
//!
//! It begins with the making (`MADE`), signed by both keys made together. After
//! that only two acts exist: a living key revokes another (`REVOKED`), or a living key
//! makes a new spare (`ADDED`, signed by both). Each act's signature covers the hash of
//! everything before it, so acts cannot be reordered, dropped from the middle or moved to
//! another lineage. A revoked key never lives again, and the last living key cannot be
//! revoked.

use crate::sha2::sha256;
use crate::{hex, verify, SigningKey};
use std::collections::BTreeSet;

pub const MAX_ACTS: usize = 4096;
const GENESIS: &str = "annulus-key-lineage";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Made {
        first: String,
        second: String,
        sig_first: String,
        sig_second: String,
    },
    Revoked {
        lost: String,
        by: String,
        sig: String,
    },
    Added {
        new_key: String,
        by: String,
        sig_by: String,
        sig_new: String,
    },
}

impl Act {
    fn body(&self) -> String {
        match self {
            Act::Made { first, second, .. } => format!("MADE|{first}|{second}"),
            Act::Revoked { lost, by, .. } => format!("REVOKED|{lost}|{by}"),
            Act::Added { new_key, by, .. } => format!("ADDED|{new_key}|{by}"),
        }
    }

    fn fields(&self) -> Vec<&str> {
        match self {
            Act::Made {
                first,
                second,
                sig_first,
                sig_second,
            } => vec!["MADE", first, second, sig_first, sig_second],
            Act::Revoked { lost, by, sig } => vec!["REVOKED", lost, by, sig],
            Act::Added {
                new_key,
                by,
                sig_by,
                sig_new,
            } => vec!["ADDED", new_key, by, sig_by, sig_new],
        }
    }

    fn parse(f: &[&str]) -> Result<Act, String> {
        let s = |x: &str| x.to_string();
        match f {
            ["MADE", a, b, sa, sb] => Ok(Act::Made {
                first: s(a),
                second: s(b),
                sig_first: s(sa),
                sig_second: s(sb),
            }),
            ["REVOKED", a, p, sg] => Ok(Act::Revoked {
                lost: s(a),
                by: s(p),
                sig: s(sg),
            }),
            ["ADDED", n, p, sp, sn] => Ok(Act::Added {
                new_key: s(n),
                by: s(p),
                sig_by: s(sp),
                sig_new: s(sn),
            }),
            _ => Err("an act of the lineage is malformed".into()),
        }
    }
}

fn message(prev: &str, body: &str) -> Vec<u8> {
    format!("annulus-key-lineage|1|{prev}|{body}").into_bytes()
}

fn link(prev: &str, line: &str) -> String {
    hex(&sha256(format!("{prev}|{line}").as_bytes()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lineage {
    acts: Vec<Act>,
    hashes: Vec<String>,
    live: BTreeSet<String>,
    ever: BTreeSet<String>,
    revoked: Vec<String>,
}

impl Lineage {
    fn empty() -> Lineage {
        Lineage {
            acts: Vec::new(),
            hashes: Vec::new(),
            live: BTreeSet::new(),
            ever: BTreeSet::new(),
            revoked: Vec::new(),
        }
    }

    fn head(&self) -> String {
        self.hashes
            .last()
            .cloned()
            .unwrap_or_else(|| hex(&sha256(GENESIS.as_bytes())))
    }

    /// Checks one act against the lineage so far and appends it.
    fn push(&mut self, act: Act) -> Result<(), String> {
        if self.acts.len() >= MAX_ACTS {
            return Err("the lineage is too long".into());
        }
        let prev = self.head();
        let msg = message(&prev, &act.body());
        match &act {
            Act::Made {
                first,
                second,
                sig_first,
                sig_second,
            } => {
                if !self.acts.is_empty() {
                    return Err("a lineage is begun only once".into());
                }
                if first == second {
                    return Err("a key and its spare must be two keys".into());
                }
                if !verify(first, &msg, sig_first) || !verify(second, &msg, sig_second) {
                    return Err("the making of the keys is not signed by both".into());
                }
                self.live.insert(first.clone());
                self.live.insert(second.clone());
                self.ever.insert(first.clone());
                self.ever.insert(second.clone());
            }
            Act::Revoked { lost, by, sig } => {
                if self.acts.is_empty() {
                    return Err("the lineage does not begin with the making".into());
                }
                if lost == by {
                    return Err("a key does not revoke itself".into());
                }
                if !self.live.contains(lost) {
                    return Err("only a living key can be revoked".into());
                }
                if !self.live.contains(by) {
                    return Err("a revocation must be made by a living key".into());
                }
                if !verify(by, &msg, sig) {
                    return Err("a revocation is not signed by the key that made it".into());
                }
                self.live.remove(lost);
                self.revoked.push(lost.clone());
            }
            Act::Added {
                new_key,
                by,
                sig_by,
                sig_new,
            } => {
                if self.acts.is_empty() {
                    return Err("the lineage does not begin with the making".into());
                }
                if self.ever.contains(new_key) {
                    return Err("a key enters the lineage only once".into());
                }
                if !self.live.contains(by) {
                    return Err("a new spare must be made by a living key".into());
                }
                if !verify(by, &msg, sig_by) || !verify(new_key, &msg, sig_new) {
                    return Err("a new spare is not signed by both keys".into());
                }
                self.live.insert(new_key.clone());
                self.ever.insert(new_key.clone());
            }
        }
        let line = act.fields().join("\t");
        self.hashes.push(link(&prev, &line));
        self.acts.push(act);
        Ok(())
    }

    /// Begins a lineage with the making of `first` and `second`.
    pub fn begin(first: &SigningKey, second: &SigningKey) -> Result<Lineage, String> {
        let mut s = Lineage::empty();
        let (a, b) = (first.public_key(), second.public_key());
        let msg = message(&s.head(), &format!("MADE|{a}|{b}"));
        s.push(Act::Made {
            sig_first: first.sign(&msg),
            sig_second: second.sign(&msg),
            first: a,
            second: b,
        })?;
        Ok(s)
    }

    /// `by` revokes the key whose fingerprint is `lost`.
    pub fn revoke(&mut self, lost: &str, by: &SigningKey) -> Result<(), String> {
        let p = by.public_key();
        let msg = message(&self.head(), &format!("REVOKED|{lost}|{p}"));
        self.push(Act::Revoked {
            lost: lost.to_string(),
            sig: by.sign(&msg),
            by: p,
        })
    }

    /// `by` brings the new key `new_key` into the lineage.
    pub fn add_spare(&mut self, new_key: &SigningKey, by: &SigningKey) -> Result<(), String> {
        let (n, p) = (new_key.public_key(), by.public_key());
        let msg = message(&self.head(), &format!("ADDED|{n}|{p}"));
        self.push(Act::Added {
            sig_by: by.sign(&msg),
            sig_new: new_key.sign(&msg),
            new_key: n,
            by: p,
        })
    }

    pub fn encode(&self) -> String {
        let mut out = String::new();
        for (act, hash) in self.acts.iter().zip(&self.hashes) {
            out.push_str(hash);
            out.push('\t');
            out.push_str(&act.fields().join("\t"));
            out.push('\n');
        }
        out
    }

    /// Reads a lineage and checks every act; any fault refuses the whole.
    pub fn decode(text: &str) -> Result<Lineage, String> {
        let mut s = Lineage::empty();
        for (n, line) in text.lines().enumerate() {
            let f: Vec<&str> = line.split('\t').collect();
            let (hash, rest) = f.split_first().ok_or("an empty line in the lineage")?;
            let act = Act::parse(rest).map_err(|e| format!("lineage, line {}: {e}", n + 1))?;
            s.push(act)
                .map_err(|e| format!("lineage, line {}: {e}", n + 1))?;
            if s.head() != *hash {
                return Err(format!(
                    "lineage, line {}: does not match its chain (tampered with)",
                    n + 1
                ));
            }
        }
        if s.acts.is_empty() {
            return Err("the lineage is empty".into());
        }
        Ok(s)
    }

    /// The hash of the making: the same for every key of one owner's lineage.
    pub fn origin(&self) -> &str {
        &self.hashes[0]
    }

    /// How many acts the lineage holds.
    pub fn length(&self) -> usize {
        self.acts.len()
    }

    /// The chain's hash after the first `n` acts, if the lineage has that many.
    pub fn head_at(&self, n: usize) -> Option<&str> {
        n.checked_sub(1)
            .and_then(|i| self.hashes.get(i))
            .map(String::as_str)
    }

    pub fn acts(&self) -> &[Act] {
        &self.acts
    }

    pub fn is_live(&self, fingerprint: &str) -> bool {
        self.live.contains(fingerprint)
    }

    pub fn is_revoked(&self, fingerprint: &str) -> bool {
        self.revoked.iter().any(|r| r == fingerprint)
    }

    pub fn live_keys(&self) -> Vec<String> {
        self.live.iter().cloned().collect()
    }

    pub fn revoked_keys(&self) -> &[String] {
        &self.revoked
    }

    /// Whether `self` is `other` with zero or more acts after it.
    pub fn continues(&self, other: &Lineage) -> bool {
        other.hashes.len() <= self.hashes.len() && self.hashes[..other.hashes.len()] == other.hashes
    }

    /// Of two copies of one lineage, the later one; refused if they have diverged.
    pub fn reconcile(a: &Lineage, b: &Lineage) -> Result<Lineage, String> {
        if a.origin() != b.origin() {
            return Err("these keys are not of one lineage".into());
        }
        if a.continues(b) {
            Ok(a.clone())
        } else if b.continues(a) {
            Ok(b.clone())
        } else {
            Err(
                "the two copies of the lineage have diverged: settle it with the remaining key"
                    .into(),
            )
        }
    }
}
