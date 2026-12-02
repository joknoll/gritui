# List available commands.
default:
    @just --list

# Install or update gritui in Cargo's bin directory.
install:
    cargo install --locked --path apps/gritui --bin gritui --force
