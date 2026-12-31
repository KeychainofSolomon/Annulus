//! **annulus-key**: the owner's key for Annulus.
//!
//! The key is a folder `ANNULUS-KEY` on a USB stick holding two secrets, each locked by a
//! passphrase of its own:
//!
//! - the **main secret** (`main`) proves the owner, and is the key's identity: its public
//!   key *is* the key's fingerprint;
//! - the **run secret** (`run`) proves only that the key is present during a run. The main
//!   secret vouches for it by signature.
//!
//! A key is made together with its spare ([`make`]), and never over an old one. The spare
//! can revoke a lost key, and a remaining key can make a new spare. Both acts are written
//! in the keys' **lineage** ([`Lineage`]), a signed, hash-chained log that a store follows.
//!
//! Everything here is written from the standards (FIPS 180-4, RFC 8032, RFC 7914,
//! RFC 8439) with no outside crates, and checked against their published vectors.

#![deny(unsafe_code)]

#[doc(hidden)]
pub mod aead;
mod ed25519;
mod lineage;
pub mod os;
pub mod passphrase;
pub mod scrypt;
pub mod sha2;
mod stick;
#[cfg(windows)]
pub mod window;

pub use lineage::{Act, Lineage, MAX_ACTS};
pub use scrypt::Work;
pub use stick::{
    add_spare, bond_holds, find, finish, make, Role, Secret, Status, StickKey, ANCHORS, DIR, FILE,
    LINEAGE, MAX_PASSPHRASE, MIN_PASSPHRASE,
};

/// Overwrites a secret before its memory is released.
pub fn wipe(b: &mut [u8]) {
    for x in b.iter_mut() {
        *x = 0;
    }
    std::hint::black_box(b);
}

pub fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(D[(x >> 4) as usize] as char);
        s.push(D[(x & 15) as usize] as char);
    }
    s
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let v = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    s.as_bytes()
        .chunks(2)
        .map(|p| Some(v(p[0])? << 4 | v(p[1])?))
        .collect()
}

fn unhex_n<const N: usize>(s: &str) -> Option<[u8; N]> {
    unhex(s)?.try_into().ok()
}

/// The bond a main key gives a run key (what [`bond_holds`] checks).
pub fn bond_for(main: &SigningKey, run: &str) -> String {
    main.sign(format!("annulus-key-bond|1|{}|{run}", main.public_key()).as_bytes())
}

/// A signing key. Its seed is wiped when it is dropped, so a key lives only as long as
/// the act that needs it.
pub struct SigningKey {
    seed: [u8; 32],
    expanded: ed25519::Expanded,
}

impl SigningKey {
    /// The key grown from a 32-byte seed (RFC 8032's "private key").
    pub fn from_seed(seed: [u8; 32]) -> SigningKey {
        let expanded = ed25519::expand(&seed);
        SigningKey { seed, expanded }
    }

    /// A key from fresh randomness.
    pub fn generate() -> Result<SigningKey, String> {
        let mut seed = [0u8; 32];
        os::random(&mut seed)?;
        Ok(SigningKey::from_seed(seed))
    }

    /// The public key, 64 hex digits.
    pub fn public_key(&self) -> String {
        hex(&self.expanded.public)
    }

    /// Signs `msg`; the signature is 128 hex digits.
    pub fn sign(&self, msg: &[u8]) -> String {
        hex(&ed25519::sign(&self.expanded, msg))
    }

    pub(crate) fn seed(&self) -> &[u8; 32] {
        &self.seed
    }
}

impl Drop for SigningKey {
    fn drop(&mut self) {
        wipe(&mut self.seed);
    }
}

/// Whether `signature` is `public`'s signature on `msg`. Anything malformed is `false`.
pub fn verify(public: &str, msg: &[u8], signature: &str) -> bool {
    let (Some(pk), Some(sig)) = (unhex_n::<32>(public), unhex_n::<64>(signature)) else {
        return false;
    };
    ed25519::verify(&pk, msg, &sig)
}

/// Whether `s` is a well-formed public key (64 lowercase hex digits naming a curve point).
pub fn valid_public_key(s: &str) -> bool {
    unhex_n::<32>(s).is_some_and(|pk| ed25519::decodes(&pk))
}

/// A fingerprint as a person reads it aloud: the first 16 digits in fours.
pub fn short(fingerprint: &str) -> String {
    let head: String = fingerprint
        .chars()
        .take(16)
        .collect::<String>()
        .to_uppercase();
    head.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}
