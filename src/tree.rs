use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};

use crate::{
    diff::{Diff, FileChange},
    git::Store,
};

pub type Selection = BTreeSet<usize>;

pub fn complement(count: usize, selected: &Selection) -> Selection {
    (1..=count).filter(|id| !selected.contains(id)).collect()
}

pub struct Text {
    pub old: Vec<u8>,
    pub new: Vec<u8>,
    pub old_offsets: Vec<usize>,
    pub new_offsets: Vec<usize>,
}

fn offsets(text: &[u8]) -> Vec<usize> {
    let mut starts = vec![0];
    for line in text.split_inclusive(|b| *b == b'\n') {
        starts.push(starts.last().unwrap() + line.len());
    }
    starts
}

impl Text {
    fn load(store: &Store, file: &FileChange) -> Result<Self> {
        let old = store.run(&["cat-file", "blob", &file.old_oid])?;
        let new = store.run(&["cat-file", "blob", &file.new_oid])?;
        Ok(Self {
            old_offsets: offsets(&old),
            new_offsets: offsets(&new),
            old,
            new,
        })
    }

    fn splice(&self, file: &FileChange, selected: &Selection) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut cursor = 0;
        for unit in &file.units {
            if selected.contains(&unit.id) {
                let edit = unit.edit.as_ref().context("missing hunk")?;
                let old = edit.old.bytes(&self.old_offsets)?;
                let new = edit.new.bytes(&self.new_offsets)?;
                ensure!(old.start >= cursor, "overlapping hunks in {:?}", file.path);
                bytes.extend_from_slice(&self.old[cursor..old.start]);
                bytes.extend_from_slice(&self.new[new]);
                cursor = old.end;
            }
        }
        bytes.extend_from_slice(&self.old[cursor..]);
        Ok(bytes)
    }
}

pub struct Builder<'a> {
    pub store: &'a Store,
    pub diff: &'a Diff,
    pub texts: Vec<Option<Text>>,
    pub scoped_tree: String,
}

impl<'a> Builder<'a> {
    pub fn new(store: &'a Store, diff: &'a Diff) -> Result<Self> {
        let mut texts = Vec::new();
        let all = (1..=diff.unit_count).collect();
        for file in &diff.files {
            ensure!(
                file.old_mode != "160000" && file.new_mode != "160000",
                "submodule change at {:?}",
                file.path
            );
            let text = if file.units[0].edit.is_some() {
                let text = Text::load(store, file)?;
                ensure!(
                    text.splice(file, &all)? == text.new,
                    "hunks do not reconstruct {:?}",
                    file.path
                );
                Some(text)
            } else {
                None
            };
            texts.push(text);
        }
        let mut builder = Self {
            store,
            diff,
            texts,
            scoped_tree: String::new(),
        };
        builder.scoped_tree = builder.tree(&all)?;
        ensure!(
            !diff.omitted_paths.is_empty() || builder.scoped_tree == diff.target_tree,
            "all edits did not reproduce the target tree"
        );
        Ok(builder)
    }

    pub fn tree(&self, selected: &Selection) -> Result<String> {
        let mut removals = String::new();
        let mut updates = String::new();
        for (file, text) in self.diff.files.iter().zip(&self.texts) {
            let taken = file
                .units
                .iter()
                .filter(|unit| selected.contains(&unit.id))
                .count();
            if taken == 0 {
                continue;
            }
            let oid = if taken == file.units.len() {
                file.new_oid.clone()
            } else {
                let bytes = text
                    .as_ref()
                    .context("cannot split a whole file")?
                    .splice(file, selected)?;
                String::from_utf8(self.store.feed(&["hash-object", "-w", "--stdin"], &bytes)?)?
                    .trim()
                    .to_owned()
            };
            let batch = if file.new_mode == "000000" {
                &mut removals
            } else {
                &mut updates
            };
            batch.push_str(&format!("{} {}\t{}\0", file.new_mode, oid, file.path));
        }
        self.store.run(&["read-tree", &self.diff.base_tree])?;
        removals.push_str(&updates);
        self.store
            .feed(&["update-index", "-z", "--index-info"], removals.as_bytes())?;
        self.store.write_tree()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_preserve_terminators_and_empty_files() {
        assert_eq!(offsets(b""), [0]);
        assert_eq!(offsets(b"a\r\nb\n"), [0, 3, 5]);
        assert_eq!(offsets(b"a\nb"), [0, 2, 3]);
    }
}
