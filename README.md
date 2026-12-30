# git-fission

Inspect the individual edits between two Git revisions. Each numbered unit is a zero-context Git hunk, or a whole file for additions, deletions, mode changes and binary diffs.

```sh
cargo install --locked --path .
git fission inspect --from main --to HEAD
git fission inspect --from HEAD~2 --path src/index.ts --json
```

Paths are literal filenames relative to the repository root. Repeat `--path` to include more files. The index and working tree are ignored. Git reads the selected trees through a temporary repository. Inspect never runs project code.

MIT license. Copyright 2026 qvost.
