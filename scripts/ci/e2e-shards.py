#!/usr/bin/env python3
"""Cut the two Playwright suites into shards of about equal TIME.

`playwright test --shard=k/N` cuts the ordered list of test groups (one group
per project and spec file) into N contiguous ranges of about equal test COUNT.
PWTEST_SHARD_WEIGHTS=a:b:... makes the ranges proportional to the weights, so
weights equal to the number of tests this script wants in each shard put the
cuts exactly where it wants them. Playwright itself still does the cutting:
whatever the weights are, its N shards are a partition of the suite in the
suite's own order, so a stale duration or a wrong weight can cost balance and
never a test. A few goldens depend on where a cut lies: see PINS.

The variable is not documented. Both locked versions have it (1.64.1 in
tests/e2e, 1.66.0 in web-code/e2e: `filterForShard` in the runner), and both
count only tests not declared skipped, so the weights do too. `union` compares
what each shard ran with the plan: a version that stops honouring the variable
gets a warning, and fails where it breaks a pin.

Durations: ci/e2e-durations.json, `{suite: {project: {file: [seconds, tests]}}}`.
A spec file without an entry gets the median; an entry without a file is
ignored. Nothing has to be edited when a spec is added, renamed or deleted.

  plan [SUITE] [--list FILE]
      print each shard: files, tests, expected seconds. From the spec files on
      disk, or from the suite's own list (see `cut`).
  cut SUITE --shard K --list FILE --units-out FILE
      (in a shard) FILE is `playwright test --list --reporter=json`, unsharded.
      Prints two NAME=VALUE lines for the shard's environment (e2e-pair.py):
      KB_E2E_SHARD (`K/N`) and PWTEST_SHARD_WEIGHTS. --units-out records the
      whole list for `union`.
  union SUITE DIR
      (in ci-gate) DIR holds the shards' JSON reports and `units.txt` files.
      Fails unless all shards cut the same list, every listed test is in the
      report of exactly one shard (a test skipped at run time is in it too),
      every spec file on disk is listed and the shards that ran kept PINS.
  count SUITE
      print the number of shards.
  check
      node-free half (`just ci-selfcheck`): the durations file and PINS are
      usable, and the plan puts every spec file on disk in exactly one shard.
  refresh SUITE REPORT
      rewrite the suite's durations from a Playwright JSON report of a green
      run, merged or not:
        gh run download RUN -n witness-e2e -D /tmp/w
        python3 scripts/ci/e2e-shards.py refresh e2e /tmp/w/pw-e2e.json
      (`witness-code-e2e` and `pw-code-e2e.json` for code-e2e)
  --self-test

Stdlib only.
"""
import argparse
import datetime
import json
import math
import os
import re
import statistics
import sys
import tempfile
from typing import NamedTuple

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
DATA = "ci/e2e-durations.json"
UNITS = "units.txt"


class ShardError(Exception):
    pass


class Pin(NamedTuple):
    """The shard that runs `golden` starts after `apart` (None: no lower
    limit) and no later than `since` (None: it is the first shard)."""

    golden: str
    since: str | None
    apart: str | None


class Suite(NamedTuple):
    dir: str
    # the job's matrix must hold each of them once (selfcheck.py holds the two together)
    shards: int
    # the constant of playwright.config.ts that matches spec files only another lane runs
    elsewhere: str | None
    pins: tuple[Pin, ...]


# A shard's daemon starts empty, so a golden that shows what earlier specs left
# behind is valid only for the set of writers that ran before it. A pin fixes
# that set and leaves the cut free inside it.
SUITES = {
    "e2e": Suite(
        "tests/e2e",
        6,
        "STACK_SPEC",
        # spa-visual's frontpage-*.png: of the specs between these two files,
        # only spa-terminal.spec.ts writes to the shared daemon.
        (Pin("spa-visual.spec.ts", "spa-terminal.spec.ts", "spa-terminal-images-phone.spec.ts"),),
    ),
    "code-e2e": Suite(
        "web-code/e2e",
        2,
        None,
        # The hashed pages list reviews, todos, collections and boards. An empty
        # list has another structure than the lists the earlier specs leave.
        (Pin("phone2-desktop-dom.spec.ts", None, None),),
    ),
}


class Unit(NamedTuple):
    """One spec file in one project: what a shard runs whole."""

    project: str
    file: str
    tests: int
    # tests not declared skipped; Playwright's own shard sizes count these
    active: int


