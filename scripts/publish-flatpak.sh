#!/usr/bin/env bash
# Seiðr's own Flatpak repository, as a folder ready to be the gh-pages branch. After scripts/release.sh has made the tag:
#   scripts/publish-flatpak.sh            build this version and add it to the folder (build/pages). Nothing leaves this computer
#   scripts/publish-flatpak.sh --push     send that folder to GitHub, once you've said yes
#   scripts/publish-flatpak.sh --try URL  the same as the first, for any commit and a web server of your own (docs/TESTING.md)
#
# What's already published comes from GitHub first, so any computer with the key can do it. A beta goes to the branch
# `beta`, with a link of its own (docs/DECISIONS.md #1).
# The key is in ~/.config/seidr-flatpak (or SEIDR_FLATPAK_KEYS): `fingerprint`, and gnupg/, which only gpg and flatpak open.
set -euo pipefail
cd "$(dirname "$0")/.."
die() { echo "publish: $*" >&2; exit 1; }
say() { echo "publish: $*" >&2; }

keys=${SEIDR_FLATPAK_KEYS:-$HOME/.config/seidr-flatpak}
pages=${SEIDR_FLATPAK_PAGES:-build/pages}
# Versions kept of each branch before the newest, to go back to.
older=2
id=$(<data/app-id)
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[[ -n $version ]] || die "Cargo.toml has no version"
url=https://$(<build-aux/flatpak-host)
link() { sed -n "s/^pub const $1: &str = \"\(.*\)\";/\1/p" crates/core/src/links.rs; }
website=$(link WEBSITE) source=$(link REPO)
[[ -n $website && -n $source ]] || die "crates/core/src/links.rs doesn't say where Seiðr is"

push() {
    [[ -f $pages/version && -d $pages/repo ]] || die "nothing to push: run it without --push first"
    [[ $(<"$pages/url") == "$url" ]] || die "$pages was made for $(<"$pages/url"), not $url"
    local remote commit answer
    remote=$(git remote get-url origin) || die "no remote called origin"
    say "$(<"$pages/version"), $(du -sh "$pages" | cut -f1), to the gh-pages branch of $remote. Everybody with Seiðr gets it."
    read -rp "Publish it? Type yes: " answer
    [[ $answer == yes ]] || die "not published"
    # One commit with no history, or every old version would stay in the branch for good.
    commit=$(
        export GIT_INDEX_FILE; GIT_INDEX_FILE=$(mktemp -u)
        trap 'rm -f "$GIT_INDEX_FILE"' EXIT
        git --work-tree="$pages" add --all --force .
        git commit-tree "$(git write-tree)" -m "Seiðr $(<"$pages/version")"
    )
    # Only over what this folder was made from: somebody else's release since then is never lost.
    git push --force-with-lease="gh-pages:$(<"$pages/../pages-from")" origin "$commit:refs/heads/gh-pages"
    git update-ref refs/remotes/origin/gh-pages "$commit" 2>/dev/null || true
    echo "$commit" > "$pages/../pages-from"
    say "published. GitHub takes a few minutes, and up to ten more for what it had cached."
}

try=
case ${1-} in
    --push) push; exit ;;
    --try) try=1 url=${2:?--try needs the address it will be served from}; url=${url%/} ;;
    '') ;;
    *) die "usage: publish-flatpak.sh [--push | --try URL]" ;;
esac

if [[ -z $try ]]; then
    [[ -z $(git status --porcelain) ]] || die "uncommitted changes; commit or stash them first"
    [[ $(git rev-parse -q --verify "v$version^{commit}") == "$(git rev-parse HEAD)" ]] \
        || die "this isn't v$version as tagged: run scripts/release.sh first, or check the tag out"
fi
[[ -r $keys/fingerprint ]] || die "no key in $keys"
[[ -x $keys/gnupg ]] || die "gpg can't open $keys/gnupg: chmod 700 it"
key=$(<"$keys/fingerprint")
export GNUPGHOME=$keys/gnupg
gpg --batch --quiet --list-secret-keys "$key" >/dev/null || die "the key $key isn't in $keys/gnupg"
sign=(--gpg-sign="$key" --gpg-homedir="$GNUPGHOME")
case $version in *-beta.*) branch=beta ;; *) branch=stable ;; esac

# What's published now, to add to.
from=
if [[ -z $try ]]; then
    git remote get-url origin >/dev/null 2>&1 || die "no remote called origin, so what's already published can't be fetched"
    published=$(git ls-remote origin refs/heads/gh-pages) || die "GitHub can't be reached, so what's already published isn't known"
    from=${published%%[[:space:]]*}
    [[ ! -e $pages || -f $pages/version ]] || die "$pages has something else in it: move it away first"
    rm -rf "$pages"; mkdir -p "$pages"
    if [[ -n $from ]]; then
        git fetch --quiet --depth=1 origin "$from"
        git archive "$from" | tar -x -C "$pages"
    fi
