# List available commands.
default:
    @just --list

# Check formatting, then run strict Clippy, tests, and a build.
check:
    cargo fmt -- --check
    cargo clippy --locked --all-targets
    CARGO_BUILD_WARNINGS=deny cargo test --locked
    CARGO_BUILD_WARNINGS=deny cargo build --locked

# Write a license report for the locked dependency graph to docs/licenses.txt.
licenses:
    cargo deny list > docs/licenses.txt

# Capture the terminal walkthrough of a debug build into target/screens.
walkthrough:
    cargo build --locked
    tests/walkthrough/walkthrough.sh target/debug target/screens

# Install or update gritui in Cargo's bin directory.
install:
    #!/bin/sh
    status() {
        if [ -t 2 ]; then
            printf '\033]7501;state=%s:app=gritui:id=install\033\\' "$1" >&2 || :
        fi
    }

    progress() {
        if [ -t 2 ]; then
            printf '\033]9;4;%s;0\033\\' "$1" >&2 || :
        fi
    }

    status working
    progress 3 # Indeterminate progress.
    if cargo install --locked --path . --force; then
        progress 0 # Clear the progress indicator.
        status done
    else
        code=$?
        progress 0
        status error
        exit "$code"
    fi