def file_key(path):
    """The order Playwright walks spec files in: `localeCompare` per directory
    level, which sorts `_`, `-`, `.` before digits before letters."""
    order = str.maketrans({"_": "\x01", "-": "\x02", ".": "\x03"})
    return [(part.lower().translate(order), part.swapcase()) for part in path.split("/")]


# --- inputs --------------------------------------------------------------------


def load_json(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, json.JSONDecodeError) as exc:
        raise ShardError(f"cannot read {path} ({exc})") from exc


def load_data(root):
    data = load_json(os.path.join(root, DATA))
    for name in SUITES:
        table = data.get(name) if isinstance(data, dict) else None
        rows = [row for files in table.values() for row in files.values()] if isinstance(table, dict) else []
        if not rows or not all(isinstance(row, list) and len(row) == 2 and all(type(n) is int and n >= 1 for n in row) for row in rows):
            raise ShardError(f"{DATA}: `{name}` must map project -> spec file -> [seconds, tests], both at least 1")
    return data


def disk_files(root, suite):
    """The suite's spec files on disk, without those only another lane runs."""
    top = os.path.join(root, suite.dir)
    skip = re.compile(r"(?!)")
    if suite.elsewhere:
        config = os.path.join(top, "playwright.config.ts")
        try:
            with open(config, encoding="utf-8") as fh:
                m = re.search(rf"^const {suite.elsewhere} = /(.+)/;$", fh.read(), re.M)
        except OSError as exc:
            raise ShardError(f"cannot read {config} ({exc})") from exc
        if not m:
            raise ShardError(f"{config}: no `const {suite.elsewhere} = /.../;` line")
        skip = re.compile(m.group(1))
    found = []
    for path, dirs, names in os.walk(top):
        dirs[:] = [d for d in dirs if d != "node_modules"]
        for name in names:
            rel = os.path.relpath(os.path.join(path, name), top).replace(os.sep, "/")
            if ".spec.ts" in name and not skip.search(rel):
                found.append(rel)
    return sorted(found, key=file_key)


def disk_units(files, table):
    """The suite as the durations file knows it, for the files on disk. A file
    it does not know is taken as one test of the first project."""
    present, known = set(files), {f for rows in table.values() for f in rows}
    units = []
    for n, (project, rows) in enumerate(table.items()):
        here = {f: rows[f][1] for f in rows if f in present}
        if n == 0:
            here.update({f: 1 for f in files if f not in known})
        units += [Unit(project, f, here[f], here[f]) for f in sorted(here, key=file_key)]
    return units


def tests_of(report):
    """(file, key, test) for every test of a Playwright JSON report; `key`
    identifies the test within its project."""

    def walk(suite, file, trail):
        file = suite.get("file") or file
        for spec in suite.get("specs") or []:
            for test in spec["tests"]:
                yield file, (*trail, spec.get("line"), spec.get("column"), spec["title"]), test
        for sub in suite.get("suites") or []:
            yield from walk(sub, file, (*trail, sub.get("line"), sub.get("title")))

    for top in report.get("suites") or []:
        yield from walk(top, top.get("file"), ())


def list_units(report):
    """The suite as Playwright lists it, in the order it runs."""
    projects = [p["name"] for p in (report.get("config") or {}).get("projects") or []]
    count = {}
    for file, _, test in tests_of(report):
        row = count.setdefault((test["projectName"], file), [0, 0])
        row[0] += 1
        row[1] += test.get("expectedStatus") != "skipped"
    if not count or any(project not in projects for project, _ in count):
        raise ShardError("the list holds no tests, or tests of a project its config does not name: not `playwright test --list --reporter=json`?")
    # The report merges a file's projects into one suite; the runner goes project by project.
    keys = sorted(count, key=lambda k: (projects.index(k[0]), file_key(k[1])))
    return [Unit(*k, *count[k]) for k in keys]


# --- the plan ------------------------------------------------------------------


def seconds_of(units, table):
    """Expected seconds per unit; the median where nothing was measured."""
    median = statistics.median_high(row[0] for rows in table.values() for row in rows.values())
    return [0 if not u.active else table.get(u.project, {}).get(u.file, (median,))[0] for u in units]


