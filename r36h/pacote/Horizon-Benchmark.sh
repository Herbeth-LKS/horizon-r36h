#!/bin/bash
# Benchmark do Horizon no R36H: roda o benchmark do próprio jogo (--benchmark travel: cria o
# mundo "horizon-benchmark", em criativo, sem mexer nos seus mundos; voa um trajeto fixo e
# mede) em várias configurações, uma depois da outra, sem precisar jogar. Cada uma leva uns
# 5 minutos. SELECT+START interrompe a série. Os resultados ficam em ports/horizon/bench/.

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
command -v get_controls >/dev/null && get_controls
directory=${directory:-roms}
ESUDO=${ESUDO:-sudo}

GAMEDIR="/$directory/ports/horizon"
OUT="$GAMEDIR/bench"
cd "$GAMEDIR" || exit 1
mkdir -p "$OUT"
rm -f "$OUT"/*
exec > >(tee "$OUT/script.log") 2>&1

msg() {
  printf '\033c%s\n' "$1" > /dev/tty0 2>/dev/null
  echo "$1"
}
$ESUDO chmod 666 /dev/tty0 2>/dev/null
chmod +x "$GAMEDIR/horizon-official"

GOVS="$(ls /sys/devices/system/cpu/cpufreq/policy*/scaling_governor 2>/dev/null) $(ls -d /sys/class/devfreq/*gpu* /sys/class/devfreq/dmc 2>/dev/null | sed 's|$|/governor|')"
OLD=""
for f in $GOVS; do
  OLD="$OLD $f=$(cat "$f")"
  echo performance | $ESUDO tee "$f" >/dev/null 2>&1
done
# Memória (DDR) travada em 786 MHz enquanto o jogo roda: a etapa mais pesada da GPU espera pela
# memória (teste 35: a GPU 15% mais rápida não ganhou nada). 786 MHz é a frequência mais alta da
# tabela do próprio console (dmc-opp-table, com a voltagem do fabricante); a regra do sistema pode
# deixá-la em 528. Volta ao que era ao sair. MEMORIA_786=0 deixa como estava.
DMC=/sys/class/devfreq/dmc
memoria_mhz() { local f; read -r f < "$DMC/cur_freq" 2>/dev/null; echo $(( ${f:-0} / 1000000 )); }
if [ -d "$DMC" ]; then
  OLD="$DMC/min_freq=$(cat "$DMC/min_freq" 2>/dev/null) $DMC/max_freq=$(cat "$DMC/max_freq" 2>/dev/null) $OLD"
  echo "memória: tabela $(cat "$DMC/available_frequencies" 2>/dev/null), governor $(cat "$DMC/governor" 2>/dev/null), mín $(cat "$DMC/min_freq" 2>/dev/null) máx $(cat "$DMC/max_freq" 2>/dev/null), agora $(memoria_mhz) MHz, status $(cat "$DMC/system_status" 2>/dev/null)"
fi
travar_memoria() {
  [ -d "$DMC" ] || return 0
  if ! grep -qw 786000000 "$DMC/available_frequencies" 2>/dev/null; then
    echo "memória: 786 MHz não está na tabela; fica como está"
    return 0
  fi
  echo 786000000 | $ESUDO tee "$DMC/max_freq" >/dev/null 2>&1
  echo 786000000 | $ESUDO tee "$DMC/min_freq" >/dev/null 2>&1
  sleep 1
  echo "memória: travada em 786 MHz; agora $(memoria_mhz) MHz"
}
soltar_memoria() {
  [ -d "$DMC" ] || return 0
  for p in $OLD; do
    case "$p" in "$DMC"/m*_freq=*) echo "${p#*=}" | $ESUDO tee "${p%%=*}" >/dev/null 2>&1 ;; esac
  done
  sleep 1
  echo "memória: como o sistema deixa; agora $(memoria_mhz) MHz"
}
# Clock da CPU: "solto" usa o primeiro governor que sobe sob demanda que o console tiver.
CPUFREQ=/sys/devices/system/cpu/cpu0/cpufreq
clock_cpu() { # preso | solto
  local g=performance d f
  if [ "$1" = solto ]; then
    for d in interactive schedutil ondemand; do
      grep -qw "$d" "$CPUFREQ/scaling_available_governors" 2>/dev/null && { g=$d; break; }
    done
  fi
  for f in /sys/devices/system/cpu/cpufreq/policy*/scaling_governor; do
    echo "$g" | $ESUDO tee "$f" >/dev/null 2>&1
  done
  echo "CPU: governor $(cat "$CPUFREQ/scaling_governor" 2>/dev/null) (há: $(cat "$CPUFREQ/scaling_available_governors" 2>/dev/null))"
}
temperatura() { echo $(( $(cat /sys/class/thermal/thermal_zone*/temp 2>/dev/null | sort -n | tail -n1) / 1000 )); }
esfriar() {
  local t0; t0=$(date +%s)
  while [ "$(temperatura)" -gt 65 ] && [ $(( $(date +%s) - t0 )) -lt 180 ]; do sleep 5; done
}
# Swap: o jogo precisa de ~900 MB (RAM + zram) e o console tem 1 GB. O dArkOSen liga um zram no
# boot, mas às vezes ele não está ativo (teste 21: swap 0 e o jogo morreu por falta de memória ao
# criar um mundo). Sem swap ativo, liga o zram do próprio sistema (zram_autostart.sh) ou um igual.
if ! awk 'NR>1{found=1} END{exit !found}' /proc/swaps; then
  echo "ligando o swap (zram)"
  if [ -x /usr/local/bin/zram_autostart.sh ]; then
    $ESUDO /usr/local/bin/zram_autostart.sh >/dev/null 2>&1
  fi
  if ! awk 'NR>1{found=1} END{exit !found}' /proc/swaps; then
    $ESUDO modprobe zram num_devices=1 2>/dev/null
    $ESUDO swapoff /dev/zram0 2>/dev/null
    echo 1 | $ESUDO tee /sys/block/zram0/reset >/dev/null 2>&1
    echo lz4 | $ESUDO tee /sys/block/zram0/comp_algorithm >/dev/null 2>&1
    echo 768M | $ESUDO tee /sys/block/zram0/disksize >/dev/null 2>&1
    $ESUDO mkswap /dev/zram0 >/dev/null 2>&1
    $ESUDO swapon -p 5 /dev/zram0 2>/dev/null
  fi
