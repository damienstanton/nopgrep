//! Job control on flock(2). A detached runner holds `<name>.lock` exclusively
//! for the job's lifetime; the kernel drops the lock on any exit, so waiters
//! block without polling and never see a stale PID or match their own shell.

use crate::Res;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: u8 = 124;

/// What a job is doing, as seen from outside.
#[derive(Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done(u8),
    /// The runner died (SIGKILL, OOM, reboot) before recording an exit code.
    Lost,
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            State::Running => write!(f, "running"),
            State::Done(c) => write!(f, "done (exit={c})"),
            State::Lost => write!(f, "lost"),
        }
    }
}

fn dir() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("NOPGREP_DIR") {
        let d = PathBuf::from(d);
        fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        return Ok(d);
    }
    // Fixed path, not $TMPDIR: local shells, ssh sessions and sandboxes must agree.
    let uid = unsafe { libc::getuid() };
    let d = PathBuf::from(format!("/tmp/nopgrep-{uid}"));
    match fs::DirBuilder::new().mode(0o700).create(&d) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => {
            return Err(format!("{}: {e}", d.display()));
        }
        _ => {}
    }
    let m = fs::symlink_metadata(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    if !m.is_dir() || m.uid() != uid {
        return Err(format!("{}: not a directory owned by you", d.display()));
    }
    Ok(d)
}

fn path(name: &str, ext: &str) -> Result<PathBuf, String> {
    let ok = !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !ok {
        return Err(format!(
            "bad job name '{name}': use [A-Za-z0-9._-], no leading '.'"
        ));
    }
    Ok(dir()?.join(format!("{name}.{ext}")))
}

fn ioe(e: io::Error) -> String {
    e.to_string()
}

fn remove(name: &str, ext: &str) -> Result<(), String> {
    match fs::remove_file(path(name, ext)?) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(ioe(e)),
        _ => Ok(()),
    }
}

fn open_lock(name: &str) -> Result<File, String> {
    File::open(path(name, "lock")?).map_err(|e| match e.kind() {
        ErrorKind::NotFound => format!("unknown job '{name}'"),
        _ => ioe(e),
    })
}

/// Takes the job's exclusive lock, then hands the locked fd to a detached
/// runner as its stdin. Returns once the job owns the lock: `wait` never races.
pub fn start(name: &str, cmd: &[&str]) -> Res {
    let lock_path = path(name, "lock")?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path);
    let lock = lock.map_err(ioe)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(format!("job '{name}' is already running")),
        Err(TryLockError::Error(e)) => return Err(ioe(e)),
    }
    remove(name, "rc")?;
    remove(name, "pid")?;
    let log_path = path(name, "log")?;
    let log = File::create(&log_path).map_err(ioe)?;
    let mut c = Command::new(std::env::current_exe().map_err(ioe)?);
    c.arg("_run").arg(name).args(cmd);
    c.stdin(Stdio::from(lock))
        .stdout(log.try_clone().map_err(ioe)?)
        .stderr(log);
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        c.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    c.spawn().map_err(ioe)?;
    println!("started {name}; log: {}", log_path.display());
    Ok(0)
}

/// The detached runner. fd 0 is the locked lock file, held until this exits.
pub fn run(name: &str, cmd: &[&str]) -> Res {
    let (prog, args) = cmd.split_first().ok_or("missing command")?;
    let spawned = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .process_group(0)
        .spawn();
    let code = match spawned {
        Ok(mut child) => {
            fs::write(path(name, "pid")?, child.id().to_string()).map_err(ioe)?;
            let st = child.wait().map_err(ioe)?;
            st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)) as u8
        }
        Err(e) => {
            eprintln!("nopgrep: {prog}: {e}");
            if e.kind() == ErrorKind::NotFound {
                127
            } else {
                126
            }
        }
    };
    fs::write(path(name, "rc")?, code.to_string()).map_err(ioe)?;
    Ok(code)
}

/// A finished job's outcome: read only after the exclusive lock is gone.
fn outcome(name: &str) -> Result<State, String> {
    match fs::read_to_string(path(name, "rc")?) {
        Ok(s) => s
            .trim()
            .parse()
            .map(State::Done)
            .map_err(|_| format!("job '{name}': bad rc")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(State::Lost),
        Err(e) => Err(ioe(e)),
    }
}

pub fn state(name: &str) -> Result<State, String> {
    match open_lock(name)?.try_lock_shared() {
        Ok(()) => outcome(name),
        Err(TryLockError::WouldBlock) => Ok(State::Running),
        Err(TryLockError::Error(e)) => Err(ioe(e)),
    }
}

/// Blocks on a shared lock per job. Exits with the first non-zero job code.
pub fn wait(names: &[&str], timeout: Option<Duration>) -> Res {
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut code = 0;
    for &name in names {
        let lock = open_lock(name)?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(lock.lock_shared().map(|()| lock)));
        let got = match deadline {
            None => rx.recv().map_err(|e| e.to_string())?,
            Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(r) => r,
                Err(_) => {
                    eprintln!("nopgrep: timed out waiting for '{name}'");
                    return Ok(TIMEOUT);
                }
            },
        };
        let _held = got.map_err(ioe)?;
        match outcome(name)? {
            State::Done(c) if code == 0 => code = c,
            State::Done(_) => {}
            State::Lost => {
                return Err(format!(
                    "job '{name}' lost: runner died without an exit code"
                ));
            }
            State::Running => return Err(format!("job '{name}': lock released while running")),
        }
    }
    Ok(code)
}

pub fn status(name: &str) -> Res {
    println!("{}", state(name)?);
    Ok(0)
}

pub fn status_all() -> Res {
    let mut names: Vec<String> = fs::read_dir(dir()?)
        .map_err(ioe)?
        .filter_map(|e| {
            e.ok()?
                .file_name()
                .to_str()?
                .strip_suffix(".lock")
                .map(String::from)
        })
        .collect();
    names.sort();
    for n in names {
        println!("{n}\t{}", state(&n)?);
    }
    Ok(0)
}

pub fn log(name: &str) -> Res {
    let mut f = File::open(path(name, "log")?).map_err(|e| match e.kind() {
        ErrorKind::NotFound => format!("unknown job '{name}'"),
        _ => ioe(e),
    })?;
    io::copy(&mut f, &mut io::stdout()).map_err(ioe)?;
    Ok(0)
}

/// SIGTERMs the job's process group, only while the runner holds the lock.
pub fn kill(name: &str) -> Res {
    for _ in 0..100 {
        if state(name)? != State::Running {
            return Err(format!("job '{name}' is not running"));
        }
        // The runner writes the pid just after `start` returns; allow for that window.
        let Ok(s) = fs::read_to_string(path(name, "pid")?) else {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        let pid: i32 = s
            .trim()
            .parse()
            .map_err(|_| format!("job '{name}': bad pid"))?;
        if unsafe { libc::kill(-pid, libc::SIGTERM) } != 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::ESRCH) {
                return Err(ioe(e));
            }
        }
        return Ok(0);
    }
    Err(format!("job '{name}': runner never recorded a pid"))
}
