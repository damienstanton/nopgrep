//! `nopgrep init`: installs the skill and the PreToolUse hook. Idempotent.

use crate::Res;
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SKILL: &str = include_str!("../skill/nopgrep/SKILL.md");

pub fn init() -> Res {
    let home = PathBuf::from(env::var_os("HOME").ok_or("HOME is not set")?);
    let claude = env::var_os("CLAUDE_CONFIG_DIR").map_or(home.join(".claude"), PathBuf::from);
    for root in [&claude, &home.join(".agents")] {
        let p = root.join("skills/nopgrep/SKILL.md");
        write_if_changed(&p, SKILL)?;
        println!("skill: {}", p.display());
    }
    let exe = env::current_exe()
        .map_err(|e| e.to_string())?
        .display()
        .to_string();
    let cmd = match exe.contains(char::is_whitespace) {
        true => format!("'{exe}' hook"),
        false => format!("{exe} hook"),
    };
    let settings = claude.join("settings.json");
    let mut v: Value = match fs::read_to_string(&settings) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", settings.display()))?,
        Err(e) if e.kind() == ErrorKind::NotFound => json!({}),
        Err(e) => return Err(format!("{}: {e}", settings.display())),
    };
    add_hook(&mut v, &cmd)?;
    let out = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())? + "\n";
    write_if_changed(&settings, &out)?;
    println!("hook: {} (PreToolUse/Bash: {cmd})", settings.display());
    Ok(0)
}

/// Replaces any earlier nopgrep hook with one for `cmd`, appended last.
fn add_hook(v: &mut Value, cmd: &str) -> Result<(), String> {
    let bad = |k: &str| format!("settings.json: `{k}` has an unexpected shape");
    let hooks = v
        .as_object_mut()
        .ok_or_else(|| bad("."))?
        .entry("hooks")
        .or_insert(json!({}));
    let pre = hooks
        .as_object_mut()
        .ok_or_else(|| bad("hooks"))?
        .entry("PreToolUse")
        .or_insert(json!([]));
    let pre = pre.as_array_mut().ok_or_else(|| bad("hooks.PreToolUse"))?;
    let ours = |h: &Value| {
        h["command"]
            .as_str()
            .is_some_and(|c| c.contains("nopgrep") && c.ends_with(" hook"))
    };
    pre.retain_mut(|e| match e["hooks"].as_array_mut() {
        Some(hs) if hs.iter().any(ours) => {
            hs.retain(|h| !ours(h));
            !hs.is_empty()
        }
        _ => true,
    });
    pre.push(json!({"matcher": "Bash", "hooks": [{"type": "command", "command": cmd}]}));
    Ok(())
}

fn write_if_changed(p: &Path, body: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", p.display());
    if fs::read_to_string(p).is_ok_and(|s| s == body) {
        return Ok(());
    }
    fs::create_dir_all(p.parent().unwrap_or(Path::new("."))).map_err(err)?;
    let tmp = p.with_extension("nopgrep.tmp");
    fs::write(&tmp, body).map_err(err)?;
    fs::rename(&tmp, p).map_err(err)
}
