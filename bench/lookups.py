#!/usr/bin/env python3
"""Labelled look-ups: ask one daemon, print how high the right thing stands.

    python3 -I bench/lookups.py --url http://127.0.0.1:4600 --set bench/lookups/public.jsonl

One line of a set is one look-up:

    {"id": "P01", "kind": "document", "words": "...", "answer": "notes/x.html"}

`kind` is document, conversation, memory or board. `answer` is one name or a
list, any of which counts: a document or memory id or its path inside the corpus
(either with or without `corpus/`), a whole session id, or `board#number`. A line
without an answer is listed and not counted.

The place is counted down the list as the page Search shows that kind. The same
daemon and set give the same places. The words are sent to the daemon and are
never printed. Ports 4000 and 4001 (production) are refused.

See bench/README.md for the columns and the limits.
"""

import argparse
import http.client
import json
import os
import re
import socket
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

KINDS = ("document", "conversation", "memory", "board")
ALIASES = {
    "documents": "document",
    "session": "conversation",
    "sessions": "conversation",
    "conversations": "conversation",
    "memories": "memory",
    "boards": "board",
    "board post": "board",
}
CUTS = (1, 3, 5, 20)
REFUSED_PORTS = (4000, 4001)
# The newer routes refuse a longer list than this, recollect silently cuts at 30.
MOST_ROWS = 50
MOST_RECOLLECTED = 30
# A route answering one of these is not on this daemon (yet).
ABSENT = (404, 405, 501)
# The lists of an answer of the newer routes, in the order the page draws them.
ROW_KEYS = ("rows", "hits", "sessions", "posts", "results", "about", "some")


class Refused(Exception):
    """Wrong use: the run does not start."""


class NoAnswer(Exception):
    def __init__(self, why, status=None, timed_out=False):
        super().__init__(why)
        self.why = why
        self.status = status
        self.timed_out = timed_out


# ── the daemon ──────────────────────────────────────────────────────────────


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    # A redirect could lead to a port the check above has refused.
    def redirect_request(self, *args, **kwargs):
        return None


def base_url(url):
    parts = urllib.parse.urlsplit(url)
    try:
        port = parts.port
    except ValueError:
        raise Refused("--url has no readable port") from None
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise Refused("--url must be http://host:port or https://host")
    if port in REFUSED_PORTS:
        raise Refused(f"port {port} is a production port; point --url at another daemon")
    if parts.username or parts.query or parts.fragment:
        raise Refused("--url takes a host, a port and a path, nothing else")
    return url.rstrip("/")


class Daemon:
    def __init__(self, url, timeout, token=None):
        self.url = base_url(url)
        self.timeout = timeout
        self.token = token
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect())

    def ask(self, route, params=None, body=None):
        url = self.url + route
        if params:
            url += "?" + urllib.parse.urlencode(params)
        headers = {"Accept": "application/json"}
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        try:
            with self.opener.open(urllib.request.Request(url, data=data, headers=headers), timeout=self.timeout) as answer:
                return json.loads(answer.read())
        # No message carries the address: it holds the words.
        except urllib.error.HTTPError as e:
            raise NoAnswer(f"HTTP {e.code}", status=e.code) from None
        except (socket.timeout, TimeoutError):
            raise NoAnswer("no answer in time", timed_out=True) from None
        except urllib.error.URLError as e:
            if isinstance(e.reason, (socket.timeout, TimeoutError)):
                raise NoAnswer("no answer in time", timed_out=True) from None
            raise NoAnswer("cannot reach the daemon") from None
        except (OSError, ValueError, http.client.HTTPException):
            raise NoAnswer("unreadable answer") from None


# ── rows ────────────────────────────────────────────────────────────────────


def names_of(row):
    """Every name a row of any route goes by."""
    if not isinstance(row, dict):
        return set()
    found = set()
    for key in ("id", "session_id", "helper_session_id"):
        if isinstance(row.get(key), str):
            found.add(row[key])
    if isinstance(row.get("source_relative"), str):
        found.add(row["source_relative"])
    # Two corpora that hold the same path give it the same id.
    if isinstance(row.get("kb"), str):
        found |= {f"{row['kb']}/{row[k]}" for k in ("id", "source_relative") if isinstance(row.get(k), str)}
    board = row.get("slug") or row.get("board")
    number = next((row[k] for k in ("num", "seq", "n") if isinstance(row.get(k), int)), None)
    if isinstance(board, str) and number is not None:
        found.add(f"{board}#{number}")
    return found


