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

  9. release.yml: a job that holds a write grant or the OIDC identity runs no
     compiler and no package manager, sets none up and checks nothing out, and
     every checkout in the file drops its credential;
 10. release.yml restores no cache: no cache action, no caching setup step, and
     the pinned tmux is always rebuilt from its source. An Actions cache is
     written by ordinary CI jobs, and a release signs what it finds.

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
                 '"ci/test-floors.toml"', '"scripts/ci/witness.py"', '".config/nextest.toml"', '"scripts/ci/selfcheck.py"'):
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


RELEASE_WF = ".github/workflows/release.yml"

# What runs third-party code, or brings the tree it lives in: compilers, package
# managers, image builds, their setup actions, and a checkout (any script of the
# repository could call one of the others).
BUILD_TOOL = re.compile(
    r"(?<![\w.-])(?:cargo|rustc|npm|npx|pnpm|yarn|bun|bunx|make|pip3?|apt|apt-get|dnf)\s+[\w+-]"
    r"|\bdocker\s+(?:buildx|build|compose)\b"
    r"|\buses:\s*\S*(?:setup-rust|rust-toolchain|setup-bun|setup-node|install-action|build-push-action|actions/checkout)\b"
)
CACHE_STEP = re.compile(r"\buses:\s*\S*(?:actions/cache|rust-cache)\b|\brestore-keys:|\bcache-from\b|\btype=gha\b")


def uncommented(text):
    """`text` without comment lines and trailing ` # ...` comments."""
    return "\n".join(re.sub(r"\s#\s.*$", "", line) for line in text.split("\n") if not re.match(r"^\s*#", line))


def write_grants(block):
    """The write scopes in a job's `permissions:` (uncommented text)."""
    m = re.search(r"^    permissions:([^\n]*)\n((?:      [^\n]*\n)*)", block + "\n", re.M)
    if not m:
        return []
    scopes = m.group(1) + "\n" + m.group(2)
    return ["write-all"] if "write-all" in scopes else re.findall(r"([a-z-]+):\s*write\b", scopes)


def check_release(root, errs):
    text = uncommented(open(os.path.join(root, RELEASE_WF), encoding="utf-8").read())
    if not re.search(r"^permissions:\s*\{\}\s*$", text, re.M):
        errs.append(f"{RELEASE_WF}: workflow-level `permissions:` is not `{{}}` (every job would inherit the grant)")
    granted = 0
    for job, block in jobs_of(text).items():
        grants = write_grants(block)
        if not grants:
            continue
        granted += 1
        for line in block.split("\n"):
            if not re.match(r"^\s*(?:-\s+)?name:", line) and BUILD_TOOL.search(line):
                errs.append(f"{RELEASE_WF}: job `{job}` holds {', '.join(grants)} write and runs or fetches build code: {line.strip()[:90]}")
    if not granted:
        errs.append(f"{RELEASE_WF}: no job holds a write grant -- the check that such a job builds nothing would be vacuous")
    for step in re.split(r"(?m)^      - ", text)[1:]:
        m = re.search(r"\buses:\s*(\S+)", step)
        uses = m.group(1) if m else ""
        if CACHE_STEP.search(step):
            errs.append(f"{RELEASE_WF}: a step uses a cache (another CI job could have written it): {step.strip().splitlines()[0][:90]}")
        for action, setting in (
            ("actions/checkout@", "persist-credentials: false"),
            ("oven-sh/setup-bun@", "no-cache: true"),
            ("actions/setup-node@", "package-manager-cache: false"),
        ):
            if uses.startswith(action) and setting not in step:
                errs.append(f"{RELEASE_WF}: a {action[:-1]} step does not set `{setting}`")
        if re.search(r"(?m)^\s*(?:run:\s*)?(?:bash\s+)?scripts/ci/build-tmux\.sh\s*$", step) and 'KB_TMUX_REBUILD: "1"' not in step:
            errs.append(f'{RELEASE_WF}: build-tmux.sh runs without `KB_TMUX_REBUILD: "1"` (it would accept a binary it did not build)')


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
    check_release(root, errs)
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
    print("ci-selfcheck: workflows, code-* filter, witness floors, checkout pins, deny review-by, ci-code recipe, yaml names, dependabot lockstep, release grants and caches: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
