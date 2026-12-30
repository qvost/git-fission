use std::{
    collections::BTreeMap,
    num::NonZeroU64,
    os::{fd::AsFd, unix::process::CommandExt},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use clap::Args;
use rustix::process::{Pid, Signal, kill_process_group};
use serde::Serialize;

use crate::git::{Store, clear_git_env};

static CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Args)]
pub struct Checks {
    /// Trusted shell command that must pass on every accepted tree. Repeatable.
    #[arg(long = "check", required = true)]
    baseline: Vec<String>,
    /// Trusted test for the behavior to isolate. Exit 0 for present, 1 for absent.
    #[arg(long)]
    feature: String,
    /// Trusted remainder test. Exit 0 for present, 1 for absent.
    #[arg(long)]
    remainder: Option<String>,
    /// Time limit per shell command in seconds.
    #[arg(long, default_value = "60")]
    pub timeout: NonZeroU64,
    /// Stream check output to stderr. May reveal project data.
    #[arg(long)]
    verbose: bool,
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Exit {
    Code(i32),
    Signal,
    Timeout,
    Interrupted,
}

#[derive(Serialize, Default)]
pub struct Evidence {
    pub runs: usize,
    pub cache_hits: usize,
    by_tree: BTreeMap<String, BTreeMap<String, Exit>>,
}

pub enum Verdict {
    Pass,
    Reject(String),
    Stop(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Base,
    Target,
    Feature,
    Remainder,
}

#[derive(Clone, Copy)]
enum Expectation {
    Baseline,
    Probe(bool),
}

impl Checks {
    pub fn prepare(&self) -> Result<()> {
        ensure!(
            self.baseline
                .iter()
                .chain([&self.feature])
                .chain(self.remainder.iter())
                .all(|cmd| !cmd.trim().is_empty()),
            "empty check command"
        );
        ctrlc::set_handler(|| CANCELLED.store(true, Ordering::Relaxed))?;
        Ok(())
    }

    fn execute(&self, store: &Store, tree: &str, script: &str) -> Result<Exit> {
        if CANCELLED.load(Ordering::Relaxed) {
            return Ok(Exit::Interrupted);
        }
        let snapshot = store.checkout(tree)?;
        let mut command = Command::new("/bin/sh");
        clear_git_env(&mut command);
        command
            .current_dir(snapshot.path())
            .arg("-c")
            .arg(script)
            .env_remove("OLDPWD")
            .env_remove("PWD")
            .env(
                "GIT_CEILING_DIRECTORIES",
                snapshot.path().canonicalize()?.parent().unwrap(),
            )
            .stdin(Stdio::null())
            .process_group(0);
        if self.verbose {
            command.stdout(std::io::stderr().as_fd().try_clone_to_owned()?);
        } else {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        let mut child = command.spawn().context("could not start trusted check")?;
        let group = Pid::from_child(&child);
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                // Checks should be synchronous. Clean up accidental background jobs.
                let _ = kill_process_group(group, Signal::KILL);
                return Ok(status.code().map_or(Exit::Signal, Exit::Code));
            }
            let cancelled = CANCELLED.load(Ordering::Relaxed);
            if cancelled || started.elapsed() >= Duration::from_secs(self.timeout.get()) {
                let _ = kill_process_group(group, Signal::KILL);
                let _ = child.kill();
                child.wait()?;
                return Ok(if cancelled {
                    Exit::Interrupted
                } else {
                    Exit::Timeout
                });
            }
            thread::sleep(Duration::from_millis(4));
        }
    }

    pub fn evaluate(
        &self,
        store: &Store,
        log: &mut Evidence,
        tree: &str,
        role: Role,
    ) -> Result<Verdict> {
        let feature = (
            "feature".to_owned(),
            &self.feature,
            Expectation::Probe(matches!(role, Role::Target | Role::Feature)),
        );
        let mut commands = Vec::new();
        // Reject most candidates with the targeted test before a full build.
        if role == Role::Feature {
            commands.push(feature.clone());
        }
        for (i, cmd) in self.baseline.iter().enumerate() {
            commands.push((format!("check_{}", i + 1), cmd, Expectation::Baseline));
        }
        if role != Role::Feature {
            commands.push(feature);
        }
        if let Some(cmd) = &self.remainder {
            commands.push((
                "remainder".into(),
                cmd,
                Expectation::Probe(matches!(role, Role::Target | Role::Remainder)),
            ));
        }
        let results = log.by_tree.entry(tree.into()).or_default();
        for (name, script, expected) in commands {
            let exit = if let Some(&cached) = results.get(&name) {
                log.cache_hits += 1;
                cached
            } else {
                if self.verbose {
                    eprintln!("[{tree}] {name}");
                }
                let exit = self.execute(store, tree, script)?;
                log.runs += 1;
                results.insert(name.clone(), exit);
                exit
            };
            // Only a normal assertion failure is evidence of absence. Compilers
            // may use other exit codes for diagnostics on intermediate trees.
            let (pass, max_code) = match expected {
                Expectation::Baseline => (true, 124),
                Expectation::Probe(present) => (present, 1),
            };
            match exit {
                Exit::Code(code) if code <= max_code && (code == 0) == pass => (),
                Exit::Code(code) if code <= max_code => {
                    let expectation = if pass { "pass" } else { "fail" };
                    return Ok(Verdict::Reject(format!(
                        "{name} must {expectation} (exit {code})"
                    )));
                }
                Exit::Code(code) => return Ok(Verdict::Stop(format!("{name} exited with {code}"))),
                Exit::Timeout => return Ok(Verdict::Stop(format!("{name} timed out"))),
                Exit::Signal => return Ok(Verdict::Stop(format!("{name} killed by signal"))),
                Exit::Interrupted => return Ok(Verdict::Stop("interrupted".into())),
            }
        }
        Ok(Verdict::Pass)
    }
}
