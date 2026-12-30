# git-fission

Inspect the individual edits between two Git revisions. Each numbered unit is a zero-context Git hunk, or a whole file for additions, deletions, mode changes and binary diffs.

```sh
cargo install --locked --path .
git fission inspect --from main --to HEAD
git fission inspect --from HEAD~2 --path src/index.ts --json
```

Paths are literal filenames relative to the repository root. Repeat `--path` to include more files. The index and working tree are ignored. Git reads the selected trees through a temporary repository. Inspect never runs project code.

MIT license. Copyright 2026 qvost.

## Export a manual split

Choose IDs from the same inspection. The remaining IDs form the second patch.

```sh
git fission partition --from main --take 1,3 --out ../patches
```

Use a new directory outside the source repository. Git Fission checks both ways to apply the result with a temporary Git index. Each route starts at the base revision.

| First patch | Second patch |
| --- | --- |
| `feature.patch` | `after-feature.patch` |
| `remainder.patch` | `after-remainder.patch` |

Use `git apply --index` on each file in a row. The second patch includes the first patch's context. With `--path`, both routes restore the selected paths and keep everything else at the base. The bundle records omitted paths and tree IDs in `evidence.json`. A manual partition runs no tests.
