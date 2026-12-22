#!/bin/bash
# Converte a SUA cópia do Minecraft: Java Edition 26.3 para o formato do Horizon. Nada é baixado.
# Uso: ./converter-linux.sh [pasta do Minecraft, do PrismLauncher ou do PolyMC]
set -uo pipefail
AQUI="$(cd "$(dirname "$0")" && pwd)"
SAIDA="$AQUI/cartao/ports/horizon/resources"
V=26.3

e_oficial() { [ -f "$1/versions/$V/$V.jar" ]; }
e_prism() { [ -d "$1/instances" ] && [ -d "$1/libraries" ]; }

PASTA="${1:-}"
if [ -z "$PASTA" ]; then
  D="${XDG_DATA_HOME:-$HOME/.local/share}"
  for P in "$HOME/.minecraft" "$HOME/.var/app/com.mojang.Minecraft/.minecraft" \
           "$D/PrismLauncher" "$HOME/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher" \
           "$D/PolyMC" "$HOME/.var/app/org.polymc.PolyMC/data/PolyMC"; do
    if e_oficial "$P"; then PASTA="$P"; break; fi
    if e_prism "$P" && [ -d "$P/libraries/com/mojang/minecraft/$V" ]; then PASTA="$P"; break; fi
  done
fi
if [ -z "$PASTA" ]; then
  echo "Não achei o Minecraft $V neste computador."
  echo "Abra a versão $V uma vez no seu launcher e tente de novo, ou diga a pasta:"
  echo "  ./converter-linux.sh /caminho/para/.minecraft"
  exit 1
fi
if e_oficial "$PASTA"; then TIPO=--minecraft-dir
elif e_prism "$PASTA" || [ -f "$PASTA/mmc-pack.json" ]; then TIPO=--prism-dir
else echo "Não há Minecraft $V em: $PASTA"; exit 1; fi

echo "Minecraft encontrado em: $PASTA"
echo "Convertendo... leva alguns minutos e usa cerca de 1,5 GB de disco."
chmod +x "$AQUI/conversor/horizon-prepare"
mkdir -p "$SAIDA"
if ! "$AQUI/conversor/horizon-prepare" --prepare --complete "$TIPO" "$PASTA" \
    --root "$AQUI/conversor" --output "$SAIDA"; then
  echo
  echo "A conversão falhou. O motivo está nas linhas acima (veja \"Problemas comuns\" no README)."
  exit 1
fi
# Só cópias de trabalho da conversão.
rm -rf "$AQUI/conversor/.local"
echo
echo "Pronto! Agora copie a pasta \"ports\", de dentro de \"cartao\", para a partição EASYROMS."
