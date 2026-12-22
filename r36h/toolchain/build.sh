#!/bin/bash
# Cross-compiles Horizon for the R36H (aarch64, dArkOSen) inside the container.
# Usage: toolchain/build.sh [extra cargo arguments]
#   default: "fast" profile, horizon-official binary
#   SRC=code folder (default: horizon/); LOCKED= (empty) lets cargo update Cargo.lock
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=r36h-horizon-build
mkdir -p "$ROOT/target" "$ROOT/cargo-cache/registry" "$ROOT/cargo-cache/git"

docker build -q -t "$IMAGE" --build-arg UID="$(id -u)" --build-arg GID="$(id -g)" "$ROOT/toolchain" >/dev/null

# The main repository's .git at the same path: worktrees point to it and build.rs reads the
# commit (git rev-parse HEAD).
# Without -Zthreads=8 from .cargo/config.toml: it does not help a release build and costs RAM.
docker run --rm \
  -v "${SRC:-$ROOT/horizon}:/src" \
  -v "$ROOT/horizon/.git:$ROOT/horizon/.git:ro" \
  -v "$ROOT/target:/target" \
  -v "$ROOT/cargo-cache/registry:/home/dev/.cargo/registry" \
  -v "$ROOT/cargo-cache/git:/home/dev/.cargo/git" \
  -e RUSTFLAGS="${RUSTFLAGS:--C target-cpu=cortex-a35}" \
  "$IMAGE" \
  cargo build ${LOCKED---locked} --profile "${PROFILE:-fast}" --target aarch64-unknown-linux-gnu \
    -p horizon-official --bin horizon-official "$@"
