#!/usr/bin/env python3
"""Repeat a test suite to find the tests that fail at random (soak.yml).

  run LANE COPY --loops N --out DIR [--report FILE] -- COMMAND...
      Run COMMAND N times, whatever it returns. Each time it gets an empty
      directory in $SOAK_DIR and leaves its reports there: JUnit files (*.xml)
      or Playwright's (pw-*.json). FILE is a report the command can only write
      to a fixed place. What stays in DIR:
        reports/LANE/COPY.LOOP/   the reports and `run.json` (exit code, seconds)
        failed/LANE.COPY.LOOP/    log and $SOAK_DIR of a run that failed
      A failed test does not fail this step: `report` tells about it. A run
      that ends well without having run a test does, because then every later
      run would prove nothing either.

  report DIR --title TEXT [--ci DIR] [--github-output FILE]
      Print a Markdown summary of all DIR/reports: what ran how often, and the
      tests that failed. `--ci` holds zipped Playwright reports of ordinary CI
      runs, where a failed test gets a second try: the tests that needed it are
      listed too. Writes `failures=<failed runs + tests that needed a second try
      in OFTEN or more of those CI runs>`.

  --self-test

Stdlib only.
"""
import argparse
import collections
import contextlib
import glob
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
import zipfile

# A failed run that names no test: a daemon that did not start, a crash.
UNNAMED = "(the run itself, no test named)"
MAX_ROWS = 50
# Of about 100 CI runs. Rarer ones are listed, but open no issue by themselves.
OFTEN = 3


class SoakError(Exception):
    """The reports say nothing, so no result can be given."""


# --- reading one run ----------------------------------------------------------

def junit(path):
    """(tests run, failed names) of a JUnit file."""
    ran, failed = 0, set()
    for case in ET.parse(path).getroot().iter("testcase"):
        if case.find("skipped") is not None:
            continue
        ran += 1
        if case.find("failure") is not None or case.find("error") is not None:
            failed.add(f"{case.get('classname', '')} {case.get('name', '')}".strip())
    return ran, failed


def tests_of(report):
    """(name, test) of each test of a Playwright JSON report that was not skipped."""
    def walk(suite, titles):
        for spec in suite.get("specs", []):
            for test in spec["tests"]:
                if test["status"] != "skipped":
                    yield f"{' › '.join([spec['file'], *titles, spec['title']])} [{test['projectName']}]", test
        for child in suite.get("suites", []):
            yield from walk(child, [*titles, child["title"]])

    # The outermost suites are the files, which `spec["file"]` names.
    for suite in report.get("suites", []):
        yield from walk(suite, [])


def playwright(path):
    """(tests run, failed names) of a Playwright JSON report."""
    with open(path, encoding="utf-8") as fh:
        tests = list(tests_of(json.load(fh)))
    return len(tests), {name for name, test in tests if test["status"] != "expected"}


def read_run(directory):
    """(tests run, failed names) of one run, over all its reports."""
    ran, failed = 0, set()
    for path in sorted(glob.glob(os.path.join(directory, "**", "*"), recursive=True)):
        name = os.path.basename(path)
        if name.endswith(".xml"):
            part = junit(path)
        elif name.startswith("pw-") and name.endswith(".json"):
            part = playwright(path)
        else:
            continue
        ran += part[0]
        failed |= part[1]
    return ran, failed


# --- run ------------------------------------------------------------------------

def run(lane, copy, loops, out, fixed, command):
    for loop in range(1, loops + 1):
        name = f"{copy}.{loop}"
        kept = os.path.join(out, "reports", lane, name)
        work = os.path.join(out, "failed", f"{lane}.{name}")
        os.makedirs(kept)
        os.makedirs(work)
        # A report of the run before would count again if this one wrote none.
        if fixed and os.path.exists(fixed):
            os.remove(fixed)
        start = time.monotonic()
        with open(os.path.join(work, "output.log"), "wb") as log:
            code = subprocess.run(command, env={**os.environ, "SOAK_DIR": work}, stdout=log, stderr=subprocess.STDOUT, check=False).returncode
        seconds = round(time.monotonic() - start)

        found = [p for pattern in ("*.xml", "pw-*.json") for p in glob.glob(os.path.join(work, "**", pattern), recursive=True)]
        if fixed and os.path.exists(fixed):
            found.append(fixed)
        for number, path in enumerate(sorted(found)):
            base = os.path.basename(path)
            # Playwright's name says what the file is, so the number goes last.
            stem, ext = os.path.splitext(base)
            shutil.copy(path, os.path.join(kept, f"{stem}-{number}{ext}"))
        with open(os.path.join(kept, "run.json"), "w", encoding="utf-8") as fh:
            json.dump({"code": code, "seconds": seconds}, fh)

        ran, failed = read_run(kept)
        print(f"{lane} {name}: exit {code}, {ran} tests, {seconds} s", flush=True)
        for test in sorted(failed):
            print(f"  failed: {test}", flush=True)
        if code == 0 and not failed:
            if ran == 0:
                sys.stdout.write(open(os.path.join(work, "output.log"), encoding="utf-8", errors="replace").read()[-4000:])
                raise SoakError(f"{lane} {name} ended well and reported no test")
            shutil.rmtree(work)


