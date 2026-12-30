#!/usr/bin/env bash
# pw-run.sh <pulsesink|pipewiresink> <design> <case>: a case through the private PipeWire (start private-pipewire.sh first).
R=$HOME/.cache/seidr-linux/pw-audio/run
SDK_ARGS="--env=PULSE_SERVER=unix:$R/pulse/native --env=PIPEWIRE_REMOTE=$R/pipewire-0 --env=PIPEWIRE_RUNTIME_DIR=$R --env=SINK=$1" exec "$(dirname "$0")/../../tools/sdk.sh" cargo run -q -- "$2" "$3"
