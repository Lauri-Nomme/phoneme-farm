#!/usr/bin/env bash
# Build the Rust worker against the locally built sherpa-onnx.
set -euo pipefail
cd "$(dirname "$0")/.."
VENDOR=${SHERPA_VENDOR:-$PWD/vendor}
export SHERPA_SRC="$VENDOR/sherpa-onnx"
export SHERPA_LIB_DIR="$SHERPA_SRC/build/lib"
cargo build --release --manifest-path rust/worker/Cargo.toml
echo "ok: rust/worker/target/release/phoneme-worker"
