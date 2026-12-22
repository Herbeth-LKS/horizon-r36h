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
[ "${MEMORIA_786:-1}" = 1 ] && travar_memoria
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
# Build 36, início mais rápido:
#   PROGRAM_CACHE: os shaders compilados pela Mali ficam num arquivo; o primeiro início o cria e
#   os seguintes o leem em vez de compilar tudo de novo. Pode ser apagado.
#   QUICK_START: não monta nem desenha a tela de título provisória, que o loading esconde.
#   STARTUP_TRACE: tempo de cada etapa do início (inicio.json; o do início anterior fica em
#   inicio-anterior.json).
export WGPU_GLES_PROGRAM_CACHE="$GAMEDIR/shaders-compilados.bin"
export HORIZON_QUICK_START=1
export HORIZON_STARTUP_TRACE="$GAMEDIR/inicio.json"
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
# Raio-x: fps e tempo da GPU a cada segundo, para alinhar com o raiox (perfilador e sistema).
export HORIZON_FRAME_LOG=1
# Build 32: cada quadro acima de 40 ms no log, com o motivo: a thread rodando (ran), na fila por
# um núcleo (queued) ou parada esperando memória/cartão (major faults).
export HORIZON_FRAME_LOG_SLOW=40
# Todos os comandos medidos (pesa ~15% da thread de envio): aqui interessa pegar cada comando lento.
export WGPU_GLES_STATS=10 WGPU_GLES_STATS_FRAMES=1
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
# Procura de mobs novos (e de raides, sem raide ativa): 4 = a cada 4 ticks, mais leve, mas os mobs
# demoram mais para reaparecer. 1 = a cada tick, como no jogo original.
export HORIZON_SPAWN_EVERY=4
# Som com buffer de ~93 ms desde o início: com o curto, o som falhava e era reaberto no meio do
# jogo até chegar neste tamanho, e numa das vezes o jogo travou 230 ms (teste 30). 1024 é o original.
export HORIZON_AUDIO_BUFFER=4096
# Ao renascer, a memória de vídeo do mundo (24 MB) é reaproveitada em vez de pedida de novo (cada
# morte dava uma travada de 200 a 330 ms, teste 30). 0 desliga.
export HORIZON_ARENA_KEEP=1
rm -f "$GAMEDIR"/gl-rastro*.txt "$GAMEDIR"/travado*.txt "$GAMEDIR"/ram*.log "$GAMEDIR"/log-jogo-*.txt
export RUST_BACKTRACE=1
export SDL_GAMECONTROLLERCONFIG="${sdl_controllerconfig:-$SDL_GAMECONTROLLERCONFIG}"

# Proteção dos gráficos: se os gráficos foram trocados por um preset do menu (Ultra, por exemplo) ou
# ainda não existem, volta aos valores de graficos-padrao/. Só mexe em gráficos: volume, controles e
# mundos ficam como estão. 0 desliga, para quem quiser escolher os gráficos no menu.
PROTEGER_GRAFICOS=1
proteger_graficos() {
  local certo="$GAMEDIR/graficos-padrao" jogo="$GAMEDIR/game" preset
  [ "$PROTEGER_GRAFICOS" = 1 ] && [ -s "$certo/horizon-graphics.txt" ] && [ -s "$certo/options.txt" ] || return 0
  preset=$(sed -n 's/^preset:\([a-z_]*\).*/\1/p' "$jogo/horizon-graphics.txt" 2>/dev/null | head -n1)
  [ "$preset" = custom ] && [ -s "$jogo/options.txt" ] && return 0
  echo "gráficos: preset '${preset:-nenhum}', voltando aos do port"
  mkdir -p "$jogo"
  # Troca só as chaves de graficos-padrao/options.txt; as outras linhas do jogador ficam.
  touch "$jogo/options.txt"
  awk -F: 'NR==FNR{novo[$1]=$0; ordem[++n]=$1; next}
           ($1 in novo){print novo[$1]; feito[$1]=1; next} {print}
           END{for(i=1;i<=n;i++) if(!(ordem[i] in feito)) print novo[ordem[i]]}' \
    "$certo/options.txt" "$jogo/options.txt" > "$jogo/options.novo" &&
    [ -s "$jogo/options.novo" ] && mv -f "$jogo/options.novo" "$jogo/options.txt" &&
    cp "$certo/horizon-graphics.txt" "$jogo/horizon-graphics.txt"
}
proteger_graficos

