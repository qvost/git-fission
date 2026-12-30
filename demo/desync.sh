#!/bin/sh
set -eu

# Exercise two behaviors in the simulation module, leaving link sharing and
# the changed test suite outside the diff. Use only these reviewed commits.
if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
  echo 'Usage: ./demo/desync.sh PATH_TO_DESYNC OUTPUT_DIR [exact|guided]' >&2
  exit 2
fi
unset GIT_DIR GIT_COMMON_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
export GIT_NO_REPLACE_OBJECTS=1 GIT_NO_LAZY_FETCH=1 TSX_DISABLE_CACHE=1
repo=$(CDPATH='' cd -- "$1" && pwd)
case "$2" in
  /*) out=$2 ;;
  *) out=$PWD/$2 ;;
esac
strategy=${3:-guided}
base=d1e6612dc3c669a5bc964fc8095ce0b919378c8e
target=9abcaf4598b6fb011f86f02100d22e1e6e7afb4e
for tool in git-fission tsc tsx; do
  command -v "$tool" >/dev/null || { echo "Missing $tool on PATH" >&2; exit 2; }
done
probes=$(mktemp -d)
export probes
trap 'rm -rf -- "$probes"' EXIT
git -C "$repo" show "$target:tests/replay.test.ts" > "$probes/all.ts"
# Keep the simulation imports and one test at a time. Exclude the share module.
awk 'NR <= 3 || /jitter varies/ {emit=1} NR == 4 || /replay links/ {emit=0} emit' "$probes/all.ts" > "$probes/jitter.ts"
awk 'NR <= 3 || /the near miss/ {emit=1} NR == 4 || /jitter varies/ {emit=0} emit' "$probes/all.ts" > "$probes/near.ts"

git -C "$repo" fission split --from "$base" --to "$target" --path src/simulation.ts \
  --strategy "$strategy" --out "$out" \
  --check 'tsc --strict --noEmit --skipLibCheck --target ES2022 --module ESNext --moduleResolution Bundler src/simulation.ts' \
  --check 'tsx --test tests/replay.test.ts' \
  --feature 'cp "$probes/jitter.ts" tests/isolated.ts || exit 125; tsx --test tests/isolated.ts' \
  --remainder 'cp "$probes/near.ts" tests/isolated.ts || exit 125; tsx --test tests/isolated.ts'
