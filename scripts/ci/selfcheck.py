#!/usr/bin/env python3
"""`just ci-selfcheck`: compile-free assertions that the CI itself cannot pass
without running. Every check reads committed text; nothing builds.

  1. every workflow declares `defaults.run.shell: bash` (pipefail by default)
     and a workflow-level `permissions:`; every job in it declares its own
     `permissions:` block;
  2. no workflow `run:` line, composite action (.github/actions/**) or justfile line pipes into a quiet `grep -q`/`grep -qE` (SIGPIPE
     under pipefail makes "found" read as "not found");
  3. the five path-filtered `code-*` jobs of ci.yml each call
     scripts/ci/code-changed.sh (and its --skip-message) and carry no inline
     copy of the filter;
  4. every `witness.py ... --lane X` in ci.yml names a lane that has a floor in
     ci/test-floors.toml, and every floor lane is witnessed;
  5. every `actions/checkout` pin is the same commit SHA with the same version
     label, and no workflow uses a floating checkout tag;
  6. deny.toml `review by <date>` exceptions have not expired;
  7. `just ci-code` runs the same test commands as ci.yml's `code-test` job
     (nextest with the `ci-code` profile, then a `--doc` step), and no
     workflow carries an unquoted `name:` scalar containing `: ` (invalid
     YAML: GitHub rejects the whole file, so the lane never runs).

  8. every lockstep-set member (arrow/lance/lancedb/datafusion families,
     scraper + ego-tree; invariant #1) is ignored ENTIRELY in the cargo block
     of .github/dependabot.yml (an `ignore` entry with no `update-types` or
     `versions` narrowing), so Dependabot can never move one member alone.
  9. for every lane of ci/nextest-legs.toml the ci.yml job it names has a
     `matrix:` `leg: [...]` equal to the lane's legs (same order), carries the
     lane's literal package selection and calls `nextest-legs.py args <lane>`
     (a leg missing from the matrix is a set of tests nobody builds or runs).

Usage: selfcheck.py [--today YYYY-MM-DD] [--root DIR]
"""
import argparse
import datetime
import glob
import os
import re
import sys

try:
    import tomllib
except ModuleNotFoundError:
    sys.exit("selfcheck.py needs python >= 3.11")

CODE_JOBS = ["code-drift", "code-lint", "code-test", "code-spa", "code-e2e"]


def jobs_of(text):
    """{job_id: block_text} for the top-level `jobs:` mapping."""
    lines = text.split("\n")
    try:
        start = lines.index("jobs:")
    except ValueError:
        return {}
    heads = [i for i in range(start + 1, len(lines)) if re.match(r"^  [A-Za-z0-9_-]+:\s*$", lines[i])]
    heads.append(len(lines))
    return {lines[a].strip().rstrip(":"): "\n".join(lines[a:b]) for a, b in zip(heads, heads[1:])}


QUIET_GREP = re.compile(r"\|\s*grep\s+(-[A-Za-z]*q[A-Za-z]*)\b")


def check_quiet_grep(root, errs):
    """`| grep -q` in a pipefail shell, in the files that run shell outside the
    workflow yml proper: composite actions and the justfile (F1 carry)."""
    paths = sorted(glob.glob(os.path.join(root, ".github/actions/**/*.yml"), recursive=True))
    paths.append(os.path.join(root, "justfile"))
    for path in paths:
        if not os.path.exists(path):
            continue
        name = os.path.relpath(path, root)
        for i, line in enumerate(open(path, encoding="utf-8").read().split("\n"), 1):
            if re.match(r"^\s*#", line):
                continue
            if QUIET_GREP.search(line):
                errs.append(f"{name}:{i}: `| grep -q` in a pipefail shell (SIGPIPE turns a match into a miss): {line.strip()[:90]}")


