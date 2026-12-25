#!/usr/bin/env bash
# Builds projectM where tools/sdk.sh looks for it (SEIDR_PROJECTM), once: the same source, hash and options as the Flatpak's
# (build-aux/projectm-module.yml). Run by tools/sdk.sh, inside the SDK; nothing is installed on the host.
set -euo pipefail
[[ -e $SEIDR_PROJECTM/lib/libprojectM-4.so ]] && exit
module="$(dirname "$0")/../build-aux/projectm-module.yml"
of() { sed -n "s/^ *$1: *//p" "$module"; }
mkdir -p "$(dirname "$SEIDR_PROJECTM")"
exec {turn}>"$SEIDR_PROJECTM.lock"; flock "$turn"
[[ -e $SEIDR_PROJECTM/lib/libprojectM-4.so ]] && exit
echo "projectm: building it, once" >&2
work=$(mktemp -d "$SEIDR_PROJECTM.XXXXXX"); trap 'rm -rf "$work"' EXIT
curl --fail --silent --show-error --location --output "$work/source.tar.gz" "$(of url)"
echo "$(of sha256)  $work/source.tar.gz" | sha256sum --check --quiet
mkdir "$work/source"; tar xzf "$work/source.tar.gz" -C "$work/source" --strip-components 1
mapfile -t options < <(sed -n 's/^ *- \(-D.*\)/\1/p' "$module")
cmake -S "$work/source" -B "$work/build" -G Ninja "${options[@]}" -DCMAKE_INSTALL_PREFIX="$SEIDR_PROJECTM" >"$work/log" \
  && DESTDIR="$work/out" ninja -C "$work/build" -j "${CARGO_BUILD_JOBS:-3}" install >>"$work/log" \
  || { tail -30 "$work/log" >&2; exit 1; }
strip --strip-unneeded "$work/out$SEIDR_PROJECTM"/lib/libprojectM-4.so
rm -rf "$SEIDR_PROJECTM"; mv "$work/out$SEIDR_PROJECTM" "$SEIDR_PROJECTM"
