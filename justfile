# List available commands.
default:
    @just --list

# Install or update the tuigit release binary in Cargo's bin directory.
install:
    cargo install --locked --path apps/tuigit-git --bin tuigit --force
