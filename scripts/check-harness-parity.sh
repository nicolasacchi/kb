#!/usr/bin/env bash
# check-harness-parity.sh — every difference between what Claude Code and omp
# get from kb is a written decision, in docs/harness-parity.tsv. No compile.
#
#   scripts/check-harness-parity.sh              check this tree
#   scripts/check-harness-parity.sh --root DIR   check another tree
#   scripts/check-harness-parity.sh --self-test  prove that each check fails
#
# Part of `just doc-anchors`; --self-test is part of `just ci-selfcheck`.
#
# The table's columns, tab separated: kind, key, omp, proof, note. Every row
# has a note.
#
#   hook         key = "Event" or "Event:word" of
#                plugins/kb-memory/hooks/hooks.json. omp = an event kb-omp.ts
#                listens to with pi.on("..."), or "none". proof = a test under
#                plugins/kb-memory/hooks/tests that names that event ("-" with
#                "none"; the note then says why and what the nearest way is).
#   claude-only  key = "<file> :: <piece of the line>": a line outside tests
#                that compares a harness with "claude" and not with "omp".
#                omp = "same" (omp gets it another way) or "none"; proof = "-".
#                One row covers one line.
#
# It also checks that every command group, key and quick reply that claude has
# in web/src/terminal/commands/defaults.json, omp has too (slash command names
# differ between the two agents and are not compared).
#
# WHAT IT CANNOT SEE: a `match` arm with "claude" on a line of its own, a
# comparison split over two lines, a variable that is not called harness or h,
# a list or map that names claude alone, and a feature that never names an
# agent. The web capability table has its own guard: OMP_GAPS in
# web/src/terminal/harnessCaps.test.ts.
set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"

exec python3 -I - "$HERE/.." "$@" <<'PY'
import json
import os
import re
import shutil
import sys
import tempfile

TABLE = "docs/harness-parity.tsv"
HOOKS = "plugins/kb-memory/hooks"
DEFAULTS = "web/src/terminal/commands/defaults.json"
SOURCES = ("web/src", "crates/kb-server", "crates/kb-term", "crates/kb-core", "crates/kb-cli")
ADVICE = ("This works for Claude only. Make it work in omp, or write in "
          "docs/harness-parity.tsv why it cannot and what the person sees instead.")

NAME = r'(?:\b\w*[Hh]arness\w*|\bh)\b(?:["\']\])?(?:\.\w+\([^()]*\))*'
OP = r'(?:===|!==|==|!=)'
def value(word, variant):
    return r'(?:Some\(\s*)?(?:"%s"|\'%s\'|Harness::%s\b)' % (word, word, variant)
CLAUDE = value("claude", "Claude")
OMP = value("omp", "Omp")
FORMS = re.compile("|".join((
    NAME + r'\)?\s*' + OP + r'\s*' + CLAUDE,
    CLAUDE + r'\)?\s*' + OP + r'\s*' + NAME,
    r'matches!\(\s*[^;|]*,\s*' + CLAUDE + r'\)?\s*\)',
)))
ALSO_OMP = re.compile("|".join((OP + r'\s*' + OMP, OMP + r'\)?\s*' + OP, r'\|\s*' + OMP)))
TEST_ATTR = re.compile(r'#\[cfg\((?:all\()?test\b')
TEST_MODULE = re.compile(r'(?:pub(?:\([a-z]+\))? )?mod \w+ \{')


def read(root, rel):
    with open(os.path.join(root, rel), encoding="utf-8") as f:
        return f.read()


def rows(root, errors):
    out = []
    for n, line in enumerate(read(root, TABLE).splitlines(), 1):
        if not line.strip() or line.startswith("#") or line.startswith("kind\t"):
            continue
        cells = line.split("\t")
        where = "%s:%d" % (TABLE, n)
        if len(cells) != 5:
            errors.append("%s: %d columns, not 5 (a row without a reason?)" % (where, len(cells)))
            continue
        kind, key, omp, proof, note = (c.strip() for c in cells)
        if kind not in ("hook", "claude-only"):
            errors.append("%s: unknown kind %r" % (where, kind))
        elif not note or note == "-":
            errors.append("%s: the row for %s has no reason" % (where, key))
        else:
            out.append((where, kind, key, omp, proof))
    return out


def hook_pairs(root):
    pairs = []
    for event, groups in json.loads(read(root, HOOKS + "/hooks.json"))["hooks"].items():
        for group in groups:
            matcher = group.get("matcher", "")
            if matcher:
                words = matcher.split("|")
            elif event == "SessionStart":
                words = ["startup", "resume", "clear", "compact"]
            else:
                words = [""]
            for word in words:
                pair = event + (":" + word if word else "")
                if pair not in pairs:
                    pairs.append(pair)
    return pairs


