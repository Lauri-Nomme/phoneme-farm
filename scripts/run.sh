#!/usr/bin/env bash
# Start phoneme-farm. Requires models in ./models (gitignored) or PF_MODEL_DIR.
set -euo pipefail
cd "$(dirname "$0")/.."
export PYTHONPATH="$PWD/src${PYTHONPATH:+:$PYTHONPATH}"
exec python3 -m phoneme_farm.front
