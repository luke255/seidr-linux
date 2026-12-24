#!/usr/bin/env python3
"""Break a copy of po/ in each way `i18n.py check` is there for, and see it complain."""
import contextlib, io, pathlib, re, shutil, sys, tempfile
import i18n

real = i18n.PO
FAULTS = [
    ("a message removed", "fr", r'\n#[^\n]*\nmsgctxt "nav_home"\n.*?\n\n', "\n", "fr: nav_home: missing"),
    ("not translated", "de", r'(msgctxt "nav_home"\nmsgid "Home"\nmsgstr )"[^"]*"', r'\1""', "de: nav_home: not translated"),
    ("English changed since", "it", r'(msgctxt "nav_home"\nmsgid )"Home"', r'\1"House"', "it: nav_home: translated from English"),
    ("placeholder misspelt", "ru", r'(msgctxt "share_left".*?msgstr "[^"]*)\{user\}', r"\1{usr}", "ru: share_left: [only] has a placeholder"),
    ("placeholder lost", "ja", r'(msgctxt "share_left".*?msgstr ")\{user\}', r"\1", "ja: share_left: [only] lacks: user"),
    ("number lost from a plural", "uk", r'(msgctxt "library_songs".*?msgstr\[2\] ")\{count\}', r"\1", "uk: library_songs: [many] lacks: count"),
    ("Android's placeholder", "es", r'(msgctxt "share_left".*?msgstr "[^"]*)\{user\}', r"\1%1$s", "es: share_left: still has Android's"),
    ("wrong plural rule", "pl", r"plural=\(n==1 \?", "plural=(n==2 ?", "pl: Plural-Forms is"),
    ("too few plural forms", "cs", r"nplurals=3; plural=[^\"\\]*", "nplurals=2; plural=n!=1;", "cs: msgfmt:"),
    ("no plural rule", "tr", r'"Plural-Forms:[^\n]*\n', "", "tr: Plural-Forms is None"),
    ("fuzzy", "sv", r'(msgctxt "nav_home")', r"#, fuzzy\n\1", "sv: nav_home: fuzzy"),
    ("a phone's words", "nl", r'(msgctxt "nav_home".*?msgstr )"[^"]*"', r'\1"Tik op Android"', "nl: nav_home: talks as if"),
]


def complaints():
    with contextlib.redirect_stdout(io.StringIO()):
        try: i18n.check()
        except SystemExit as e: return str(e.code)
    return ""


missed = []
for what, lang, find, swap, expected in FAULTS:
    with tempfile.TemporaryDirectory() as folder:
        i18n.PO = pathlib.Path(shutil.copytree(real, pathlib.Path(folder) / "po"))
        path = i18n.PO / f"{lang}.po"
        text, changed = re.subn(find, swap, path.read_text(), count=1, flags=re.S)
        path.write_text(text)
        said = complaints()
        if not changed or expected not in said: missed.append(f"{what}: wanted {expected!r}, got: {said[:300] or 'nothing'}")
if missed: sys.exit("\n".join(["translations: the check doesn't notice:", *missed]))
print(f"translations: the check notices all {len(FAULTS)} faults")