def pin_windows(units, pins):
    """[(pin, golden, low, high)] for the pins whose files are all in `units`:
    the shard that runs unit `golden` must start at a unit of low..high."""
    first = {}
    for i, u in enumerate(units):
        first.setdefault(u.file, i)
    return [(pin, first[pin.golden], first[pin.apart] + 1 if pin.apart else 0, first[pin.since] if pin.since else 0)
            for pin in pins if all(name is None or name in first for name in pin)]


def cut(units, seconds, shards, pins=()):
    """[(start, end)] of `shards` contiguous ranges: the smallest possible
    maximum, then the most even split that reaches it."""
    n = len(units)
    total = [0]
    for s in seconds:
        total.append(total[-1] + s)
    # A unit whose tests are all declared skipped has size 0 for Playwright and
    # goes with the unit before it, so no shard can start there.
    starts = [i for i in range(n + 1) if i in (0, n) or units[i].active]
    windows = pin_windows(units, pins)

    def allowed(i, j):
        return all(low <= i <= high for _, golden, low, high in windows if i <= golden < j)

    def solve(join, cost):
        best = [[math.inf] * (n + 1) for _ in range(shards + 1)]
        back = [[0] * (n + 1) for _ in range(shards + 1)]
        best[0][0] = 0
        for k in range(1, shards + 1):
            for j in starts:
                for i in starts:
                    if i > j:
                        break
                    if best[k - 1][i] < math.inf and allowed(i, j):
                        value = join(best[k - 1][i], cost(total[j] - total[i]))
                        if value < best[k][j]:
                            best[k][j], back[k][j] = value, i
        return best[shards][n], back

    limit, _ = solve(max, lambda s: s)
    if limit == math.inf:
        raise ShardError("no cut satisfies PINS")
    _, back = solve(lambda a, b: a + b, lambda s: s * s if s <= limit else math.inf)
    ends = [n]
    for k in range(shards, 0, -1):
        ends.append(back[k][ends[-1]])
    ends.reverse()
    return list(zip(ends, ends[1:]))


def plan(units, table, suite):
    seconds = seconds_of(units, table)
    return seconds, cut(units, seconds, suite.shards, suite.pins)


def weights(units, ranges):
    """PWTEST_SHARD_WEIGHTS: the shard sizes as Playwright counts them. Their
    sum is the size of the suite, so its scaling and rounding change nothing."""
    sizes = [sum(u.active for u in units[a:b]) for a, b in ranges]
    if not any(sizes):
        raise ShardError("no test of the suite would run")
    return ":".join(map(str, sizes))


def table_text(name, units, seconds, ranges):
    loads = [sum(seconds[a:b]) for a, b in ranges]
    mean = sum(loads) / len(loads)
    lines = [f"{name}: {len(ranges)} shards, {sum(loads)} s expected, mean {mean:.0f} s, slowest {max(loads)} s ({100 * max(loads) / mean - 100:+.0f} %)"]
    lines.append("  shard  files  tests  seconds  range")
    for k, ((a, b), load) in enumerate(zip(ranges, loads), 1):
        part = units[a:b]
        span = f"{part[0].file} [{part[0].project}] .. {part[-1].file} [{part[-1].project}]" if part else "(empty)"
        lines.append(f"  {k:>5}  {len({u.file for u in part}):>5}  {sum(u.tests for u in part):>5}  {load:>7}  {span}")
    return "\n".join(lines)


# --- the union of what ran -----------------------------------------------------


def units_text(units):
    return "".join("\t".join(map(str, u)) + "\n" for u in units)


def parse_units(text):
    units = []
    for line in text.splitlines():
        project, file, tests, active = line.split("\t")
        units.append(Unit(project, file, int(tests), int(active)))
    return units


