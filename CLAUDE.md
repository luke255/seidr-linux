# CLAUDE.md

Seiðr for Linux: a native GNOME player for Navidrome, sibling of the Android app in `../seidr` and the tvOS one in
`../seidr-tvos`. Every planned feature is built and checked, but for the few `blocked` rows in
`docs/parity/status.tsv`.

- **Both sibling repos are read-only from here.** Server rules, names and protocols come from Android's `CLAUDE.md`.
- Never drop, shrink or postpone a row yourself: mark it `blocked` in `docs/parity/status.tsv` and say why.
- Whoever builds a row never checks it.
- `docs/DECISIONS.md` has the choices to build. **Never push or publish unless Luke says so.**
  Releases: `scripts/release.sh`, then `scripts/publish-flatpak.sh`; the website is `docs/` in the Android repo.
- Never test against the real server.
- The design follows "classic streaming apps". Never name one, or borrow its name, logo, colours, icons or code.

## Structure

- `crates/core`: pure rules, with Android's tests ported beside them. `crates/engine`: does the work, no window.
  `crates/app`: GTK only, built in Rust code (no Blueprint); how screens are made: `docs/UI.md`. core and engine may never depend on GTK (`scripts/check-deps.sh`).
- `crates/visualiser`: draws projectM's picture on a thread and GL context of its own; no GTK. `build-aux/projectm-module.yml`
  builds the library for the Flatpak, `tools/projectm.sh` the same for `tools/sdk.sh`.
- `crates/xtask`: the desktop file, AppStream metainfo and icons from `data/`, and the release gates.
- **One place each:** the version, `Cargo.toml`; the app id, `data/app-id` (`config::APP_ID` in code; `.Devel` unless
  `SEIDR_PROFILE=release`); what's new, `CHANGELOG.md`.
- Text the user sees goes through `tr!` (`po/README.md`), in 25 languages; `data/*.in` is translated by xtask.
- Another part's own checks go in `scripts/checks/*.sh`, which `scripts/check.sh` runs.

## Commands

- `tools/sdk.sh cargo …` for anything in the SDK. `scripts/check.sh` before every commit.
- `scripts/squeeze.sh [ROUNDS] [FILTER…]` runs the engine's tests as a slow computer would (about a minute a round), and before every push
  with `git config core.hooksPath scripts/hooks`. **A test that fails now and then is a fault to find, never one to run again**: `docs/TESTING.md`.
- Changed a dependency? `build-aux/cargo-sources.py`, or the offline Flatpak build fails, and `build-aux/licences.py`, for the licences page.
- `flatpak-builder --user --install --force-clean build/devel build-aux/eu.bradshaw.Seidr.Devel.yml`. A new Flatpak
  permission goes in both manifests, with its reason.
- Releasing: `scripts/release.sh` makes the tag, `scripts/publish-flatpak.sh` the signed Flatpak repository to go on GitHub Pages
  (`gh-pages`). Its address is in `build-aux/flatpak-host`, and in the Install button on the website, which is in the Android
  repo's `docs/`. Our other addresses: `crates/core/src/links.rs`.
- In the same commit as a change people would notice: a line in `CHANGELOG.md` (What's new), written for them; and, if
  `docs/pictures.tsv` says a picture or clip shows it, that one retaken (`scripts/film.py NAME`), looked at, and its line corrected.
- A feature that shows in the README has a row in `docs/showcase.tsv`.
