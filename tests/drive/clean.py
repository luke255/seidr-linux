#!/usr/bin/python3
"""Clears up after a session, also when it was killed (the unit's ExecStopPost). It would rather leave something than delete wrongly.

In /run it only takes away the few files it knows by name. The one folder it deletes whole is the session's own home, and
only if nothing is mounted in it, here or in any process's own view, and never across into another filesystem.
"""
import glob, os, shutil, stat, sys

RUNS = f"/run/user/{os.getuid()}/seidr-drive"
KEPT = os.path.expanduser("~/.cache/seidr-linux/drive")


def mounts_in(path):
    """Mounts at or below it, as seen from here and from every process of ours that can be asked."""
    found = set()
    for table in ["/proc/self/mountinfo", *glob.glob("/proc/[0-9]*/mountinfo")]:
        try:
            with open(table) as f:
                for line in f:
                    where = line.split()[4].encode().decode("unicode_escape")
                    if where == path or where.startswith(path + "/"):
                        found.add(where)
        except OSError:
            pass        # it has just ended, or isn't ours
    return sorted(found)


def delete(path, root=KEPT, leaf="home"):
    """All of ROOT/<name>/LEAF, or a refusal. (tests/server clears its music with it too.)"""
    path = os.path.normpath(path)
    parts = os.path.relpath(path, root).split("/")
    if len(parts) != 2 or parts[0].startswith("..") or parts[1] != leaf:
        raise RuntimeError(f"not one of ours, so not deleting it: {path}")
    if not os.path.lexists(path):
        return
    if os.path.realpath(path) != os.path.realpath(root) + "/" + "/".join(parts):
        raise RuntimeError(f"reached through a link, so not deleting it: {path}")
    if there := mounts_in(os.path.realpath(path)) + mounts_in(path):
        raise RuntimeError(f"something is mounted in it, so not deleting it: {', '.join(there)}")
    device = os.lstat(path).st_dev
    for d, folders, files in os.walk(path):
        for n in folders:
            s = os.lstat(os.path.join(d, n))
            if stat.S_ISDIR(s.st_mode) and s.st_dev != device:
                raise RuntimeError(f"another filesystem, so not deleting any of it: {d}/{n}")
    shutil.rmtree(path)


def runtime(name):
    """The session's few files in /run, by name. The rest of its runtime folder was in memory and has gone with it."""
    base = f"{RUNS}/{name}"
    for f in ("config.json", "ctl", "pid", "sys/system_bus_socket", "sys/resolv.conf"):
        try:
            os.unlink(f"{base}/{f}")
        except OSError:
            pass
    for d in (f"{base}/sys", base):
        try:
            os.rmdir(d)
        except OSError:
            pass


def clean(name):
    runtime(name)
    delete(f"{KEPT}/{name}/home")


if __name__ == "__main__":
    try:
        clean(sys.argv[1])
    except RuntimeError as e:
        sys.exit(str(e))
