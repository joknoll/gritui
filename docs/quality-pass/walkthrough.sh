#!/usr/bin/env bash
# Run against new repositories and isolated config, never the surrounding worktree.
set -euo pipefail

if [[ $# != 3 ]]; then
    printf 'usage: %s BIN_DIR SCREEN_DIR ti|git|all\n' "$0" >&2
    exit 2
fi
bin=$(realpath "$1")
script_dir=$(dirname -- "$(realpath "$0")")
mkdir -p "$2"
screens=$(realpath "$2")
root=$(mktemp -d "${TMPDIR:-/tmp}/tuigit-walkthrough.XXXXXXXX")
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
    if [[ $2 == tuigit ]]; then
        program=(python3 "$script_dir/legacy-keys.py" "${program[@]}")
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

board() (
    init_repo "$root/tickets"
    cd "$root/tickets"
    git commit -q --allow-empty -m 'Initial fixture'
    ti init >/dev/null
    ti new -t 'Backlog fixture' --id-only >/dev/null
    local state id
    for state in 'assigned Todo fixture' 'in-progress Active fixture' 'resolved Done fixture'; do
        id=$(ti new -t "${state#* }" --id-only)
        ti state "${state%% *}" -t "$id" >/dev/null
    done
    start "$PWD" tiui
    capture ti-01-board 'Todo fixture'
    keys enter
    capture ti-02-detail 'open:assigned'
    keys esc c
    capture ti-03-comment '┌Comment'
    type_text 'fixture comment'
    keys enter
    capture ti-04-just-commented 'fixture comment'
    keys esc e
    capture ti-05-edited 'Edited description'
    keys /
    capture ti-06-filter '┌Filter'
    type_text 'Active'
    capture ti-07-filtered '  /Active'
    keys / backspace backspace backspace backspace backspace backspace enter b
    capture ti-08-backlog 'Backlog fixture'
    keys a
    capture ti-09-form 'New ticket'
    type_text 'Created fixture'
    capture ti-10-created 'Backlog (2)'
    keys shift+l
    capture ti-11-promoted 'Todo (2)'
    keys shift+h
    capture ti-12-returned 'Backlog (2)'
    keys x
    capture ti-13-confirm-archive 'Set this ticket to invalid?'
    keys n x y
    capture ti-14-archived 'Backlog (1)'
    keys a enter
    capture ti-15-validation 'title is required'
    keys esc r
    type_text '?'
    capture ti-16-help 'hjkl / arrows'
    keys esc
    finish
)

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
    printf 'fn main() {\n    println!("change");\n}\n' > src/main.rs
    printf 'staged\n' >> tracked.txt
    git add tracked.txt
    printf 'new\n' > untracked.txt
    local clipboard="$root/clipboard"
    printf '#!/bin/sh\ncat > "$0.md"\n' > "$clipboard"
    chmod +x "$clipboard"
    mkdir -p "$XDG_CONFIG_HOME/tuigit-git"
    printf 'clipboard = "%s"\n' "$clipboard" > "$XDG_CONFIG_HOME/tuigit-git/config.toml"
    start "$PWD" tuigit
    capture git-01-status 'Staged · 1'
    keys j
    capture git-02-diff 'Diff · src/main.rs'
    keys shift+c
    capture git-note-editor 'Comment on this file'
    type_text 'Walkthrough note'
    capture git-note-saved 'Comment saved'
    keys y
    capture git-note-copied 'Review copied'
    grep -Fq 'Walkthrough note' "$clipboard.md"
    keys shift+e
    capture git-note-external 'Edited description'
    keys enter
    capture git-note-edit-saved 'Comment saved'
    keys y
    capture git-note-edit-copied 'Review copied'
    grep -Fq 'Edited description' "$clipboard.md"
    keys 2
    capture git-03-history 'Second fixture'
    keys b
    capture git-04-branches '┌Branches'
    keys esc a
    capture git-05-actions '┌Commit action'
    keys esc 3
    capture git-06-tree 'tracked.txt'
    keys j
    capture git-07-source 'Source  tracked.txt'
    keys b
    capture git-08-blame 'Blame  tracked.txt'
    keys shift+h
    capture git-09-file-history '┌File history'
    keys shift+/
    capture git-10-help 'Navigation'
    keys esc
    keys 1 w c
    capture git-11-commit 'type commit message...'
    keys esc
    capture git-12-return 'Staged · 1'
    keys c
    capture git-13-commit-reopened 'type commit message...'
    type_text 'Walkthrough commit'
    keys ctrl+s
    capture git-14-committed 'Staged · 0'
    [[ $(git log -1 --format=%s) == 'Walkthrough commit' ]]
    finish
)

case "$3" in
    ti) board ;;
    git) git_client ;;
    all) board; git_client ;;
    *) exit 2 ;;
esac
