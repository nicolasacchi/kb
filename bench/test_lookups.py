"""Tests of bench/lookups.py against a daemon made up here. No kb is needed."""

import contextlib
import http.client
import io
import json
import os
import tempfile
import threading
import time
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from unittest import mock

import lookups

HERE = os.path.dirname(os.path.abspath(__file__))
PUBLIC = os.path.join(HERE, "lookups", "public.jsonl")
CORPORA = [
    {"name": "docs", "kind": "documents"},
    {"name": "other", "kind": "documents"},
    {"name": "memory", "kind": "memory"},
    {"name": "sessions", "kind": "sessions"},
]


def doc(kb, ident, path=None, **more):
    return {"kb": kb, "id": ident, "source_relative": path or f"{ident}.html", **more}


class Fake(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.answers = {}
        self.seen = []
        self.url = f"http://127.0.0.1:{self.server_address[1]}"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, body):
        parts = urllib.parse.urlsplit(self.path)
        params = dict(urllib.parse.parse_qsl(parts.query))
        self.server.seen.append((self.command, parts.path, params, body, self.headers.get("Authorization")))
        answer = self.server.answers.get(parts.path)
        if parts.path == "/api/kbs" and answer is None:
            answer = CORPORA
        if callable(answer):
            answer = answer(params, body)
        status = 200
        if isinstance(answer, tuple):
            status, answer = answer
        if answer is None:
            status, answer = 404, {}
        data = json.dumps(answer).encode()
        with contextlib.suppress(OSError):
            self.send_response(status)
            if status == 302:
                self.send_header("Location", "/api/elsewhere")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    def do_GET(self):
        self.reply(None)

    def do_POST(self):
        self.reply(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))


class Case(unittest.TestCase):
    def setUp(self):
        self.fake = Fake()
        threading.Thread(target=self.fake.serve_forever, args=(0.01,), daemon=True).start()
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.addCleanup(self.fake.server_close)
        self.addCleanup(self.fake.shutdown)

    def write(self, lines):
        path = os.path.join(self.tmp.name, "set.jsonl")
        with open(path, "w", encoding="utf-8") as f:
            f.writelines(json.dumps(line) + "\n" for line in lines)
        return path

    def run_set(self, lines, *extra, path=None):
        out_path = os.path.join(self.tmp.name, "out.json")
        with contextlib.suppress(FileNotFoundError):
            os.remove(out_path)
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = lookups.main(["--url", self.fake.url, "--set", path or self.write(lines), "--json", out_path, *extra])
        result = None
        if os.path.exists(out_path):
            with open(out_path, encoding="utf-8") as f:
                result = json.load(f)
        return code, result, out.getvalue() + err.getvalue()

    def places(self, result):
        return {r["id"]: r["place"] for r in result["lookups"]}

    def paths(self):
        return [path for _, path, _, _, _ in self.fake.seen]


def line(ident, kind, answer, words="some plain words"):
    return {"id": ident, "kind": kind, "words": words, "answer": answer}


class Ports(unittest.TestCase):
    def test_production_ports_are_never_connected_to(self):
        def connect(_):
            raise AssertionError("a connection was opened")

        with mock.patch.object(http.client.HTTPConnection, "connect", connect):
            for url in ("http://127.0.0.1:4000", "http://localhost:4001", "http://[::1]:4000/base"):
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    code = lookups.main(["--url", url, "--set", PUBLIC])
                self.assertEqual(code, 2, url)
                self.assertIn("production port", err.getvalue())


