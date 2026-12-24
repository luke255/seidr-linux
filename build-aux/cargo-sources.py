#!/usr/bin/env python3
"""Turn Cargo.lock into build-aux/cargo-sources.json, so the Flatpak builds with no network.
Run it after changing a dependency; scripts/check.sh fails if it's out of step.
usage: cargo-sources.py [--check]"""
import json
import pathlib
import sys
import tomllib

root = pathlib.Path(__file__).resolve().parent.parent
out = root / "build-aux/cargo-sources.json"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"

sources = []
for p in tomllib.loads((root / "Cargo.lock").read_text())["package"]:
    if "source" not in p:
        continue  # ours
    name = f"{p['name']}-{p['version']}"
    if p["source"] != REGISTRY:
        sys.exit(f"{name} comes from {p['source']}: only crates.io is handled")
    dest = f"cargo/vendor/{name}"
    sources += [
        {
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{p['name']}/{name}.crate",
            "sha256": p["checksum"],
            "dest": dest,
        },
        {
            "type": "inline",
            "contents": json.dumps({"package": p["checksum"], "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        },
    ]
sources.append(
    {
        "type": "inline",
        "contents": '[source.crates-io]\nreplace-with = "vendored-sources"\n\n'
        '[source.vendored-sources]\ndirectory = "cargo/vendor"\n',
        "dest": "cargo",
        "dest-filename": "config.toml",
    }
)
text = json.dumps(sources, indent=1) + "\n"
if "--check" in sys.argv:
    if not out.exists() or out.read_text() != text:
        sys.exit("build-aux/cargo-sources.json doesn't match Cargo.lock: run build-aux/cargo-sources.py")
else:
    out.write_text(text)
