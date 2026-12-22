#!/usr/bin/env bash
set -euo pipefail

output=$1
case "$output" in /*) ;; *) output="$PWD/$output" ;; esac
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  case "$CARGO_TARGET_DIR" in /*) ;; *) CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR" ;; esac
fi
cd "$(dirname "$0")/.."
starter=$PWD
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
scratch="$CARGO_TARGET_DIR/signal-template-src"
rm -rf "$scratch"
mkdir -p "$scratch"
trap 'rm -rf "$scratch"' EXIT

tar -cf - Cargo.toml Cargo.lock rust-toolchain.toml justfile sdk support parity strategies signals skills scripts templates |
  tar -xf - -C "$scratch"
cd "$scratch"
bash scripts/new-signal.sh signal_fixture
cargo clippy --locked -p bb-signal-signal_fixture --all-targets -- -D warnings
cargo test --locked -p bb-signal-signal_fixture
scripts/build.sh --signal signal_fixture
cd "$starter"
BB_SIGNAL_COMPONENT="$scratch/dist/signal_fixture.wasm" \
  cargo test --locked -p bb-strategy-sdk --test signal_world the_signal_template_exports_the_frozen_world
mkdir -p "$(dirname "$output")"
cp "$scratch/dist/signal_fixture.wasm" "$output"
cp "$scratch/dist/signal_fixture.wasm.sha256" "$output.sha256"