def check_hooks(root, table, errors):
    pairs = hook_pairs(root)
    extension = read(root, HOOKS + "/kb-omp.ts")
    listens = set(re.findall(r'^\s*pi\.on\??\(\s*"([^"]+)"', extension, re.M))
    seen = set()
    for where, kind, key, omp, proof in table:
        if kind != "hook":
            continue
        seen.add(key)
        if key not in pairs:
            errors.append("%s: hooks.json has no %s any more; remove the row" % (where, key))
        if omp == "none":
            continue
        if omp not in listens:
            errors.append("%s: kb-omp.ts does not listen to %r" % (where, omp))
        path = os.path.normpath(proof)
        if not path.startswith(HOOKS + "/tests/") or not os.path.isfile(os.path.join(root, path)):
            errors.append("%s: the proof %r is no test under %s/tests" % (where, proof, HOOKS))
        elif not re.search(r'(?<![\w.])%s(?![\w])' % re.escape(omp), read(root, path)):
            errors.append("%s: %s does not name %s" % (where, proof, omp))
    for pair in pairs:
        if pair not in seen:
            errors.append("hooks.json: %s has no row. %s" % (pair, ADVICE))


def source_files(root):
    for top in SOURCES:
        for folder, dirs, files in os.walk(os.path.join(root, top)):
            dirs[:] = sorted(d for d in dirs
                             if d not in ("tests", "fixtures", "generated", "node_modules", "target", "dist"))
            for name in sorted(files):
                if not name.endswith((".rs", ".ts", ".tsx")):
                    continue
                if ".test." in name or name == "tests.rs" or name.endswith("_tests.rs"):
                    continue
                yield os.path.relpath(os.path.join(folder, name), root)


def product_lines(rel, text):
    """The numbered lines of a file without its Rust test modules. A module
    ends at the next "}" in column 0, as rustfmt writes it."""
    attr = inside = False
    for n, line in enumerate(text.splitlines(), 1):
        if inside:
            inside = line != "}"
            continue
        if rel.endswith(".rs"):
            if TEST_ATTR.match(line):
                attr = True
            elif attr and TEST_MODULE.match(line):
                attr, inside = False, not line.endswith("}")
                continue
            elif not line.startswith("#["):
                attr = False
        yield n, line


def claude_lines(root):
    found = {}
    for rel in source_files(root):
        text = read(root, rel)
        if "claude" not in text and "Claude" not in text:
            continue
        for n, line in product_lines(rel, text):
            code = line.strip()
            if code.startswith(("//", "*", "/*", "{/*")):
                continue
            code = re.sub(r'\s//[^"\']*$', "", code)
            if FORMS.search(code) and not ALSO_OMP.search(code):
                found.setdefault(rel, []).append((n, code))
    return found


def check_claude_only(root, table, errors):
    open_lines = claude_lines(root)
    mine = []
    for where, kind, key, omp, _proof in table:
        if kind != "claude-only":
            continue
        rel, sep, piece = key.partition(" :: ")
        if not sep or not piece:
            errors.append('%s: the key is not "<file> :: <piece of the line>"' % where)
            continue
        if omp not in ("same", "none"):
            errors.append('%s: omp is "same" or "none", not %r' % (where, omp))
        mine.append((where, rel, piece))
    # Longest first, so a short piece does not take the line of a longer one.
    for where, rel, piece in sorted(mine, key=lambda r: -len(r[2])):
        lines = open_lines.get(rel, [])
        hit = next((i for i, (_, code) in enumerate(lines) if piece in code), None)
        if hit is None:
            errors.append("%s: no line of %s matches %r any more; remove or correct the row"
                          % (where, rel, piece))
        else:
            del lines[hit]
    for rel, lines in sorted(open_lines.items()):
        for n, code in lines:
            errors.append("%s:%d: %s\n    %s" % (rel, n, code, ADVICE))


def check_defaults(root, errors):
    harnesses = json.loads(read(root, DEFAULTS))["harnesses"]

    def keys(harness):
        out = set()
        for group in harnesses.get(harness, {}).get("groups", []):
            out.add("group " + group["id"])
            out.update("%s %s" % (i["kind"], i["id"]) for i in group["items"]
                       if i["kind"] in ("chord", "reply"))
        return out

    for key in sorted(keys("claude") - keys("omp")):
        errors.append("%s: claude has the %s and omp has not. %s" % (DEFAULTS, key, ADVICE))


def check(root):
    errors = []
    table = rows(root, errors)
    check_hooks(root, table, errors)
    check_claude_only(root, table, errors)
    check_defaults(root, errors)
    return errors


