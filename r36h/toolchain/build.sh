#!/bin/bash
# Cross-compila o Horizon para o R36H (aarch64, dArkOSen) dentro do container.
# Uso: toolchain/build.sh [argumentos extras do cargo]
#   padrão: perfil "fast", binário horizon-official
#   SRC=pasta do código (padrão: horizon/); LOCKED= (vazio) deixa o cargo atualizar o Cargo.lock
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=r36h-horizon-build
mkdir -p "$ROOT/target" "$ROOT/cargo-cache/registry" "$ROOT/cargo-cache/git"

docker build -q -t "$IMAGE" --build-arg UID="$(id -u)" --build-arg GID="$(id -g)" "$ROOT/toolchain" >/dev/null

# O .git do repositório principal no mesmo caminho: os worktrees (horizon-gbm) apontam para ele
# e build.rs lê o commit (git rev-parse HEAD).
# Sem -Zthreads=8 do .cargo/config.toml: num build de release não ajuda e pesa na RAM.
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
