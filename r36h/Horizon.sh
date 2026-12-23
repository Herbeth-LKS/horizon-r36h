#!/bin/bash
# Horizon (Minecraft: Java Edition 26.3 in Rust) on the R36H with dArkOSen. Experimental port.
# Minecraft's files are NOT included: ports/horizon/resources takes what the release's converter
# makes from YOUR copy of the game (see the README).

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
mv -f "$GAMEDIR/log.txt" "$GAMEDIR/log-previous.txt" 2>/dev/null
> "$GAMEDIR/log.txt" && exec > >(tee "$GAMEDIR/log.txt") 2>&1

# The first seconds, until the game opens the screen: "HORIZON" in colour in the middle of the
# terminal. The message itself only goes to the log.
msg() {
  local L=30 C=80
  read -r L C < <(stty size -F /dev/tty0 2>/dev/null)
  case "$L$C" in ''|*[!0-9]*|00) L=30; C=80 ;; esac
  printf '\033c\033[?25l\033[%d;%dH\033[1;36mH \033[1;36mO \033[1;34mR \033[1;34mI \033[1;35mZ \033[1;35mO \033[1;31mN\033[0m' \
    $((L * 37 / 100)) $((C / 2 - 6)) > /dev/tty0 2>/dev/null
  echo "$1"
}

$ESUDO chmod 666 /dev/tty0 2>/dev/null
chmod +x "$GAMEDIR/horizon-official"

# Without converted resources Horizon opens its own "missing files" screen: that already tests the
# screen (KMS/GBM), the GPU (OpenGL) and the controls, with nothing of Minecraft's.
if [ -z "$(ls -A "$GAMEDIR/resources" 2>/dev/null)" ]; then
  echo "resources/ is empty: the game will only show its missing files screen"
fi
msg "Horizon: loading... (the first start is slow)"

# What the device has, for the log.
echo "=== $(date) ==="
uname -a
free -m
cat /proc/swaps
echo "--- processos que mais usam RAM (KB) ---"
ps -eo rss,comm --sort=-rss 2>/dev/null | head -n 8
ls -l /dev/dri/ 2>&1
cat /sys/class/drm/card0-*/modes 2>/dev/null | head -3

# CPU, GPU and memory at full speed while the game runs (put back on exit).
GOVS="$(ls /sys/devices/system/cpu/cpufreq/policy*/scaling_governor 2>/dev/null) $(ls -d /sys/class/devfreq/*gpu* /sys/class/devfreq/dmc 2>/dev/null | sed 's|$|/governor|')"
OLD=""
for f in $GOVS; do
  OLD="$OLD $f=$(cat "$f")"
  echo performance | $ESUDO tee "$f" >/dev/null 2>&1
done
# Memory (DDR) locked at 786 MHz while the game runs: the GPU's heaviest step waits for memory (a
# 15% faster GPU gained nothing). 786 MHz is the highest rate in the console's own table
# (dmc-opp-table, at the maker's voltage); the system may leave it at 528. Put back on exit.
# MEMORY_786=0 leaves it alone.
DMC=/sys/class/devfreq/dmc
memory_mhz() { local f; read -r f < "$DMC/cur_freq" 2>/dev/null; echo $(( ${f:-0} / 1000000 )); }
if [ -d "$DMC" ]; then
  OLD="$DMC/min_freq=$(cat "$DMC/min_freq" 2>/dev/null) $DMC/max_freq=$(cat "$DMC/max_freq" 2>/dev/null) $OLD"
  echo "memory: table $(cat "$DMC/available_frequencies" 2>/dev/null), governor $(cat "$DMC/governor" 2>/dev/null), min $(cat "$DMC/min_freq" 2>/dev/null) max $(cat "$DMC/max_freq" 2>/dev/null), now $(memory_mhz) MHz, status $(cat "$DMC/system_status" 2>/dev/null)"
