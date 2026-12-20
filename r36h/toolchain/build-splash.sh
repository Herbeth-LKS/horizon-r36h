#!/bin/bash
# Compila o horizon-splash (tela de carregamento) no container.
# Uso: toolchain/build-splash.sh [aarch64|pc]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=r36h-horizon-build
ALVO="${1:-aarch64}"
case "$ALVO" in
  aarch64) TARGET=(--target aarch64-unknown-linux-gnu); FLAGS="-C target-cpu=cortex-a35" ;;
  pc) TARGET=(); FLAGS="" ;;
  *) echo "alvo: aarch64 ou pc" >&2; exit 2 ;;
esac
docker run --rm \
  -v "$ROOT:$ROOT" \
  -v "$ROOT/target:/target" \
  -v "$ROOT/cargo-cache/registry:/home/dev/.cargo/registry" \
  -v "$ROOT/cargo-cache/git:/home/dev/.cargo/git" \
  -e CARGO_TARGET_DIR=/target/splash \
  -e RUSTFLAGS="$FLAGS" \
  -w "$ROOT/splash" \
  "$IMAGE" \
  cargo build --release "${TARGET[@]}"