class Places(Case):
    def test_counted_down_the_list_the_page_shows(self):
        # A memory and a session stand above the document in the daemon's answer: the page does not show them.
        self.fake.answers["/api/search"] = lambda params, _: {
            "hits": [doc("memory", "m1"), doc("sessions", "s1"), doc("other", "d0"), doc("docs", "d1", "notes/a.html")]
        }
        code, result, _ = self.run_set([line("A", "document", "d1"), line("B", "document", "docs/notes/a.html")])
        self.assertEqual(code, 0)
        self.assertEqual(self.places(result), {"A": 2, "B": 2})

    def test_here_first_then_the_others(self):
        def search(params, _):
            if params.get("kb") == "docs":
                return {"hits": [{"id": "h1"}, {"id": "h2"}]}
            self.assertEqual(params.get("except"), "docs")
            # A daemon that does not know `except` still answers with this corpus.
            return {"hits": [doc("docs", "h1"), doc("other", "far")]}

        self.fake.answers["/api/search"] = search
        _, result, _ = self.run_set([line("A", "document", "far")], "--here", "docs")
        self.assertEqual(self.places(result), {"A": 3})

    def test_a_forgotten_memory_is_not_a_row(self):
        self.fake.answers["/api/search"] = {
            "hits": [doc("memory", "old", kb_status="forgotten"), doc("docs", "d"), doc("memory", "want")]
        }
        _, result, _ = self.run_set([line("A", "memory", "want")])
        self.assertEqual(self.places(result), {"A": 1})

    def test_recall_can_answer_the_memories(self):
        self.fake.answers["/api/memory/recall"] = {"hits": [doc("memory", "x"), doc("memory", "want")]}
        _, result, _ = self.run_set([line("A", "memory", "want")], "--memory", "recall")
        self.assertEqual(self.places(result), {"A": 2})
        self.assertNotIn("/api/search", self.paths())
        # Naming a session would write into the recall ledger.
        self.assertNotIn("session", [k for _, _, params, _, _ in self.fake.seen for k in params])

    def test_a_session_by_its_helper(self):
        parent, helper, other = (f"019a0000-0000-7000-8000-00000000000{n}" for n in (1, 2, 3))
        self.fake.answers["/api/sessions/recollect"] = {
            "sessions": [{"session_id": parent, "helper_session_id": helper}, {"session_id": other}]
        }
        _, result, _ = self.run_set([line("H", "conversation", helper), line("P", "session", other)])
        self.assertEqual(self.places(result), {"H": 1, "P": 2})

    def test_the_beginning_of_a_session_id_is_refused(self):
        # Another conversation with the same first signs would count as the right one.
        for start in ("019a0000", "019a0000-000", "019a0000-0000-7000-8000-00000000000"):
            code, _, out = self.run_set([line("P", "conversation", start)])
            self.assertEqual(code, 2, start)
            self.assertIn("whole session id", out)
        self.assertEqual(self.fake.seen, [])

    def test_the_same_id_in_another_corpus_is_another_document(self):
        self.fake.answers["/api/search"] = {"hits": [doc("other", "same", "index.html"), doc("docs", "same", "index.html")]}
        lines = [line("I", "document", "docs/same"), line("P", "document", "docs/index.html"), line("B", "document", "same")]
        _, result, _ = self.run_set(lines)
        self.assertEqual(self.places(result), {"I": 2, "P": 2, "B": 1})

    def test_a_corpus_without_a_model_is_asked_for_words(self):
        self.fake.answers["/api/kbs"] = [
            {"name": "docs", "kind": "documents", "embedding_model": None},
            {"name": "other", "kind": "documents", "embedding_model": "m"},
        ]

        def search(params, _):
            if params["scope"] == "one" and params.get("kb") == "docs" and params["mode"] != "keyword":
                return 400, {}
            return {"hits": [{"id": "h1"}] if params["scope"] == "one" else []}

        self.fake.answers["/api/search"] = search
        for here in ("docs", "other"):
            _, result, _ = self.run_set([line("A", "document", "h1")], "--here", here)
            self.assertEqual(self.places(result), {"A": 1}, here)
        self.assertEqual([p["mode"] for _, _, p, _, _ in self.fake.seen if p.get("scope") == "one"], ["keyword", "hybrid"])

    def test_a_list_shorter_than_the_last_column_is_refused(self):
        code, _, out = self.run_set([line("A", "document", "d")], "--limit", "5")
        self.assertEqual((code, self.fake.seen), (2, []))
        self.assertIn("at least 20", out)

    def test_the_same_run_twice_gives_the_same_places(self):
        self.fake.answers["/api/search"] = {"hits": [doc("docs", f"d{i}") for i in range(20)]}
        lines = [line("A", "document", "d7"), line("B", "document", ["nope", "d0"]), line("C", "document", "absent")]
        first, second = self.run_set(lines), self.run_set(lines)
        self.assertEqual(first[1], second[1])
        self.assertEqual(first[2], second[2])
        self.assertEqual(self.places(first[1]), {"A": 8, "B": 1, "C": None})

    def test_counts_in_the_first_1_3_5_and_20(self):
        self.fake.answers["/api/search"] = {"hits": [doc("docs", f"d{i}") for i in range(25)]}
        lines = [line(f"L{i}", "document", f"d{i}") for i in (0, 2, 4, 19, 20)]
        lines.append({"id": "U", "kind": "document", "words": "nobody knows"})
        _, result, out = self.run_set(lines)
        row = result["kinds"]["document"]
        self.assertEqual([row["asked"]] + [row[f"first_{c}"] for c in (1, 3, 5, 20)], [5, 1, 2, 3, 4])
        self.assertIn("no known answer, not asked: U", out)