def self_test(real_root):
    fixture = {
        HOOKS + "/hooks.json": json.dumps({"hooks": {
            "Stop": [{"hooks": []}],
            "SessionStart": [{"matcher": "startup|resume", "hooks": []}],
        }}),
        HOOKS + "/kb-omp.ts": '  pi.on("session_stop", f);\n  pi.on("session_start", f);\n',
        HOOKS + "/tests/test-a.sh": "session_stop session_start\n",
        DEFAULTS: json.dumps({"harnesses": {
            "claude": {"groups": [{"id": "keys", "items": [{"id": "esc", "kind": "chord"}]}]},
            "omp": {"groups": [{"id": "keys", "items": [{"id": "esc", "kind": "chord"}]}]},
        }}),
        "web/src/a.ts": 'const x = harness === "claude";\n'
                        'const y = harness === "claude" || harness === "omp";\n'
                        '// harness === "claude"\n',
        "crates/kb-cli/src/a.rs": 'fn f() {}\n#[cfg(test)]\nmod tests {\n    fn g() { h == "claude"; }\n}\n',
        TABLE: "".join("\t".join(r) + "\n" for r in (
            ("kind", "key", "omp", "proof", "note"),
            ("hook", "Stop", "session_stop", HOOKS + "/tests/test-a.sh", "why"),
            ("hook", "SessionStart:startup", "session_start", HOOKS + "/tests/test-a.sh", "why"),
            ("hook", "SessionStart:resume", "none", "-", "why"),
            ("claude-only", 'web/src/a.ts :: const x = harness', "none", "-", "why"),
        )),
    }

    def edit(rel, old, new):
        def apply(files):
            assert old in files[rel], (rel, old)
            files[rel] = files[rel].replace(old, new, 1)
        return apply

    def add(rel, text):
        def apply(files):
            files[rel] = files.get(rel, "") + text
        return apply

    hooks = HOOKS + "/hooks.json"
    cases = [
        ("the fixture passes", None, None),
        ("a new hook event", edit(hooks, '"Stop":', '"Other": [{"hooks": []}], "Stop":'), "Other has no row"),
        ("a new matcher word", edit(hooks, "startup|resume", "startup|resume|fork"), "SessionStart:fork has no row"),
        ("a new claude line", add("web/src/a.ts", 'if (s.harness !== "claude") {}\n'), "a.ts:4"),
        ("the same line twice", add("web/src/a.ts", 'const x = harness === "claude";\n'), "a.ts:4"),
        ("a new Rust line", add("crates/kb-cli/src/b.rs", 'if e.harness.as_deref() != Some("claude") {}\n'), "b.rs:1"),
        ("a new line that reads JSON", add("crates/kb-cli/src/b.rs", 'if r["harness"].as_str().unwrap_or("") == "claude" {}\n'), "b.rs:1"),
        ("a line after a test module", add("crates/kb-cli/src/a.rs", 'fn k() { harness == "claude"; }\n'), "a.rs:6"),
        ("a new matches!", add("crates/kb-cli/src/b.rs", "if matches!(harness, Harness::Claude) {}\n"), "b.rs:1"),
        ("a row whose code is gone", edit("web/src/a.ts", "const x", "const z"), "any more"),
        ("a row without a reason", edit(TABLE, "-\twhy", "-\t"), "no reason"),
        ("a row with four columns", edit(TABLE, "-\twhy", "-"), "not 5"),
        ("an omp event that does not exist", edit(TABLE, "session_stop", "session_gone"), "does not listen"),
        ("a test that does not exist", edit(TABLE, "test-a.sh", "test-b.sh"), "no test under"),
        ("a test that does not name the event", edit(HOOKS + "/tests/test-a.sh", "session_stop ", ""), "does not name"),
        ("a key omp has not", edit(DEFAULTS, '"omp": {"groups": [{"id": "keys", "items": [{"id": "esc"',
                                   '"omp": {"groups": [{"id": "keys", "items": [{"id": "tab"'), "chord esc"),
    ]
    failed = 0
    for name, change, expect in cases:
        files = dict(fixture)
        if change:
            change(files)
        root = tempfile.mkdtemp(prefix="harness-parity.")
        try:
            for rel, text in files.items():
                os.makedirs(os.path.join(root, os.path.dirname(rel)), exist_ok=True)
                with open(os.path.join(root, rel), "w", encoding="utf-8") as f:
                    f.write(text)
            errors = check(root)
        finally:
            shutil.rmtree(root)
        good = not errors if expect is None else any(expect in e for e in errors)
        print("%s - %s" % ("ok  " if good else "FAIL", name))
        if not good:
            failed += 1
            print("\n".join("    " + e for e in errors))
    real = check(real_root)
    print("%s - the real tree passes" % ("ok  " if not real else "FAIL"))
    if real:
        failed += 1
        print("\n".join("    " + e for e in real))
    return 1 if failed else 0


def main(argv):
    root = os.path.normpath(argv[0])
    args = argv[1:]
    if args == ["--self-test"]:
        return self_test(root)
    if args[:1] == ["--root"] and len(args) == 2:
        root = args[1]
    elif args:
        print("usage: check-harness-parity.sh [--root DIR | --self-test]", file=sys.stderr)
        return 2
    errors = check(root)
    for e in errors:
        print("harness-parity: " + e, file=sys.stderr)
    if errors:
        return 1
    print("harness-parity: every difference between Claude Code and omp is written down")
    return 0


sys.exit(main(sys.argv[1:]))
PY
