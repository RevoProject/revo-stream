#!/usr/bin/env bash
# Validation pipeline for the code verify.sh cannot build: the libobs backend,
# the engine process, and the GPUI client of the engine. Needs libobs.
set -euo pipefail

cd "$(dirname "$0")/../.."

step() {
	printf '\n==> %s\n' "$1"
}

# Clippy's correctness group only: it flags code that is wrong, not style.
# not_unsafe_ptr_arg_deref is known debt of the libobs wrappers.
LINTS=(-A clippy::all -D clippy::correctness -A clippy::not_unsafe_ptr_arg_deref)

step "cargo fmt --check (revo-backend)"
cargo fmt --manifest-path crates/revo-backend/Cargo.toml -- --check

step "cargo clippy (revo-backend)"
cargo clippy --locked --all-targets --manifest-path crates/revo-backend/Cargo.toml -- "${LINTS[@]}"

step "cargo test (revo-backend)"
cargo test --locked --manifest-path crates/revo-backend/Cargo.toml

step "cargo build (revo-engine)"
cargo build --locked --bin revo-engine --manifest-path crates/revo-backend/Cargo.toml

step "cargo clippy (revo-gpui, obs-backend)"
cargo clippy --locked --features obs-backend --lib --bins --manifest-path crates/revo-gpui/Cargo.toml -- "${LINTS[@]}"

step "cargo test (revo-gpui, obs-backend)"
cargo test --locked --features obs-backend --lib --manifest-path crates/revo-gpui/Cargo.toml

printf '\n==> all backend checks passed\n'