class LateAndFailing(Case):
    def test_a_timeout_the_daemon_names_is_late(self):
        self.fake.answers["/api/sessions/recollect"] = {
            "sessions": [],
            "degraded": [{"kb": "sessions", "lane": "recollect", "error_class": "timeout"}],
        }
        _, result, out = self.run_set([line("A", "conversation", "x")])
        self.assertEqual(result["kinds"]["conversation"]["late"], 1)
        self.assertIn("late: sessions/recollect timeout", out)

    def test_a_slow_answer_is_late(self):
        def slow(params, _):
            time.sleep(0.1)
            return {"hits": [doc("docs", "d")]}

        self.fake.answers["/api/search"] = slow
        _, result, _ = self.run_set([line("A", "document", "d")], "--late-after", "0.05")
        self.assertEqual((self.places(result), result["kinds"]["document"]["late"]), ({"A": 1}, 1))

    def test_no_answer_is_named_and_the_others_are_asked(self):
        def search(params, _):
            if params["q"] == "slow":
                time.sleep(1.2)
            if params["q"] == "broken":
                return 500, {}
            return {"hits": [doc("docs", "d")]}

        self.fake.answers["/api/search"] = search
        lines = [line("S", "document", "d", "slow"), line("B", "document", "d", "broken"), line("G", "document", "d")]
        code, result, out = self.run_set(lines, "--timeout", "0.6")
        row = result["kinds"]["document"]
        self.assertEqual((code, row["asked"], row["no_answer"], row["late"], row["first_1"]), (0, 3, 2, 1, 1))
        self.assertIn("HTTP 500", out)
        self.assertIn("late: no answer in time", out)

    def test_what_answered_counts_when_the_other_corpora_fail(self):
        def search(params, _):
            return {"hits": [{"id": "h1"}]} if params["scope"] == "one" else (500, {})

        self.fake.answers["/api/search"] = search
        _, result, out = self.run_set([line("A", "document", "h1"), line("B", "document", "far")], "--here", "docs")
        self.assertEqual({r["id"]: (r["place"], r["state"]) for r in result["lookups"]}, {"A": (1, "found"), "B": (None, "no answer")})
        self.assertIn("other corpora: HTTP 500", out)

    def test_a_failed_lookup_is_not_a_miss(self):
        self.fake.answers["/api/lookup"] = (500, {})
        self.fake.answers["/api/search"] = {"hits": [doc("docs", "d1")]}
        words = "a-b-c-2026"
        _, result, out = self.run_set([line("A", "document", "d1", words), line("B", "document", "d2", words)])
        self.assertEqual({r["id"]: r["state"] for r in result["lookups"]}, {"A": "found", "B": "no answer"})
        self.assertIn("/api/lookup: HTTP 500", out)

    def test_parts_asked_side_by_side_are_not_late_together(self):
        def slow(params, _):
            time.sleep(0.5)
            return {"hits": [{"id": "h1"}] if params["scope"] == "one" else []}

        self.fake.answers["/api/search"] = slow
        _, result, _ = self.run_set([line("A", "document", "h1")], "--here", "docs", "--late-after", "0.9")
        self.assertEqual(result["kinds"]["document"]["late"], 0)

    def test_a_late_part_of_any_shape_is_named_without_the_words(self):
        self.fake.answers["/api/sessions/find"] = {
            "rows": [{"session_id": "s"}],
            "late": [{"kb": "sessions", "q": "zebra"}, 7],
            "not_searched": True,
            "degraded": ["digest"],
        }
        _, result, out = self.run_set([line("A", "conversation", "s", "zebra")])
        self.assertEqual(self.places(result), {"A": 1})
        self.assertIn("late: digest; late: sessions; late: unnamed part", out)
        self.assertNotIn("zebra", out + json.dumps(result))

    def test_a_redirect_is_not_followed(self):
        self.fake.answers["/api/search"] = (302, {})
        code, result, _ = self.run_set([line("A", "document", "d")])
        self.assertEqual((code, result["kinds"]["document"]["no_answer"]), (1, 1))
        self.assertNotIn("/api/elsewhere", self.paths())


