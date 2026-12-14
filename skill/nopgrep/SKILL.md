---
name: nopgrep
description: Run, wait on, and stop long-running commands (builds, tests, servers, training) across separate shell calls. Use instead of `cmd &` plus `pgrep -f`/`pkill -f`/`ps | grep`/`sleep` polling loops, which match your own `bash -c` wrapper and hang or kill your own command.
---

# nopgrep

Never use `pgrep -f` or `pkill -f`. Your command runs inside `bash -c "<command>"`, so the pattern matches your own shell. A `pgrep` loop never ends, and `pkill` kills your own command.

| Instead of | Use |
|---|---|
| `cmd &` | `nopgrep start <name> -- cmd args...` |
| `while pgrep -f cmd; do sleep 5; done` | `nopgrep wait <name>` (exits with cmd's code) |
| `pgrep -f cmd` | `nopgrep status <name>` |
| `pkill -f cmd` | `nopgrep kill <name>` |
| reading output | `nopgrep log <name>` |

- `start` returns only after the job is registered, so `wait` right after it is safe.
- Tool calls time out. Use `nopgrep wait <name> --timeout 500` and repeat while it exits 124.
- Any number of agents can `wait` on the same job.
- To use shell syntax, wrap it in `sh -c`: `nopgrep start ci -- sh -c 'make && make test'`.
- Remote hosts work the same way: `ssh host nopgrep start ...`, then `ssh host nopgrep wait ...`.
- For a process you did not start, use `pgrep -x <exact-binary>`, a PID file, or `lsof -i :<port>`.
- Exit codes: the job's own code, 124 on timeout, 125 if nopgrep itself failed (it prints `nopgrep: ...` on stderr).