def union(suite, table, files, parts):
    """`parts`: (units.txt text or None, report or None) in any order. Returns
    (problems, warnings)."""
    texts = [text for text, _ in parts if text is not None]
    reports = [report for _, report in parts if report is not None]
    if len(texts) != suite.shards or len(reports) != suite.shards:
        return [f"expected {suite.shards} `{UNITS}` files and as many reports, found {len(texts)} and {len(reports)}"], []
    if len(set(texts)) != 1:
        return ["the shards cut different lists of tests: their ranges need not add up to the suite"], []
    units = parse_units(texts[0])
    problems, where, ran = [], {}, {}
    for report in reports:
        k = ((report.get("config") or {}).get("shard") or {}).get("current")
        for file, key, test in tests_of(report):
            unit = (test["projectName"], file)
            twice = where.setdefault((unit, key), k)
            if twice != k:
                problems.append(f"{file} [{unit[0]}] {key[-1]!r} is in the reports of shards {twice} and {k}")
            else:
                ran.setdefault(unit, []).append(k)
    for u in units:
        got = len(ran.pop((u.project, u.file), []))
        if got != u.tests:
            problems.append(f"{u.file} [{u.project}]: {u.tests} test(s) listed, {got} in the shards' reports")
    problems += [f"{file} [{project}] is in a report and was never listed" for project, file in ran]
    listed = {u.file for u in units}
    problems += [f"{suite.dir}/{f} exists, but no project of the suite lists a test of it" for f in files if f not in listed]
    if problems:
        return problems, []
    shard_of = {unit: k for (unit, _), k in where.items()}
    start = {}
    for i, u in enumerate(units):
        start.setdefault(shard_of[(u.project, u.file)], i)
    for pin, golden, low, high in pin_windows(units, suite.pins):
        k = shard_of[(units[golden].project, units[golden].file)]
        if not low <= start[k] <= high:
            problems.append(f"PINS: shard {k} ran {pin.golden} and started at {units[start[k]].file}, but must start at {units[low].file}"
                            + (f" or later, at {units[high].file} at the latest" if low < high else "")
                            + ": the goldens of that spec show what the specs before it wrote. Playwright did not cut where PWTEST_SHARD_WEIGHTS "
                            "says (ignored, renamed or counted differently). Fix scripts/ci/e2e-shards.py; do not refresh the goldens or hashes")
    warnings = []
    _, ranges = plan(units, table, suite)
    for k, (a, b) in enumerate(ranges, 1):
        off = [u for u in units[a:b] if shard_of[(u.project, u.file)] != k]
        if off:
            warnings.append(f"{off[0].file} [{off[0].project}] was planned for shard {k} and ran in shard {shard_of[(off[0].project, off[0].file)]}: "
                            "this Playwright version cuts differently from what scripts/ci/e2e-shards.py expects (every test ran)")
    return problems, warnings


def read_parts(top):
    parts = []
    for path, _, names in sorted(os.walk(top)):
        for name in sorted(names):
            full = os.path.join(path, name)
            if name == UNITS:
                with open(full, encoding="utf-8") as fh:
                    parts.append((fh.read(), None))
            elif name.endswith(".json"):
                parts.append((None, load_json(full)))
    return parts


# --- check and refresh ---------------------------------------------------------


def check_suite(name, suite, table, files):
    """(problems, plan text). Counts the plan again instead of trusting `cut`."""
    problems = []
    if not files:
        return [f"{suite.dir} holds no spec file"], ""
    index = {f: i for i, f in enumerate(files)}
    for pin in suite.pins:
        gone = [f for f in pin if f is not None and f not in index]
        if gone:
            problems.append(f"PINS of `{name}` name {', '.join(gone)}, which {suite.dir} does not hold: the golden's predecessors are no longer fixed")
        elif not (index[pin.apart] if pin.apart else -1) < (index[pin.since] if pin.since else 0) <= index[pin.golden]:
            problems.append(f"PINS of `{name}`: {pin} is not in the suite's file order")
    units = disk_units(files, table)
    seconds, ranges = plan(units, table, suite)
    if len(ranges) != suite.shards or any(a >= b for a, b in ranges):
        problems.append(f"`{name}`: {suite.shards} shards for {len(units)} spec files leave a shard empty")
    seen = {}
    for a, b in ranges:
        for u in units[a:b]:
            seen[(u.project, u.file)] = seen.get((u.project, u.file), 0) + 1
    problems += [f"`{name}`: {f} [{p}] is in {n} shards" for (p, f), n in seen.items() if n != 1]
    planned = {f for _, f in seen}
    problems += [f"`{name}`: {f} is in no shard" for f in files if f not in planned]
    text = table_text(name, units, seconds, ranges)
    known = {f for rows in table.values() for f in rows}
    new = [f for f in files if f not in known]
    if new:
        text += f"\n  not measured yet, taken as the median: {', '.join(new)}"
    return problems, text


