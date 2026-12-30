use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    str,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::git::{Store, resolve};

#[derive(Debug, Serialize, PartialEq)]
pub struct Span {
    pub start: usize,
    pub count: usize,
}

impl Span {
    pub fn bytes(&self, offsets: &[usize]) -> Result<Range<usize>> {
        // A zero-length range starts just after the numbered line.
        let line = self.start - usize::from(self.count != 0);
        Ok(*offsets.get(line).context("hunk starts after EOF")?
            ..*offsets
                .get(line + self.count)
                .context("hunk ends after EOF")?)
    }

    fn parse(range: &str, sign: char) -> Result<Self> {
        let numbers = range.strip_prefix(sign).context("invalid hunk range")?;
        let (start, count) = numbers.split_once(',').unwrap_or((numbers, "1"));
        let span = Self {
            start: start.parse()?,
            count: count.parse()?,
        };
        ensure!(span.count == 0 || span.start > 0, "invalid line number");
        Ok(span)
    }
}

#[derive(Debug, Serialize)]
pub struct Edit {
    pub old: Span,
    pub new: Span,
}

fn edits(diff: &[u8]) -> Result<Vec<Edit>> {
    diff.split(|b| *b == b'\n')
        .filter_map(|line| line.strip_prefix(b"@@ "))
        .map(|header| {
            let mut fields = header.split(|b| *b == b' ');
            let old = Span::parse(
                str::from_utf8(fields.next().context("missing old range")?)?,
                '-',
            )?;
            let new = Span::parse(
                str::from_utf8(fields.next().context("missing new range")?)?,
                '+',
            )?;
            ensure!(fields.next() == Some(b"@@"), "invalid hunk header");
            Ok(Edit { old, new })
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct Unit {
    pub id: usize,
    pub edit: Option<Edit>,
}

#[derive(Serialize)]
pub struct FileChange {
    pub path: String,
    pub old_mode: String,
    pub new_mode: String,
    pub old_oid: String,
    pub new_oid: String,
    pub units: Vec<Unit>,
}

#[derive(Serialize)]
pub struct Diff {
    pub base_tree: String,
    pub target_tree: String,
    pub omitted_paths: Vec<String>,
    pub files: Vec<FileChange>,
    pub unit_count: usize,
}

impl Diff {
    pub fn read(store: &Store, from: &str, to: &str, paths: &[String]) -> Result<Self> {
        let base_tree = resolve(from)?;
        let target_tree = resolve(to)?;
        let raw = store.run(&[
            "diff-tree",
            "-r",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            &base_tree,
            &target_tree,
        ])?;
        let mut records = str::from_utf8(&raw)
            .context("expected UTF-8 filenames")?
            .split_terminator('\0');
        let changed: BTreeSet<_> = records.clone().skip(1).step_by(2).collect();
        let requested: BTreeSet<_> = paths.iter().map(String::as_str).collect();
        let mut whole_files = BTreeMap::new();
        let mut files = Vec::new();
        let mut omitted_paths = Vec::new();
        let mut unit_count = 0;
        while let Some(header) = records.next() {
            let path = records.next().context("missing path in git diff-tree")?;
            // Adding a/b to the index would silently remove a file named a.
            // A file/directory replacement must travel as one atomic unit.
            let root = path
                .match_indices('/')
                .map(|(i, _)| &path[..i])
                .find(|prefix| changed.contains(prefix))
                .unwrap_or(path);
            ensure!(
                requested.contains(root) == requested.contains(path),
                "select all paths in the file/directory replacement at {root:?}, or omit them all"
            );
            if !requested.is_empty() && !requested.contains(path) {
                omitted_paths.push(path.to_owned());
                continue;
            }
            let columns: Vec<_> = header.trim_start_matches(':').split(' ').collect();
            let &[old_mode, new_mode, old_oid, new_oid, _] = columns.as_slice() else {
                anyhow::bail!("invalid git diff-tree record");
            };
            let ranges = if old_mode == new_mode && matches!(old_mode, "100644" | "100755") {
                edits(&store.run(&[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--unified=0",
                    old_oid,
                    new_oid,
                ])?)?
            } else {
                Vec::new()
            };
            let mut unit = |edit| {
                unit_count += 1;
                Unit {
                    id: unit_count,
                    edit,
                }
            };
            let units = if ranges.is_empty() {
                let id = *whole_files.entry(root).or_insert_with(|| unit(None).id);
                vec![Unit { id, edit: None }]
            } else {
                ranges.into_iter().map(Some).map(unit).collect()
            };
            files.push(FileChange {
                path: path.to_owned(),
                old_mode: old_mode.into(),
                new_mode: new_mode.into(),
                old_oid: old_oid.into(),
                new_oid: new_oid.into(),
                units,
            });
        }
        for path in paths {
            ensure!(
                changed.contains(path.as_str()),
                "no change for literal path {path:?} in this diff"
            );
        }
        Ok(Self {
            base_tree,
            target_tree,
            omitted_paths,
            files,
            unit_count,
        })
    }

    pub fn print(&self) {
        println!(
            "Units: {}  Files: {}  Omitted paths: {}",
            self.unit_count,
            self.files.len(),
            self.omitted_paths.len()
        );
        for file in &self.files {
            for unit in &file.units {
                print!("{:>4}  {:?}  ", unit.id, file.path);
                match &unit.edit {
                    Some(Edit { old, new }) => {
                        println!("-{},{} +{},{}", old.start, old.count, new.start, new.count)
                    }
                    None => println!("whole file ({} to {})", file.old_mode, file.new_mode),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_hunk_ranges_even_with_non_utf8_context() {
        let ranges =
            edits(b"@@ -0,0 +1 @@ \xff\n+@@ -3 +4 @@\n@@ -8,2 +8,0 @@\n-last\n-end").unwrap();
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0].old, Span { start: 0, count: 0 });
        assert_eq!(ranges[0].new, Span { start: 1, count: 1 });
        assert_eq!(ranges[1].old, Span { start: 8, count: 2 });
        assert_eq!(ranges[1].new, Span { start: 8, count: 0 });
        assert!(edits(b"@@ -1 -2 @@").is_err());
    }
}
