# Verification report - 2026-11-19

## Startup and updater checks — 2026-12-01

The startup/path/update changes passed `cargo build --workspace --locked`,
`cargo test --workspace --locked`, `cargo fmt --all -- --check`, and
`cargo clippy --workspace --all-targets --locked -- -D warnings` on Windows
x86_64. The full suite contains 30 tests; the two real-process recovery/update
tests were rerun after the final updater environment handling change.

Linux x86_64 passed the build and all 28 tests in the cached
`rust:1.99-bookworm` Docker environment with networking disabled, a read-only
source mount and cached dependencies. Clippy also passed with warnings denied.
These checks use real Bash PTYs.

Regression coverage includes bare startup with four default PowerShell panes,
survival after UI exit, warm reuse, a new default workspace after daemon
restart, plain PowerShell prompts, drive/UNC/extended path handling, live-session
update refusal, replacing a running client, restarting the updated daemon, and
rolling back both binaries when Windows denies the daemon replacement.

[Windows terminal capture](../screenshots/wmux-windows-plain-path.txt) shows the
live daemon screen rendered at 120 by 20 cells, including `PS D:\Github\wmux>`.
It is a text capture of the shared Ratatui view, not a desktop screenshot.
The capture daemon was isolated and stopped afterward. No existing user
sessions were stopped and no public release was published.

The earlier verification report below describes the previously installed build.

