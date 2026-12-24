#!/usr/bin/env python3
"""Regenerated Playwright goldens of the sharded `e2e` and `code-e2e` lanes
(ci.yml, `update_snapshots` dispatch): each shard hands over only what it
changed, the verdict job overlays the shards on the committed tree.

Why not upload each shard's whole `__snapshots__` and overlay the trees: every
shard's checkout holds the WHOLE committed tree, so a tree from shard A carries
the stale committed copy of a golden shard B has just regenerated, and whichever
tree is copied last wins.

`--suite code-e2e` (default `e2e`) selects the kb-code suite: its trees are
web-code/e2e/__snapshots__ and web-code/e2e/visual, and `code-e2e-snapshots`
replaces `e2e-snapshots` in the names below.

  collect --shard K --out DIR [--suite NAME] [--root DIR]
      (after a shard's Playwright run; e2e-pair.py calls it) copy every file under
      tests/e2e/__snapshots__ that differs from the checkout to
      DIR/e2e-snapshots-shard-<K>/<repo-relative path>. Untracked and
      git-ignored files count: the reviewer previews under
      __snapshots__/_preview/ are ignored on purpose and still belong in the
      artifact. The shard's name is part of the uploaded content because
      actions/download-artifact extracts a lone matching artifact straight
      into its `path` and several into a directory each: the artifact's name
      cannot be relied on to survive the download.
  merge SHARDS_DIR --parts N [--suite NAME] [--root DIR] [--summary FILE]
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
# suite -> (artifact name, the committed trees its goldens live in)
SUITES = {
    "e2e": ("e2e-snapshots", (SNAPSHOTS,)),
    "code-e2e": ("code-e2e-snapshots", ("web-code/e2e/__snapshots__", "web-code/e2e/visual")),
}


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


def collect(root, out, shard, suite="e2e"):
    artifact, trees = SUITES[suite]
    out = os.path.join(out, f"{artifact}-shard-{shard}")
    raw = subprocess.run(
        ["git", "-C", root, "status", "--porcelain", "-z", "--untracked-files=all", "--ignored", "--", *trees],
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
    print(f"{copied} changed file(s) under {' and '.join(trees)} copied to {out}")
    return copied


def restore(root, suite="e2e"):
    """Back to the committed trees, for the next shard that runs in this checkout."""
    trees = SUITES[suite][1]
    subprocess.run(["git", "-C", root, "checkout", "-q", "--", *trees], check=True)
    subprocess.run(["git", "-C", root, "clean", "-fdxq", "--", *trees], check=True)


def shard_files(shards_dir, parts, suite):
    """{repo-relative path: [(shard, absolute source)]} over every shard directory."""
    artifact, trees = SUITES[suite]
    found = {}
    if not os.path.isdir(shards_dir):
        return found
    for name in sorted(os.listdir(shards_dir)):
        m = re.fullmatch(rf"{artifact}-shard-([1-9][0-9]*)", name)
        top = os.path.join(shards_dir, name)
        if not m or not os.path.isdir(top) or int(m.group(1)) > parts:
            raise MergeError(f"{top}: expected only directories {artifact}-shard-1..{parts} here")
        shard = int(m.group(1))
        for dirpath, _dirs, files in os.walk(top):
            for f in files:
                src = os.path.join(dirpath, f)
                rel = os.path.relpath(src, top).replace(os.sep, "/")
                if not rel.startswith(tuple(tree + "/" for tree in trees)):
                    raise MergeError(f"shard {shard} uploaded {rel!r}, which is not under {'/ or '.join(trees)}/")
                found.setdefault(rel, []).append((shard, src))
    return found


def merge(shards_dir, root, parts, suite="e2e"):
    """Overlay the shards on `root`; returns [(path, shard, 'new'|'modified')] sorted by path."""
    found = shard_files(shards_dir, parts, suite)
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


def report(changed, parts, suite="e2e"):
    """(log text, job-summary markdown) for a finished merge."""
    artifact, trees = SUITES[suite]
    where = " and ".join(trees)
    quiet = sorted(set(range(1, parts + 1)) - {shard for _, shard, _ in changed})
    quiet_note = ""
    if quiet and changed:
        quiet_note = (
            f"No changed golden from shard(s) {', '.join(map(str, quiet))}: "
            "nothing to regenerate there, or the shard did not finish (the witness step tells which)."
        )
    if not changed:
        text = (
            f"No shard uploaded a changed golden: the `{artifact}` artifact is the committed {where} tree "
            "(nothing to regenerate, or no shard finished: the witness step tells which)."
        )
        return text, f"## Regenerated goldens (`{artifact}`)\n\n" + text + "\n"
    log = [f"{len(changed)} regenerated file(s) overlaid on the committed {where} tree:"]
    log += [f"  shard {shard}  {kind:<8}  {rel}" for rel, shard, kind in changed]
    md = [
        f"## Regenerated goldens (`{artifact}`)",
        "",
        f"{len(changed)} file(s) overlaid on the committed `{where}` tree:",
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
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false",
               # background maintenance would write to .git while copytree reads it
               "-c", "maintenance.auto=false"]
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

        # The kb-code suite: both of its trees travel, under its own artifact
        # name, and neither suite takes the other's files or directories.
        artifact, (aria, visual) = SUITES["code-e2e"]
        put(os.path.join(repo, aria, "regions.spec.ts", "home.aria.yml"), b"- main")
        put(os.path.join(repo, visual, "home-chromium.png"), b"picture")
        code_out = os.path.join(tmp, "code-out")
        assert collect(repo, code_out, 2, "code-e2e") == 2
        assert os.listdir(code_out) == [f"{artifact}-shard-2"]
        # After `restore` the next shard in this checkout has nothing to hand over.
        restore(repo)
        assert get(os.path.join(repo, SNAPSHOTS, "a.spec.ts", "front.png")) == b"committed"
        assert collect(repo, os.path.join(tmp, "next"), 6) == 0
        changed = merge(code_out, verdict, 2, "code-e2e")
        assert changed == [(f"{aria}/regions.spec.ts/home.aria.yml", 2, "new"), (f"{visual}/home-chromium.png", 2, "new")], changed
        log, md = report(changed, 2, "code-e2e")
        assert visual in log and f"`{artifact}`" in md and "shard(s) 1:" in md, (log, md)
        raises(lambda: merge(code_out, verdict, 2), "only directories e2e-snapshots-shard-1..2")
        raises(lambda: merge(out, verdict, 6, "code-e2e"), f"only directories {artifact}-shard-1..6")
        put(os.path.join(code_out, f"{artifact}-shard-1", SNAPSHOTS, "a.spec.ts", "front.png"), b"x")
        raises(lambda: merge(code_out, verdict, 2, "code-e2e"), "not under")
    print("e2e-snapshots-merge self-test: ok")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    sub = ap.add_subparsers(dest="cmd")
    c = sub.add_parser("collect")
    c.add_argument("--shard", type=int, required=True)
    c.add_argument("--out", required=True)
    c.add_argument("--suite", choices=SUITES, default="e2e")
    c.add_argument("--root", default=".")
    m = sub.add_parser("merge")
    m.add_argument("shards_dir")
    m.add_argument("--parts", type=int, required=True)
    m.add_argument("--suite", choices=SUITES, default="e2e")
    m.add_argument("--root", default=".")
    m.add_argument("--summary")
    args = ap.parse_args()
    try:
        if args.self_test:
            self_test()
        elif args.cmd == "collect":
            collect(args.root, args.out, args.shard, args.suite)
        elif args.cmd is None:
            ap.error("one of collect, merge or --self-test is required")
        else:
            changed = merge(args.shards_dir, args.root, args.parts, args.suite)
            log, md = report(changed, args.parts, args.suite)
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
