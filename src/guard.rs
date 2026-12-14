//! Claude Code PreToolUse guard. `pgrep -f` / `pkill -f` match the agent's
//! own `bash -c "<command>"` wrapper: pgrep loops never end, pkill kills itself.

use crate::Res;
use std::io::Read;

const REASON: &str = "nopgrep: blocked `pgrep -f` / `pkill -f`. Your command runs inside \
`bash -c \"<command>\"`, so the pattern matches your own shell: pgrep never returns empty, \
pkill kills your own command. Use `nopgrep start <name> -- <cmd>`, then \
`nopgrep wait|status|kill <name>`. For processes you did not start: `pgrep -x <binary>`, \
a PID file, or `lsof -i :<port>`.";

/// Words that may precede the real command in a segment.
const PREFIX: &[&str] = &[
    "!", "{", "if", "then", "elif", "else", "while", "until", "do", "time", "exec", "command",
    "nohup", "sudo", "env", "nice", "timeout", "watch", "xargs",
];
/// pgrep/pkill short options that take an argument (the rest of the cluster is it).
const ARG_FLAGS: &str = "dFgGPstuU";
/// ssh short options that take an argument.
const SSH_ARG_FLAGS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// Reads PreToolUse JSON on stdin; exits 2 (block, reason on stderr) or 0.
pub fn hook() -> Res {
    let mut s = String::new();
    std::io::stdin()
        .read_to_string(&mut s)
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&s).map_err(|e| format!("hook input: {e}"))?;
    if blocked(v["tool_input"]["command"].as_str().unwrap_or("")) {
        eprintln!("{REASON}");
        return Ok(2);
    }
    Ok(0)
}

/// True if `cmd` runs `pgrep`/`pkill` with `-f`, at any nesting depth.
pub fn blocked(cmd: &str) -> bool {
    segments(cmd).iter().any(|seg| {
        // A word holding whitespace came from quotes: `bash -c '…'`, `ssh h '…'`.
        seg.iter()
            .any(|w| w.contains(char::is_whitespace) && blocked(w))
            || invocation(seg)
    })
}

fn invocation(seg: &[String]) -> bool {
    let mut i = 0;
    let mut wrapped = false;
    while let Some(w) = seg.get(i) {
        let assign = w
            .split_once('=')
            .is_some_and(|(k, _)| !k.is_empty() && !k.contains(['/', '-']));
        let wrapper_arg = wrapped && w.starts_with(|c: char| c == '-' || c.is_ascii_digit());
        if PREFIX.contains(&w.as_str()) {
            wrapped = true;
        } else if !assign && !wrapper_arg {
            break;
        }
        i += 1;
    }
    let Some(cmd) = seg.get(i) else { return false };
    let args = &seg[i + 1..];
    match cmd.rsplit('/').next() {
        Some("pgrep" | "pkill") => full_flag(args),
        Some("ssh") => ssh_remote(args).is_some_and(invocation),
        _ => false,
    }
}

fn full_flag(args: &[String]) -> bool {
    for a in args {
        match a.as_str() {
            "--" => return false,
            "--full" => return true,
            a if a.starts_with("--") => {}
            a if a.starts_with('-') => {
                for ch in a[1..].chars() {
                    if ch == 'f' {
                        return true;
                    }
                    if ARG_FLAGS.contains(ch) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// The remote command words of `ssh [opts] host cmd...`.
fn ssh_remote(args: &[String]) -> Option<&[String]> {
    let mut i = 0;
    while let Some(a) = args.get(i).filter(|a| a.starts_with('-')) {
        let takes = a.len() == 2 && SSH_ARG_FLAGS.contains(&a[1..]);
        i += if takes { 2 } else { 1 };
    }
    args.get(i + 1..)
}

/// Splits a shell command into segments of words, at `; & | ( ) ` $(` and newlines.
fn segments(s: &str) -> Vec<Vec<String>> {
    let mut segs = vec![vec![]];
    let mut w = String::new();
    let mut cs = s.chars().peekable();
    let flush = |segs: &mut Vec<Vec<String>>, w: &mut String| {
        if !w.is_empty() {
            segs.last_mut().unwrap().push(std::mem::take(w));
        }
    };
    while let Some(c) = cs.next() {
        match c {
            '\'' => w.extend(cs.by_ref().take_while(|&c| c != '\'')),
            '"' => {
                while let Some(c) = cs.next() {
                    match c {
                        '"' => break,
                        '\\' if cs.peek().is_some_and(|n| "$`\"\\\n".contains(*n)) => {
                            w.extend(cs.next())
                        }
                        c => w.push(c),
                    }
                }
            }
            '\\' => w.extend(cs.next()),
            '$' if cs.peek() == Some(&'(') => {
                cs.next();
                flush(&mut segs, &mut w);
                segs.push(vec![]);
            }
            ';' | '&' | '|' | '\n' | '(' | ')' | '`' => {
                flush(&mut segs, &mut w);
                segs.push(vec![]);
            }
            c if c.is_whitespace() => flush(&mut segs, &mut w),
            c => w.push(c),
        }
    }
    flush(&mut segs, &mut w);
    segs
}

#[cfg(test)]
mod tests {
    use super::blocked;

    #[test]
    fn blocks_full_match() {
        for c in [
            "pgrep -f a",
            "pkill -af a",
            "pgrep --full a",
            "x && pkill -f y",
            "/usr/bin/pgrep -lf a",
            "pgrep -u root -f a",
            "while pgrep -f train.py; do sleep 5; done",
            "bash -c 'while pgrep -f x; do sleep 1; done'",
            "ssh -p 22 host 'pkill -f server'",
            "ssh host pgrep -f a",
            "echo $(pgrep -f a)",
            "FOO=1 timeout 5 pgrep -f a",
            "sh -c \"bash -c 'pgrep -f a'\"",
        ] {
            assert!(blocked(c), "{c}");
        }
    }

    #[test]
    fn allows_the_rest() {
        for c in [
            "pgrep -x foo",
            "pgrep -x my-conf",
            "pgrep -F file.pid",
            "pgrep -- -f",
            "echo pgrep",
            "echo pgrep -f",
            "git commit -m 'block pgrep -f'",
            "nopgrep wait build",
            "ps aux",
            "",
        ] {
            assert!(!blocked(c), "{c}");
        }
    }
}
