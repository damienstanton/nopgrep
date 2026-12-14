//! End-to-end: each test drives the built binary in its own NOPGREP_DIR.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, io::Write, process, thread};

fn tmp(tag: &str) -> PathBuf {
    let d = env::temp_dir().join(format!("nopgrep-test-{tag}-{}", process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn np(dir: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_nopgrep"));
    c.env("NOPGREP_DIR", dir).args(args).output().unwrap()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn wait_returns_the_jobs_exit_code() {
    let d = tmp("codes");
    let t = Instant::now();
    assert_eq!(code(&np(&d, &["start", "a", "--", "sleep", "1"])), 0);
    assert_eq!(code(&np(&d, &["wait", "a"])), 0);
    assert!(t.elapsed() >= Duration::from_millis(900));
    np(&d, &["start", "b", "--", "sh", "-c", "exit 3"]);
    assert_eq!(code(&np(&d, &["wait", "b"])), 3);
    assert_eq!(code(&np(&d, &["wait", "a", "b"])), 3);
    np(&d, &["start", "c", "--", "no-such-binary-xyz"]);
    assert_eq!(code(&np(&d, &["wait", "c"])), 127);
}

#[test]
fn second_start_fails_while_running() {
    let d = tmp("dup");
    np(&d, &["start", "x", "--", "sleep", "5"]);
    let o = np(&d, &["start", "x", "--", "sleep", "5"]);
    assert_eq!(code(&o), 125);
    assert!(String::from_utf8_lossy(&o.stderr).contains("already running"));
    np(&d, &["kill", "x"]);
}

#[test]
fn parallel_waiters_and_timeout() {
    let d = tmp("par");
    np(&d, &["start", "x", "--", "sleep", "1"]);
    let ws: Vec<_> = (0..4)
        .map(|_| {
            let d = d.clone();
            thread::spawn(move || code(&np(&d, &["wait", "x"])))
        })
        .collect();
    for w in ws {
        assert_eq!(w.join().unwrap(), 0);
    }
    np(&d, &["start", "y", "--", "sleep", "30"]);
    let t = Instant::now();
    assert_eq!(code(&np(&d, &["wait", "y", "--timeout", "0.5"])), 124);
    assert!(t.elapsed() < Duration::from_secs(5));
    np(&d, &["kill", "y"]);
}

#[test]
fn status_and_log() {
    let d = tmp("status");
    np(
        &d,
        &["start", "x", "--", "sh", "-c", "echo hi; echo err >&2"],
    );
    np(&d, &["wait", "x"]);
    assert_eq!(out(&np(&d, &["status", "x"])), "done (exit=0)");
    assert_eq!(out(&np(&d, &["log", "x"])), "hi\nerr");
    assert_eq!(out(&np(&d, &["status"])), "x\tdone (exit=0)");
    assert_eq!(code(&np(&d, &["status", "nope"])), 125);
}

#[test]
fn kill_stops_the_whole_process_group() {
    let d = tmp("kill");
    np(
        &d,
        &["start", "x", "--", "sh", "-c", "sleep 30 & sleep 30; wait"],
    );
    assert_eq!(out(&np(&d, &["status", "x"])), "running");
    assert_eq!(code(&np(&d, &["kill", "x"])), 0);
    assert_eq!(code(&np(&d, &["wait", "x", "--timeout", "5"])), 143);
    let pgid = fs::read_to_string(d.join("x.pid")).unwrap();
    thread::sleep(Duration::from_millis(100));
    let group = format!("-{}", pgid.trim());
    let alive = Command::new("kill")
        .args(["-0", "--", &group])
        .stderr(Stdio::null())
        .status();
    assert!(!alive.unwrap().success(), "process group survived");
    assert_eq!(code(&np(&d, &["kill", "x"])), 125);
}

#[test]
fn dead_runner_is_lost_not_success() {
    let d = tmp("lost");
    np(&d, &["start", "x", "--", "sleep", "30"]);
    let pid = loop {
        match fs::read_to_string(d.join("x.pid")) {
            Ok(p) => break p.trim().to_string(),
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    };
    let ps = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid])
        .output()
        .unwrap();
    let runner = out(&ps);
    Command::new("kill").args(["-9", &runner]).status().unwrap();
    Command::new("kill")
        .args(["-9", "--", &format!("-{pid}")])
        .status()
        .unwrap();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(out(&np(&d, &["status", "x"])), "lost");
    assert_eq!(code(&np(&d, &["wait", "x"])), 125);
}

#[test]
fn bad_names_are_rejected() {
    let d = tmp("names");
    for n in ["", ".x", "../x", "a/b"] {
        assert_eq!(code(&np(&d, &["start", n, "--", "true"])), 125, "{n:?}");
    }
}

#[test]
fn hook_blocks_pgrep_f() {
    let run = |cmd: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_nopgrep"));
        let mut ch = c
            .arg("hook")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}});
        ch.stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        ch.wait().unwrap().code().unwrap()
    };
    assert_eq!(run("while pgrep -f pytest; do sleep 5; done"), 2);
    assert_eq!(run("pgrep -x pytest"), 0);
}

#[test]
fn init_is_idempotent_and_keeps_settings() {
    let home = tmp("init");
    let claude = home.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    fs::write(
        claude.join("settings.json"),
        r#"{"model": "x", "hooks": {"Stop": []}}"#,
    )
    .unwrap();
    let init = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_nopgrep"));
        let c = c
            .arg("init")
            .env("HOME", &home)
            .env_remove("CLAUDE_CONFIG_DIR");
        assert!(c.output().unwrap().status.success());
        fs::read_to_string(claude.join("settings.json")).unwrap()
    };
    let first = init();
    assert_eq!(first, init());
    let v: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(v["model"], "x");
    assert!(v["hooks"]["Stop"].is_array());
    assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert!(home.join(".claude/skills/nopgrep/SKILL.md").exists());
    assert!(home.join(".agents/skills/nopgrep/SKILL.md").exists());
}
