#!/usr/bin/env python3
"""Every `[[profile.*.overrides]]` filter in .config/nextest.toml must match at
least one test.

PF-C1 renamed three test binaries into one and the lance-heavy override
(`test-group = 'lance-heavy'`, max-threads = 1) silently stopped applying
because its filter matched NOTHING: no failure, just a serialization the CI
timeout depended on, gone. This asks nextest itself (`cargo nextest list -E`)
and fails on a filter with zero matches.

Needs the test binaries built, so it runs in workspace-test right after the
nextest run (the build is cached there), not in the compile-free supply-chain
job. Extra args after `--` are passed to `cargo nextest list` (the workspace
exclusions, and a leg's target flags).

workspace-test runs as matrix legs (ci/nextest-legs.toml) and each leg builds
only its own test binaries, so a filter legitimately matches nothing in most
legs (`binary(memo)` exists in one). "Matches at least one test" is therefore
a property of the SUM over the legs.

A leg also compiles the tests/ files of a bundled crate that can be modules as
one generated binary (ci/nextest-legs.toml, BUNDLE), so a test id there is
`kb-server::ci_bundle <file>::<name>`, not `kb-server::<file> <name>`. The
counts are of the ids the leg really ran: the list args carry the leg's own
target flags, `--test ci_bundle` included. A filter that only matches the
per-file form of a bundled test counts 0 in every leg and fails the merge.
scripts/ci/nextest-legs.py keeps a target that a `binary()` predicate names
out of the bundle, so such a filter keeps its meaning.

The three modes:

  nextest-overrides-check.py -- <list args>
      one runner sees every binary: count, fail on a zero.
  nextest-overrides-check.py --counts-out FILE -- <list args>
      a leg: write its counts as JSON [{"profile", "filter", "count"}, ...] to
      FILE and exit 0 even on a zero.
  nextest-overrides-check.py --merge DIR --parts N
      the witness job: read every `overrides.json` under DIR (one per leg's
      artifact), sum per filter, fail on a zero sum. Exactly N parts, each
      listing exactly the filters of .config/nextest.toml: a leg that did not
      report, or counted another config, proves nothing.
"""
import argparse
import json
import os
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:
    sys.exit("needs python >= 3.11")


def filters(path=".config/nextest.toml"):
    with open(path, "rb") as fh:
        cfg = tomllib.load(fh)
    out = []
    for pname, prof in (cfg.get("profile") or {}).items():
        for ov in prof.get("overrides", []) or []:
            if "filter" in ov:
                out.append((pname, ov["filter"]))
    return out


def count_matches(expr, extra):
    cmd = ["cargo", "nextest", "list", "--locked", "--message-format", "json", "-E", expr, *extra]
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        sys.exit(f"`{' '.join(cmd)}` failed ({res.returncode}):\n{res.stderr[-2000:]}")
    # the JSON document is the last non-empty stdout line group; parse the whole stdout
    data = json.loads(res.stdout)
    n = 0
    for suite in (data.get("rust-suites") or {}).values():
        for tc in (suite.get("testcases") or {}).values():
            fm = (tc.get("filter-match") or {}).get("status")
            if fm == "matches":
                n += 1
    return n


def nothing(prof, expr):
    print(f"NEXTEST OVERRIDE MATCHES NOTHING: profile.{prof} filter {expr!r} (a renamed binary or test silently dropped the override)", file=sys.stderr)


def merge(fs, root, parts):
    """Sum the legs' counts; 1 when a filter matches nothing over all legs or the parts are not exactly the legs."""

    def incomplete(msg):
        print(f"NEXTEST OVERRIDE MATCHES NOTHING: cannot be ruled out -- {msg}", file=sys.stderr)
        return 1

    files = sorted(os.path.join(d, name) for d, _, names in os.walk(root) for name in names if name == "overrides.json")
    if parts < 1 or len(files) != parts:
        return incomplete(f"expected {parts} overrides.json part(s) under {root} (at least 1), found {len(files)}: {files} (a leg that did not report proves nothing)")
    sums = dict.fromkeys(fs, 0)
    for path in files:
        try:
            with open(path, encoding="utf-8") as fh:
                rows = json.load(fh)
            got = [(r["profile"], r["filter"]) for r in rows]
            counts = [r["count"] for r in rows]
        except (json.JSONDecodeError, TypeError, KeyError) as exc:
            return incomplete(f"{path} is not a --counts-out file ({exc!r})")
        if sorted(got) != sorted(fs) or not all(type(n) is int and n >= 0 for n in counts):
            return incomplete(f"{path} counts the filters {sorted(got)}, .config/nextest.toml has {sorted(fs)} (the leg ran with another config)")
        for key, n in zip(got, counts):
            sums[key] += n
    bad = 0
    for (prof, expr), n in sums.items():
        print(f"profile.{prof}: filter {expr!r} matches {n} test(s) over {parts} leg(s)")
        if n == 0:
            nothing(prof, expr)
            bad += 1
    return 1 if bad else 0


def main():
    argv = sys.argv[1:]
    extra = []
    if "--" in argv:
        argv, extra = argv[:argv.index("--")], argv[argv.index("--") + 1:]
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--counts-out", metavar="FILE")
    ap.add_argument("--merge", metavar="DIR")
    ap.add_argument("--parts", type=int, metavar="N")
    a = ap.parse_args(argv)
    if (a.merge is None) != (a.parts is None):
        ap.error("--merge DIR and --parts N go together")
    if a.merge is not None and (a.counts_out or extra):
        ap.error("--merge reads the legs' files; it takes no --counts-out and no `cargo nextest list` args")
    fs = filters()
    if not fs:
        sys.exit("no [[profile.*.overrides]] filters found -- this check would be vacuous")
    if a.merge is not None:
        return merge(fs, a.merge, a.parts)
    bad = 0
    rows = []
    for prof, expr in fs:
        n = count_matches(expr, extra)
        print(f"profile.{prof}: filter {expr!r} matches {n} test(s)")
        rows.append({"profile": prof, "filter": expr, "count": n})
        if n == 0 and not a.counts_out:
            nothing(prof, expr)
            bad += 1
    if a.counts_out:
        os.makedirs(os.path.dirname(os.path.abspath(a.counts_out)), exist_ok=True)
        with open(a.counts_out, "w", encoding="utf-8") as fh:
            json.dump(rows, fh, indent=1)
            fh.write("\n")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
