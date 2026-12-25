#!/usr/bin/env python3
"""Breaks sync on purpose, one way at a time, in a scratch copy, and checks that the made-up histories notice each. Run it after
changing crates/core/src/sync, or crates/engine/src/sync_store.rs or downloads/. A few minutes. usage: sync-mutants.py [NAME…]"""
import os
import pathlib
import shutil
import subprocess
import sys

root = pathlib.Path(__file__).resolve().parent.parent
copy = root / "target/mutants"
CORE, SQL = "crates/core/src/sync/", "crates/engine/src/sync_store.rs"
LOADS = "crates/engine/src/downloads/"

# Name, file, what to look for (there exactly once), what to put there.
MUTANTS = [
    ("count-ignored", CORE + "planner.rs", "reported.is_none_or(|n| n == fetched) && ", "let _ = reported; "),
    ("empty-believed", CORE + "planner.rs", "(fetched > 0 || claims == 0 || empty_confirmed)",
     "(fetched > 0 || claims == 0 || empty_confirmed || true)"),
    ("gone-on-one-signal", CORE + "trust.rs", "!self.0.contains_key(&source.server_id) && *asked == FetchError::NotFound",
     "*asked != FetchError::Failed(String::new())"),
    ("album-gone-at-once", CORE + "engine.rs", 'Ok(_) => Outcome::Failed("album not-found was not repeatable".into()),',
     "Ok(_) => Outcome::Gone(Vanished::album(source, &first, &first).expect(\"gone\")),"),
    ("error-is-gone", CORE + "trust.rs", "(*first == FetchError::NotFound && *second == FetchError::NotFound)",
     "(*first == FetchError::NotFound || *second == FetchError::NotFound)"),
    ("playing-ignored", CORE + "planner.rs", "} else if playing.contains(id) {", "} else if playing.contains(id) && row.path.is_none() {"),
    ("claims-of-whoever-syncs", SQL, '"SELECT DISTINCT track_id FROM claim WHERE pool = ?";',
     '"SELECT DISTINCT track_id FROM claim WHERE pool = ? AND owner = (SELECT MIN(owner) FROM claim)";'),
    ("rows-of-every-server", SQL, '"DELETE FROM download WHERE pool = ? AND track_id = ?"',
     '"DELETE FROM download WHERE ?1 = ?1 AND track_id = ?2"'),
    ("kids-list-empty-once", CORE + "trust.rs", "if is_trustworthy(allowed.len(), None, claims, false) { Ok",
     "if is_trustworthy(allowed.len(), None, claims, true) { Ok"),
    ("kids-list-half-applied", CORE + "engine.rs", "self.gate_done = None;", ""),
    ("recorded-too-soon", CORE + "engine.rs", "                    records.push(record);",
     "                    store.fetched(std::slice::from_ref(&record))?;\n                    records.push(record);"),
    ("rows-kept-as-done", SQL, "SET state = 'queued', bytes_done = 0 WHERE", "SET bytes_done = 0 WHERE"),
    ("gone-rows-come-back", CORE + "engine.rs", "claimed.contains(&r.track.id) && !again", "!again"),
    ("never-asks", CORE + "ask.rs", "let most = going >= MANY && ", "let most = going > 100_000 && "),
    ("agreed-to-more", CORE + "ask.rs", "Answer::Delete => covered,", "Answer::Delete => true,"),
    ("lands-unwanted", LOADS + "run.rs", "now.filter(|_| wanted)", "now.filter(|_| wanted || true)"),
    ("two-halves", LOADS + "fetch.rs", "n.of == of(row) && !n.version.is_empty()", "n.of.len() < 99"),
    ("unplugged-is-empty", LOADS + "folders.rs", "if root == self.usual { private_dir(root).is_ok() } else { self.is_marked(root) }",
     "root.exists() || private_dir(root).is_ok()"),
]
# What the made-up histories don't come to has tests of its own.
OTHERS = {CORE + "ask.rs": "sync::tests", "rows-kept-as-done": "sync_store::"}

names = sys.argv[1:]
todo = [m for m in MUTANTS if not names or m[0] in names]
if copy.exists():
    shutil.rmtree(copy)
listed = subprocess.run(["git", "ls-files", "-co", "--exclude-standard"], cwd=root, capture_output=True, text=True, check=True)
for name in listed.stdout.splitlines():
    if (root / name).is_file() and not name.startswith(("docs/", "prototypes/")):
        (copy / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(root / name, copy / name)

test = ["env", f"CARGO_TARGET_DIR={copy}/target", "cargo", "test", "-p", "seidr-core", "-p", "seidr-engine", "--lib", "--no-fail-fast"]


def run(only):
    """The histories in core and engine: which failed, and the first line of why."""
    sdk = [] if os.path.exists("/.flatpak-info") else [str(copy / "tools/sdk.sh")]
    p = subprocess.run(sdk + test + ["--", only], cwd=copy, capture_output=True, text=True)
    out = p.stdout + p.stderr
    if "error: could not compile" in out or "test result" not in out:
        sys.exit("a mutant that doesn't build proves nothing:\n" + out[-3000:])
    return p.returncode != 0, next((line.strip() for line in out.splitlines() if line.startswith("seed ")), "")


failed, why = run("made_up_histories")
if failed:
    sys.exit(f"it fails before anything's broken: {why}")
missed = []
for name, file, find, put in todo:
    path = copy / file
    text = path.read_text()
    if text.count(find) != 1:
        sys.exit(f"{name}: {find!r} is there {text.count(find)} times, not once: put the mutant right")
    path.write_text(text.replace(find, put))
    caught, why = run("downloads::" if file.startswith(LOADS) else OTHERS.get(name, OTHERS.get(file, "made_up_histories")))
    path.write_text(text)
    print(f"{'caught' if caught else 'MISSED'}  {name:26} {why}", flush=True)
    missed += [] if caught else [name]
shutil.rmtree(copy)
sys.exit(f"not noticed: {missed}" if missed else 0)
