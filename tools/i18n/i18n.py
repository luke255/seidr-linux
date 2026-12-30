#!/usr/bin/env python3
"""Seiðr's translations: po/*.po, looked up by name. po/README.md says how to add or change text.

  i18n.py android PATH      take Android's strings again, from its repo or res folder
  i18n.py add FILE.toml     add or replace strings of Linux's own, with every translation
  i18n.py merge             rebuild po/seidr.pot and bring every po into step after editing po/linux.pot by hand
  i18n.py check             fail on anything missing, stale or wrong
  i18n.py metadata IN OUT   translate a .desktop or .metainfo.xml file
"""
import pathlib, re, subprocess, sys, tomllib
import xml.etree.ElementTree as ET

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
PO, PARITY = ROOT / "po", ROOT / "docs/parity/areas"

ONE_OTHER = "nplurals=2; plural=(n != 1);", ("one", "other")
FRENCH = "nplurals=3; plural=(n==0 || n==1 ? 0 : n%1000000==0 ? 1 : 2);", ("one", "many", "other")
ROMANCE = "nplurals=3; plural=(n==1 ? 0 : n!=0 && n%1000000==0 ? 1 : 2);", ("one", "many", "other")
EAST_SLAVIC = ("nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : 2);",
               ("one", "few", "many"))
POLISH = "nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : 2);", ("one", "few", "many")
CZECH = "nplurals=3; plural=(n==1 ? 0 : n>=2 && n<=4 ? 1 : 2);", ("one", "few", "other")
ROMANIAN = "nplurals=3; plural=(n==1 ? 0 : n==0 || (n%100>=1 && n%100<=19) ? 1 : 2);", ("one", "few", "other")
SAME = "nplurals=1; plural=0;", ("other",)
# po name: (Android's folder, English name, (Plural-Forms, the CLDR category of each form)). crates/i18n tests these against CLDR.
LANGUAGES = {
    "ca": ("ca", "Catalan", ROMANCE), "cs": ("cs", "Czech", CZECH), "da": ("da", "Danish", ONE_OTHER),
    "de": ("de", "German", ONE_OTHER), "el": ("el", "Greek", ONE_OTHER), "es": ("es", "Spanish", ROMANCE),
    "es_419": ("b+es+419", "Spanish (Latin America)", ROMANCE), "fi": ("fi", "Finnish", ONE_OTHER),
    "fr": ("fr", "French", FRENCH), "hu": ("hu", "Hungarian", ONE_OTHER), "it": ("it", "Italian", ROMANCE),
    "ja": ("ja", "Japanese", SAME), "ko": ("ko", "Korean", SAME), "nb": ("nb", "Norwegian Bokmål", ONE_OTHER),
    "nl": ("nl", "Dutch", ONE_OTHER), "pl": ("pl", "Polish", POLISH), "pt_BR": ("pt-rBR", "Portuguese (Brazil)", FRENCH),
    "pt_PT": ("pt-rPT", "Portuguese (Portugal)", ROMANCE), "ro": ("ro", "Romanian", ROMANIAN),
    "ru": ("ru", "Russian", EAST_SLAVIC), "sv": ("sv", "Swedish", ONE_OTHER), "tr": ("tr", "Turkish", ONE_OTHER),
    "uk": ("uk", "Ukrainian", EAST_SLAVIC), "zh_CN": ("b+zh+Hans", "Chinese (Simplified)", SAME),
    "zh_TW": ("b+zh+Hant", "Chinese (Traditional)", SAME),
}
# Countries whose desktop looks for their own name and wouldn't find these (the app maps them itself: crates/i18n/src/locale.rs).
ALSO = {"es_419": [f"es_{c}" for c in "AR BO CL CO CR CU DO EC GT HN MX NI PA PE PR PY SV US UY VE".split()],
        "zh_TW": ["zh_HK", "zh_MO"], "zh_CN": ["zh_SG"]}
FILES = "strings strings_accounts strings_featured strings_folders strings_library strings_player strings_settings strings_share strings_smart strings_wrapped".split()
SLOT = re.compile(r"\{([a-z_]+)\}")
KEEP = "Keep:"               # a translator comment that starts so protects an entry from the next `android`
WAS = "Android's English: "  # in linux.pot, what a reworded string says on Android, so a change there is noticed