fi
echo "swap: $(awk 'NR>1{printf "%s %d MB; ", $1, $3/1024}' /proc/swaps)"
OLD_SWAPPINESS=$(cat /proc/sys/vm/swappiness)
echo 100 | $ESUDO tee /proc/sys/vm/swappiness >/dev/null 2>&1
restore() {
  [ -f "$OUT/horizon-graphics.original.txt" ] && restore_gfx
  for p in $OLD; do echo "${p#*=}" | $ESUDO tee "${p%%=*}" >/dev/null 2>&1; done
  echo "$OLD_SWAPPINESS" | $ESUDO tee /proc/sys/vm/swappiness >/dev/null 2>&1
  pkill -f gptokeyb 2>/dev/null
  sync
}
trap restore EXIT

# O mesmo ambiente do Horizon.sh.
export HORIZON_HOME="$GAMEDIR/home"
export HORIZON_GRAPHICS_API=opengl
export WINIT_KMS=1
export HORIZON_ATLAS_MAX=4096
export HORIZON_SUBMIT_THREAD=1
export WGPU_KMS_PRESENT=fence-direct:5 WGPU_GLES_SKIP_REPEATS=2
export WGPU_GLES_BUSY_COPY=$(head -n1 "$GAMEDIR/copia.txt" 2>/dev/null | grep -xE "compute|finish" || echo finish)
export HORIZON_SECTION_STAGING_MIB=1
export WGPU_GLES_UPLOAD_FINISH=nomap
export WGPU_GLES_TRACE=0
export RUST_BACKTRACE=1
# Medição: FPS e tempos do jogo, e as partes de cada quadro no OpenGL, a cada 10 s no log.
export HORIZON_FRAME_LOG=10
export HORIZON_FRAME_LOG_SLOW=40
export WGPU_GLES_STATS=10
# Como no jogo: ícones animados da interface parados (teste 19).
export HORIZON_HUD_ANIMATE=off

