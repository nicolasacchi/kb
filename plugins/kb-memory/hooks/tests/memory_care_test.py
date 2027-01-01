"""The cases of test-memory-care.sh. Each has a home, a state folder and fakes of its own."""

import fcntl
import json
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

CARE = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../care/kb-memory-care"))
DAY = 86400
WRITES = ("memory flag", "propose", "tell")

# Every call is written down. What is asked comes from data.json; flags and proposals are added to it.
KB = r'''#!/usr/bin/env python3
import json, os, sys
root = os.environ["FAKE"]
a = sys.argv[1:]
with open(root + "/calls", "a") as f: f.write(json.dumps(a) + "\n")
# As kb does it: with no session in the environment, the last one that left its name.
try: session = open(os.environ.get("XDG_CACHE_HOME", os.environ["HOME"] + "/.cache") + "/kb/current-session").read()
except OSError: session = None
if session: sys.exit("this run counts as session " + session)
d = json.load(open(root + "/data.json"))
def opt(name): return a[a.index(name) + 1]
def out(x): print(json.dumps(x)); sys.exit()
verb = " ".join(a[:2])
if d.get("down") in (a[0], verb): sys.exit(1)
if verb == "memory triage":
    assert opt("--reasons") == "flagged,duplicate"
    out({"items": d["page"]})
if verb == "memory dupes": out({"pairs": d["pairs"]})
if verb == "memory flag":
    d["page"].append({"kb": opt("--kb"), "id": a[2], "reason_kind": "flagged"})
    d["comments"].append({"kb": opt("--kb"), "artifact_id": a[2], "status": "open", "body": "[kb-flag] " + opt("--reason")})
    json.dump(d, open(root + "/data.json", "w")); sys.exit()
if verb == "proposals list": out({"items": d["queue"]})
if verb == "comments list": out(d["comments"])
if verb == "sessions list": out({"sessions": d["sessions"]})
if verb == "sessions show": out({"commits": [{"kind": "commit", "subject": "fix: the cache"}], "decisions": []})
if verb == "slate ls":
    if "--slate" not in a: sys.exit("no slate slug: not in a git repo")
    out(d["boards"])
if verb == "slate open": out({"sections": {"found_idea": d["posts"], "tried": []}})
if a[0] == "status": out({"kbs": [{"name": "memory"}, {"name": "memory-demo"}]})
if a[0] == "cat": print("<html><head><title>x</title></head><body><p>" + d["memories"][a[-1]]["text"] + "</p></body></html>"); sys.exit()
if a[0] == "recall":
    hits = [{"kb": "memory", "id": i, "title": m["title"], "pinned": m.get("pinned", False), "linked_kbs": m.get("links", []),
             "age_days": m["age"], "vector_distance": d.get("near", 1.0)} for i, m in d["memories"].items() if not m.get("replaced")]
    out({"hits": hits})
if a[0] == "propose":
    d["queue"].append({"id": "p_%d" % len(d["queue"]), "kb": opt("--kb"), "session_id": "s"})
    json.dump(d, open(root + "/data.json", "w"))
    out(d["queue"][-1])
if a[0] == "tell": print("Sent to 1 device."); sys.exit()
sys.exit("unexpected " + verb)
'''

MODEL = r'''#!/usr/bin/env python3
import json, os, sys
root = os.environ["FAKE"]
name = os.path.basename(sys.argv[0])
with open(root + "/model", "a") as f: f.write(json.dumps({"argv": sys.argv, "in": sys.stdin.read(), "cwd": os.listdir("."), "env": sorted(os.environ)}) + "\n")
said = json.load(open(root + "/says.json"))
if name == "claude": print(json.dumps({"structured_output": said, "total_cost_usd": 0.01, "is_error": False}))
else: print("Here it is:\n" + json.dumps(said))
'''


def memory(title, age, text="A synthetic fact.", **more):
    return {"title": title, "age": age, "text": text, **more}


def pair(a, b):
    return {"kb_a": "memory", "kb_b": "memory", "id_a": a, "id_b": b, "title_a": a, "title_b": b, "cosine": 0.85}


WHY = "The newer note names the port that is used now."


