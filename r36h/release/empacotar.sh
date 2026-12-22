#!/bin/bash
# Monta o zip da release. Uso: r36h/release/empacotar.sh VERSAO JOGO CONVERSOR_LINUX CONVERSOR_EXE EXPORTADORES SAIDA
#   JOGO          horizon-official do console, sem símbolos (toolchain/build.sh)
#   CONVERSOR_*   horizon-prepare para o PC (toolchain/Dockerfile.conversor)
#   EXPORTADORES  a pasta de `horizon-prepare compile-exporters`: só classes do próprio Horizon
set -euo pipefail
V=$1 JOGO=$2 LINUX=$3 EXE=$4 EXP=$5 SAIDA=$6
REPO="$(cd "$(dirname "$0")/../.." && pwd)"; REL="$REPO/r36h/release"
NOME="Horizon-R36H-$V"; D="$SAIDA/$NOME"
[ -e "$D" ] && { echo "já existe: $D"; exit 1; }
mkdir -p "$D/cartao/ports/horizon/resources" "$D/conversor/exporters" "$D/licencas"

cp "$REPO/r36h/pacote/Horizon.sh" "$D/cartao/ports/"
cp -r "$REL/cartao/horizon/." "$D/cartao/ports/horizon/"
install -m755 "$JOGO" "$D/cartao/ports/horizon/horizon-official"

install -m755 "$LINUX" "$D/conversor/horizon-prepare"
cp "$EXE" "$D/conversor/horizon-prepare.exe"
cp -r "$EXP/server" "$EXP/client" "$EXP/manifest.json" "$D/conversor/exporters/"
cp "$REPO/research-lock.json" "$D/conversor/"
P=mods/horizon/src/test/java/dev/horizonlab/parity
mkdir -p "$D/conversor/$P"; cp -r "$REPO/$P/." "$D/conversor/$P/"
mkdir -p "$D/conversor/crates/horizon-prepare/src"
cp "$REPO/crates/horizon-prepare/src/exporters.rs" "$D/conversor/crates/horizon-prepare/src/"

install -m755 "$REL/converter-linux.sh" "$D/"
sed 's/$/\r/' "$REL/CONVERTER-WINDOWS.bat" > "$D/CONVERTER-WINDOWS.bat"
cp "$REPO/README.md" "$D/LEIA-ME.md"
cp "$REPO/LICENSE" "$REPO/THIRD_PARTY_NOTICES.md" "$D/licencas/"; cp "$REPO"/LICENSES/* "$D/licencas/"

# Nada da Mojang pode sair daqui.
RUIM=$(find "$D" -type f \( -name '*.jar' -o -name '*.ogg' -o -name '*.png' -o -name '*.nbt' -o -name '*.mca' \
  -o \( -name '*.class' ! -path '*/dev/horizonlab/parity/*' \) \))
[ -z "$RUIM" ] && [ -z "$(ls -A "$D/cartao/ports/horizon/resources")" ] || { echo "não era para estar aqui: $RUIM"; exit 1; }
(cd "$SAIDA" && rm -f "$NOME.zip" && zip -qr9 "$NOME.zip" "$NOME" && sha256sum "$NOME.zip" > "$NOME.zip.sha256")
ls -la "$SAIDA/$NOME.zip"
