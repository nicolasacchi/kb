#!/usr/bin/env python3
"""A fake daemon for test-ask.sh: just enough of the DISP41 question routes.

usage: python3 -I fake-ask-daemon.py <port-file> <log-file> <config-json>

Binds 127.0.0.1 on a free port, writes the port to <port-file>, appends one
JSON line per request to <log-file> ({method, path, auth, body}) and serves
until killed. The config picks the replies:

  record_status   HTTP status of POST /api/dispatch/question (default 200)
  record_body     JSON body of a 200 record (default {id: "d-1", wait_secs: 20})
  polls           list of JSON bodies, one per GET poll; the last one repeats
  poll_status     HTTP status of a poll (default 200)
  giveup_body     JSON body of the giveup answer (default {state: "expired"})
  giveup_status   HTTP status of the giveup (default 200)
Everything is synthetic: no real session, token or path appears here.
"""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port_file, log_file, raw = sys.argv[1], sys.argv[2], sys.argv[3]
cfg = json.loads(raw)
state = {"polls": 0}


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _read(self):
        n = int(self.headers.get("content-length") or 0)
        return self.rfile.read(n).decode() if n else ""

    def _log(self, body):
        with open(log_file, "a") as f:
            f.write(
                json.dumps(
                    {
                        "method": self.command,
                        "path": self.path,
                        "auth": self.headers.get("authorization", ""),
                        "body": body,
                    }
                )
                + "\n"
            )

    def _send(self, status, obj):
        data = json.dumps(obj).encode() if obj is not None else b""
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = self._read()
        self._log(body)
        if self.path.endswith("/giveup"):
            st = cfg.get("giveup_status", 200)
            self._send(st, cfg.get("giveup_body", {"id": "d-1", "state": "expired"}))
        elif self.path == "/api/dispatch/question":
            st = cfg.get("record_status", 200)
            if st == 200:
                self._send(200, cfg.get("record_body", {"id": "d-1", "wait_secs": 20, "enabled": True}))
            else:
                self._send(st, None if st == 404 else {"type": "urn:kb:errors:x"})
        else:
            self._send(404, None)

    def do_GET(self):
        self._log("")
        if self.path.startswith("/api/dispatch/question/"):
            polls = cfg.get("polls", [{"id": "d-1", "state": "pending"}])
            i = min(state["polls"], len(polls) - 1)
            state["polls"] += 1
            self._send(cfg.get("poll_status", 200), polls[i])
        else:
            self._send(404, None)


srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(port_file, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
