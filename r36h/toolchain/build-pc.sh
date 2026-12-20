#!/bin/bash
# Compila, para o notebook (x86-64, dentro do mesmo container Debian trixie), as ferramentas do
# mesmo commit do cliente do console: horizon-prepare e horizon-server.
# Uso: SRC=pasta do código (padrão: horizon-gbm/) toolchain/build-pc.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=r36h-horizon-build
docker build -q -t "$IMAGE" --build-arg UID="$(id -u)" --build-arg GID="$(id -g)" "$ROOT/toolchain" >/dev/null
docker run --rm \
  -v "${SRC:-$ROOT/horizon-gbm}:/src" \
  -v "$ROOT/horizon/.git:$ROOT/horizon/.git:ro" \
  -v "$ROOT/target:/target" \
  -v "$ROOT/cargo-cache/registry:/home/dev/.cargo/registry" \
  -v "$ROOT/cargo-cache/git:/home/dev/.cargo/git" \
  -e RUSTFLAGS="" \
  "$IMAGE" \
  cargo build --locked --profile fast -p horizon-prepare --bin horizon-prepare -p horizon-server --bin horizon-server
