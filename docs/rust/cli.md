# CLI reference

Run wmux --help and wmux <command> --help for exact options. Global --home selects
the Rust state directory. The Rust commands `list`, `status`, `pane list`,
`task list`, `approvals`, `new --detach`, `workspace ensure`, `agent spawn`,
`pane read`, `pane wait`, `pane close`, and `kill-session` support `--json`.
These invocations return one JSON value on stdout and send diagnostics to
stderr. Help and version output use their usual text format.

```text
wmux new my-project --detach --json
wmux agent spawn codex --workspace my-project --json
wmux pane list --workspace my-project --json
```

Detached creation returns `{"workspace_id":"..."}`. Agent spawn returns
`{"workspace_id":"...","pane_id":"...","agent":"codex"}`. These IDs can be
passed to subsequent commands. Each successful spawn creates a new pane.
After a request timeout, inspect the workspace before repeating a launch,
since the daemon may have applied the request.

Use `wmux workspace ensure NAME --cwd PATH --json [-- EXECUTABLE ARGS...]`
when a workspace launch may be retried. It returns
`{"workspace_id":"...","created":true}` on creation and the same ID with
`"created":false` on reuse. Relative paths resolve from the caller's working
directory. Reuse requires the same canonical directory and exact command
arguments, including whether the command was omitted. Reuse leaves the
workspace's panes and process state as they are, even after a daemon restart.
A conflicting workspace returns `existing_id`. Workspaces saved before
launch arguments were recorded also return a conflict.

JSON failures return an `error` code and a human-readable `message`.

| Exit | Error | Meaning |
| --- | --- | --- |
| 0 | | Success |
| 1 | `failed` | Other failure |
| 2 | `usage` | Invalid arguments or unsupported JSON mode |
| 3 | `not_found` | The selected workspace, pane, or retained screen is unavailable |
| 5 | `conflict` | A workspace already exists with that name |
| 6 | `workspace_busy` | Another client owns the workspace write lease |
| 7 | `daemon_unavailable` | The CLI could not connect to or start the daemon |
| 8 | `request_timeout` | The daemon request or pane wait timed out |

`wmux pane read PANE_ID --lines 40 --json` returns terminal rows from the
active buffer, including retained scrollback. It skips trailing blank screen
rows and accepts 1–200 lines. The `truncated` field indicates that older retained
rows were omitted. Exited panes can be read while the daemon retains their
screens.

`wmux pane wait PANE_ID --timeout 30 --json` waits up to the given number of
seconds for the pane to leave its running state. The CLI exits zero when it
observes a terminal state. Check `state` and `exit_code` for the child outcome.
`exit_code` is null when the child's exit status is unavailable. A wait timeout
leaves the pane running.

`wmux pane close --workspace WORKSPACE --pane PANE_ID --dry-run --json` and
`wmux kill-session WORKSPACE --dry-run --json` return the action, workspace ID,
and affected pane IDs from the current snapshot. The preview does not acquire
a write lease. Use `--force` to execute either command in JSON mode or with
piped input. Normal workspace write-lease checks apply during execution.

