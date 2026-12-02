# List available commands.
default:
    @just --list

# Check formatting, then run strict Clippy, tests, and a build.
check:
    cargo fmt -- --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    cargo build --locked

# Capture the terminal walkthrough of a debug build into target/screens.
walkthrough:
    cargo build --locked
    tests/walkthrough/walkthrough.sh target/debug target/screens

# Helix release that provides the syntax-highlighting runtime.
helix := "25.07.1"

# Download the syntax-highlighting runtime (Helix grammars, queries, and languages.toml).
runtime:
    #!/usr/bin/env bash
    set -euo pipefail
    dest="${XDG_DATA_HOME:-$HOME/.local/share}/gritui/helix"
    release="helix-{{helix}}-$(uname -m)-linux"
    mkdir -p "$(dirname "$dest")"
    stage=$(mktemp -d "$dest.XXXXXX")
    trap 'rm -rf "$stage"' EXIT
    curl -fsSL "https://github.com/helix-editor/helix/releases/download/{{helix}}/$release.tar.xz" \
        | tar -xJ -C "$stage" --strip-components=1 "$release/runtime/grammars" "$release/runtime/queries"
    curl -fsSL -o "$stage/languages.toml" \
        "https://raw.githubusercontent.com/helix-editor/helix/{{helix}}/languages.toml"
    printf '%s\n' "{{helix}}" > "$stage/VERSION"
    chmod 755 "$stage"
    rm -rf "$dest"
    mv "$stage" "$dest"
    trap - EXIT
    printf 'Installed Helix {{helix}} runtime in %s\n' "$dest"

# Install or update gritui in Cargo's bin directory.
install:
    cargo install --locked --path . --force
