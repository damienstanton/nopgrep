//! nopgrep — stop your coding agent from waiting on itself.
mod guard;
mod init;
mod job;

use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "\
nopgrep — stop your coding agent from waiting on itself

  nopgrep start <name> -- <cmd>...       run detached; fails if <name> is running
  nopgrep wait <name>... [--timeout S]   block; exit with the job's code (124: timeout)
  nopgrep status [<name>]                running | done (exit=N) | lost
  nopgrep log <name>                     print the job's stdout+stderr
  nopgrep kill <name>                    SIGTERM the job's process group
  nopgrep hook                           Claude Code PreToolUse guard: blocks pgrep/pkill -f
  nopgrep init                           install the skill and the hook

nopgrep's own errors print `nopgrep: ...` and exit 125.";

/// A command's outcome: the exit code, or an error that exits 125.
pub type Res = Result<u8, String>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let res = match argv.as_slice() {
        ["start", name, "--", cmd @ ..] if !cmd.is_empty() => job::start(name, cmd),
        ["_run", name, cmd @ ..] => job::run(name, cmd),
        ["wait", rest @ ..] => parse_wait(rest).and_then(|(names, t)| job::wait(&names, t)),
        ["status"] => job::status_all(),
        ["status", name] => job::status(name),
        ["log", name] => job::log(name),
        ["kill", name] => job::kill(name),
        ["hook"] => guard::hook(),
        ["init"] => init::init(),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            Ok(0)
        }
        _ => Err(format!("bad usage\n\n{USAGE}")),
    };
    match res {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("nopgrep: {e}");
            ExitCode::from(125)
        }
    }
}

fn parse_wait<'a>(args: &[&'a str]) -> Result<(Vec<&'a str>, Option<Duration>), String> {
    let (mut names, mut timeout) = (vec![], None);
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        if a == "--timeout" {
            let s = it.next().ok_or("--timeout needs seconds")?;
            let secs: f64 = s.parse().map_err(|_| format!("bad --timeout '{s}'"))?;
            timeout = Some(Duration::try_from_secs_f64(secs).map_err(|e| e.to_string())?);
        } else {
            names.push(a);
        }
    }
    if names.is_empty() {
        return Err("wait needs a job name".into());
    }
    Ok((names, timeout))
}
