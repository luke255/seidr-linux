#!/usr/bin/env bash
# Builds the probe into a real Flatpak and installs it for this user. Usage: flatpak.sh [finish-args...]
# Undo: flatpak uninstall --user --delete-data eu.bradshaw.SeidrProbe
set -euo pipefail
cd "$(dirname "$0")"; ID=eu.bradshaw.SeidrProbe
../../tools/sdk.sh cargo build 2>&1 | grep -E '^error|Finished' || true
rm -rf target/fp target/repo
flatpak build-init target/fp $ID org.gnome.Sdk//51 org.gnome.Platform//51 51
install -Dm755 target/debug/seidr-probe target/fp/files/bin/seidr-probe
install -Dm644 /dev/stdin target/fp/files/share/applications/$ID.desktop <<D
[Desktop Entry]
Type=Application
Name=Seidr Probe
Exec=seidr-probe app
Icon=audio-x-generic
NoDisplay=true
D
flatpak build-finish target/fp --command=seidr-probe "$@"
flatpak build-export target/repo target/fp >/dev/null
flatpak build-bundle target/repo target/probe.flatpak $ID
flatpak install --user --reinstall --noninteractive -y target/probe.flatpak >/dev/null
flatpak info --user --show-permissions $ID
