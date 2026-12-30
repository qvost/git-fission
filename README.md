# git-fission

Split the changes between two Git revisions into independently tested patches. Supply a test for the behavior you want to extract and a baseline check that both sides must pass. You can require a second behavior on the remaining side.

## Install and try it

Use stable Rust, a C compiler, Git and a Unix shell. The demos also need Node and TypeScript. This builds from source and installs the Git subcommand in Cargo's bin directory.

```sh
git clone https://github.com/qvost/git-fission.git
cd git-fission
cargo install --locked --path .
git fission --help
```

The [shop demo](demo/run.sh) creates two commits in a disposable Git repository. One file mixes coupons and store pickup. The script searches for a split, checks both behaviors and applies the exported patches in both orders. Run these commands from the git-fission checkout. Omit the directory argument to discard the patches after the demo.

```sh
npm install --prefix target/tools --ignore-scripts typescript@5.9.3 tsx@4.20.6
export PATH="$PWD/target/tools/node_modules/.bin:$PATH"
./demo/run.sh ../shop-patches
```

```text
Verified feature {1, 3} and remainder {2, 4}
Both patch orders reproduced fb55ac46324ba834e3d477237fed1112f5097fc4
```

Hunk 3 passes the coupon test on its own. The compiler rejects it until hunk 1 also adds the coupon field to the cart interface.

## Find a split

Start in your own repository. Inspect reads committed trees and never runs project code. Uncommitted and staged edits are ignored. The target defaults to HEAD. Paths are literal filenames relative to the repository root. Repeat `--path` to include more files.

```sh
git fission inspect --from main --to HEAD
git fission inspect --from HEAD~2 --path src/index.ts --json
```

Run only in a trusted project with commands you trust. Each shell command runs in a fresh temporary checkout with your user permissions and environment. There is no sandbox. The checkout has no source Git metadata, untracked dependencies or local build products. Use installed tools or an absolute path to a trusted test runner. No commands are discovered or installed.

```sh
git fission split --from main --to HEAD \
  --check 'sh tests/baseline.sh' \
  --feature 'sh tests/jitter.sh' \
  --remainder 'sh tests/near-miss.sh' \
  --out ../patches
```

Keep test drivers available across revisions. Tests should check behavior and fail when it is absent, including on the base. Repeat `--check` for additional constraints such as a compiler. Each command starts clean, so put build and test steps that share files in one command.

| Tree | Every check | Feature | Remainder, if given |
| --- | --- | --- | --- |
| Base | pass | fail | fail |
| Target | pass | pass | pass |
| Feature only | pass | pass | fail |
| Remainder only | pass | fail | pass |

## How the search works

Each unit is a zero-context Git hunk, or a whole file for additions, deletions, mode changes and binary diffs. Renames count as deletion and addition. Replacing a file with a directory or the reverse assigns one shared ID to all affected paths. Include all those paths together when filtering. The cache lives for one run and keys results by tree and check. Use deterministic checks. The result cannot establish properties the checks miss.

By default, up to nine units use `--strategy exact`. It tries nonempty partitions in increasing feature size. The first valid split proves minimum feature unit count for these checks. Exhausting all candidates proves there is no split of these units.

Larger diffs use `--strategy guided`. Tree-sitter groups edits in a TypeScript or TSX statement and connects changed declarations to uses by name. That can miss aliases or connect unrelated scopes. Files over 2 MiB, parse errors and other languages skip syntax analysis. The search tries those groups, files, individual edits, combinations and their complements within budget. Every candidate must pass the same checks as exact search.

Guided search tries to move chunks and then individual units out of the first valid feature patch. The report sets `one_minimal` when no single unit can move and preserve the checks. A budget stop during minimization keeps the last verified split and leaves that flag false. Guided search never claims a global minimum. If it finds nothing, the result is inconclusive.

The default `--budget 512` counts candidate partitions after preflight. `--timeout 60` limits each command in seconds. Use `--verbose` to stream check output to stderr. Commands and logs are excluded from the evidence.

- For `--feature` and `--remainder`, return 0 when the behavior is present and 1 when absent. Have the driver return a different code for setup errors. A test driver that returns 1 for missing dependencies can mislead the search.
- For `--check`, return 0 on success and 1 through 124 for a rejection. This allows compilers to report diagnostics with codes such as 2.
- Other statuses, signals and timeouts stop the search as inconclusive.

Use `--json` for machine-readable results, including the ordered search trace, check exits and tree IDs. The CLI returns 0 on success, 1 when every partition failed or a saved split failed verification, 2 for invalid inputs, preconditions or Git errors, and 3 for inconclusive runs. Failed searches write no patches. Verification requires UTF-8 paths and trees without symlinks or submodules.

## Check a saved split

Supply the same revisions and path selection, plus your own trusted checks. This works for both searched and manual splits.

```sh
git fission verify --from main --to HEAD --bundle ../patches \
  --check 'sh tests/baseline.sh' \
  --feature 'sh tests/jitter.sh' \
  --remainder 'sh tests/near-miss.sh'
```

The verifier regenerates and replays all four patches, compares their bytes and tree IDs, then checks the base, target and both sides afresh. It ignores saved test results and never reads commands from the bundle. It leaves the bundle untouched. A Git version that produces different diff bytes can cause verification to fail. Verification checks the supplied split only and makes no minimality claim.

## Apply the patches

Both `split` and `partition` produce the same four patch files. Use `partition` to choose IDs manually from the same inspection. The remaining IDs form the second patch. A manual partition runs no tests.

```sh
git fission partition --from main --take 1,3 --out ../patches
```

Use a new directory outside the source repository. Git Fission checks both ways to apply the result with a temporary Git index. Each route starts at the base revision.

| First patch | Second patch |
| --- | --- |
| `feature.patch` | `after-feature.patch` |
| `remainder.patch` | `after-remainder.patch` |

Use `git apply --index` on each file in a row, starting from a clean checkout of the base. Review and commit the first patch before continuing if you want separate commits. The second patch includes the first patch's context. With `--path`, both routes restore the selected paths and keep everything else at the base. The bundle records omitted paths and tree IDs in `evidence.json`.

## Reproduce a real split

The [desync example](demo/desync.sh) checks only `src/simulation.ts` between [two pinned revisions](https://github.com/qvost/desync/compare/d1e6612...9abcaf4). It keeps the six original tests, extracts the jitter and near-miss tests from the target and type-checks the module in strict mode. Link sharing and changes to the test file stay outside the patches. The example uses the same tools as the shop demo.

```sh
git clone https://github.com/qvost/desync.git ../desync
./demo/desync.sh ../desync ../guided guided
./demo/desync.sh ../desync ../exact exact
cmp ../guided/feature.patch ../exact/feature.patch
```

On this diff, both strategies isolated jitter in hunks 2, 3, 4 and 5. Hunks 1, 6 and 7 implemented the near miss. Exact search evaluated 84 candidates. Guided search evaluated 9, including minimization.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

MIT license. Copyright 2026 qvost.
