#!/usr/bin/env python3
"""Self-test for scripts/ci/witness.py (run by `just ci-selfcheck`).

Every case builds a synthetic report. The point of the file is the cases the
exit-code verdict got wrong: a report with failures, a lane that executed far
fewer tests than its floor, a missing/garbled report, and a skipped lane --
and, for a lane split over several runners (`--parts`), a shard or leg whose
report is missing, duplicated or empty.
"""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import witness  # noqa: E402

FLOORS = '[e2e]\nexecuted = 10\n[nx]\nexecuted = 2\n[vt]\nexecuted = 5\n'


def pw(expected=10, unexpected=0, flaky=0, skipped=0, flaky_titles=(), bad_status=None, errors=()):
    specs = []
    for i in range(expected):
        specs.append({"title": f"t{i}", "tests": [{"projectName": "chromium", "status": "expected"}]})
    for t in flaky_titles:
        specs.append({"title": t, "tests": [{"projectName": "chromium", "status": "flaky"}]})
    if bad_status:
        specs.append({"title": "bad", "tests": [{"projectName": "chromium", "status": bad_status}]})
    return {"stats": {"expected": expected, "unexpected": unexpected, "flaky": flaky, "skipped": skipped},
            "suites": [{"title": "a.spec.ts", "specs": specs}], "errors": list(errors)}


def shard(rep, current, total):
    return dict(rep, config={"shard": {"current": current, "total": total}})


def junit(*names, classname="a"):
    return ('<testsuites><testsuite name="x">'
            + ''.join(f'<testcase classname="{classname}" name="{n}"/>' for n in names)
            + '</testsuite></testsuites>')


