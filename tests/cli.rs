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

fn pair() -> Repo {
    let repo = Repo::new();
    repo.write(
        "lib.ts",
        b"export const a = 0\n// keep\nexport const b = 0\n",
    );
    repo.commit();
    repo.write(
        "lib.ts",
        b"export const a = 1\n// keep\nexport const b = 1\n",
    );
    repo.commit();
    repo
}

fn split<'a>(feature: &'a str, check: &'a str) -> Vec<&'a str> {
    vec![
        "split",
        "--from",
        "HEAD^",
        "--check",
        check,
        "--feature",
        feature,
        "--out",
        "../out",
    ]
}

const A: &str = "grep -q 'a = 1' lib.ts";
const B: &str = "grep -q 'b = 1' lib.ts";

#[test]
fn finds_minimum_and_checks_both_sides_in_fresh_snapshots() {
    let repo = pair();
    repo.write("lib.ts", b"staged");
    repo.git(&["add", "lib.ts"]);
    repo.write("lib.ts", b"unstaged");
    repo.write("untracked", b"untouched");
    let before = [".git/index", "lib.ts", "untracked", ".git/HEAD"]
        .map(|p| fs::read(repo.root.join(p)).unwrap());
    let refs = repo.git(&["show-ref"]);
    let objects = repo.git(&["count-objects"]);
    let mut args = split(
        B,
        "test ! -e .git && test ! -e untracked && echo secret-sentinel && echo changed >lib.ts",
    );
    args.extend(["--check", "grep -q keep lib.ts", "--remainder", A]);
    let result = repo.json(&args, 0);
    assert_eq!(result["status"], "verified");
    assert_eq!(result["search"]["minimum_proven"], true);
    assert_eq!(result["search"]["attempts"], 2);
    assert_eq!(
        result["search"]["trials"][0]["units"],
        serde_json::json!([1])
    );
    assert_eq!(result["checks"]["cache_hits"], 1);
    assert_eq!(result["split"]["feature"]["units"], serde_json::json!([2]));
    assert_eq!(
        result["split"]["remainder"]["units"],
        serde_json::json!([1])
    );
    for (name, expected) in [("feature", 0), ("remainder", 1)] {
        let tree = result["split"][name]["tree"].as_str().unwrap();
        let checks = &result["checks"]["by_tree"][tree];
        assert_eq!(checks["check_1"]["code"], 0);
        assert_eq!(checks["check_2"]["code"], 0);
        assert_eq!(checks["feature"]["code"], expected);
        assert_eq!(checks["remainder"]["code"], 1 - expected);
    }
    let bytes = fs::read_to_string(repo.root.join("../out/evidence.json")).unwrap();
    assert!(!bytes.contains("secret-sentinel"));
    assert_eq!(result, serde_json::from_str::<Value>(&bytes).unwrap());
    assert_eq!(repo.git(&["show-ref"]), refs);
    assert_eq!(repo.git(&["count-objects"]), objects);
    assert_eq!(
        before,
        [".git/index", "lib.ts", "untracked", ".git/HEAD"]
            .map(|p| fs::read(repo.root.join(p)).unwrap())
    );
    assert_eq!(
        repo.git(&["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
}

#[test]
fn rejects_a_broken_complement_even_if_the_feature_works() {
    let repo = pair();
    let check = "grep -q 'b = 0' lib.ts || grep -q 'a = 1' lib.ts";
    let result = repo.json(&split(A, check), 1);
    assert_eq!(result["status"], "unsplittable");
    assert_eq!(result["search"]["attempts"], 2);
    assert!(
        result["search"]["trials"][0]["result"]
            .as_str()
            .unwrap()
            .starts_with("remainder: check_1")
    );
    assert!(!repo.root.join("../out").exists());
}

#[test]
fn rejects_a_leaking_feature_on_the_other_side() {
    let repo = pair();
    let r = repo.json(&split("grep -q '= 1' lib.ts", "true"), 1);
    assert_eq!(r["status"], "unsplittable");
    assert!(
        r["search"]["trials"]
            .as_array()
            .unwrap()
            .iter()
            .all(|trial| trial["result"]
                .as_str()
                .unwrap()
                .contains("remainder: feature must fail"))
    );
}

#[test]
fn exhausted_budget_and_broken_commands_are_not_negative_proofs() {
    let repo = pair();
    let mut args = split(B, "true");
    args.extend(["--budget", "1"]);
    let result = repo.json(&args, 3);
    assert_eq!(result["status"], "inconclusive");
    assert_eq!(result["search"]["minimum_proven"], false);
    assert_eq!(result["search"]["attempts"], 1);
    for (feature, check, expected) in [
        ("exit 127", "true", "exited with 127"),
        (A, "kill -TERM $$", "signal"),
    ] {
        let r = repo.json(&split(feature, check), 3);
        assert!(r["reason"].as_str().unwrap().contains(expected));
    }
    assert!(!repo.root.join("../out").exists());
}

#[test]
fn preflight_rejects_weak_or_impossible_tests_and_broken_baselines() {
    let repo = pair();
    for (feature, check, reason) in [
        ("true", "true", "base: feature must fail"),
        ("false", "true", "target: feature must pass"),
        (A, "false", "base: check_1"),
        (A, "grep -q 'b = 0' lib.ts", "target: check_1"),
    ] {
        let r = repo.json(&split(feature, check), 2);
        assert_eq!(r["status"], "invalid_checks");
        assert!(r["reason"].as_str().unwrap().starts_with(reason));
        assert_eq!(r["search"]["attempts"], 0);
    }
    assert!(!repo.root.join("../out").exists());
}

#[test]
fn timeout_stops_a_process_group_and_writes_no_bundle() {
    let repo = pair();
    let mut args = split(A, "sleep 20 & wait");
    args.extend(["--timeout", "1"]);
    let start = std::time::Instant::now();
    let r = repo.json(&args, 3);
    assert!(start.elapsed().as_secs() < 10);
    assert_eq!(r["reason"], "base: check_1 timed out");
    assert!(!repo.root.join("../out").exists());
}

#[test]
fn refuses_symlink_snapshots_before_running_checks() {
    let repo = pair();
    std::os::unix::fs::symlink("../external", repo.root.join("link")).unwrap();
    repo.commit();
    let r = repo.json(&split(A, "exit 127"), 2);
    assert!(r["message"].as_str().unwrap().contains("symlink"));
}
