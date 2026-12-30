use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

use serde_json::Value;
use tempfile::TempDir;

struct Repo {
    _temp: TempDir,
    root: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project with spaces");
        fs::create_dir(&root).unwrap();
        let repo = Self { _temp: temp, root };
        repo.git(&["init", "--template=", "-b", "main"]);
        repo
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.root.join(name), bytes).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(&self.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim_end().into()
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", "fixture"]);
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_git-fission"))
            .current_dir(&self.root)
            .arg("--json")
            .args(args)
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str], exit: i32) -> Value {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(exit), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[test]
fn inspect_uses_commits_and_literal_paths() {
    let repo = Repo::new();
    let name = "file [1]\t.ts";
    repo.write(name, b"one\nkeep\ntwo");
    repo.write("image", b"\0abc");
    repo.commit();
    repo.write(name, b"zero\none\nkeep");
    repo.write("image", b"\0xyz");
    repo.commit();
    repo.write(name, b"uncommitted");
    repo.git(&["add", "-A"]);
    let all = repo.json(&["inspect", "--from", "HEAD^"], 0);
    assert_eq!(all["unit_count"], 3);
    assert!(all["files"][1]["units"][0]["edit"].is_null());
    let scoped = repo.json(&["inspect", "--from", "HEAD^", "--path", name], 0);
    assert_eq!(scoped["files"][0]["path"], name);
    assert_eq!(scoped["files"][0]["units"][1]["id"], 2);
    assert_eq!(scoped["omitted_paths"][0], "image");
    assert_eq!(repo.git(&["show", &format!(":{name}")]), "uncommitted");
    assert_eq!(
        repo.json(&["inspect", "--from", "HEAD^", "--path", "*"], 2)["status"],
        "error"
    );
    assert_eq!(
        repo.json(&["inspect", "--from=--bad"], 2)["status"],
        "error"
    );
}
