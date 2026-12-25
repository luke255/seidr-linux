# Brief for every agent

Read `CLAUDE.md`, then `docs/PLAN.md`. These hold whatever your job is.

**Off limits**
- `../seidr` and `../seidr-tvos` are read-only, and other agents work there. Read Android's code from the frozen copy,
  `~/.cache/seidr-linux/android`, not the live repo. Never run git, gradle or anything that writes there.
- Never contact Luke's real server, phones, TV, speakers or Home Assistant. Don't read `~/.config/seidr`.
- Never install the Flatpak for Luke (`flatpak-builder --install`): his copy is updated only once its parts are checked. Build without
  `--install`; if a row truly needs it installed, mark it for the final pass.
- No remote, no push, nothing published. No `sudo`, `rpm-ostree` or host packages. Build with `tools/sdk.sh cargo …`.
- Don't advertise `_seidr._tcp` or `_googlecast._tcp` on the network: real devices would list it. Use a test name.
- Never name the streaming app the design follows; say "classic streaming apps".

**Luke is using this laptop**
- No windows on his desktop and no sound from his speakers. Run GTK in a headless compositor with its own D-Bus session
  (own `XDG_RUNTIME_DIR`, then `dbus-run-session -- mutter --headless --wayland --virtual-monitor 1280x800 …`, or what `docs/prototypes/driving.md` says).
  Send sound to a fake or file sink, or a null PipeWire sink you make and remove. Never change his default sink or volume.
- **Never run `flatpak run` (so `tools/sdk.sh` too) inside a private D-Bus session that uses the real `XDG_RUNTIME_DIR`.** It
  starts a second document portal on `/run/user/1000/doc` and unmounts the real one, which stops Luke's Flatpak apps from
  starting. Give the private session its own runtime folder (mode 700) and link in only what it needs, such as `pipewire-0`.
  Use `--config-file=` with a config that has no `servicedir` lines, so no portal can be activated.
- **Never `rm -rf` (or `rmtree`) a private runtime folder.** A document portal can be mounted at `<runtime>/doc`, and it serves
  Luke's real files: a recursive delete goes through it. Leave the folder. The only exception is a tool that first proves from
  `/proc/self/mountinfo` that nothing is mounted below it, and never crosses filesystems.
- Afterwards check that `/run/user/1000/doc` is still mounted (`grep /run/user/1000/doc /proc/self/mountinfo`).
- **Memory is very tight: on 24 December it ran out and Luke's browser tabs were killed.** `tools/sdk.sh` lets two builds run at once
  and makes the others wait, so never hold a slot with something long that isn't a build or a test. Check `free -m` before starting
  anything big; under 3000 MB available, wait. One driver session and one server each, stopped as soon as you've finished.
- Kill only processes you started, by pid. Leave nothing running.

**Working**
- Touch only the files your job names. Commit only if told to, only your own paths (`git commit -- <paths>`), never `git add -A`.
- End commit messages with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`.
- Check library APIs in their source or docs (the cargo registry is on disk); don't trust memory.
- Keep commands short without dropping any test or check: run parts that don't depend on each other at the same time in one call
  (two builds at once at most), and make a script that checks or measures finish in about a minute unless it needs longer to be right.
- Say what you ran and what you saw. "Should work" isn't a result. If something failed, or you didn't try it, say so plainly.
- Final report: under 40 lines, result first.

**Spend effort where it counts** (Luke, 24 December 2026: carry on, but don't throw tokens away)
- Do what Android does and no more: no extra safeguards, options or tools. The row says what; don't redo what's already built, so
  search `crates/` (and `docs/parity/areas/CORE-DONE.md` for Connect, sharing and Cast) before writing a rule.
- Go deep only where a mistake hurts: deleting files, losing plays or edits, logins, kids and guests, protocols. Those rows get an
  independent check, once, when the phase is finished.
- Everywhere else, build whole screens in one go, port Android's tests, drive the main path once, look at one contact sheet, move on. No
  mutation tests, no hundred-run loops, no measuring what nobody will notice.
- Get your job's rows with one `grep`, not whole area files. When a row waited only for what you've built, turn its `blocked` line into `built`.
- Evidence in `status.tsv` is one short line. Don't reread files you've read, or print long outputs: filter them.

**Building a job's rows**
- You work in your own git worktree, on your own branch: commit there as often as you like, never on `main`. Whoever started you merges.
- Rules and their tests first (port Android's tests; read `vectors/` where it covers the rule), then what uses them.
- Each row gets a line in `docs/parity/status.tsv` when it's really done: `ID<TAB>built<TAB>your name<TAB>evidence`. Commit row by
  row or in small groups, so a cut-off loses little. If it can't be done, `blocked` and why. Never drop one or call it "later".
- Read `docs/parity/audit/android-bugs.md` for your area first and don't copy those bugs. Found another in Android's code? Add it
  there, with the file, and say whether you only read it or saw it happen.
- `scripts/check.sh` passes before you finish, with `CARGO_TARGET_DIR` your worktree's own.
- New visible text: `tr!`, translated into all 25 languages. New crates: say why, then `build-aux/cargo-sources.py` and `build-aux/licences.py`.

**Checking a job's rows**
- You didn't build it, and you're trying to prove it wrong. Read the row, then Android's source, then run the row's check in the
  running app (`docs/TESTING.md`), then try to break it. The builder's evidence isn't yours: never tick a row from it or from reading.
- Right: `ID<TAB>checked<TAB>your name<TAB>what you did and saw`. Wrong or incomplete: take the row's `built` line out, and add
  `ID<TAB>blocked<TAB>your name<TAB>what's wrong and how to see it`. Don't fix the code yourself.
- Look for rules nothing calls, states with no screen, and tests that would pass with the feature broken.
