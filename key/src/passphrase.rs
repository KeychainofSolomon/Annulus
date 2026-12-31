//! Taking the owner's passphrases. On Windows, at a terminal, they are typed in a small window
//! with dotted fields ([`crate::window`]); at another terminal they are typed unseen, and
//! if the terminal's echo cannot be turned off nothing is asked . When the input
//! is not a terminal (a script, a test) they are read one per line.
//!
//! Words are handed back as [`Passphrase`], which overwrites them when dropped .
//! Copies the system or the window controls make on their own are beyond its reach.

use std::io::{BufRead, IsTerminal, Write};
use std::ops::Deref;

/// The owner's words: read as text, overwritten with zeros when dropped.
pub struct Passphrase(String);

impl Passphrase {
    pub fn new(s: String) -> Passphrase {
        Passphrase(s)
    }
}

impl Deref for Passphrase {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl Drop for Passphrase {
    fn drop(&mut self) {
        let len = self.0.len();
        // SAFETY: the bytes are overwritten with zeros, which is valid UTF-8, and then
        // the length is set to nothing.
        #[allow(unsafe_code)]
        unsafe {
            crate::wipe(&mut self.0.as_bytes_mut()[..len]);
        }
        self.0.clear();
    }
}

impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Passphrase(…)")
    }
}

/// Turns the terminal's echo off for as long as it lives, and restores it on every way out.
struct Quiet;

impl Quiet {
    fn new() -> Result<Quiet, String> {
        if crate::os::echo(false) {
            Ok(Quiet)
        } else {
            Err(
                "typing cannot be hidden on this terminal, so the passphrase is not asked here"
                    .into(),
            )
        }
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        crate::os::echo(true);
    }
}

fn line(prompt: &str, terminal: bool) -> Result<Passphrase, String> {
    let mut err = std::io::stderr();
    let _ = write!(err, "{prompt}: ");
    let _ = err.flush();
    let mut line = Passphrase(String::with_capacity(crate::MAX_PASSPHRASE + 2));
    let read = {
        let _quiet = if terminal { Some(Quiet::new()?) } else { None };
        std::io::stdin().lock().read_line(&mut line.0)
    };
    if terminal {
        let _ = writeln!(err);
    }
    match read {
        Ok(0) => Err("no passphrase was given".into()),
        Ok(_) => {
            while line.0.ends_with('\n') || line.0.ends_with('\r') {
                line.0.pop();
            }
            Ok(line)
        }
        Err(e) => Err(format!("cannot read the passphrase: {e}")),
    }
}

/// Asks for several passphrases at once (`title` names the act); the answers come back in order.
pub fn ask_all(title: &str, prompts: &[&str]) -> Result<Vec<Passphrase>, String> {
    let terminal = std::io::stdin().is_terminal();
    #[cfg(windows)]
    if terminal && std::env::var_os("ANNULUS_KEY_CONSOLE").is_none() {
        return crate::window::passphrase(title, prompts);
    }
    let _ = title;
    prompts.iter().map(|p| line(p, terminal)).collect()
}

/// Asks for one passphrase.
pub fn ask(prompt: &str) -> Result<Passphrase, String> {
    Ok(ask_all(prompt, &[prompt])?.swap_remove(0))
}

/// Asks twice and insists the two agree, for a passphrase being chosen.
pub fn choose(prompt: &str) -> Result<Passphrase, String> {
    let mut both = ask_all(prompt, &[prompt, "the same passphrase again"])?;
    if *both[0] != *both[1] {
        return Err("the two entries differ".into());
    }
    Ok(both.swap_remove(0))
}
