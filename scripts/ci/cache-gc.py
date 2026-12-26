#!/usr/bin/env python3
"""Deletes the Rust caches of `main` that a newer one replaced.

A repository has 10 GB of Actions cache. One generation of ci.yml's Rust
families (the `shared-key`s) takes most of it, and every change of Cargo.lock
or of the toolchain writes a second one beside it. GitHub then evicts whatever
was used least recently, which can be the NEW entry of a lane that ran an hour
ago; that lane compiles from scratch in every pull request until main saves it
again (build-fast: 413 s warm, 1700 s cold).

So a run of main that writes a new generation is followed while it runs, and an
old entry goes within 20 seconds of its replacement. Waiting for the end of the
run was too late: on 2026-12-25 the new `code` entry was evicted 25 minutes
after it was saved, and code-test took 24 minutes longer in each pull request.
A minute was too late as well, with 9.4 GB in use: the new `fast` entry went
that night when `workspace` was saved. prune-target.py makes the entries smaller.

An entry is deleted only when all of this holds:
  - its ref is refs/heads/main (pull requests save no Rust cache);
  - its key is Swatinem/rust-cache's `v0-rust-<family>-<OS>-<arch>-<env>-<lock>`;
  - the same family, OS and arch has an entry created later.
The newest entry of a family is never deleted. A branch with the older
Cargo.lock loses its exact key and falls back to the newer entry by prefix.

usage: cache-gc.py [--dry-run]    needs GH_TOKEN (actions: write) and GITHUB_REPOSITORY
       cache-gc.py --follow RUN   the same, again and again until that `ci` run
                                  of main ends; at once when it writes no new
                                  generation
       cache-gc.py --self-test
"""
import json
import os
import re
import subprocess
import sys
import time

MAIN = "refs/heads/main"
KEY = re.compile(r"^v0-rust-(?P<family>.+)-(?P<os>[A-Za-z]+)-(?P<arch>[a-z0-9_]+)-[0-9a-f]{8}-[0-9a-f]{8}$")

# What rust-cache reads for the last part of the key, and the toolchain.
INPUTS = re.compile(r"(^|/)(Cargo\.(lock|toml)|rust-toolchain(\.toml)?)$")
FOLLOW_EVERY = 20


def new_generation(files):
    """Whether a push that changes these files gives the caches new names."""
    return any(INPUTS.search(name) for name in files)


def superseded(entries):
    """The entries a newer one of the same family replaced, oldest first."""
    families = {}
    for entry in entries:
        match = KEY.match(entry["key"])
        if entry["ref"] == MAIN and match:
            families.setdefault(match.group("family", "os", "arch"), []).append(entry)
    old = []
    for group in families.values():
        # The id breaks a tie in time: ids only grow.
        group.sort(key=lambda e: (e["created_at"], e["id"]))
        old += group[:-1]
    return sorted(old, key=lambda e: (e["created_at"], e["id"]))


def gh(*args):
    return subprocess.run(["gh", "api", *args], check=True, stdout=subprocess.PIPE, text=True).stdout


def fetch(repo):
    pages = json.loads(gh("--paginate", "--slurp", f"repos/{repo}/actions/caches?per_page=100"))
    return [entry for page in pages for entry in page["actions_caches"]]


def changed_since_last_run(repo, run):
    """The files that differ from the last finished `ci` run of main."""
    query = "branch=main&event=push&status=completed&per_page=1"
    last = json.loads(gh(f"repos/{repo}/actions/workflows/ci.yml/runs?{query}"))["workflow_runs"]
    if not last:
        return []
    span = f"{last[0]['head_sha']}...{run['head_sha']}"
    return [f["filename"] for f in json.loads(gh(f"repos/{repo}/compare/{span}"))["files"]]


