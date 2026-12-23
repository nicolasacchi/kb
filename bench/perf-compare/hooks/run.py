#!/usr/bin/env python3
"""What the kb-memory shell hooks cost a session: two checkouts, one fake `kb`.

    python3 bench/perf-compare/hooks/run.py --base <checkout> --head <checkout> --out <dir>
        [--tools 200] [--prompts 50] [--stops 20] [--kb-ms 25] [--capture-ms 300] [--transcript-mib 4]

Each checkout's own hooks/hooks.json says which commands an event runs. They are started together,
as Claude Code starts them, with the event's JSON on stdin. The clock stops when the last one has
exited and closed its output: that is what the session waits for. Work a hook left behind is waited
for before the next event, and timed apart.

Three events, base and head taking turns:
  tool     a quiet tool call: PreToolUse and PostToolUse of a tool that has just been reported
  prompt   UserPromptSubmit, after the first one of the session
  stop     Stop, with a transcript of several MiB that has grown since the last one

The programs are counted in a separate pass, with a wrapper in front of every program on PATH:
the wrapper itself costs time, so nothing is timed there.

Nothing of the machine is used: HOME, every XDG directory, the git configuration and PATH's `kb` are
throwaway ones, and the daemon address is a server this script starts on a free loopback port.
Linux only (it finds leftover work through /proc). Exits 1 when a hook fails, leaves work behind for
too long, or does not do its job (a prompt without memories, a turn end without a capture).
"""
import argparse
import http.server
import json
import math
import os
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor

SIDES = ("base", "head")
EVENTS = {
    "tool": "Quiet tool call",
    "prompt": "Later prompt",
    "stop": "Turn end",
}
MEMORY = "A memory the fake kb serves"
SESSION = "perf-session"
HOOK_TIMEOUT = 60
LEFTOVER_TIMEOUT = 60
# kb-hook-lib.sh tries timeout(1) with a 10 ms limit on `true`. A wrapper killed by that limit
# has not written its name yet, so the count would change from run to run.
NOT_COUNTED = {"true"}

FAKE_KB = r"""#!/bin/bash
# Answers what the hooks ask, after a fixed time: the cost of the real program and daemon is not
# what is compared, how often a hook pays it is.
printf '%s\n' "$1 ${2-}" >>"$KB_PERF_CALLS"
[ -z "${KB_PERF_EXECS-}" ] || printf 'kb\n' >>"$KB_PERF_EXECS"
case "$1 ${2-}" in
  "sessions capture") @SLEEP@ "$KB_PERF_CAPTURE_SECS" ;;
  *) @SLEEP@ "$KB_PERF_KB_SECS" ;;
esac
case "$1" in
  turn) printf '%s' '{"text":"- @MEMORY@","recalled":[],"head_seq":7}' ;;
  recall) printf '%s' '{"hits":[{"title":"@MEMORY@","kb":"memory","id":"abc123def456"}]}' ;;
  context) printf '%s' '{"scent":"2 prior sessions"}' ;;
  slate) printf '%s' '{"text":"","head_seq":7}' ;;
  sessions)
    [ "$2" = capture ] || exit 1
    ;;
esac
exit 0
"""


class Daemon(http.server.BaseHTTPRequestHandler):
    """Takes every beat and says nothing."""

    protocol_version = "HTTP/1.1"
    posts = 0
    lock = threading.Lock()

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length") or 0))
        with Daemon.lock:
            Daemon.posts += 1
        self.send_response(204)
        self.end_headers()

    def do_GET(self):
        self.send_response(404)
        self.send_header("content-length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


def executable(path, text):
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text)
    os.chmod(path, 0o755)


def wrap_programs(target, path):
    """One wrapper per program on `path`: it notes its name, then becomes the program."""
    os.makedirs(target)
    seen = set()
    for folder in path.split(":"):
        if not os.path.isdir(folder):
            continue
        for name in os.listdir(folder):
            real = os.path.join(folder, name)
            if name in seen or not os.path.isfile(real) or not os.access(real, os.X_OK):
                continue
            seen.add(name)
            executable(
                os.path.join(target, name),
                f'#!/bin/bash\nprintf \'%s\\n\' {shlex.quote(name)} >>"$KB_PERF_EXECS"\nexec {shlex.quote(real)} "$@"\n',
            )