def fail(*lines):
    sys.exit("\n".join(lines))


# --- po files. Everything here is written one string to a line; hand-wrapped ones are read too.

class Entry:
    def __init__(self, name="", en="", plural=None, to=None, notes=(), about=(), source="", flags=()):
        self.name, self.en, self.plural = name, en, plural
        self.to = to if to is not None else [""]         # one translation, or one for each plural form
        self.notes, self.about = list(notes), list(about)  # "# " and "#. " comments
        self.source, self.flags = source, list(flags)

    def slots(self):
        return set(SLOT.findall(self.en + (self.plural or "")))

    def is_for(self, other):
        return (self.name, self.en, self.plural) == (other.name, other.en, other.plural)


def quote(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


def unquote(s):
    if len(s) < 2 or s[0] != '"' or s[-1] != '"':
        fail(f"not a po string: {s}")
    return re.sub(r"\\(.)", lambda m: {"n": "\n", "t": "\t"}.get(m[1], m[1]), s[1:-1])


def read_po(path):
    """(header text, {name: Entry})"""
    entries, header = {}, ""
    for block in re.split(r"\n\s*\n", path.read_text()):
        e, fields, last = Entry(), {}, None
        for line in block.splitlines():
            if line.startswith("#~"):
                continue
            if line.startswith("#."): e.about.append(line[2:].strip())
            elif line.startswith("#:"): e.source = line[2:].strip()
            elif line.startswith("#,"): e.flags += [f.strip() for f in line[2:].split(",")]
            elif line.startswith("#"): e.notes.append(line[1:].strip())
            elif line.startswith('"'): fields[last] += unquote(line)
            elif line.strip():
                last, text = line.split(" ", 1)
                if last in fields: fail(f"{path.name}: {last} twice without a blank line between: {line}")
                fields[last] = unquote(text)
        if not fields: continue
        if not fields.get("msgctxt"):
            if fields.get("msgid"): fail(f"{path.name}: no msgctxt: {fields['msgid']}")
            header = fields["msgstr"]
            continue
        e.name, e.en, e.plural = fields["msgctxt"], fields.get("msgid", ""), fields.get("msgid_plural")
        # An entry added by hand may have none.
        e.to = [v for k, v in fields.items() if k.startswith("msgstr")] or [""]
        if e.name in entries: fail(f"{path.name}: {e.name} twice")
        entries[e.name] = e
    return header, entries


def write_po(path, header, entries, top=()):
    out = [*(f"# {t}" for t in top), 'msgid ""', 'msgstr ""', *(quote(l + "\n") for l in header.splitlines())]
    for e in entries:
        flags = [f for f in e.flags if f != "python-brace-format"] + (["python-brace-format"] if e.slots() else [])
        out += ["", *(f"# {t}" for t in e.notes), *(f"#. {t}" for t in e.about)]
        if e.source: out.append(f"#: {e.source}")
        if flags: out.append("#, " + ", ".join(flags))
        out += [f"msgctxt {quote(e.name)}", f"msgid {quote(e.en)}"]
        if e.plural is None:
            out.append(f"msgstr {quote(e.to[0])}")
        else:
            out += [f"msgid_plural {quote(e.plural)}", *(f"msgstr[{i}] {quote(t)}" for i, t in enumerate(e.to))]
    path.write_text("\n".join(out) + "\n")


def header(lang=None):
    return "\n".join(["Project-Id-Version: seidr", "MIME-Version: 1.0", "Content-Type: text/plain; charset=UTF-8",
                      "Content-Transfer-Encoding: 8bit", f"Language: {lang or ''}",
                      f"Plural-Forms: {LANGUAGES[lang][2][0] if lang else 'nplurals=INTEGER; plural=EXPRESSION;'}"])


def linux_strings():
    return read_po(PO / "linux.pot")[1]


def write_all(template, translations):
    """`template`: the entries of seidr.pot. `translations`: {lang: {name: Entry}}; what's missing is left empty."""
    write_po(PO / "seidr.pot", header(), template.values(),
             ["Seiðr's text. Made by tools/i18n/i18n.py from Android's strings and linux.pot: don't edit."])
    for lang, (_, english, (_, forms)) in LANGUAGES.items():
        entries = []
        for t in template.values():
            have = translations.get(lang, {}).get(t.name)
            blank = [""] * (len(forms) if t.plural else 1)
            entries.append(Entry(t.name, t.en, t.plural, have.to if have and have.is_for(t) else blank,
                                 have.notes if have else (), t.about, t.source, t.flags))
        write_po(PO / f"{lang}.po", header(lang), entries, [f"{english} translation of Seiðr."])
    (PO / "LINGUAS").write_text("\n".join(LANGUAGES) + "\n")


def current():
    return {l: read_po(PO / f"{l}.po")[1] for l in LANGUAGES if (PO / f"{l}.po").exists()}


# --- which of Android's strings Linux uses

def tsv(path, columns):
    rows = [l.split("\t") for l in path.read_text().splitlines() if l.strip() and not l.startswith("#")]
    for r in rows:
        if len(r) != columns: fail(f"{path.name}: want {columns} columns: {r}")
    return rows


def judge():
    """{name: None if Linux uses it, else why not}, from docs/parity and overrides.tsv."""
    verdicts = {r[0]: r[3] for f in PARITY.glob("???.tsv") for r in tsv(f, 7)}
    out = {}
    for f in sorted(PARITY.glob("*.strings.tsv")):
        for name, where in tsv(f, 2):
            if where.startswith("none"):
                out[name] = where.removeprefix("none:").strip()
                continue
            rows = re.split(r"[ ,]+", where.strip())
            used = any(verdicts.get(r) in ("port", "adapt") for r in rows)
            out[name] = None if used else ", ".join(f"{r} is '{verdicts.get(r, 'missing')}'" for r in rows)
    for name, verdict, why in tsv(HERE / "overrides.tsv", 3):
        if verdict not in ("use", "skip"): fail(f"overrides.tsv: {name}: use or skip, not {verdict}")
        out[name] = None if verdict == "use" else why
    for name in fixed_text(): out.pop(name, None)
    return out


def fixed_text():
    """Names of strings Android never translates: licence names, the app's name, and patterns of placeholders alone."""
    path = HERE / "untranslated.tsv"
    return {r[0] for r in tsv(path, 2)} if path.exists() else set()


def unused_text(judged):
    lines = [f"{n}\t{why}" for n, why in sorted(judged.items()) if why]
    return "\n".join(["# Android's strings that Linux doesn't use, so nobody has to translate them. Made by `i18n.py android` from",
                      "# docs/parity/areas and overrides.tsv: don't edit.", *lines]) + "\n"


# --- Android's strings

def unescape(raw, where):
    """What aapt makes of a string resource: runs of space become one unless "quoted", and \\' \\" \\n \\u0000 are undone."""
    out, i, quoted = [], 0, False
    while i < len(raw):
        c = raw[i]
        if c == "\\":
            n = raw[i + 1]
            if n == "u":
                out.append(chr(int(raw[i + 2:i + 6], 16))); i += 6
                continue
            if n not in "'\"nt@?\\#": fail(f"{where}: unknown escape \\{n}")
            out.append({"n": "\n", "t": "\t"}.get(n, n)); i += 2
            continue
        if c == '"': quoted = not quoted
        elif c.isspace() and c != "\u00a0" and not quoted:
            if out and out[-1] != "\0": out.append("\0")
        else: out.append(c)
        i += 1
    return "".join(out).strip("\0").replace("\0", " ")


ARG = re.compile(r"%(?:(\d+)\$)?(\.\d+)?([a-zA-Z%])")


def named(raw, names, where):
    """Numbered placeholders to named ones, %% to %."""
    if not names:
        if "%" in raw: fail(f"{where}: has a % but no line in placeholders.tsv: {raw}")
        return raw

    def one(m):
        if m[3] == "%": return "%"
        i = int(m[1] or 1) - 1
        if m[3] not in "sdf" or i >= len(names): fail(f"{where}: {m[0]} isn't in placeholders.tsv")
        name, _, form = names[i].partition(":")
        if (m[2] or "") != (form if form.startswith(".") else ""): fail(f"{where}: {m[0]} against {names[i]} in placeholders.tsv")
        return "{" + name + "}"
    if "{" in raw or "}" in raw: fail(f"{where}: has a brace: {raw}")
    return ARG.sub(one, raw)


def android_strings(res, folder, names, wanted):
    """{name: (text or {category: text}, comments, file)}"""
    out = {}
    for stem in FILES:
        path = res / folder / f"{stem}.xml"
        comments = []
        for el in ET.parse(path, ET.XMLParser(target=ET.TreeBuilder(insert_comments=True))).getroot():
            if el.tag is ET.Comment:
                comments.append(" ".join(el.text.replace("\\'", "'").split()))
                continue
            name, about, comments = el.get("name"), comments, []
            if el.get("translatable") == "false" or not wanted(name): continue
            if name in out: fail(f"{folder}: {name} twice")
            slots, where = names.get(name, []), f"{folder}/{name}"
            if len(el) and el.tag == "string": fail(f"{where}: has markup")
            read = lambda e: named(unescape(e.text or "", where), slots, where)
            text = {i.get("quantity"): read(i) for i in el} if el.tag == "plurals" else read(el)
            plain = [s.partition(":")[0] for s in slots]
            about = [re.sub(r"%(?:(\d)\$)?(?:\.\d)?[sdf]", lambda m: "{" + plain[int(m[1] or 1) - 1] + "}"
                            if int(m[1] or 1) <= len(plain) else m[0], a) for a in about]
            forms = [s.replace(":", "=") for s in slots if ":" in s]
            if forms: about.append("Format: " + " ".join(forms))
            out[name] = text, about, f"android/{stem}.xml"
    return out


def android(path):
    res = next((p for p in (path / "app/src/main/res", path / "src/main/res", path) if (p / "values/strings.xml").exists()), None)
    if not res: fail(f"no values/strings.xml under {path}")
    stray = {p.stem for p in (res / "values").glob("strings*.xml")} ^ set(FILES)
    if stray: fail(f"Android's string files have changed: {sorted(stray)}; update FILES")
    folders = {p.parent.name.removeprefix("values-") for p in res.glob("values-*/strings.xml")}
    if folders != {v[0] for v in LANGUAGES.values()}: fail(f"Android's languages have changed: {sorted(folders ^ {v[0] for v in LANGUAGES.values()})}")
    fixed = {el.get("name"): unescape(el.text, el.get("name")) for f in FILES for el in ET.parse(res / f"values/{f}.xml").getroot()
             if el.get("translatable") == "false"}
    (HERE / "untranslated.tsv").write_text("# Android's strings that are never translated: constants in the code, never in the po files. "
        "Made by `i18n.py android`: don't edit.\n" + "".join(f"{n}\t{t}\n" for n, t in sorted(fixed.items())))
    judged, own, before = judge(), linux_strings(), current()
    names = {l.split("\t")[0]: l.split("\t")[1].split() for l in (HERE / "placeholders.tsv").read_text().splitlines()
             if l and not l.startswith("#")}
    unknown = [el.get("name") for f in FILES for el in ET.parse(res / f"values/{f}.xml").getroot()
               if el.get("translatable") != "false" and el.get("name") not in judged]
    if unknown: fail("New on Android. Give each a line in docs/parity/areas/*.strings.tsv, or in overrides.tsv:", *unknown)
    wanted = lambda n: judged.get(n, "") is None
    english = android_strings(res, "values", names, wanted)
    template, notices = {}, []
    for name, (text, about, source) in english.items():
        said = text if isinstance(text, str) else text["other"]
        if name in own:
            was = next((a.removeprefix(WAS) for a in own[name].about if a.startswith(WAS)), None)
            if was != said: notices.append(f"{name}: linux.pot replaces this, and Android's English isn't what it was: {said}")
            continue
        template[name] = Entry(name, text, None, None, (), about, source) if isinstance(text, str) else \
            Entry(name, text["one"], text["other"], None, (), about, source)
    template |= own
    translations = {}
    for lang, (folder, _, (_, forms)) in LANGUAGES.items():
        theirs, mine = android_strings(res, "values-" + folder, names, wanted), {}
        old = before.get(lang, {})
        for name, t in template.items():
            have = old.get(name)
            if name in own or (have and any(n.startswith(KEEP) for n in have.notes)):
                if have and not have.is_for(t): notices.append(f"{lang}: {name} is kept, but its English has changed")
                if have: mine[name] = have
            elif name in theirs:
                text = theirs[name][0]
                if isinstance(text, dict):
                    if not set(forms) <= set(text): fail(f"{lang}: {name} lacks {set(forms) - set(text)}")
                    text = [text[f] for f in forms]
                else: text = [text]
                mine[name] = Entry(name, t.en, t.plural, text)
        translations[lang] = mine
    old_names = set().union(*(set(b) for b in before.values())) if before else set()
    write_all(template, translations)
    (HERE / "unused.tsv").write_text(unused_text(judged))
    write_forms(res, names, template, own)
    print(f"{len(template)} strings: {len(template) - len(own)} Android's, {len(own)} Linux's own; "
          f"{sum(1 for w in judged.values() if w)} of Android's unused")
    for what, which in (("new", set(template) - old_names), ("gone", old_names - set(template))):
        if before and which: print(f"{what}: {' '.join(sorted(which))}")
    for n in notices: print("LOOK AT", n)


def write_forms(res, names, template, own):
    """Android's plural texts by CLDR category, for crates/i18n to compare with what each language's rule picks."""
    plurals = {n for n, t in template.items() if t.plural and n not in own}
    lines = []
    for lang, folder in [("en", "values"), *((l, "values-" + v[0]) for l, v in LANGUAGES.items())]:
        for name, (text, _, _) in android_strings(res, folder, names, plurals.__contains__).items():
            lines += [f"{lang}\t{name}\t{category}\t{t}" for category, t in text.items()]
    (ROOT / "crates/i18n/tests/android-plurals.tsv").write_text(
        "# language, name, CLDR category, text. Made by `i18n.py android`: don't edit.\n" + "\n".join(lines) + "\n")


# --- Linux's own strings

def add(path):
    own, have = linux_strings(), current()
    for name, said in tomllib.loads(path.read_text()).items():
        about = said.pop("about", [])
        about = [about] if isinstance(about, str) else about
        en = said.pop("en")
        lost = set(LANGUAGES) - set(said)
        if lost or set(said) - set(LANGUAGES): fail(f"{name}: languages missing or unknown: {sorted(lost | (set(said) - set(LANGUAGES)))}")
        was = [a for a in own[name].about if a.startswith(WAS)] if name in own else []
        if not was and name in (now := read_po(PO / "seidr.pot")[1] if (PO / "seidr.pot").exists() else {}):
            was = [WAS + (now[name].plural or now[name].en)]
        one, other = (en, None) if isinstance(en, str) else (en["one"], en["other"])
        own[name] = Entry(name, one, other, None, (), [*about, *was], "linux")
        for lang, text in said.items():
            forms = [text] if isinstance(text, str) else [text[f] for f in LANGUAGES[lang][2][1]]
            have.setdefault(lang, {})[name] = Entry(name, one, other, forms)
    write_linux(own)
    merge(have)


def write_linux(own):
    write_po(PO / "linux.pot", header(), own.values(),
             ["Text that's only in the Linux app, or that Linux words differently from Android. po/README.md says how to add to it."])


def merge(have=None):
    own = linux_strings()
    old = read_po(PO / "seidr.pot")[1]
    judged = judge()
    template = {n: t for n, t in old.items() if t.source != "linux" and n not in own} | own
    lost = [n for n, t in old.items() if t.source == "linux" and n not in own and judged.get(n, "") is None]
    if lost: print("Back to Android's wording: run `i18n.py android` for", *lost)
    write_all(template, have or current())


# --- checks

# Words that would be about a phone, not a computer, in every language here. SAYS_SO: strings that mean somebody's phone.
PHONE = re.compile(r"\bandroid|phone\b|\btap\b|\btaps\b|wi-?fi|wlan|mobile data|play store"
                   r"|(?<!hoved)(?<!hode)tel[eèé]fon(?!i[ck])|telem[oó]ve|\bcelular|\bhandy|puhelim|puhelin|телефон|τηλέφων|手机|手機|スマートフォン|휴대전화"
                   r"|\b(luego|després|depois) toca\b|\btoca'?n? (uno|un|num)\b|\btoque em\b|\btippe\b|koppint|klepn|napaut|dotknij|торкн|dokun(un)?\b|\btik op\b|点按|輕觸|タップ|탭하"
                   r"|mobil(e )?dat|dat[oi]s? m[oòóv]|mobiele data|dados móveis|dane komórk|移动数据|行動數據|モバイルデータ|모바일 데이터|δεδομένα κινητ", re.I)
SAYS_SO = {"share_no_signal", "downloads_wifi_only_hint", "firewall_why", "firewall_speaker_why"}


DESKTOP_TEXT = re.compile(r"(GenericName|Comment|Keywords|Name)=(?!Seiðr$|@NAME@$)(.*)")


def texts_to_translate(path):
    """The text of a .desktop or .metainfo.xml file that people read, with how to put a translation back."""
    if path.suffix == ".xml" or path.name.endswith(".xml.in"):
        root = ET.fromstring(path.read_text())
        for part in root.findall("./summary") + root.findall("./description") + root.findall("./screenshots//caption"):
            for el in [part] if part.tag != "description" else part.iter():
                if el.tag in ("p", "li", "summary", "caption"): yield " ".join("".join(el.itertext()).split())
    else:
        for line in path.read_text().splitlines():
            if m := DESKTOP_TEXT.fullmatch(line): yield m[2]


def metadata_files():
    files = [p for d in ("data", "build-aux") for p in (ROOT / d).rglob("*") if re.search(r"\.(desktop|metainfo\.xml)(\.in)?$", p.name)]
    return sorted(files)


def check():
    bad = []
    say = lambda *a: bad.append(" ".join(map(str, a)))
    own, template = linux_strings(), read_po(PO / "seidr.pot")[1]
    judged = judge()
    for n in sorted({n for n, why in judged.items() if why is None} - set(template)): say("seidr.pot:", n, "is used, but isn't in it: run `i18n.py android`")
    for n, t in template.items():
        if t.source != "linux" and judged.get(n, "") is not None: say("seidr.pot:", n, "isn't used any more: run `i18n.py android`")
        if (t.source == "linux") != (n in own): say("seidr.pot:", n, "doesn't match linux.pot: run `i18n.py merge`")
        elif n in own and (not own[n].is_for(t) or own[n].about != t.about): say("seidr.pot:", n, "is older than linux.pot: run `i18n.py merge`")
        if not re.fullmatch(r"[a-z][a-z0-9_]*", n): say("seidr.pot: not a name:", n)
        if n in own and not t.about: say("linux.pot:", n, "has no comment to tell translators where it shows")
        if t.plural and "count" not in t.slots(): say("seidr.pot:", n, "is a plural without {count}")
    if (HERE / "unused.tsv").read_text() != unused_text(judged): say("unused.tsv is out of date: run `i18n.py android`")
    if (PO / "LINGUAS").read_text().split() != list(LANGUAGES): say("LINGUAS isn't the languages i18n.py knows")
    if extra := {p.stem for p in PO.glob("*.po")} ^ set(LANGUAGES): say("po files missing or unknown:", *sorted(extra))

    def one(where, t, texts, categories):
        for text, category in zip(texts, categories):
            if not text.strip(): say(where, "not translated"); continue
            have, want = set(SLOT.findall(text)), t.slots()
            if have - want: say(where, f"[{category}] has a placeholder the English hasn't:", *sorted(have - want))
            lost = want - have - ({"count"} if t.plural and category == "one" else set())
            if lost: say(where, f"[{category}] lacks:", *sorted(lost))
            if re.search(r"[{}]", SLOT.sub("", text)): say(where, "has a stray brace:", text)
            if re.search(r"%(\d+\$)?(\.\d+)?[sdf%](?![a-z])|\\['\"n]", text): say(where, "still has Android's escapes:", text)
            if text != text.strip(): say(where, "starts or ends with a space")
            if t.name not in SAYS_SO and (m := PHONE.search(text)): say(where, f"talks as if this were a phone ({m[0]}):", text)

    for n, t in template.items():
        one(f"en: {n}:", t, [t.en, t.plural] if t.plural else [t.en], ("one", "other"))
    for lang, (_, _, (rule, forms)) in LANGUAGES.items():
        path = PO / f"{lang}.po"
        if not path.exists(): continue
        r = subprocess.run(["msgfmt", "--check", "-o", "/dev/null", str(path)], capture_output=True, text=True)
        wrong = [l for l in r.stderr.splitlines() if "missing in header" not in l]  # dates and names of translators
        if r.returncode or wrong: say(f"{lang}: msgfmt:", *wrong)
        head, entries = read_po(path)
        plural = re.search(r"^Plural-Forms: (.*)$", head, re.M)
        if not plural or plural[1] != rule: say(f"{lang}: Plural-Forms is {plural and plural[1]!r}, not {rule!r}")
        if f"Language: {lang}" not in head.splitlines(): say(f"{lang}: wrong Language header")
        for n in template.keys() - entries.keys(): say(f"{lang}: {n}: missing")
        for n in entries.keys() - template.keys(): say(f"{lang}: {n}: not in seidr.pot")
        for n in template.keys() & entries.keys():
            t, e = template[n], entries[n]
            if not e.is_for(t): say(f"{lang}: {n}: translated from English that has since changed"); continue
            if "fuzzy" in e.flags: say(f"{lang}: {n}: fuzzy")
            if len(e.to) != (len(forms) if t.plural else 1): say(f"{lang}: {n}: {len(e.to)} forms"); continue
            one(f"{lang}: {n}:", t, e.to, forms if t.plural else ("only",))

    known = {t.en for n, t in template.items() if n.startswith(("desktop_", "metainfo_"))}
    for path in metadata_files():
        for text in texts_to_translate(path):
            if text not in known: say(f"{path.relative_to(ROOT)}: not in the translations as desktop_… or metainfo_…: {text}")
    for path in (ROOT / "crates").rglob("*"):
        if path.suffix in (".ui", ".blp") and re.search(r'translatable="(yes|true)"|[^\w]C?_\("', path.read_text()):
            say(f"{path.relative_to(ROOT)}: text in a UI file isn't checked or translated: set it from Rust with tr!")
    if bad: fail(*bad, f"translations: {len(bad)} problems")
    print(f"translations: {len(template)} strings in {len(LANGUAGES)} languages, all there")


# --- .desktop and AppStream files

def metadata(source, target):
    template, have = read_po(PO / "seidr.pot")[1], current()
    names = {t.en: n for n, t in template.items() if n.startswith(("desktop_", "metainfo_"))}

    def each(text):
        if text not in names: fail(f"{source}: not in the translations as desktop_… or metainfo_…: {text}")
        said = {lang: have[lang][names[text]].to[0] for lang in LANGUAGES}
        for lang in LANGUAGES:
            # A country finds "es" by itself, so it needs its own line only where Latin America's differs.
            also = [] if lang == "es_419" and said[lang] == said["es"] else ALSO.get(lang, [])
            for code in [lang, *also]: yield code, said[lang]

    if ".xml" in source.name:
        root = ET.fromstring(source.read_text(), ET.XMLParser(target=ET.TreeBuilder(insert_comments=True)))

        def walk(parent):
            for el in list(parent):
                if el.tag in ("releases", ET.Comment): continue
                if el.tag in ("p", "li", "summary", "caption"):
                    at = list(parent).index(el)
                    for i, (code, text) in enumerate(each(" ".join("".join(el.itertext()).split())), 1):
                        copy = ET.Element(el.tag, {"xml:lang": code})
                        copy.text, copy.tail = text, el.tail
                        parent.insert(at + i, copy)
                else: walk(el)
        walk(root)
        target.write_text('<?xml version="1.0" encoding="UTF-8"?>\n' + ET.tostring(root, encoding="unicode") + "\n")
        return
    out = []
    for line in source.read_text().splitlines():
        out.append(line)
        if m := DESKTOP_TEXT.fullmatch(line): out += [f"{m[1]}[{code}]={text}" for code, text in each(m[2])]
    target.write_text("\n".join(out) + "\n")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["android", path]: android(pathlib.Path(path))
        case ["add", path]: add(pathlib.Path(path))
        case ["merge"]: merge()
        case ["check"]: check()
        case ["metadata", source, target]: metadata(pathlib.Path(source), pathlib.Path(target))
        case _: fail(__doc__)