fi
lock_memory() {
  [ -d "$DMC" ] || return 0
  if ! grep -qw 786000000 "$DMC/available_frequencies" 2>/dev/null; then
    echo "memory: 786 MHz is not in the table; left alone"
    return 0
  fi
  echo 786000000 | $ESUDO tee "$DMC/max_freq" >/dev/null 2>&1
  echo 786000000 | $ESUDO tee "$DMC/min_freq" >/dev/null 2>&1
  sleep 1
  echo "memory: locked at 786 MHz; now $(memory_mhz) MHz"
}
release_memory() {
  [ -d "$DMC" ] || return 0
  for p in $OLD; do
    case "$p" in "$DMC"/m*_freq=*) echo "${p#*=}" | $ESUDO tee "${p%%=*}" >/dev/null 2>&1 ;; esac
  done
  sleep 1
  echo "memory: as the system has it; now $(memory_mhz) MHz"
}
[ "${MEMORY_786:-1}" = 1 ] && lock_memory
# More zram: with the game near 700 MB, the kernel would otherwise drop the game's own code (read
# again from the card at each use) instead of compressing idle memory.
# Swap: the game needs ~900 MB (RAM + zram) and the console has 1 GB. dArkOSen turns a zram on at
# boot, but sometimes it is not active and the game dies out of memory while creating a world. With
# no active swap, this turns on the system's own zram (zram_autostart.sh) or one like it.
if ! awk 'NR>1{found=1} END{exit !found}' /proc/swaps; then
  msg "Horizon: turning on swap (zram)..."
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
# Loading screen: drawn by the game itself (wgpu-hal, kms_splash.rs) until the menu is ready,
# following the steps in the log. If a start never gets past it, the next one goes without (the
# "guard" file is left behind).
export WGPU_KMS_SPLASH_LOG="$HORIZON_HOME/logs/latest.log"
export WGPU_KMS_SPLASH_GUARD="$GAMEDIR/loading-in-progress"
# Faster start:
#   PROGRAM_CACHE: the shaders the Mali compiled are kept in a file; the first start makes it and
#   the next ones read it instead of compiling everything again. It can be deleted.
#   QUICK_START: does not build or draw the temporary title screen, hidden behind the loading one.
#   STARTUP_TRACE: the time of each step of the start (startup.json; the previous start's is in
#   startup-previous.json).
export WGPU_GLES_PROGRAM_CACHE="$GAMEDIR/shader-cache.bin"
export HORIZON_QUICK_START=1
export HORIZON_STARTUP_TRACE="$GAMEDIR/startup.json"
export HORIZON_GRAPHICS_API=opengl
export WINIT_KMS=1
# The HUD's single texture (items, blocks, interface) at 4096x4096 (64 MB) at most: it is 112 MB
# otherwise and, together with the previous copy, runs the GPU out of memory as the menu opens.
export HORIZON_ATLAS_MAX=4096
# Everything on one thread, as on Android: Horizon's submit thread ("Render submit", measured only
# with Vulkan) shows the frames from another thread, and the Mali driver (OpenGL ES) freezes when
# the main thread uploads textures after that. The modes below turn it on where it is safe.
export HORIZON_SUBMIT_THREAD=0
# Trace of the last GPU operations (diagnostics; costs CPU): WGPU_GLES_TRACE=1 writes to
# gl-trace-<mode>.txt the operations before one that freezes for 8 s.
export WGPU_GLES_TRACE=0
# FPS and frame time summary in the game's log every 10 s (home/logs/latest.log).
export HORIZON_FRAME_LOG=10
# Each frame over 40 ms in the log, with the reason: the thread running (ran), in line for a core
# (queued) or stopped waiting for memory or the card (major faults).
export HORIZON_FRAME_LOG_SLOW=40
# Animated textures (water, lava, fire) updated every 2 ticks: same speed, half the texture
# uploads (in the benchmark, the animations cost 13-20% of the FPS).
export HORIZON_ANIMATE_EVERY=2
# Animated interface icons (items in the inventory and hotbar) stay on their first frame: they were
# 63 icons copied by the CPU each tick (~700/s). Still: +7% FPS standing, +38% flying. Water, lava
# and fire in the world stay animated.
export HORIZON_HUD_ANIMATE=off
# Mobs far from you think less (aggressive setting): up to 12 blocks, every tick; up to 24, every 4
# ticks; beyond that, every 20 ticks (once a second). Monsters: every tick up to 24 blocks, so they
# are not slow to chase you. A mob that is hurt, burning or falling always thinks.
# Format: near,middle,every_middle,every_far,monster_near. Empty turns it off.
export HORIZON_MOB_ACTIVATION=12,24,4,20,24
# A mob that did not think this tick: reuses what was said about it the tick before instead of
# building it all again. 0 turns it off.
export HORIZON_MOB_STATE_REUSE=1
# The menu's background (also seen on respawn) at 512 px a face, what the screen shows, and kept in
# memory: the original 24 MB were decoded and uploaded again at each respawn and stopped the game
# for over 1 s. Without this line, the original is back.
export HORIZON_PANORAMA_MAX=512
# Looking for new mobs to spawn (and for raids, with none active): 4 = every 4 ticks, lighter, but
# mobs take longer to come back. 1 = every tick, as in the original game.
export HORIZON_SPAWN_EVERY=4
# Sound with a ~93 ms buffer from the start: with the short one it kept failing and reopening
# mid-game until it reached this size, and once froze the game for 230 ms. 1024 is the original.
export HORIZON_AUDIO_BUFFER=4096
# On respawn, the world's video memory (24 MB) is reused instead of asked for again (each death
# stopped the game for 200 to 330 ms). 0 turns it off.
export HORIZON_ARENA_KEEP=1
rm -f "$GAMEDIR"/gl-trace*.txt "$GAMEDIR"/frozen*.txt "$GAMEDIR"/ram*.log "$GAMEDIR"/game-log-*.txt
export RUST_BACKTRACE=1
export SDL_GAMECONTROLLERCONFIG="${sdl_controllerconfig:-$SDL_GAMECONTROLLERCONFIG}"

