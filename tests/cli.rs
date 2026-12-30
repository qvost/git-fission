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

#[test]
fn replays_both_orders_with_binary_files_and_overlapping_context() {
    let repo = Repo::new();
    repo.write("a b", b"one\r\nkeep\r\ntwo");
    repo.write("b", b"\x00old");
    repo.write("c", b"delete");
    repo.commit();
    repo.write("a b", b"zero\r\none\r\nkeep\r\nthree");
    repo.write("b", b"\x00new");
    fs::remove_file(repo.root.join("c")).unwrap();
    repo.write("d", b"add");
    repo.commit();
    let target = repo.git(&["rev-parse", "HEAD^{tree}"]);
    let before = repo.git(&["count-objects"]);
    let args = [
        "partition",
        "--from",
        "HEAD^",
        "--take",
        "1,3,4",
        "--out",
        "../bundle",
    ];
    let report = repo.json(&args, 0);
    assert_eq!(report["split"]["reassembled_tree"], target);
    assert_eq!(repo.git(&["count-objects"]), before);
    assert_eq!(repo.json(&args, 2)["status"], "error");
    repo.git(&["checkout", "--detach", "HEAD^"]);
    for side in ["feature", "remainder"] {
        repo.git(&["reset", "--hard", "HEAD"]);
        repo.git(&["apply", "--index", &format!("../bundle/{side}.patch")]);
        assert_eq!(repo.git(&["write-tree"]), report["split"][side]["tree"]);
        let first: &[u8] = if side == "feature" {
            b"zero\r\none\r\nkeep\r\ntwo"
        } else {
            b"one\r\nkeep\r\nthree"
        };
        assert_eq!(fs::read(repo.root.join("a b")).unwrap(), first);
        repo.git(&["apply", "--index", &format!("../bundle/after-{side}.patch")]);
        assert_eq!(repo.git(&["write-tree"]), target);
    }
}

#[test]
fn rejects_invalid_selections_and_unsafe_output() {
    let repo = Repo::new();
    repo.write("file", b"old");
    repo.commit();
    repo.write("file", b"new");
    repo.write("other", b"new");
    repo.commit();
    for (out, units) in [
        ("here", "1"),
        (".git/result", "1"),
        ("../out", "0"),
        ("../out", "3"),
        ("../out", "1,2"),
    ] {
        let args = [
            "partition",
            "--from",
            "HEAD^",
            "--take",
            units,
            "--out",
            out,
        ];
        assert_eq!(repo.json(&args, 2)["status"], "error");
        assert!(!repo.root.join(out).exists());
    }
}
