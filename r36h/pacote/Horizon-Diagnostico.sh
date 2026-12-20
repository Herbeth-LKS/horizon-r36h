#!/bin/bash
# Horizon (Minecraft: Java Edition 26.3 em Rust) no R36H com dArkOSen. Port experimental.
# DIAGNÓSTICO: como o Horizon.sh, mas grava perfil de desempenho (perf/), tempos da GPU e RAM,
# temperatura e frequências a cada 2 s (ram-*.log). Pesa um pouco: use só para medir.
# Os arquivos do Minecraft NÃO vêm junto: ponha em ports/horizon/resources os recursos que o
# horizon-prepare gerou a partir da SUA cópia do jogo (veja ports/horizon/LEIA-ME.txt).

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
cd "$GAMEDIR" || exit 1
> "$GAMEDIR/log.txt" && exec > >(tee "$GAMEDIR/log.txt") 2>&1

msg() {
  printf '\033c%s\n' "$1" > /dev/tty0 2>/dev/null
  echo "$1"
}

$ESUDO chmod 666 /dev/tty0 2>/dev/null
chmod +x "$GAMEDIR/horizon-official"

# Sem os recursos preparados o Horizon abre a própria tela "recursos faltando": já serve de
# teste da tela (KMS/GBM), da GPU (OpenGL) e do controle, sem nada do Minecraft.
if [ -z "$(ls -A "$GAMEDIR/resources" 2>/dev/null)" ]; then
  echo "resources/ vazia: teste só da tela de recursos faltando"
fi
msg "Horizon: carregando... (o primeiro início é lento)"

# O que o aparelho tem, para o log do primeiro teste.
echo "=== $(date) ==="
uname -a
free -m
cat /proc/swaps
echo "--- processos que mais usam RAM (KB) ---"
ps -eo rss,comm --sort=-rss 2>/dev/null | head -n 8
ls -l /dev/dri/ 2>&1
cat /sys/class/drm/card0-*/modes 2>/dev/null | head -3

# CPU, GPU e memória no máximo enquanto o jogo roda (devolve ao sair).
GOVS="$(ls /sys/devices/system/cpu/cpufreq/policy*/scaling_governor 2>/dev/null) $(ls -d /sys/class/devfreq/*gpu* /sys/class/devfreq/dmc 2>/dev/null | sed 's|$|/governor|')"
OLD=""
for f in $GOVS; do
  OLD="$OLD $f=$(cat "$f")"
  echo performance | $ESUDO tee "$f" >/dev/null 2>&1
done
# Mais zram: com o jogo perto de 700 MB, o kernel sem isso descarta o código do próprio jogo
# (lido de novo do cartão a cada uso) em vez de comprimir memória parada.
# Swap: o jogo precisa de ~900 MB (RAM + zram) e o console tem 1 GB. O dArkOSen liga um zram no
# boot, mas às vezes ele não está ativo (teste 21: swap 0 e o jogo morreu por falta de memória ao
# criar um mundo). Sem swap ativo, liga o zram do próprio sistema (zram_autostart.sh) ou um igual.
if ! awk 'NR>1{found=1} END{exit !found}' /proc/swaps; then
  msg "Horizon: ligando o swap (zram)..."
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
  for p in $OLD; do echo "${p#*=}" | $ESUDO tee "${p%%=*}" >/dev/null 2>&1; done
  echo "$OLD_SWAPPINESS" | $ESUDO tee /proc/sys/vm/swappiness >/dev/null 2>&1
  [ -n "$RAMLOG_PID" ] && kill "$RAMLOG_PID" 2>/dev/null
  sync
}
trap restore EXIT

