#!/usr/bin/env python3
"""Regenerated Playwright goldens of the sharded `e2e` lane (ci.yml,
`update_snapshots` dispatch): each shard hands over only what it changed, the
verdict job overlays the shards on the committed tree.

Why not upload each shard's whole `__snapshots__` and overlay the trees: every
shard's checkout holds the WHOLE committed tree, so a tree from shard A carries
the stale committed copy of a golden shard B has just regenerated, and whichever
tree is copied last wins.

  collect --shard K --out DIR [--root DIR]
      (in a shard, after the Playwright run) copy every file under
      tests/e2e/__snapshots__ that differs from the checkout to
      DIR/e2e-snapshots-shard-<K>/<repo-relative path>. Untracked and
      git-ignored files count: the reviewer previews under
      __snapshots__/_preview/ are ignored on purpose and still belong in the
      artifact. The shard's name is part of the uploaded content because
      actions/download-artifact extracts a lone matching artifact straight
      into its `path` and several into a directory each: the artifact's name
      cannot be relied on to survive the download.
  merge SHARDS_DIR --parts N [--root DIR] [--summary FILE]
      (in the verdict job) SHARDS_DIR holds one `e2e-snapshots-shard-<k>`
      directory per shard that changed something (none at all is valid). Copy
      their files over the checkout under --root and print which shard each
      came from. Exit 1, copying nothing, when a path arrives from two shards:
      a test runs in exactly one shard, so that is two tests writing one
      golden file and the merged result would depend on the copy order.
  --self-test
      compile-free check of both halves on a temporary directory.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile

SNAPSHOTS = "tests/e2e/__snapshots__"
ARTIFACT_DIR = re.compile(r"^e2e-snapshots-shard-([1-9][0-9]*)$")


class MergeError(Exception):
    pass


def parse_status(raw):
    """[(XY, path)] from `git status --porcelain -z` bytes.

    An entry is `XY <path>NUL`. A rename or copy entry is followed by its
    ORIGINAL path as a field of its own, which is not an entry.
    """
    fields = raw.split(b"\0")
    entries = []
    i = 0
    while i < len(fields):
        field = fields[i]
        i += 1
        if not field:
            continue
        if len(field) < 4 or field[2:3] != b" ":
            raise MergeError(f"unexpected `git status --porcelain -z` entry: {field!r}")
        xy = field[:2].decode("ascii", "replace")
        if "R" in xy or "C" in xy:
            i += 1
        entries.append((xy, os.fsdecode(field[3:])))
    return entries


def collect(root, out, shard):
    out = os.path.join(out, f"e2e-snapshots-shard-{shard}")
    raw = subprocess.run(
        ["git", "-C", root, "status", "--porcelain", "-z", "--untracked-files=all", "--ignored", "--", SNAPSHOTS],
        check=True,
        stdout=subprocess.PIPE,
    ).stdout
    copied = 0
    for xy, path in parse_status(raw):
        src = os.path.join(root, path)
        if not os.path.isfile(src):
            # A deletion: nothing to hand over, and the merge only adds or replaces.
            print(f"not copied ({xy.strip()}, no such file now): {path}")
            continue
        dst = os.path.join(out, path)
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(src, dst)
        copied += 1
        print(f"changed ({xy.strip()}): {path}")
    print(f"{copied} changed file(s) under {SNAPSHOTS} copied to {out}")
    return copied


def shard_files(shards_dir, parts):
    """{repo-relative path: [(shard, absolute source)]} over every shard directory."""
    found = {}
    if not os.path.isdir(shards_dir):
        return found
    for name in sorted(os.listdir(shards_dir)):
        m = ARTIFACT_DIR.match(name)
        top = os.path.join(shards_dir, name)
        if not m or not os.path.isdir(top) or int(m.group(1)) > parts:
            raise MergeError(f"{top}: expected only directories e2e-snapshots-shard-1..{parts} here")
        shard = int(m.group(1))
        for dirpath, _dirs, files in os.walk(top):
            for f in files:
                src = os.path.join(dirpath, f)
                rel = os.path.relpath(src, top).replace(os.sep, "/")
                if not rel.startswith(SNAPSHOTS + "/"):
                    raise MergeError(f"shard {shard} uploaded {rel!r}, which is not under {SNAPSHOTS}/")
                found.setdefault(rel, []).append((shard, src))
    return found


def merge(shards_dir, root, parts):
    """Overlay the shards on `root`; returns [(path, shard, 'new'|'modified')] sorted by path."""
    found = shard_files(shards_dir, parts)
    twice = {rel: [s for s, _ in srcs] for rel, srcs in found.items() if len(srcs) > 1}
    if twice:
        lines = [f"  {rel}: shards {', '.join(map(str, sorted(shards)))}" for rel, shards in sorted(twice.items())]
        raise MergeError(
            "the same golden arrived from more than one shard (two tests write one file; "
            "the merged tree would depend on the copy order):\n" + "\n".join(lines)
        )
    changed = []
    for rel in sorted(found):
        shard, src = found[rel][0]
        dst = os.path.join(root, rel)
        kind = "modified" if os.path.exists(dst) else "new"
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(src, dst)
        changed.append((rel, shard, kind))
    return changed


def report(changed, parts):
    """(log text, job-summary markdown) for a finished merge."""
    quiet = sorted(set(range(1, parts + 1)) - {shard for _, shard, _ in changed})
    quiet_note = ""
    if quiet and changed:
        quiet_note = (
            f"No changed golden from shard(s) {', '.join(map(str, quiet))}: "
            "nothing to regenerate there, or the shard did not finish (the witness step tells which)."
        )
    if not changed:
        text = (
            f"No shard uploaded a changed golden: the `e2e-snapshots` artifact is the committed {SNAPSHOTS} tree "
            "(nothing to regenerate, or no shard finished: the witness step tells which)."
        )
        return text, "## Regenerated goldens (`e2e-snapshots`)\n\n" + text + "\n"
    log = [f"{len(changed)} regenerated file(s) overlaid on the committed {SNAPSHOTS} tree:"]
    log += [f"  shard {shard}  {kind:<8}  {rel}" for rel, shard, kind in changed]
    md = [
        "## Regenerated goldens (`e2e-snapshots`)",
        "",
        f"{len(changed)} file(s) overlaid on the committed `{SNAPSHOTS}` tree:",
        "",
        "| shard | change | file |",
        "|---|---|---|",
    ]
    md += [f"| {shard} | {kind} | `{rel}` |" for rel, shard, kind in changed]
    if quiet_note:
        log.append(quiet_note)
        md += ["", quiet_note]
    return "\n".join(log), "\n".join(md) + "\n"


def self_test():
    def put(path, data):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)

    def get(path):
        with open(path, "rb") as f:
            return f.read()

    def raises(fn, needle):
        try:
            fn()
        except MergeError as e:
            assert needle in str(e), (needle, str(e))
            return
        raise AssertionError(f"expected a MergeError mentioning {needle!r}")

    # The second field of the rename entry is the original path, not an entry.
    raw = b" M a/b c.png\0?? a/n\nw.png\0!! a/_preview/p.png\0R  a/to.png\0a/from.png\0 D a/gone.png\0"
    assert parse_status(raw) == [
        (" M", "a/b c.png"),
        ("??", "a/n\nw.png"),
        ("!!", "a/_preview/p.png"),
        ("R ", "a/to.png"),
        (" D", "a/gone.png"),
    ], parse_status(raw)
    raises(lambda: parse_status(b"garbage\0"), "unexpected")

    with tempfile.TemporaryDirectory() as tmp:
        root = os.path.join(tmp, "root")
        shards = os.path.join(tmp, "shards")
        put(os.path.join(root, SNAPSHOTS, "a.spec.ts", "kept.png"), b"committed")
        put(os.path.join(root, SNAPSHOTS, "a.spec.ts", "front.png"), b"committed")

        # No artifact at all (the directory was never created): nothing changes.
        assert merge(shards, root, 6) == []
        assert "committed" in report([], 6)[0]

        put(os.path.join(shards, "e2e-snapshots-shard-5", SNAPSHOTS, "a.spec.ts", "front.png"), b"shard5")
        put(os.path.join(shards, "e2e-snapshots-shard-2", SNAPSHOTS, "_preview", "p.png"), b"shard2")
        changed = merge(shards, root, 6)
        assert changed == [
            (f"{SNAPSHOTS}/_preview/p.png", 2, "new"),
            (f"{SNAPSHOTS}/a.spec.ts/front.png", 5, "modified"),
        ], changed
        assert get(os.path.join(root, SNAPSHOTS, "a.spec.ts", "front.png")) == b"shard5"
        assert get(os.path.join(root, SNAPSHOTS, "a.spec.ts", "kept.png")) == b"committed"
        log, md = report(changed, 6)
        assert "shard 5  modified" in log and "| 2 | new |" in md and "1, 3, 4, 6" in md, (log, md)

        # The same path from two shards fails and copies NOTHING, the other file included.
        put(os.path.join(root, SNAPSHOTS, "a.spec.ts", "front.png"), b"committed")
        put(os.path.join(shards, "e2e-snapshots-shard-3", SNAPSHOTS, "a.spec.ts", "front.png"), b"shard3")
        put(os.path.join(shards, "e2e-snapshots-shard-3", SNAPSHOTS, "a.spec.ts", "other.png"), b"shard3")
        raises(lambda: merge(shards, root, 6), "a.spec.ts/front.png: shards 3, 5")
        assert get(os.path.join(root, SNAPSHOTS, "a.spec.ts", "front.png")) == b"committed"
        assert not os.path.exists(os.path.join(root, SNAPSHOTS, "a.spec.ts", "other.png"))
        shutil.rmtree(os.path.join(shards, "e2e-snapshots-shard-3"))

        # Anything that is not a shard directory, or a file outside the snapshot tree, is refused.
        raises(lambda: merge(shards, root, 4), "e2e-snapshots-shard-1..4")
        put(os.path.join(shards, "e2e-snapshots-shard-1", "tests", "e2e", "helpers.ts"), b"x")
        raises(lambda: merge(shards, root, 6), "not under")
        shutil.rmtree(os.path.join(shards, "e2e-snapshots-shard-1"))
        put(os.path.join(shards, "tests", "e2e", "__snapshots__", "flat.png"), b"x")
        raises(lambda: merge(shards, root, 6), "expected only directories")

    # collect -> merge round trip on a real checkout: what one shard's run
    # changed (a modified golden, a new one, an ignored preview) lands in a
    # second checkout; an untouched golden and a file outside the tree do not travel.
    with tempfile.TemporaryDirectory() as tmp:
        repo = os.path.join(tmp, "repo")
        put(os.path.join(repo, "tests", "e2e", ".gitignore"), b"__snapshots__/_preview/\n")
        put(os.path.join(repo, SNAPSHOTS, "a.spec.ts", "front.png"), b"committed")
        put(os.path.join(repo, SNAPSHOTS, "a.spec.ts", "kept.png"), b"committed")
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]
        for cmd in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "goldens"]):
            subprocess.run(git + cmd, check=True)
        verdict = os.path.join(tmp, "verdict")
        shutil.copytree(repo, verdict)
        put(os.path.join(repo, SNAPSHOTS, "a.spec.ts", "front.png"), b"regenerated")
        put(os.path.join(repo, SNAPSHOTS, "a.spec.ts", "new one.png"), b"new")
        put(os.path.join(repo, SNAPSHOTS, "_preview", "p.png"), b"preview")
        put(os.path.join(repo, "tests", "e2e", "playwright-output.log"), b"log")
        out = os.path.join(tmp, "out")
        assert collect(repo, out, 5) == 3
        changed = merge(out, verdict, 6)
        assert changed == [
            (f"{SNAPSHOTS}/_preview/p.png", 5, "new"),
            (f"{SNAPSHOTS}/a.spec.ts/front.png", 5, "modified"),
            (f"{SNAPSHOTS}/a.spec.ts/new one.png", 5, "new"),
        ], changed
        assert get(os.path.join(verdict, SNAPSHOTS, "a.spec.ts", "front.png")) == b"regenerated"
    print("e2e-snapshots-merge self-test: ok")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    sub = ap.add_subparsers(dest="cmd")
    c = sub.add_parser("collect")
    c.add_argument("--shard", type=int, required=True)
    c.add_argument("--out", required=True)
    c.add_argument("--root", default=".")
    m = sub.add_parser("merge")
    m.add_argument("shards_dir")
    m.add_argument("--parts", type=int, required=True)
    m.add_argument("--root", default=".")
    m.add_argument("--summary")
    args = ap.parse_args()
    try:
        if args.self_test:
            self_test()
        elif args.cmd == "collect":
            collect(args.root, args.out, args.shard)
        elif args.cmd is None:
            ap.error("one of collect, merge or --self-test is required")
        else:
            changed = merge(args.shards_dir, args.root, args.parts)
            log, md = report(changed, args.parts)
            print(log)
            if args.summary:
                with open(args.summary, "a", encoding="utf-8") as f:
                    f.write(md)
    except MergeError as e:
        print(f"::error::e2e-snapshots-merge: {e}".replace("\n", "%0A"))
        print(f"e2e-snapshots-merge: {e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