The tested source is [d807c4d](https://github.com/peterkure3/wmux/commit/d807c4dc50447e0009eefae7d1e45831883fdf40).
It is installed as the default Windows WMUX 0.3.1. This is a usable migration
milestone, **not a production-complete release**; [remaining gates](limitations.md)
are explicit. No public release/tag was published.

## Final platform results

All jobs passed in [Rust native verification](https://github.com/peterkure3/wmux/actions/runs/44590233249)
and [Go verification](https://github.com/peterkure3/wmux/actions/runs/44590233139).

| Platform | Rust tests | Clippy / release build / installer |
| --- | ---: | --- |
| Windows x86_64 | 25 passed | Passed, including real ConPTY and host-job closure |
| Linux x86_64 | 25 passed | Passed, Bash/Unix PTY; also tested locally in Debian |
| Linux ARM64 | 25 passed | Passed natively on the GitHub ARM64 runner |

Go 1.27.4 passed Windows tests, Linux race tests, vet, dependency verification
and vulnerability scanning in CI. The final local Windows suite also passed
with packages serialized, followed by vet and govulncheck. The scanner reported
zero reachable vulnerabilities; it also reported vulnerabilities in imported
packages/modules that the application does not appear to call. This is not a
claim that every dependency is vulnerability-free.

Reproduction commands:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --bins --examples --locked
go mod verify
go vet ./...
go test -count=1 ./...
# Linux/cgo:
go test -race -count=1 ./...
go run golang.org/x/vuln/cmd/govulncheck@v1.6.0 ./...
```

## Implemented and exercised

Eleven Rust crates separate model/config/layout, terminal emulation, PTYs,
per-user IPC/security, SQLite, agent adapters, Git, daemon, TUI and CLI.
Real terminal cells feed Ratatui; no simulated agent output is used.

Nested splits, contiguous shared borders, full-height sidebar, workspace tabs,
focus, resize, swap, rename, zoom, close, collapsible lower panels and inspector
are connected to real daemon-owned processes. Copy mode searches retained
physical history rows in both directions; repository-confined file previews
are capped at 64 KiB. Git inspection includes working/staged changes and
untracked file names; dirty worktrees are never force-deleted.

Control connections acquire exclusive write ownership for modified workspaces
and release it on disconnect. Observers remain available. Tests cover real
shell I/O, resize, detach/reconnect, high output, process failure, daemon crash,
task persistence, protocol rejection, duplicate locks, missing agents, approval
decisions/expiry, Unicode, alternate screens and terminal device replies.
SQLite tests simulate read-only and database-full transaction failures.
UI geometry tests include 80x24, 120x40, 200x60 and small-terminal fallback.

Claude/Codex command-hook contracts are opt-in and tested through real WMUX CLI
and daemon processes: explicit approval/rejection is returned as provider JSON;
missing panes deny permission. Live paid-provider/version validation remains
open. Stop means an agent turn ended, not task/process completion. Gemini/Aider
launch normally but their permission transports are not bridged.

## Actual application captures

The following are captures of xterm running WMUX 0.3.0 at 120x40,
with four live Bash PTYs and zero agents. Keyboard focus, panel expansion and
detach were exercised; a post-detach snapshot confirmed four live processes.

![Real four-pane Rust WMUX](../screenshots/wmux-rust-linux-real.png)

![Real expanded diagnostics panel](../screenshots/wmux-rust-linux-panels.png)

The installed Windows build was separately verified with four real PowerShell
PTYs, cold startup notice, warm daemon reuse, survival after CLI exit and a
command whose computed output reached the rendered screen cells. The isolated
test daemon was stopped afterward. Its text capture is a headless rendering of
real cells, not a claim of an interactive Windows screenshot.

## Installed startup policy

Plain wmux now runs Rust 0.3.1. The preserved Go pair is in legacy/ and reports
compat-f420d14; old Go commands/sessions remain accessible through wmux legacy.
Both existing executables and configuration were preserved/backed up; existing
sessions were not stopped and no live process state was migrated.

The AC-dependent wmux-wmuxd logon task was removed. Cold startup prints its
notice in the invoking terminal, and background launch does not create a command
window. Native Windows testing confirms survival when a terminal host closes a
kill-on-close job that permits breakaway. Restrictive host policy is respected
and reported rather than bypassed. No reboot test was performed.

## Measurements

The 0.3.0 baseline results below are the continuation-* JSON files in [measurements](measurements/).
These are short development-PC samples, not performance acceptance guarantees.

| Measurement | Windows / PowerShell | Linux / Bash |
| --- | ---: | ---: |
| Native PTY echo median | 15.58 ms | 3.10 ms |
| Shell input to parsed cells median | 76.43 ms | 6.59 ms |
| Shell input maximum, ten samples | 158.42 ms | 7.46 ms |
| IPC ping mean | 0.70 ms | 0.92 ms |
| Attach snapshot mean | 2.39 ms | 1.87 ms |
| Resize acknowledgement mean | 0.56 ms | 0.62 ms |
| Headless Ratatui render mean | 1.41 ms | 0.83 ms |
| Parser throughput | 30.09 MiB/s | 22.56 MiB/s |

Idle daemon CPU measured 0% in both short samples. Windows RSS was 10,747,904
bytes; Linux RSS was 6,742,016 bytes. Under output load, one-core CPU percentages
were 44.87% and 30.76%; workloads differ (20,000 longer Windows lines versus
200,000 shorter Linux lines), so these are not throughput comparisons.
Child/agent memory and physical keyboard/display latency are excluded.

## Artifacts, fixes and limits

Checksummed Windows, Linux x86_64 and Linux ARM64 archives were produced by CI,
downloaded under build/github-artifacts/d807c4d and independently hash-verified.
Local build/rust-artifacts also contains Windows/Linux x86_64 packages. Native
local installers are included. [Installation](installation.md) documents commands.

CI exposed and resolved: an interactive PowerShell exit-test startup race;
Go's GO-2026-6859 toolchain vulnerability (upgrade to 1.27.4, minimum 1.26.11);
and PowerShell splitting an unquoted coverage filename. Local load-related
temporary-directory/PTY timing failures were recorded before the serialized
Go suite passed. Earlier screenshot locale/focus orchestration failures were
corrected and actual xterm images recaptured.

Fallow only analyzes one JavaScript integration file here. Its absent entry
point, unused-file and complexity findings are not Rust/Go architectural proof;
no source was deleted based on them. Source inspection and native tests supplied
the relevant verification.

Broader terminal/SSH/live-provider testing, arbitrary selection, richer terminal
protocols, IPC deltas, soak profiling, signed
distribution and the other documented release gates remain incomplete.

## 0.3.1 Unix I/O follow-up

Unix PTY transport now uses nonblocking, close-on-exec descriptors registered with Tokio readiness. The real Linux PTY regression exercises sixteen panes on one Tokio thread, 64 KiB binary echo, full output/input queues, timer responsiveness and descriptor/task cleanup after cancellation. Windows ConPTY I/O is unchanged. The new test brings the Linux total to 25, matching Windows. Native CI passed on Windows x86_64, Linux x86_64 and Linux ARM64 at the source commit above. The checksummed Windows CI archive was installed as 0.3.1 and passed the isolated four-PowerShell-pane test again. The preserved Go binary still reports compat-f420d14 and the installation check found zero WMUX scheduled tasks.

The first broad local builds exhausted the project disk. Only generated debug caches were removed after path/reparse-point checks; release binaries, source, session files and other projects were preserved. Subsequent Linux builds use a native Docker cache and disposable verification profiles omit debug symbols/incremental data. Docker was started on demand after its engine stopped; no startup settings were changed.

The [0.3.1 Linux release sample](measurements/unix-readiness-linux-0.3.1.json)
measured native PTY echo median 6.11 ms, input-to-cell median 16.67 ms
(maximum 20.72 ms), IPC ping mean 2.70 ms, attach snapshot mean 8.51 ms,
resize mean 4.26 ms and headless rendering mean 1.60 ms. Parser throughput was
17.54 MiB/s. Host load and cache/disk conditions differ from the baseline;
these samples do not demonstrate a latency improvement or meet a release target.
The sixteen-pane regression verifies that Unix I/O adds no OS worker threads,
remains responsive with full queues and releases tasks/descriptors on cancellation.
