# CLAUDE.md

Seiðr for Linux: a native GNOME player for Navidrome, sibling of the Android app in `../seidr` and the tvOS one in
`../seidr-tvos`. Nothing is built yet. Read `docs/PLAN.md` first, then your job's rows (`docs/parity/jobs.tsv`).

- **Both sibling repos are read-only from here.** Server rules, names and protocols come from Android's `CLAUDE.md`.
- Never drop, shrink or postpone a row yourself: mark it `blocked` in `docs/parity/status.tsv` and say why.
- Whoever builds a row never checks it.
- `docs/DECISIONS.md` has the choices to build. **#1 (public or local-only) is open: never add a remote, push or publish.**
- Never test against the real server.
- The design follows "classic streaming apps". Never name one, or borrow its name, logo, colours, icons or code.