class Side:
    """One checkout's hooks in a home of their own."""

    def __init__(self, name, checkout, root, port, opts, counted):
        self.name = name
        self.plugin = os.path.join(os.path.abspath(checkout), "plugins", "kb-memory")
        with open(os.path.join(self.plugin, "hooks", "hooks.json"), encoding="utf-8") as fh:
            self.registered = json.load(fh)["hooks"]
        self.root = os.path.join(root, f"{name}-counted" if counted else name)
        self.tag = f"KB_PERF_RUN={uuid.uuid4().hex}"
        for d in ("home", "cache", "config", "data", "state", "tmp", "sessions", "bin", "work"):
            os.makedirs(os.path.join(self.root, d))
        self.calls = self.file("calls.log")
        self.execs = self.file("execs.log") if counted else None
        for log in filter(None, (self.calls, self.execs)):
            open(log, "w", encoding="utf-8").close()
        path = "/usr/local/bin:/usr/bin:/bin"
        executable(
            os.path.join(self.root, "bin", "kb"),
            FAKE_KB.replace("@SLEEP@", shutil.which("sleep", path=path)).replace("@MEMORY@", MEMORY),
        )
        if counted:
            wrap_programs(self.file("wrapped"), path)
            path = self.file("wrapped")
        key, value = self.tag.split("=")
        self.env = {
            key: value,
            "PATH": f"{self.root}/bin:{path}",
            "HOME": self.file("home"),
            "XDG_CACHE_HOME": self.file("cache"),
            "XDG_CONFIG_HOME": self.file("config"),
            "XDG_DATA_HOME": self.file("data"),
            "XDG_STATE_HOME": self.file("state"),
            "TMPDIR": self.file("tmp"),
            "LANG": "C.UTF-8",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "CLAUDE_PLUGIN_ROOT": self.plugin,
            "KB_SESSIONS_DIR": self.file("sessions"),
            "KB_DAEMON_URL": f"http://127.0.0.1:{port}",
            # A slow run must not reach the next heartbeat: the tool calls are the quiet ones.
            "KB_BEAT_TOOLS_MIN_INTERVAL_SECS": "86400",
            "KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS": "86400",
            "KB_PERF_CALLS": self.calls,
            "KB_PERF_KB_SECS": f"{opts.kb_ms / 1000:.3f}",
            "KB_PERF_CAPTURE_SECS": f"{opts.capture_ms / 1000:.3f}",
        }
        if counted:
            self.env["KB_PERF_EXECS"] = self.execs
        self.cwd = self.file("work")
        subprocess.run(["git", "init", "-q", self.cwd], env=self.env, check=True)
        self.transcript = self.file("transcript.jsonl")
        self.turns = 0
        with open(self.transcript, "w", encoding="utf-8") as fh:
            while fh.tell() < opts.transcript_mib * 1024 * 1024:
                fh.write(self.turn())
        # What an open pipe or a background job of the setup left would count as a hook's.
        self.settle()

    def file(self, name):
        return os.path.join(self.root, name)

    def turn(self):
        """One prompt, one tool call with its result and one answer, about 12 KiB, no commit in it."""
        self.turns += 1
        base = {"sessionId": SESSION, "cwd": self.root, "timestamp": "2026-01-01T00:00:00Z"}
        rows = [
            {"type": "user", "message": {"role": "user", "content": f"synthetic prompt {self.turns}"}},
            {"type": "assistant", "message": {"role": "assistant", "content": [
                {"type": "tool_use", "id": f"t{self.turns}", "name": "Bash", "input": {"command": "make check"}}]}},
            {"type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": f"t{self.turns}", "content": "one line of synthetic output\n" * 380}]}},
            {"type": "assistant", "message": {"role": "assistant", "content": [
                {"type": "text", "text": f"synthetic answer {self.turns}"}]}},
        ]
        return "".join(json.dumps({**base, "uuid": str(uuid.uuid4()), **row}) + "\n" for row in rows)

    def commands(self, event, tool=None):
        """The commands hooks.json registers for the event; a matcher is about the tool's name."""
        out = []
        for group in self.registered.get(event, []):
            matcher = group.get("matcher") or "*"
            if matcher != "*" and (tool is None or not re.fullmatch(matcher, tool)):
                continue
            out += [h["command"] for h in group["hooks"] if h.get("type") == "command"]
        if not out:
            raise RuntimeError(f"{self.name}: hooks.json registers nothing for {event}")
        return out

    def leftovers(self):
        """The pids of processes that still carry this side's mark in their environment."""
        found = []
        mark = self.tag.encode()
        for pid in os.listdir("/proc"):
            if not pid.isdigit():
                continue
            try:
                with open(f"/proc/{pid}/environ", "rb") as fh:
                    if mark in fh.read().split(b"\0"):
                        found.append(int(pid))
            except OSError:
                continue  # gone meanwhile, or not ours
        return found

    def settle(self):
        """Wait until nothing a hook started is still running."""
        end = time.monotonic() + LEFTOVER_TIMEOUT
        while left := self.leftovers():
            if time.monotonic() > end:
                raise RuntimeError(f"{self.name}: processes {left} still run {LEFTOVER_TIMEOUT} s after the hooks returned")
            time.sleep(0.005)

    def lines(self, log):
        with open(log, encoding="utf-8") as fh:
            return fh.read().splitlines()

    def fire(self, event, payload, tool=None):
        """Run one event's hooks side by side. Returns their joined output."""
        body = json.dumps({"session_id": SESSION, "transcript_path": self.transcript, "cwd": self.cwd,
                           "permission_mode": "default", "hook_event_name": event, **payload})

        def one(command):
            return command, subprocess.run(["/bin/sh", "-c", command], input=body, capture_output=True, text=True,
                                           env=self.env, cwd=self.cwd, timeout=HOOK_TIMEOUT)

        out = ""
        for command, done in POOL.map(one, self.commands(event, tool)):
            if done.returncode != 0:
                raise RuntimeError(f"{self.name}: `{command}` exited {done.returncode}: {done.stderr[-500:]}")
            out += done.stdout
        return out

    def run(self, event, n):
        """One event of the three. Returns what it cost, and checks that it did its job."""
        if event == "stop":
            with open(self.transcript, "a", encoding="utf-8") as fh:
                for _ in range(5):
                    fh.write(self.turn())
        calls = len(self.lines(self.calls))
        execs = len(self.lines(self.execs)) if self.execs else 0
        posts = Daemon.posts
        began = time.perf_counter()
        if event == "tool":
            response = {"stdout": "one line of synthetic output\n" * 700, "stderr": ""}
            tool = {"tool_name": "Bash", "tool_input": {"command": "make check", "description": "Run the checks"}}
            out = self.fire("PreToolUse", tool, "Bash")
            out += self.fire("PostToolUse", {**tool, "tool_response": response}, "Bash")
        elif event == "prompt":
            out = self.fire("UserPromptSubmit", {"prompt": f"please explain how the storage layer orders write number {n}"})
        else:
            out = self.fire("Stop", {"stop_hook_active": False, "last_assistant_message": f"Synthetic answer {n}.",
                                     "background_tasks": []})
        waited = time.perf_counter() - began
        programs = [x for x in self.lines(self.execs)[execs:] if x not in NOT_COUNTED] if self.execs else []
        self.settle()
        finished = time.perf_counter() - began
        asked = self.lines(self.calls)[calls:]
        if event == "prompt" and MEMORY not in out:
            raise RuntimeError(f"{self.name}: a prompt got no memories; kb was asked for {asked}, the hooks said: {out[:300]!r}")
        if event == "stop" and "sessions capture" not in asked:
            raise RuntimeError(f"{self.name}: a turn end captured nothing; kb was asked for {asked}")
        if event == "tool" and n > 0 and Daemon.posts != posts:
            raise RuntimeError(f"{self.name}: tool call {n} was not a quiet one, it reported to the daemon")
        result = {"waited_ms": waited * 1000, "finished_ms": finished * 1000, "kb_calls": len(asked)}
        if self.execs:
            every = [x for x in self.lines(self.execs)[execs:] if x not in NOT_COUNTED]
            result.update(programs_waited=len(programs), programs=len(every), names=sorted(every))
        return result


