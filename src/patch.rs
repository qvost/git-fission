use std::{
    fs,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;

use crate::tree::{Builder, Selection, complement};

#[derive(Serialize)]
pub struct Side {
    pub units: Selection,
    pub tree: String,
}

#[derive(Serialize)]
pub struct Split {
    pub feature: Side,
    pub remainder: Side,
    pub reassembled_tree: String,
}

pub struct Bundle {
    pub split: Split,
    files: Vec<(&'static str, Vec<u8>)>,
}

impl Bundle {
    pub fn load(builder: &Builder, directory: &Path) -> Result<Self> {
        let report: Value = serde_json::from_slice(&read_file(directory, "evidence.json")?)
            .context("invalid evidence.json")?;
        ensure!(report["schema"] == 1, "unsupported evidence schema");
        ensure!(
            report["diff"] == serde_json::to_value(builder.diff)?,
            "bundle does not describe this diff, check --from, --to and --path"
        );
        // Never take revisions, paths, or commands from a saved report.
        let units = serde_json::from_value(report["split"]["feature"]["units"].clone())
            .context("missing or invalid feature units")?;
        let bundle = Self::build(builder, units)?;
        ensure!(
            report["split"] == serde_json::to_value(&bundle.split)?,
            "recorded split disagrees with the selected units"
        );
        // build has already replayed all four canonical byte streams. Require
        // byte equality, including any unapplied data after the last hunk.
        for (name, bytes) in &bundle.files {
            ensure!(
                read_file(directory, name)? == *bytes,
                "{name} differs from the regenerated patch"
            );
        }
        Ok(bundle)
    }

    pub fn build(builder: &Builder, units: Selection) -> Result<Self> {
        let diff = builder.diff;
        ensure!(
            units.iter().all(|id| (1..=diff.unit_count).contains(id)),
            "unknown unit ID, run git fission inspect"
        );
        let other = complement(diff.unit_count, &units);
        ensure!(
            !units.is_empty() && !other.is_empty(),
            "both sides must contain changes"
        );
        let feature = Side {
            tree: builder.tree(&units)?,
            units,
        };
        let remainder = Side {
            tree: builder.tree(&other)?,
            units: other,
        };
        let mut files = Vec::new();
        let store = builder.store;
        let goal = &builder.scoped_tree;
        let base = &diff.base_tree;
        // Neighboring edits can invalidate each other's context. Generate a
        // normal context diff for each of the four edges, then replay its bytes.
        for (name, from, to) in [
            ("feature.patch", base, &feature.tree),
            ("remainder.patch", base, &remainder.tree),
            ("after-feature.patch", &feature.tree, goal),
            ("after-remainder.patch", &remainder.tree, goal),
        ] {
            let bytes = store.run(&[
                "diff-tree",
                "-r",
                "--binary",
                "--full-index",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                from,
                to,
            ])?;
            store.run(&["read-tree", from])?;
            store
                .feed(&["apply", "--cached", "--whitespace=nowarn", "-"], &bytes)
                .with_context(|| format!("could not replay {name}"))?;
            ensure!(
                store.write_tree()? == *to,
                "{name} replay produced a different tree"
            );
            files.push((name, bytes));
        }
        Ok(Self {
            split: Split {
                feature,
                remainder,
                reassembled_tree: goal.clone(),
            },
            files,
        })
    }

    pub fn save(&self, out: &Path, report: &str) -> Result<()> {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(out)
            .with_context(|| format!("cannot create {out:?}"))?;
        for (name, bytes) in &self.files {
            create_file(out, name, bytes)?;
        }
        create_file(out, "evidence.json", report.as_bytes())
    }
}

fn read_file(directory: &Path, name: &str) -> Result<Vec<u8>> {
    let path = directory.join(name);
    ensure!(
        path.symlink_metadata()
            .with_context(|| format!("cannot open {name}"))?
            .is_file(),
        "expected a regular file for {name}"
    );
    fs::read(path).with_context(|| format!("cannot read {name}"))
}

fn create_file(directory: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    fs::OpenOptions::new()
        .write(true)
        .mode(0o600)
        .create_new(true)
        .open(directory.join(name))?
        .write_all(bytes)?;
    Ok(())
}
