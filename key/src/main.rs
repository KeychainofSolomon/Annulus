//! `annulus-key`: makes and keeps the owner's key.

use annulus_key::{passphrase, short, Role, Secret, Status, StickKey, Work};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
annulus-key: the owner's key for Annulus

  annulus-key make <stick> <spare-stick> [--name NAME]
        make the key and its spare together, on two sticks that hold no key
  annulus-key show [<stick>]
        show a key, its lineage and which keys still live
  annulus-key check [<stick>]
        check that your passphrases open both secrets
  annulus-key revoke <lost> [<stick>]
        revoke a lost or stolen key, by its fingerprint, with a remaining key
  annulus-key spare <new-stick> [<stick>]
        with a remaining key, make a new spare on a stick that holds no key
  annulus-key find
        list the keys plugged into this computer
  annulus-key finish <stick>
        finish a making that was interrupted (puts ANNULUS-KEY.new in place)

On Windows, `annulus-key` with nothing after it (or a double-click) opens the key's window.

<stick> is the drive or folder holding the ANNULUS-KEY folder (for example E:\\). Left out,
the one key plugged in is used, or the folder named by the ANNULUS_KEY variable.
";

fn say(s: &str) {
    eprintln!("{s}");
}

fn find(given: Option<&String>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return Ok(PathBuf::from(p));
    }
    if let Ok(p) = std::env::var("ANNULUS_KEY") {
        return Ok(PathBuf::from(p));
    }
    let found = annulus_key::find();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => {
            Err("no key is plugged in: name its drive, for example `annulus-key show E:\\`".into())
        }
        _ => Err("more than one key is plugged in: name the one you mean".into()),
    }
}

fn show(v: &StickKey) {
    println!("key         {}", v.dir().display());
    if !v.name.is_empty() {
        println!("name        {}", v.name);
    }
    println!(
        "kind        {}",
        match v.role {
            Role::Main => "the main key",
            Role::Spare => "a spare",
        }
    );
    println!("fingerprint {}", short(v.fingerprint()));
    println!("            {}", v.fingerprint());
    println!(
        "standing    {}",
        match v.status() {
            Status::Live => "living",
            Status::Revoked => "REVOKED: this key opens nothing",
        }
    );
    println!("lineage     {} acts", v.lineage.acts().len());
    for w in v.lineage.live_keys() {
        let me = if w == v.fingerprint() {
            "  (this key)"
        } else {
            ""
        };
        println!("  living    {}{me}", short(&w));
    }
    for w in v.lineage.revoked_keys() {
        println!("  revoked   {}", short(w));
    }
}

fn words() -> Result<
    (
        annulus_key::passphrase::Passphrase,
        annulus_key::passphrase::Passphrase,
    ),
    String,
