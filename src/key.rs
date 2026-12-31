//! The owner's key as a run holds it.
//!
//! - The **main** secret is opened only for acts outside a run: to sign the grant at
//!   launch, to approve the constitution, to confirm a grave action, to adopt a store. The
//!   core refuses to launch while it is still held.
//! - The **run** secret is held for the run, and seals the stores and the log afterwards.
//!
//! The **test key** uses the same signatures with secrets anyone can compute. Every log it
//! signs says so, and a store kept by a real key refuses it.

use std::ops::Deref;
use std::path::PathBuf;

use annulus_key::{Lineage, Secret, SigningKey, Status, StickKey};

use crate::core::sha256::digest as hash;
use crate::core::OwnerKey;

/// Every message Annulus signs is a digest inside this frame, so that no signature made
/// for Annulus means anything to the key's own lineage, and the reverse.
pub fn message(digest: &str) -> Vec<u8> {
    format!("annulus|1|{digest}").into_bytes()
}

pub fn sign(key: &SigningKey, digest: &str) -> String {
    key.sign(&message(digest))
}

/// The owner's approval of the constitution kept in a store: which key signed, and its
/// signature on the constitution's digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub owner: String,
    pub signature: String,
}

fn named_test_key(name: &str) -> SigningKey {
    SigningKey::from_seed(hash(format!("annulus-test-key|{name}").as_bytes()))
}

pub struct Key {
    owner: OwnerKey,
    bond: String,
    main_secret: Option<SigningKey>,
    run_secret: Option<SigningKey>,
    test_name: Option<String>,
    /// The key on its stick (real keys only).
    pub stick: Option<StickKey>,
    /// The lineage this key follows, joined with the store's copy once a store is opened.
    pub lineage: Option<Lineage>,
    /// The store's approval of the constitution, once read.
    pub approval: Option<Approval>,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key")
            .field("owner", &self.owner)
            .field("main_held", &self.main_secret.is_some())
            .field("run_held", &self.run_secret.is_some())
            .finish()
    }
}

impl Deref for Key {
    type Target = OwnerKey;
    fn deref(&self) -> &OwnerKey {
        &self.owner
    }
}

impl Key {
    /// No key: no grant, nothing sealed, nothing written.
    pub fn none() -> Key {
        Key {
            owner: OwnerKey {
                fingerprint: String::new(),
                present: false,
                master_unlocked: false,
                test: false,
            },
            bond: String::new(),
            main_secret: None,
            run_secret: None,
            test_name: None,
            stick: None,
            lineage: None,
            approval: None,
        }
    }

    /// The test key, accepted only with `--test-key`.
    pub fn test() -> Key {
        Key::test_named("test-key")
    }

    /// Another test key, with its own public secrets (for tests of "another key").
    pub fn test_named(name: &str) -> Key {
        let main = named_test_key(&format!("{name}|main"));
        let run = named_test_key(&format!("{name}|run"));
        Key {
            owner: OwnerKey {
                fingerprint: main.public_key(),
                present: true,
                master_unlocked: false,
                test: true,
            },
            bond: annulus_key::bond_for(&main, &run.public_key()),
            run_secret: Some(run),
            test_name: Some(name.to_string()),
            ..Key::none()
        }
    }

    /// The real key: opens its secrets with the owner's passphrases. Either may be left out
    /// for an act that does not need it.
    pub fn real(v: StickKey, main: Option<&str>, run: Option<&str>) -> Result<Key, String> {
        if v.status() != Status::Live {
            return Err("this key has been revoked: it opens nothing".into());
        }
        let open = |which, words: Option<&str>, name: &str| {
            words
                .map(|w| v.unlock(which, w).map_err(|e| format!("{name}: {e}")))
                .transpose()
        };
        let main_secret = open(Secret::Main, main, "main passphrase")?;
        let run_secret = open(Secret::Run, run, "run passphrase")?;
        Ok(Key {
            owner: OwnerKey {
                fingerprint: v.main.clone(),
                present: main_secret.is_some() || run_secret.is_some(),
                master_unlocked: false,
                test: false,
            },
            bond: v.bond.clone(),
            main_secret,
            run_secret,
            lineage: Some(v.lineage.clone()),
            stick: Some(v),
            ..Key::none()
        })
    }

    /// The core's view of the key as it stands now: `master_unlocked` is true while the
    /// main secret is held.
    pub fn as_owner(&self) -> OwnerKey {
        OwnerKey {
            master_unlocked: self.main_secret.is_some(),
            ..self.owner.clone()
        }
    }

    pub fn bond(&self) -> &str {
        &self.bond
    }

    /// Signs with the main secret: only outside a run. The test key's is always at hand; a
    /// real key's only if its passphrase was given and it has not been let go since.
    pub fn sign_main(&self, digest: &str) -> Result<String, String> {
        if let Some(k) = &self.main_secret {
            return Ok(sign(k, digest));
        }
        if let Some(name) = &self.test_name {
            return Ok(sign(&named_test_key(&format!("{name}|main")), digest));
        }
        Err("this needs the key's main passphrase".into())
    }

    /// Signs with the run secret, or with the main one when only that is open. Returns the
    /// signer's public key and the signature.
    pub fn sign_run(&self, digest: &str) -> Result<(String, String), String> {
        if let Some(k) = &self.run_secret {
            return Ok((k.public_key(), sign(k, digest)));
        }
        if self.main_secret.is_some() || self.test_name.is_some() {
            return Ok((self.owner.fingerprint.clone(), self.sign_main(digest)?));
        }
        Err("the key is not present".into())
    }

    /// Lets the main secret go: it is wiped.
    pub fn drop_main(&mut self) {
        self.main_secret = None;
    }

    /// Whether this is a real key on a stick.
    pub fn is_real(&self) -> bool {
        self.stick.is_some()
    }

    /// The keys revoked in this key's lineage, as the core records them.
    pub fn revoked_keys(&self) -> Vec<String> {
        self.lineage
            .as_ref()
            .map(|s| s.revoked_keys().to_vec())
            .unwrap_or_default()
    }

    /// Whether `owner` may speak as the owner: a live key of this key's lineage, or, for a
    /// test key, the test key itself.
    pub fn trusts(&self, owner: &str) -> bool {
        match &self.lineage {
            Some(s) => s.is_live(owner),
            None => self.owner.test && owner == self.owner.fingerprint,
        }
    }

    /// Where this key keeps a store's anchor: on the stick for a real key.
    pub fn anchors(&self) -> Option<PathBuf> {
        self.stick.as_ref().map(|v| v.anchors())
    }
}

/// The public key of a named test key (tests only).
#[cfg(feature = "testing")]
pub fn test_key(name: &str) -> String {
    named_test_key(name).public_key()
}

/// Signs with a named test key; also accepts the public key of one of the names below in
/// place of its name (tests only).
#[cfg(feature = "testing")]
pub fn sign_for_test(name_or_key: &str, digest: &str) -> String {
    const NAMES: [&str; 3] = ["test-key", "owner-key", "other-key"];
    let name = NAMES
        .iter()
        .find(|n| test_key(n) == name_or_key)
        .copied()
        .unwrap_or(name_or_key);
    sign(&named_test_key(name), digest)
}