class Routes(Case):
    def test_without_the_new_routes(self):
        self.fake.answers["/api/sessions/recollect"] = {"sessions": [{"session_id": "s"}]}
        _, result, out = self.run_set([line("B", "board", "kb#1"), line("C", "conversation", "s"), line("B2", "board", "kb#2")])
        # A board nothing searches is not a miss, and has no score.
        self.assertEqual(result["kinds"]["board"]["not_searched"], 2)
        self.assertRegex(out, r"board\s+2\s+-\s+-\s+-\s+-")
        self.assertIn("conversation: GET /api/sessions/recollect", out)
        self.assertEqual(self.places(result)["C"], 1)
        # An absent route is asked once.
        self.assertEqual(self.paths().count("/api/slates-search"), 1)

    def test_with_the_new_routes(self):
        self.fake.answers["/api/slates-search"] = {"rows": [{"slug": "kb", "num": 4}], "some": [{"slug": "kb", "num": 9}]}
        self.fake.answers["/api/sessions/find"] = {"rows": [{"session_id": "s"}], "late": ["meaning"]}
        _, result, out = self.run_set([line("B", "board", "kb#9"), line("C", "conversation", "s")])
        self.assertEqual(self.places(result), {"B": 2, "C": 1})
        self.assertEqual(result["kinds"]["conversation"]["late"], 1)
        self.assertNotIn("/api/sessions/recollect", self.paths())
        # The words of the newer routes travel in the body, not in the address.
        for method, path, params, body, _ in self.fake.seen:
            if method == "POST":
                self.assertEqual((params, body["q"]), ({}, "some plain words"), path)

    def test_the_newer_routes_are_not_asked_for_more_than_they_give(self):
        self.fake.answers["/api/sessions/find"] = {"rows": []}
        self.run_set([line("C", "conversation", "s")], "--limit", "100")
        self.assertEqual([body["limit"] for *_, body, _ in self.fake.seen if body], [50])

    def test_engine_today_asks_no_new_route(self):
        self.fake.answers["/api/sessions/find"] = {"rows": [{"session_id": "s"}]}
        self.fake.answers["/api/sessions/recollect"] = {"sessions": []}
        _, result, _ = self.run_set([line("C", "conversation", "s")], "--engine", "today")
        self.assertEqual(self.places(result), {"C": None})
        self.assertFalse([p for m, p, _, _, _ in self.fake.seen if m == "POST"])

    def test_an_answer_of_unknown_shape_is_not_a_miss(self):
        self.fake.answers["/api/slates-search"] = {"found": []}
        self.fake.answers["/api/sessions/find"] = {"rows": [{"name": "?"}]}
        _, result, out = self.run_set([line("B", "board", "kb#1"), line("C", "conversation", "s")])
        self.assertEqual(result["kinds"]["all"]["no_answer"], 2)
        self.assertIn("does not know its shape", out)

    def test_only_a_pasted_thing_is_looked_up_and_stands_on_top(self):
        self.fake.answers["/api/lookup"] = {"rows": [{"kb": "docs", "id": "d9", "source_relative": "a-b-c-2026.html"}]}
        self.fake.answers["/api/search"] = {"hits": [doc("docs", "d1")]}
        lines = [line("P", "document", "d1", "a-b-c-2026"), line("W", "document", "d1", "plain words")]
        _, result, _ = self.run_set(lines)
        self.assertEqual(self.places(result), {"P": 2, "W": 1})
        self.assertEqual(self.paths().count("/api/lookup"), 1)


class Privacy(Case):
    def test_the_words_and_the_token_are_never_printed(self):
        self.fake.answers["/api/search"] = lambda params, _: (500, {}) if "secret" in params["q"] else {"hits": []}
        lines = [line("A", "document", "d", "zebra secret"), line("B", "document", "d", "walrus")]
        with mock.patch.dict(os.environ, {"KB_TOKEN": "tok-123"}):
            _, result, out = self.run_set(lines)
        printed = out + json.dumps(result)
        for word in ("zebra", "walrus", "tok-123"):
            self.assertNotIn(word, printed)
        self.assertEqual({auth for *_, auth in self.fake.seen}, {"Bearer tok-123"})


class PublicSet(Case):
    def test_every_kind_is_there_and_each_line_can_be_answered(self):
        lines = lookups.read_set([PUBLIC])
        self.assertEqual(len(lines), 15)
        self.assertEqual({item["kind"] for item in lines}, set(lookups.KINDS))
        research = os.path.join(HERE, "..", "docs", "research")
        for item in lines:
            self.assertEqual(len(item["answer"]), 1, item["id"])
            if item["kind"] == "document":
                self.assertTrue(os.path.isfile(os.path.join(research, item["answer"][0])), item["id"])

    def test_a_broken_line_stops_the_run_and_names_its_place(self):
        code, result, out = self.run_set([line("A", "document", "d"), line("A", "document", "d")])
        self.assertEqual((code, result, self.fake.seen), (2, None, []))
        self.assertIn("set.jsonl:2", out)


if __name__ == "__main__":
    unittest.main()
