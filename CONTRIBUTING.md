# Contributing

Thank you for looking. Seiðr is one person's project, and it's opinionated: it does what
[the Android app](https://github.com/luke255/seidr) does, wherever that makes sense on a desktop.
"[What it is, and isn't](https://github.com/luke255/seidr#what-it-is-and-isnt)" there says what fits and what isn't planned.

- **Questions:** ask in [Discussions](https://github.com/luke255/seidr/discussions), in the Android app's repository, which are
  for both.
- **Bugs and ideas:** open an [issue](https://github.com/luke255/seidr-linux/issues/new/choose). Settings → Share a log makes a
  log with your details taken out.
- **Security problems:** privately, please. See [SECURITY.md](SECURITY.md).
- **Code:** small fixes can go straight to a pull request. For anything bigger, open an issue first, so you don't spend time
  on something that won't go in.

## Written by Claude

Seiðr's code is written by Claude (Anthropic's AI model), and directed and tested by me. A pull request may be reviewed,
changed or redone the same way. Contributions written by hand or with an AI are equally welcome; either way, say what you
tested and on what.

`CLAUDE.md` says how the code is laid out. The rules for the server, sync and playback are the Android app's: read "Principles"
and "Rules that must hold" in [its `CLAUDE.md`](https://github.com/luke255/seidr/blob/main/CLAUDE.md) before changing those.
They are what stops people losing their downloads.

## Before you open a pull request

"[Building](README.md#building)" in the README has what you need and how to build it. Then:

```sh
scripts/check.sh
```

It has to pass, and so does CI, which also builds both Flatpaks. `git config core.hooksPath scripts/hooks` runs it before
every push, and `scripts/squeeze.sh` with it: the engine's tests as a slow computer would run them, about a minute a time. The
tests don't need a server.

- Rules that can be tested without a window go in `crates/core`, with unit tests. `core` and `engine` never depend on GTK.
- **The apps talk to each other.** A change to a message, or to a note kept on the server, has to be made in the Android app
  too, so open an issue first.
- A change people will notice gets a line at the top of `CHANGELOG.md`, written for them. If it changes a feature that
  `docs/showcase.tsv` lists, update its row, and if `docs/pictures.tsv` says a picture shows it, say so in the pull request.
- **Ask before adding a crate.** `Cargo.lock`, the Flatpak's list of sources and the licences page have to change together;
  `CLAUDE.md` says how.

## Text and translations

All text is in `po/`: the English (British) and 25 languages. Much of it comes from the Android app. `po/README.md` says how
it works.

- **Adding or changing text?** Do the English, and any language you speak well. Don't machine-translate the rest: say in the
  pull request that they're missing. The check will fail until I've filled them in, and that's fine.
- **Correcting a translation?** Very welcome. They're machine-translated, so a native speaker will find things. If the
  Android app has the same text, correct it there, and it comes here too.
- **A new language?** Open an issue first: every later change has to be translated into it too.

## Licence

Seiðr is under the licence in [LICENSE](LICENSE), and so is what you contribute.
