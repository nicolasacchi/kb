#!/usr/bin/env python3
"""The results check of ci.yml's `ci-gate`: may this set of job results merge?

Every needed job must have succeeded. `skipped` passes only for the jobs of
SKIPPABLE, which are skipped at job level from an output of build-fast, and only
while build-fast succeeded and that output is exactly `false`. An empty output
means build-fast died before its verdicts, or the output lost its name: that is
no evidence for a skip, and a succeeded build-fast with an undecided output is
itself a failure. scripts/ci/selfcheck.py (check 15) compares SKIPPABLE with the
jobs and with build-fast.

Usage:
  RESULTS='<toJSON(needs)>' gate-results.py   exit 1, naming every bad job
  gate-results.py --self-test
"""
import json
import os
import subprocess
import sys

PRODUCER = "build-fast"
# job that may report `skipped` -> the output of PRODUCER that must then be `false`
SKIPPABLE = {"e2e-shard": "e2e", "term-e2e": "term_e2e", "code-e2e": "code_e2e"}


def judge(needs):
    """(accepted skips, problems) of the `needs` context, one line each."""
    if PRODUCER not in needs:
        return [], [f"the results name no {PRODUCER}: nothing says which skips are decided"]
    result = needs[PRODUCER]["result"]
    built = result == "success"
    outputs = needs[PRODUCER].get("outputs") or {}
    notes, bad = [], []
    if built:
        bad += [f"{PRODUCER}: succeeded, but its output {key} is {outputs.get(key)!r} (expected 'true' or 'false')"
                for key in SKIPPABLE.values() if outputs.get(key) not in ("true", "false")]
    for job, need in sorted(needs.items()):
        if need["result"] == "success":
            continue
        key = SKIPPABLE.get(job)
        if need["result"] != "skipped":
            bad.append(f"{job}: {need['result']}")
        elif key is None:
            bad.append(f"{job}: skipped (only {', '.join(SKIPPABLE)} may be, on {PRODUCER}'s verdict)")
        elif built and outputs.get(key) == "false":
            notes.append(f"{job}: skipped on evidence ({PRODUCER} output {key} is false)")
        else:
            bad.append(f"{job}: skipped, but {PRODUCER} is {result!r} and its output {key} is {outputs.get(key)!r}")
    return notes, bad


def self_test():
    """Runs this file as ci-gate does, so the exit code is what is tested."""
    failures = []
    count = 0

    def gate(label, want, results=None, outputs=None, raw=None):
        nonlocal count
        count += 1
        jobs = {job: {"result": "success", "outputs": {}} for job in (PRODUCER, "workspace-test", "code-test", *SKIPPABLE)}
        jobs[PRODUCER]["outputs"] = {**dict.fromkeys(SKIPPABLE.values(), "true"), **(outputs or {})}
        for job, result in (results or {}).items():
            jobs[job]["result"] = result
        env = {**os.environ, "RESULTS": json.dumps(jobs) if raw is None else raw}
        res = subprocess.run([sys.executable, os.path.abspath(__file__)], env=env, capture_output=True, text=True)
        named = all(job in res.stdout + res.stderr for job in results or ())
        if res.returncode != want or not named:
            failures.append(f"{label}: want exit {want} and every job named, got {res.returncode}: {(res.stdout + res.stderr).strip()[-300:]}")

    gate("every job succeeded", 0)
    gate("nothing to skip, every output false", 0, outputs=dict.fromkeys(SKIPPABLE.values(), "false"))
    gate("every skippable job skipped on its output", 0, dict.fromkeys(SKIPPABLE, "skipped"), dict.fromkeys(SKIPPABLE.values(), "false"))
    for job, key in SKIPPABLE.items():
        skipped = {job: "skipped"}
        gate(f"{job} skipped on evidence", 0, skipped, {key: "false"})
        for value in ("true", "", None, "False", "FALSE", "0", " false", "false\n"):
            gate(f"{job} skipped, output {value!r}", 1, skipped, {key: value})
        others = {k: "false" for k in SKIPPABLE.values() if k != key}
        gate(f"{job} skipped on the outputs of the other lanes", 1, skipped, others)
        for result in ("failure", "cancelled", "skipped"):
            for value in ("true", "false", ""):
                gate(f"{job} skipped, {PRODUCER} {result}, output {value!r}", 1, {**skipped, PRODUCER: result}, {key: value})
        for result in ("failure", "cancelled"):
            gate(f"{job} {result}, output false", 1, {job: result}, {key: "false"})
        gate(f"nothing skipped, but {key} is undecided", 1, outputs={key: ""})
    for job in ("workspace-test", "code-test"):
        for result in ("failure", "cancelled", "skipped"):
            gate(f"{job} {result}", 1, {job: result}, dict.fromkeys(SKIPPABLE.values(), "false"))
    gate(f"no {PRODUCER} among the results", 1, raw='{"code-test": {"result": "success", "outputs": {}}}')
    gate("no results", 1, raw="{}")
    gate("an empty RESULTS", 1, raw="")

    for failure in failures:
        print(f"SELFTEST FAIL: {failure}", file=sys.stderr)
    if failures:
        sys.exit(1)  # not `return 1`: the exit status of main() is what the cases test
    print(f"gate-results self-test: {count} cases ok")
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if argv:
        sys.exit("usage: RESULTS=<toJSON(needs)> gate-results.py | gate-results.py --self-test")
    notes, bad = judge(json.loads(os.environ["RESULTS"]))
    for line in notes:
        print(line)
    for line in bad:
        print(line, file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
