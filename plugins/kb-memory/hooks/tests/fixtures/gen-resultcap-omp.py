#!/usr/bin/env python3
"""Generate resultcap-omp-session.jsonl: SYNTHETIC omp v3 transcript for the
tool-result cap. The capture's jq program and its Rust twin both keep the first
16384 characters of a result (code points, never bytes). Invented ids only.
Run: python3 -I gen-resultcap-omp.py > resultcap-omp-session.jsonl
(Named without the omp- prefix on purpose: omp-*.jsonl fixtures are globbed by
the Rust chain tests and need an omp-chain-goldens.json entry.)

The five results, by tool call id:
  rc_whole  10000 characters: kept whole.
  rc_edge   two text parts of 8192 and 8191 characters; joined by a newline
            they are exactly 16384 characters: kept whole.
  rc_over   16385 characters, with a 600 character intent. The first character
            is 4 bytes in UTF-8 and the last two are 2 bytes each, so a cut
            that counted bytes keeps 16381 characters, one that counted UTF-16
            units keeps 16383, and the right one keeps 16384 (only the last
            character goes). The intent prefix is cut to 500 on its own.
  rc_long   20000 characters beside an image: cut at 16384, image kept.
  rc_error  a failed bash call of 16400 characters: cut at 16384 as well.
"""
import json
import sys

CAP = 16384
DIGITS = "0123456789"


def e(**k):
    # Bytes, so the output is UTF-8 whatever the locale says.
    line = json.dumps(k, separators=(",", ":"), ensure_ascii=False) + "\n"
    sys.stdout.buffer.write(line.encode("utf-8"))


def ts(sec):
    return "2026-12-06T09:00:%02d.000Z" % sec


def result(n, call, tool, content, **extra):
    m = {"role": "toolResult", "toolCallId": call, "toolName": tool,
         "content": content, "isError": False}
    m.update(extra)
    e(type="message", id="0000c%03x" % n, parentId="0000c%03x" % (n - 1),
      timestamp=ts(n), message=m)


def text(s):
    return {"type": "text", "text": s}


over = "\U00010348" + "c" * (CAP - 2) + "\u00e9" + "\u00fc"
assert len(over) == CAP + 1

e(type="session", version=3, id="7a11c0de-0002-4000-8000-00000000cab5",
  timestamp=ts(0), cwd="/work/demo", title="result cap")
e(type="message", id="0000c001", parentId=None, timestamp=ts(1),
  message={"role": "user", "content": [text("read the long files")]})
e(type="message", id="0000c002", parentId="0000c001", timestamp=ts(2),
  message={"role": "assistant", "model": "prov/model-x", "content": [
      {"type": "toolCall", "id": "rc_whole", "name": "read", "arguments": {"path": "/work/demo/a.txt"}},
      {"type": "toolCall", "id": "rc_edge", "name": "read", "arguments": {"path": "/work/demo/b.txt"}},
      {"type": "toolCall", "id": "rc_over", "name": "read", "arguments": {"path": "/work/demo/c.txt"}},
      {"type": "toolCall", "id": "rc_long", "name": "read", "arguments": {"path": "/work/demo/d.png"}},
      {"type": "toolCall", "id": "rc_error", "name": "bash", "arguments": {"command": "make"}}]})
e(type="custom", customType="tool_execution_start", id="0000c003", parentId="0000c002",
  timestamp=ts(3), data={"toolCallId": "rc_over", "toolName": "read", "intent": "w" * 600})
result(4, "rc_whole", "read", [text(DIGITS * 1000)])
result(5, "rc_edge", "read", [text("a" * 8192), text("b" * 8190 + "Z")])
result(6, "rc_over", "read", [text(over)])
result(7, "rc_long", "read", [
    text(DIGITS * 2000),
    {"type": "image",
     "data": "blob:sha256:" + "c4" * 32,
     "mimeType": "image/png"}])
result(8, "rc_error", "bash", [text("e" * 16400)], details={"exitCode": 2}, isError=True)
e(type="message", id="0000c009", parentId="0000c008", timestamp=ts(9),
  message={"role": "assistant", "model": "prov/model-x", "content": [text("All read.")]})