class Witness(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.floors = os.path.join(self.d, "floors.toml")
        with open(self.floors, "w") as fh:
            fh.write(FLOORS)

    def write(self, name, obj, raw=None):
        p = os.path.join(self.d, name)
        with open(p, "w") as fh:
            fh.write(raw if raw is not None else json.dumps(obj))
        return p

    def part(self, rel, obj, raw=None, root="parts"):
        """Write one part report at <root>/<rel> (download-artifact layout: one
        subdirectory per artifact) and return the <root> directory."""
        p = os.path.join(self.d, root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as fh:
            fh.write(raw if raw is not None else json.dumps(obj))
        return os.path.join(self.d, root)

    def run_w(self, *argv):
        err = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            try:
                rc = witness.main(list(argv))
            except SystemExit as e:
                rc = e.code
        return rc, err.getvalue()

    def base(self, kind, path, lane="e2e", *extra):
        return self.run_w(kind, path, "--lane", lane, "--floors", self.floors, *extra)

    def test_green(self):
        self.assertEqual(self.base("playwright", self.write("r.json", pw()))[0], 0)

    def test_unexpected_fails(self):
        rc, err = self.base("playwright", self.write("r.json", pw(expected=10, unexpected=1)))
        self.assertEqual(rc, 1)
        self.assertIn("failed", err)

    def test_status_not_counted_in_stats_still_fails(self):
        rc, _ = self.base("playwright", self.write("r.json", pw(bad_status="unexpected")))
        self.assertEqual(rc, 1)

    def test_below_floor_fails_even_with_zero_failures(self):
        rc, err = self.base("playwright", self.write("r.json", pw(expected=3)))
        self.assertEqual(rc, 1)
        self.assertIn("floor is 10", err)

    def test_suite_level_error_fails(self):
        rc, _ = self.base("playwright", self.write("r.json", pw(errors=[{"message": "globalSetup blew up"}])))
        self.assertEqual(rc, 1)

    def test_missing_and_garbled_report_fail(self):
        self.assertEqual(self.base("playwright", os.path.join(self.d, "nope.json"))[0], 1)
        self.assertEqual(self.base("playwright", self.write("g.json", None, raw="{not json"))[0], 1)
        self.assertEqual(self.base("playwright", self.write("e.json", {"hello": 1}))[0], 1)

    def test_flaky_is_not_a_failure_but_repeat_flaky_is(self):
        cur = self.write("cur.json", pw(expected=10, flaky=1, flaky_titles=["wobbly"]))
        self.assertEqual(self.base("playwright", cur)[0], 0)
        prev_same = self.write("prev.json", pw(expected=10, flaky=1, flaky_titles=["wobbly"]))
        rc, err = self.base("playwright", cur, "e2e", "--prev", prev_same, "--fail-repeat-flaky")
        self.assertEqual(rc, 1)
        self.assertIn("wobbly", err)
        prev_other = self.write("prev2.json", pw(expected=10, flaky=1, flaky_titles=["different"]))
        self.assertEqual(self.base("playwright", cur, "e2e", "--prev", prev_other, "--fail-repeat-flaky")[0], 0)

    def test_skipped_lane_is_not_zero_of_n(self):
        rc, _ = self.run_w("playwright", os.path.join(self.d, "absent.json"), "--lane", "e2e",
                           "--floors", self.floors, "--only-if", "false")
        self.assertEqual(rc, 0)
        rc, _ = self.run_w("playwright", os.path.join(self.d, "absent.json"), "--lane", "e2e",
                           "--floors", self.floors, "--only-if", "true")
        self.assertEqual(rc, 1)

    def test_unknown_lane_has_no_floor(self):
        rc, err = self.run_w("playwright", self.write("r.json", pw()), "--lane", "ghost", "--floors", self.floors)
        self.assertEqual(rc, 1)
        self.assertIn("no positive integer", err)

    def test_vitest(self):
        ok = {"numPassedTests": 6, "numFailedTests": 0, "numTotalTests": 6, "numFailedTestSuites": 0, "success": True}
        self.assertEqual(self.base("vitest", self.write("v.json", ok), "vt")[0], 0)
        bad = dict(ok, numFailedTests=1, success=False)
        self.assertEqual(self.base("vitest", self.write("v2.json", bad), "vt")[0], 1)
        few = dict(ok, numPassedTests=2, numTotalTests=2)
        self.assertEqual(self.base("vitest", self.write("v3.json", few), "vt")[0], 1)

    def test_nextest_junit(self):
        def xml(*cases):
            return '<testsuites>' + '<testsuite name="x">' + ''.join(cases) + '</testsuite></testsuites>'
        ok = xml('<testcase classname="a" name="t1"/>', '<testcase classname="a" name="t2"/>',
                 '<testcase classname="a" name="t3"><skipped/></testcase>')
        self.assertEqual(self.base("nextest-junit", self.write("j.xml", None, raw=ok), "nx")[0], 0)
        bad = xml('<testcase classname="a" name="t1"/>', '<testcase classname="a" name="t2"><failure/></testcase>')
        self.assertEqual(self.base("nextest-junit", self.write("j2.xml", None, raw=bad), "nx")[0], 1)
        self.assertEqual(self.base("nextest-junit", self.write("j3.xml", None, raw="<testsuites/>"), "nx")[0], 1)

    def test_junit_alias(self):
        xml = ('<testsuites><testsuite name="a">'
               '<testcase classname="tap" name="ok1"/>'
               '<testcase classname="tap" name="ok2"/>'
               '<testcase classname="tap" name="ok3"/>'
               '<testcase classname="tap" name="bad"><failure message="boom"/></testcase></testsuite></testsuites>')
        res = witness.nextest_junit(self.write("j4.xml", None, raw=xml))
        self.assertEqual(res["executed"], 3)
        self.assertEqual(res["failed"], 1)
        rc, err = self.base("junit", self.write("j5.xml", None, raw=xml), "e2e")
        self.assertEqual(rc, 1)
        self.assertIn("floor is 10", err)

    def test_parts_playwright_green(self):
        # each shard alone is below the floor of 10: only the sum is green
        self.part("s1/pw.json", shard(pw(expected=6), 1, 2))
        d = self.part("s2/pw.json", shard(pw(expected=5), 2, 2))
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "2")[0], 0)
        self.part("s2/pw.json", shard(pw(expected=3), 2, 2))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("only 9 executed", err)

    def test_parts_playwright_missing_shard(self):
        # 12 executed would clear the floor: the missing shard alone is the failure
        d = self.part("s1/pw.json", shard(pw(expected=12), 1, 2))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("expected 2 part report(s)", err)
        self.assertIn(os.path.join("s1", "pw.json"), err)
        rc, err = self.base("playwright", os.path.join(self.d, "no-such-dir"), "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("not a directory", err)

    def test_parts_playwright_duplicate_shard(self):
        self.part("s1/pw.json", shard(pw(expected=6), 1, 2))
        d = self.part("s2/pw.json", shard(pw(expected=6), 1, 2))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("shard 1/2 reported twice", err)

    def test_parts_playwright_wrong_total(self):
        self.part("s1/pw.json", shard(pw(expected=6), 1, 3))
        d = self.part("s2/pw.json", shard(pw(expected=6), 2, 3))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("`config.shard.total` is 3", err)
        self.part("s1/pw.json", shard(pw(expected=6), 1, 2))
        self.part("s2/pw.json", shard(pw(expected=6), 3, 2))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("`config.shard.current` is 3", err)

    def test_parts_playwright_failure_in_one_shard(self):
        self.part("s1/pw.json", shard(pw(expected=10), 1, 2))
        d = self.part("s2/pw.json", shard(pw(expected=10, unexpected=1), 2, 2))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("1 failed/unexpected", err)
        self.part("s2/pw.json", shard(pw(expected=10, errors=[{"message": "globalSetup blew up"}]), 2, 2))
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "2")[0], 1)

    def test_parts_playwright_garbled_part_names_the_file(self):
        self.part("s1/pw.json", shard(pw(expected=10), 1, 2))
        d = self.part("s2/pw.json", None, raw="{not json")
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn(os.path.join("s2", "pw.json"), err)
        self.assertIn("not valid JSON", err)

    def test_parts_playwright_merged_out_roundtrips(self):
        self.part("s1/pw.json", shard(pw(expected=6, skipped=2), 1, 2))
        d = self.part("s2/pw.json", shard(pw(expected=5, flaky=1, skipped=1, flaky_titles=["wobbly"]), 2, 2))
        out = os.path.join(self.d, "witness", "nested", "pw-e2e.json")
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "2", "--merged-out", out)[0], 0)
        with open(out) as fh:
            merged = json.load(fh)
        self.assertEqual(merged["stats"], {"expected": 11, "unexpected": 0, "flaky": 1, "skipped": 3})
        self.assertEqual(len(merged["suites"]), 2)
        self.assertEqual(merged["errors"], [])
        res = witness.playwright(out)
        self.assertEqual(res, dict(executed=12, failed=0, skipped=3, flaky=["a.spec.ts > wobbly [chromium]"]))
        # the merged report is itself a valid single report for the lane
        self.assertEqual(self.base("playwright", out)[0], 0)

    def test_parts_playwright_merged_out_written_for_a_red_run(self):
        # the next run's --prev must see this run's flaky names even when it went red
        self.part("s1/pw.json", shard(pw(expected=10, unexpected=1, bad_status="unexpected"), 1, 2))
        d = self.part("s2/pw.json", shard(pw(expected=5, flaky=1, flaky_titles=["wobbly"],
                                             errors=[{"message": "boom"}]), 2, 2))
        out = os.path.join(self.d, "witness", "pw-e2e.json")
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "2", "--merged-out", out)[0], 1)
        with contextlib.redirect_stderr(io.StringIO()):
            res = witness.playwright(out)
        self.assertEqual(res["failed"], 2)
        self.assertEqual(res["flaky"], ["a.spec.ts > wobbly [chromium]"])

    def test_parts_repeat_flaky_through_merged_prev(self):
        self.part("s1/pw.json", shard(pw(expected=6), 1, 2), root="prev-parts")
        prev_dir = self.part("s2/pw.json", shard(pw(expected=5, flaky=1, flaky_titles=["wobbly"]), 2, 2),
                             root="prev-parts")
        prev = os.path.join(self.d, "prev", "pw-e2e.json")
        self.assertEqual(self.base("playwright", prev_dir, "e2e", "--parts", "2", "--merged-out", prev)[0], 0)
        # the repeat lands in the OTHER shard this time: only the union finds it
        self.part("s1/pw.json", shard(pw(expected=6, flaky=1, flaky_titles=["wobbly"]), 1, 2))
        d = self.part("s2/pw.json", shard(pw(expected=5), 2, 2))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2", "--prev", prev, "--fail-repeat-flaky")
        self.assertEqual(rc, 1)
        self.assertIn("wobbly", err)
        self.part("s1/pw.json", shard(pw(expected=6, flaky=1, flaky_titles=["different"]), 1, 2))
        self.assertEqual(
            self.base("playwright", d, "e2e", "--parts", "2", "--prev", prev, "--fail-repeat-flaky")[0], 0)
        # an old unsharded report still works as --prev
        old = self.write("old.json", pw(expected=10, flaky=1, flaky_titles=["different"]))
        rc, err = self.base("playwright", d, "e2e", "--parts", "2", "--prev", old, "--fail-repeat-flaky")
        self.assertEqual(rc, 1)
        self.assertIn("different", err)

    def test_parts_single_part_without_config_shard(self):
        d = self.part("only/pw.json", pw())
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "1")[0], 0)
        self.part("only/pw.json", dict(pw(), config={"shard": None}))
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "1")[0], 0)
        self.part("only/pw.json", shard(pw(), 1, 1))
        self.assertEqual(self.base("playwright", d, "e2e", "--parts", "1")[0], 0)
        # an unsharded report is not one of two shards
        self.part("only/pw.json", shard(pw(), 1, 2))
        self.part("other/pw.json", pw())
        rc, err = self.base("playwright", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("no `config.shard`", err)

    def test_parts_junit_summed_against_floor(self):
        self.part("unit/junit.xml", None, raw=junit(*(f"u{i}" for i in range(6)), classname="lib"))
        d = self.part("rest/junit.xml", None, raw=junit(*(f"r{i}" for i in range(5)), classname="it"))
        # siblings a leg uploads next to its report are not parts
        self.part("unit/overrides.json", [])
        self.part("unit/cargo-timing.html", None, raw="<html/>")
        for kind in ("nextest-junit", "junit"):
            self.assertEqual(self.base(kind, d, "e2e", "--parts", "2")[0], 0, kind)
        self.part("rest/junit.xml", None, raw=junit("r0", "r1", "r2", classname="it"))
        rc, err = self.base("nextest-junit", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("only 9 executed", err)
        self.part("rest/junit.xml", None, raw=(
            '<testsuites><testsuite name="x">'
            + ''.join(f'<testcase classname="it" name="r{i}"/>' for i in range(5))
            + '<testcase classname="it" name="bad"><failure/></testcase></testsuite></testsuites>'))
        rc, err = self.base("nextest-junit", d, "e2e", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("1 failed/unexpected", err)

    def test_parts_junit_duplicate_identity(self):
        self.part("unit/junit.xml", None, raw=junit("t1", "t2"))
        d = self.part("rest/junit.xml", None, raw=junit("t2", "t3"))
        rc, err = self.base("nextest-junit", d, "nx", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn("a::t2", err)
        self.assertNotIn("a::t1", err)
        # the same name under another classname (another test binary) is another test
        self.part("rest/junit.xml", None, raw=junit("t2", "t3", classname="b"))
        self.assertEqual(self.base("nextest-junit", d, "nx", "--parts", "2")[0], 0)

    def test_parts_junit_empty_or_garbled_part(self):
        self.part("unit/junit.xml", None, raw=junit("t1", "t2", "t3"))
        d = self.part("rest/junit.xml", None, raw="<testsuites/>")
        rc, err = self.base("nextest-junit", d, "nx", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn(os.path.join("rest", "junit.xml"), err)
        self.assertIn("no <testcase>", err)
        self.part("rest/junit.xml", None, raw="<testsuites>")
        rc, err = self.base("nextest-junit", d, "nx", "--parts", "2")
        self.assertEqual(rc, 1)
        self.assertIn(os.path.join("rest", "junit.xml"), err)
        self.assertIn("not valid XML", err)

    def test_parts_wrong_number_of_parts(self):
        self.part("unit/junit.xml", None, raw=junit("t1", "t2"))
        d = self.part("rest/junit.xml", None, raw=junit("t3", "t4"))
        for n in ("1", "3"):
            rc, err = self.base("nextest-junit", d, "nx", "--parts", n)
            self.assertEqual(rc, 1, n)
            self.assertIn(f"expected {n} part report(s) (*.xml), found 2", err)
            self.assertIn(os.path.join("unit", "junit.xml"), err)
            self.assertIn(os.path.join("rest", "junit.xml"), err)
        rc, err = self.base("nextest-junit", d, "nx", "--parts", "0")
        self.assertEqual(rc, 1)
        self.assertIn("--parts must be >= 1", err)
        self.assertEqual(self.base("nextest-junit", d, "nx", "--parts", "2")[0], 0)

    def test_parts_vitest_rejected(self):
        ok = {"numPassedTests": 6, "numFailedTests": 0, "numTotalTests": 6, "numFailedTestSuites": 0, "success": True}
        d = self.part("v/v.json", ok)
        rc, err = self.base("vitest", d, "vt", "--parts", "1")
        self.assertEqual(rc, 1)
        self.assertIn("vitest", err)

    def test_parts_skipped_lane_has_no_parts(self):
        empty = os.path.join(self.d, "empty")
        os.mkdir(empty)
        for d in (empty, os.path.join(self.d, "never-downloaded")):
            rc, _ = self.run_w("playwright", d, "--lane", "e2e", "--floors", self.floors,
                               "--only-if", "false", "--parts", "6")
            self.assertEqual(rc, 0, d)
        rc, err = self.run_w("playwright", empty, "--lane", "e2e", "--floors", self.floors,
                             "--only-if", "true", "--parts", "6")
        self.assertEqual(rc, 1)
        self.assertIn("found 0", err)

    def test_committed_floors_are_wellformed(self):
        import tomllib
        here = os.path.dirname(os.path.abspath(__file__))
        with open(os.path.join(here, "..", "..", "ci", "test-floors.toml"), "rb") as fh:
            f = tomllib.load(fh)
        for lane in ("e2e", "code-e2e", "nextest", "web-vitest", "web-code-vitest"):
            self.assertGreater(f[lane]["executed"], 0, lane)


if __name__ == "__main__":
    unittest.main(verbosity=1)