# Graphics guard: if the graphics were changed by a menu preset (Ultra, say) or do not exist yet,
# goes back to the values in default-graphics/. It only touches graphics: volume, controls and
# worlds stay as they are. 0 turns it off, for whoever wants to pick a preset in the menu.
PROTECT_GRAPHICS=1
protect_graphics() {
  local defaults="$GAMEDIR/default-graphics" game="$GAMEDIR/game" preset
  [ "$PROTECT_GRAPHICS" = 1 ] && [ -s "$defaults/horizon-graphics.txt" ] && [ -s "$defaults/options.txt" ] || return 0
  preset=$(sed -n 's/^preset:\([a-z_]*\).*/\1/p' "$game/horizon-graphics.txt" 2>/dev/null | head -n1)
  [ "$preset" = custom ] && [ -s "$game/options.txt" ] && return 0
  echo "graphics: preset '${preset:-none}', going back to the port's"
  mkdir -p "$game"
  # Replaces only the keys in default-graphics/options.txt; the player's other lines stay.
  touch "$game/options.txt"
  awk -F: 'NR==FNR{new[$1]=$0; order[++n]=$1; next}
           ($1 in new){print new[$1]; done_[$1]=1; next} {print}
           END{for(i=1;i<=n;i++) if(!(order[i] in done_)) print new[order[i]]}' \
    "$defaults/options.txt" "$game/options.txt" > "$game/options.new" &&
    [ -s "$game/options.new" ] && mv -f "$game/options.new" "$game/options.txt" &&
    cp "$defaults/horizon-graphics.txt" "$game/horizon-graphics.txt"
}
protect_graphics

# Crafting made for a controller, like the old console editions: tabs, a row of recipes and A to
# craft. X opens it, and so does a crafting table. This is only the starting choice: the game's
# controller settings (Console Crafting) turn it off for good. 0 starts with the classic screen.
export HORIZON_CONSOLE_CRAFTING=1
# The FPS counter is just the number, small in the corner. 0 shows the frame times too. The game's
# video settings (Overlay) hide it.
export HORIZON_FPS_ONLY=1

# FPS limit: 60 or 30. 30 runs cooler, uses less battery and is steadier in heavy places.
FPS=60
[ -s "$GAMEDIR/game/options.txt" ] && sed -i "s/^maxFps:.*/maxFps:$FPS/" "$GAMEDIR/game/options.txt"
[ -s "$GAMEDIR/game/horizon-graphics.txt" ] && sed -i "s/^targetFps:.*/targetFps:$FPS/" "$GAMEDIR/game/horizon-graphics.txt"

# Server: the first line of server.txt (e.g. 192.168.0.10:25565). Empty opens the menu.
ARGS=(--resources "$GAMEDIR/resources" --game-dir "$GAMEDIR/game" --fullscreen)
SERVER="$(grep -v '^#' "$GAMEDIR/server.txt" 2>/dev/null | head -n1 | tr -d '[:space:]')"
[ -n "$SERVER" ] && ARGS+=(--server "$SERVER")
echo "args: ${ARGS[*]}"

