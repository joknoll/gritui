# List available commands.
default:
    @just --list

# Check formatting, then run strict Clippy, tests, and a build.
check:
    cargo fmt -- --check
    cargo clippy --locked --all-targets
    CARGO_BUILD_WARNINGS=deny cargo nextest run --locked
    CARGO_BUILD_WARNINGS=deny cargo build --locked

# Write a license report for the locked dependency graph to docs/licenses.txt.
licenses:
    cargo deny list > docs/licenses.txt

# Drive a debug build through every view and save its screens to target/screens.
walkthrough:
    cargo build --locked
    tests/walkthrough.sh target/debug target/screens

# Install or update gritui in Cargo's bin directory.
install:
    #!/bin/sh
    # Agents and CI also run just, without a terminal; keep escapes out of their output.
    osc() { [ -t 2 ] && printf '\033]%s\033\\' "$1" >&2; }
    osc '7501;state=working:app=gritui:id=install'
    osc '9;4;3;0' # Indeterminate progress.
    cargo install --locked --path . --force
    code=$?
    osc '9;4;0;0' # Clear the progress indicator.
    [ "$code" -eq 0 ] && state=done || state=error
    osc "7501;state=$state:app=gritui:id=install"
    exit "$code"
