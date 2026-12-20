#!/bin/bash
# Compila o kms-repro (teste mínimo de superfícies e texturas) no container.
# Uso: toolchain/build-repro.sh [aarch64|pc] [argumentos extras do cargo]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=r36h-horizon-build
ALVO="${1:-aarch64}"; shift || true
case "$ALVO" in
  aarch64) TARGET=(--target aarch64-unknown-linux-gnu); FLAGS="-C target-cpu=cortex-a35" ;;
  pc) TARGET=(); FLAGS="" ;;
  *) echo "alvo: aarch64 ou pc" >&2; exit 2 ;;
esac
docker build -q -t "$IMAGE" --build-arg UID="$(id -u)" --build-arg GID="$(id -g)" "$ROOT/toolchain" >/dev/null
# O projeto no mesmo caminho de dentro e de fora: o Cargo.toml aponta para horizon-gbm por caminho absoluto.
docker run --rm \
  -v "$ROOT:$ROOT" \
  -v "$ROOT/target:/target" \
  -v "$ROOT/cargo-cache/registry:/home/dev/.cargo/registry" \
  -v "$ROOT/cargo-cache/git:/home/dev/.cargo/git" \
  -e CARGO_TARGET_DIR=/target/repro \
  -e RUSTFLAGS="$FLAGS" \
  -w "$ROOT/kms-repro" \
  "$IMAGE" \
  cargo build --release "${TARGET[@]}" "$@"
