#!/usr/bin/env python3
"""Decide a test lane from its machine-readable REPORT, not its exit code.

A process exit code is exactly what `| tee`, an empty filter, a harness that
never started, or a skipped suite can fake (the e2e job once exited 0 with
23-24 failing specs). This script reads the report the test tool itself wrote
and requires, for the lane to count as green:

  * failed == 0 (nothing unexpected, no suite-level error);
  * executed >= the committed floor in ci/test-floors.toml, so a lane that
    "passes" because half its tests silently stopped running goes red.

Flaky (passed only after a retry) is reported separately and is NOT a failure
-- unless `--prev PREV_REPORT --fail-repeat-flaky` finds the SAME test flaky
in the previous report too (hosted-runner load loses a different spec each
run; a repeat name is a real bug).

Usage:
  witness.py <kind> <report-or-dir> --lane NAME [--parts N] [--merged-out FILE]
             [--floors ci/test-floors.toml] [--only-if true|false|...]
             [--prev REPORT --fail-repeat-flaky]
kind: playwright | vitest | nextest-junit | junit (any JUnit XML, e.g. bun test --reporter=junit)

`--parts N`: the lane ran as N shards/legs on N runners. <report-or-dir> is
then a DIRECTORY and the parts are every `*.json` (playwright) or `*.xml`
(junit kinds) file found recursively under it. There must be exactly N of
them -- a missing part proves nothing, so the count is checked before any part
is read. Playwright parts must be shards 1..N of N (`config.shard`; an
unsharded report is accepted only as the single part of N == 1). JUnit parts
must each hold at least one <testcase> and no `classname::name` may appear in
two parts (overlapping legs double-count and can hide a missing leg). The
verdict is taken on the sum: executed/failed/skipped added, flaky united.
vitest has no multi-part form.

`--merged-out FILE` (playwright with --parts; ignored without --parts): also
write the parts as ONE Playwright-shaped report (stats summed, suites and
errors concatenated). It is written before the verdict, so a red run still
leaves the report the next run's `--prev` reads; `--prev` always takes a
single file, unsharded or merged.

`--only-if V`: the lane's own path-filter output (steps.changes.outputs.run).
Anything but "true" means the lane legitimately did not run -> exit 0 and say
so (a skipped lane is not "0 of N tests").

Floors only move DOWN with a PR that says why (deleting tests is legitimate
but must be visible). When executed is well above the floor the script prints
the suggested new floor, so raising it is a one-line PR.
Stdlib only (python >= 3.11 for tomllib).
"""
import argparse
import json
import os
import sys
import xml.etree.ElementTree as ET

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover
    sys.exit("witness.py needs python >= 3.11 (tomllib)")