> {
    say("Choose the MAIN passphrase. It proves that you are the owner, and it is asked only");
    say("before a run or outside one. Use a sentence you will not forget, at least 12 characters.");
    let m = passphrase::choose("main passphrase")?;
    say("Choose a different RUN passphrase. It is asked when a run starts, and seals its records.");
    let r = passphrase::choose("run passphrase")?;
    Ok((m, r))
}

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    let mut plain: Vec<&String> = Vec::new();
    let mut name = String::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if a == "--name" {
            name = it.next().ok_or("--name needs a name")?.clone();
        } else if a.starts_with("--") {
            return Err(format!("unknown option {a}\n\n{USAGE}"));
        } else {
            plain.push(a);
        }
    }
    match (cmd.as_str(), plain.as_slice()) {
        ("make", [a, b]) => {
            for stick in [a, b] {
                if Path::new(stick).join(annulus_key::DIR).exists() {
                    return Err(format!(
                        "{stick} already holds a key: a key is made once and never overwritten"
                    ));
                }
            }
            say("Making the key and its spare together. Both sticks must hold no key.");
            let (m, r) = words()?;
            say("Locking the secrets (this takes a few seconds)...");
            let (va, vb) =
                annulus_key::make(Path::new(a), Path::new(b), &m, &r, &name, Work::FULL)?;
            println!("Made.");
            println!(
                "  key  {}  on {}",
                short(va.fingerprint()),
                va.dir().display()
            );
            println!(
                "  spare {}  on {}",
                short(vb.fingerprint()),
                vb.dir().display()
            );
            println!("Keep the spare somewhere safe, apart from the key. Write the two fingerprints down.");
            println!("Anyone who has a stick AND your passphrases has your key. Either one alone is useless.");
            Ok(())
        }
        ("show", rest) if rest.len() <= 1 => {
            let v = StickKey::open(&find(rest.first().copied())?)?;
            show(&v);
            Ok(())
        }
        ("check", rest) if rest.len() <= 1 => {
            let v = StickKey::open(&find(rest.first().copied())?)?;
            let m = passphrase::ask("main passphrase")?;
            v.unlock(Secret::Main, &m)
                .map_err(|e| format!("main secret: {e}"))?;
            let r = passphrase::ask("run passphrase")?;
            v.unlock(Secret::Run, &r)
                .map_err(|e| format!("run secret: {e}"))?;
            println!("Both passphrases are right.");
            if v.status() == Status::Revoked {
                println!("But this key is REVOKED: Annulus will refuse it.");
            }
            Ok(())
        }
        ("revoke", rest) if !rest.is_empty() && rest.len() <= 2 => {
            let mut v = StickKey::open(&find(rest.get(1).copied())?)?;
            let wanted: String = rest[0]
                .chars()
                .filter(|c| *c != '-')
                .collect::<String>()
                .to_lowercase();
            let matches: Vec<String> = v
                .lineage
                .live_keys()
                .into_iter()
                .filter(|w| w.starts_with(&wanted))
                .collect();
            let lost = match matches.as_slice() {
                [one] => one.clone(),
                [] => return Err("no living key of this lineage has that fingerprint".into()),
                _ => return Err("that fingerprint is too short to name one key".into()),
            };
            if lost == v.fingerprint() {
                return Err("a key does not revoke itself: use the other key".into());
            }
            say(&format!(
                "Revoking {} with {}.",
                short(&lost),
                short(v.fingerprint())
            ));
            let m = passphrase::ask("main passphrase")?;
            v.revoke(&lost, &m)?;
            println!(
                "Revoked. Annulus learns of it the next time this key is used with each store."
            );
            println!("Make a new spare with `annulus-key spare <new-stick>`.");
            Ok(())
        }
        ("spare", rest) if !rest.is_empty() && rest.len() <= 2 => {
            let mut v = StickKey::open(&find(rest.get(1).copied())?)?;
            say("Making a new spare with this key. Give this key's passphrases; the spare takes the same ones.");
            let m = passphrase::ask("main passphrase")?;
            let r = passphrase::ask("run passphrase")?;
            say("Locking the secrets (this takes a few seconds)...");
            let n = annulus_key::add_spare(&mut v, Path::new(rest[0]), &m, &r, Work::FULL)?;
            println!(
                "Made the spare {} on {}.",
                short(n.fingerprint()),
                n.dir().display()
            );
            Ok(())
        }
        ("finish", [stick]) => {
            let v = annulus_key::finish(Path::new(stick))?;
            println!(
                "{} is in place on {}.",
                short(v.fingerprint()),
                v.dir().display()
            );
            Ok(())
        }
        ("find", []) => {
            let found = annulus_key::find();
            if found.is_empty() {
                println!("No key is plugged in.");
            }
            for p in found {
                match StickKey::open(&p) {
                    Ok(v) => println!("{}  {}", p.display(), short(v.fingerprint())),
                    Err(e) => println!("{}  unreadable: {e}", p.display()),
                }
            }
            Ok(())
        }
        ("help" | "--help" | "-h", _) => {
            print!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if args.is_empty() {
        annulus_key::window::app();
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            say(&e);
            ExitCode::FAILURE
        }
    }
}
