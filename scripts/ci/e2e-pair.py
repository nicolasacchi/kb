#!/usr/bin/env python3
"""Run several shards of a Playwright suite side by side on one runner.

One shard leaves most of a 4 vCPU runner idle. Measured on the root suite: a
shard alone took 420 s, two together 448 and 496 s, three 651 s with a failure
and the CPU full. So ci.yml gives every runner two.

  cut SUITE --shards K+K --list FILE --out DIR
      `e2e-shards.py cut` for each shard: its environment goes to
      DIR/results/<K>/cut.env and the list of tests to DIR/witness/<K>/units.txt.
  run SUITE --shards K+K --out DIR [--goldens DIR] -- COMMAND...
      start COMMAND once per shard, with `--shard` and `--output` appended and
      the environment of cut.env, and wait for all of them. The first shard uses
      the suite's own ports, each other one a KB_E2E_PORT_OFFSET. Exit 1 when a
      shard failed, was killed or left no JSON report of its own.

      Everything stays apart per shard: DIR/witness/<K>/ holds what ci-gate
      reads (units.txt, pw-SUITE.json), DIR/results/<K>/ what a person reads
      (playwright-output.log, test-results/). A shard's log is printed as one
      group when that shard ends, so its annotations appear, and a line every
      --progress seconds names the shards still running.

      --goldens DIR regenerates the snapshots. The shards then run one after
      another: they share a checkout, and e2e-snapshots-merge.py can only tell
      which shard wrote a file when each starts from the committed trees.

      Started with `exec`, because the runner signals only the first process of
      a step. On SIGINT or SIGTERM (a cancelled or timed-out step) the logs of
      the unfinished shards are printed: nothing else shows where one hung.
  --self-test

Stdlib only.
"""
import argparse
import importlib.util
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
POLL = 0.2
# The runner kills a step 7.5 s after its SIGINT.
GRACE = 4


def shard_numbers(text):
    if not re.fullmatch(r"[1-9]\d*(\+[1-9]\d*)*", text):
        raise argparse.ArgumentTypeError(f"{text!r} is not a list like 1+6")
    numbers = [int(k) for k in text.split("+")]
    if len(set(numbers)) != len(numbers):
        raise argparse.ArgumentTypeError(f"{text!r} names a shard twice")
    return numbers


def results_dir(out, number):
    return os.path.join(out, "results", str(number))


def witness_dir(out, number):
    return os.path.join(out, "witness", str(number))


def say(data):
    sys.stdout.buffer.write(data if isinstance(data, bytes) else (data + "\n").encode())
    sys.stdout.buffer.flush()


def clock(seconds):
    return f"{int(seconds) // 60}m{int(seconds) % 60:02d}s"


def cut(suite, numbers, listing, out):
    for number in numbers:
        os.makedirs(results_dir(out, number), exist_ok=True)
        with open(os.path.join(results_dir(out, number), "cut.env"), "wb") as env:
            code = subprocess.run([sys.executable, os.path.join(HERE, "e2e-shards.py"), "cut", suite, "--shard", str(number), "--list", listing,
                                   "--units-out", os.path.join(witness_dir(out, number), "units.txt")], stdout=env).returncode
        if code:
            return code
    return 0


class Shard:
    def __init__(self, suite, number, slot, out):
        self.number, self.out = number, out
        with open(os.path.join(results_dir(out, number), "cut.env"), encoding="utf-8") as fh:
            self.env = dict(line.rstrip("\n").split("=", 1) for line in fh)
        self.env["KB_WITNESS_DIR"] = witness_dir(out, number)
        self.env["KB_E2E_PORT_OFFSET"] = str(100 * slot)
        self.name = f"shard {self.env['KB_E2E_SHARD']}"
        self.log = os.path.join(results_dir(out, number), "playwright-output.log")
        self.report = os.path.join(witness_dir(out, number), f"pw-{suite}.json")

    def start(self, command):
        argv = [*command, f"--shard={self.env['KB_E2E_SHARD']}", "--output", os.path.join(results_dir(self.out, self.number), "test-results")]
        self.began = time.monotonic()
        # A report of an earlier run in the same directory would pass for this one's.
        if os.path.exists(self.report):
            os.remove(self.report)
        with open(self.log, "wb") as log:
            # A session of its own, so that a signal reaches the daemon too. The
            # browsers are in groups of their own: Playwright ends them on SIGINT.
            self.proc = subprocess.Popen(argv, env={**os.environ, **self.env}, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)

    def problem(self):
        """Why this ended shard is red, or None. The exit status is not enough:
        a run that wrote no report proves nothing."""
        code = self.proc.returncode
        if code < 0:
            return f"killed by {signal.Signals(-code).name}"
        if code:
            return f"exit status {code}"
        try:
            with open(self.report, encoding="utf-8") as fh:
                ran = json.load(fh)["config"]["shard"]
            ran = f"{ran['current']}/{ran['total']}"
        except (OSError, ValueError, KeyError, TypeError) as exc:
            return f"exit status 0, but no usable report ({type(exc).__name__}: {exc})"
        return None if ran == self.env["KB_E2E_SHARD"] else f"exit status 0, but its report is of shard {ran}"

    def finish(self, stopped=None):
        """Print the log as a group; True when the shard is green."""
        # A killed Playwright leaves its daemon running beside the other shard.
        self.signal(signal.SIGKILL)
        self.proc.wait()
        problem = f"stopped by {stopped} before it ended" if stopped else self.problem()
        verdict = f"{self.name}: {problem or 'passed'}, {clock(time.monotonic() - self.began)}"
        say(f"::group::{verdict}")
        with open(self.log, "rb") as fh:
            say(fh.read())
        # The log may end without a newline, and a command must start its line.
        say("\n::endgroup::")
        say(f"::error::{verdict}" if problem else verdict)
        return not problem

    def signal(self, signum):
        try:
            os.killpg(self.proc.pid, signum)
        except ProcessLookupError:
            pass


