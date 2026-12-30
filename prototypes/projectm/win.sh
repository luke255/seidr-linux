#!/usr/bin/env bash
# win.sh MODE SCRIPT [refresh] [size] [capture-dir]: the window in its own compositor, bus and runtime folder. EXTRA: flatpak options, PMLIB: gl|gles
S=/tmp/claude-1000/s/468696002863/scratchpad/pmwork; P=$(cd "$(dirname "$0")" && pwd)
export XDG_RUNTIME_DIR=$(mktemp -d $S/rt.XXXX) GSETTINGS_BACKEND=memory; unset WAYLAND_DISPLAY DISPLAY DBUS_SESSION_BUS_ADDRESS
export P S MODE=$1 SCRIPT=$2 REFRESH=${3:-60} SIZE=${4:-1920x1080} CAP=$5
timeout -k 5 ${LIMIT:-100} dbus-run-session --config-file=$P/bus.conf -- bash -c '
pipewire >/dev/null 2>&1 & PW=$!
[ -n "$CAP" ] && { XDG_STATE_HOME=$XDG_RUNTIME_DIR wireplumber -p video-only >$S/wp.log 2>&1 & WP=$!; }
mutter --headless --wayland --no-x11 --wayland-display=seidr-pm --virtual-monitor $SIZE@$REFRESH >$S/mutter.log 2>&1 & M=$!
for i in $(seq 50); do [ -S $XDG_RUNTIME_DIR/seidr-pm ] && break; sleep .1; done
if [ -n "$CAP" ]; then mkdir -p $CAP; python3 $P/cap.py $CAP & C=$!; sleep 1; fi
WAYLAND_DISPLAY=seidr-pm SDK_ARGS="--device=dri --socket=wayland --nosocket=x11 --filesystem=$S --env=PM_TEX=$S/pack/textures --env=GTK_A11Y=none --env=GSETTINGS_BACKEND=memory --env=GDK_BACKEND=wayland --env=LD_LIBRARY_PATH=$P/build/prefix-${PMLIB:-gl}/lib $EXTRA" \
  $P/../../tools/sdk.sh $P/target/release/pmproto window "$MODE" "$SCRIPT"
echo "exit $?"
[ -n "$C" ] && kill -INT $C && wait $C; kill $M $WP $PW; wait' 2>&1 | grep -v "^$"
# Never delete through a document portal's mount: it reaches real files.
if grep -q " $XDG_RUNTIME_DIR" /proc/self/mountinfo; then echo "STILL MOUNTED under $XDG_RUNTIME_DIR, left alone"; else rm -rf --one-file-system "$XDG_RUNTIME_DIR"; fi
grep -q /run/user/1000/doc /proc/self/mountinfo && echo "doc mount: there" || echo "doc mount: MISSING"