```text
wmux [new NAME --cwd PATH --detach -- EXECUTABLE ARGS...]
wmux workspace ensure NAME [--cwd PATH] [-- EXECUTABLE ARGS...]
wmux attach [WORKSPACE] [--read-only]
wmux list | status | doctor | config
wmux kill-session WORKSPACE [--force | --dry-run]
wmux daemon start | stop --force
wmux update [--release TAG] [--kill-sessions]
wmux update --repo PATH [--no-pull] [--kill-sessions]
wmux update --bin-dir PATH [--kill-sessions]
wmux pane list [-w WORKSPACE]
wmux pane read PANE_ID [--lines COUNT]
wmux pane wait PANE_ID [--timeout SECONDS]
wmux pane split-horizontal|split-vertical [-w WORKSPACE] [--pane ID] [-- COMMAND...]
wmux pane close [-w WORKSPACE] [--pane ID] [--force | --dry-run]
wmux pane zoom|layout [-w WORKSPACE]
wmux pane focus PANE [-w WORKSPACE]
wmux pane resize --pane ID COLS ROWS
wmux pane adjust DELTA [-w WORKSPACE] [--pane ID]
wmux pane rename TITLE [-w WORKSPACE] [--pane ID]
wmux pane swap FIRST SECOND [-w WORKSPACE]
wmux pane send TEXT [-w WORKSPACE] [--pane ID] [--enter]
wmux agent list | spawn NAME [-w WORKSPACE] | stop PANE --force
wmux agent event STATE [--pane ID] [--message TEXT]
wmux task list | create TITLE [-w WORKSPACE] [--description TEXT]
wmux task assign TASK PANE
wmux task status TASK open|running|completed|failed|cancelled
wmux approvals
wmux approval request TITLE [--pane ID] [--details TEXT] [--destructive] [--ttl SECONDS]
wmux approval inspect|approve|reject ID
wmux git [-w WORKSPACE] status|diff
wmux git [-w WORKSPACE] worktree-add PATH BRANCH
wmux git [-w WORKSPACE] worktree-remove PATH --force
wmux capture -w WORKSPACE --output PATH [--width 120 --height 40]
```

Workspace selectors accept IDs or names. Pane selectors use IDs. Inside a pane,
WMUX_PANE_ID supplies its context; otherwise -w is required if more than one
workspace exists. Destructive commands prompt only on an interactive stdin;
scripts must use --force. Git cleanup never passes Git's --force, even when
WMUX's confirmation is bypassed.

New/attach use the full-screen UI unless new --detach is supplied. wmux detach
prints how to detach the current UI; a separate process cannot detach another
terminal client. Output from capture is text from the same Ratatui rendering
path and live daemon cells; it is not advertised as a screenshot.

Bare `wmux` selects a workspace with running processes and focuses a running
pane. When every saved workspace has exited or disconnected, it creates a new
workspace using the configured default layout. Existing workspaces remain
available for inspection; recovery names use `workspace-2`, `workspace-3`, etc.

`wmux update` downloads the newest published native Rust binaries from
`peterkure3/wmux` on GitHub Releases. It selects the Windows x86_64, Linux x86_64
or Linux ARM64 archive for this machine, downloads its `.sha256` file, verifies
the checksum and installs both executables together. Git and Cargo are not
required. Rust preview releases are included; the current Rust distribution
is a preview. Legacy Go archives and draft releases are excluded. Equal
versions report "Already up to date"; older versions are refused. `--release`
selects a particular native tag, such as `rust-v0.3.2`.

The default ignores the current checkout and `WMUX_REPO`. Source builds require
an explicit `--repo PATH`, plus Git, Cargo and native build tools. That checkout
must be clean before `git pull --ff-only`; `--no-pull` builds local changes
without pulling and requires `--repo`. `--bin-dir` installs an already verified
local native binary pair without network access. Verify downloaded archive
checksums before using that local option. `wmux legacy update` updates Go only.

Both replacements are staged before installation. The selected daemon is
inspected and stopped before swapping; live processes cause refusal unless
`--kill-sessions` explicitly permits their termination. A previously running
daemon is restarted afterward. A failed swap restores the original pair, and
successful updates retain uniquely named `*.old.*` backups in the installation
directory. Other state directories selected with `--home` must be stopped
before upgrading their shared binaries too. Reopen the UI after updating.

Errors print to stderr and exit nonzero. Approval request exits zero only for
an explicit approved decision, and never executes the operation itself.

Additional commands: `wmux agent hook claude|codex` consumes official JSON on stdin; `wmux git diff --staged`, `wmux git files`, `wmux git preview RELATIVE_PATH` inspect repository files. `wmux legacy ARGS...` runs the preserved Go interface. Writable UI connections own workspace input/layout leases until detach; concurrent CLI writes receive a clear error.
