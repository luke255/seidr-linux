#!/usr/bin/env bash
# A PipeWire of our own with no hardware in it, so nothing here can reach the real speakers or settings.
#   private-pipewire.sh        runs in the foreground until killed (only by the pid it prints)
# Its folder is never deleted here. Nothing can be started over its D-Bus (no servicedir), and no flatpak runs in it.
set -euo pipefail
D=$HOME/.cache/seidr-linux/pw-audio
mkdir -p "$D"/{run,state,config/pipewire}; chmod 700 "$D" "$D/run"
cat > "$D/bus.conf" <<X
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:dir=$D/run</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
X
# Only the plain files: the host's drop-ins would go looking for AirPlay speakers on the network.
cp /usr/share/pipewire/{pipewire,client,pipewire-pulse}.conf "$D/config/pipewire/"
export PIPEWIRE_CONFIG_DIR=$D/config/pipewire XDG_RUNTIME_DIR=$D/run XDG_CONFIG_HOME=$D/config XDG_STATE_HOME=$D/state XDG_DATA_HOME=$D/data
unset PULSE_SERVER PIPEWIRE_REMOTE PIPEWIRE_RUNTIME_DIR DISPLAY WAYLAND_DISPLAY
exec dbus-run-session --config-file="$D/bus.conf" -- bash -c 'pipewire & P=$!; sleep 1; wireplumber -p policy & W=$!; pipewire-pulse & U=$!
trap "kill $U $W $P 2>/dev/null" TERM INT EXIT; echo "pids: this $$, pipewire $P, wireplumber $W, pulse $U"; wait'
