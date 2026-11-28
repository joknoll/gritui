#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    printf 'Usage: %s PROBE_CURRENT PROBE_GRIT|-\n' "$0" >&2
    exit 2
fi
current=$(realpath "$1")
candidate=$2
if [[ $candidate != - ]]; then candidate=$(realpath "$candidate"); fi
runs=${RUNS:-30}
root=$(mktemp -d "${TMPDIR:-/var/tmp}/tuigit-grit-status.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
# Inherited Git overrides could redirect operations away from the fixture.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY \
    GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_CONFIG GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS GIT_NAMESPACE
export HOME="$root/home" XDG_CONFIG_HOME="$root/config"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_OPTIONAL_LOCKS=0
mkdir -p "$HOME" "$XDG_CONFIG_HOME"

printf 'files\tstate\tbackend\truns\tp50_ms\tp95_ms\n'
for count in ${SIZES:-100 10000 100000}; do
    repo="$root/repo-$count"
    git init --quiet --initial-branch=main "$repo"
    git -C "$repo" config user.name 'Benchmark Fixture'
    git -C "$repo" config user.email fixture@example.invalid
    git -C "$repo" config core.hooksPath /dev/null
    git -C "$repo" config status.showUntrackedFiles all
    python3 - "$repo" "$count" <<'PY'
from pathlib import Path
import sys
repo = Path(sys.argv[1])
for i in range(int(sys.argv[2])):
    directory = repo / f"dir-{i // 200:04d}"
    directory.mkdir(exist_ok=True)
    (directory / f"file-{i % 200:03d}.txt").write_text(f"fixture {i}\n")
PY
    git -C "$repo" add --all
    git -C "$repo" commit --quiet --no-gpg-sign -m fixture
    for state in clean mixed; do
        expected="$root/expected"
        : > "$expected"
        if [[ $state == mixed ]]; then
            printf 'modified and staged\n' >> "$repo/dir-0000/file-000.txt"
            git -C "$repo" add -- dir-0000/file-000.txt
            printf 'modified again\n' >> "$repo/dir-0000/file-000.txt"
            rm -- "$repo/dir-0000/file-001.txt"
            printf 'untracked\n' > "$repo/scratch.txt"
            printf 'index\tM\tdir-0000/file-000.txt\nworktree\tA\tscratch.txt\nworktree\tD\tdir-0000/file-001.txt\nworktree\tM\tdir-0000/file-000.txt\n' > "$expected"
        fi
        "$current" status "$repo" | diff -u "$expected" -
        if [[ $candidate != - ]]; then "$candidate" status "$repo" | diff -u "$expected" -; fi
        printf '%s\t%s\t%s\n' "$count" "$state" "$("$current" bench "$repo" "$runs")"
        if [[ $candidate != - ]]; then
            printf '%s\t%s\t%s\n' "$count" "$state" "$("$candidate" bench "$repo" "$runs")"
        fi
    done
done