export HORIZON_HOME="$GAMEDIR/home"
export HORIZON_GRAPHICS_API=opengl
export WINIT_KMS=1
# A textura única do HUD (itens, blocos, interface) em no máximo 4096x4096 (64 MB): sem isso
# ela tem 112 MB e, somada à cópia anterior, esgota a memória da GPU ao abrir o menu.
export HORIZON_ATLAS_MAX=4096
# Tudo numa thread só, como no port Android: a thread de envio do Horizon ("Render submit",
# medida só com Vulkan) mostra os quadros por outra thread, e o driver da Mali (OpenGL ES)
# trava ao enviar texturas pela thread principal depois disso.
export HORIZON_SUBMIT_THREAD=0
# Rastro das últimas operações de GPU (diagnóstico; custa CPU): WGPU_GLES_TRACE=1 grava em
# gl-rastro-<opção>.txt as operações anteriores a uma que trave por 8 s.
export WGPU_GLES_TRACE=0
# Resumo de FPS e tempos de quadro no log do jogo a cada 10 s (home/logs/latest.log).
export HORIZON_FRAME_LOG=10
export WGPU_GLES_STATS=10
# Texturas animadas (água, lava, fogo) atualizadas a cada 2 ticks: mesma velocidade, metade
# dos envios de textura (no benchmark, as animações custavam 13-20% do FPS).
export HORIZON_ANIMATE_EVERY=2
# Ícones animados da interface (itens no inventário/hotbar) parados no primeiro quadro: eram
# 63 ícones copiados pela CPU a cada tick (~700/s). Parados: +7% FPS parado, +38% voando
# (teste 19). Água, lava e fogo no mundo continuam animados.
export HORIZON_HUD_ANIMATE=off
# Mobs longe de você pensam menos (configuração agressiva): até 12 blocos todo tick; até 24 a
# cada 4 ticks; além disso a cada 20 ticks (1x por segundo). Monstros: todo tick até 24 blocos,
# para não ficarem lentos ao te perseguir. Mob ferido, pegando fogo ou caindo sempre pensa.
# Formato: perto,meio,a_cada_meio,a_cada_longe,monstro_perto. Vazio desliga.
export HORIZON_MOB_ACTIVATION=12,24,4,20,24
# Mob que não pensou neste tick: reaproveita o que já foi dito dele no tick anterior, em vez de
# montar tudo de novo. 0 desliga.
export HORIZON_MOB_STATE_REUSE=1
# Fundo do menu (também aparece ao renascer) em 512 px por face, o que a tela mostra, e mantido na
# memória: o original de 24 MB era decodificado e enviado de novo a cada renascimento e parava o
# jogo por mais de 1 s (teste 23). Sem a linha, volta ao original.
export HORIZON_PANORAMA_MAX=512
# Procura de mobs novos: 1 = a cada tick, como no jogo original. 4 = a cada 4 ticks, mais leve,
# mas os mobs demoram mais para reaparecer.
export HORIZON_SPAWN_EVERY=1
rm -f "$GAMEDIR"/gl-rastro*.txt "$GAMEDIR"/travado*.txt "$GAMEDIR"/ram*.log "$GAMEDIR"/log-jogo-*.txt
export RUST_BACKTRACE=1
export SDL_GAMECONTROLLERCONFIG="${sdl_controllerconfig:-$SDL_GAMECONTROLLERCONFIG}"

# Proteção dos 30 fps: se os gráficos foram trocados por um preset do menu (Ultra, por exemplo) ou
# ainda não existem, volta aos valores de graficos-30fps/. Só mexe em gráficos: volume, controles e
# mundos ficam como estão. 0 desliga, para quem quiser escolher os gráficos no menu.
PROTEGER_GRAFICOS=1
proteger_graficos() {
  local certo="$GAMEDIR/graficos-30fps" jogo="$GAMEDIR/game" preset
  [ "$PROTEGER_GRAFICOS" = 1 ] && [ -s "$certo/horizon-graphics.txt" ] && [ -s "$certo/options.txt" ] || return 0
  preset=$(sed -n 's/^preset:\([a-z_]*\).*/\1/p' "$jogo/horizon-graphics.txt" 2>/dev/null | head -n1)
  [ "$preset" = custom ] && [ -s "$jogo/options.txt" ] && return 0
  echo "gráficos: preset '${preset:-nenhum}', voltando aos dos 30 fps"
  mkdir -p "$jogo"
  # Troca só as chaves de graficos-30fps/options.txt; as outras linhas do jogador ficam.
  touch "$jogo/options.txt"
  awk -F: 'NR==FNR{novo[$1]=$0; ordem[++n]=$1; next}
           ($1 in novo){print novo[$1]; feito[$1]=1; next} {print}
           END{for(i=1;i<=n;i++) if(!(ordem[i] in feito)) print novo[ordem[i]]}' \
    "$certo/options.txt" "$jogo/options.txt" > "$jogo/options.novo" &&
    [ -s "$jogo/options.novo" ] && mv -f "$jogo/options.novo" "$jogo/options.txt" &&
    cp "$certo/horizon-graphics.txt" "$jogo/horizon-graphics.txt"
}
proteger_graficos

# Servidor: a primeira linha de servidor.txt (ex.: 192.168.0.10:25565). Vazio abre o menu.
ARGS=(--resources "$GAMEDIR/resources" --game-dir "$GAMEDIR/game" --fullscreen)
SERVER="$(grep -v '^#' "$GAMEDIR/servidor.txt" 2>/dev/null | head -n1 | tr -d '[:space:]')"
[ -n "$SERVER" ] && ARGS+=(--server "$SERVER")
echo "args: ${ARGS[*]}"

