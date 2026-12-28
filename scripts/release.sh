#!/usr/bin/env bash
# Is this version ready to release? Stops with the reason unless:
#   - docs/DECISIONS.md #1 is settled: public or local-only, and published where;
#   - the tree is clean and on main;
#   - CHANGELOG.md's top section is this version (a beta's is its release's), with entries and its date, and the
#     version is above every release so far, betas included (cargo xtask release-check);
#   - docs/showcase.tsv has been reviewed for it;
#   - scripts/check.sh passes, and so does a Flatpak build.
# Then it makes the tag, here only. It never pushes or publishes: scripts/publish-flatpak.sh is next.
set -euo pipefail
cd "$(dirname "$0")/.."
die() { echo "release: $*" >&2; exit 1; }

# Settled means its row's pick is no longer "None: …" and nothing below the table still calls it open.
row=$(grep -E '^\| *1 *\|' docs/DECISIONS.md) || die "docs/DECISIONS.md has no decision #1: can't tell whether this may be published"
if grep -qi 'none: needs an answer' <<<"$row" || grep -qiE '#1 (\([^)]*\) )?is (still )?open' docs/DECISIONS.md CLAUDE.md docs/BRIEF.md; then
    die "docs/DECISIONS.md #1 (public or local-only, and where) is still open: only Luke can answer it"
fi

[[ -z $(git status --porcelain) ]] || die "uncommitted changes; commit or stash them first"
[[ $(git symbolic-ref --short -q HEAD) == main ]] || die "release from main"

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[[ -n $version ]] || die "Cargo.toml has no version"
mapfile -t tags < <(git tag --list 'v*')
notes=$(tools/sdk.sh cargo run --quiet --locked --package xtask -- release-check "${tags[@]}") || die "not ready (above)"
scripts/showcase-check.py "${version%%-*}" || die "the README and its pictures need a look first (docs/showcase.tsv)"
scripts/check.sh || die "scripts/check.sh failed"
flatpak-builder --force-clean --disable-rofiles-fuse build/release build-aux/eu.bradshaw.Seidr.yml || die "the Flatpak doesn't build"

git tag --annotate "v$version" --cleanup=verbatim --message "Seiðr $version" --message "$notes"
echo "release: v$version is tagged on this computer. Nothing was pushed or published. Next: scripts/publish-flatpak.sh"
