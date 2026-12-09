#!/usr/bin/env bash
# Drive GritUI through its views in a Rex terminal and save each screen as text.
#
# usage: tests/walkthrough.sh BIN_DIR SCREEN_DIR
#
# Runs against new repositories with isolated Git config and XDG state, in a private
# Rex server, never the surrounding worktree or your own Rex sessions. Fails when an
# expected screen does not appear or a check fails. To review a terminal change,
# capture a baseline build and the current one, then compare the screens:
#
#   tests/walkthrough.sh /path/to/baseline/bin target/screens-before
#   just walkthrough
#   diff -ru target/screens-before target/screens
set -euo pipefail

if [[ $# != 2 ]]; then
    printf 'usage: %s BIN_DIR SCREEN_DIR\n' "$0" >&2
    exit 2
fi
gritui=$(realpath "$1")/gritui
mkdir -p "$2"
screens=$(realpath "$2")
root=$(mktemp -d "${TMPDIR:-/tmp}/gritui-walkthrough.XXXXXXXX")

rex() { command rex -S "$root/rex.sock" --autostart=false "$@"; }
cleanup() {
    rex server stop >/dev/null 2>&1 || true
    rm -rf -- "$root"
}
trap cleanup EXIT

# The Rex server and every terminal it starts inherit this environment.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_DATE=2025-01-01T12:00:00Z GIT_COMMITTER_DATE=2025-01-01T12:00:00Z
export TZ=UTC
export XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state"
export VISUAL="$root/editor" EDITOR="$root/editor"
# Rex supports connected graph nodes; the classic graph keeps the screens plain text.
export GRITUI_GRAPH=classic
mkdir -p "$XDG_CONFIG_HOME/gritui" "$XDG_STATE_HOME"
cat > "$EDITOR" << 'EOF'
#!/bin/sh
printf 'Edited fixture\n\nEdited description\n' > "$1"
EOF
chmod +x "$EDITOR"

command rex server run --listen "$root/rex.sock" --state-dir "$root/rex" --restore=false \
    > "$root/rex.log" 2>&1 &
for _ in {1..50}; do
    [[ -S $root/rex.sock ]] && break
    sleep 0.1
done

init_repo() {
    git init --quiet --initial-branch=main "$1"
    git -C "$1" config user.name 'Fixture Author'
    git -C "$1" config user.email fixture@example.invalid
    git -C "$1" config commit.gpgsign false
    git -C "$1" config core.hooksPath /dev/null
}

# Run GritUI on a repository in a new 120x36 terminal.
start() {
    local created
    created=$(rex new --cwd "$1" --shell=none --keep-open --json -- "$gritui" "$1")
    block=$(grep -om1 'block:[0-9a-f-]*' <<< "$created")
    rex block call -b "$block" resize '{"columns":120,"rows":36}' > /dev/null
}

keys() {
    local key
    for key; do
        case $key in
            enter | esc | ctrl+s) rex send-key -b "$block" "$key" ;;
            *) rex send -b "$block" "$key" ;;
        esac
    done
}

# Paste text and press Enter.
paste_line() { rex send --submit -b "$block" "$1"; }

# Save the screen once it shows MARKER and two captures in a row match.
capture() {
    local previous='' current=''
    for _ in {1..100}; do
        current=$(rex capture -b "$block" --trim)
        if [[ $current == *"$2"* && $current == "$previous" ]]; then
            printf '%s\n' "${current//"$root"/<fixture>}" > "$screens/$1.txt"
            return
        fi
        previous=$current
        sleep 0.05
    done
    printf 'Missing %s in %s; the screen shows:\n%s\n' "$2" "$1" "$current" >&2
    return 1
}

finish() {
    keys q
    rex wait "$block" --for 3s
}

walkthrough() (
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
    git branch --set-upstream-to=topic main > /dev/null
    printf 'fn main() {\n    println!("change");\n}\n' > src/main.rs
    printf 'staged\n' >> tracked.txt
    git add tracked.txt
    printf 'new\n' > untracked.txt
    local clipboard="$root/clipboard"
    cat > "$clipboard" << 'EOF'
#!/bin/sh
cat > "$0.md"
EOF
    chmod +x "$clipboard"
    printf 'clipboard = "%s"\n' "$clipboard" > "$XDG_CONFIG_HOME/gritui/config.toml"

    start "$PWD"
    capture git-01-status 'upstream topic ↑1 ↓0'
    grep -Fq 'Staged 1' "$screens/git-01-status.txt"
    keys j
    capture git-02-diff 'println!("change");'
    keys C
    capture git-note-editor 'Comment on this file'
    paste_line 'Walkthrough note'
    capture git-note-saved 'Comment saved'
    keys y
    capture git-note-copied 'Comments copied'
    grep -Fq 'Walkthrough note' "$clipboard.md"
    keys E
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
    paste_line 'src/main.rs'
    capture git-find-nested 'main.rs source ·'
    keys /
    paste_line 'tracked.txt'
    capture git-07-source 'tracked.txt source ·'
    keys H
    capture git-09-file-history '@@ -1 +1,2 @@'
    keys '?'
    capture git-10-help 'Everywhere'

    keys esc 1 w c
    capture git-11-commit 'subject, a blank line'
    keys esc
    capture git-12-return 'Staged 1'
    keys c
    capture git-13-commit-reopened 'subject, a blank line'
    paste_line 'Walkthrough commit'
    keys ctrl+s
    capture git-14-committed 'Staged 0'
    [[ $(git log -1 --format=%s) == 'Walkthrough commit' ]]
    finish
)

# Screens are plain text, so check syntax colors separately: a changed Rust file
# must show more foreground colors than the same change as plain text.
colors() {
    rex capture -b "$block" --format=vt |
        grep -oE '38[;:](2[;:][0-9]+[;:][0-9]+[;:][0-9]+|5[;:][0-9]+)' | sort -u
}

highlighting() {
    local name
    for name in main.txt main.rs; do
        init_repo "$root/$name"
        printf 'fn main() {\n    let x = 1;\n}\n' > "$root/$name/$name"
        git -C "$root/$name" add .
        git -C "$root/$name" commit --quiet -m 'Highlight fixture'
        printf 'fn main() {\n    let answer: u32 = 42; // changed\n    println!("{answer}");\n}\n' \
            > "$root/$name/$name"
    done

    start "$root/main.txt"
    capture highlight-plain 'answer: u32'
    colors > "$root/plain-colors"
    finish
    start "$root/main.rs"
    capture highlight-rust 'answer: u32'
    # Highlighting can arrive after the first frame.
    local syntax=0
    for _ in {1..50}; do
        syntax=$(colors | comm -23 - "$root/plain-colors" | wc -l)
        ((syntax >= 3)) && break
        sleep 0.1
    done
    finish
    if ((syntax < 3)); then
        printf 'Syntax highlighting missing: %s extra colors\n' "$syntax" >&2
        return 1
    fi
    printf 'highlighting: %s syntax colors\n' "$syntax"
}

walkthrough
highlighting
printf 'walkthrough: screens in %s\n' "$screens"
