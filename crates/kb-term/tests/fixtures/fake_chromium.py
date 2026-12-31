#!/usr/bin/env python3
"""A Chromium for tests: it speaks the pipe protocol and has no pages at all.

Beside itself it writes `<file>.log`, one JSON line for each message, and it reads
the words in `<file>.mode` each time it needs one:
  stubborn   the password field cannot be emptied
  form       the page came from a form
  moving     there is a new picture as soon as the last one is confirmed
  large      a picture is larger than a view may get, until its quality is 30
  nosandbox  it does not start, for want of a sandbox

A press at the right edge opens a window, one at the lower edge closes the page.
"""
import base64
import json
import os
import sys

ME = os.path.abspath(__file__)

if "--version" in sys.argv:
    print("Chromium 161.0.1.2 built on nothing")
    sys.exit(0)


def mode(word):
    try:
        with open(ME + ".mode") as f:
            return word in f.read().split()
    except OSError:
        return False


if mode("nosandbox"):
    sys.stderr.write("FATAL: No usable sandbox! See the documentation.\n")
    sys.exit(1)

log = open(ME + ".log", "a", buffering=1)
folder = next(a.split("=", 1)[1] for a in sys.argv if a.startswith("--user-data-dir="))
with open(os.path.join(folder, "Logins"), "a") as f:
    f.write("one login\n")

targets = {"PAGE1": {"type": "page", "url": "about:blank"}}
sessions = {}
discover = set()
field = {}
count = 0
quality = {}


def fresh(name):
    global count
    count += 1
    return "%s%d" % (name, count)


def send(message, session):
    if session:
        message["sessionId"] = session
    os.write(4, json.dumps(message).encode() + b"\0")


def event(method, params, session):
    send({"method": method, "params": params}, session)


def info(target):
    t = targets[target]
    out = {"targetId": target, "type": t["type"], "url": t["url"], "title": "words of the page"}
    if t.get("opener"):
        out["openerId"] = t["opener"]
    return out


def tell(method, params):
    for session in sorted(discover):
        event(method, params, session)


def open_page(url, opener=None):
    target = fresh("PAGE")
    targets[target] = {"type": "page", "url": url, "opener": opener}
    tell("Target.targetCreated", {"targetInfo": info(target)})
    return target


def close_page(target):
    targets.pop(target)
    for session in [s for s, (t, _) in sessions.items() if t == target]:
        drop(session)
    tell("Target.targetDestroyed", {"targetId": target})


def drop(session):
    _, parent = sessions.pop(session, (None, None))
    discover.discard(session)
    event("Target.detachedFromTarget", {"sessionId": session}, parent)
    for child in [s for s, (_, p) in sessions.items() if p == session]:
        drop(child)


def picture(session):
    size = 1_100_000 if mode("large") and quality[session] > 30 else 100
    data = base64.b64encode(b"\xff\xd8" + b"p" * size).decode()
    shape = {"deviceWidth": 1280, "deviceHeight": 720}
    event("Page.screencastFrame", {"data": data, "metadata": shape, "sessionId": 1}, session)


def evaluate(target, words):
    if "return ops.probe()" in words:
        secret = targets[target]["url"].startswith("https:")
        return {"login": secret, "focus": True, "kind": "password" if secret else None}
    if "return ops.filled()" in words:
        return bool(field.get(target))
    if "return ops.empty()" in words:
        held = bool(field.get(target))
        if not mode("stubborn"):
            field[target] = ""
        return int(held)
    return "answer"


def do(method, params, session):
    target = sessions.get(session, (None, None))[0]
    if method == "Browser.getVersion":
        return {"product": "Chrome/161.0.1.2"}
    if method == "Browser.close":
        sys.exit(0)
    if method == "Test.crash":
        os._exit(1)
    if method == "Target.attachToBrowserTarget":
        new = fresh("ROOT")
        sessions[new] = (None, session)
        return {"sessionId": new}
    if method == "Target.setDiscoverTargets":
        discover.add(session)
        for t in list(targets):
            event("Target.targetCreated", {"targetInfo": info(t)}, session)
    if method == "Target.getTargets":
        return {"targetInfos": [info(t) for t in targets]}
    if method == "Target.attachToTarget":
        t = params["targetId"]
        if t not in targets:
            raise KeyError(t)
        new = fresh("S")
        sessions[new] = (t, session)
        event("Target.attachedToTarget", {"sessionId": new, "targetInfo": info(t)}, session)
        return {"sessionId": new}
    if method == "Target.detachFromTarget":
        drop(params["sessionId"])
    if method == "Target.createTarget":
        return {"targetId": open_page(params["url"])}
    if method == "Target.closeTarget":
        close_page(params["targetId"])
    if method == "Page.getLayoutMetrics":
        return {"cssLayoutViewport": {"clientWidth": 1280, "clientHeight": 720}}
    if method == "Page.getFrameTree":
        return {"frameTree": {"frame": {"id": target}}}
    if method == "Page.createIsolatedWorld":
        return {"executionContextId": 1}
    if method == "Page.getNavigationHistory":
        how = "form_submit" if mode("form") else "typed"
        return {"currentIndex": 0, "entries": [{"id": 1, "transitionType": how}]}
    if method == "Page.navigate":
        targets[target]["url"] = params["url"]
        tell("Target.targetInfoChanged", {"targetInfo": info(target)})
        return {"frameId": target}
    if method == "Page.reload":
        event("Page.loadEventFired", {}, session)
    if method == "Page.startScreencast":
        quality[session] = params["quality"]
        picture(session)
    if method == "Page.screencastFrameAck" and mode("moving"):
        picture(session)
    if method == "Runtime.evaluate":
        return {"result": {"value": evaluate(target, params["expression"])}}
    if method == "Input.insertText":
        field[target] = field.get(target, "") + params["text"]
    if method == "Input.dispatchKeyEvent" and params["type"] == "keyDown":
        field[target] = field.get(target, "") + params.get("text", "")
    if method == "Input.dispatchMouseEvent" and params["type"] == "mousePressed":
        if params["x"] > 1200:
            open_page("https://second.example/", target)
        elif params["y"] > 700:
            close_page(target)
    return {}


held = b""
while True:
    chunk = os.read(3, 65536)
    if not chunk:
        break
    held += chunk
    while b"\0" in held:
        raw, held = held.split(b"\0", 1)
        message = json.loads(raw)
        method, params = message["method"], message.get("params", {})
        session = message.get("sessionId")
        told = {k: v for k, v in params.items() if k != "expression"}
        log.write(json.dumps({"method": method, "params": told, "session": session}) + "\n")
        try:
            send({"id": message["id"], "result": do(method, params, session)}, session)
        except KeyError:
            error = {"code": -32000, "message": "No target with given id found"}
            send({"id": message["id"], "error": error}, session)