# --- report ---------------------------------------------------------------------

def second_tries(directory):
    """(CI runs, {test: when it failed before a second try passed}) of the zipped reports."""
    runs, seen = 0, collections.defaultdict(list)
    for path in sorted(glob.glob(os.path.join(directory, "*.zip"))):
        with zipfile.ZipFile(path) as archive:
            reports = [n for n in archive.namelist() if os.path.basename(n).startswith("pw-") and n.endswith(".json")]
            for name in reports:
                for test, result in tests_of(json.loads(archive.read(name))):
                    if result["status"] == "flaky":
                        seen[test].append(result["results"][0]["startTime"][:16].replace("T", " "))
        runs += bool(reports)
    return runs, seen


def report(directory, title, ci=None):
    """(markdown, what the issue should tell about)"""
    lanes = {}
    for path in sorted(glob.glob(os.path.join(directory, "reports", "*", "*", "run.json"))):
        where = os.path.dirname(path)
        with open(path, encoding="utf-8") as fh:
            code = json.load(fh)["code"]
        ran, failed = read_run(where)
        if code != 0 and not failed:
            failed = {UNNAMED}
        lanes.setdefault(os.path.basename(os.path.dirname(where)), []).append((ran, failed))
    if not lanes:
        raise SoakError(f"no run under {directory}/reports")

    bad = sum(1 for runs in lanes.values() for _, failed in runs if failed)
    lines = [title, ""]
    rows = []
    for lane, runs in sorted(lanes.items()):
        count = collections.Counter(test for _, failed in runs for test in failed)
        rows += [(times, lane, len(runs), test) for test, times in count.items()]
    if rows:
        lines += ["| Failed | Suite | Test |", "|---|---|---|"]
        rows.sort(key=lambda r: (-r[0] / r[2], r[1], r[3]))
        for times, lane, total, test in rows[:MAX_ROWS]:
            always = ", so not at random" if times == total and total > 1 else ""
            lines.append(f"| {times} of {total}{always} | {lane} | {cell(test)} |")
        if len(rows) > MAX_ROWS:
            lines.append(f"\n{len(rows) - MAX_ROWS} more are in the reports.")
        lines.append("")
    else:
        lines += ["No test failed.", ""]
    lines += ["| Suite | Runs | Tests in a run | Runs with a failure |", "|---|---|---|---|"]
    for lane, runs in sorted(lanes.items()):
        lines.append(f"| {lane} | {len(runs)} | {max(ran for ran, _ in runs)} | {sum(1 for _, failed in runs if failed)} |")
    if ci:
        runs, seen = second_tries(ci)
        bad += sum(1 for when in seen.values() if len(when) >= OFTEN)
        lines += ["", f"In the last {runs} CI runs of the browser suite {len(seen) or 'no'} tests failed once and passed on the second try."]
        if seen:
            lines += ["", "| Runs | Last time (UTC) | Test |", "|---|---|---|"]
            rows = sorted(seen.items(), key=lambda s: (-len(s[1]), s[0]))[:MAX_ROWS]
            lines += [f"| {len(when)} | {max(when)} | {cell(test)} |" for test, when in rows]
    return "\n".join(lines) + "\n", bad


def cell(text):
    """`text` as code in a Markdown table."""
    return "`" + text.replace("`", "'").replace("|", "\\|").replace("\n", " ") + "`"


# --- self-test ------------------------------------------------------------------