def place_of(rows, answers, limit):
    for at, row in enumerate(rows[:limit], start=1):
        if not names_of(row).isdisjoint(answers):
            return at
    return None


def looks_like_reference(words):
    """A pasted link, id, file name or post number, not words to search."""
    text = words.strip()
    if not text or any(c.isspace() for c in text):
        return False
    return bool(
        re.match(r"https?://", text)
        or re.fullmatch(r"[0-9a-f]{12}", text)
        or re.fullmatch(r"(?=.*[0-9])[0-9a-f]{8}(-[0-9a-f-]*)?", text)
        or re.fullmatch(r"[\w.-]+#[0-9]+", text)
        or re.search(r"\.(html?|md)$", text)
        or re.fullmatch(r"[A-Za-z0-9]+(-[A-Za-z0-9]+){3,}", text)
    )


def part_name(part):
    """The name of a late part. Never the whole part: it could repeat the words."""
    if isinstance(part, dict):
        part = next((part[k] for k in ("kb", "name", "kind", "lane") if isinstance(part.get(k), str)), None)
    return part if isinstance(part, str) else "unnamed part"


def timeouts_and_failures(answer):
    """(late, parts): what the daemon itself says it did not get."""
    late, parts = False, []

    def listed(key):
        return answer[key] if isinstance(answer.get(key), list) else []

    for lane in listed("degraded"):
        if not isinstance(lane, dict):
            parts.append(part_name(lane))
            continue
        what = lane.get("error_class") or "other"
        parts.append(f"{lane.get('kb') or '?'}/{lane.get('lane') or '?'} {what}")
        late = late or what == "timeout"
    for key in ("late", "not_searched"):
        for part in listed(key):
            parts.append(f"{key.replace('_', ' ')}: {part_name(part)}")
            late = late or key == "late"
    return late, parts


def rows_of_new_route(answer):
    lists = [answer[k] for k in ROW_KEYS if isinstance(answer.get(k), list)] if isinstance(answer, dict) else []
    rows = [row for one in lists for row in one]
    if not lists or (rows and not any(names_of(row) for row in rows)):
        raise NoAnswer("answer not read: this script does not know its shape")
    return rows


# ── one look-up ─────────────────────────────────────────────────────────────