def durations(report, old):
    """{project: {file: [seconds, tests]}} from a report.

    The wall time of a unit, first start to last end: `beforeAll` hooks are in
    no test's duration. Attempts that were retried are taken out, so a flaky
    test does not weigh twice. One worker runs a unit without interruption.
    """
    rows = {}
    for file, _, test in tests_of(report):
        row = rows.setdefault((test["projectName"], file), [math.inf, 0.0, 0.0, 0])
        row[3] += 1
        for n, result in enumerate(test["results"], 1):
            start = datetime.datetime.fromisoformat(result["startTime"].replace("Z", "+00:00")).timestamp()
            length = result["duration"] / 1000
            row[0], row[1] = min(row[0], start), max(row[1], start + length)
            if n < len(test["results"]):
                row[2] += length
    if not rows:
        raise ShardError("the report holds no test")
    # A merged report has no config: keep the known project order, append new ones.
    ran = dict.fromkeys(project for project, _ in rows)
    out = {}
    for project in [p for p in old if p in ran] + [p for p in ran if p not in old]:
        out[project] = {}
        for file in sorted((f for p, f in rows if p == project), key=file_key):
            start, end, retried, tests = rows[(project, file)]
            out[project][file] = [max(1, math.ceil(end - start - retried)) if end else 1, tests]
    return out


def data_text(data):
    """One spec file per line, so a refresh reads as a diff."""
    suites = []
    for name, table in data.items():
        projects = []
        for project, rows in table.items():
            body = ",\n".join(f"      {json.dumps(f)}: {json.dumps(row)}" for f, row in rows.items())
            projects.append(f"    {json.dumps(project)}: {{\n{body}\n    }}")
        suites.append(f"  {json.dumps(name)}: {{\n" + ",\n".join(projects) + "\n  }")
    return "{\n" + ",\n".join(suites) + "\n}\n"


# --- self-test -----------------------------------------------------------------


def playwright_shards(units, shard_weights):
    """`filterForShard` of the locked Playwright versions: the units of each shard."""
    sizes = [u.active for u in units]
    total = sum(sizes)
    shard_sizes = [math.floor(w * total / sum(shard_weights)) for w in shard_weights]
    for i in range(total - sum(shard_sizes)):
        shard_sizes[i % len(shard_sizes)] += 1
    out, low = [], 0
    for size in shard_sizes:
        mine, at = [], 0
        for u in units:
            position = at if u.active else max(at - 1, 0)
            if low <= position < low + size:
                mine.append(u)
            at += u.active
        out.append(mine)
        low += size
    return out