def self_test():
    problems = []

    def same(label, got, want):
        if got != want:
            problems.append(f"{label}: got {got!r}, want {want!r}")

    def fails(label, call, needle):
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                call()
        except SoakError as err:
            if needle not in str(err):
                problems.append(f"{label}: {err}")
        else:
            problems.append(f"{label}: no error")

    def spec(title, status, file="a.spec.ts", project="chromium"):
        return {"title": title, "file": file, "tests": [
            {"status": status, "projectName": project, "results": [{"startTime": "2026-12-24T01:23:45.678Z"}]}]}

    good = '<testsuites><testsuite><testcase classname="kb" name="ok"/><testcase classname="kb" name="off"><skipped/></testcase></testsuite></testsuites>'
    red = good.replace("</testsuite>", '<testcase classname="kb" name="a|b"><failure>x</failure></testcase></testsuite>')
    pw = {"suites": [{"title": "a.spec.ts", "file": "a.spec.ts", "specs": [spec("one", "expected"), spec("off", "skipped")],
                      "suites": [{"title": "group", "specs": [spec("two", "unexpected"), spec("three", "flaky")]}]}]}

    with tempfile.TemporaryDirectory() as tmp:
        def write(name, text):
            path = os.path.join(tmp, name)
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(text)
            return path

        same("junit", junit(write("j.xml", red)), (2, {"kb a|b"}))
        same("playwright", playwright(write("pw-e2e.json", json.dumps(pw))),
             (3, {"a.spec.ts › group › two [chromium]", "a.spec.ts › group › three [chromium]"}))

        # Fails in the second run only; the fourth crashes and writes nothing.
        out, count, fixed = os.path.join(tmp, "out"), os.path.join(tmp, "count"), os.path.join(tmp, "fixed.xml")
        command = ["bash", "-c", f'echo x >> "{count}"; n=$(wc -l < "{count}"); case $n in 4) exit 9;; '
                                 f'2) cp "$RED" "{fixed}"; exit 1;; *) cp "$GOOD" "{fixed}";; esac']
        os.environ.update(RED=write("red.xml", red), GOOD=write("good.xml", good))
        with contextlib.redirect_stdout(io.StringIO()):
            run("rust lib", "a", 4, out, fixed, command)
        same("what failed stays", sorted(os.listdir(os.path.join(out, "failed"))), ["rust lib.a.2", "rust lib.a.4"])
        with contextlib.redirect_stdout(io.StringIO()):
            run("web", "a", 2, out, None, ["bash", "-c", 'cp "$RED" "$SOAK_DIR/junit.xml"; exit 1'])
            run("web-code", "a", 1, out, None, ["bash", "-c", 'mkdir "$SOAK_DIR/w"; cp "$GOOD" "$SOAK_DIR/w/junit.xml"'])
        text, bad = report(out, "T")
        same("failed runs", bad, 4)
        same("report", text.splitlines(), [
            "T", "", "| Failed | Suite | Test |", "|---|---|---|",
            "| 2 of 2, so not at random | web | `kb a\\|b` |",
            f"| 1 of 4 | rust lib | `{UNNAMED}` |",
            "| 1 of 4 | rust lib | `kb a\\|b` |", "",
            "| Suite | Runs | Tests in a run | Runs with a failure |", "|---|---|---|---|",
            "| rust lib | 4 | 2 | 2 |", "| web | 2 | 2 | 2 |", "| web-code | 1 | 1 | 0 |"])
        same("one good lane", report_of(tmp, run, good), ("No test failed.", 0))
        ci = os.path.join(tmp, "ci")
        os.mkdir(ci)
        for number in range(1, OFTEN + 1):
            with zipfile.ZipFile(os.path.join(ci, f"{number}.zip"), "w") as archive:
                archive.writestr("pw-e2e.json", json.dumps(pw))
            text, more = report(out, "T", ci)
            same(f"second tries, {number} runs", (text.splitlines()[-1], more - bad),
                 (f"| {number} | 2026-12-24 01:23 | `a.spec.ts › group › three [chromium]` |", int(number == OFTEN)))
        fails("no test ran", lambda: run("empty", "a", 1, os.path.join(tmp, "e"), None, ["true"]), "reported no test")
        fails("no reports", lambda: report(os.path.join(tmp, "nowhere"), "T"), "no run under")

    for problem in problems:
        print(f"soak self-test: {problem}", file=sys.stderr)
    print("soak: self-test " + ("FAILED" if problems else "OK"))
    return 1 if problems else 0


def report_of(tmp, start, good):
    out = os.path.join(tmp, "good")
    with contextlib.redirect_stdout(io.StringIO()):
        start("web", "a", 1, out, None, ["bash", "-c", f"echo '{good}' > \"$SOAK_DIR/junit.xml\""])
    text, bad = report(out, "T")
    return text.splitlines()[2], bad


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("run")
    one.add_argument("lane")
    one.add_argument("copy")
    one.add_argument("--loops", type=int, required=True)
    one.add_argument("--out", required=True)
    one.add_argument("--report")
    two = commands.add_parser("report")
    two.add_argument("directory")
    two.add_argument("--title", required=True)
    two.add_argument("--ci")
    two.add_argument("--github-output")
    # Split here: argparse treats `--` differently from one Python to the next.
    split = argv.index("--") if "--" in argv else len(argv)
    args, command = parser.parse_args(argv[:split]), argv[split + 1:]
    if (args.command == "run") != bool(command):
        parser.error("`run` takes a command after `--`, `report` takes none")
    try:
        if args.command == "run":
            run(args.lane, args.copy, args.loops, args.out, args.report, command)
            return 0
        text, bad = report(args.directory, args.title, args.ci)
    except SoakError as err:
        print(f"::error::soak: {err}")
        return 1
    print(text, end="")
    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as fh:
            fh.write(f"failures={bad}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
