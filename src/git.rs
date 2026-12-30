use std::{env, fs, path::Path, process::Command};

use anyhow::{Context, Result, ensure};
use tempfile::TempDir;

pub fn clear_git_env(command: &mut Command) {
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
}

fn git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    clear_git_env(&mut cmd);
    let output = cmd
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args)
        .output()
        .context("could not run git")?;
    ensure!(
        output.status.success(),
        "git {} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    Ok(output.stdout)
}

fn source(args: &[&str]) -> Result<String> {
    let mut text = String::from_utf8(git(Path::new("."), args)?)?;
    ensure!(
        text.pop() == Some('\n') && !text.contains('\n'),
        "expected one line from git {}",
        args[0]
    );
    Ok(text)
}

pub fn resolve(rev: &str) -> Result<String> {
    source(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{rev}^{{tree}}"),
    ])
    .with_context(|| format!("cannot resolve tree {rev:?}"))
}

// Only rev-parse touches the source repository. All other Git commands run in
// this disposable repository, with a private index, config and object database.
pub struct Store(TempDir);

impl Store {
    pub fn open() -> Result<Self> {
        let objects = source(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ])?;
        let format = source(&["rev-parse", "--show-object-format"])?;
        let store = Self(tempfile::Builder::new().prefix("fission-").tempdir()?);
        store.run(&[
            "init",
            "--bare",
            "--template=",
            &format!("--object-format={format}"),
        ])?;
        fs::write(
            store.0.path().join("objects/info/alternates"),
            format!("{objects}\n"),
        )?;
        Ok(store)
    }

    pub fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        git(self.0.path(), args)
    }
}