fi
mkdir -p "$pages/repo"
repo=$pages/repo
# git keeps no empty folders, and ostree wants its own.
[[ -f $repo/config ]] || ostree --repo="$repo" init --mode=archive
mkdir -p "$repo"/{extensions,objects,refs/{heads,mirrors,remotes},state,tmp,deltas}

say "building $version for $branch"
rm -rf build/publish-repo
flatpak-builder --force-clean --disable-rofiles-fuse --default-branch="$branch" --subject="Seiðr $version" \
    --repo=build/publish-repo build/release "build-aux/$id.yml" >&2
# The stores' pictures are fetched from the website while it builds, and left out without a word if they aren't there yet.
if ! (set +o pipefail; find build/release/files/share/{app-info,swcatalog} -name '*.xml.gz' -exec zcat {} + 2>/dev/null | grep '<screenshot' >/dev/null); then
    [[ -n $try ]] || die "the stores would show no pictures: ${website}clips/linux-*.webp must be on the website first"
    say "no pictures for the stores: they aren't on the website yet"
fi
# The app and its translations, if it has any of its own; not the debug symbols, which nobody needs to play music.
mapfile -t refs < <(ostree --repo=build/publish-repo refs | grep -E "^(app/$id|runtime/$id\.Locale)/")
[[ ${#refs[@]} -gt 0 ]] || die "the build made no app"
for ref in "${refs[@]}"; do
    flatpak build-commit-from --no-update-summary --src-repo=build/publish-repo --subject="Seiðr $version" "${sign[@]}" \
        "$repo" "$ref" >&2
done
# Deltas from the version before: a couple of MB here, and an update that's a tenth of the download.
flatpak build-update-repo --title="Seiðr" --comment="Seiðr for Linux" --homepage="$website" --icon="$url/icon.svg" \
    --description="Seiðr plays the music on your own Navidrome server." --default-branch=stable \
    --generate-static-deltas --prune --prune-depth="$older" "${sign[@]}" "$repo" >&2

cp data/icons/release.svg "$pages/icon.svg"
[[ -n $try ]] || cp build-aux/flatpak-host "$pages/CNAME"
touch "$pages/.nojekyll"
echo "$version" > "$pages/version"
echo "$url" > "$pages/url"
echo "$from" > "$pages/../pages-from"
name=seidr title="Seiðr"
[[ $branch == stable ]] || name=seidr-beta title="Seiðr (beta)"
cat > "$pages/$name.flatpakref" <<REF
[Flatpak Ref]
Name=$id
Branch=$branch
Title=$title
Comment=Play the music on your Navidrome server
Homepage=$website
Icon=$url/icon.svg
Url=$url/repo/
SuggestRemoteName=seidr
IsRuntime=false
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
GPGKey=$(gpg --batch --export "$key" | base64 --wrap=0)
REF
# The same in one file, which the website offers under its Install button (that gives the flatpakref): Bazaar can't open a flatpakref
# of a repository it doesn't know (bazaar-org/bazaar#1251), while Linux Mint's and COSMIC's open only the flatpakref.
# It brings the repository and its key along, so updates come as they do from the flatpakref.
gpg --batch --export "$key" > "$pages/../key.gpg"
flatpak build-bundle --repo-url="$url/repo/" --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    --gpg-keys="$pages/../key.gpg" "$repo" "$pages/$name.flatpak" "$id" "$branch" >&2
cat > "$pages/index.html" <<HTML
<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Seiðr's Flatpak repository</title>
<meta name="robots" content="noindex">
<meta http-equiv="refresh" content="0; url=$website">
<link rel="icon" href="icon.svg">
<style>body { background: #D42A1E; color: #FFF; font: 17px/1.55 system-ui, sans-serif; text-align: center; margin: 20vh 16px; } a { color: #FFF; }</style>
</head>
<body>
<p>Seiðr for Linux is installed from here. What it is, and how: <a href="$website">${website#https://}</a></p>
</body>
</html>
HTML

# Looked at as somebody installing it would: with the public key alone.
look=$(mktemp -d); trap 'rm -rf "$look"' EXIT
gpg --batch --export "$key" > "$look/key.gpg"
ostree --repo="$look/repo" init --mode=bare-user-only
ostree --repo="$look/repo" remote add --gpg-import="$look/key.gpg" --set=gpg-verify-summary=true seidr "file://$(realpath "$repo")" >&2
ostree --repo="$look/repo" pull --commit-metadata-only seidr "${refs[@]}" >/dev/null || die "a signature is missing or wrong"
ostree --repo="$repo" fsck --quiet || die "the repository is damaged"
if grep -rlq "PRIVATE KEY" "$pages"; then die "there's a private key in $pages"; fi
# GitHub refuses a file over 100 MB, and a site over 1 GB.
[[ -z $(find "$pages" -size +95M -print -quit) ]] || die "a file is too big for GitHub"
size=$(du -sm "$pages" | cut -f1)
((size < 700)) || die "$size MB is too near GitHub Pages' 1 GB: keep fewer versions (older, at the top)"
say "$pages is ready: $version on $branch, $size MB. Nothing was published: scripts/publish-flatpak.sh --push does that."
