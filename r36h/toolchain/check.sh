#!/bin/bash
# cargo check/test in the container, for the PC. Usage: toolchain/check.sh check -p horizon-client
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
docker run --rm -v "${SRC:-$ROOT/horizon-gbm}:/src" -v "$ROOT/horizon/.git:$ROOT/horizon/.git:ro" \
  -v "$ROOT/target-check:/target" -v "$ROOT/cargo-cache/registry:/home/dev/.cargo/registry" \
  -v "$ROOT/cargo-cache/git:/home/dev/.cargo/git" -e RUSTFLAGS="" r36h-horizon-build cargo "$@"
