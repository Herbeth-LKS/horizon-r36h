#!/bin/bash
# Makes the release zip. Usage: r36h/release/package.sh VERSION GAME CONVERTER_LINUX CONVERTER_EXE EXPORTERS OUTPUT
#   GAME          the console's horizon-official, stripped (toolchain/build.sh)
#   CONVERTER_*   horizon-prepare for the PC (toolchain/Dockerfile.converter)
#   EXPORTERS     the folder from `horizon-prepare compile-exporters`: only Horizon's own classes
set -euo pipefail
V=$1 GAME=$2 LINUX=$3 EXE=$4 EXP=$5 OUTPUT=$6
REPO="$(cd "$(dirname "$0")/../.." && pwd)"; REL="$REPO/r36h/release"
NAME="Horizon-R36H-$V"; D="$OUTPUT/$NAME"
[ -e "$D" ] && { echo "already exists: $D"; exit 1; }
mkdir -p "$D/sdcard/ports/horizon/resources" "$D/converter/exporters" "$D/licenses"

cp "$REPO/r36h/Horizon.sh" "$D/sdcard/ports/"
cp -r "$REL/sdcard/horizon/." "$D/sdcard/ports/horizon/"
install -m755 "$GAME" "$D/sdcard/ports/horizon/horizon-official"

install -m755 "$LINUX" "$D/converter/horizon-prepare"
cp "$EXE" "$D/converter/horizon-prepare.exe"
cp -r "$EXP/server" "$EXP/client" "$EXP/manifest.json" "$D/converter/exporters/"
cp "$REPO/research-lock.json" "$D/converter/"
P=mods/horizon/src/test/java/dev/horizonlab/parity
mkdir -p "$D/converter/$P"; cp -r "$REPO/$P/." "$D/converter/$P/"
mkdir -p "$D/converter/crates/horizon-prepare/src"
cp "$REPO/crates/horizon-prepare/src/exporters.rs" "$D/converter/crates/horizon-prepare/src/"

install -m755 "$REL/convert-linux.sh" "$D/"
sed 's/$/\r/' "$REL/CONVERT-WINDOWS.bat" > "$D/CONVERT-WINDOWS.bat"
cp "$REPO/README.md" "$D/README.md"
cp "$REPO/LICENSE" "$REPO/THIRD_PARTY_NOTICES.md" "$D/licenses/"; cp "$REPO"/LICENSES/* "$D/licenses/"

# Nothing of Mojang's may leave here.
BAD=$(find "$D" -type f \( -name '*.jar' -o -name '*.ogg' -o -name '*.png' -o -name '*.nbt' -o -name '*.mca' \
  -o \( -name '*.class' ! -path '*/dev/horizonlab/parity/*' \) \))
[ -z "$BAD" ] && [ -z "$(ls -A "$D/sdcard/ports/horizon/resources")" ] || { echo "should not be here: $BAD"; exit 1; }
(cd "$OUTPUT" && rm -f "$NAME.zip" && zip -qr9 "$NAME.zip" "$NAME" && sha256sum "$NAME.zip" > "$NAME.zip.sha256")
ls -la "$OUTPUT/$NAME.zip"