class Run:
    def __init__(self, daemon, args):
        self.daemon = daemon
        self.args = args
        self.absent = set()
        self.asked = {}
        self._corpora = None
        self.no_model = set()

    def corpora(self):
        if self._corpora is None:
            answer = self.daemon.ask("/api/kbs", params={"counts": "false"})
            self._corpora = {
                k["name"]: k.get("kind") or ("memory" if k.get("memory_scope") else "documents") for k in answer
            }
            # As the page: a corpus known to have no model is asked for words only, or it would refuse.
            self.no_model = {k["name"] for k in answer if "embedding_model" in k and not k["embedding_model"]}
        return self._corpora

    def used(self, kind, route):
        routes = self.asked.setdefault(kind, [])
        if route not in routes:
            routes.append(route)

    def timed(self, said, route, **what):
        """One request. The page asks its parts side by side, so each is late by itself, not their sum."""
        start = time.monotonic()
        try:
            return self.daemon.ask(route, **what)
        finally:
            said["late"] = said["late"] or time.monotonic() - start > self.args.late_after

    def get(self, kind, route, params, said):
        self.used(kind, "GET " + route)
        answer = self.timed(said, route, params=params)
        if not isinstance(answer, dict):
            raise NoAnswer("answer not read: this script does not know its shape")
        late, parts = timeouts_and_failures(answer)
        said["late"] = said["late"] or late
        said["parts"] += parts
        return answer

    def post(self, kind, route, words, said):
        """Rows of a newer route, or None when this daemon does not have it."""
        if self.args.engine == "today" or route in self.absent:
            return None
        try:
            answer = self.timed(said, route, body={"q": words, "limit": min(self.args.limit, MOST_ROWS)})
        except NoAnswer as e:
            if e.status in ABSENT:
                self.absent.add(route)
                return None
            self.used(kind, "POST " + route)
            raise
        self.used(kind, "POST " + route)
        late, parts = timeouts_and_failures(answer if isinstance(answer, dict) else {})
        said["late"] = said["late"] or late
        said["parts"] += parts
        return rows_of_new_route(answer)

    def search(self, kind, words, said, **extra):
        params = {"q": words, "mode": "hybrid", "limit": self.args.limit, "deadline_ms": self.args.deadline_ms}
        params.update(extra)
        return self.get(kind, "/api/search", params, said).get("hits") or []

    def of_kind(self, hits, wanted, here=None):
        kinds = self.corpora()
        rows = []
        for hit in hits:
            kb = hit.get("kb") or here
            if kinds.get(kb, "documents") in wanted:
                rows.append({**hit, "kb": kb})
        return rows

    def rows(self, kind, words, said):
        """The list of one kind as the page shows it; None: nothing searches it."""
        if kind == "document":
            here = self.args.here
            first = []
            if here:
                mode = "keyword" if here in self.no_model else "hybrid"
                first = self.search(kind, words, said, kb=here, scope="one", mode=mode)
                first = [{**h, "kb": h.get("kb") or here} for h in first]
            extra = {"scope": "all", "holds": "documents,files"}
            if here:
                extra["except"] = here
            try:
                others = self.of_kind(self.search(kind, words, said, **extra), ("documents", "files"))
            except NoAnswer as e:
                if not here:
                    raise
                # What stands above them is on the page all the same.
                self.failed(said, "other corpora", e)
                others = []
            return first + [h for h in others if h["kb"] != here]
        if kind == "memory":
            if self.args.memory == "recall":
                params = {"q": words, "scope": "all", "limit": self.args.limit, "deadline_ms": self.args.deadline_ms}
                return self.get(kind, "/api/memory/recall", params, said).get("hits") or []
            hits = self.search(kind, words, said, scope="all", holds="memory")
            return [h for h in self.of_kind(hits, ("memory",)) if h.get("kb_status") != "forgotten"]
        if kind == "conversation":
            rows = self.post(kind, "/api/sessions/find", words, said)
            if rows is None:
                params = {"q": words, "limit": min(self.args.limit, MOST_RECOLLECTED), "deadline_ms": self.args.deadline_ms}
                rows = self.get(kind, "/api/sessions/recollect", params, said).get("sessions") or []
            return rows
        return self.post(kind, "/api/slates-search", words, said)

    def failed(self, said, part, e):
        said["failed"] = True
        said["late"] = said["late"] or e.timed_out
        said["parts"].append(f"{part}: {e.why}")

    def one(self, line):
        said = {"late": False, "parts": [], "failed": False}
        result = {"id": line["id"], "kind": line["kind"], "place": None, "state": "missed"}
        try:
            opened = []
            if looks_like_reference(line["words"]):
                try:
                    opened = self.post(line["kind"], "/api/lookup", line["words"], said) or []
                except NoAnswer as e:
                    self.failed(said, "/api/lookup", e)
            rows = self.rows(line["kind"], line["words"], said)
            result["place"] = place_of(opened + (rows or []), line["answer"], self.args.limit)
            if result["place"] is not None:
                result["state"] = "found"
            elif said["failed"]:
                # It may stand in the part that failed: that is no miss.
                result["state"] = "no answer"
            elif rows is None:
                result["state"] = "not searched"
        except NoAnswer as e:
            result["state"] = "no answer"
            said["late"] = said["late"] or e.timed_out
            said["parts"].append(e.why)
        result.update(late=said["late"], parts=said["parts"])
        return result


# ── the set and the table ───────────────────────────────────────────────────


def read_set(paths):
    lines, seen = [], set()
    for path in paths:
        with open(path, encoding="utf-8") as f:
            for number, text in enumerate(f, start=1):
                if not text.strip():
                    continue
                where = f"{os.path.basename(path)}:{number}"
                try:
                    line = json.loads(text)
                    kind = ALIASES.get(line["kind"], line["kind"])
                    name, words = line["id"], line["words"]
                    answer = line.get("answer") or []
                except (ValueError, KeyError, TypeError, AttributeError):
                    raise Refused(f"{where}: a line needs id, kind, words and answer") from None
                answer = [answer] if isinstance(answer, str) else answer
                if kind not in KINDS:
                    raise Refused(f"{where}: kind is one of {', '.join(KINDS)}")
                if not isinstance(name, str) or not isinstance(answer, list) or not all(isinstance(a, str) for a in answer):
                    raise Refused(f"{where}: id is a text, answer is a text or a list of texts")
                # Thousands of conversations begin with the same 8 signs: another one would count as right.
                if kind == "conversation" and any(re.fullmatch(r"[0-9a-f][0-9a-f-]{3,34}", a) for a in answer):
                    raise Refused(f"{where}: write the whole session id")
                if not isinstance(words, str) or not words.strip():
                    raise Refused(f"{where}: no words")
                if name in seen:
                    raise Refused(f"{where}: id {name} is used twice")
                seen.add(name)
                lines.append({"id": name, "kind": kind, "words": words, "answer": answer})
    return lines