def check_workflows(root, errs):
    for path in sorted(glob.glob(os.path.join(root, ".github/workflows/*.yml"))):
        name = os.path.relpath(path, root)
        text = open(path, encoding="utf-8").read()
        head = text.split("\njobs:", 1)[0]
        if not re.search(r"^defaults:\n  run:\n    shell: bash\s*$", head, re.M):
            errs.append(f"{name}: no `defaults: run: shell: bash` (Actions' implicit shell has no pipefail)")
        if not re.search(r"^permissions:", head, re.M):
            errs.append(f"{name}: no workflow-level `permissions:` (declare `permissions: {{}}` and grant per job)")
        for job, block in jobs_of(text).items():
            if not re.search(r"^    permissions:", block, re.M):
                errs.append(f"{name}: job `{job}` declares no `permissions:`")
        for i, line in enumerate(text.split("\n"), 1):
            code = line.split("#", 1)[0] if re.match(r"^\s*#", line) else line
            if re.match(r"^\s*#", line):
                continue
            if re.search(r"\|\s*grep\s+(-[A-Za-z]*q[A-Za-z]*)\b", code):
                errs.append(f"{name}:{i}: `| grep -q` in a pipefail shell (SIGPIPE turns a match into a miss): {line.strip()[:90]}")


def check_code_jobs(root, errs):
    path = os.path.join(root, ".github/workflows/ci.yml")
    text = open(path, encoding="utf-8").read()
    jobs = jobs_of(text)
    for j in CODE_JOBS:
        block = jobs.get(j)
        if block is None:
            errs.append(f"ci.yml: job `{j}` not found")
            continue
        if "scripts/ci/code-changed.sh\n" not in block:
            errs.append(f"ci.yml: `{j}` does not call scripts/ci/code-changed.sh")
        if "scripts/ci/code-changed.sh --skip-message" not in block:
            errs.append(f"ci.yml: `{j}` skip step does not use code-changed.sh --skip-message")
        if re.search(r"crates/kb-\(code-\(server", block):
            errs.append(f"ci.yml: `{j}` still carries an inline copy of the path filter")
    # the script's regex must still cover the workflow files themselves
    script = open(os.path.join(root, "scripts/ci/code-changed.sh"), encoding="utf-8").read()
    for must in ('".github/workflows/ci.yml"', '"scripts/ci/code-changed.sh"', '"rust-toolchain.toml"', '"scripts/review-store/"',
                 '"ci/test-floors.toml"', '"scripts/ci/witness.py"', '".config/nextest.toml"', '"scripts/ci/selfcheck.py"',
                 '"ci/nextest-legs.toml"', '"scripts/ci/nextest-legs.py"'):
        if must not in script:
            errs.append(f"code-changed.sh no longer lists {must} (the filter must see its own definition)")


def check_witness(root, errs):
    text = open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read()
    used = set(re.findall(r"witness\.py\s+\S+\s+\S+\s+--lane\s+([A-Za-z0-9_-]+)", text))
    with open(os.path.join(root, "ci/test-floors.toml"), "rb") as fh:
        floors = tomllib.load(fh)
    for lane in sorted(used - set(floors)):
        errs.append(f"ci.yml witnesses lane `{lane}` but ci/test-floors.toml has no floor for it")
    for lane in sorted(set(floors) - used):
        errs.append(f"ci/test-floors.toml has a floor for `{lane}` that no ci.yml step witnesses")
    for lane, v in floors.items():
        if not isinstance(v.get("executed"), int) or v["executed"] < 1:
            errs.append(f"ci/test-floors.toml: `{lane}` has no positive integer `executed`")


def check_checkout_pins(root, errs):
    pins = {}
    for path in sorted(glob.glob(os.path.join(root, ".github/**/*.yml"), recursive=True)):
        for i, line in enumerate(open(path, encoding="utf-8"), 1):
            m = re.search(r"uses:\s*actions/checkout@(\S+)(?:\s+#\s*(\S+))?", line)
            if m:
                pins.setdefault((m.group(1), m.group(2)), []).append(f"{os.path.relpath(path, root)}:{i}")
    if len(pins) > 1:
        errs.append("actions/checkout is pinned inconsistently: " + "; ".join(f"{k} x{len(v)}" for k, v in pins.items()))
    for (ref, label), where in pins.items():
        if not re.fullmatch(r"[0-9a-f]{40}", ref):
            errs.append(f"actions/checkout@{ref} is not a commit SHA ({where[0]})")
        if not label or not re.fullmatch(r"v\d+\.\d+\.\d+", label):
            errs.append(f"actions/checkout@{ref[:8]} has no exact version label (got {label!r}) ({where[0]})")


