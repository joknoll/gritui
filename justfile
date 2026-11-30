# List available commands.
default:
    @just --list

# Install or update gritui and its tuigit compatibility alias in Cargo's bin directory.
install:
    cargo install --locked --path apps/tuigit-git --bin gritui --bin tuigit --force
