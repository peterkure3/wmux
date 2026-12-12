use std::{collections::BTreeMap, path::PathBuf, process::Command};
use wmux_ipc::{Reply, Request};
struct Cleanup {
    home: PathBuf,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = Command::new(env!("CARGO_BIN_EXE_wmux"))
            .args([
                "--home",
                &self.home.to_string_lossy(),
                "daemon",
                "stop",
                "--force",
            ])
            .output();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn concurrent_workspace_ensure_is_retry_safe() {
    let home = std::env::temp_dir().join(format!("wmux-ensure-{}", wmux_core::id()));
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    let shell = if cfg!(windows) {
        r#"["cmd.exe", "/d", "/q"]"#
    } else {
        r#"["/bin/bash", "--noprofile", "--norc"]"#
    };
    std::fs::write(home.join("config.toml"), format!("shell = {shell}\n")).unwrap();
    let cli = || {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_wmux"));
        cli.arg("--home").arg(&home).current_dir(&home);
        cli
    };
    let ensure = || {
        let mut cli = cli();
        cli.args(["workspace", "ensure", "shared", "--json"]);
        cli
    };
    let parse = |output: std::process::Output, code| {
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let spawn = || {
        ensure()
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = spawn();
    let second = spawn();
    let first = parse(first.wait_with_output().unwrap(), 0);
    let second = parse(second.wait_with_output().unwrap(), 0);
    assert_ne!(first["created"], second["created"]);
    let id = first["workspace_id"].as_str().unwrap();
    assert_eq!(second["workspace_id"], id);

    let conflict = parse(
        ensure().args(["--", "different-command"]).output().unwrap(),
        5,
    );
    assert_eq!(conflict["error"], "conflict");
    assert_eq!(conflict["existing_id"], id);
    std::fs::create_dir(home.join("other")).unwrap();
    let conflict = parse(ensure().args(["--cwd", "other"]).output().unwrap(), 5);
    assert_eq!(conflict["existing_id"], id);
    let state = parse(cli().args(["list", "--json"]).output().unwrap(), 0);
    assert_eq!(state["workspaces"].as_object().unwrap().len(), 1);
    assert_eq!(
        state["workspaces"][id]["panes"].as_object().unwrap().len(),
        1
    );

    assert!(
        cli()
            .args(["daemon", "stop", "--force"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(home.join("daemon.lock"))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while fs2::FileExt::try_lock_exclusive(&lock).is_err() {
        assert!(std::time::Instant::now() < deadline, "daemon did not stop");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    drop(lock);
    let resumed = parse(ensure().output().unwrap(), 0);
    assert_eq!(resumed["workspace_id"], id);
    assert_eq!(resumed["created"], false);
}

#[tokio::test]
async fn json_launch_contract() {
    let home = std::env::temp_dir().join(format!("wmux-json-{}", wmux_core::id()));
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    let shell = if cfg!(windows) {
        r#"["cmd.exe", "/d", "/q"]"#
    } else {
        r#"["/bin/bash", "--noprofile", "--norc"]"#
    };
    std::fs::write(
        home.join("config.toml"),
        format!("shell = {shell}\n[agents]\nfixture = {shell}\n"),
    )
    .unwrap();
    let run = |args: &[&str], code, error: Option<&str>| {
        let output = Command::new(env!("CARGO_BIN_EXE_wmux"))
            .arg("--home")
            .arg(&home)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{stderr}");
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        if let Some(error) = error {
            assert_eq!(json["error"], error);
            assert!(!stderr.is_empty());
            assert!(!json["message"].as_str().unwrap().is_empty());
        }
        json
    };
    run(&["new"], 2, Some("usage"));
    run(&["new", "interactive"], 2, Some("usage"));
    run(&["list"], 7, Some("daemon_unavailable"));
    let created = run(&["new", "example", "--detach"], 0, None);
    let workspace = created["workspace_id"].as_str().unwrap();
    run(&["new", "example", "--detach"], 5, Some("conflict"));
    run(
        &["agent", "spawn", "fixture", "-w", "missing"],
        3,
        Some("not_found"),
    );
    let spawn = ["agent", "spawn", "fixture", "-w", workspace];
    let launched = run(&spawn, 0, None);
    assert_eq!(launched["workspace_id"], workspace);
    assert_eq!(launched["agent"], "fixture");
    let pane = launched["pane_id"].as_str().unwrap();
    let panes = run(&["pane", "list", "-w", workspace], 0, None);
    assert_eq!(panes[pane]["agent"], "fixture");
    let mut control = wmux_ipc::Control::connect(&home).await.unwrap();
    control
        .call(Request::Focus {
            workspace: workspace.into(),
            pane: pane.into(),
        })
        .await
        .unwrap();
    run(&spawn, 6, Some("workspace_busy"));
    let close = ["pane", "close", "-w", workspace, "--pane", pane];
    let preview = run(&[close.as_slice(), &["--dry-run"]].concat(), 0, None);
    assert_eq!(preview["action"], "close_pane");
    assert_eq!(preview["pane_ids"], serde_json::json!([pane]));
    let preview = run(&["kill-session", workspace, "--dry-run"], 0, None);
    assert_eq!(preview["action"], "kill_session");
    assert_eq!(preview["pane_ids"].as_array().unwrap().len(), 2);
    run(&close, 2, Some("usage"));
    run(
        &["pane", "wait", pane, "--timeout", "1"],
        8,
        Some("request_timeout"),
    );
    run(&["pane", "read", pane, "--lines", "201"], 2, Some("usage"));
    let output = run(&["pane", "read", pane, "--lines", "1"], 0, None);
    assert_eq!(output["pane_id"], pane);
    assert!(output["lines"].as_array().unwrap().len() <= 1);
    assert!(output["truncated"].is_boolean());

    let exit = if cfg!(windows) {
        "exit /b 7\r"
    } else {
        "exit 7\r"
    };
    control
        .call(Request::Input {
            pane: pane.into(),
            data: exit.as_bytes().to_vec(),
        })
        .await
        .unwrap();
    let stopped = run(&["pane", "wait", pane, "--timeout", "15"], 0, None);
    assert_eq!(stopped["state"], "Failed");
    assert_eq!(stopped["exit_code"], 7);
    control
        .call(Request::Close {
            workspace: workspace.into(),
            pane: pane.into(),
        })
        .await
        .unwrap();
    drop(control);
    run(&["pane", "read", pane], 3, Some("not_found"));
}

#[tokio::test(flavor = "current_thread")]
async fn on_demand_startup_reports_to_caller_and_survives_cli_exit() {
    let home = std::env::temp_dir().join(format!("wmux-cli-start-{}", wmux_core::id()));
    std::fs::create_dir_all(&home).unwrap();
    let shell = if cfg!(windows) {
        "shell = [\"cmd.exe\", \"/d\", \"/q\"]"
    } else {
        "shell = [\"/bin/bash\", \"--noprofile\", \"--norc\"]"
    };
    std::fs::write(home.join("config.toml"), shell).unwrap();
    let cleanup = Cleanup { home: home.clone() };
    let run = |name: &str| {
        Command::new(env!("CARGO_BIN_EXE_wmux"))
            .args(["--home", &home.to_string_lossy(), "new", name, "--detach"])
            .output()
            .unwrap()
    };
    let first = run("first");
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stderr).contains("wmuxd started in background"));
    assert!(matches!(
        wmux_ipc::call(&home, Request::Ping).await.unwrap(),
        Reply::Pong
    ));
    let second = run("second");
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert!(!String::from_utf8_lossy(&second.stderr).contains("started in background"));
    let Reply::Snapshot(snapshot) = wmux_ipc::call(
        &home,
        Request::Get {
            scrollback: BTreeMap::new(),
        },
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert_eq!(snapshot.state.workspaces.len(), 2);
    let pane = snapshot
        .state
        .workspaces
        .values()
        .next()
        .unwrap()
        .focused
        .clone()
        .unwrap();
    let template: serde_json::Value = serde_json::from_str(include_str!(
        "../../../integrations/rust/codex-hooks.example.json"
    ))
    .unwrap();
    let hooks = template["hooks"].as_object().unwrap();
    assert_eq!(hooks.len(), 4);
    let codex_command = |event: &str| {
        let handler = hooks[event][0]["hooks"][0]["command"].as_str().unwrap();
        let mut args = handler.split_whitespace();
        assert_eq!(args.next(), Some("wmux"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_wmux"));
        command
            .arg("--home")
            .arg(&home)
            .args(args)
            .args(["--pane", &pane]);
        command
    };
    for (event, activity) in [
        ("SessionStart", wmux_core::AgentActivity::Unknown),
        ("UserPromptSubmit", wmux_core::AgentActivity::Running),
        ("Stop", wmux_core::AgentActivity::Idle),
    ] {
        use std::io::Write;
        let mut hook = codex_command(event)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        write!(
            hook.stdin.take().unwrap(),
            "{{\"hook_event_name\":\"{event}\"}}"
        )
        .unwrap();
        let output = hook.wait_with_output().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        let Reply::Snapshot(snapshot) = wmux_ipc::call(
            &home,
            Request::Get {
                scrollback: BTreeMap::new(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected snapshot")
        };
        let current = snapshot
            .state
            .workspaces
            .values()
            .find_map(|w| w.panes.get(&pane))
            .unwrap();
        assert_eq!(current.activity, activity);
        assert_eq!(current.state, wmux_core::ProcessState::Running);
    }
    // Exercise the supported hook JSON contracts through real CLI processes.
    // No provider executable or network request is used by this contract test.
    for (provider, approve) in [("claude", true), ("codex", false)] {
        use std::io::Write;
        let mut command = if provider == "codex" {
            codex_command("PermissionRequest")
        } else {
            let mut command = Command::new(env!("CARGO_BIN_EXE_wmux"));
            command.args([
                "--home",
                &home.to_string_lossy(),
                "agent",
                "hook",
                provider,
                "--pane",
                &pane,
            ]);
            command
        };
        let mut child = command
            .args(["--ttl", "10"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(br#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"git status","api_key":"do-not-store"}}"#).unwrap();
        let approval = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let Reply::Snapshot(s) = wmux_ipc::call(
                    &home,
                    Request::Get {
                        scrollback: BTreeMap::new(),
                    },
                )
                .await
                .unwrap() else {
                    panic!()
                };
                if let Some(a) = s
                    .state
                    .approvals
                    .iter()
                    .find(|a| a.status == wmux_core::ApprovalStatus::Pending)
                {
                    assert!(a.details.contains("git status"));
                    assert!(!a.details.contains("do-not-store"));
                    break a.id.clone();
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        wmux_ipc::call(
            &home,
            Request::ApprovalDecide {
                id: approval,
                approve,
            },
        )
        .await
        .unwrap();
        let output = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap())
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            json["hookSpecificOutput"]["decision"]["behavior"],
            if approve { "allow" } else { "deny" }
        );
    }
    // A valid permission event whose daemon/pane is unavailable must explicitly
    // deny, never fall through to an implicit allow or start another daemon.
    let output = tokio::task::spawn_blocking({ let home = home.clone(); move || {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_wmux"))
            .args(["--home", &home.to_string_lossy(), "agent", "hook", "claude", "--pane", "missing"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(br#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"echo safe"}}"#).unwrap();
        child.wait_with_output().unwrap()
    }}).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["hookSpecificOutput"]["decision"]["behavior"], "deny");
    drop(cleanup);
}