def check_deny_review_by(root, today, errs):
    text = open(os.path.join(root, "deny.toml"), encoding="utf-8").read()
    seen = 0
    for i, line in enumerate(text.split("\n"), 1):
        for m in re.finditer(r"review[ -]by\s+(\d{4}-\d{2}-\d{2})", line, re.I):
            seen += 1
            d = datetime.date.fromisoformat(m.group(1))
            if today > d:
                errs.append(f"deny.toml:{i}: exception review-by {d} has EXPIRED (today {today}); re-review it and move the date, or drop the ignore")
    if seen == 0:
        # An EMPTY advisories.ignore list has nothing to expire (v0.45 N7 removed
        # the last three). A non-empty list with no review-by marker is the
        # vacuous case this guard exists for.
        try:
            ignores = tomllib.loads(text).get("advisories", {}).get("ignore", [])
        except tomllib.TOMLDecodeError:
            ignores = ["<unparseable deny.toml>"]
        if ignores or "[advisories]" not in text:
            errs.append("deny.toml: no `review by <date>` marker found -- the expiry check would be vacuous")


def check_ci_code_recipe(root, errs):
    """`just ci-code` must run what CI runs: nextest (profile ci-code) + --doc."""
    text = open(os.path.join(root, "justfile"), encoding="utf-8").read()
    m = re.search(r"^ci-code:\n((?:    .*\n|\n)*)", text, re.M)
    if not m:
        errs.append("justfile: no `ci-code:` recipe")
        return
    body = m.group(1)
    if not re.search(r"^    cargo nextest run\b.*--profile ci-code\b", body, re.M):
        errs.append("justfile: `ci-code` does not run `cargo nextest run --profile ci-code` like the CI code-test job")
    if not re.search(r"^    cargo test\b.*--doc\b", body, re.M):
        errs.append("justfile: `ci-code` has no `cargo test --doc` step (nextest skips doctests; CI runs one)")
    if re.search(r"^    cargo test\b(?!.*--doc)", body, re.M):
        errs.append("justfile: `ci-code` still runs a plain `cargo test` sweep CI replaced with nextest")


PLAIN_NAME_COLON = re.compile(r"^\s*(?:-\s+)?name:\s+([^\"'\s|>&*!%@`#\[{][^#]*?):\s")


def check_yaml_names(root, errs):
    for path in sorted(glob.glob(os.path.join(root, ".github/**/*.yml"), recursive=True)):
        for i, line in enumerate(open(path, encoding="utf-8"), 1):
            if PLAIN_NAME_COLON.match(line):
                errs.append(f"{os.path.relpath(path, root)}:{i}: unquoted `name:` scalar contains `: ` (invalid YAML): {line.strip()[:90]}")


LOCKSTEP_MEMBERS = ["lance", "lance-*", "lancedb", "arrow", "arrow-*", "datafusion", "datafusion-*", "scraper", "ego-tree"]


def check_dependabot_lockstep(root, errs):
    path = os.path.join(root, ".github/dependabot.yml")
    if not os.path.exists(path):
        return
    text = open(path, encoding="utf-8").read()
    # the cargo update block: from its package-ecosystem line to the next one
    blocks = re.split(r"(?m)^  - (?=package-ecosystem:)", text)
    cargo = next((b for b in blocks if re.match(r"package-ecosystem:\s*cargo\b", b)), None)
    if cargo is None:
        errs.append(".github/dependabot.yml: no cargo update block")
        return
    # ignore entries: `- dependency-name: "X"` plus its (more-indented) continuation lines
    entries = {}
    for m in re.finditer(r'''(?m)^      - dependency-name: ["']?([^"'\s]+)["']?[ \t]*\n((?:        [^\n]*\n)*)''', cargo):
        entries[m.group(1)] = m.group(2)
    for name in LOCKSTEP_MEMBERS:
        if name not in entries:
            errs.append(f".github/dependabot.yml: lockstep member `{name}` has no cargo `ignore` entry (invariant #1)")
        elif re.search(r"update-types|versions", entries[name]):
            errs.append(f".github/dependabot.yml: lockstep member `{name}` ignore is narrowed by update-types/versions; the set must be ignored entirely")


LEG_MATRIX = re.compile(r"^\s+leg:\s*\[([^\]\n]*)\][ \t]*(?:#.*)?$", re.M)


