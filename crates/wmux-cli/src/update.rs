//! Native GitHub release updates, with explicit local build/install options.
mod release;
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use wmux_ipc::{Reply, Request};

#[derive(Args)]
pub struct Options {
    /// Build this source checkout instead of downloading a GitHub release.
    #[arg(long, conflicts_with_all = ["bin_dir", "release"])]
    repo: Option<PathBuf>,
    /// Build local source without pulling (requires a checkout).
    #[arg(long, requires = "repo")]
    no_pull: bool,
    /// Install an already verified native Rust wmux/wmuxd pair instead of building.
    #[arg(long)]
    bin_dir: Option<PathBuf>,
    /// GitHub release tag; defaults to the latest native Rust release (including previews).
    #[arg(long, conflicts_with = "bin_dir")]
    release: Option<String>,
    /// Stop the running daemon even when this terminates live pane processes.
    #[arg(long)]
    kill_sessions: bool,
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(parent: &Path) -> Result<Self> {
        let path = parent.join(format!(".wmux-update-{}", wmux_core::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn names() -> [&'static str; 2] {
    if cfg!(windows) {
        ["wmux.exe", "wmuxd.exe"]
    } else {
        ["wmux", "wmuxd"]
    }
}
fn run_command(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("cannot run {command:?}"))?;
    ensure!(status.success(), "{command:?} failed with {status}");
    Ok(())
}
fn is_checkout(path: &Path) -> bool {
    path.join("crates/wmux-cli/Cargo.toml").is_file()
        && path.join("crates/wmux-daemon/Cargo.toml").is_file()
        && path.join("Cargo.lock").is_file()
}
async fn binary_version(executable: &Path, probe_home: &Path) -> Result<String> {
    let mut child = Command::new(executable)
        .arg("--version")
        .env("WMUX_HOME", probe_home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        while child.try_wait()?.is_none() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await;
    if !matches!(result, Ok(Ok(()))) {
        let _ = child.kill();
        let _ = child.wait();
        bail!(
            "{} did not report its version; supply a matching Rust binary pair",
            executable.display()
        );
    }
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "{} --version failed",
        executable.display()
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}
fn build(options: &Options, scratch: &Path) -> Result<PathBuf> {
    let repo = options
        .repo
        .as_ref()
        .context("source builds require --repo")?;
    ensure!(
        is_checkout(repo),
        "{} is not a Rust wmux checkout",
        repo.display()
    );
    if !options.no_pull {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["status", "--porcelain"])
            .output()?;
        ensure!(
            output.status.success() && output.stdout.is_empty(),
            "checkout must be clean before pulling; use --no-pull to build local changes"
        );
        run_command(
            Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(["pull", "--ff-only"]),
        )?;
    }
    let target = scratch.join("target");
    eprintln!("wmux update: building Rust binaries (requires Cargo and native build tools)");
    run_command(
        Command::new("cargo")
            .current_dir(repo)
            .args([
                "build",
                "--release",
                "--locked",
                "-p",
                "wmux-cli",
                "-p",
                "wmux-daemon",
                "--target-dir",
            ])
            .arg(&target),
    )?;
    Ok(target.join("release"))
}

// Stage complete files on the destination volume before touching either binary.
// Renaming a running Windows executable is permitted; overwriting it is not.
fn install_pair(stage: &Path, destination: &Path) -> Result<()> {
    let names = names();
    for name in names {
        ensure!(stage.join(name).is_file(), "missing staged {name}");
        ensure!(destination.join(name).is_file(), "missing installed {name}");
    }
    let stamp = wmux_core::id();
    let mut changed: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| -> Result<()> {
        for name in names {
            let dest = destination.join(name);
            let backup = destination.join(format!("{name}.old.{stamp}"));
            fs::rename(&dest, &backup)
                .with_context(|| format!("cannot back up {}", dest.display()))?;
            changed.push((dest.clone(), backup));
            fs::rename(stage.join(name), dest)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        for (dest, backup) in changed.iter().rev() {
            if dest.exists()
                && let Err(e) = fs::remove_file(dest)
            {
                failures.push(format!("{}: {e}", dest.display()));
                continue;
            }
            if let Err(e) = fs::rename(backup, dest) {
                failures.push(format!(
                    "restore {} to {}: {e}",
                    backup.display(),
                    dest.display()
                ));
            }
        }
        if !failures.is_empty() {
            bail!("{error:#}; rollback failed: {}", failures.join("; "));
        }
        return Err(error.context("installation rolled back"));
    }
    eprintln!("wmux update: previous binaries retained as *.old.{stamp}");
    Ok(())
}

pub async fn run(home: &Path, options: Options) -> Result<()> {
    let executable = std::env::current_exe()?;
    let executable = fs::canonicalize(executable)?;
    let destination = executable.parent().context("missing install directory")?;
    let work = Scratch::new(&std::env::temp_dir())?;
    let (source, expected_version) = if let Some(path) = &options.bin_dir {
        (fs::canonicalize(path)?, None)
    } else if options.repo.is_some() {
        (build(&options, &work.0)?, None)
    } else {
        let directory = work.0.join("release");
        let tag = options.release.clone();
        let package =
            tokio::task::spawn_blocking(move || release::fetch(tag.as_deref(), &directory))
                .await??;
        let Some((path, version)) = package else {
            return Ok(());
        };
        (path, Some(format!("wmux {version}")))
    };
    let scratch = Scratch::new(destination).context("installation directory must be writable")?;
    let stage = scratch.0.join("stage");
    fs::create_dir(&stage)?;
    for name in names() {
        let from = source.join(name);
        ensure!(
            fs::metadata(&from)
                .with_context(|| format!("missing {}", from.display()))?
                .len()
                > 0,
            "empty binary: {}",
            from.display()
        );
        fs::copy(from, stage.join(name))?;
    }
    let probe_home = scratch.0.join("version-probe");
    let version = binary_version(&stage.join(names()[0]), &probe_home).await?;
    if let Some(expected) = expected_version {
        ensure!(
            version == expected,
            "release version mismatch: expected {expected}, got {version}; binaries unchanged"
        );
    }
    ensure!(
        version.starts_with("wmux "),
        "source must contain a native Rust wmux binary"
    );
    let daemon_version = binary_version(&stage.join(names()[1]), &probe_home).await?;
    ensure!(
        daemon_version.strip_prefix("wmuxd ") == version.strip_prefix("wmux "),
        "client/daemon version mismatch: {version}, {daemon_version}; binaries unchanged"
    );

    wmux_security::private_dir(home)?;
    let lockpath = home.join("daemon.lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lockpath)?;
    wmux_security::private_file(&lockpath)?;
    let was_running = fs2::FileExt::try_lock_exclusive(&lock).is_err();
    if was_running {
        let snapshot = super::snapshot(home)
            .await
            .context("cannot inspect running daemon; stop it before updating")?;
        let live = snapshot
            .state
            .workspaces
            .values()
            .flat_map(|w| w.panes.values())
            .filter(|p| {
                matches!(
                    p.state,
                    wmux_core::ProcessState::Running | wmux_core::ProcessState::Starting
                )
            })
            .count();
        ensure!(
            live == 0 || options.kill_sessions,
            "{live} live pane process(es); finish them first or pass --kill-sessions to terminate them; binaries unchanged"
        );
        ensure!(
            matches!(wmux_ipc::call(home, Request::Shutdown).await?, Reply::Ok),
            "invalid shutdown response"
        );
        tokio::time::timeout(Duration::from_secs(15), async {
            while fs2::FileExt::try_lock_exclusive(&lock).is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("daemon did not stop; binaries unchanged")?;
    }
    let result = install_pair(&stage, destination);
    drop(lock); // Daemon startup must not race installation of the binary pair.
    if let Err(e) = result {
        if was_running && let Err(restart) = super::start(home).await {
            return Err(e.context(format!("daemon restart also failed: {restart:#}")));
        }
        return Err(e);
    }
    if was_running {
        super::start(home)
            .await
            .context("binaries updated but daemon restart failed")?;
    }
    println!("Installed {version}. Reopen wmux to use the updated client.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_to_github_and_requires_explicit_local_build_options() {
        use clap::Parser;
        let parsed = crate::Cli::try_parse_from(["wmux", "update"]).unwrap();
        let Some(crate::Command::Update(options)) = parsed.command else {
            panic!()
        };
        assert!(options.repo.is_none() && options.bin_dir.is_none() && options.release.is_none());
        assert!(crate::Cli::try_parse_from(["wmux", "update", "--no-pull"]).is_err());
        assert!(
            crate::Cli::try_parse_from(["wmux", "update", "--repo", ".", "--release", "latest"])
                .is_err()
        );
    }
    #[test]
    fn replaces_both_binaries_and_preserves_backups() {
        let scratch = Scratch::new(&std::env::temp_dir()).unwrap();
        let stage = scratch.0.join("stage");
        let dest = scratch.0.join("installed");
        fs::create_dir(&stage).unwrap();
        fs::create_dir(&dest).unwrap();
        for name in names() {
            fs::write(stage.join(name), "new").unwrap();
            fs::write(dest.join(name), "old").unwrap();
        }
        install_pair(&stage, &dest).unwrap();
        for name in names() {
            assert_eq!(fs::read_to_string(dest.join(name)).unwrap(), "new");
        }
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 4);
        // An incomplete pair cannot change either installed binary.
        fs::write(stage.join(names()[0]), "partial").unwrap();
        assert!(install_pair(&stage, &dest).is_err());
        for name in names() {
            assert_eq!(fs::read_to_string(dest.join(name)).unwrap(), "new");
        }
    }

    #[cfg(windows)]
    #[test]
    fn locked_daemon_rolls_back_the_already_replaced_client() {
        use std::os::windows::fs::OpenOptionsExt;
        let scratch = Scratch::new(&std::env::temp_dir()).unwrap();
        let stage = scratch.0.join("stage");
        let dest = scratch.0.join("installed");
        fs::create_dir(&stage).unwrap();
        fs::create_dir(&dest).unwrap();
        for name in names() {
            fs::write(stage.join(name), "new").unwrap();
            fs::write(dest.join(name), "old").unwrap();
        }
        let _locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dest.join(names()[1]))
            .unwrap();
        assert!(install_pair(&stage, &dest).is_err());
        for name in names() {
            assert_eq!(fs::read_to_string(dest.join(name)).unwrap(), "old");
        }
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
    }
}