def self_test():
    def same(label, got, want):
        assert got == want, f"{label}: got {got!r}, want {want!r}"

    def holds(label, problems, needle):
        assert any(needle in p for p in problems), f"{label}: no problem mentions {needle!r}: {problems}"

    def run(table, files, shards, pins=()):
        suite = Suite("d", shards, None, pins)
        units = disk_units(files, table)
        seconds, ranges = plan(units, table, suite)
        # contiguous from the first unit to the last: a partition in suite order
        same("ranges", [u for a, b in ranges for u in units[a:b]], units)
        same("Playwright's cut", playwright_shards(units, [int(w) for w in weights(units, ranges).split(":")]), [units[a:b] for a, b in ranges])
        return units, ranges, [sum(seconds[a:b]) for a, b in ranges]

    def names(units, ranges):
        return [[u.file[0] for u in units[a:b]] for a, b in ranges]

    base = {"chromium": {f"{c}.spec.ts": [s, 3] for c, s in zip("abcdef", (10, 10, 10, 10, 10, 10))}}
    files = list(base["chromium"])

    units, ranges, loads = run(base, files, 3)
    same("even", (names(units, ranges), loads), ([["a", "b"], ["c", "d"], ["e", "f"]], [20, 20, 20]))
    same("determinism", run({"chromium": dict(reversed(base["chromium"].items()))}, files, 3), (units, ranges, loads))

    skew = {"chromium": {"a.spec.ts": [2, 50], "b.spec.ts": [2, 50], "c.spec.ts": [30, 1], "d.spec.ts": [30, 1]}}
    same("time, not count", run(skew, list(skew["chromium"]), 2)[2], [34, 30])

    # a new spec: in the plan without an edit, at its place in the order, with the median weight
    units, ranges, loads = run(base, sorted([*files, "bb.spec.ts"], key=file_key), 3)
    same("new file", [u.file for u in units][:3], ["a.spec.ts", "b.spec.ts", "bb.spec.ts"])
    same("new file: weight", sum(loads), 70)
    # a deleted one: its entry is ignored
    units, ranges, loads = run(base, [f for f in files if f != "c.spec.ts"], 3)
    same("deleted file", (len(units), sum(loads)), (5, 50))
    # heavier than the mean: alone, and the rest is still split evenly
    heavy = {"chromium": {**base["chromium"], "c.spec.ts": [500, 1]}}
    units, ranges, loads = run(heavy, files, 3)
    same("heavy file", (names(units, ranges), loads), ([["a", "b"], ["c"], ["d", "e", "f"]], [20, 500, 30]))
    # a single file: one shard has it, the other is empty and `check` says so
    one = {"chromium": {"a.spec.ts": [5, 4]}}
    same("single file", sorted(run(one, ["a.spec.ts"], 2)[2]), [0, 5])
    same("single file, one shard", run(one, ["a.spec.ts"], 1)[2], [5])
    holds("single file", check_suite("s", Suite("d", 2, None, ()), one, ["a.spec.ts"])[0], "leave a shard empty")
    # one file in three projects is three units and may span shards
    phone = {"chromium": {"a.spec.ts": [30, 9]}, "pixel": {"phone.spec.ts": [90, 5]}, "iphone": {"phone.spec.ts": [60, 5]}, "webkit": {"phone.spec.ts": [60, 5]}}
    units, ranges, loads = run(phone, ["a.spec.ts", "phone.spec.ts"], 2)
    same("three projects", ([u.project for u in units], loads), (list(phone), [120, 120]))
    same("three projects: check", check_suite("s", Suite("d", 2, None, ()), phone, ["a.spec.ts", "phone.spec.ts"])[0], [])

    # A file declared skipped has no size for Playwright: it never starts a shard.
    skipped = [Unit("p", "a", 2, 2), Unit("p", "b", 4, 0), Unit("p", "c", 2, 2)]
    ranges = cut(skipped, [5, 0, 5], 2)
    same("skipped file", ranges, [(0, 2), (2, 3)])
    same("skipped file: Playwright", playwright_shards(skipped, [2, 2]), [skipped[:2], skipped[2:]])
    same("weights of tests that run", weights(skipped, ranges), "2:2")

    # a pin moves the cut only as far as it must
    lean = {"chromium": {f"{c}.spec.ts": [s, 1] for c, s in zip("abcdef", (10, 10, 10, 10, 10, 10))}}
    same("pin: predecessor kept", names(*run(lean, files, 2, (Pin("f.spec.ts", "b.spec.ts", None),))[:2]), [["a"], ["b", "c", "d", "e", "f"]])
    same("pin: writer kept out", names(*run(lean, files, 2, (Pin("c.spec.ts", "c.spec.ts", "b.spec.ts"),))[:2]), [["a", "b"], ["c", "d", "e", "f"]])
    same("pin: first shard", names(*run(lean, files, 2, (Pin("d.spec.ts", None, None),))[:2]), [["a", "b", "c", "d"], ["e", "f"]])
    holds("pin on a file that is gone", check_suite("s", Suite("d", 2, None, (Pin("z.spec.ts", None, None),)), lean, files)[0], "z.spec.ts")
    holds("pin out of order", check_suite("s", Suite("d", 2, None, (Pin("a.spec.ts", "b.spec.ts", None),)), lean, files)[0], "file order")

    same("file order", sorted(["b.ts", "a.spec.ts", "a-b.spec.ts", "a1.spec.ts", "a_b.spec.ts", "a.b.spec.ts", "sub/x.ts"], key=file_key),
         ["a_b.spec.ts", "a-b.spec.ts", "a.b.spec.ts", "a.spec.ts", "a1.spec.ts", "b.ts", "sub/x.ts"])

    # --- a list and the reports that belong to it
    def spec(title, line, *tests):
        return {"title": title, "line": line, "column": 1, "tests": list(tests)}

    def test(project, expected="passed", *results):
        return {"projectName": project, "expectedStatus": expected, "results": list(results)}

    def report(suites, shard=None):
        config = {"projects": [{"name": "chromium"}, {"name": "firefox"}], "shard": shard}
        return {"config": config, "suites": [{"title": f, "file": f, "specs": specs} for f, specs in suites.items()]}

    whole = {"a.spec.ts": [spec("one", 1, test("chromium"), test("firefox")), spec("two", 2, test("chromium", "skipped"))], "b.spec.ts": [spec("three", 1, test("chromium"))]}
    listed = list_units(report(whole))
    same("list", listed, [Unit("chromium", "a.spec.ts", 2, 1), Unit("chromium", "b.spec.ts", 1, 1), Unit("firefox", "a.spec.ts", 1, 1)])
    same("units file", parse_units(units_text(listed)), listed)
    try:
        list_units({"suites": []})
    except ShardError:
        pass
    else:
        raise AssertionError("an empty list was accepted")

    suite = Suite("d", 2, None, ())
    table = {"chromium": {"a.spec.ts": [10, 2], "b.spec.ts": [5, 1]}, "firefox": {"a.spec.ts": [5, 1]}}
    text = units_text(listed)
    left = {"a.spec.ts": [spec("one", 1, test("chromium")), spec("two", 2, test("chromium", "skipped"))]}
    right = {"a.spec.ts": [spec("one", 1, test("firefox"))], "b.spec.ts": whole["b.spec.ts"]}

    def joined(a, b, texts=(text, text), disk=("a.spec.ts", "b.spec.ts")):
        reports = [report(a, {"current": 1, "total": 2}), report(b, {"current": 2, "total": 2})]
        return union(suite, table, list(disk), [(t, None) for t in texts] + [(None, r) for r in reports])

    same("union", joined(left, right), ([], []))
    holds("union: a test in no shard", joined(left, {"b.spec.ts": right["b.spec.ts"]})[0], "a.spec.ts [firefox]: 1 test(s) listed, 0")
    holds("union: a test in two shards", joined({**left, "b.spec.ts": whole["b.spec.ts"]}, right)[0], "shards 1 and 2")
    holds("union: a spec no project lists", joined(left, right, disk=("a.spec.ts", "b.spec.ts", "c.spec.ts"))[0], "d/c.spec.ts")
    holds("union: a missing part", joined(left, right, texts=(text,))[0], "expected 2")
    holds("union: shards that cut different lists", joined(left, right, texts=(text, text.replace("\t2\t", "\t3\t")))[0], "different lists")
    problems, warnings = joined({**left, "b.spec.ts": whole["b.spec.ts"]}, {"a.spec.ts": right["a.spec.ts"]})
    same("union: another cut is complete", problems, [])
    holds("union: another cut is reported", warnings, "planned for shard 2 and ran in shard 1")

    # A pin that the run did not keep is a failure: PWTEST_SHARD_WEIGHTS ignored
    # means cuts by equal count, which put a golden behind other writers.
    def ran_as(seconds, pin, shard_weights=None):
        rows = {"chromium": {f"{c}.spec.ts": [s, 1] for c, s in zip("abcd", seconds)}}
        pinned = Suite("d", 2, None, (pin,))
        mine = disk_units(list(rows["chromium"]), rows)
        planned = [int(w) for w in weights(mine, plan(mine, rows, pinned)[1]).split(":")]
        shards = playwright_shards(mine, shard_weights or planned)
        reports = [report({u.file: [spec("t", 1, test(u.project))] for u in part}, {"current": k, "total": 2}) for k, part in enumerate(shards, 1)]
        return union(pinned, rows, list(rows["chromium"]), [(units_text(mine), None)] * 2 + [(None, r) for r in reports])

    for label, seconds, pin in [
        ("first shard", (1, 1, 1, 3), Pin("c.spec.ts", None, None)),
        ("a writer kept out", (1, 1, 1, 3), Pin("d.spec.ts", "d.spec.ts", "c.spec.ts")),
        ("a predecessor kept", (1, 1, 1, 1), Pin("d.spec.ts", "b.spec.ts", None)),
    ]:
        same(f"union: pin, {label}", ran_as(seconds, pin), ([], []))
        for needle in ("PINS", "PWTEST_SHARD_WEIGHTS"):
            holds(f"union: pin broken by the equal-count cut, {label}", ran_as(seconds, pin, [1, 1])[0], needle)

    # --- durations: hooks count, retried attempts do not
    def at(second, length):
        return {"startTime": f"2026-01-01T00:00:{second:02d}.000Z", "duration": length * 1000}

    timed = {"a.spec.ts": [spec("one", 1, test("chromium", "passed", at(0, 1))), spec("two", 2, test("chromium", "passed", at(20, 5), at(26, 1.5)))]}
    got = durations({"suites": report(timed)["suites"]}, {})
    same("durations", got, {"chromium": {"a.spec.ts": [23, 2]}})
    same("durations round trip", json.loads(data_text({"e2e": got})), {"e2e": got})

    with tempfile.TemporaryDirectory() as tmp:
        for rel in ("a.spec.ts", "helpers.ts", "node_modules/x/x.spec.ts", "only-there.spec.ts", "sub/b.spec.ts"):
            os.makedirs(os.path.dirname(os.path.join(tmp, "d", rel)), exist_ok=True)
            open(os.path.join(tmp, "d", rel), "w", encoding="utf-8").close()
        with open(os.path.join(tmp, "d", "playwright.config.ts"), "w", encoding="utf-8") as fh:
            fh.write("const THERE = /only-(there|here)\\.spec\\.ts/;\n")
        same("spec files on disk", disk_files(tmp, Suite("d", 1, "THERE", ())), ["a.spec.ts", "sub/b.spec.ts"])
        try:
            disk_files(tmp, Suite("d", 1, "GONE", ()))
        except ShardError:
            pass
        else:
            raise AssertionError("a missing config constant was accepted")
    print("e2e-shards self-test: ok")