def check_nextest_legs(root, errs):
    """ci.yml's leg matrices must be the legs of ci/nextest-legs.toml.

    A nextest lane runs as one matrix job per leg: each leg asks
    scripts/ci/nextest-legs.py for its cargo target flags, and the witness job
    demands one report per toml leg. A leg the toml defines and the matrix
    omits is a set of tests nobody builds; the witness would notice only after
    a full run. A selection that differs from the lane's would resolve other
    features (another cache family) and other packages than the legs were
    computed for. This is the cargo-free half; `nextest-legs.py check` adds the
    cargo-metadata half (every test target in exactly one leg) and calls this
    function for the workflow half, so the two cannot disagree.
    """
    try:
        with open(os.path.join(root, "ci/nextest-legs.toml"), "rb") as fh:
            lanes = tomllib.load(fh).get("lane")
    except FileNotFoundError:
        errs.append("ci/nextest-legs.toml not found (it defines the legs of the nextest lanes)")
        return
    except tomllib.TOMLDecodeError as exc:
        errs.append(f"ci/nextest-legs.toml is not valid TOML ({exc})")
        return
    if not isinstance(lanes, dict) or not lanes:
        errs.append("ci/nextest-legs.toml: no [lane.<name>] table -- the leg check would be vacuous")
        return
    jobs = jobs_of(open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read())
    for lane, cfg in lanes.items():
        cfg = cfg if isinstance(cfg, dict) else {}
        job, selection, raw = cfg.get("job"), cfg.get("selection"), cfg.get("leg")
        legs = [leg.get("name") for leg in raw if isinstance(leg, dict)] if isinstance(raw, list) else []
        if not (isinstance(job, str) and isinstance(selection, str) and selection.strip()
                and legs and len(legs) == len(raw) and all(isinstance(n, str) for n in legs)):
            errs.append(f"ci/nextest-legs.toml: lane `{lane}` needs `job`, `selection` and named [[lane.{lane}.leg]] entries")
            continue
        block = jobs.get(job)
        if block is None:
            errs.append(f"ci.yml: job `{job}` (nextest lane `{lane}`) not found")
            continue
        # a commented-out matrix, selection or call must not satisfy the check
        code = "\n".join(line for line in block.split("\n") if not re.match(r"^\s*#", line))
        want = "leg: [" + ", ".join(legs) + "]"
        found = LEG_MATRIX.findall(code)
        if not re.search(r"^\s+matrix:\s*$", code, re.M) or len(found) != 1:
            errs.append(f"ci.yml: `{job}` has no single `matrix:` `{want}` line (nextest lane `{lane}`)")
        else:
            got = [x.strip().strip("'\"") for x in found[0].split(",") if x.strip()]
            if got != legs:
                errs.append(f"ci.yml: `{job}` matrix is `leg: [{', '.join(got)}]` but ci/nextest-legs.toml lane `{lane}` "
                            f"has `{want}` (same legs, same order)")
        if selection not in code:
            errs.append(f"ci.yml: `{job}` does not carry lane `{lane}`'s literal package selection `{selection}`")
        if not re.search(rf"nextest-legs\.py args {re.escape(lane)}(?![A-Za-z0-9_-])", code):
            errs.append(f"ci.yml: `{job}` does not call `nextest-legs.py args {lane}` (its legs would not get their targets from ci/nextest-legs.toml)")


def run(root, today):
    errs = []
    check_workflows(root, errs)
    check_quiet_grep(root, errs)
    check_code_jobs(root, errs)
    check_witness(root, errs)
    check_checkout_pins(root, errs)
    check_deny_review_by(root, today, errs)
    check_ci_code_recipe(root, errs)
    check_yaml_names(root, errs)
    check_dependabot_lockstep(root, errs)
    check_nextest_legs(root, errs)
    return errs


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--today", default=None)
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    a = ap.parse_args(argv)
    today = datetime.date.fromisoformat(a.today) if a.today else datetime.date.today()
    errs = run(os.path.abspath(a.root), today)
    for e in errs:
        print(f"SELFCHECK FAIL: {e}", file=sys.stderr)
    if errs:
        return 1
    print("ci-selfcheck: workflows, code-* filter, witness floors, checkout pins, deny review-by, ci-code recipe, yaml names, dependabot lockstep, nextest legs: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