# Limite de FPS: 60 ou 30. 30 esquenta e gasta menos, e é mais constante em lugares pesados.
FPS=60
[ -s "$GAMEDIR/game/options.txt" ] && sed -i "s/^maxFps:.*/maxFps:$FPS/" "$GAMEDIR/game/options.txt"
[ -s "$GAMEDIR/game/horizon-graphics.txt" ] && sed -i "s/^targetFps:.*/targetFps:$FPS/" "$GAMEDIR/game/horizon-graphics.txt"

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
# direto (60 fps): a thread de envio vale também com VSync, o jogo não espera a GPU terminar cada
# quadro (WGPU_KMS_PRESENT=fence), desenha direto na imagem da tela e não repete ao driver o que
# já está configurado.
# cerca: só a parte de não esperar a GPU, copiando o quadro para a imagem da tela no fim.
# Um modo que travou fica anotado em modos-travados.txt e não é mais tentado; apague o arquivo
# para tentar de novo.
TRAVADOS="$GAMEDIR/modos-travados.txt"
# Pedaços novos do mundo, que chegam ao andar, entram num buffer que a GPU ainda está lendo. Sem
# isto a Mali duplica o buffer inteiro a cada pedaço e o jogo engasga ~150 ms (teste 28).
#   compute: a própria GPU copia o pedaço, sem duplicar nem esperar
#   finish:  espera a GPU antes de copiar, só nos quadros com pedaço novo
# O Horizon-Teste-GPU.sh mede os dois e grava o melhor em copia.txt; sem ele, finish.
COPIA=$(head -n1 "$GAMEDIR/copia.txt" 2>/dev/null | tr -d '[:space:]')
case "$COPIA" in compute|finish) ;; *) COPIA=finish ;; esac
echo "cópia de pedaços do mundo: $COPIA"
# Terreno mais barato para a Mali, que é quem segura os 60 fps na floresta (teste 29): luz e
# neblina por vértice em vez de por pixel (LITE), e primeiro o que não tem furos, depois folhas e
# plantas (SPLIT), para a GPU descartar o que fica escondido. 0 volta ao desenho completo.
export HORIZON_TERRAIN_LITE=1
export HORIZON_TERRAIN_SPLIT=1
# Menos trabalho para a CPU por desenho do mundo: a posição de cada pedaço vem de uma lista (UBO),
# sem religar buffer a cada desenho, e trechos do mesmo pedaço a até 48 faces um do outro viram um
# desenho só (BRIDGE). 0 desliga cada um.
export HORIZON_TERRAIN_UBO=1
export HORIZON_TERRAIN_BRIDGE=48
# Buffers de envio de 1 MiB em vez de 4: criar um de 4 MiB no meio do jogo trava 30 a 50 ms.
export HORIZON_SECTION_STAGING_MIB=1
# Meia precisão nos dados que saem dos vértices do terreno (luz, cor e coordenada de textura):
# a Mali grava esses dados na memória para cada vértice e relê para cada pixel; em 16 bits em vez
# de 32, o tráfego cai pela metade. O gargalo nos trechos pesados é a geometria (teste 34). Apagar
# a linha volta à precisão máxima.
export WGPU_GLES_MEDIUMP_VARYINGS=vs_lite,vs_lite_opaque,vs_lite_cutout,vs_lite_opaque_indexed,vs_lite_cutout_indexed,fs_lite_opaque,fs_lite,fs_lite_translucent
# Build 29: faces de bloco inteiro iguais e lado a lado viram uma face só (até 8x8 blocos):
# a GPU processa menos vértices, o que mais pesa na Mali-G31 (teste 35/37: memória, não pixels).
export HORIZON_TERRAIN_MERGE=1
# Build 30: a interface (HUD) grava seus vértices em 3 buffers que se revezam. Regravar o mesmo
# buffer enquanto a GPU ainda o usava fazia o driver da Mali copiar os 2,5 MiB inteiros a cada
# quadro (teste 40, raio-x: a maior parte das cópias do driver, até mais de um núcleo).
export HORIZON_HUD_RING=3
# Build 31: o mesmo para os vértices dos mobs e itens no mundo (704 KiB copiados a cada quadro).
export HORIZON_ENTITY_RING=3
# Build 33: com mais de 4 chunks o terreno passa dos 24 MB iniciais. Em vez de trocar o buffer por
# um maior e copiar tudo (0,4 a 0,8 s parado cada vez, teste 43), abre outro de 8 MB ao lado.
export HORIZON_ARENA_PAGE_MIB=8
# Raio-x: cada imagem nova gravada no atlas da interface (o driver copiava os 64 MiB dele).
export HORIZON_LOG_ATLAS_PATCHES=1
# Raio-x: o log nomeia os recursos da GPU a partir de 256 KB (achar o bloco de 708 KB copiado).
export WGPU_GLES_MEMORY_LOG_KB=256
# Cronômetro da GPU (só no Diagnostico): uma cerca no fim de cada etapa do quadro e uma thread
# que anota quando cada uma termina na GPU. A cada 10 s o log ganha uma linha "GL GPU time" com o
# tempo de cada etapa e quanto a GPU ficou parada esperando a CPU.
export WGPU_GLES_GPU_TIME=1
# Núcleos (NUCLEOS=1; 0 desliga): a thread de desenho (a principal) fica no núcleo 3 e a que
# entrega os quadros à GPU (Render submit) no 2, as duas com prioridade maior (nice -10); a do
# driver da Mali que manda o trabalho à GPU (mali-cmar-backe) também ganha prioridade (nice -5).
# O resto (servidor, mundo, som, threads auxiliares do driver) usa qualquer núcleo, abaixo delas.
# As threads de fundo continuam com prioridade menor (nice 10).
NUCLEOS=${NUCLEOS:-1}
ajustar_thread() { # TID NOME
  case "$2" in
    horizon-worker*|Chunk\ decoder*|horizon-region*|World\ data*|Server\ data*|occlusion*)
      renice -n 10 -p "$1" >/dev/null 2>&1 ;;
  esac
  [ "$NUCLEOS" = 1 ] || return 0
  case "$2" in
    "Render submit")
      $ESUDO taskset -p 4 "$1" >/dev/null 2>&1; $ESUDO renice -n -10 -p "$1" >/dev/null 2>&1 ;;
    mali-cmar-backe*)
      $ESUDO taskset -p f "$1" >/dev/null 2>&1; $ESUDO renice -n -5 -p "$1" >/dev/null 2>&1 ;;
    *)
      if [ "$1" = "$GAME_PID" ]; then
        $ESUDO taskset -p 8 "$1" >/dev/null 2>&1; $ESUDO renice -n -10 -p "$1" >/dev/null 2>&1
      else
        # Threads novas herdam o núcleo de quem as criou: soltas em todos.
        $ESUDO taskset -p f "$1" >/dev/null 2>&1
      fi ;;
  esac
}
for MODO in direto cerca thread zeros finish; do
  [ "$MODO" != finish ] && grep -qx "$MODO" "$TRAVADOS" 2>/dev/null && continue
  unset WGPU_GLES_UPLOAD_FLUSH WGPU_GLES_UPLOAD_FINISH
  unset WGPU_GLES_BUSY_COPY WGPU_KMS_PRESENT WGPU_KMS_PRESENT_STUCK WGPU_GLES_SKIP_REPEATS HORIZON_SUBMIT_FIFO HORIZON_DISPLAY_PACED HORIZON_DISPLAY_CLOCK
  export HORIZON_SUBMIT_THREAD=0
  case "$MODO" in
    # 5 imagens e DISPLAY_PACED: até 2 quadros prontos de reserva, refeitos depois de cada atraso,
    # para um quadro demorado não aparecer como travadinha.
    direto)
      export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 HORIZON_SUBMIT_FIFO=1
      # Build 35: o mundo anda pelo relógio da tela, e a fila é curta (1 quadro adiantado, 2 por um
      # tempo depois de um atraso). HORIZON_FRAMES_AHEAD=1, 2 ou 3 fixa a fila.
      export HORIZON_DISPLAY_CLOCK=1
      export WGPU_KMS_PRESENT=fence-direct:4 HORIZON_DISPLAY_PACED=1 WGPU_KMS_PRESENT_STUCK=exit WGPU_GLES_BUSY_COPY=$COPIA WGPU_GLES_SKIP_REPEATS=2 ;;
    cerca)
      export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 HORIZON_SUBMIT_FIFO=1
      export WGPU_KMS_PRESENT=fence:3 WGPU_KMS_PRESENT_STUCK=exit WGPU_GLES_BUSY_COPY=$COPIA ;;
    thread) export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 ;;
    zeros) export WGPU_GLES_UPLOAD_FINISH=nomap ;;
    finish) export WGPU_GLES_UPLOAD_FINISH=1 ;;
  esac
  # Medição: quadros acima de 60 ms vão para o log com o tempo de cada etapa, e a partida
  # (os 10 primeiros minutos) é gravada em perf/ para análise no PC.
  # Desligado desde o build 32 (PERFIL=1 liga): com ele o jogo travava ~100 ms a cada 10 s
  # (teste 42) e a medição ficava suja. O raio-x já mostra onde cada thread está.
  unset HORIZON_SPIKES HORIZON_PROFILE
  [ "${PERFIL:-0}" = 1 ] && export HORIZON_SPIKES=60 HORIZON_PROFILE="$GAMEDIR/perf"
  # A contagem de memória da gravação segurava o jogo 40 a 60 ms a cada 10 s (teste 29).
  export HORIZON_PROFILE_MEMORY=0
  [ -n "$HORIZON_PROFILE" ] && mkdir -p "$HORIZON_PROFILE"
  export WGPU_GLES_TRACE_FILE="$GAMEDIR/gl-rastro-$MODO.txt"
  msg "Horizon: carregando (tentativa: $MODO)... o primeiro início é lento"
  echo "=== tentativa $MODO ==="
  DMESG_START=$($ESUDO dmesg 2>/dev/null | wc -l)
  # O último início não passou do loading: os shaders guardados podem ser a causa.
  [ -f "$WGPU_KMS_SPLASH_GUARD" ] && rm -f "$WGPU_GLES_PROGRAM_CACHE"
  [ -f "$HORIZON_STARTUP_TRACE" ] && mv -f "$HORIZON_STARTUP_TRACE" "$GAMEDIR/inicio-anterior.json"
  ./horizon-official "${ARGS[@]}" &
  GAME_PID=$!
  # Raio-x: perfilador por amostragem (50 vezes por segundo, onde cada thread do jogo está:
  # jogo, driver da Mali, cópia de memória, espera no disco), sistema a cada segundo (faltas de
  # página, swap, leituras do cartão, CPU, GPU, calor) e memória por mapeamento a cada 30 s.
  # Resultado em ports/horizon/raiox-dados/; RAIOX=0 desliga.
  RAIOX_PID=""
  if [ "${RAIOX:-1}" = 1 ] && [ -x "$GAMEDIR/raiox" ]; then
    rm -rf "$GAMEDIR/raiox-dados"; mkdir -p "$GAMEDIR/raiox-dados"
    echo "$(date '+%s %H:%M:%S %Z')" > "$GAMEDIR/raiox-dados/inicio.txt"
    $ESUDO "$GAMEDIR/raiox" "$GAME_PID" "$GAMEDIR/raiox-dados" 50 2> "$GAMEDIR/raiox-dados/erros.txt" &
    RAIOX_PID=$!
  fi

  # SELECT+START fecha o jogo (gptokeyb do PortMaster, sem mapear mais nada: o controle no jogo
  # é lido pelo próprio Horizon). Sair assim, e não desligando, salva os logs no cartão.
  if [ -n "$GPTOKEYB" ]; then
    $GPTOKEYB "horizon-official" -c "$GAMEDIR/horizon.gptk" &
  fi

  # A cada 5 s: RAM do jogo (VmRSS, VmSwap), a livre no sistema, o zram usado, o estado do
  # processo (R rodando, S esperando, D preso no disco), faltas de página graves (código relido
  # do cartão: muitas = memória acabando) e CPU usada. As mensagens novas do kernel vão para
  # dmesg.log. A gravação forçada no cartão (sync) é a cada 30 s, ou logo se o jogo parar: ela
  # própria causa engasgos. threads-*.log: a CPU gasta por cada thread, a cada 30 s.
  (
    echo "segundos rss_kb swap_kb disponivel_mb zram_usado_mb estado faltas_graves cpu_s gpu_carga cpu_mhz gpu_mhz cpu_max_mhz temp_c ddr_mhz" > "$GAMEDIR/ram-$MODO.log"
    : > "$GAMEDIR/dmesg.log"
    START=$(date +%s)
    HZ=$(getconf CLK_TCK 2>/dev/null || echo 100)
    LAST_CPU=-1; PARADO=0; DESPEJADO=0; VOLTA=0
    : > "$GAMEDIR/threads-$MODO.log"
    declare -A BAIXADA
    while kill -0 "$GAME_PID" 2>/dev/null; do
      # Prioridade: ao entrar no mundo a CPU fica cheia (gerar/carregar chunks) e o FPS cai à
      # metade. As threads de fundo passam a ter prioridade menor (nice 10) que a de desenho e a
      # do servidor: o mundo carrega um pouco mais devagar, mas os quadros não esperam por elas.
      for TASK in /proc/$GAME_PID/task/*; do
        TID=${TASK##*/}
        [ -n "${BAIXADA[$TID]}" ] && continue
        read -r COMM < "$TASK/comm" 2>/dev/null || continue
        ajustar_thread "$TID" "$COMM"
        BAIXADA[$TID]=1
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
      echo "$(( $(date +%s) - START )) ${RSS:-0} ${SWP:-0} $AVAIL $ZRAM ${STATE:-?} ${MAJFLT:-0} $CPU ${GPU:-?} $CPUMHZ $GPUMHZ $CPUMAX $(( ${TEMP:-0} / 1000 )) $(memoria_mhz)" >> "$GAMEDIR/ram-$MODO.log"
      $ESUDO dmesg 2>/dev/null | tail -n +"$((DMESG_START + 1))" > "$GAMEDIR/dmesg.log"
      # Travado: ~20 s sem gastar CPU. Uma vez, anota onde cada thread espera (kernel e gdb) e
      # o mapa de memória, para achar a linha do código no notebook.
      if [ "$CPU" = "$LAST_CPU" ]; then PARADO=$((PARADO + 1)); else PARADO=0; fi
      LAST_CPU=$CPU
      if [ "$PARADO" -ge 4 ] && [ "$DESPEJADO" = 0 ]; then
        DESPEJADO=1
        # O gdb não se prende a um processo que o raiox já acompanha.
        [ -n "$RAIOX_PID" ] && $ESUDO pkill -f "$GAMEDIR/raiox " 2>/dev/null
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
      VOLTA=$((VOLTA + 1))
      if [ $((VOLTA % 6)) = 0 ]; then
        echo "=== $(( $(date +%s) - START )) s (usuario, sistema, em 1/$HZ s)" >> "$GAMEDIR/threads-$MODO.log"
        awk '{ nome=$0; sub(/^[^(]*\(/, "", nome); sub(/\)[^)]*$/, "", nome); sub(/^.*\) /, "");
               if ($12 + $13 > 50) print $12, $13, nome }' /proc/$GAME_PID/task/*/stat \
          2>/dev/null | sort -rn | head -n 25 >> "$GAMEDIR/threads-$MODO.log"
      fi
      if [ "$PARADO" -gt 0 ] || [ $((VOLTA % 6)) = 0 ]; then sync; fi
      sleep 5
    done
  ) &
  RAMLOG_PID=$!

  wait "$GAME_PID"
  RC=$?
  echo "=== $MODO: saiu com código $RC ==="
  kill "$RAMLOG_PID" 2>/dev/null; RAMLOG_PID=""
  pkill -f gptokeyb 2>/dev/null
  cp "$HORIZON_HOME/logs/latest.log" "$GAMEDIR/log-jogo-$MODO.txt" 2>/dev/null
  # O log desta partida também junto do raio-x: o Horizon.sh sobrescreve log-jogo-direto.txt.
  [ -d "$GAMEDIR/raiox-dados" ] && cp "$HORIZON_HOME/logs/latest.log" "$GAMEDIR/raiox-dados/log-jogo.txt" 2>/dev/null
  # O raiox termina sozinho com o jogo; espera ele gravar o fim.
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    { [ -n "$RAIOX_PID" ] && kill -0 "$RAIOX_PID" 2>/dev/null; } || break
    sleep 1
  done
  sync
  # Código 86: a GPU parou de responder por 10 s e o jogo se encerrou sozinho.
  [ "$RC" = 86 ] && echo "=== GPU sem resposta por 10 s ===" > "$GAMEDIR/travado-$MODO.txt"
  # Só tenta a próxima opção se esta travou.
  [ -f "$GAMEDIR/travado-$MODO.txt" ] || break
  echo "$MODO" >> "$TRAVADOS"
  sleep 2
done
# Fim por falta de memória aparece no kernel.
$ESUDO dmesg 2>/dev/null | tail -n +"$((DMESG_START + 1))" > "$GAMEDIR/dmesg.log"
grep -iE "out of memory|oom|killed process" "$GAMEDIR/dmesg.log" | tail -5
sync

printf '\033c' > /dev/tty0 2>/dev/null
command -v pm_finish >/dev/null && pm_finish
exit $RC
