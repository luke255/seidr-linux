#!/usr/bin/env python3
"""Every crate in Cargo.lock with its licence and that licence's text, for Settings' Open-source licences:
crates/app/resources/licences/crates.json. Run it after changing a dependency; scripts/check.sh fails if it's out of step.
usage: licences.py [--check]"""
import json
import pathlib
import subprocess
import sys
import tomllib

root = pathlib.Path(__file__).resolve().parent.parent
out = root / "crates/app/resources/licences/crates.json"
locked = sorted([p["name"], p["version"]] for p in tomllib.loads((root / "Cargo.lock").read_text())["package"] if "source" in p)

if "--check" in sys.argv:
    kept = json.loads(out.read_text())["crates"] if out.exists() else []
    if [c[:2] for c in kept] != locked:
        sys.exit("crates/app/resources/licences/crates.json is out of step with Cargo.lock: run build-aux/licences.py")
    sys.exit()

APACHE = (root / "build-aux/Apache-2.0.txt").read_text()
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated \
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to \
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom \
the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES \
OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE \
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR \
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""

meta = json.loads(subprocess.check_output(
    [root / "tools/sdk.sh", "cargo", "metadata", "--format-version", "1", "--locked"], cwd=root))
texts, crates = [], []
for p in sorted((p for p in meta["packages"] if p["source"]), key=lambda p: (p["name"], p["version"])):
    folder = pathlib.Path(p["manifest_path"]).parent
    names = ("LICEN", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(names))
    # Of several to choose from, MIT's is the one with whose it is.
    mit = [f for f in files if "MIT" in f.name.upper()]
    if mit and " AND " not in p["license"]:
        files = mit
    by = ", ".join(a.split("<")[0].strip() for a in p["authors"][:3])
    said = [f.read_text(errors="replace").replace("\r\n", "\n").strip() for f in files]
    if not said:
        said = [APACHE] if "Apache" in p["license"] else [f"Copyright (c) {by or p['name'] + ' contributors'}\n\n{MIT}"]
    which = []
    for text in said:
        if text not in texts:
            texts.append(text)
        which.append(texts.index(text))
    crates.append([p["name"], p["version"], p["license"], by, which])
crates.sort()
assert [c[:2] for c in crates] == locked, "cargo metadata and Cargo.lock differ"
out.write_text('{"crates": [\n' + ",\n".join(json.dumps(c, ensure_ascii=False) for c in crates) + '\n], "texts": [\n'
               + ",\n".join(json.dumps(t, ensure_ascii=False) for t in texts) + "\n]}\n")
print(f"{len(crates)} crates, {len(texts)} texts, {out.stat().st_size // 1024} KB")