def count(results):
    row = {"asked": len(results)}
    for cut in CUTS:
        row[f"first_{cut}"] = sum(1 for r in results if r["place"] is not None and r["place"] <= cut)
    row["late"] = sum(1 for r in results if r["late"])
    row["no_answer"] = sum(1 for r in results if r["state"] == "no answer")
    row["not_searched"] = sum(1 for r in results if r["state"] == "not searched")
    return row


def report(results, unlabelled, asked, limit):
    kinds = {k: count([r for r in results if r["kind"] == k]) for k in KINDS if any(r["kind"] == k for r in results)}
    kinds["all"] = count(results)
    out = [f"{'kind':<14}{'asked':>6}" + "".join(f"{'first ' + str(c):>10}" for c in CUTS)
           + f"{'late':>6}{'no answer':>11}{'not searched':>14}"]
    for name, row in kinds.items():
        # A kind nothing searches has no score, which is not a score of 0.
        dash = row["asked"] and row["not_searched"] == row["asked"]
        out.append(f"{name:<14}{row['asked']:>6}"
                   + "".join(f"{'-' if dash else row[f'first_{c}']:>10}" for c in CUTS)
                   + f"{row['late']:>6}{row['no_answer']:>11}{row['not_searched']:>14}")
    out += ["", f"places (- is not in the first {limit}):"]
    for r in results:
        place = r["place"] if r["place"] is not None else ("-" if r["state"] == "missed" else r["state"])
        out.append(f"  {r['id']:<6}{r['kind']:<14}{place}")
    named = [r for r in results if r["late"] or r["parts"]]
    if named:
        out += ["", "late or not complete:"]
        for r in named:
            why = "; ".join(dict.fromkeys(r["parts"])) or "slow answer"
            out.append(f"  {r['id']:<6}{'late: ' if r['late'] else ''}{why}")
    if unlabelled:
        out += ["", "no known answer, not asked: " + ", ".join(unlabelled)]
    out += ["", "asked by:"]
    out += [f"  {k}: {', '.join(asked[k])}" for k in KINDS if k in asked]
    if any(r["state"] == "not searched" for r in results):
        out.append("  not searched: this daemon has no such search")
    return kinds, "\n".join(out)


def parser():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--url", required=True, help="the daemon to ask; the token, if it wants one, is read from KB_TOKEN")
    p.add_argument("--set", action="append", required=True, dest="sets", help="a .jsonl of look-ups; repeatable")
    p.add_argument("--only", action="append", choices=KINDS, help="ask only this kind; repeatable")
    p.add_argument("--here", help="documents as the page shows them from inside this corpus: its own first")
    p.add_argument("--engine", choices=("auto", "today"), default="auto",
                   help="today: never ask the newer routes, even where the daemon has them")
    p.add_argument("--memory", choices=("search", "recall"), default="search", help="what answers the memory look-ups")
    p.add_argument("--limit", type=int, default=20)
    p.add_argument("--deadline-ms", type=int, default=6000, help="given to the daemon for each part")
    p.add_argument("--timeout", type=float, default=10.0, help="seconds this script waits for one request")
    p.add_argument("--late-after", type=float, default=3.0, help="seconds after which one request counts as late")
    p.add_argument("--json", dest="json_out", help="also write the places and counts here")
    return p


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        if args.limit < CUTS[-1]:
            raise Refused(f"--limit must be at least {CUTS[-1]}, or the last column would say less than its name")
        daemon = Daemon(args.url, args.timeout, os.environ.get("KB_TOKEN"))
        lines = read_set(args.sets)
    except (Refused, OSError) as e:
        print(f"lookups: {e}", file=sys.stderr)
        return 2
    if args.only:
        lines = [line for line in lines if line["kind"] in args.only]
    run = Run(daemon, args)
    try:
        run.corpora()
    except NoAnswer as e:
        print(f"lookups: cannot read the list of corpora: {e.why}", file=sys.stderr)
        return 1
    except (KeyError, TypeError, AttributeError):
        print("lookups: cannot read the list of corpora: unexpected answer", file=sys.stderr)
        return 1
    results = [run.one(line) for line in lines if line["answer"]]
    unlabelled = [line["id"] for line in lines if not line["answer"]]
    kinds, text = report(results, unlabelled, run.asked, args.limit)
    print(text)
    if args.json_out:
        with open(args.json_out, "w", encoding="utf-8") as f:
            json.dump({"kinds": kinds, "lookups": results, "asked_by": run.asked}, f, indent=1, sort_keys=True)
            f.write("\n")
    return 0 if any(r["state"] in ("found", "missed") for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
