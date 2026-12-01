# CLI reference

Run wmux --help and wmux <command> --help for exact options. Global --home selects
the Rust state directory; --json provides stable structured state for list,
pane list, task list and approvals.

```text
wmux [new NAME --cwd PATH --detach -- EXECUTABLE ARGS...]
wmux attach [WORKSPACE] [--read-only]
wmux list | status | doctor | config
wmux kill-session WORKSPACE [--force]
wmux daemon start | stop --force
wmux update [--release TAG] [--kill-sessions]
wmux update --repo PATH [--no-pull] [--kill-sessions]
wmux update --bin-dir PATH [--kill-sessions]
wmux pane list [-w WORKSPACE]
wmux pane split-horizontal|split-vertical [-w WORKSPACE] [--pane ID] [-- COMMAND...]
wmux pane close [-w WORKSPACE] [--pane ID] --force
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
