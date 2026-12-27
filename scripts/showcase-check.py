#!/usr/bin/env python3
"""Check docs/showcase.tsv (what the README and its pictures show of each feature) against the README.
usage: showcase-check.py            the README says what the list says it does
       showcase-check.py VERSION    and the list was reviewed for VERSION (release.sh)"""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
readme = re.sub(r"\s+", " ", (root / "README.md").read_text())
shots = {p.stem for p in (root / "docs/screenshots").glob("*.*")}
reviewed, listed, problems = None, set(), []
for n, line in enumerate((root / "docs/showcase.tsv").read_text().splitlines(), 1):
    if line.startswith("# Reviewed for:"):
        reviewed = line.split(":", 1)[1].strip()
    if not line.strip() or line.startswith("#"):
        continue
    cells = [c.strip() for c in line.split("\t")]
    if len(cells) != 4:
        problems.append(f"showcase.tsv:{n}: {len(cells)} columns, not 4")
        continue
    name, phrase, pictures, note = cells
    if phrase != "-" and phrase not in readme:
        problems.append(f'{name}: README.md doesn\'t say "{phrase}"')
    for p in [] if pictures == "-" else pictures.split():
        listed.add(p)
        if p not in shots:
            problems.append(f"{name}: no picture called {p}")
    if phrase == pictures == note == "-":
        problems.append(f"{name}: shown nowhere, with no reason in Notes")
problems += [f"{p}: a picture no feature names" for p in sorted(shots - listed)]
told = {l.split("\t")[0] for l in (root / "docs/pictures.tsv").read_text().splitlines() if "\t" in l and not l.startswith("#")}
problems += [f"{p}: docs/pictures.tsv and docs/screenshots don't both have it" for p in sorted(shots ^ told)]
if len(sys.argv) > 1 and reviewed != sys.argv[1]:
    problems.append(f"docs/showcase.tsv was reviewed for {reviewed}, not {sys.argv[1]}")
for p in problems:
    print("showcase:", p, file=sys.stderr)
sys.exit(bool(problems))
