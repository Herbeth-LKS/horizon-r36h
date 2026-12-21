#!/bin/bash
# Teste da GPU para o port do Horizon: roda o kms-repro (sem o jogo e sem nada do Minecraft)
# em vários cenários. Cada um repete as trocas de tela e os envios de textura do Horizon com
# uma mudança. Um cenário que trava é encerrado em 45 s. O resumo fica em
# ports/horizon/teste-gpu/resultado.txt e o log de cada cenário na mesma pasta.

XDG_DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
if [ -d "/opt/system/Tools/PortMaster/" ]; then
  controlfolder="/opt/system/Tools/PortMaster"
elif [ -d "/opt/tools/PortMaster/" ]; then
  controlfolder="/opt/tools/PortMaster"
elif [ -d "$XDG_DATA_HOME/PortMaster/" ]; then
  controlfolder="$XDG_DATA_HOME/PortMaster"
else
  controlfolder="/roms/ports/PortMaster"
fi
[ -f "$controlfolder/control.txt" ] && source "$controlfolder/control.txt"
[ -f "${controlfolder}/mod_${CFW_NAME}.txt" ] && source "${controlfolder}/mod_${CFW_NAME}.txt"
directory=${directory:-roms}
ESUDO=${ESUDO:-sudo}

GAMEDIR="/$directory/ports/horizon"
OUT="$GAMEDIR/teste-gpu"
cd "$GAMEDIR" || exit 1
mkdir -p "$OUT"
rm -f "$OUT"/*.log "$OUT"/*.txt
exec > >(tee "$OUT/script.log") 2>&1

msg() {
  printf '\033c%s\n' "$1" > /dev/tty0 2>/dev/null
  echo "$1"
}
$ESUDO chmod 666 /dev/tty0 2>/dev/null
chmod +x "$GAMEDIR/kms-repro"

GOVS="$(ls /sys/devices/system/cpu/cpufreq/policy*/scaling_governor 2>/dev/null) $(ls -d /sys/class/devfreq/*gpu* /sys/class/devfreq/dmc 2>/dev/null | sed 's|$|/governor|')"
OLD=""
for f in $GOVS; do
  OLD="$OLD $f=$(cat "$f")"
  echo performance | $ESUDO tee "$f" >/dev/null 2>&1
done
restore() {
  for p in $OLD; do echo "${p#*=}" | $ESUDO tee "${p%%=*}" >/dev/null 2>&1; done
  sync
}
trap restore EXIT

echo "=== $(date) ===" > "$OUT/resultado.txt"
# Só os do buffer do mundo (uns 2 minutos). TODOS=1 roda também os antigos.
TODOS=0
CENARIOS=$(./kms-repro lista | cut -f1)
[ "$TODOS" = 1 ] || CENARIOS=$(echo "$CENARIOS" | grep -E '^mundo-')
TOTAL=$(echo "$CENARIOS" | wc -l)
N=0
for C in $CENARIOS; do
  N=$((N + 1))
  msg "Teste da GPU: cenário $N de $TOTAL ($C)... no máximo 45 s cada"
  DMESG_START=$($ESUDO dmesg 2>/dev/null | wc -l)
  WGPU_GLES_TRACE=1 WGPU_GLES_TRACE_FILE="$OUT/$C-rastro.txt" RUST_BACKTRACE=1 \
    ./kms-repro "$C" /dev/dri/card0 > "$OUT/$C.log" 2>&1 &
  PID=$!
  # Espera até 45 s; se não terminou, anota onde cada thread parou e encerra.
  for _ in $(seq 90); do
    kill -0 "$PID" 2>/dev/null || break
    sleep 0.5
  done
  if kill -0 "$PID" 2>/dev/null; then
    {
      echo "=== travou: threads ==="
      for TASK in /proc/$PID/task/*; do
        echo "--- thread ${TASK##*/} $(cat "$TASK/comm" 2>/dev/null) estado=$(awk '{print $3}' "$TASK/stat" 2>/dev/null) wchan=$(cat "$TASK/wchan" 2>/dev/null)"
        $ESUDO cat "$TASK/stack" 2>/dev/null
      done
    } >> "$OUT/$C.log"
    kill -9 "$PID" 2>/dev/null
    wait "$PID" 2>/dev/null
    R="TRAVOU"
  else
    wait "$PID"
    RC=$?
    if grep -q "RESULTADO: passou" "$OUT/$C.log"; then R="passou"; else R="falhou (código $RC)"; fi
  fi
  ONDE=$(grep -v "^\s*$" "$OUT/$C.log" | grep -v "=== travou\|^--- thread\|^\[<" | grep -E "^ *[0-9]+\.[0-9]+s" | tail -n1 | cut -c1-120)
  grep -oE "CARGA: .*" "$OUT/$C.log" | sed "s/^/$C  /" >> "$OUT/resultado.txt"
  printf '%-14s %-18s último passo: %s\n' "$C" "$R" "$ONDE" >> "$OUT/resultado.txt"
  $ESUDO dmesg 2>/dev/null | tail -n +"$((DMESG_START + 1))" > "$OUT/$C-dmesg.log"
  sync
  sleep 1
done

# O melhor modo de copiar pedaços do mundo, para o Horizon.sh: o de menor p99 entre os que passaram.
fps_p99() { grep -q "RESULTADO: passou" "$OUT/$1.log" 2>/dev/null && sed -n 's/.*CARGA:.*p99 \([0-9]*\)\..*/\1/p' "$OUT/$1.log"; }
E=$(fps_p99 mundo-espera); P=$(fps_p99 mundo-compute)
COPIA=finish
[ -n "$P" ] && [ "$P" -le "${E:-9999}" ] && COPIA=compute
echo "$COPIA" > "$GAMEDIR/copia.txt"
echo "melhor cópia: $COPIA (p99: espera ${E:-falhou} ms, compute ${P:-falhou} ms)" >> "$OUT/resultado.txt"

cat "$OUT/resultado.txt"
msg "Teste da GPU terminado: veja ports/horizon/teste-gpu/resultado.txt"
sleep 3
printf '\033c' > /dev/tty0 2>/dev/null
command -v pm_finish >/dev/null && pm_finish
exit 0
