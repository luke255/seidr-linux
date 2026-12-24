# Translations

English (British) and 25 languages. Every string has a name, the one it has on Android, in `msgctxt`. The code asks for it
by that name (`tr!(share_joined, user = name)`, see `crates/i18n`), so the same English in two places can be translated two ways.

- `<language>.po`: the translations. Fix one by editing its `msgstr`.
- `linux.pot`: the English of strings only Linux has, or words differently from Android. Edited by hand or with `add`.
- `seidr.pot`: all the English. Made by the tool: don't edit.

`tools/i18n/check.sh` fails on anything missing, stale or malformed, and on wording that talks as if this were a phone.

## Adding or changing Linux's own text

Write a TOML file anywhere outside the repo, one table for each string, with all 25 languages, then run
`tools/i18n/i18n.py add FILE.toml`:

```toml
[share_no_signal_computer]
about = "Where it shows, for translators. {user} is whose queue it is."
en = "{user}'s computer is offline"
de = "Der Computer von {user} ist offline"
# …the rest

[some_count]                    # a plural always has {count}
about = "…"
en = { one = "{count} thing", other = "{count} things" }
de = { one = "…", other = "…" }
pl = { one = "…", few = "…", many = "…" }
ja = { other = "…" }
```

Which forms a language needs is in `LANGUAGES` at the top of `i18n.py`. Using an Android name replaces Android's wording
on Linux and remembers what it was. After editing `linux.pot` by hand, run `i18n.py merge` and fill in the empty entries.
A line `Format: size=.1` in `about` shows a number with one decimal, and `Format: count=,` with thousands separators.

Text in `data/*.desktop.in` and `data/*.metainfo.xml.in` needs a string with the same English, named `desktop_…` or `metainfo_…`.
Don't put text in `.ui` files: nothing would check its name.

## Taking Android's strings again

`tools/i18n/i18n.py android ../seidr` (it only reads). It replaces what came from Android and leaves alone:

- everything in `linux.pot`, and its translations. It says so if Android's English for a reworded string has changed;
- any entry with a translator comment starting `# Keep:`. A correction to one of Android's translations is lost next time
  without one; better still, correct it on Android too.

Strings Linux doesn't use never reach the po files. Which those are comes from `docs/parity/areas/*.strings.tsv` and the
verdict of the rows they point at; `tools/i18n/overrides.tsv` settles the rest, and `unused.tsv` is the result. To use one after
all, give it a `use` line in `overrides.tsv`. A new Android string must be in one of the two before the tool goes on, and one
with placeholders needs names for them in `placeholders.tsv`.
