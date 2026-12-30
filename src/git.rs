use std::{
    env, fs,
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use tempfile::TempDir;

pub fn clear_git_env(command: &mut Command) {
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
}

fn git(cwd: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    clear_git_env(&mut cmd);
    if let Some(bytes) = input {
        let mut file = tempfile::tempfile()?;
        file.write_all(bytes)?;
        file.rewind()?;
        cmd.stdin(file);
    }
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
    let mut text = String::from_utf8(git(Path::new("."), args, None)?)?;
    ensure!(
        text.pop() == Some('\n') && !text.contains('\n'),
        "expected one line from git {}",
        args[0]
    );
    Ok(text)
}

fn outside_source(path: &Path) -> Result<PathBuf> {
    let dir = path
        .canonicalize()
        .with_context(|| format!("cannot open directory {path:?}"))?;
    for flag in ["--show-toplevel", "--absolute-git-dir", "--git-common-dir"] {
        let root = source(&["rev-parse", "--path-format=absolute", flag])?;
        ensure!(
            !dir.starts_with(Path::new(&root).canonicalize()?),
            "choose a directory outside the source repository: {dir:?}"
        );
    }
    Ok(dir)
}

pub fn destination(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("expected a new directory name")?;
    let absolute = env::current_dir()?.join(path);
    let dir = outside_source(absolute.parent().context("missing parent directory")?)?.join(name);
    ensure!(
        dir.symlink_metadata().is_err(),
        "output already exists: {dir:?}"
    );
    Ok(dir)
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
        let parent =
            outside_source(&env::temp_dir()).context("invalid temporary directory (TMPDIR)")?;
        let store = Self(
            tempfile::Builder::new()
                .prefix("fission-")
                .tempdir_in(parent)?,
        );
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
        git(self.0.path(), args, None)
    }

    pub fn feed(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        git(self.0.path(), args, Some(input))
    }

    pub fn write_tree(&self) -> Result<String> {
        Ok(String::from_utf8(self.run(&["write-tree"])?)?.trim().into())
    }

    pub fn check_modes(&self, tree: &str) -> Result<()> {
        let listing = self.run(&["ls-tree", "-rz", tree])?;
        for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            ensure!(
                entry.starts_with(b"100644 ") || entry.starts_with(b"100755 "),
                "checks require regular files, found a symlink or submodule: {:?}",
                String::from_utf8_lossy(entry)
            );
        }
        Ok(())
    }

    pub fn checkout(&self, tree: &str) -> Result<TempDir> {
        let dir = tempfile::Builder::new()
            .prefix("fission-check-")
            .tempdir()?;
        let work = dir.path().canonicalize()?;
        self.run(&["read-tree", tree])?;
        self.run(&[
            &format!(
                "--work-tree={}",
                work.to_str().context("non-UTF-8 temporary directory")?
            ),
            "checkout-index",
            "--all",
        ])?;
        Ok(dir)
    }
}
