# List available commands.
default:
    @just --list

# Check formatting, then run strict Clippy, tests, and a build.
check:
    cargo fmt -- --check
    cargo clippy --locked --all-targets
    CARGO_BUILD_WARNINGS=deny cargo test --locked
    CARGO_BUILD_WARNINGS=deny cargo build --locked

# Capture the terminal walkthrough of a debug build into target/screens.
walkthrough:
    cargo build --locked
    tests/walkthrough/walkthrough.sh target/debug target/screens

# Install or update gritui in Cargo's bin directory.
install:
    cargo install --locked --path . --force
