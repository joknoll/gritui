# List available commands.
default:
    @just --list

# Check formatting and run strict Clippy, tests, and builds in both feature modes.
check:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo +1.97.1 fmt --all -- --check
    for mode in default all; do
        features=()
        if [[ $mode == all ]]; then features+=(--all-features); fi
        cargo +1.100.1 clippy --locked --workspace --all-targets "${features[@]}" -- -D warnings
        cargo +1.97.1 test --locked --workspace "${features[@]}"
        cargo +1.97.1 build --locked --workspace "${features[@]}"
    done

# Install or update gritui in Cargo's bin directory.
install:
    cargo install --locked --path apps/gritui --bin gritui --force