class Stop:
    """The first SIGINT or SIGTERM, as a flag: an exception could tear a log in two."""

    name = None

    def __init__(self):
        for signum in (signal.SIGINT, signal.SIGTERM):
            signal.signal(signum, self.set)

    def set(self, signum, _frame):
        self.name = self.name or signal.Signals(signum).name


def run_together(shards, command, every, stop):
    """Whether every shard is green. Returns early, with all of them ended, when `stop` is set."""
    for shard in shards:
        shard.start(command)
    running, green, beat = list(shards), True, time.monotonic() + every
    while running and not stop.name:
        time.sleep(POLL)
        for shard in [s for s in running if s.proc.poll() is not None]:
            running.remove(shard)
            green = shard.finish() and green
        if running and time.monotonic() >= beat:
            beat += every
            say(f"[{clock(time.monotonic() - running[0].began)}] running: {', '.join(s.name for s in running)}")
    if running:
        for shard in running:
            shard.signal(signal.SIGINT)
        end = time.monotonic() + GRACE
        while time.monotonic() < end and any([s.proc.poll() is None for s in running]):
            time.sleep(POLL)
        for shard in running:
            shard.finish(stop.name)
        green = False
    return green


def run(suite, numbers, out, command, goldens, root, every):
    shards = [Shard(suite, number, slot, out) for slot, number in enumerate(numbers)]
    stop = Stop()
    if goldens is None:
        green = run_together(shards, command, every, stop)
    else:
        spec = importlib.util.spec_from_file_location("e2e_snapshots_merge", os.path.join(HERE, "e2e-snapshots-merge.py"))
        merge = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(merge)
        green = True
        for shard in shards:
            # `=all` and not the default `changed`, which keeps every file whose
            # difference stays under the per-pixel colour tolerance.
            green = run_together([shard], [*command, "--update-snapshots=all"], every, stop) and green
            if stop.name:
                break
            # A shard with a failing spec still hands over what it regenerated:
            # ci-gate's verdict says whether to trust it.
            merge.collect(root, goldens, shard.number, suite)
            merge.restore(root, suite)
    return 0 if green else 1


# --- self-test -----------------------------------------------------------------

# Stands in for `npx playwright test`. PLAN says, per shard, what it does; a
# shard meets the others before it does anything, which only shards that run at
# the same time can.
STUB = r"""
import json, os, pathlib, signal, subprocess, sys, time
shard = next(a for a in sys.argv if a.startswith("--shard=")).split("=")[1]
k, n = map(int, shard.split("/"))
plan = json.loads(os.environ["PLAN"])
act = plan["act"][str(k)]
meet = pathlib.Path(plan["meet"])
(meet / str(k)).touch()
print(f"stub argv={sys.argv[1:]} offset={os.environ['KB_E2E_PORT_OFFSET']} weights={os.environ['PWTEST_SHARD_WEIGHTS']}", flush=True)
end = time.time() + 20
while plan["together"] and len(list(meet.iterdir())) < len(plan["act"]):
    if time.time() > end:
        sys.exit("the other shard never started")
    time.sleep(0.02)
if act == "hang":
    print("where it hung", end="", flush=True)
    time.sleep(60)
if act == "killed":
    daemon = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"])
    print(f"daemon {daemon.pid}", flush=True)
    os.kill(os.getpid(), signal.SIGKILL)
if act == "slow":
    time.sleep(1.5)
for path, text in plan.get("write", {}).get(str(k), {}).items():
    old = pathlib.Path(path).read_text() if os.path.exists(path) else None
    print(f"golden was {old}")
    pathlib.Path(path).write_text(text)
os.makedirs(sys.argv[sys.argv.index("--output") + 1])
if act != "no report":
    text = json.dumps({"config": {"shard": {"current": n if act == "other report" else k, "total": n}}})
    pathlib.Path(os.environ["KB_WITNESS_DIR"], "pw-e2e.json").write_text(text[:9] if act == "torn report" else text)
if act == "fail":
    print("::error file=b.spec.ts::b failed")
print(f"end of {k}", end="")
sys.exit(1 if act == "fail" else 0)
"""