def die(msg):
    print(f"WITNESS FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def load_json(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except FileNotFoundError:
        die(f"report {path} does not exist -- the lane did not write one, so nothing is proven")
    except json.JSONDecodeError as exc:
        die(f"report {path} is not valid JSON ({exc})")


def load_xml(path):
    try:
        return ET.parse(path).getroot()
    except FileNotFoundError:
        die(f"report {path} does not exist -- the lane did not write one, so nothing is proven")
    except ET.ParseError as exc:
        die(f"report {path} is not valid XML ({exc})")


def playwright(path):
    return playwright_report(load_json(path), path)


def playwright_report(rep, path):
    stats = rep.get("stats") if isinstance(rep, dict) else None
    if not isinstance(stats, dict):
        die(f"{path}: no `stats` object -- not a Playwright JSON report")
    flaky_ids, bad = [], []

    def walk(suite, trail):
        trail = trail + ([suite["title"]] if suite.get("title") else [])
        for spec in suite.get("specs", []):
            for test in spec.get("tests", []):
                ident = " > ".join(trail + [spec.get("title", "?")]) + f" [{test.get('projectName', '')}]"
                st = test.get("status")
                if st == "flaky":
                    flaky_ids.append(ident)
                elif st not in ("expected", "skipped"):
                    bad.append(f"{ident}: {st}")
        for sub in suite.get("suites", []):
            walk(sub, trail)

    for top in rep.get("suites", []):
        walk(top, [])
    errors = rep.get("errors") or []
    failed = int(stats.get("unexpected", 0)) + len(errors)
    for b in bad:
        print(f"  not-green test: {b}", file=sys.stderr)
    for e in errors:
        print(f"  suite-level error: {str(e.get('message', e))[:300]}", file=sys.stderr)
    # a test whose status is neither expected/skipped/flaky is a failure even if
    # `stats` somehow undercounts it
    failed = max(failed, len(bad) + len(errors))
    executed = int(stats.get("expected", 0)) + int(stats.get("flaky", 0))
    return dict(executed=executed, failed=failed, flaky=sorted(set(flaky_ids)),
                skipped=int(stats.get("skipped", 0)))


def vitest(path):
    rep = load_json(path)
    for k in ("numPassedTests", "numFailedTests", "numTotalTests"):
        if k not in rep:
            die(f"{path}: missing `{k}` -- not a vitest JSON report")
    failed = int(rep["numFailedTests"]) + int(rep.get("numFailedTestSuites", 0))
    if rep.get("success") is False and failed == 0:
        failed = 1
    return dict(executed=int(rep["numPassedTests"]), failed=failed, flaky=[],
                skipped=int(rep.get("numPendingTests", 0)) + int(rep.get("numTodoTests", 0)))


def nextest_junit(path):
    return junit_report(load_xml(path))


def junit_ident(case):
    return f"{case.get('classname', '')}::{case.get('name', '')}"


def junit_report(root):
    executed = failed = skipped = 0
    flaky = []
    for case in root.iter("testcase"):
        name = junit_ident(case)
        if case.find("skipped") is not None:
            skipped += 1
            continue
        if case.find("failure") is not None or case.find("error") is not None:
            failed += 1
            continue
        if case.find("flakyFailure") is not None or case.find("flakyError") is not None:
            flaky.append(name)
        executed += 1
    return dict(executed=executed, failed=failed, flaky=sorted(set(flaky)), skipped=skipped)


KINDS = {"playwright": playwright, "vitest": vitest, "nextest-junit": nextest_junit, "junit": nextest_junit}
# kinds that can be witnessed from N part reports, and the suffix their parts carry
PART_SUFFIX = {"playwright": ".json", "nextest-junit": ".xml", "junit": ".xml"}


def part_files(root, suffix, parts):
    if not os.path.isdir(root):
        die(f"{root} is not a directory -- with --parts the part reports are searched under a directory")
    found = sorted(p for d, _, names in os.walk(root) for n in names
                   if n.endswith(suffix) and os.path.isfile(p := os.path.join(d, n)))
    if len(found) != parts:
        die(f"{root}: expected {parts} part report(s) (*{suffix}), found {len(found)}"
            f"{': ' + ', '.join(found) if found else ''} -- a missing part proves nothing")
    return found


def merge(results):
    return dict(executed=sum(r["executed"] for r in results), failed=sum(r["failed"] for r in results),
                flaky=sorted(set().union(*(r["flaky"] for r in results))),
                skipped=sum(r["skipped"] for r in results))


def shard_index(rep, path, total):
    cfg = rep.get("config")
    shard = cfg.get("shard") if isinstance(cfg, dict) else None
    if shard is None:
        if total == 1:
            return 1
        die(f"{path}: no `config.shard` -- an unsharded report cannot be one of {total} parts")
    if not isinstance(shard, dict):
        die(f"{path}: `config.shard` is {shard!r}, not a {{current, total}} object")
    cur, tot = shard.get("current"), shard.get("total")
    if type(tot) is not int or tot != total:
        die(f"{path}: `config.shard.total` is {tot!r}, but --parts says {total}")
    if type(cur) is not int or not 1 <= cur <= total:
        die(f"{path}: `config.shard.current` is {cur!r}, not a shard of 1..{total}")
    return cur


def playwright_parts(paths, merged_out):
    total = len(paths)
    shards = {}
    for path in paths:
        rep = load_json(path)
        res = playwright_report(rep, path)
        cur = shard_index(rep, path, total)
        if cur in shards:
            die(f"shard {cur}/{total} reported twice ({shards[cur][0]} and {path}) -- another shard is missing")
        shards[cur] = (path, rep, res)
    # `total` distinct indices within 1..total: every shard is present. Shard
    # order keeps the merged report independent of the artifact directory names.
    ordered = [shards[k] for k in sorted(shards)]
    if merged_out:
        merged = {
            "stats": {k: sum(int(rep["stats"].get(k, 0)) for _, rep, _ in ordered)
                      for k in ("expected", "unexpected", "flaky", "skipped")},
            "suites": [s for _, rep, _ in ordered for s in rep.get("suites", [])],
            "errors": [e for _, rep, _ in ordered for e in rep.get("errors") or []],
        }
        try:
            os.makedirs(os.path.dirname(os.path.abspath(merged_out)), exist_ok=True)
            with open(merged_out, "w", encoding="utf-8") as fh:
                json.dump(merged, fh)
        except OSError as exc:
            die(f"cannot write the merged report {merged_out} ({exc})")
    return merge([res for _, _, res in ordered])


def junit_parts(paths):
    owner, twice, results = {}, [], []
    for path in paths:
        root = load_xml(path)
        idents = {junit_ident(case) for case in root.iter("testcase")}
        if not idents:
            die(f"part {path} contains no <testcase> -- a leg that ran nothing proves nothing")
        for ident in sorted(idents):
            if ident in owner:
                twice.append(f"{ident} ({owner[ident]} and {path})")
            else:
                owner[ident] = path
        results.append(junit_report(root))
    if twice:
        more = f"; ... {len(twice) - 10} more" if len(twice) > 10 else ""
        die(f"{len(twice)} test(s) reported by two parts -- overlapping legs double-count and can hide "
            f"a missing leg: " + "; ".join(twice[:10]) + more)
    return merge(results)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("kind", choices=sorted(KINDS))
    ap.add_argument("report", metavar="report-or-dir")
    ap.add_argument("--lane", required=True)
    ap.add_argument("--parts", type=int, default=None)
    ap.add_argument("--merged-out", default=None)
    ap.add_argument("--floors", default="ci/test-floors.toml")
    ap.add_argument("--only-if", default=None)
    ap.add_argument("--prev", default=None)
    ap.add_argument("--fail-repeat-flaky", action="store_true")
    args = ap.parse_args(argv)

    summary = os.environ.get("GITHUB_STEP_SUMMARY")

    def say(line):
        print(line)
        if summary:
            with open(summary, "a", encoding="utf-8") as fh:
                fh.write(line + "\n")

    if args.only_if is not None and args.only_if != "true":
        say(f"### witness `{args.lane}`: lane skipped by its path filter (only-if={args.only_if!r}); nothing to prove")
        return 0

    if args.parts is not None:
        if args.kind not in PART_SUFFIX:
            die(f"kind `{args.kind}` has no multi-part form (--parts)")
        if args.parts < 1:
            die(f"--parts must be >= 1, got {args.parts}")
        if args.merged_out and args.kind != "playwright":
            die(f"--merged-out writes a Playwright report; kind `{args.kind}` has none")

    try:
        with open(args.floors, "rb") as fh:
            floors = tomllib.load(fh)
    except FileNotFoundError:
        die(f"{args.floors} not found")
    entry = floors.get(args.lane)
    if not isinstance(entry, dict) or not isinstance(entry.get("executed"), int) or entry["executed"] < 1:
        die(f"{args.floors} has no positive integer `executed` floor for lane `{args.lane}`")
    floor = entry["executed"]

    if args.parts is None:
        res = KINDS[args.kind](args.report)
    else:
        paths = part_files(args.report, PART_SUFFIX[args.kind], args.parts)
        res = playwright_parts(paths, args.merged_out) if args.kind == "playwright" else junit_parts(paths)
    problems = []
    if res["failed"]:
        problems.append(f"{res['failed']} failed/unexpected")
    if res["executed"] < floor:
        problems.append(f"only {res['executed']} executed, floor is {floor} (lower the floor in {args.floors} in a PR that says why tests were removed)")

    if args.prev and args.fail_repeat_flaky and os.path.exists(args.prev):
        prev = KINDS[args.kind](args.prev)
        again = sorted(set(res["flaky"]) & set(prev["flaky"]))
        if again:
            problems.append("flaky in two consecutive runs (a repeat is a defect, not load): " + "; ".join(again))

    say(f"### witness `{args.lane}`: {res['executed']} executed, {res['failed']} failed, "
        f"{len(res['flaky'])} flaky, {res['skipped']} skipped (floor {floor})")
    for f in res["flaky"]:
        say(f"- flaky: {f}")
    if res["executed"] > floor + max(20, floor // 20):
        say(f"- suggested floor: {res['executed'] - res['executed'] % 5 - 5} (raise `[{args.lane}] executed` in {args.floors})")
    if problems:
        die(f"lane `{args.lane}`: " + "; ".join(problems))
    return 0


if __name__ == "__main__":
    sys.exit(main())
