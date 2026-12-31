use std::io::{self, Write};
use std::process::ExitCode;

use annulus::commands::{self, Failure, EXIT_REFUSED, EXIT_USAGE, USAGE};

type Command = fn(&[String], &mut dyn Write, &mut dyn Write) -> Result<u8, Failure>;

const COMMANDS: [(&str, Command); 13] = [
    ("init", commands::init),
    ("run", commands::run),
    ("check", commands::check),
    ("approve", commands::approve),
    ("pending", commands::pending),
    ("confirm", commands::confirm),
    ("release", commands::release),
    ("wake", commands::wake),
    ("bans", commands::bans),
    ("ban", commands::ban),
    ("unban", commands::unban),
    ("log", commands::log),
    ("adopt", commands::adopt),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = io::stdout().lock();
    // not locked: a passphrase prompt writes there too
    let mut err = io::stderr();
    let (name, rest) = match args.split_first() {
        None => {
            let _ = write!(err, "{USAGE}");
            return ExitCode::from(EXIT_USAGE);
        }
        Some((flag, [])) if flag == "--help" || flag == "-h" || flag == "help" => {
            let _ = write!(out, "{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some((flag, [])) if flag == "--version" => {
            let _ = writeln!(out, "annulus {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some((name, rest)) => (name, rest),
    };
    let Some((_, run)) = COMMANDS.iter().find(|(n, _)| n == name) else {
        let _ = writeln!(err, "error: there is no command {name}\n\n{USAGE}");
        return ExitCode::from(EXIT_USAGE);
    };
    match run(rest, &mut out, &mut err) {
        Ok(code) => ExitCode::from(code),
        Err(Failure::Usage(why)) => {
            let _ = writeln!(err, "error: {why} (see `annulus --help`)");
            ExitCode::from(EXIT_USAGE)
        }
        Err(Failure::No(why)) => {
            let _ = writeln!(err, "error: {why}");
            ExitCode::from(EXIT_REFUSED)
        }
    }
}
