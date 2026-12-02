# List available commands.
default:
    @just --list

# Check formatting, then run strict Clippy, tests, and a build.
check:
    cargo +1.97.1 fmt -- --check
    cargo +1.100.1 clippy --locked --all-targets -- -D warnings
    cargo +1.97.1 test --locked
    cargo +1.97.1 build --locked

# Capture the terminal walkthrough of a debug build into target/screens.
walkthrough:
    cargo +1.97.1 build --locked
    tests/walkthrough/walkthrough.sh target/debug target/screens

# Install or update gritui in Cargo's bin directory.
install:
    cargo install --locked --path . --force
