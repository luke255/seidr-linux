#!/usr/bin/env python3
"""Every one of Android's sync tests is ported: crates/core/src/sync/ported.tsv against Android's own source, and against ours.
usage: sync-ported.py ANDROID_SOURCE [--write]"""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent / "crates/core/src/sync"
tests = pathlib.Path(sys.argv[1]) / "app/src/test/java/eu/bradshaw/seidr/sync"
FILES = ["SyncPlannerTest", "SyncEngineTest", "SharedPoolTest", "EditResolverTest"]


def ours(name):
    """`it's a re-download - now` and undoRemoveDoesIt, as a Rust name."""
    if " " not in name:
        name = re.sub(r"([A-Z])", r" \1", name)
    return re.sub(r"[^a-z0-9]+", "_", name.lower().replace("'", ""))


want = []
for f in FILES:
    text = (tests / f"{f}.kt").read_text()
    names = [a or b for a, b in re.findall(r"@Test\s+fun\s+(?:`([^`]+)`|(\w+))", text)]
    if len(names) != len(re.findall(r"@Test\b", text)):
        sys.exit(f"sync-ported: {f} has a test this can't read")
    want += [(f, n, ours(n)) for n in names]

table = root / "ported.tsv"
if "--write" in sys.argv:
    table.write_text("file\tandroid\tours\n" + "".join("\t".join(w) + "\n" for w in want))
have = [tuple(line.split("\t")) for line in table.read_text().splitlines()[1:]]
bad = [f"not in the table, or under another name: {w}" for w in want if w not in have]
bad += [f"in the table, but not on Android: {h}" for h in have if h not in want]
source = (root / "tests.rs").read_text()
bad += [f"no such test here: {h[2]}" for h in have if f"#[test]\nfn {h[2]}() {{" not in source]
if bad:
    sys.exit("\n".join(bad))
print(f"all {len(want)} of Android's sync tests are ported")
