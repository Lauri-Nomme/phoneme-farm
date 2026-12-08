#!/usr/bin/env bash
# Build sherpa-onnx from source WITH TTS (espeak-ng included), so Kokoro speaks
# OOV words and numbers without a lexicon — the same behaviour as the Android
# AAR. Produces vendor/sherpa-onnx/build/lib/{libsherpa-onnx-c-api.so,...}.
set -euo pipefail
cd "$(dirname "$0")/.."
VENDOR=${SHERPA_VENDOR:-$PWD/vendor}
VERSION=${SHERPA_VERSION:-v1.13.2}
SRC="$VENDOR/sherpa-onnx"

if [ ! -d "$SRC/.git" ]; then
  mkdir -p "$VENDOR"
  git clone --depth 1 --branch "$VERSION" https://github.com/k2-fsa/sherpa-onnx.git "$SRC"
fi

cmake -S "$SRC" -B "$SRC/build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
  -DSHERPA_ONNX_ENABLE_TTS=ON \
  -DSHERPA_ONNX_ENABLE_PYTHON=OFF \
  -DSHERPA_ONNX_ENABLE_TESTS=OFF \
  -DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF \
  -DBUILD_SHARED_LIBS=ON

cmake --build "$SRC/build" -j "$(nproc)"
echo "ok: $SRC/build/lib"
