#!/bin/bash
# Converts YOUR copy of Minecraft: Java Edition 26.3 to Horizon's format. Nothing is downloaded.
# Usage: ./convert-linux.sh [Minecraft, PrismLauncher or PolyMC folder]
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
OUTPUT="$HERE/sdcard/ports/horizon/resources"
V=26.3

is_official() { [ -f "$1/versions/$V/$V.jar" ]; }
is_prism() { [ -d "$1/instances" ] && [ -d "$1/libraries" ]; }

FOLDER="${1:-}"
if [ -z "$FOLDER" ]; then
  D="${XDG_DATA_HOME:-$HOME/.local/share}"
  for P in "$HOME/.minecraft" "$HOME/.var/app/com.mojang.Minecraft/.minecraft" \
           "$D/PrismLauncher" "$HOME/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher" \
           "$D/PolyMC" "$HOME/.var/app/org.polymc.PolyMC/data/PolyMC"; do
    if is_official "$P"; then FOLDER="$P"; break; fi
    if is_prism "$P" && [ -d "$P/libraries/com/mojang/minecraft/$V" ]; then FOLDER="$P"; break; fi
  done
fi
if [ -z "$FOLDER" ]; then
  echo "Minecraft $V was not found on this computer."
  echo "Open version $V once in your launcher and try again, or give its folder:"
  echo "  ./convert-linux.sh /path/to/.minecraft"
  exit 1
fi
if is_official "$FOLDER"; then KIND=--minecraft-dir
elif is_prism "$FOLDER" || [ -f "$FOLDER/mmc-pack.json" ]; then KIND=--prism-dir
else echo "There is no Minecraft $V in: $FOLDER"; exit 1; fi

echo "Minecraft found in: $FOLDER"
echo "Converting... this takes a few minutes and about 1.5 GB of disk."
chmod +x "$HERE/converter/horizon-prepare"
mkdir -p "$OUTPUT"
if ! "$HERE/converter/horizon-prepare" --prepare --complete "$KIND" "$FOLDER" \
    --root "$HERE/converter" --output "$OUTPUT"; then
  echo
  echo "The conversion failed. The reason is in the lines above (see \"Troubleshooting\" in the README)."
  exit 1
fi
# Only the conversion's working copies.
rm -rf "$HERE/converter/.local"
echo
echo "Done! Now copy the \"ports\" folder, inside \"sdcard\", to the EASYROMS partition."
