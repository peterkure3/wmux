use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use wmux_core::ProcessState;
use wmux_ipc::{Reply, Request, Snapshot};

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    executable: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("wmux-recovery-{}", wmux_core::id()));
        let home = root.join("state");
        let install = root.join("install");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir(&install).unwrap();
        let source = Path::new(env!("CARGO_BIN_EXE_wmux"));
        let executable = install.join(source.file_name().unwrap());
        let daemon = if cfg!(windows) { "wmuxd.exe" } else { "wmuxd" };
        std::fs::copy(source, &executable).unwrap();
        std::fs::copy(source.with_file_name(daemon), install.join(daemon)).unwrap();
        Self {
            root,
            home,
            executable,
        }
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.executable);
        cmd.arg("--home")
            .arg(&self.home)
            .env("WMUX_REPO", "/unused-env-checkout");
        cmd
    }
    async fn snapshot(&self) -> Snapshot {
        let Reply::Snapshot(s) = wmux_ipc::call(
            &self.home,
            Request::Get {
                scrollback: BTreeMap::new(),
            },
        )
        .await
        .unwrap() else {
            panic!()
        };
        s
    }
    async fn bare(&self, expected_workspaces: usize) -> Snapshot {
        // A real no-argument invocation performs startup before entering the UI.
        // No interactive terminal is needed to inspect its resulting daemon state.
        let mut child = self
            .command()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(Reply::Snapshot(s)) = wmux_ipc::call(
                    &self.home,
                    Request::Get {
                        scrollback: BTreeMap::new(),
                    },
                )
                .await
                    && s.state.workspaces.len() == expected_workspaces
                    && s.state
                        .workspaces
                        .values()
                        .flat_map(|w| w.panes.values())
                        .any(|p| p.state == ProcessState::Running)
                {
                    break s;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        let _ = child.kill();
        let _ = child.wait();
        result.expect("bare wmux did not establish a running shell")
    }
    async fn stop(&self) {
        wmux_ipc::call(&self.home, Request::Shutdown).await.unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.home.join("daemon.lock"))
            .unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            while fs2::FileExt::try_lock_exclusive(&lock).is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.command().args(["daemon", "stop", "--force"]).output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn bare_startup_recovers_disconnected_workspaces_and_uses_plain_paths() {
    let f = Fixture::new();
    std::fs::write(f.home.join("config.toml"), "default_layout = \"grid\"\n").unwrap();
    let first = f.bare(1).await;
    let old = first.state.workspaces.keys().next().unwrap().clone();
    assert_eq!(first.state.workspaces[&old].panes.len(), 4);
    assert!(!first.state.workspaces[&old].cwd.starts_with(r"\\?\"));
    // The real default shell must survive UI exit and respond after startup.
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let s = f.snapshot().await;
            assert!(
                s.state.workspaces[&old]
                    .panes
                    .values()
                    .all(|p| p.state == ProcessState::Running)
            );
            if s.screens.values().all(|screen| {
                let text = screen.text();
                if cfg!(windows) {
                    assert!(!text.contains("Microsoft.PowerShell.Core"), "{text}");
                    assert!(!text.contains(r"\\?\"), "{text}");
                    text.contains("PS ")
                } else {
                    !text.trim().is_empty()
                }
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let warm = f.bare(1).await;
    assert_eq!(
        warm.state.workspaces[&old].panes.keys().collect::<Vec<_>>(),
        first.state.workspaces[&old]
            .panes
            .keys()
            .collect::<Vec<_>>()
    );
    f.stop().await;
    let recovered = f.bare(2).await;
    assert!(
        recovered.state.workspaces[&old]
            .panes
            .values()
            .all(|p| p.state != ProcessState::Running)
    );
    let fresh = recovered
        .state
        .workspaces
        .values()
        .find(|w| w.id != old)
        .unwrap();
    assert_eq!(fresh.name, "workspace-2");
    assert_eq!(fresh.panes.len(), 4);
    assert!(
        fresh
            .panes
            .values()
            .all(|p| p.state == ProcessState::Running)
    );
}

#[tokio::test]
async fn native_update_refuses_live_sessions_then_swaps_running_client_and_restarts_daemon() {
    let f = Fixture::new();
    let output = f
        .command()
        .args(["new", "update-test", "--detach"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let before = std::fs::read(&f.executable).unwrap();
    let source = Path::new(env!("CARGO_BIN_EXE_wmux")).parent().unwrap();
    let denied = f
        .command()
        .args(["update", "--bin-dir"])
        .arg(source)
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("live pane process"));
    assert_eq!(std::fs::read(&f.executable).unwrap(), before);
    assert!(
        f.snapshot()
            .await
            .state
            .workspaces
            .values()
            .flat_map(|w| w.panes.values())
            .all(|p| p.state == ProcessState::Running)
    );
    let updated = f
        .command()
        .args(["update", "--bin-dir"])
        .arg(source)
        .arg("--kill-sessions")
        .output()
        .unwrap();
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    assert!(String::from_utf8_lossy(&updated.stdout).contains("Installed wmux"));
    let state = f.snapshot().await;
    assert!(
        state
            .state
            .workspaces
            .values()
            .flat_map(|w| w.panes.values())
            .all(|p| p.state != ProcessState::Running)
    );
    assert_eq!(std::fs::read(&f.executable).unwrap(), before);
    assert_eq!(
        std::fs::read_dir(f.executable.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|p| p.file_name().to_string_lossy().contains(".old."))
            .count(),
        2
    );
}
