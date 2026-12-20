#!/bin/bash
# Prepara os recursos do Horizon a partir da SUA cópia do Minecraft 26.3 baixada pelo PolyMC,
# com o horizon-prepare do mesmo commit do cliente do console (target/fast, x86-64), dentro do
# container (Java 25). Saída: pacote/ports/horizon/resources (só no seu cartão; não distribua).
# Uso: toolchain/prepare.sh [pasta do PolyMC ou de uma instância] (padrão: ~/.local/share/PolyMC)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
POLY="${1:-$HOME/.local/share/PolyMC}"
OUT="$ROOT/pacote/ports/horizon/resources"
mkdir -p "$OUT"
docker run --rm \
  -v "$ROOT/horizon-gbm:/src" \
  -v "$ROOT/horizon/.git:$ROOT/horizon/.git:ro" \
  -v "$ROOT/target/fast/horizon-prepare:/usr/local/bin/horizon-prepare:ro" \
  -v "$POLY:/polymc:ro" \
  -v "$OUT:/out" \
  -e JAVA_HOME=/usr/lib/jvm/java-25-openjdk-amd64 \
  r36h-horizon-build \
  horizon-prepare --prepare --complete --prism-dir /polymc --root /src --output /out
