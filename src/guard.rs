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
/// Names that run a quoted string, a heredoc, or their stdin as shell code.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "fish", "ssh", "su", "eval", "trap", "watch", "tmux",
    "flock", "parallel",
];
/// pgrep/pkill short options that take an argument (the rest of the cluster is it).
const ARG_FLAGS: &str = "dFgGPstuU";
/// ssh short options that take an argument.
const SSH_ARG_FLAGS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Reads PreToolUse JSON on stdin; exits 2 (block, reason on stderr) or 0.
pub fn hook() -> Res {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&s).map_err(|e| format!("hook input: {e}"))?;
    if blocked(v["tool_input"]["command"].as_str().unwrap_or("")) {
        eprintln!("{REASON}");
        return Ok(2);
    }
    Ok(0)
}

/// True if `cmd` runs `pgrep`/`pkill` with `-f`, at any nesting depth.
fn blocked(cmd: &str) -> bool {
    scan(&mut cmd.chars().peekable(), None)
}

fn invocation(seg: &[String]) -> bool {
    let mut i = 0;
    let mut wrapped = false;
    while let Some(w) = seg.get(i) {
        let assign =
            w.split_once('=').is_some_and(|(k, _)| !k.is_empty() && !k.contains(['/', '-']));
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

/// Parses commands up to `end`. Quoted words and heredoc bodies are data,
/// unless something on the same line is in `SHELLS`.
fn scan(cs: &mut Chars, end: Option<char>) -> bool {
    let (mut seg, mut w, mut texts) = (Vec::<String>::new(), String::new(), vec![]);
    let (mut docs, mut runs, mut hit) = (Vec::<(String, bool)>::new(), false, false);
    loop {
        let c = cs.next();
        let done = c.is_none() || c == end;
        let split = done || c.is_some_and(|c| ";&|()`\n".contains(c));
        if (split || c.is_some_and(|c| c.is_whitespace() || c == '<')) && !w.is_empty() {
            runs |= SHELLS.contains(&w.rsplit('/').next().unwrap_or(""));
            if w.contains(char::is_whitespace) {
                texts.push(w.clone());
            }
            seg.push(std::mem::take(&mut w));
        }
        if split {
            hit |= invocation(&seg);
            seg.clear();
        }
        if c == Some('\n') {
            for (delim, literal) in docs.drain(..) {
                let (mut body, mut closed) = (String::new(), false);
                while !closed && cs.peek().is_some() {
                    let line: String = cs.by_ref().take_while(|&c| c != '\n').collect();
                    closed = line.trim_start_matches('\t') == delim;
                    if !closed {
                        body = body + &line + "\n";
                    }
                }
                // Unquoted heredocs run their substitutions.
                hit |= !literal && quoted(&mut body.chars().peekable(), None, &mut String::new());
                // No delimiter line: perhaps not a heredoc at all, so treat it as code.
                runs |= !closed;
                texts.push(body);
            }
        }
        if done || c == Some('\n') {
            hit |= runs && texts.iter().any(|t| blocked(t));
            texts.clear();
            runs = false;
        }
        if done {
            return hit;
        }
        match c.unwrap_or_default() {
            '\'' => w.extend(cs.by_ref().take_while(|&c| c != '\'')),
            '"' => hit |= quoted(cs, Some('"'), &mut w),
            '\\' => w.extend(cs.next().filter(|&c| c != '\n')),
            '$' if cs.peek() == Some(&'(') => {}
            '(' => hit |= scan(cs, Some(')')),
            '`' => hit |= scan(cs, Some('`')),
            // A comment ends at the newline, or at the backtick enclosing it.
            '#' if w.is_empty() => {
                while cs.next_if(|&c| c != '\n' && (c != '`' || end != Some('`'))).is_some() {}
            }
            '<' if cs.next_if_eq(&'<').is_some() => docs.extend(heredoc(cs)),
            c if c.is_whitespace() || ";&|)".contains(c) => {}
            c => w.push(c),
        }
    }
}

/// Reads double-quoted text into `w`, scanning the substitutions bash would run.
fn quoted(cs: &mut Chars, end: Option<char>, w: &mut String) -> bool {
    let mut hit = false;
    while let Some(c) = cs.next() {
        match c {
            c if Some(c) == end => break,
            '\\' if cs.peek().is_some_and(|n| "$`\"\\\n".contains(*n)) => {
                w.extend(cs.next().filter(|&c| c != '\n'))
            }
            '$' if cs.next_if_eq(&'(').is_some() => hit |= scan(cs, Some(')')),
            '`' => hit |= scan(cs, Some('`')),
            c => w.push(c),
        }
    }
    hit
}

/// After `<<`: the delimiter, and whether it was quoted. `<<<` is not a heredoc.
fn heredoc(cs: &mut Chars) -> Option<(String, bool)> {
    if cs.next_if_eq(&'<').is_some() {
        return None;
    }
    cs.next_if_eq(&'-');
    while cs.next_if(|&c| c == ' ' || c == '\t').is_some() {}
    let mut d = String::new();
    while let Some(c) = cs.next_if(|&c| !c.is_whitespace() && !";&|()<>".contains(c)) {
        d.push(c);
    }
    let literal = d.contains(['\'', '"', '\\']);
    d.retain(|c| !"'\"\\".contains(c));
    (!d.is_empty()).then_some((d, literal))
}