# Cada tentativa usa uma opção do driver para os envios de textura; se o jogo travar, ele é
# encerrado (o diagnóstico fica no cartão) e a próxima opção é tentada. Se o jogo abrir,
# jogue e feche com SELECT+START: as próximas opções não rodam.
#   flush16: esvazia a fila de comandos da GPU a cada 16 envios de textura
#   finish:  espera a GPU terminar antes de cada envio (lento, só para diagnóstico)
#   nenhuma: como antes
# zeros: espera a GPU só antes das cópias do buffer de zeros do wgpu (a limpeza de uma textura
# nova), o que evita o travamento da Mali (teste 14, cenário blocos-finish-zero) sem esperar a
# cada envio de textura. finish (esperar antes de todo envio) fica de reserva se zeros travar.
# thread: como zeros, mas os quadros são enviados e mostrados por outra thread, e a CPU prepara
# o próximo enquanto a GPU desenha (teste 20: +10% FPS no benchmark, sem travar). Se travar, a
# próxima tentativa (zeros) volta a fazer tudo numa thread só.
for MODO in thread zeros finish; do
  unset WGPU_GLES_UPLOAD_FLUSH WGPU_GLES_UPLOAD_FINISH
  export HORIZON_SUBMIT_THREAD=0
  case "$MODO" in
    thread) export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 ;;
    zeros) export WGPU_GLES_UPLOAD_FINISH=nomap ;;
    finish) export WGPU_GLES_UPLOAD_FINISH=1 ;;
  esac
  # Medição: quadros acima de 60 ms vão para o log com o tempo de cada etapa, e a partida
  # (os 10 primeiros minutos) é gravada em perf/ para análise no PC.
  export HORIZON_SPIKES=60
  export HORIZON_PROFILE="$GAMEDIR/perf"
  mkdir -p "$HORIZON_PROFILE"
  export WGPU_GLES_TRACE_FILE="$GAMEDIR/gl-rastro-$MODO.txt"
  msg "Horizon: carregando (tentativa: $MODO)... o primeiro início é lento"
  echo "=== tentativa $MODO ==="
  DMESG_START=$($ESUDO dmesg 2>/dev/null | wc -l)
  ./horizon-official "${ARGS[@]}" &
  GAME_PID=$!

  # SELECT+START fecha o jogo (gptokeyb do PortMaster, sem mapear mais nada: o controle no jogo
  # é lido pelo próprio Horizon). Sair assim, e não desligando, salva os logs no cartão.
  if [ -n "$GPTOKEYB" ]; then
    $GPTOKEYB "horizon-official" -c "$GAMEDIR/horizon.gptk" &
  fi

  # A cada 2 s: RAM do jogo (VmRSS, VmSwap), a livre no sistema, o zram usado, o estado do
  # processo (R rodando, S esperando, D preso no disco), faltas de página graves (código relido
  # do cartão: muitas = memória acabando) e CPU usada. As mensagens novas do kernel vão para
  # dmesg.log, e tudo é gravado no cartão na hora (sync): desligar no botão não perde o log.
  (
    echo "segundos rss_kb swap_kb disponivel_mb zram_usado_mb estado faltas_graves cpu_s gpu_carga cpu_mhz gpu_mhz cpu_max_mhz temp_c" > "$GAMEDIR/ram-$MODO.log"
    : > "$GAMEDIR/dmesg.log"
    START=$(date +%s)
    HZ=$(getconf CLK_TCK 2>/dev/null || echo 100)
    LAST_CPU=-1; PARADO=0; DESPEJADO=0
    declare -A BAIXADA
    while kill -0 "$GAME_PID" 2>/dev/null; do
      # Prioridade: ao entrar no mundo a CPU fica cheia (gerar/carregar chunks) e o FPS cai à
      # metade. As threads de fundo passam a ter prioridade menor (nice 10) que a de desenho e a
      # do servidor: o mundo carrega um pouco mais devagar, mas os quadros não esperam por elas.
      for TASK in /proc/$GAME_PID/task/*; do
        TID=${TASK##*/}
        [ -n "${BAIXADA[$TID]}" ] && continue
        case "$(cat "$TASK/comm" 2>/dev/null)" in
          horizon-worker*|Chunk\ decoder*|horizon-region*|World\ data*|Server\ data*|occlusion*)
            renice -n 10 -p "$TID" >/dev/null 2>&1; BAIXADA[$TID]=1 ;;
        esac
      done
      RSS=$(awk '/VmRSS/{print $2}' /proc/$GAME_PID/status 2>/dev/null)
      SWP=$(awk '/VmSwap/{print $2}' /proc/$GAME_PID/status 2>/dev/null)
      AVAIL=$(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo)
      ZRAM=$(awk 'NR>1{u+=$4} END{print int(u/1024)}' /proc/swaps)
      # /proc/PID/stat: o nome entre parênteses pode ter espaços; os campos vêm depois dele.
      STAT=$(sed 's/.*) //' /proc/$GAME_PID/stat 2>/dev/null)
      read -r STATE _ _ _ _ _ _ _ _ MAJFLT _ UTIME STIME _ <<< "$STAT"
      CPU=$(( (${UTIME:-0} + ${STIME:-0}) / HZ ))
      # Carga da GPU (devfreq: "ocupado@frequência", ex. 35@600000000Hz).
      GPU=$(cat /sys/class/devfreq/*gpu*/load 2>/dev/null | head -n1 | cut -d@ -f1)
      # Frequências atuais (para conferir se o overclock está valendo).
      CPUMHZ=$(( $(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq 2>/dev/null || echo 0) / 1000 ))
      GPUMHZ=$(( $(cat /sys/class/devfreq/*gpu*/cur_freq 2>/dev/null | head -n1 || echo 0) / 1000000 ))
      # Teto atual da CPU (o limite térmico o abaixa) e a temperatura mais alta dos sensores.
      CPUMAX=$(( $(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq 2>/dev/null || echo 0) / 1000 ))
      TEMP=$(cat /sys/class/thermal/thermal_zone*/temp 2>/dev/null | sort -n | tail -n1)
      echo "$(( $(date +%s) - START )) ${RSS:-0} ${SWP:-0} $AVAIL $ZRAM ${STATE:-?} ${MAJFLT:-0} $CPU ${GPU:-?} $CPUMHZ $GPUMHZ $CPUMAX $(( ${TEMP:-0} / 1000 ))" >> "$GAMEDIR/ram-$MODO.log"
      $ESUDO dmesg 2>/dev/null | tail -n +"$((DMESG_START + 1))" > "$GAMEDIR/dmesg.log"
      # Travado: ~20 s sem gastar CPU. Uma vez, anota onde cada thread espera (kernel e gdb) e
      # o mapa de memória, para achar a linha do código no notebook.
      if [ "$CPU" = "$LAST_CPU" ]; then PARADO=$((PARADO + 1)); else PARADO=0; fi
      LAST_CPU=$CPU
      if [ "$PARADO" -ge 10 ] && [ "$DESPEJADO" = 0 ]; then
        DESPEJADO=1
        T="$GAMEDIR/travado-$MODO.txt"
        echo "=== travado aos $(( $(date +%s) - START )) s ===" > "$T"
        for TASK in /proc/$GAME_PID/task/*; do
          echo "--- thread ${TASK##*/} $(cat "$TASK/comm" 2>/dev/null) estado=$(awk '{print $3}' "$TASK/stat" 2>/dev/null) wchan=$(cat "$TASK/wchan" 2>/dev/null)" >> "$T"
          $ESUDO cat "$TASK/stack" >> "$T" 2>/dev/null
        done
        echo "=== mapa ===" >> "$T"
        $ESUDO grep -E "r-xp|horizon-official" /proc/$GAME_PID/maps >> "$T" 2>/dev/null
        sync
        if command -v gdb >/dev/null; then
          echo "=== gdb ===" >> "$T"
          timeout 120 $ESUDO gdb -p "$GAME_PID" -batch -nx -ex "set pagination off" \
            -ex "info threads" -ex "thread apply all bt 40" \
            -ex "thread 1" -ex "info registers pc sp x29 x30" -ex "x/4096gx \$sp" >> "$T" 2>&1
        fi
        sync
        # Travou (20 s sem usar CPU; o jogo em funcionamento sempre usa): encerra para tentar
        # a próxima opção.
        kill -9 "$GAME_PID" 2>/dev/null
      fi
      sync
      sleep 2
    done
  ) &
  RAMLOG_PID=$!

  wait "$GAME_PID"
  RC=$?
  echo "=== $MODO: saiu com código $RC ==="
  kill "$RAMLOG_PID" 2>/dev/null; RAMLOG_PID=""
  pkill -f gptokeyb 2>/dev/null
  cp "$HORIZON_HOME/logs/latest.log" "$GAMEDIR/log-jogo-$MODO.txt" 2>/dev/null
  sync
  # Só tenta a próxima opção se esta travou.
  [ -f "$GAMEDIR/travado-$MODO.txt" ] || break
  sleep 2
done
# Fim por falta de memória aparece no kernel.
$ESUDO dmesg 2>/dev/null | tail -n +"$((DMESG_START + 1))" > "$GAMEDIR/dmesg.log"
grep -iE "out of memory|oom|killed process" "$GAMEDIR/dmesg.log" | tail -5
sync

printf '\033c' > /dev/tty0 2>/dev/null
command -v pm_finish >/dev/null && pm_finish
exit $RC