POOL = ThreadPoolExecutor(max_workers=8)


def percentile(values, share):
    """Nearest rank: a value that was really measured."""
    ordered = sorted(values)
    return ordered[max(0, math.ceil(share * len(ordered)) - 1)]


def summarise(timed, counted):
    waited = [r["waited_ms"] for r in timed]
    return {
        "events": len(timed),
        "median_ms": statistics.median(waited),
        "p95_ms": percentile(waited, 0.95),
        "min_ms": min(waited),
        "max_ms": max(waited),
        "finished_median_ms": statistics.median(r["finished_ms"] for r in timed),
        "kb_calls": statistics.median(r["kb_calls"] for r in timed),
        "programs_waited": statistics.median(r["programs_waited"] for r in counted),
        "programs": statistics.median(r["programs"] for r in counted),
    }


def markdown(raw):
    def clean(label):
        return re.sub(r"[\r\n|`<>]+", " ", label)

    lines = [
        "## Shell hooks",
        "",
        f"base: {clean(raw['labels']['base'])}, head: {clean(raw['labels']['head'])}. The fake `kb` answers after "
        f"{raw['options']['kb_ms']} ms and captures in {raw['options']['capture_ms']} ms; the transcript is "
        f"{raw['options']['transcript_mib']} MiB.",
        "",
        "| Event | Side | Median, ms | 95th percentile, ms | Range, ms | All work done, median ms "
        "| Programs before it returns | Programs in all | `kb` calls | Events |",
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for event, title in EVENTS.items():
        for side in SIDES:
            s = raw["summary"].get(event, {}).get(side)
            if s is None:
                continue
            lines.append(
                f"| {title if side == 'base' else ''} | {side} | {s['median_ms']:.0f} | {s['p95_ms']:.0f} "
                f"| {s['min_ms']:.0f} to {s['max_ms']:.0f} | {s['finished_median_ms']:.0f} | {s['programs_waited']:g} "
                f"| {s['programs']:g} | {s['kb_calls']:g} | {s['events']} |"
            )
    lines += [
        "",
        "The session waits for the median and the 95th percentile. *All work done* also holds what a hook left running",
        "behind it. The first event of each kind is not counted.",
        "",
        "**What a shared runner makes unreliable:** the milliseconds, and the 95th percentile most of all. **Reliable on any",
        "machine:** the number of programs and of `kb` calls. *Programs before it returns* can differ by one or two where a",
        "hook leaves work behind, because that work starts at once.",
        "",
    ]
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", required=True, help="a checkout of the repository")
    ap.add_argument("--head", required=True, help="another one")
    ap.add_argument("--out", required=True, help="where raw.json and summary.md go")
    ap.add_argument("--base-label", default="base")
    ap.add_argument("--head-label", default="head")
    ap.add_argument("--tools", type=int, default=200)
    ap.add_argument("--prompts", type=int, default=50)
    ap.add_argument("--stops", type=int, default=20)
    ap.add_argument("--kb-ms", type=int, default=25)
    ap.add_argument("--capture-ms", type=int, default=300)
    ap.add_argument("--transcript-mib", type=int, default=4)
    opts = ap.parse_args()
    if not os.path.isdir("/proc/self"):
        ap.error("this needs Linux: leftover work is found through /proc")
    missing = [p for p in ("bash", "jq", "curl", "git") if shutil.which(p) is None]
    if missing:
        ap.error(f"not installed: {', '.join(missing)} (the hooks would quietly do nothing)")
    if min(opts.tools, opts.prompts, opts.stops, opts.transcript_mib) < 1:
        ap.error("every number of events, and the transcript's size, must be at least 1")

    os.makedirs(opts.out, exist_ok=True)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Daemon)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_address[1]

    checkouts = {"base": opts.base, "head": opts.head}
    raw = {
        "schema": "kb-hooks-compare/1",
        "labels": {"base": opts.base_label, "head": opts.head_label},
        "options": {k: getattr(opts, k) for k in ("tools", "prompts", "stops", "kb_ms", "capture_ms", "transcript_mib")},
        "timed": {}, "counted": {}, "summary": {},
    }
    wanted = {"tool": opts.tools, "prompt": opts.prompts, "stop": opts.stops}
    with tempfile.TemporaryDirectory(prefix="kb-hooks-compare-") as root:
        for kind, counted in (("timed", False), ("counted", True)):
            sides = {name: Side(name, checkouts[name], root, port, opts, counted) for name in SIDES}
            for event, number in wanted.items():
                rows = raw[kind][event] = {name: [] for name in SIDES}
                # Event 0 is the first of its session and is thrown away. Five are enough to count programs.
                for n in range((5 if counted else number) + 1):
                    for name in SIDES if n % 2 == 0 else reversed(SIDES):
                        result = sides[name].run(event, n)
                        if n > 0:
                            rows[name].append(result)
                print(f"{kind} {event}: {', '.join(f'{name} {len(rows[name])}' for name in SIDES)}", flush=True)
    for event in wanted:
        raw["summary"][event] = {name: summarise(raw["timed"][event][name], raw["counted"][event][name]) for name in SIDES}

    with open(os.path.join(opts.out, "raw.json"), "w", encoding="utf-8") as fh:
        json.dump(raw, fh, indent=1)
    text = markdown(raw)
    with open(os.path.join(opts.out, "summary.md"), "w", encoding="utf-8") as fh:
        fh.write(text)
    print(text)


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, subprocess.SubprocessError) as e:
        sys.exit(f"run.py: {e}")
