#!/usr/bin/env python3
"""Deletes from target/ the builds of dependencies that this job did not use.

After a change of Cargo.lock a job of main restores the older cache, builds what
is new beside what it found, and saves both. rust-cache leaves out the packages
that are gone, but not the older builds of those that stayed, and one new
feature deep in the graph builds everything above it again. On 2026-12-26 the
three test families held 2.2 to 2.7 GB of such builds each, a second lance among
them. A repository has 10 GB of cache; beyond that GitHub evicts an entry, and
its jobs compile for 20 minutes more.

Cargo looks at the fingerprint of every unit it needs, whether it builds it or
finds it built. A unit is dead when its fingerprint came with the cache and no
file of it was read since. Three times of a file tell: unpacking gives it back
the old time of its content (mtime) and sets the time of the last read (atime)
and of the last change of any kind (ctime) to now. A file written by this job
has mtime and ctime together, and only a read moves atime past ctime.

usage: prune-target.py [TARGET]    before the cache is saved, after the last
                                   cargo of the job
       prune-target.py --self-test
"""
import os
import re
import shutil
import sys
import tempfile
from pathlib import Path

UNIT = re.compile(r"-([0-9a-f]{16})(?=\.|$)")
MINUTE = 60 * 10**9


def unit(name):
    """The hash cargo gives a unit, from the name of one of its files."""
    match = UNIT.search(name)
    return match and match.group(1)


def used(fingerprint):
    stats = [entry.stat() for entry in os.scandir(fingerprint)]
    return any(s.st_atime_ns > s.st_ctime_ns or s.st_mtime_ns > s.st_ctime_ns - MINUTE for s in stats)


def records_reads(directory):
    """Whether this file system keeps the time of the last read."""
    with tempfile.NamedTemporaryFile(dir=directory) as probe:
        probe.write(b"x")
        probe.flush()
        os.utime(probe.name, ns=(1, 1))
        Path(probe.name).read_bytes()
        return os.stat(probe.name).st_atime_ns > 1


def size(path):
    if path.is_dir():
        return sum(size(p) for p in path.iterdir())
    return path.lstat().st_size


def dead_paths(profile):
    """What belongs to units of `profile` that are not used, and the number of both kinds."""
    dead, live = set(), set()
    for fingerprint in (profile / ".fingerprint").iterdir():
        name = unit(fingerprint.name)
        if name and fingerprint.is_dir():
            (live if used(fingerprint) else dead).add(name)
    dead -= live
    if not live:
        return [], 0, len(dead)
    paths = []
    for place in (".fingerprint", "build", "deps"):
        if (profile / place).is_dir():
            paths += [p for p in (profile / place).iterdir() if unit(p.name) in dead]
    return paths, len(live), len(dead)


def prune(target):
    for fingerprints in sorted(target.glob("*/.fingerprint")):
        profile = fingerprints.parent
        paths, live, dead = dead_paths(profile)
        freed = sum(size(p) for p in paths)
        print(f"prune-target: {profile}: {live} units used, {dead} not: {len(paths)} paths, {freed / 1e6:.0f} MB deleted")
        for path in paths:
            shutil.rmtree(path) if path.is_dir() else path.unlink()


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    target = Path(argv[0] if argv else "target")
    if not target.is_dir():
        print(f"prune-target: no {target}, nothing was built")
        return 0
    if not records_reads(target):
        print("prune-target: this file system does not record reads, nothing deleted")
        return 0
    prune(target)
    return 0


def self_test():
    failed = []
    with tempfile.TemporaryDirectory() as tmp:
        target = Path(tmp) / "target"
        profile = target / "debug"

        def put(path, read=False, new=False):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("x")
            now = os.stat(path).st_ctime_ns
            mtime = now if new else now - 60 * MINUTE
            os.utime(path, ns=(now + MINUTE if read else mtime, mtime))

        def build(name, ident, **times):
            put(profile / ".fingerprint" / f"{name}-{ident}" / f"lib-{name}", **times)
            put(profile / ".fingerprint" / f"{name}-{ident}" / "invoked.timestamp", new=times.get("new", False))
            put(profile / "deps" / f"lib{name}-{ident}.rlib")
            put(profile / "deps" / f"{name}-{ident}.d")
            put(profile / "build" / f"{name}-{ident}" / "out" / "bindings.rs")

        old, kept, new = "00000000000000aa", "00000000000000bb", "00000000000000cc"
        build("lance", old)
        build("lance", kept, read=True)
        build("lance-index", new, new=True)
        put(profile / "deps" / "libunknown-00000000000000dd.rlib")
        put(profile / "libkb.rlib")

        def names():
            return {unit(p.name) for place in (".fingerprint", "build", "deps") for p in (profile / place).iterdir()}

        prune(target)
        if names() != {kept, new, "00000000000000dd"}:
            failed.append(f"kept {sorted(names())}")
        if not (profile / "libkb.rlib").exists():
            failed.append("deleted a file that belongs to no unit")

        # A job that ran no cargo has used nothing, and that says nothing.
        shutil.rmtree(profile)
        build("lance", old)
        prune(target)
        if names() != {old}:
            failed.append("deleted everything after a job that built nothing")
    for text in failed:
        print(f"not ok: {text}")
    print(f"prune-target self-test: {'failed' if failed else 'ok'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