def follow(repo, ident):
    run = json.loads(gh(f"repos/{repo}/actions/runs/{ident}"))
    if not new_generation(changed_since_last_run(repo, run)):
        print("cache-gc: this run keeps the names of the caches")
        return 0
    while run["status"] != "completed":
        time.sleep(FOLLOW_EVERY)
        try:
            collect(repo, dry_run=False)
            run = json.loads(gh(f"repos/{repo}/actions/runs/{ident}"))
        except subprocess.CalledProcessError as error:
            print(f"cache-gc: {error}; trying again")
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    following = len(argv) == 2 and argv[0] == "--follow"
    if argv not in ([], ["--dry-run"]) and not following:
        print(__doc__, file=sys.stderr)
        return 2
    repo = os.environ["GITHUB_REPOSITORY"]
    if following:
        return follow(repo, argv[1])
    collect(repo, dry_run=bool(argv))
    return 0


def collect(repo, dry_run):
    entries = fetch(repo)
    old = superseded(entries)
    total = sum(e["size_in_bytes"] for e in entries)
    freed = sum(e["size_in_bytes"] for e in old)
    print(f"cache-gc: {len(entries)} entries, {total / 1e9:.2f} GB; {len(old)} superseded, {freed / 1e9:.2f} GB")
    for entry in old:
        print(f"  {'would delete' if dry_run else 'delete'} {entry['key']} ({entry['size_in_bytes'] / 1e6:.0f} MB, {entry['created_at']})")
        if not dry_run:
            gh("--method", "DELETE", f"repos/{repo}/actions/caches/{entry['id']}")


def self_test():
    def entry(ident, family, day, ref=MAIN, key=None, env="3362e5d9", lock=None):
        lock = lock or f"{ident:08x}"
        return {"id": ident, "ref": ref, "created_at": f"2026-12-{day:02d}T00:00:00Z", "size_in_bytes": 1,
                "key": key or f"v0-rust-{family}-Linux-x64-{env}-{lock}"}

    cases = [
        ("a single entry stays", [entry(1, "fast", 1)], []),
        ("the older of two goes", [entry(2, "fast", 2), entry(1, "fast", 1)], [1]),
        ("three generations keep the newest", [entry(1, "fast", 1), entry(3, "fast", 3), entry(2, "fast", 2)], [1, 2]),
        ("a new toolchain replaces the old one", [entry(1, "fast", 1), entry(2, "fast", 2, env="aaaaaaaa")], [1]),
        ("families do not mix: a name that extends another", [entry(1, "workspace", 1), entry(2, "workspace-lint", 2)], []),
        ("another arch is another family",
         [entry(1, "fast", 1), entry(2, "fast", 2, key="v0-rust-fast-Linux-arm64-3362e5d9-00000002")], []),
        ("a pull request's entry neither goes nor replaces main's",
         [entry(1, "fast", 1), entry(2, "fast", 2, ref="refs/pull/7/merge")], []),
        ("other caches are not ours",
         [entry(1, "", 1, key="playwright-Linux-1.64.1"), entry(2, "", 2, key="playwright-Linux-1.65.0"),
          entry(3, "", 3, key="tmux-3.7c-0168a1a86a76915f-Linux-ubuntu26")], []),
        ("equal times: the higher id is the newer", [entry(8, "fast", 1), entry(9, "fast", 1)], [8]),
        ("nothing cached", [], []),
    ]
    failed = 0
    for name, entries, want in cases:
        got = [e["id"] for e in superseded(entries)]
        if got != want:
            failed += 1
            print(f"not ok: {name}: deletes {got}, expected {want}")
    pushes = [
        ("a new dependency", ["Cargo.lock", "crates/kb-core/src/lib.rs"], True),
        ("a crate's own manifest", ["crates/kb-core/Cargo.toml"], True),
        ("a new compiler", ["rust-toolchain.toml"], True),
        ("sources and other locks", ["crates/kb-core/src/lib.rs", "web/package-lock.json", "docs/Cargo.toml.md"], False),
        ("nothing", [], False),
    ]
    for name, files, want in pushes:
        if new_generation(files) != want:
            failed += 1
            print(f"not ok: {name}: a new generation {not want}, expected {want}")
    total = len(cases) + len(pushes)
    print(f"cache-gc self-test: {total - failed} of {total} cases ok")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