# Each attempt uses one way of driving the GPU; if the game freezes it is closed (the diagnosis
# stays on the card) and the next one is tried. If the game opens, play and close it with
# SELECT+START: the other ways do not run.
#   finish: waits for the GPU before every texture upload (slow, last resort)
# zeros: waits for the GPU only before the copies from wgpu's buffer of zeros (the clearing of a new
# texture), which avoids the Mali's freeze without waiting at every texture upload.
# thread: like zeros, but the frames are sent and shown by another thread, and the CPU prepares the
# next one while the GPU draws (+10% FPS in the benchmark).
# direct (60 fps): the submit thread is used with VSync too, the game does not wait for the GPU to
# finish each frame (WGPU_KMS_PRESENT=fence), draws straight into the screen's image and does not
# repeat to the driver what is already set.
# fence: only the part about not waiting for the GPU, copying the frame to the screen's image at
# the end.
# A way that froze is written down in frozen-modes.txt and not tried again; delete the file to try
# it again.
FROZEN="$GAMEDIR/frozen-modes.txt"
# New pieces of the world, which arrive as you walk, go into a buffer the GPU is still reading.
# Without this the Mali duplicates the whole buffer for each piece and the game stalls ~150 ms.
#   compute: the GPU itself copies the piece, without duplicating or waiting
#   finish:  waits for the GPU before copying, only in frames with a new piece
# upload-mode.txt picks one; without it, finish.
UPLOAD_MODE=$(head -n1 "$GAMEDIR/upload-mode.txt" 2>/dev/null | tr -d '[:space:]')
case "$UPLOAD_MODE" in compute|finish) ;; *) UPLOAD_MODE=finish ;; esac
echo "world upload mode: $UPLOAD_MODE"
# Cheaper terrain for the Mali, which is what holds back 60 fps in forests: light and fog per vertex
# instead of per pixel (LITE), and first what has no holes, then leaves and plants (SPLIT), so the
# GPU drops what is hidden. 0 goes back to the full drawing.
export HORIZON_TERRAIN_LITE=1
export HORIZON_TERRAIN_SPLIT=1
# Less CPU work per draw of the world: each section's position comes from a list (UBO), without
# binding a buffer again for each draw, and ranges of one section up to 48 faces apart become one
# draw (BRIDGE). 0 turns each one off.
export HORIZON_TERRAIN_UBO=1
export HORIZON_TERRAIN_BRIDGE=48
# Upload buffers of 1 MiB instead of 4: making a 4 MiB one mid-game stalls for 30 to 50 ms.
export HORIZON_SECTION_STAGING_MIB=1
# Half precision for what leaves the terrain's vertices (light, colour and texture coordinate): the
# Mali writes it to memory for each vertex and reads it back for each pixel; in 16 bits instead of
# 32, the traffic is halved. The bottleneck in heavy places is geometry. Deleting the line goes
# back to full precision.
export WGPU_GLES_MEDIUMP_VARYINGS=vs_lite,vs_lite_opaque,vs_lite_cutout,vs_lite_opaque_indexed,vs_lite_cutout_indexed,fs_lite_opaque,fs_lite,fs_lite_translucent
# Equal full-block faces side by side become one face (up to 8x8 blocks): the GPU processes fewer
# vertices, which is what weighs most on the Mali-G31 (memory, not pixels).
export HORIZON_TERRAIN_MERGE=1
# The interface (HUD) writes its vertices to 3 buffers in turn. Rewriting one buffer while the GPU
# still used it made the Mali driver copy all of its 2.5 MiB every frame (most of the driver's
# copies, up to more than one core).
export HORIZON_HUD_RING=3
# The same for the vertices of mobs and items in the world (704 KiB copied every frame).
export HORIZON_ENTITY_RING=3
# Above 4 chunks the terrain outgrows its first 24 MB. Instead of swapping the buffer for a larger
# one and copying everything (0.4 to 0.8 s stopped each time), opens another of 8 MB beside it.
export HORIZON_ARENA_PAGE_MIB=8
# Cores (CORES=1; 0 turns it off): the drawing thread (the main one) stays on core 3 and the one
# that hands the frames to the GPU (Render submit) on core 2, both at a higher priority (nice -10);
# the Mali driver's thread that sends work to the GPU (mali-cmar-backe) also gets priority (nice
# -5). The rest (server, world, sound, the driver's helpers) uses any core, below them.
# Background threads keep a lower priority (nice 10).
CORES=${CORES:-1}
adjust_thread() { # TID NAME
  case "$2" in
    horizon-worker*|Chunk\ decoder*|horizon-region*|World\ data*|Server\ data*|occlusion*)
      renice -n 10 -p "$1" >/dev/null 2>&1 ;;
  esac
  [ "$CORES" = 1 ] || return 0
  case "$2" in
    "Render submit")
      $ESUDO taskset -p 4 "$1" >/dev/null 2>&1; $ESUDO renice -n -10 -p "$1" >/dev/null 2>&1 ;;
    mali-cmar-backe*)
      $ESUDO taskset -p f "$1" >/dev/null 2>&1; $ESUDO renice -n -5 -p "$1" >/dev/null 2>&1 ;;
    *)
      if [ "$1" = "$GAME_PID" ]; then
        $ESUDO taskset -p 8 "$1" >/dev/null 2>&1; $ESUDO renice -n -10 -p "$1" >/dev/null 2>&1
      else
        # New threads inherit the core of the one that made them: free on all of them.
        $ESUDO taskset -p f "$1" >/dev/null 2>&1
      fi ;;
  esac
}
for MODE in direct fence thread zeros finish; do
  [ "$MODE" != finish ] && grep -qx "$MODE" "$FROZEN" 2>/dev/null && continue
  unset WGPU_GLES_UPLOAD_FLUSH WGPU_GLES_UPLOAD_FINISH
  unset WGPU_GLES_BUSY_COPY WGPU_KMS_PRESENT WGPU_KMS_PRESENT_STUCK WGPU_GLES_SKIP_REPEATS HORIZON_SUBMIT_FIFO HORIZON_DISPLAY_PACED HORIZON_DISPLAY_CLOCK
  export HORIZON_SUBMIT_THREAD=0
  case "$MODE" in
    # DISPLAY_PACED: finished frames are kept in reserve and made again after each delay, so a slow
    # frame does not show as a stutter.
    direct)
      export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 HORIZON_SUBMIT_FIFO=1
      # The world moves by the screen's clock, and the queue is short (1 frame ahead, 2 for a while after
      # a delay). HORIZON_FRAMES_AHEAD=1, 2 or 3 fixes the queue.
      export HORIZON_DISPLAY_CLOCK=1
      export WGPU_KMS_PRESENT=fence-direct:4 HORIZON_DISPLAY_PACED=1 WGPU_KMS_PRESENT_STUCK=exit WGPU_GLES_BUSY_COPY=$UPLOAD_MODE WGPU_GLES_SKIP_REPEATS=2 ;;
    fence)
      export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 HORIZON_SUBMIT_FIFO=1
      export WGPU_KMS_PRESENT=fence:3 WGPU_KMS_PRESENT_STUCK=exit WGPU_GLES_BUSY_COPY=$UPLOAD_MODE ;;
    thread) export WGPU_GLES_UPLOAD_FINISH=nomap HORIZON_SUBMIT_THREAD=1 ;;
    zeros) export WGPU_GLES_UPLOAD_FINISH=nomap ;;
    finish) export WGPU_GLES_UPLOAD_FINISH=1 ;;
  esac
  # Game mode: no profile recording and no GPU timing.
  unset HORIZON_SPIKES HORIZON_PROFILE WGPU_GLES_STATS
  export WGPU_GLES_TRACE_FILE="$GAMEDIR/gl-trace-$MODE.txt"
  msg "Horizon: loading (mode: $MODE)... the first start is slow"
  echo "=== mode $MODE ==="
  DMESG_START=$($ESUDO dmesg 2>/dev/null | wc -l)
  # The last start never got past the loading screen: the kept shaders may be why.
  [ -f "$WGPU_KMS_SPLASH_GUARD" ] && rm -f "$WGPU_GLES_PROGRAM_CACHE"
  [ -f "$HORIZON_STARTUP_TRACE" ] && mv -f "$HORIZON_STARTUP_TRACE" "$GAMEDIR/startup-previous.json"
  ./horizon-official "${ARGS[@]}" &
  GAME_PID=$!

  # SELECT+START closes the game (PortMaster's gptokeyb, mapping nothing else: Horizon reads the
  # controls itself). Leaving this way, and not by switching off, saves the logs to the card.
  if [ -n "$GPTOKEYB" ]; then
    $GPTOKEYB "horizon-official" -c "$GAMEDIR/horizon.gptk" &
  fi

  # Light watchdog, every 5 s and only with bash's own commands (no new processes and no forced
  # writes to the card, which caused stutters): lowers the background threads' priority and, if the
  # game goes ~30 s without using the CPU (frozen), closes it to try the next way.
  (
    LAST_CPU=-1; IDLE=0
    declare -A LOWERED
    # Time, clocks (and the ceiling heat imposes) and temperature every 5 s, in heat.txt. Only bash
    # reads, gathered and written every 30 s, so as not to weigh on the game.
    CPUF=/sys/devices/system/cpu/cpu0/cpufreq; HEAT=""
    for GPUF in /sys/class/devfreq/*gpu*/cur_freq; do break; done
    echo "time cpu_mhz cpu_max_mhz gpu_mhz temp_c" > "$GAMEDIR/heat.txt"
    while kill -0 "$GAME_PID" 2>/dev/null; do
      for TASK in /proc/$GAME_PID/task/*; do
        TID=${TASK##*/}
        [ -n "${LOWERED[$TID]}" ] && continue
        read -r COMM < "$TASK/comm" 2>/dev/null || continue
        adjust_thread "$TID" "$COMM"
        LOWERED[$TID]=1
      done
      read -r STAT < /proc/$GAME_PID/stat 2>/dev/null
      STAT=${STAT##*) }
      read -r _ _ _ _ _ _ _ _ _ _ _ UTIME STIME _ <<< "$STAT"
      CPU=$(( ${UTIME:-0} + ${STIME:-0} ))
      if [ "$CPU" = "$LAST_CPU" ]; then IDLE=$((IDLE + 1)); else IDLE=0; fi
      LAST_CPU=$CPU
      ROUNDS=$(( ${ROUNDS:-0} + 1 ))
      F=0; M=0; G=0; TEMP=0
      read -r F < $CPUF/scaling_cur_freq; read -r M < $CPUF/scaling_max_freq; read -r G < "$GPUF"
      for Z in /sys/class/thermal/thermal_zone*/temp; do
        read -r Q < "$Z" && [ "${Q:-0}" -gt "$TEMP" ] && TEMP=$Q
      done
      printf -v LINE '%(%H:%M:%S)T %d %d %d %d\n' -1 $((F / 1000)) $((M / 1000)) $((G / 1000000)) $((TEMP / 1000))
      HEAT="$HEAT$LINE"
      [ $(( ROUNDS % 6 )) = 0 ] && { printf '%s' "$HEAT" >> "$GAMEDIR/heat.txt"; HEAT=""; }
      [ $(( ROUNDS % 12 )) = 0 ] && echo "memory: $(memory_mhz) MHz"
      if [ "$IDLE" -ge 6 ]; then
        echo "=== frozen: ~30 s without using the CPU ===" > "$GAMEDIR/frozen-$MODE.txt"
        kill -9 "$GAME_PID" 2>/dev/null
      fi
      sleep 5
    done
  ) &
  RAMLOG_PID=$!

  wait "$GAME_PID"
  RC=$?
  echo "=== $MODE: exited with code $RC ==="
  kill "$RAMLOG_PID" 2>/dev/null; RAMLOG_PID=""
  pkill -f gptokeyb 2>/dev/null
  cp "$HORIZON_HOME/logs/latest.log" "$GAMEDIR/game-log-$MODE.txt" 2>/dev/null
  sync
  # Code 86: the GPU stopped answering for 10 s and the game closed itself.
  [ "$RC" = 86 ] && echo "=== GPU not answering for 10 s ===" > "$GAMEDIR/frozen-$MODE.txt"
  # Only tries the next way if this one froze.
  [ -f "$GAMEDIR/frozen-$MODE.txt" ] || break
  echo "$MODE" >> "$FROZEN"
  sleep 2
done
# Running out of memory shows in the kernel's log.
$ESUDO dmesg 2>/dev/null | tail -n +"$((DMESG_START + 1))" > "$GAMEDIR/dmesg.log"
grep -iE "out of memory|oom|killed process" "$GAMEDIR/dmesg.log" | tail -5
sync

printf '\033c' > /dev/tty0 2>/dev/null
command -v pm_finish >/dev/null && pm_finish
exit $RC