# nome | variáveis | argumentos extras | ajustes em game/horizon-graphics.txt (chave:valor,...)
# Rodada 19 (build 35), com 3 chunks, na ordem A-B-B-A: como era (5 imagens na fila, o mundo
# andando pela hora em que o quadro começa) e o relógio da tela com a fila curta. O que importa
# é a linha "display:" do log: passos irregulares e tempo do início do quadro até a tela.
T="HORIZON_TERRAIN_LITE=1 HORIZON_TERRAIN_SPLIT=1 HORIZON_TERRAIN_UBO=1 HORIZON_TERRAIN_BRIDGE=48 HORIZON_TERRAIN_MERGE=1 HORIZON_HUD_RING=3 WGPU_GLES_GPU_TIME=10 WGPU_GLES_MEDIUMP_VARYINGS=vs_lite,vs_lite_opaque,vs_lite_cutout,vs_lite_opaque_indexed,vs_lite_cutout_indexed,fs_lite_opaque,fs_lite,fs_lite_translucent HORIZON_ENTITY_RING=3 MEMORIA_786=1"
CONFIGS=(
  "rd3-fila-antiga-1|$T HORIZON_ARENA_PAGE_MIB=8 WGPU_KMS_PRESENT=fence-direct:5||chunkUpdates:4"
  "rd3-relogio-tela-1|$T HORIZON_ARENA_PAGE_MIB=8 WGPU_KMS_PRESENT=fence-direct:4 HORIZON_DISPLAY_CLOCK=1||chunkUpdates:4"
  "rd3-relogio-tela-2|$T HORIZON_ARENA_PAGE_MIB=8 WGPU_KMS_PRESENT=fence-direct:4 HORIZON_DISPLAY_CLOCK=1||chunkUpdates:4"
  "rd3-fila-antiga-2|$T HORIZON_ARENA_PAGE_MIB=8 WGPU_KMS_PRESENT=fence-direct:5||chunkUpdates:4"
)
GFX="$GAMEDIR/game/horizon-graphics.txt"
OPTS="$GAMEDIR/game/options.txt"
cp "$GFX" "$OUT/horizon-graphics.original.txt"
# O jogo grava em options.txt a distância passada por --render-distance ao sair: as opções do
# jogador voltam ao original depois de cada configuração e no fim.
cp "$OPTS" "$OUT/options.original.txt"
restore_gfx() {
  cp "$OUT/horizon-graphics.original.txt" "$GFX"
  cp "$OUT/options.original.txt" "$OPTS"
  sync
}

