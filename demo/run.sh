#!/bin/sh
set -eu

# Build both commits in a disposable repository, even when run from a hook.
unset GIT_DIR GIT_COMMON_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_COUNT=0
unset GIT_CONFIG_PARAMETERS
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
for tool in git git-fission node tsc; do
  command -v "$tool" >/dev/null || { echo "Missing $tool on PATH" >&2; exit 2; }
done
sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT
repo="$sandbox/shop"
git init --quiet --template= -b main "$repo"
cp "$here/check.cjs" "$repo"
for version in base mixed; do
  cp "$here/$version.ts" "$repo/cart.ts"
  git -C "$repo" add cart.ts check.cjs
  git -C "$repo" -c user.name=qvost -c user.email=328294525+qvost@users.noreply.github.com commit --quiet -m "$version"
done
out="$sandbox/patches"
if [ "$#" -gt 0 ]; then
  case "$1" in
    /*) out=$1 ;;
    *) out=$PWD/$1 ;;
  esac
fi

git -C "$repo" fission inspect --from HEAD^
git -C "$repo" fission split --from HEAD^ --out "$out" \
  --check 'tsc --strict --skipLibCheck --outDir build cart.ts && node check.cjs baseline' \
  --feature 'tsc --noCheck --outDir build cart.ts || exit 125; node check.cjs coupon' \
  --remainder 'tsc --noCheck --outDir build cart.ts || exit 125; node check.cjs pickup'

node - "$out/evidence.json" <<'JS'
const assert = require('node:assert/strict')
const report = require(process.argv[2])
assert.equal(report.status, 'verified')
assert.deepEqual(report.split.feature.units, [1, 3])
assert.deepEqual(report.split.remainder.units, [2, 4])
assert.equal(report.search.minimum_proven, true)
const runtimeOnly = report.search.trials.find(t => String(t.units) === '3')
const checks = report.checks.by_tree[runtimeOnly.feature_tree]
assert.equal(checks.feature.code, 0)
assert.notEqual(checks.check_1.code, 0)
console.log('Hunk 3 alone passed the coupon test. The compiler also required hunk 1.')
JS

target=$(git -C "$repo" rev-parse 'HEAD^{tree}')
git -C "$repo" checkout -q --detach HEAD^
for side in feature remainder; do
  git -C "$repo" restore --source HEAD --staged --worktree -- .
  git -C "$repo" apply --index "$out/$side.patch"
  git -C "$repo" apply --index "$out/after-$side.patch"
  test "$(git -C "$repo" write-tree)" = "$target"
done
echo 'Both patch orders applied cleanly and restored the mixed tree.'
if [ "$#" -eq 0 ]; then echo 'The temporary demo and patches will be removed.'; fi
