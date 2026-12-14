//! The PreToolUse guard: block commands that run `pgrep -f` / `pkill -f`, allow
//! text that only mentions them.

use std::io::Write;
use std::process::{Command, Stdio};

fn blocked(cmd: &str) -> bool {
    let mut c = Command::new(env!("CARGO_BIN_EXE_nopgrep"));
    let mut ch = c.arg("hook").stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let input = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}});
    ch.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    ch.wait_with_output().unwrap().status.code() == Some(2)
}

/// Asserts the same verdict for every command, naming all that differ.
fn check(want: bool, cmds: &[&str]) {
    let wrong: Vec<_> = cmds.iter().filter(|c| blocked(c) != want).collect();
    assert!(wrong.is_empty(), "want blocked={want}: {wrong:#?}");
}

#[test]
fn blocks_full_match() {
    check(
        true,
        &[
            "pgrep -f a",
            "pkill -af a",
            "pgrep --full a",
            "x && pkill -f y",
            "/usr/bin/pgrep -lf a",
            "pgrep -u root -f a",
            "while pgrep -f train.py; do sleep 5; done",
            "FOO=1 timeout 5 pgrep -f a",
            "ssh host pgrep -f a",
            "(cd /x; pgrep -f a)",
            "pgrep \\\n-f a",
        ],
    );
}

#[test]
fn blocks_text_that_a_shell_runs() {
    check(
        true,
        &[
            "bash -c 'while pgrep -f x; do sleep 1; done'",
            "/bin/sh -c 'pgrep -f a'",
            "sh -c \"bash -c 'pgrep -f a'\"",
            "ssh -p 22 host 'pkill -f server'",
            "docker exec c sh -c 'pgrep -f a'",
            "eval 'pgrep -f a'",
            "trap 'pkill -f a' EXIT",
            "watch 'pgrep -f a'",
            "tmux new -d 'pgrep -f a'",
            "flock /tmp/l -c 'pgrep -f a'",
            "parallel 'pkill -f {}' ::: a",
            "echo 'pgrep -f a' | sh",
            "bash <<< 'pgrep -f a'",
            "bash <<'EOF'\npgrep -f a\nEOF",
            "ssh host bash -s <<EOF\npgrep -f a\nEOF",
            "cat <<'EOF' | sh\npgrep -f a\nEOF",
            "bash <<-EOF\n\tpgrep -f a\n\tEOF",
        ],
    );
}

#[test]
fn blocks_substitutions() {
    check(
        true,
        &[
            "echo $(pgrep -f a)",
            "echo \"$(pgrep -f a)\"",
            "echo `pgrep -f a`",
            "git commit -m \"block `pgrep -f`\"",
            "cat <<EOF\n$(pgrep -f a)\nEOF",
            "cat <<EOF\nit's `pgrep -f a`\nEOF",
        ],
    );
}

#[test]
fn blocks_commands_that_follow_data() {
    check(
        true,
        &[
            "git commit -m 'x' && pgrep -f a",
            "cat <<'EOF' > f\nan ' unbalanced ( quote\nEOF\npgrep -f a",
            "cat <<-EOF\n\thi\n\tEOF\npgrep -f a",
            "cat <<A <<B\n1\nA\n2\nB\npgrep -f a",
            "echo \"$(cat <<'EOF'\n1) don't \"quote\nEOF\n)\"; pgrep -f a",
            "ls # don't\npgrep -f a",
            "echo $((x<<y))\npgrep -f a",
            "cat <<< word\npgrep -f a",
            "echo `date #x`; pgrep -f a",
        ],
    );
}

#[test]
fn allows_other_flags_and_commands() {
    check(
        false,
        &[
            "pgrep -x foo",
            "pgrep -x my-conf",
            "pgrep -F file.pid",
            "pgrep -- -f",
            "echo pgrep",
            "echo pgrep -f",
            "nopgrep wait build",
            "bash -c 'pgrep -x foo'",
            "ps aux",
            "",
        ],
    );
}

#[test]
fn allows_mentions_in_quoted_text() {
    check(
        false,
        &[
            "git commit -m 'block pgrep -f'",
            "git commit -m 'pgrep -f guard'",
            "git commit -m 'block `pgrep -f`'",
            "git commit -m 'fix\n\npgrep -f is blocked'",
            "echo 'pgrep -f is bad'",
            "echo 'no; pgrep -f'",
            "grep -rn 'pgrep -f' .",
            "ls # old: a; pgrep -f x",
        ],
    );
}

#[test]
fn allows_mentions_in_heredocs() {
    check(
        false,
        &[
            "cat > notes.md <<'EOF'\npgrep -f matches itself\nEOF",
            "cat > notes.md <<EOF\nfull match (pgrep -f) is bad\nEOF",
            "cat <<'EOF' >> notes.md\nNever use `pgrep -f`.\nEOF",
            "git commit -m \"$(cat <<'EOF'\nfix: guard\n\npgrep -f is blocked\nEOF\n)\"",
            "gh pr create --body \"$(cat <<'EOF'\n1) don't run `pgrep -f`\nEOF\n)\"",
        ],
    );
}
