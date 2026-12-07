#!/usr/bin/env bash
# Run against new repositories and isolated config, never the surrounding worktree.
set -euo pipefail

if [[ $# != 2 ]]; then
    printf 'usage: %s BIN_DIR SCREEN_DIR\n' "$0" >&2
    exit 2
fi
bin=$(realpath "$1")
script_dir=$(dirname -- "$(realpath "$0")")
mkdir -p "$2"
screens=$(realpath "$2")
root=$(mktemp -d "${TMPDIR:-/tmp}/gritui-walkthrough.XXXXXXXX")
terminal="quality-$$"
cleanup() {
    hc kill "$terminal" >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_DATE=2025-01-01T12:00:00Z GIT_COMMITTER_DATE=2025-01-01T12:00:00Z
export TZ=UTC
export XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state"
export VISUAL="$root/editor" EDITOR="$root/editor"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_STATE_HOME"
printf '#!/bin/sh\nprintf "Edited fixture\\n\\nEdited description\\n" > "$1"\n' > "$EDITOR"
chmod +x "$EDITOR"

init_repo() {
    git init --quiet --initial-branch=main "$1"
    git -C "$1" config user.name 'Fixture Author'
    git -C "$1" config user.email fixture@example.invalid
    git -C "$1" config commit.gpgsign false
    git -C "$1" config core.hooksPath /dev/null
}

start() {
    local -a program=("$bin/$2" "$1")
    if [[ $2 == gritui ]]; then
        program=(python3 "$script_dir/hc-shifted-keys.py" "${program[@]}")
    fi
    hc run --bg --no-notify --name "$terminal" --cwd "$1" env \
        GIT_CONFIG_GLOBAL="$GIT_CONFIG_GLOBAL" GIT_CONFIG_NOSYSTEM=1 \
        GIT_AUTHOR_DATE="$GIT_AUTHOR_DATE" GIT_COMMITTER_DATE="$GIT_COMMITTER_DATE" TZ="$TZ" \
        XDG_CONFIG_HOME="$XDG_CONFIG_HOME" XDG_STATE_HOME="$XDG_STATE_HOME" \
        VISUAL="$VISUAL" EDITOR="$EDITOR" "${program[@]}" >/dev/null
}

keys() { hc keys "$terminal" "$@" >/dev/null; }
type_text() { hc send "$terminal" "$1" >/dev/null; }

capture() {
    local file="$screens/$1.txt" marker=$2
    hc read --lines 0 "$terminal" > "$file"
    if ! grep -Fq -- "$marker" "$file"; then
        hc wait --timeout 3 --output "$marker" "$terminal" >/dev/null || true
        hc read --lines 0 "$terminal" > "$file"
    fi
    if ! grep -Fq -- "$marker" "$file"; then
        printf 'Missing %s in %s\n' "$marker" "$file" >&2
        return 1
    fi
    # A terminal frame can cross several PTY writes. Require matching consecutive screens.
    local stable=0
    for _ in {1..20}; do
        sleep 0.05
        hc read --lines 0 "$terminal" > "$file.next"
        if cmp -s "$file" "$file.next" && grep -Fq -- "$marker" "$file.next"; then
            rm "$file.next"
            stable=1
            break
        fi
        mv "$file.next" "$file"
    done
    if (( ! stable )); then
        printf 'Unstable screen: %s\n' "$file" >&2
        return 1
    fi
    # The fixture location and UUIDs change on each run. Keep all other display text and spacing.
    sed -i -E "s|$root|<fixture>|g; s/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/<ticket-id>/g" "$file"
}

finish() {
    keys q
    hc wait --json --timeout 3 "$terminal" | python3 -c 'import json, sys; result = json.load(sys.stdin); sys.exit(result.get("exit_code") != 0)'
    hc rm "$terminal" >/dev/null
}

git_client() (
    init_repo "$root/git"
    cd "$root/git"
    mkdir src
    printf 'fn main() {\n    println!("base");\n}\n' > src/main.rs
    printf 'fixture\n' > tracked.txt
    git add .
    git commit --quiet -m 'Initial fixture'
    printf 'fixture\nsecond\n' > tracked.txt
    git commit --quiet -am 'Second fixture'
    git branch topic HEAD~1
    git branch --set-upstream-to=topic main >/dev/null
    printf 'fn main() {\n    println!("change");\n}\n' > src/main.rs
    printf 'staged\n' >> tracked.txt
    git add tracked.txt
    printf 'new\n' > untracked.txt
    local clipboard="$root/clipboard"
    printf '#!/bin/sh\ncat > "$0.md"\n' > "$clipboard"
    chmod +x "$clipboard"
    mkdir -p "$XDG_CONFIG_HOME/gritui"
    printf 'clipboard = "%s"\n' "$clipboard" > "$XDG_CONFIG_HOME/gritui/config.toml"
    start "$PWD" gritui
    capture git-01-status 'upstream topic ↑1 ↓0'
    grep -Fq 'Staged 1' "$screens/git-01-status.txt"
    keys j
    capture git-02-diff 'println!("change");'
    keys shift+c
    capture git-note-editor 'Comment on this file'
    type_text 'Walkthrough note'
    capture git-note-saved 'Comment saved'
    keys y
    capture git-note-copied 'Comments copied'
    grep -Fq 'Walkthrough note' "$clipboard.md"
    keys shift+e
    capture git-note-external 'Edited description'
    keys enter
    capture git-note-edit-saved 'Comment saved'
    keys y
    capture git-note-edit-copied 'Comments copied'
    grep -Fq 'Edited description' "$clipboard.md"
    keys 2
    capture git-03-history 'Second fixture'
    keys b
    capture git-04-branches '› Branches'
    keys j =
    capture git-branch-review 'main against topic'
    keys v
    capture git-branch-viewed '1/1 viewed'
    keys esc esc a
    capture git-05-actions 'Mixed reset here'
    keys esc enter enter
    capture git-commit-diff '@@ -1 +1,2 @@'
    keys s
    capture git-commit-source '2 second'
    grep -Fq "Commit $(git rev-parse HEAD)" "$screens/git-commit-source.txt"
    keys esc 3
    capture git-06-tree 'tracked.txt'
    keys /
    capture git-find-path 'Find tracked path'
    type_text 'src/main.rs'
    capture git-find-nested 'main.rs source ·'
    keys /
    type_text 'tracked.txt'
    capture git-07-source 'tracked.txt source ·'
    keys shift+h
    capture git-09-file-history '@@ -1 +1,2 @@'
    keys shift+/
    capture git-10-help 'Everywhere'
    keys esc
    keys 1 w c
    capture git-11-commit 'subject, a blank line'
    keys esc
    capture git-12-return 'Staged 1'
    keys c
    capture git-13-commit-reopened 'subject, a blank line'
    type_text 'Walkthrough commit'
    keys ctrl+s
    capture git-14-committed 'Staged 0'
    [[ $(git log -1 --format=%s) == 'Walkthrough commit' ]]
    finish
)

# Screens are plain text, so check syntax colors separately: a changed Rust file
# must render with more foreground colors than the same change as plain text.
highlight_fixture() (
    init_repo "$root/$1"
    cd "$root/$1"
    printf 'fn main() {\n    let x = 1;\n}\n' > "$2"
    git add .
    git commit --quiet -m 'Highlight fixture'
    printf 'fn main() {\n    let answer: u32 = 42; // changed\n    println!("{answer}");\n}\n' > "$2"
)

highlighting() {
    highlight_fixture highlight main.rs
    highlight_fixture plain main.txt
    XDG_STATE_HOME="$root/highlight-state" python3 "$script_dir/highlight-colors.py" \
        "$bin/gritui" "$root/highlight" "$root/plain" 'answer: u32'
}

git_client
highlighting