# --- command line --------------------------------------------------------------


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--root", default=ROOT)
    sub = ap.add_subparsers(dest="cmd")
    p = sub.add_parser("plan")
    p.add_argument("suite", nargs="?", choices=SUITES)
    p.add_argument("--list")
    p = sub.add_parser("cut")
    p.add_argument("suite", choices=SUITES)
    p.add_argument("--shard", type=int, required=True)
    p.add_argument("--list", required=True)
    p.add_argument("--units-out", required=True)
    p = sub.add_parser("union")
    p.add_argument("suite", choices=SUITES)
    p.add_argument("dir")
    p = sub.add_parser("count")
    p.add_argument("suite", choices=SUITES)
    sub.add_parser("check")
    p = sub.add_parser("refresh")
    p.add_argument("suite", choices=SUITES)
    p.add_argument("report")
    args = ap.parse_args(argv)
    if args.self_test:
        self_test()
        return 0
    if args.cmd is None:
        ap.error("a command or --self-test is required")
    if args.cmd == "count":
        print(SUITES[args.suite].shards)
        return 0
    if args.cmd == "refresh":
        path = os.path.join(args.root, DATA)
        data = load_json(path) if os.path.exists(path) else {}
        data[args.suite] = durations(load_json(args.report), data.get(args.suite, {}))
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(data_text({name: data[name] for name in SUITES if name in data}))
        print(f"{DATA}: `{args.suite}` rewritten from {args.report}")
        return 0

    data = load_data(args.root)
    if args.cmd == "cut":
        suite, units = SUITES[args.suite], list_units(load_json(args.list))
        if not 1 <= args.shard <= suite.shards:
            raise ShardError(f"--shard {args.shard}: `{args.suite}` has {suite.shards} shards")
        seconds, ranges = plan(units, data[args.suite], suite)
        print(table_text(args.suite, units, seconds, ranges), file=sys.stderr)
        os.makedirs(os.path.dirname(os.path.abspath(args.units_out)), exist_ok=True)
        with open(args.units_out, "w", encoding="utf-8") as fh:
            fh.write(units_text(units))
        print(f"KB_E2E_SHARD={args.shard}/{suite.shards}")
        print(f"PWTEST_SHARD_WEIGHTS={weights(units, ranges)}")
        return 0
    if args.cmd == "union":
        suite = SUITES[args.suite]
        problems, warnings = union(suite, data[args.suite], disk_files(args.root, suite), read_parts(args.dir))
        for line in warnings:
            print(f"::warning::{line}")
        if not problems:
            print(f"e2e-shards union: `{args.suite}`: every listed test is in exactly one of {suite.shards} reports, every spec file is listed")
    elif args.cmd == "check":
        problems = []
        for name, suite in SUITES.items():
            found, text = check_suite(name, suite, data[name], disk_files(args.root, suite))
            problems += found
            print(text)
        if not problems:
            print("e2e-shards check: every spec file on disk is in exactly one shard: ok")
    else:
        problems = []
        for name in [args.suite] if args.suite else SUITES:
            suite = SUITES[name]
            units = list_units(load_json(args.list)) if args.list else disk_units(disk_files(args.root, suite), data[name])
            print(table_text(name, units, *plan(units, data[name], suite)))
    for line in problems:
        print(f"E2E-SHARDS FAIL: {line}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ShardError as exc:
        sys.exit(f"E2E-SHARDS FAIL: {exc}")
