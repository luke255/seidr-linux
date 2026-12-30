#!/usr/bin/env bash
# Run a command inside the GNOME 51 SDK with Rust; nothing is installed on the host.
#   tools/sdk.sh cargo test        (runs in the folder you call it from, which must be inside the repo)
# Extra `flatpak run` options go in SDK_ARGS. The cargo cache, and the visualiser's projectM (tools/projectm.sh), are shared
# by every worktree.
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
CACHE="$HOME/.cache/seidr-linux"; mkdir -p "$CACHE/cargo"
# This is Luke's laptop, and it has run out of memory: two of these at once at most, and if it happens again the system
# ends ours rather than his browser.
exec {slot}>"$CACHE/slot1"
if ! flock -n "$slot"; then exec {slot}>"$CACHE/slot2"; flock "$slot"; fi
exec choom -n 900 -- flatpak run --no-documents-portal --share=network --filesystem="$REPO" --filesystem="$CACHE" \
  --env=SEIDR_PROJECTM="$CACHE/projectm/$(sed -n 's/^ *sha256: *\(.\{12\}\).*/\1/p' "$REPO/build-aux/projectm-module.yml")" \
  --env=CARGO_HOME="$CACHE/cargo" --env=CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}" \
  ${SDK_ARGS:-} --devel --command=bash org.gnome.Sdk//51 -c \
  '. /usr/lib/sdk/rust-stable/enable.sh && "$1/tools/projectm.sh" && cd "$0" && shift && exec "$@"' "$PWD" "$REPO" "$@"
