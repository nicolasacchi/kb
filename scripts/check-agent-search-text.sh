#!/usr/bin/env bash
# check-agent-search-text.sh — the texts Claude Code and omp get at every
# session start both name the one search command, and stay short. No compile.
#
#   scripts/check-agent-search-text.sh              check this tree
#   scripts/check-agent-search-text.sh --root DIR   check another tree
#   scripts/check-agent-search-text.sh --self-test  prove that each check fails
#
# Part of `just doc-anchors`; --self-test is part of `just ci-selfcheck`.
#
# Each text must name `kb search`, `kb show` and `--also`, must not send an
# agent to `kb recollect` (one way to look something up, not two), and may not
# be longer than its limit in bytes. The limits are the sizes from before
# `kb search` came in: they only go down. A new sentence replaces an old one.
set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"

exec python3 -I - "$HERE/.." "$@" <<'PY'
import json
import os
import re
import sys
import tempfile

HOOKS = "plugins/kb-memory/hooks"
OMP = HOOKS + "/kb-omp-memory-backend.ts"
TEXTS = (
    ("Claude Code", HOOKS + "/memory-protocol.txt", 4494),
    ("Claude Code", HOOKS + "/CLAUDE.memory.md", 5402),
    ("omp", OMP, 601),
)
NEEDED = ("kb search", "kb show", "--also")
RETIRED = "recollect"


def text_of(root, path):
    with open(os.path.join(root, path), encoding="utf-8") as f:
        whole = f.read()
    if path != OMP:
        return whole
    block = re.search(r"KB_DEVELOPER_INSTRUCTIONS = \[(.*?)\]\.join\(", whole, re.S)
    if not block:
        return None
    lines = re.findall(r'^\s*("(?:[^"\\]|\\.)*"),$', block.group(1), re.M)
    return "\n".join(json.loads(line) for line in lines)


def problems(root):
    found = []
    for agent, path, limit in TEXTS:
        try:
            text = text_of(root, path)
        except OSError as e:
            found.append(f"{path}: cannot read it: {e.strerror}")
            continue
        if not text:
            found.append(f"{path}: KB_DEVELOPER_INSTRUCTIONS not found")
            continue
        for word in NEEDED:
            if word not in text:
                found.append(f"{path}: the {agent} text does not name `{word}`")
        if RETIRED in text:
            found.append(f"{path}: the {agent} text still names `{RETIRED}`; use `kb search`")
        size = len(text.encode("utf-8"))
        if size > limit:
            found.append(f"{path}: the {agent} text has {size} bytes, the limit is {limit}")
    return found


def write(root, path, text):
    whole = os.path.join(root, path)
    os.makedirs(os.path.dirname(whole), exist_ok=True)
    with open(whole, "w", encoding="utf-8") as f:
        f.write(text)


def self_test():
    good = "kb search x --also y, then kb show z"

    def tree(root, changed=None, text=good):
        for _, path, _ in TEXTS:
            t = text if path == changed else good
            if path == OMP:
                t = "const KB_DEVELOPER_INSTRUCTIONS = [\n  " + json.dumps(t) + ",\n].join(\"\\n\");\n"
            write(root, path, t)

    bad = 0
    with tempfile.TemporaryDirectory() as root:
        tree(root)
        if problems(root):
            bad += 1
            print("self-test: a good tree must pass:", problems(root))
        for _, path, limit in TEXTS:
            cases = [good.replace(word, "") for word in NEEDED]
            cases += [good + " kb recollect", good + "x" * limit]
            for text in cases:
                tree(root, path, text)
                if len(problems(root)) != 1:
                    bad += 1
                    print(f"self-test: {path}: expected one problem, got {problems(root)}")
        tree(root)
        os.remove(os.path.join(root, OMP))
        if len(problems(root)) != 1:
            bad += 1
            print("self-test: a missing file must be a problem")
    print("check-agent-search-text self-test:", "failed" if bad else "ok")
    return 1 if bad else 0


def main(root, args):
    if args == ["--self-test"]:
        return self_test()
    if len(args) == 2 and args[0] == "--root":
        root = args[1]
    elif args:
        print("usage: check-agent-search-text.sh [--root DIR | --self-test]", file=sys.stderr)
        return 2
    found = problems(root)
    for line in found:
        print("check-agent-search-text:", line, file=sys.stderr)
    if found:
        return 1
    print(f"check-agent-search-text: {len(TEXTS)} texts name kb search and kb show, each within its limit")
    return 0


sys.exit(main(sys.argv[1], sys.argv[2:]))
PY
