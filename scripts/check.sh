#!/usr/bin/env bash
# Everything quick that must pass before a push; scripts/hooks/pre-push and CI both run it.
set -euo pipefail
cd "$(dirname "$0")/.."
# In the GNOME SDK, so a laptop and CI use the same compiler and validators.
[[ -e /.flatpak-info ]] || exec tools/sdk.sh scripts/check.sh

step() { echo "check: $1" >&2; shift; "$@"; }

manifests() {
    local release=build-aux/eu.bradshaw.Seidr.yml devel=build-aux/eu.bradshaw.Seidr.Devel.yml id
    id=$(<data/app-id)
    grep -qx "id: $id" "$release" || { echo "check: $release isn't for $id (data/app-id)" >&2; return 1; }
    # The same but for the comment on top, the id and the profile.
    diff <(sed '1,2d; s/^id: .*/&.Devel/; s/SEIDR_PROFILE: release/SEIDR_PROFILE: devel/' "$release") <(sed 1,2d "$devel") \
        || { echo "check: the two Flatpak manifests differ in more than their id and profile" >&2; return 1; }
}

appdata() {
    local profile dir
    for profile in release devel; do
        dir=target/data/$profile
        rm -rf "$dir"
        SEIDR_PROFILE=$profile cargo run --quiet --locked --package xtask -- data "$dir"
        desktop-file-validate "$dir"/share/applications/*.desktop
        # Until docs/DECISIONS.md #1 says where Seiðr for Linux lives, it has no homepage to give.
        appstreamcli validate --no-net --override=url-homepage-missing=info "$dir"/share/metainfo/*.xml
    done
}

step "formatting" cargo fmt --all --check
step "lints" cargo clippy --quiet --locked --workspace --all-targets -- -D warnings
# The engine's tests wait for real timers and sockets: one for each core, and a few are late every time.
export RUST_TEST_THREADS=${RUST_TEST_THREADS:-6}
step "tests" cargo test --quiet --locked --workspace
step "core and engine without GTK" scripts/check-deps.sh
step "Flatpak sources match Cargo.lock" build-aux/cargo-sources.py --check
step "Flatpak manifests match" manifests
step "translations" tools/i18n/check.sh
step "desktop file and AppStream" appdata
step "every Android feature has a row" scripts/check-parity.py docs/parity/source
step "what the README shows" scripts/showcase-check.py
# Anything another part adds plugs in here: an executable scripts/checks/*.sh, run in the SDK.
for extra in scripts/checks/*.sh; do
    [[ -e $extra ]] || continue
    [[ -x $extra ]] || { echo "check: $extra isn't executable, so it would never run" >&2; exit 1; }
    step "$extra" "$extra"
done
echo "check: all passed" >&2