echo "=== $(date) ===" > "$OUT/resultado.txt"
N=0
for C in "${CONFIGS[@]}"; do
  N=$((N + 1))
  IFS='|' read -r NOME VARS EXTRA AJUSTES <<< "$C"
  restore_gfx
  IFS=',' read -ra PARES <<< "$AJUSTES"
  for PAR in "${PARES[@]}"; do
    sed -i "s/^${PAR%%:*}:.*/$PAR/" "$GFX"
  done
  case "$NOME" in
    rd3*) EXTRA="$EXTRA --render-distance 3" ;;
    rd6*) EXTRA="$EXTRA --render-distance 6" ;;
    *) EXTRA="$EXTRA --render-distance 4" ;;
  esac
  if [[ " $VARS " == *" MEMORIA_786=1 "* ]]; then M=$(travar_memoria); else M=$(soltar_memoria); fi
  echo "$NOME: $M" >> "$OUT/resultado.txt"
  # Descansa com a CPU solta, para esfriar igual nas duas configurações.
  clock_cpu solto >/dev/null
  [ "$N" -gt 1 ] && msg "Esfriando o console antes do teste $N de ${#CONFIGS[@]}..."
  esfriar
  case " $VARS " in *" CLOCK=solto "*) M=$(clock_cpu solto) ;; *) M=$(clock_cpu preso) ;; esac
  echo "$NOME: $M; começou a $(temperatura) °C" >> "$OUT/resultado.txt"
  echo "segundos cpu_mhz cpu_max_mhz gpu_mhz temp_c" > "$OUT/$NOME-calor.txt"
  msg "Benchmark $N de ${#CONFIGS[@]}: $NOME (uns 5 minutos; SELECT+START interrompe)"
  BEFORE=$(ls "$GAMEDIR/game/benchmarks/" 2>/dev/null)
  # shellcheck disable=SC2086
  env $VARS ./horizon-official --resources "$GAMEDIR/resources" --game-dir "$GAMEDIR/game" \
    --fullscreen --benchmark travel $EXTRA > "$OUT/$NOME-saida.txt" 2>&1 &
  PID=$!
  if [ -n "$GPTOKEYB" ]; then
    $GPTOKEYB "horizon-official" -c "$GAMEDIR/horizon.gptk" &
  fi
  # Encerra se ficar 30 s sem usar CPU (travado) ou passar de 15 minutos.
  HZ=$(getconf CLK_TCK 2>/dev/null || echo 100)
  LAST=-1; PARADO=0; T0=$(date +%s); R=""
  while kill -0 "$PID" 2>/dev/null; do
    sleep 3
    read -r _ _ _ _ _ _ _ _ _ _ _ UT ST _ <<< "$(sed 's/.*) //' /proc/$PID/stat 2>/dev/null)"
    CPU=$(( (${UT:-0} + ${ST:-0}) / HZ ))
    if [ "$CPU" = "$LAST" ]; then PARADO=$((PARADO + 1)); else PARADO=0; fi
    LAST=$CPU
    MEM_VISTAS="$MEM_VISTAS $(memoria_mhz)"
    echo "$(( $(date +%s) - T0 )) $(( $(cat $CPUFREQ/scaling_cur_freq) / 1000 )) $(( $(cat $CPUFREQ/scaling_max_freq) / 1000 )) $(( $(cat /sys/class/devfreq/*gpu*/cur_freq | head -n1) / 1000000 )) $(temperatura)" >> "$OUT/$NOME-calor.txt"
    if [ "$PARADO" -ge 10 ]; then R="travou"; kill -9 "$PID"; fi
    if [ $(( $(date +%s) - T0 )) -ge 900 ]; then R="tempo esgotado"; kill -9 "$PID"; fi
  done
  wait "$PID"; RC=$?
  pkill -f gptokeyb 2>/dev/null
  cp "$HORIZON_HOME/logs/latest.log" "$OUT/$NOME-log.txt" 2>/dev/null
  NOVO=$(comm -13 <(echo "$BEFORE") <(ls "$GAMEDIR/game/benchmarks/" 2>/dev/null) | tail -n1)
  [ -n "$NOVO" ] && cp "$GAMEDIR/game/benchmarks/$NOVO" "$OUT/$NOME.json"
  [ -z "$R" ] && { if [ -n "$NOVO" ]; then R="terminou"; else R="saiu sem relatório (código $RC)"; fi; }
  echo "$NOME: $R em $(( $(date +%s) - T0 )) s; memória durante (MHz):$(echo $MEM_VISTAS | tr ' ' '\n' | sort -n | uniq -c | awk '{printf " %s=%sx", $2, $1}')" >> "$OUT/resultado.txt"
  MEM_VISTAS=""
  sync
  # SELECT+START (gptokeyb mata o jogo: código 137 sem ter travado) interrompe a série.
  if [ "$RC" = 137 ] && [ -z "$NOVO" ] && [ "$R" != "travou" ] && [ "$R" != "tempo esgotado" ]; then
    echo "interrompido" >> "$OUT/resultado.txt"
    break
  fi
  sleep 2
done

cat "$OUT/resultado.txt"
msg "Benchmark terminado: resultados em ports/horizon/bench/"
sleep 3
printf '\033c' > /dev/tty0 2>/dev/null
command -v pm_finish >/dev/null && pm_finish
exit 0
