#!/usr/bin/env python3
"""Synthetic Claude Code transcripts + chain readers for test-capture-claude-segments.sh.

Every byte is generated here (no real session content). Run with `python3 -I`.

  gen <out> <turns> <rec-bytes> [sentinel]   deterministic: N turns are a prefix of N+k turns
  gen-parallel <out> <turns> <rec-bytes>     the same, with three calls a turn made in parallel
  chain <dir> <session-id> <out>             rebuild the chained transcript from the capture files
  dups <file>                                print how many `uuid` values appear more than once
  parts <dir> <session-id>                   print the capture file names of the chain, in order
"""
import datetime
import glob
import json
import os
import re
import sys


def rec(kind, n, parent, pad, extra=None):
    base = datetime.datetime(2026, 1, 1, tzinfo=datetime.timezone.utc) + datetime.timedelta(seconds=n)
    ts = base.strftime("%Y-%m-%dT%H:%M:%S.000Z")
    r = {"type": kind, "uuid": "u-%06d" % n, "parentUuid": parent, "sessionId": "claude-seg-sess",
         "cwd": "/c", "timestamp": ts}
    r.update(extra or {})
    return r


def gen(out, turns, size, sentinel):
    lines = []
    n = 0
    parent = None
    pad = "x" * max(0, size - 330)
    for t in range(turns):
        lines.append(json.dumps({"type": "file-history-snapshot", "messageId": "m%d" % t, "snapshot": {}}))
        n += 1
        text = "prompt %d %s" % (t, pad)
        if sentinel and t == 1:
            text = "prompt %d %s %s" % (t, sentinel, pad)
        lines.append(json.dumps(rec("user", n, parent, pad, {"message": {"role": "user", "content": text}})))
        parent = "u-%06d" % n
        n += 1
        tool = "tool-%d" % t
        lines.append(json.dumps(rec("assistant", n, parent, pad, {"message": {"role": "assistant", "content": [
            {"type": "text", "text": "working %d %s" % (t, pad)},
            {"type": "tool_use", "id": tool, "name": "Bash", "input": {}}]}})))
        parent = "u-%06d" % n
        n += 1
        lines.append(json.dumps(rec("user", n, parent, pad, {"toolUseResult": {"stdout": "ok"}, "message": {
            "role": "user", "content": [{"type": "tool_result", "tool_use_id": tool, "content": "ok " + pad}]}})))
        parent = "u-%06d" % n
        n += 1
        lines.append(json.dumps(rec("assistant", n, parent, pad, {"message": {"role": "assistant", "content": [
            {"type": "text", "text": "done %d %s" % (t, pad)}]}})))
        parent = "u-%06d" % n
    with open(out, "w") as f:
        f.write("\n".join(lines) + "\n")


def gen_parallel(out, turns, size):
    """A record per call, each the parent of the next; each result a child of its OWN
    call, so only the last one is on the chain."""
    lines = []
    n = 0
    parent = None
    pad = "x" * max(0, size - 330)

    def put(kind, up, extra):
        nonlocal n
        n += 1
        lines.append(json.dumps(rec(kind, n, up, pad, extra)))
        return "u-%06d" % n

    for t in range(turns):
        parent = put("user", parent, {"message": {"role": "user", "content": "prompt %d %s" % (t, pad)}})
        calls = []
        for c in range(3):
            tool = "tool-%d-%d" % (t, c)
            parent = put("assistant", parent, {"message": {"role": "assistant", "content": [
                {"type": "text", "text": pad}, {"type": "tool_use", "id": tool, "name": "Bash", "input": {}}]}})
            calls.append((parent, tool))
        for up, tool in calls:
            parent = put("user", up, {"toolUseResult": {"stdout": "ok"}, "message": {
                "role": "user", "content": [{"type": "tool_result", "tool_use_id": tool, "content": "ok " + pad}]}})
        parent = put("assistant", parent, {"message": {"role": "assistant", "content": [
            {"type": "text", "text": "done %d %s" % (t, pad)}]}})
    with open(out, "w") as f:
        f.write("\n".join(lines) + "\n")


def pre_of(path):
    s = open(path, encoding="utf-8").read()
    a = s.find("<pre>")
    b = s.find("</pre>", a)
    if a < 0 or b < 0:
        return None
    # The capture engine escapes ONLY & < > (kb_core::sessions::html_unescape).
    return re.sub(r"&(lt|gt|amp);", lambda x: {"lt": "<", "gt": ">", "amp": "&"}[x.group(1)], s[a + 5:b])


def files_of(d, sid):
    out = []
    bare = sorted(glob.glob(os.path.join(d, "session-*-%s.html" % sid)))
    if bare:
        out.append(bare[-1])
    ps = []
    for p in glob.glob(os.path.join(d, "session-*-%s-p*.html" % sid)):
        m = re.search(r"-p(\d+)\.html$", p)
        if m:
            ps.append((int(m.group(1)), p))
    out.extend(p for _, p in sorted(ps))
    return out


def chain(d, sid, out):
    buf = []
    for i, p in enumerate(files_of(d, sid)):
        body = pre_of(p)
        if i > 0:
            first, _, body = body.partition("\n")
            h = json.loads(first)
            assert h.get("type") == "adapter-meta" and h.get("segmentOf") == sid, first[:80]
        buf.append(body)
    with open(out, "w", newline="") as f:
        f.write("".join(buf))


def dups(path):
    seen = {}
    for line in open(path, encoding="utf-8"):
        try:
            u = json.loads(line).get("uuid")
        except ValueError:
            continue
        if u:
            seen[u] = seen.get(u, 0) + 1
    print(sum(1 for c in seen.values() if c > 1))


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[0] == "gen":
        gen(a[1], int(a[2]), int(a[3]), a[4] if len(a) > 4 else "")
    elif a[0] == "gen-parallel":
        gen_parallel(a[1], int(a[2]), int(a[3]))
    elif a[0] == "chain":
        chain(a[1], a[2], a[3])
    elif a[0] == "dups":
        dups(a[1])
    elif a[0] == "parts":
        print("\n".join(os.path.basename(p) for p in files_of(a[1], a[2])))
