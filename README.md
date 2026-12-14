# nopgrep

**Stop your coding agent from waiting on itself.**

Coding agents run every command as `bash -c "<command>"`, which puts the search pattern into the process table. As a result, this loop never ends:

    bash -c "while pgrep -f train.py; do sleep 5; done"

- **Linux:** `pgrep` skips its own PID but not its parent's, and the parent `bash -c` command line contains `train.py`. `pkill -f` is worse: it kills the agent's own shell (exit 143).
- **Linux and macOS:** two agents waiting on the same pattern match each other's wrapper shells, so both wait forever. BSD `pgrep` skips its own ancestors, but not siblings.

Prompt rules such as "never use `pgrep -f`" fade over long sessions. nopgrep fixes the problem at the source:

1. **Jobs without scraping.** A kernel lock (`flock`) tracks each job instead of its command line. There is no polling and no PID reuse, nothing can match itself, and any number of agents can wait on one job.
2. **A guard.** A Claude Code `PreToolUse` hook rejects `pgrep -f` and `pkill -f` before they run, and the rejection message tells the agent what to use instead. It blocks commands that would run, including ones handed to a shell (`bash -c`, `ssh`, a heredoc piped to `sh`), and allows text that only mentions them, such as a commit message or a file written with `cat`.

## Install

    cargo install nopgrep && nopgrep init

`init` installs the skill in `~/.claude/skills` and `~/.agents/skills`, and adds the hook to `~/.claude/settings.json`. Running it again changes nothing.

## Use

    nopgrep start tests -- pytest -q    # call 1: returns once the job is registered
    nopgrep wait tests                  # call 2: blocks, then exits with pytest's code

| Command | Does |
|---|---|
| `start <name> -- <cmd>...` | Starts `cmd` detached. Fails if `<name>` is already running. |
| `wait <name>... [--timeout S]` | Blocks until the jobs finish and exits with the first non-zero job code. Exits 124 on timeout. |
| `status [<name>]` | Prints `running`, `done (exit=N)`, or `lost` (the runner was killed before it recorded an exit code). |
| `log <name>` | Prints the job's stdout and stderr. |
| `kill <name>` | Sends SIGTERM to the job's process group. |
| `hook` | The `PreToolUse` guard: reads the tool call as JSON on stdin and exits 2 to block it. |

Exit codes: the job's own code; 124 on timeout; 125 when nopgrep itself fails (it prints `nopgrep: ...` on stderr).

Jobs live in `/tmp/nopgrep-$UID`, or in `$NOPGREP_DIR` if set. The path is fixed so that local shells, ssh sessions, and sandboxes all find the same jobs.

## How it works

`start` takes an exclusive `flock` on `<name>.lock` and passes the locked file to a detached runner, then returns. The runner runs the command, writes its exit code, and exits. The kernel releases the lock whenever the runner exits, even if it is SIGKILLed. `wait` blocks on a shared lock on the same file. Nothing reads `/proc`, `ps`, or `argv`, so a command line can never match its own pattern.

## License

MIT