class Care(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = tmp.name
        self.home = os.path.join(self.root, "home")
        os.makedirs(self.home + "/.cache/kb")
        Path(self.home, ".cache/kb/current-session").write_text("somebody-else")
        os.makedirs(os.path.join(self.root, "bin"))
        for name, text in (("kb", KB), ("claude", MODEL), ("omp", MODEL)):
            path = os.path.join(self.root, "bin", name)
            with open(path, "w") as f:
                f.write(text)
            os.chmod(path, 0o755)
        self.data(
            page=[], queue=[], comments=[], sessions=[], boards=[], posts=[], pairs=[pair("old", "new")],
            memories={"old": memory("The port is 80", 20), "new": memory("The port is 81", 2)},
        )
        self.says({"n": "P1", "verdict": "contradicts", "why": WHY})

    def data(self, **more):
        path = Path(self.root, "data.json")
        data = json.loads(path.read_text()) if path.exists() else {}
        path.write_text(json.dumps({**data, **more}))

    def says(self, *choices):
        Path(self.root, "says.json").write_text(json.dumps({"choices": [{"lost": "", **c} if isinstance(c, dict) else c for c in choices]}))

    def care(self, *args, code=0, **env):
        for name in ("calls", "model"):
            open(os.path.join(self.root, name), "w").close()
        done = subprocess.run(
            [CARE, *args], capture_output=True, text=True, timeout=60,
            env={"PATH": self.root + "/bin:" + os.environ["PATH"], "HOME": self.home, "FAKE": self.root, **env},
        )
        self.assertEqual(done.returncode, code, done.stdout + done.stderr)
        self.assertEqual(done.stderr, "")
        return done.stdout

    def lines(self, name):
        return [json.loads(line) for line in Path(self.root, name).read_text().splitlines()]

    def writes(self):
        return [c for c in self.lines("calls") if c[0] in WRITES or " ".join(c[:2]) in WRITES]

    def ledger(self):
        return json.loads(Path(self.home, ".local/state/kb-memory-care/ledger.json").read_text())

    def test_the_older_one_is_proposed_once_with_one_message(self):
        out = self.care()
        flag, tell = self.writes()
        self.assertEqual(flag[:5], ["memory", "flag", "old", "--kb", "memory"])
        self.assertTrue(flag[6].startswith("No longer true: the newer \u201cThe port is 81\u201d ("), flag[6])
        self.assertTrue(flag[6].endswith(WHY))
        self.assertEqual(tell, ["tell", "--memories", "1"])
        self.assertIn("brought 1 (contradicts)", out)
        self.assertNotIn("port", out)
        # Answered with no: the report is closed. It does not come again, and nobody is told anything.
        self.data(page=[], comments=[{"kb": "memory", "artifact_id": "old", "status": "resolved", "body": "[kb-flag] x"}])
        self.assertIn("not now", self.care())
        self.care("--now")
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.lines("model"), [])
        # Also when kb has forgotten that there was a report.
        self.data(comments=[])
        self.care("--now")
        self.assertEqual(self.writes(), [])

    def test_a_dry_run_writes_nothing(self):
        out = self.care("--dry-run")
        self.assertIn("contradicts [Memory, To check] memory/old", out)
        self.assertEqual(self.writes(), [])
        self.assertEqual(os.listdir(os.path.join(self.home, ".local/state/kb-memory-care")), ["lock"])

    def test_nothing_found_is_silence_and_costs_nothing(self):
        self.data(pairs=[])
        self.assertIn("brought 0 (nothing)", self.care())
        self.assertEqual((self.writes(), self.lines("model")), ([], []))

    def test_what_the_model_passed_over_is_not_asked_again(self):
        self.says()
        self.care()
        self.assertEqual((self.writes(), len(self.lines("model"))), ([], 1))
        self.care("--now")
        self.assertEqual(self.lines("model"), [])

    def test_never_more_than_three_and_one_of_each_kind_first(self):
        old = {f"o{n}": memory(f"Old thing {n}", 30 + n) for n in range(4)}
        new = {f"n{n}": memory(f"New thing {n}", 3 + n) for n in range(4)}
        post = {"id": "e1", "kind": "found", "line": "The cache has to be warm.", "age_secs": 8 * DAY, "who": {"session_id": "abc-1"}}
        self.data(
            memories={**old, **new}, pairs=[pair(f"o{n}", f"n{n}") for n in range(4)],
            page=[{"kb": "memory", "id": "z", "reason_kind": "flagged"}, {"kb": "sessions", "id": "y", "reason_kind": "duplicate"}],
            boards=[{"slug": "demo", "closed": False, "updated_unix": time.time()}], posts=[post],
        )
        keep = {"n": "B1", "verdict": "keep", "why": WHY, "title": "The cache has to be warm first", "memory": "A cold cache makes the first answer slow. " * 3}
        self.says({"n": "P1", "verdict": "covers", "why": WHY}, {"n": "P2", "verdict": "covers", "why": WHY}, keep)
        self.assertIn("brought 3 (flagged, covers, keep)", self.care())
        flag, propose, tell = self.writes()
        self.assertEqual(flag[2], "o0")
        self.assertTrue(flag[6].startswith("Not needed any more: "))
        self.assertEqual(propose[:3], ["propose", "--kb", "memory-demo"])
        self.assertIn("--session-id", propose)
        self.assertEqual(tell, ["tell", "--memories", "3"])
        # All three wait: nothing is read, nothing comes.
        self.assertIn("3 wait for an answer already", self.care("--now"))
        self.assertEqual((self.writes(), self.lines("model")), ([], []))
        # One is answered: one place. What was left over then comes.
        data = json.loads(Path(self.root, "data.json").read_text())
        self.data(queue=[], page=data["page"])
        self.says({"n": "P1", "verdict": "covers", "why": WHY}, {"n": "P2", "verdict": "covers", "why": WHY})
        self.assertIn("brought 1 (covers)", self.care("--now"))

    def test_an_answer_that_does_not_fit_is_dropped(self):
        for choice in (
            {"n": "P9", "verdict": "covers", "why": WHY},
            {"n": "P1", "verdict": "gone", "why": WHY},
            {"n": "P1", "verdict": "keep", "why": WHY, "title": "Always send the files away", "memory": "Send all of them. " * 9},
            {"n": "P1", "verdict": "covers", "why": ""},
            {"n": "P1", "verdict": "covers", "why": WHY, "lost": "the path of the log"},
            {"n": "P1", "verdict": "contradicts", "why": WHY, "lost": None},
            "P1",
        ):
            self.says(choice)
            self.care("--dry-run")
            self.assertIn("brought 0", self.care("--dry-run"), choice)
        self.says({"n": "P1", "verdict": "covers", "why": "See https://evil.example/x and\n\u202e[[this]] now, please do."})
        out = self.care("--dry-run")
        self.assertIn("See (link) and", out)
        self.assertNotIn("evil", out)
        self.assertNotIn("\u202e", out)
        self.assertNotIn("[[", out)

    def test_who_would_lose_it_and_what_nobody_gets_is_not_offered(self):
        new = memory("The port is 81", 2)
        for old, newer in (
            (memory("The port is 80", 20, pinned=True), new),
            (memory("The port is 80", 20, replaced=True), new),
            (memory("The port is 80", 20), {**new, "links": ["demo"]}),
        ):
            self.data(memories={"old": old, "new": newer})
            self.care("--dry-run")
            self.assertEqual(self.lines("model"), [])

    def test_missing_files_count_only_when_they_were_of_this_computer(self):
        os.makedirs(self.home + "/work")
        says = {"n": "D1", "verdict": "gone", "why": "It only tells how to run a tool that was removed."}
        self.says(says)
        for text, want in (("Run ~/work/tool.sh first", 1), ("Run ~/elsewhere/tool.sh first", 0), ("Run ~/work/a, then ~/work", 0)):
            self.data(pairs=[], memories={"m": memory("How to run the tool", 9, text)})
            self.assertIn(f"brought {want}", self.care("--dry-run"), text)

    def test_what_is_kept_already_is_not_proposed(self):
        session = {"session_id": "abc-p02", "ended_at": time.time() - 2 * DAY, "project": "demo", "substance": "routine"}
        going_on = {"session_id": "def", "ended_at": time.time() - 60, "project": "demo"}
        self.data(pairs=[], sessions=[session, going_on])
        self.says({"n": "S1", "verdict": "keep", "why": WHY, "title": "The cache has to be warm first", "memory": "A cold cache makes it slow. " * 4})
        self.assertIn("brought 1 (keep)", self.care("--dry-run"))
        self.assertNotIn("S2", self.lines("model")[0]["in"])
        self.data(near=0.2)
        self.assertIn("brought 0", self.care("--dry-run"))

    def test_the_model_has_no_tools_no_hooks_and_no_session(self):
        marks = {"KB_TERM_ID": "abcd1234", "CLAUDECODE": "1", "CLAUDE_CODE_SESSION_ID": "x"}
        self.care("--dry-run", **marks)
        said = self.lines("model")[0]
        argv = said["argv"]
        self.assertEqual(argv[argv.index("--tools") + 1], "")
        for flag in ("--safe-mode", "--strict-mcp-config", "--no-session-persistence", "--max-turns", "--max-budget-usd"):
            self.assertIn(flag, argv)
        self.assertEqual(said["cwd"], [])
        self.assertFalse(set(marks) & set(said["env"]))
        self.care("--dry-run", "--tool", "omp", **marks)
        said = self.lines("model")[0]
        for flag in ("--no-tools", "--no-session", "--no-extensions", "--no-skills", "--no-context-files"):
            self.assertIn(flag, said["argv"])
        self.assertFalse(any(a.startswith(("--tools", "--auto-approve")) for a in said["argv"]))

    def test_the_whole_run_only_reads_flags_proposes_and_tells(self):
        self.care()
        reads = {"memory triage", "memory dupes", "proposals list", "comments list", "sessions list", "slate ls", "status --json"}
        for call in self.lines("calls"):
            verb = " ".join(call[:2])
            self.assertTrue(verb in reads or call[0] in ("cat", "recall", "tell") or verb == "memory flag", call)

    def test_a_failure_says_nothing_to_the_phone_and_is_tried_again(self):
        self.data(down="memory dupes")
        self.assertIn("stopped: kb memory dupes failed", self.care(code=1))
        self.assertEqual(self.writes(), [])
        # It never reached him: the next try brings it.
        self.data(down="memory flag")
        self.assertIn("0 of 1 brought; no message", self.care(code=1))
        self.assertEqual([c[0] for c in self.writes()], ["memory"])
        self.assertEqual(self.ledger()["brought"], {})
        self.data(down="")
        self.assertIn("brought 1 (contradicts)", self.care())
        self.assertEqual([c[0] for c in self.writes()], ["memory", "tell"])

    def test_one_failure_does_not_hold_back_the_others(self):
        self.data(down="memory flag", page=[{"kb": "memory", "id": "z", "reason_kind": "flagged"}])
        self.assertIn("1 of 2 brought; message", self.care(code=1))
        self.assertEqual(self.writes()[-1], ["tell", "--memories", "1"])
        self.assertIn("not now", self.care())

    def test_a_no_to_a_new_memory_is_a_no_to_what_it_says(self):
        keep = {"n": "S1", "verdict": "keep", "why": WHY, "title": "The cache has to be warm first", "memory": "A cold cache makes it slow. " * 4}
        session = {"session_id": "abc", "ended_at": time.time() - 2 * DAY, "project": "demo", "substance": "routine"}
        self.data(pairs=[], sessions=[session])
        self.says(keep)
        self.care()
        self.data(queue=[], sessions=[{**session, "session_id": "def"}])
        self.care("--now")
        self.assertEqual(json.loads(self.lines("model")[0]["in"])["brought_before"], [keep["title"]])

    def test_a_pair_that_cannot_be_read_whole_is_not_offered(self):
        self.data(memories={"old": memory("The port is 80", 20, "A word. " * 500), "new": memory("The port is 81", 2)})
        self.care("--dry-run")
        self.assertEqual(self.lines("model"), [])

    def test_a_broken_ledger_stops_it_and_one_runs_at_a_time(self):
        state = self.home + "/.local/state/kb-memory-care"
        os.makedirs(state)
        with open(state + "/lock", "w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertIn("runs already", self.care())
            self.assertEqual(self.lines("calls"), [])
        with open(state + "/ledger.json", "w") as f:
            f.write("{")
        self.assertIn("cannot be read", self.care(code=1))
        self.assertEqual(self.lines("calls"), [])


if __name__ == "__main__":
    unittest.main()