def self_test():
    with tempfile.TemporaryDirectory() as tmp:
        stub = os.path.join(tmp, "stub.py")
        with open(stub, "w", encoding="utf-8") as fh:
            fh.write(STUB)
        listing = os.path.join(tmp, "all.json")
        with open(listing, "w", encoding="utf-8") as fh:
            specs = [{"title": "t", "tests": [{"projectName": "chromium"}]}]
            json.dump({"config": {"projects": [{"name": "chromium"}]}, "suites": [{"file": f"{f}.spec.ts", "specs": specs} for f in "abcdefgh"]}, fh)
        cases = 0

        def start(act, together=True, write=None, extra=()):
            nonlocal cases
            cases += 1
            out, meet = os.path.join(tmp, f"out{cases}"), os.path.join(tmp, f"meet{cases}")
            os.mkdir(meet)
            # what an earlier run in the same directory would have left
            for k in act:
                os.makedirs(witness_dir(out, k))
                with open(os.path.join(witness_dir(out, k), "pw-e2e.json"), "w", encoding="utf-8") as fh:
                    json.dump({"config": {"shard": {"current": k, "total": 6}}}, fh)
            me = [sys.executable, os.path.abspath(__file__)]
            shards = "+".join(map(str, act))
            subprocess.run([*me, "cut", "e2e", "--shards", shards, "--list", listing, "--out", out], check=True, stderr=subprocess.DEVNULL)
            plan = {"act": act, "meet": meet, "together": together, "write": write or {}}
            return out, subprocess.Popen([*me, "run", "e2e", "--shards", shards, "--out", out, "--progress", "0.5", *extra, "--", sys.executable, stub],
                                         env={**os.environ, "PLAN": json.dumps(plan)}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

        def ended(proc):
            text = proc.communicate(timeout=60)[0].decode()
            return proc.returncode, text

        def groups(text):
            return re.findall(r"^::group::(shard \d+/6: [^\n]*), \d+m\d\ds\n(.*?)\n::endgroup::$", text, re.M | re.S)

        # What each pair must end with; the neighbour of a bad shard is slower
        # than it, so it also proves that nothing cancels it.
        pairs = [
            ({1: "ok", 6: "ok"}, 0, {1: "passed", 6: "passed"}),
            ({1: "fail", 6: "slow"}, 1, {1: "exit status 1", 6: "passed"}),
            ({1: "slow", 6: "fail"}, 1, {1: "passed", 6: "exit status 1"}),
            ({1: "fail", 6: "fail"}, 1, {1: "exit status 1", 6: "exit status 1"}),
            ({1: "killed", 6: "slow"}, 1, {1: "killed by SIGKILL", 6: "passed"}),
            ({1: "slow", 6: "no report"}, 1, {1: "passed", 6: "exit status 0, but no usable report"}),
            ({1: "torn report", 6: "slow"}, 1, {1: "exit status 0, but no usable report", 6: "passed"}),
            ({1: "other report", 6: "slow"}, 1, {1: "exit status 0, but its report is of shard 6/6", 6: "passed"}),
        ]
        for (act, want, verdicts), (out, proc) in zip(pairs, [start(act) for act, _, _ in pairs]):
            code, text = ended(proc)
            assert code == want, (act, code, text)
            found = dict(groups(text))
            assert len(found) == 2 == text.count("::group::"), (act, text)
            for slot, (k, how) in enumerate(act.items()):
                title = next(t for t in found if t.startswith(f"shard {k}/6: "))
                assert title.startswith(f"shard {k}/6: {verdicts[k]}"), (act, title)
                assert (f"\n::error::{title}" in text) == (verdicts[k] != "passed"), (act, text)
                log = found[title]
                assert f"offset={100 * slot} " in log and f"--shard={k}/6" in log, (act, log)
                assert (f"\nend of {k}" in log) == (how != "killed"), (act, log)
                assert ("\n::error file=b.spec.ts::b failed\n" in log) == (how == "fail"), (act, log)
                with open(os.path.join(results_dir(out, k), "playwright-output.log"), encoding="utf-8") as fh:
                    assert fh.read() == log, act
                assert os.path.isdir(os.path.join(results_dir(out, k), "test-results")) == (how != "killed"), act
                want_files = ["units.txt"] if how in ("killed", "no report") else ["pw-e2e.json", "units.txt"]
                assert sorted(os.listdir(witness_dir(out, k))) == want_files, act
                if how == "killed":
                    pid, end = int(re.search(r"^daemon (\d+)$", log, re.M).group(1)), time.monotonic() + 10
                    while os.path.exists(f"/proc/{pid}"):
                        assert time.monotonic() < end, "the daemon of a killed shard still runs"
                        time.sleep(POLL)
            if "slow" in act.values():
                slow = next(k for k, how in act.items() if how == "slow")
                assert re.search(rf"^\[\d+m\d\ds\] running: .*shard {slow}/6", text, re.M), (act, text)

        # A cancelled step: the finished shard is reported once, the hung one
        # is stopped and its log shows where.
        for signum in (signal.SIGINT, signal.SIGTERM):
            out, proc = start({1: "hang", 6: "ok"})
            head = b""
            while b"::endgroup::" not in head:
                line = proc.stdout.readline()
                assert line, head
                head += line
            proc.send_signal(signum)
            code, text = ended(proc)
            found = groups(head.decode() + text)
            assert code == 1 and len(found) == 2 and found[0][0] == "shard 6/6: passed", (code, found)
            assert found[1][0] == f"shard 1/6: stopped by {signum.name} before it ended" and "where it hung" in found[1][1], found

        # Goldens: one shard at a time, each on the committed file, and each
        # hands over its own version, so the merge still sees a double write.
        repo, goldens = os.path.join(tmp, "repo"), os.path.join(tmp, "goldens")
        tree = os.path.join("tests", "e2e", "__snapshots__")
        os.makedirs(os.path.join(repo, tree))
        both, new = os.path.join(repo, tree, "both.png"), os.path.join(repo, tree, "new.png")
        with open(both, "w", encoding="utf-8") as fh:
            fh.write("committed")
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "maintenance.auto=false"]
        for cmd in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "goldens"]):
            subprocess.run(git + cmd, check=True)
        _, proc = start({1: "fail", 6: "ok"}, together=False, write={1: {both: "one", new: "one"}, 6: {both: "six"}}, extra=("--goldens", goldens, "--root", repo))
        code, text = ended(proc)
        assert code == 1 and text.count("golden was committed") == 2 and text.count("golden was None") == 1, text
        assert text.count("--update-snapshots=all") == 2, text
        handed = {}
        for path, _, names in os.walk(goldens):
            for name in names:
                with open(os.path.join(path, name), encoding="utf-8") as fh:
                    handed[os.path.relpath(os.path.join(path, name), goldens)] = fh.read()
        assert handed == {os.path.join("e2e-snapshots-shard-1", tree, "both.png"): "one", os.path.join("e2e-snapshots-shard-1", tree, "new.png"): "one",
                          os.path.join("e2e-snapshots-shard-6", tree, "both.png"): "six"}, handed

    for bad in ("", "1 6", "1+", "0+1", "1+1"):
        try:
            shard_numbers(bad)
        except argparse.ArgumentTypeError:
            continue
        raise AssertionError(f"--shards {bad!r} was accepted")
    print("e2e-pair self-test: ok")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    sub = ap.add_subparsers(dest="cmd")
    for name in ("cut", "run"):
        p = sub.add_parser(name)
        p.add_argument("suite")
        p.add_argument("--shards", type=shard_numbers, required=True)
        p.add_argument("--out", required=True)
        if name == "cut":
            p.add_argument("--list", required=True)
        else:
            p.add_argument("--goldens")
            p.add_argument("--root", default=ROOT)
            p.add_argument("--progress", type=float, default=30)
            p.add_argument("command", nargs="+")
    args = ap.parse_args()
    if args.self_test:
        self_test()
        return 0
    if args.cmd is None:
        ap.error("one of cut, run or --self-test is required")
    if args.cmd == "cut":
        return cut(args.suite, args.shards, args.list, args.out)
    return run(args.suite, args.shards, args.out, args.command, args.goldens, args.root, args.progress)


if __name__ == "__main__":
    sys.exit(main())
