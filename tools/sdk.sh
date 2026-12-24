#!/bin/bash
# Run a command inside the GNOME 51 SDK with Rust; nothing is installed on the host.
#   tools/sdk.sh cargo test        (runs in the folder you call it from, which must be inside the repo)
# Extra `flatpak run` options go in SDK_ARGS. The cargo cache is shared by every worktree.
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
CACHE="$HOME/.cache/seidr-linux"; mkdir -p "$CACHE/cargo"
exec flatpak run --no-documents-portal --share=network --filesystem="$REPO" --filesystem="$CACHE" \
  --env=CARGO_HOME="$CACHE/cargo" --env=CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" \
  ${SDK_ARGS:-} --devel --command=bash org.gnome.Sdk//51 -c \
  '. /usr/lib/sdk/rust-stable/enable.sh && cd "$0" && exec "$@"' "$PWD" "$@"
