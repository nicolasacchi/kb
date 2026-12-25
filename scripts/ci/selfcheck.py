#!/usr/bin/env python3
"""`just ci-selfcheck`: compile-free assertions that the CI itself cannot pass
without running. Every check reads committed text; nothing builds.

  1. every workflow declares `defaults.run.shell: bash` (pipefail by default)
     and a workflow-level `permissions:`; every job in it declares its own
     `permissions:` block;
  2. no workflow `run:` line, composite action (.github/actions/**) or justfile line pipes into a quiet `grep -q`/`grep -qE` (SIGPIPE
     under pipefail makes "found" read as "not found");
  3. every job of ci.yml that decides on the kb-code path filter (CODE_JOBS)
     calls scripts/ci/code-changed.sh (and its --skip-message) and carries no
     inline copy of the filter; the two that only compile and test Rust
     (code-lint, code-test) call it with `--lane rust`, code-spa and
     build-fast (for code-e2e) bare;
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
     (a leg missing from the matrix is a set of tests nobody builds or runs);
     every leg a step of that job is keyed on (`matrix.leg == '<name>'`) is
     one of the lane's legs, and the job keeps its `cargo test --doc` step (a
     step keyed on a leg that no longer exists never runs, and the witness
     does not count doctests).
 10. the four Rust-only unfiltered lanes (NO_RUST_JOBS) each call
     scripts/ci/no-rust.sh and its --skip-message, and no other job of ci.yml
     does (ci-gate, which holds the lane's witness, prints the skip message
     only).
 11. scripts/ci/no-rust.sh's deny list is honest: every path under its
     allowed directories that a string literal of crates/**/*.rs reads, and
     every TS_RS_EXPORT_DIR of the justfile under them, is on it. Without
     this an include_str! of an SPA file would let a PR change that file
     while every Rust lane skips.
 12. the same for documentation: a file of the `[prose]` class of
     ci/impact.toml that a crate those lanes compile reads, or that a recipe
     or script their steps run names, is on no-rust.sh's RUST_READ_PROSE, and
     docs-only.sh's allowlist lies inside the class.
 13. the `shards:` matrix of every Playwright suite of scripts/ci/e2e-shards.py
     holds each of the script's 1..N once, the job cuts and runs its matrix
     entry's shards (scripts/ci/e2e-pair.py), and `ci-gate` demands N reports
     and their union, and fails a test that is flaky in two main runs in a row
     (check_e2e_shards).
 14. `ci-gate` reads a lane as skipped only on the exact output 'false': an
     empty one demands reports (check_gate_conditions).
 15. `just redeploy-code` passes KB_BUILD_VERSION and KB_BUILD_SHA to the cargo
     command that builds kb-code-server (check_redeploy_code_stamp).
 16. the jobs skipped at job level are exactly the ones `ci-gate` may accept
     as `skipped`, each on the build-fast output its own `if:` reads, and
     build-fast computes every such output (check_job_level_skips).
 17. the generated TypeScript types are regenerated and compared by one step
     that can fail its test job (check_generated_types).
 18. kb-core uses its `local-embedder` feature only in the files whose tests
     embedder-test runs (check_local_embedder).

 19. in every workflow that publishes something (a release, a package, an
     attestation; found by its grants, so a new workflow is held to it too), a
     job that holds a write grant or the OIDC identity runs no compiler and no
     package manager, sets none up and checks nothing out, and every checkout
     in the file drops its credential (check_publishing).
 20. none of those workflows restores a cache: no cache action, no caching setup
     step, and the pinned tmux is always rebuilt from its source. An Actions
     cache is written by ordinary CI jobs, and a release signs what it finds.
     They take Bun from scripts/ci/fetch-bun.sh, which compares a sha256.
 21. every `bun install` is `--frozen-lockfile`, and the lock file it needs is
     committed (check_bun_lock).
 22. no Dockerfile names a build frontend by a movable tag, and no workflow
     starts a BuildKit image by one (check_build_tools).
 23. the entries of the model digest table are complete and well formed
     (scripts/ci/model-digests.py).

SELFCHECK PENDING lines name downloads that have no committed sha256 yet, with
the command that shows the value. They are notices, not errors: until somebody
fills one in, nothing vouches for that download.

Usage: selfcheck.py [--today YYYY-MM-DD] [--root DIR]
"""
import argparse
import datetime
import glob
import importlib.util
import os
import re
import sys

try:
    import tomllib
except ModuleNotFoundError:
    sys.exit("selfcheck.py needs python >= 3.11")

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import impact  # noqa: E402  the [prose] class and the path scanner

# The jobs that take a verdict from scripts/ci/code-changed.sh. build-fast
# computes the one of code-e2e, which is skipped at job level from it.
CODE_JOBS = ["code-lint", "code-test", "code-spa", "build-fast"]
# Those that only compile and test Rust: `code-changed.sh --lane rust`.
RUST_CODE_JOBS = ["code-lint", "code-test"]
# The unfiltered lanes audited to read nothing under the SPA directories but
# no-rust.sh's deny list. build-fast is NOT one: the e2e lanes need its
# binaries on an SPA-only PR.
NO_RUST_JOBS = ["workspace-lint", "workspace-test", "embedder-lint", "embedder-test"]
# Holds the workspace nextest witness and reads the legs' verdict through
# `needs`; may print the skip message only.
NO_RUST_SKIP_ONLY = ["ci-gate"]
# Directories the daemons SERVE at run time, never read as source: both
# resolve the built bundle from `<cwd>/web/dist` / `<cwd>/web-code/dist`
# (their spa.rs), and their tests create those directories in a tempdir.
NO_RUST_RUNTIME_DIRS = ("web/dist", "web-code/dist")
# Crates none of NO_RUST_JOBS compiles (their `--exclude` list, and nothing
# they compile depends on these). What they read is code-changed.sh's to list.
NO_RUST_OTHER_CRATES = ("kb-code-server", "kb-code-cli", "kb-lip")
# Scripts the steps of NO_RUST_JOBS name that cannot be skipped past a document:
# the filters themselves, whose lists and self-tests spell the paths, and
# check-invariants.sh, a step no verdict gates (it prints a pointer to
# docs/invariant-test-map.md).
NO_RUST_UNGATED_SCRIPTS = ("scripts/ci/no-rust.sh", "scripts/ci/docs-only.sh", "scripts/ci/impact.py", "scripts/check-invariants.sh")


# Entries scripts/ci/code-changed.sh must keep (quoted, as the script spells
# them). free-disk.sh and install-protoc.sh are steps of the Rust code-* jobs
# (code-test is the only caller of `free-disk.sh --aggressive`); the two
# check-*.sh gates and their ratchet files are the first line of `just
# ci-code-spa`, which only the code-spa job runs.
CODE_FILTER_MUST = ('".github/workflows/ci.yml"', '"scripts/ci/code-changed.sh"', '"rust-toolchain.toml"', '"scripts/review-store/"',
                    '"ci/test-floors.toml"', '"scripts/ci/witness.py"', '".config/nextest.toml"', '"scripts/ci/selfcheck.py"',
                    '"ci/nextest-legs.toml"', '"scripts/ci/nextest-legs.py"', '"scripts/ci/no-rust.sh"',
                    '"ci/e2e-durations.json"', '"scripts/ci/e2e-shards.py"', '"scripts/ci/e2e-pair.py"',
                    '"scripts/ci/free-disk.sh"', '"scripts/ci/install-protoc.sh"',
                    '"scripts/check-ts-shadows.sh"', '"scripts/ci/ts-shadow-allowlist.txt"',
                    '"scripts/check-wire-ratchet.sh"', '"scripts/ci/wire-ratchet.toml"')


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


def code_of(block):
    """A job block without its comment lines, newline-terminated: a call that
    is only mentioned in a comment must not satisfy (or trip) a check."""
    return "\n".join(line for line in block.split("\n") if not re.match(r"^\s*#", line)) + "\n"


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
        code = code_of(block)
        bare = "scripts/ci/code-changed.sh\n" in code
        if j in RUST_CODE_JOBS:
            if "scripts/ci/code-changed.sh --lane rust\n" not in code:
                errs.append(f"ci.yml: `{j}` does not call scripts/ci/code-changed.sh --lane rust "
                            "(it only compiles and tests Rust; the bare filter also runs it on every SPA-only PR)")
            if bare:
                errs.append(f"ci.yml: `{j}` calls the bare scripts/ci/code-changed.sh; its verdict step must be the `--lane rust` one")
        else:
            if not bare:
                errs.append(f"ci.yml: `{j}` does not call scripts/ci/code-changed.sh")
            if "--lane rust" in code:
                errs.append(f"ci.yml: `{j}` uses `--lane rust`, which drops web/, web-code/ and ui/ -- the paths its node lane builds and tests")
        if "scripts/ci/code-changed.sh --skip-message" not in code:
            errs.append(f"ci.yml: `{j}` skip step does not use code-changed.sh --skip-message")
        if re.search(r"crates/kb-\(code-\(server", block):
            errs.append(f"ci.yml: `{j}` still carries an inline copy of the path filter")
    # The script's regex must still cover the files that define the code-*
    # lanes and the scripts their steps execute: a PR that breaks one of them
    # alone would otherwise skip every lane that could notice.
    script = open(os.path.join(root, "scripts/ci/code-changed.sh"), encoding="utf-8").read()
    for must in CODE_FILTER_MUST:
        if must not in script:
            errs.append(f"code-changed.sh no longer lists {must} (the code-* lanes are defined by it or execute it)")


def check_no_rust_jobs(root, errs):
    """Exactly NO_RUST_JOBS take their verdict from scripts/ci/no-rust.sh.

    The script's allowlist was audited against what THOSE jobs read. A job outside
    the list that adopts no-rust.sh skips on SPA-only PRs without anybody
    having checked what it reads there.
    """
    jobs = jobs_of(open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read())
    for j in NO_RUST_JOBS:
        block = jobs.get(j)
        if block is None:
            errs.append(f"ci.yml: job `{j}` not found")
            continue
        code = code_of(block)
        if "scripts/ci/no-rust.sh\n" not in code:
            errs.append(f"ci.yml: `{j}` does not call scripts/ci/no-rust.sh")
        if "scripts/ci/no-rust.sh --skip-message" not in code:
            errs.append(f"ci.yml: `{j}` skip step does not use no-rust.sh --skip-message")
    for j, block in jobs.items():
        if j in NO_RUST_JOBS:
            continue
        calls = re.findall(r"no-rust\.sh[^\n]*", code_of(block))
        if j in NO_RUST_SKIP_ONLY:
            calls = [c for c in calls if not c.startswith("no-rust.sh --skip-message")]
            if calls:
                errs.append(f"ci.yml: `{j}` may only print no-rust.sh --skip-message (it reads the legs' verdict), found `{calls[0][:60]}`")
        elif calls:
            errs.append(f"ci.yml: `{j}` calls scripts/ci/no-rust.sh, but only {', '.join(NO_RUST_JOBS)} "
                        "were audited to read nothing else under the SPA directories")


def bash_array(text, name):
    """The quoted entries of the bash array `name=( ... )` (one per line,
    comment lines skipped); None when the script has no such array."""
    m = re.search(rf"^{re.escape(name)}=\(\n(.*?)^\)", text, re.M | re.S)
    if m is None:
        return None
    out = []
    for line in m.group(1).split("\n"):
        q = re.match(r'\s*"([^"]*)"', line)
        if q:
            out.append(q.group(1))
    return out


# Comments, string literals (plain, raw, byte) and char literals of Rust
# source. Group 2 is a raw string's body, group 3 a plain one's. Char literals
# are matched only to be skipped: `'"'` must not open a string.
RUST_TOKEN = re.compile(r'''//[^\n]*|/\*.*?\*/|b?r(#*)"(.*?)"\1|b?"((?:[^"\\]|\\.)*)"|'(?:[^'\\\n]|\\[^\n']{0,9}.)\'''', re.S)
# A bare repo-relative literal is a read when it is handed straight to one of these.
PATH_CALL = re.compile(r"(?:\bjoin|\bPath::new|\bPathBuf::from|\bFile::open|\bread_to_string|\bread_dir|\bfs::read"
                       r"|\binclude_str!|\binclude_bytes!|\binclude!)\s*\(\s*&?\s*$")


def check_no_rust_reads(root, errs):
    """no-rust.sh's deny list must cover every SPA path the Rust lanes read.

    The lanes of NO_RUST_JOBS (and the `--lane rust` code-* jobs) skip when a
    PR only touches the script's PREFIXES, unless a changed path is on its
    deny list. A crate that reads a file there which the list omits would be
    compiled and tested against a file its lanes never saw change. A string
    literal of crates/**/*.rs counts as such a read when it names a path under
    one of the PREFIXES and either
      * reaches it by climbing (`"../../web/..."`, `"/../../web/..."`): the
        only way an include_str! or a CARGO_MANIFEST_DIR-relative read gets
        from a crate to the repository root, or
      * is a bare repo-relative path handed straight to a path or read call
        (`repo_root().join("web/src/x.ts")`).
    Other literals are data (fixture paths of the code-search and scope
    tests), not reads. NOT seen: a path assembled segment by segment, or a
    test that walks the whole tree -- push to main runs every lane, so those
    surface after the merge (no-rust.sh's header).
    """
    path = os.path.join(root, "scripts/ci/no-rust.sh")
    if not os.path.exists(path):
        errs.append("scripts/ci/no-rust.sh not found (ci.yml's Rust lanes take their verdict from it)")
        return
    script = open(path, encoding="utf-8").read()
    roots, deny_dirs, deny_files = (bash_array(script, n) for n in ("PREFIXES", "RUST_READ_PREFIXES", "RUST_READ_EXACT"))
    if not roots or deny_dirs is None or deny_files is None:
        errs.append("scripts/ci/no-rust.sh: cannot read its PREFIXES / RUST_READ_PREFIXES / RUST_READ_EXACT arrays -- the reader scan would be vacuous")
        return
    for p in roots + deny_dirs:
        if not p.endswith("/"):
            errs.append(f"scripts/ci/no-rust.sh: `{p}` is matched as a directory prefix and must end with `/`")
    for p in deny_files:
        if p.endswith("/"):
            errs.append(f"scripts/ci/no-rust.sh: RUST_READ_EXACT entry `{p}` is a directory; it belongs in RUST_READ_PREFIXES")
    for p in deny_dirs + deny_files:
        if not any(p.startswith(r) for r in roots):
            errs.append(f"scripts/ci/no-rust.sh: deny entry `{p}` is under none of PREFIXES, so it can never be what makes a lane run")
    # the same ERE `no-rust.sh --deny-regex` prints
    deny = re.compile("(?:" + "|".join([re.escape(p) for p in deny_dirs] + [re.escape(p) + "$" for p in deny_files] or ["(?!)"]) + ")")

    def covered(rel):
        return bool(deny.match(rel) or deny.match(rel + "/"))

    root_alt = "|".join(re.escape(r) for r in roots)
    literal = re.compile(rf"(?P<climb>/?(?:\.\.?/)*)(?P<path>(?:{root_alt}).*)", re.S)
    candidate = re.compile(rf'"/?(?:\.\.?/)*(?:{root_alt})')
    fix = ("add it to RUST_READ_PREFIXES / RUST_READ_EXACT in scripts/ci/no-rust.sh with its reader "
           f"(or, if the string is test data that is never opened, name a path outside {' '.join(roots)})")
    for src in sorted(glob.glob(os.path.join(root, "crates/**/*.rs"), recursive=True)):
        text = open(src, encoding="utf-8", errors="replace").read()
        if not candidate.search(text):
            continue
        for tok in RUST_TOKEN.finditer(text):
            body = tok.group(2) if tok.group(2) is not None else tok.group(3)
            m = literal.fullmatch(body) if body is not None else None
            if m is None:
                continue
            if ".." not in m.group("climb") and not PATH_CALL.search(text, max(0, tok.start() - 120), tok.start()):
                continue
            rel = m.group("path").rstrip("/")
            if any(rel == d or rel.startswith(d + "/") for d in NO_RUST_RUNTIME_DIRS) or covered(rel):
                continue
            line = text.count("\n", 0, tok.start()) + 1
            errs.append(f"{os.path.relpath(src, root)}:{line}: Rust reads `{rel}`, which no-rust.sh lets a PR change "
                        f"without running the Rust lanes: {fix}")
    justfile = os.path.join(root, "justfile")
    if os.path.exists(justfile):
        for i, line in enumerate(open(justfile, encoding="utf-8").read().split("\n"), 1):
            if re.match(r"^\s*#", line):
                continue
            for m in re.finditer(r"\bTS_RS_EXPORT_DIR=(\S+)", line):
                rel = re.sub(r"^\{\{\s*justfile_directory\(\)\s*\}\}/", "", m.group(1).strip("'\"")).removeprefix("./").rstrip("/")
                if any((rel + "/").startswith(r) for r in roots) and not deny.match(rel + "/"):
                    errs.append(f"justfile:{i}: TS_RS_EXPORT_DIR `{rel}` is regenerated from the Rust wire types and diffed by a "
                                "Rust test job, but is not in RUST_READ_PREFIXES of scripts/ci/no-rust.sh")


def recipe_texts(justfile, names):
    """{recipe: its header and body} for `names` and every recipe they depend on."""
    out, todo = {}, list(names)
    while todo:
        name = todo.pop()
        m = re.search(rf"^{re.escape(name)}(?:[ \t][^:\n]*)?:([^\n=][^\n]*)?\n((?:[ \t]+[^\n]*\n|\n)*)", justfile, re.M)
        if name in out or m is None:
            continue
        out[name] = m.group(0)
        todo += re.findall(r"[A-Za-z0-9_-]+", m.group(1) or "")
    return out


def check_no_rust_prose(root, errs):
    """no-rust.sh's RUST_READ_PROSE must cover every document its lanes read.

    Prose beside an SPA change does not run those lanes unless it is listed. A
    string of a crate they compile is a read when it is a whole path that names
    a prose file, or names one in a statement that includes, opens or joins a
    path; a directory with prose in it counts when the statement resolves it
    from the repository root (impact.prose_hits), because a walk starts there.
    A longer string that mentions a document (an advice text, an assertion
    message) is not a read. In the jobs' own steps, in the recipes they call
    and in the scripts either names, any mention counts. NOT seen: a walk of
    the whole repository, a path assembled at run time (no-rust.sh's header).
    """
    path = os.path.join(root, "scripts/ci/no-rust.sh")
    if not os.path.exists(path):
        return  # check_no_rust_reads reports it
    deny = bash_array(open(path, encoding="utf-8").read(), "RUST_READ_PROSE")
    if not deny:
        errs.append("scripts/ci/no-rust.sh: cannot read its RUST_READ_PROSE array -- the prose reader scan would be vacuous")
        return
    try:
        with open(os.path.join(root, impact.CONFIG), "rb") as fh:
            table = impact.table_of(tomllib.load(fh))
    except (FileNotFoundError, tomllib.TOMLDecodeError, impact.ConfigError) as exc:
        errs.append(f"{impact.CONFIG}: no usable [prose] class ({exc}) -- the prose reader scan would be vacuous")
        return
    for entry in deny:
        if not impact.names_prose(table, entry):
            errs.append(f"scripts/ci/no-rust.sh: RUST_READ_PROSE entry `{entry}` is no [prose] path of {impact.CONFIG}: any other path runs the lanes anyway")
        elif not os.path.exists(os.path.join(root, entry)):
            errs.append(f"scripts/ci/no-rust.sh: RUST_READ_PROSE entry `{entry}` does not exist (renamed or deleted?)")
    docs_only = os.path.join(root, "scripts/ci/docs-only.sh")
    if os.path.exists(docs_only):
        text = open(docs_only, encoding="utf-8").read()
        for entry in (bash_array(text, "PREFIXES") or []) + (bash_array(text, "EXACT") or []):
            if not table["prose_re"].match(entry):
                errs.append(f"{impact.CONFIG}: [prose].paths does not cover docs-only.sh's `{entry}`")

    prose = impact.prose_paths(table["prose"], impact.fs_children(root))
    tops = {p.split("/", 1)[0] for p in prose}
    mentions = re.compile("|".join(rf"\b{re.escape(t)}\b" for t in sorted(tops)) or r"(?!)")

    def exists(rel):
        return os.path.lexists(os.path.join(root, rel))

    def scan(name, text, label, is_read):
        if not mentions.search(text):
            return
        lines = text.split("\n")
        for number, rel, is_file in impact.prose_hits(name, lines, impact.file_paths(name, text, tops, [], exists), prose, exists):
            if any(impact.covers(entry, rel) for entry in deny) or not is_read(lines, number, rel, is_file):
                continue
            errs.append(f"{label}:{number}: a Rust lane reads `{rel}`, which no-rust.sh lets a PR change without running the Rust "
                        "lanes: add it to RUST_READ_PROSE in scripts/ci/no-rust.sh with its reader")

    def rust_read(lines, number, rel, is_file):
        if not is_file or re.search(rf'"/?(?:\.\.?/)*{re.escape(rel)}"', lines[number - 1]):
            return True
        return bool(impact.READ_CALL.search("\n".join(lines[impact.statement_start(lines, number) - 1:number])))

    for src in sorted(glob.glob(os.path.join(root, "crates/**/*.rs"), recursive=True)):
        rel = os.path.relpath(src, root).replace(os.sep, "/")
        if rel.split("/")[1] not in NO_RUST_OTHER_CRATES:
            scan(rel, open(src, encoding="utf-8", errors="replace").read(), rel, rust_read)

    # A shell name: `#` comments, and nothing to resolve a relative path from.
    texts = {}
    workflow, justfile = os.path.join(root, ".github/workflows/ci.yml"), os.path.join(root, "justfile")
    if os.path.exists(workflow):
        jobs = jobs_of(open(workflow, encoding="utf-8").read())
        texts.update({f"ci.yml job `{j}`": code_of(jobs[j]) for j in NO_RUST_JOBS if j in jobs})
    if os.path.exists(justfile):
        called = [r for t in texts.values() for r in re.findall(r"\bjust ([a-z][a-z0-9-]*)", t)]
        recipes = recipe_texts(open(justfile, encoding="utf-8").read(), called)
        texts.update({f"justfile recipe `{name}`": body for name, body in recipes.items()})
    scripts = {m for t in texts.values() for m in re.findall(r"\bscripts/[A-Za-z0-9_./-]+\.(?:sh|py)\b", code_of(t))}
    for label, text in sorted(texts.items()):
        scan("steps.sh", text, label, lambda *_: True)
    for script in sorted(scripts - set(NO_RUST_UNGATED_SCRIPTS)):
        if exists(script):
            scan(script, open(os.path.join(root, script), encoding="utf-8").read(), script, lambda *_: True)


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


def check_redeploy_code_stamp(root, errs):
    """kb-code-server reads its version stamp from the build environment, so a
    recipe that builds it without the two variables installs `0.0.0-dev`."""
    recipe = recipe_texts(open(os.path.join(root, "justfile"), encoding="utf-8").read(), ["redeploy-code"]).get("redeploy-code", "")
    builds = [line for line in recipe.splitlines() if re.search(r"^[^#]*\bcargo build\b.*-p kb-code-server\b", line)]
    if not builds:
        errs.append("justfile: `redeploy-code` has no `cargo build ... -p kb-code-server` line")
    for line in builds:
        for var in ("KB_BUILD_VERSION", "KB_BUILD_SHA"):
            if not re.search(rf"\b{var}=\S+.*\bcargo build\b", line):
                errs.append(f"justfile: `redeploy-code` builds kb-code-server without {var} (the daemon would report 0.0.0-dev)")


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


RELEASE_WF = "release.yml"

# A job with one of these grants can publish something.
PUBLISH_SCOPES = {"contents", "packages", "id-token", "attestations", "write-all"}
# They hold `contents: write` to commit regenerated files to a branch, and the
# tool that regenerates them (npm, cargo, a font subsetter) is their whole job.
# Any OTHER publishing grant in them is checked like everywhere else.
COMMITTING_WORKFLOWS = ("fonts-regen.yml", "lockfile-regen.yml")
# Its write job checks the repository out for scripts/ghcr-gc.sh, which calls
# the packages API and nothing else.
CHECKOUT_BESIDE_GRANT = ("ghcr-gc.yml",)

# What runs third-party code: compilers, package managers, image builds and
# their setup actions. `docker buildx imagetools` only talks to a registry.
BUILD_TOOL = re.compile(
    r"(?<![\w.-])(?:cargo|rustc|npm|npx|pnpm|yarn|bun|bunx|make|pip3?|apt|apt-get|dnf)\s+[\w+-]"
    r"|\bdocker\s+(?:buildx(?!\s+imagetools\b)|build|compose)\b"
    r"|\buses:\s*\S*(?:setup-rust|rust-toolchain|setup-bun|setup-node|setup-buildx-action|install-action|build-push-action)\b"
)
# Brings the tree the build tools live in: any script of it could call one.
CHECKOUT = re.compile(r"\buses:\s*actions/checkout\b")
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


def publish_grants(name, block):
    """The grants with which this job of workflow `name` can publish."""
    allowed = {"contents"} if name in COMMITTING_WORKFLOWS else set()
    return [g for g in write_grants(block) if g in PUBLISH_SCOPES - allowed]


def check_publishing(root, errs):
    """A job that can write does not build, and what is published comes from no
    cache. Held for every workflow in which some job can publish: an image that
    a deployment pulls is as good a target as a release."""
    release_grants = 0
    for path in sorted(glob.glob(os.path.join(root, ".github/workflows/*.yml"))):
        name = os.path.basename(path)
        text = uncommented(open(path, encoding="utf-8").read())
        granted = {job: (grants, block) for job, block in jobs_of(text).items() if (grants := publish_grants(name, block))}
        if name == RELEASE_WF:
            release_grants = len(granted)
        workflow_level = write_grants("    " + "\n    ".join(text.split("\njobs:", 1)[0].split("\n")))
        if not granted and not workflow_level:
            continue
        if not re.search(r"^permissions:\s*\{\}\s*$", text, re.M):
            errs.append(f"{name}: workflow-level `permissions:` is not `{{}}` (every job would inherit the grant)")
        for job, (grants, block) in granted.items():
            for line in block.split("\n"):
                if re.match(r"^\s*(?:-\s+)?name:", line):
                    continue
                if BUILD_TOOL.search(line) or (CHECKOUT.search(line) and name not in CHECKOUT_BESIDE_GRANT):
                    errs.append(f"{name}: job `{job}` holds {', '.join(grants)} write and runs or fetches build code: {line.strip()[:90]}")
        for step in re.split(r"(?m)^      - ", text)[1:]:
            m = re.search(r"\buses:\s*(\S+)", step)
            uses = m.group(1) if m else ""
            if CACHE_STEP.search(step):
                errs.append(f"{name}: a step uses a cache (another CI job could have written it): {step.strip().splitlines()[0][:90]}")
            if uses.startswith("actions/checkout@") and "persist-credentials: false" not in step and name not in CHECKOUT_BESIDE_GRANT:
                errs.append(f"{name}: an actions/checkout step does not set `persist-credentials: false`")
            if uses.startswith("actions/setup-node@") and "package-manager-cache: false" not in step:
                errs.append(f"{name}: an actions/setup-node step does not set `package-manager-cache: false`")
            if uses.startswith("oven-sh/setup-bun@") or re.search(r"\bfetch-bun\.sh\b.*--or-installed\b", step):
                errs.append(f"{name}: takes a Bun nobody compared with a sha256; run scripts/ci/fetch-bun.sh without an option")
            if re.search(r"(?m)^\s*(?:run:\s*)?(?:bash\s+)?scripts/ci/build-tmux\.sh\s*$", step) and 'KB_TMUX_REBUILD: "1"' not in step:
                errs.append(f'{name}: build-tmux.sh runs without `KB_TMUX_REBUILD: "1"` (it would accept a binary it did not build)')
    if not release_grants:
        errs.append(f"{RELEASE_WF}: no job holds a write grant -- the check that such a job builds nothing would be vacuous")


TAP_LOCK = "crates/kb-term/tap/bun.lock"
BUN_INSTALL = re.compile(r"(?<![\w.-])bun\s+(?:install|i|add)\b")


def check_bun_lock(root, errs):
    """An install without the lock resolves packages nobody reviewed, and what
    it resolves is compiled into kb-tap."""
    installs = 0
    for path in sorted(glob.glob(os.path.join(root, ".github/**/*.yml"), recursive=True)):
        for i, line in enumerate(uncommented_lines(path), 1):
            if re.match(r"^\s*(?:-\s+)?name:", line) or not BUN_INSTALL.search(line):
                continue
            installs += 1
            if "--frozen-lockfile" not in line:
                errs.append(f"{os.path.relpath(path, root)}:{i}: `bun install` without `--frozen-lockfile`: {line.strip()[:90]}")
    if installs and not os.path.exists(os.path.join(root, TAP_LOCK)):
        # Bun need not fail on a missing lock, so this does.
        errs.append(f"{TAP_LOCK} is not there: run `bun install --lockfile-only` in {os.path.dirname(TAP_LOCK)} "
                    "with the Bun version of its .bun-version, and commit the file")


def uncommented_lines(path):
    """The lines of a file, comment lines emptied, numbering kept."""
    return ["" if re.match(r"^\s*#", line) else line for line in open(path, encoding="utf-8").read().split("\n")]


def check_build_tools(root, errs):
    """A Dockerfile frontend and a BuildKit image execute the build, so a
    movable tag lets somebody else change what comes out."""
    for path in sorted(glob.glob(os.path.join(root, "Dockerfile*"))):
        m = re.search(r"^#\s*syntax\s*=\s*(\S+)", open(path, encoding="utf-8").read(), re.M)
        if m and not re.search(r"@sha256:[0-9a-f]{64}$", m.group(1)):
            errs.append(f"{os.path.basename(path)}: `# syntax={m.group(1)}` is a movable tag; drop the line (the frontend built into BuildKit is enough) or pin a digest")
    for path in sorted(glob.glob(os.path.join(root, ".github/workflows/*.yml"))):
        for step in re.split(r"(?m)^      - ", uncommented(open(path, encoding="utf-8").read()))[1:]:
            if re.search(r"\buses:\s*docker/setup-buildx-action@", step) and not re.search(r"\bimage=\S+@sha256:[0-9a-f]{64}\b", step):
                errs.append(f"{os.path.basename(path)}: setup-buildx-action starts a BuildKit image by a movable tag; use the runner's `docker build`, or pin `driver-opts: image=...@sha256:...`")


def check_model_digests(root, errs):
    errs += sibling("model-digests.py").table_problems(root)


def pending(root):
    """Downloads that have no committed sha256 yet. Notices, never errors."""
    out = []
    script = open(os.path.join(root, "scripts/ci/fetch-bun.sh"), encoding="utf-8").read()
    if re.search(r'^BUN_SHA256=""$', script, re.M):
        out.append("Bun has no committed sha256, so no release can start: `scripts/ci/fetch-bun.sh --check-pin` prints how to get it")
    dockerfile = open(os.path.join(root, "Dockerfile"), encoding="utf-8").read()
    baked = set(re.findall(r"\bkb model download (\S+)", dockerfile))
    for name in sibling("model-digests.py").missing(root):
        where = "is baked into the published image and " if name in baked else ""
        out.append(f"model {name} {where}has no committed sha256, kb loads it unverified: "
                   f"`python3 scripts/ci/model-digests.py print <models folder> {name} >> crates/kb-core/model-digests.toml`")
    if re.search(r'^ARG RUST_ANALYZER_SHA256=""$', open(os.path.join(root, "Dockerfile.rust"), encoding="utf-8").read(), re.M):
        out.append("rust-analyzer has no committed sha256, so Dockerfile.rust does not build: its header has the command")
    return out


LEG_MATRIX = re.compile(r"^\s+leg:\s*\[([^\]\n]*)\][ \t]*(?:#.*)?$", re.M)
# A leg name an expression compares `matrix.leg` with, either way round.
LEG_KEY = re.compile(r"\bmatrix\.leg\s*[!=]=\s*'([^'\n]*)'|'([^'\n]*)'\s*[!=]=\s*matrix\.leg\b")
# A `cargo test ... --doc` command; the step's `name:` line does not run it.
DOCTEST_LINE = re.compile(r"^(?!\s*(?:-\s+)?name:)[^\n]*\bcargo test\b[^\n]*\s--doc\b", re.M)


def check_nextest_legs(root, errs):
    """ci.yml's leg matrices must be the legs of ci/nextest-legs.toml.

    A nextest lane runs as one matrix job per leg: each leg asks
    scripts/ci/nextest-legs.py for its cargo target flags, and `ci-gate`'s
    witness demands one report per toml leg. A leg the toml defines and the
    matrix omits is a set of tests nobody builds; the witness would notice only after
    a full run. A selection that differs from the lane's would resolve other
    features (another cache family) and other packages than the legs were
    computed for. Some steps of a lane's job run in ONE leg only (the
    doctests, the route-table check, the cache writer): when the legs are
    renamed or merged in the toml and the matrix together, a step still keyed
    on the old name is skipped in every leg, and the witness stays green
    because none of those steps is in the junit it sums. So every leg name a
    `matrix.leg` comparison uses must be a leg of the lane, and the job must
    keep a `cargo test --doc` step. This is the cargo-free half;
    `nextest-legs.py check` adds the cargo-metadata half (every test target in
    exactly one leg) and calls this function for the workflow half, so the two
    cannot disagree.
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
        args_call = re.search(rf"nextest-legs\.py args {re.escape(lane)}(?![A-Za-z0-9_-])", code)
        if not args_call:
            errs.append(f"ci.yml: `{job}` does not call `nextest-legs.py args {lane}` (its legs would not get their targets from ci/nextest-legs.toml)")
        # `args` names the generated one-binary bundle only when the file is
        # there; without the `bundle` call in front of it every leg silently
        # goes back to linking one binary per test file.
        bundle = cfg.get("bundle")
        if isinstance(bundle, dict) and bundle.get("packages"):
            bundle_call = re.search(rf"nextest-legs\.py bundle {re.escape(lane)}(?![A-Za-z0-9_-])", code)
            if not bundle_call or (args_call and bundle_call.start() > args_call.start()):
                errs.append(f"ci.yml: `{job}` does not call `nextest-legs.py bundle {lane}` before `nextest-legs.py args {lane}` "
                            f"(lane `{lane}` declares a bundle in ci/nextest-legs.toml; its test files would each be linked as a binary of their own)")
        keyed = dict.fromkeys(a or b for a, b in LEG_KEY.findall(code))
        for name in keyed:
            if name not in legs:
                errs.append(f"ci.yml: `{job}` keys a step on `matrix.leg` `{name}`, which is not a leg of nextest lane `{lane}` "
                            f"(`{want}`): that step runs in no leg")
        if not DOCTEST_LINE.search(code):
            errs.append(f"ci.yml: `{job}` has no `cargo test --doc` step (nextest runs no doctests; nextest lane `{lane}` would lose them)")


# Lane of ci/test-floors.toml that `ci-gate` witnesses -> the output that says whether it ran.
GATE_LANES = {
    "nextest": "needs.workspace-test.outputs.run",
    "code-nextest": "needs.code-test.outputs.run",
    "e2e": "needs.build-fast.outputs.e2e",
    "code-e2e": "needs.build-fast.outputs.code_e2e",
}


def gate_steps(root):
    """[(text, `if:` expression)] of the steps of ci-gate, comments dropped."""
    gate = jobs_of(open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read()).get("ci-gate", "")
    steps = re.split(r"^(?=      - )", code_of(gate), flags=re.M)[1:]
    return [(s, m.group(1).strip() if (m := re.search(r"^(?:      - |        )if:(.*)$", s, re.M)) else "") for s in steps]


def runs_unless_false(output, extra=""):
    return "${{ !cancelled() && " + extra + output + " != 'false' }}"


def check_gate_conditions(root, errs):
    """An output that got lost must turn `ci-gate` red, not skip a verdict.

    A renamed step id or a dropped `outputs:` entry makes `needs.X.outputs.Y`
    empty while every job is green. `== 'true'` and `--only-if` read that as a
    skipped lane; `!= 'false'` demands the reports nobody handed over.
    """
    steps = gate_steps(root)
    for text, cond in steps:
        name = text.strip().split("\n", 1)[0]
        for output, op, value in re.findall(r"(needs\.[\w-]+\.outputs\.[\w-]+)\s*(==|!=)?\s*('[^']*')?", cond):
            if op not in ("==", "!=") or value != "'false'":
                errs.append(f"ci.yml: `ci-gate` step `{name}` must compare `{output}` with 'false' (an empty output would read as a skipped lane): {cond}")
        if "--only-if" in text:
            errs.append(f"ci.yml: `ci-gate` step `{name}` uses `--only-if`, which reads an empty output as a skipped lane; gate the step with `!= 'false'`")
    for lane, output in GATE_LANES.items():
        conds = [cond for text, cond in steps if re.search(rf"witness\.py \S+ \S+ --lane {lane}(?![\w-])", text)]
        if conds != [runs_unless_false(output)]:
            errs.append(f"ci.yml: `ci-gate` needs one witness step for lane `{lane}` with `if: {runs_unless_false(output)}`, found {conds}")


def sibling(name):
    """A script beside this one as a module; `import` cannot spell a `-`."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), name)
    spec = importlib.util.spec_from_file_location(name.removesuffix(".py").replace("-", "_"), path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# output of build-fast -> what its step of that id runs, and the output that step writes
LANE_VERDICTS = {
    "e2e": ("python3 scripts/ci/impact.py verdict e2e --output-key e2e", "e2e"),
    "term_e2e": ("python3 scripts/ci/impact.py verdict term-e2e --output-key term_e2e", "term_e2e"),
    "code_e2e": ("scripts/ci/code-changed.sh", "run"),
}


def check_job_level_skips(root, errs, skippable=None):
    """A job-level skip needs the job, build-fast and gate-results.py to agree.

    The job's `if:` reads an output of build-fast, build-fast computes that
    output, and `ci-gate` accepts the job's `skipped` on the same output
    (SKIPPABLE of gate-results.py, whose self-test holds the decision itself).
    A job with an `if:` the table lacks turns the gate red on every skip; an
    entry on another job's output accepts a skip nobody decided; an output
    nobody writes is empty for good.
    """
    skippable = sibling("gate-results.py").SKIPPABLE if skippable is None else skippable
    jobs = {name: code_of(block) for name, block in jobs_of(open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read()).items()}
    build = jobs.get("build-fast", "")
    build_steps = re.split(r"^(?=      - )", build, flags=re.M)[1:]
    results = [s for s, _ in gate_steps(root) if "        run: python3 scripts/ci/gate-results.py\n" in s]
    if (len(results) != 1 or "          RESULTS: ${{ toJSON(needs) }}\n" not in results[0] or "        if: ${{ always() }}\n" not in results[0]
            or "continue-on-error" in results[0]):
        errs.append("ci.yml: `ci-gate` needs one step `run: python3 scripts/ci/gate-results.py` with `if: ${{ always() }}`, "
                    "`RESULTS: ${{ toJSON(needs) }}` and no `continue-on-error` (nothing else reads the job results)")
    for job, code in jobs.items():
        if job != "ci-gate" and job not in skippable and re.search(r"^    if:", code, re.M):
            errs.append(f"ci.yml: `{job}` has a job-level `if:`, but SKIPPABLE of gate-results.py does not list it (every skip would fail the gate)")
    for job, output in skippable.items():
        code = jobs.get(job)
        if code is None:
            errs.append(f"gate-results.py: SKIPPABLE names `{job}`, which is not a job of ci.yml")
            continue
        want = f"needs.build-fast.outputs.{output} == 'true'"
        conds = re.findall(r"^    if:[ \t]*(.*)$", code, re.M)
        if conds != [want]:
            errs.append(f"ci.yml: `{job}` needs the job-level `if: {want}` (gate-results.py accepts its skip on that output), found {conds}")
        if not re.search(r"^    needs: \[build-fast\]$", code, re.M):
            errs.append(f"ci.yml: `{job}` reads an output of build-fast and needs `needs: [build-fast]`")
        command, key = LANE_VERDICTS[output]
        step = [s for s in build_steps if f"        id: {output}\n" in s]
        chain = (f"      {output}: ${{{{ steps.lanes.outputs.{output} }}}}\n", f'            echo "{output}=${output.upper()}"\n',
                 f"          {output.upper()}: ${{{{ steps.{output}.outputs.{key} }}}}\n")
        if len(step) != 1 or f"        run: {command}\n" not in step[0] or any(line not in build for line in chain):
            errs.append(f"ci.yml: the output `{output}` of `build-fast` must be, through its `lanes` step, the verdict of the step "
                        f"`id: {output}` that runs `{command}` (`{job}` is skipped on it)")


# job -> the recipe that regenerates its lane's TypeScript types
GENERATED_TYPES = {"workspace-test": "just types-check", "code-test": "just gen-ts-code-check"}


def check_generated_types(root, errs):
    """The generated types are a step of a test job, easy to lose with no job
    name to miss. `continue-on-error` would keep the job green."""
    jobs = {name: code_of(block) for name, block in jobs_of(open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read()).items()}
    for job, recipe in GENERATED_TYPES.items():
        steps = [s for s in re.split(r"^(?=      - )", jobs.get(job, ""), flags=re.M)[1:] if f"        run: {recipe}\n" in s]
        if len(steps) != 1 or "continue-on-error" in steps[0]:
            errs.append(f"ci.yml: `{job}` needs exactly one step `run: {recipe}`, without `continue-on-error` (nothing else compares the generated types)")


# The kb-core sources `local-embedder` changes. embedder-test runs the lib tests
# whose name contains `embed`; workspace-test runs all of them without the feature.
LOCAL_EMBEDDER_FILES = ("crates/kb-core/src/embed.rs",)


def check_local_embedder(root, errs):
    """A second file under the feature would be compiled by embedder-test and
    tested by no lane."""
    for path in sorted(glob.glob(os.path.join(root, "crates/kb-core/**/*.rs"), recursive=True)):
        rel = os.path.relpath(path, root)
        if rel not in LOCAL_EMBEDDER_FILES and re.search(r'feature\s*=\s*"local-embedder"', open(path, encoding="utf-8").read()):
            errs.append(f"{rel}: uses the feature `local-embedder`, but ci.yml's embedder-test runs only the lib tests named `embed*`; widen its filter, then list the file in LOCAL_EMBEDDER_FILES (scripts/ci/selfcheck.py)")


def shard_counts():
    """{suite: number of shards}; the suite's name is its lane in ci/test-floors.toml."""
    return {name: suite.shards for name, suite in sibling("e2e-shards.py").SUITES.items()}


# suite -> the ci.yml job that runs it
SHARD_JOBS = {"e2e": "e2e-shard", "code-e2e": "code-e2e"}


def check_e2e_shards(root, errs, counts=None):
    """A Playwright suite's matrix must hold the shards e2e-shards.py cuts.

    A shard missing from the matrix is a range of specs nobody runs. The
    witness would notice after the full run; this notices at once. A shard
    e2e-pair.py was not told to run, a `playwright test --shard` built from
    anything but the KB_E2E_SHARD it cut, or a gate without the `union` step
    could leave a gap the floor does not see. The flaky-twice check needs
    three steps that name one file: the merged report is uploaded, the next
    main run downloads it, and the witness reads it.
    """
    steps = gate_steps(root)
    jobs = {name: code_of(block) for name, block in jobs_of(open(os.path.join(root, ".github/workflows/ci.yml"), encoding="utf-8").read()).items()}
    gate = jobs.get("ci-gate", "")
    for suite, count in (counts or shard_counts()).items():
        job = SHARD_JOBS[suite]
        code = jobs.get(job)
        if code is None:
            errs.append(f"ci.yml: job `{job}` (Playwright suite `{suite}`) not found")
            continue
        found = re.findall(r'^        shards:[ \t]*\["([1-9+", ]*)"\][ \t]*(?:#.*)?$', code, re.M)
        held = sorted(re.split(r'\+|", *"', found[0])) if len(found) == 1 else []
        if not re.search(r"^      matrix:\s*$", code, re.M) or held != sorted(str(k) for k in range(1, count + 1)):
            errs.append(f"ci.yml: `{job}` needs one `matrix:` line `shards: [\"K+K\", ...]` that holds each of 1..{count} once "
                        f"(scripts/ci/e2e-shards.py cuts `{suite}` into {count}), found {found}")
        for command in ("cut", "run"):
            call = f'e2e-pair.py {command} {suite} --shards "${{{{ matrix.shards }}}}"'
            if call not in code:
                errs.append(f"ci.yml: `{job}` does not call `{call}`")
        shards = re.findall(r"--shard=(\S+)", code)
        if any(re.match(r'"?\$KB_E2E_SHARD\b', s) is None for s in shards):
            errs.append(f"ci.yml: every `--shard=` of `{job}` must be the KB_E2E_SHARD of a cut.env that `e2e-pair.py cut` wrote, found {shards}")
        if f"e2e-shards.py count {suite}" not in gate:
            errs.append(f"ci.yml: `ci-gate` does not call `e2e-shards.py count {suite}`")
        want_if = runs_unless_false(GATE_LANES[suite])
        conds = [cond for text, cond in steps if f"e2e-shards.py union {suite} " in text]
        if conds != [want_if]:
            errs.append(f"ci.yml: `ci-gate` needs one `e2e-shards.py union {suite}` step with `if: {want_if}`, found {conds}")
        want_if = runs_unless_false(GATE_LANES[suite], "github.event_name == 'push' && ")
        found = [(m.group(1), cond) for text, cond in steps if (m := re.search(rf'gh run download "\$id" -n witness-{suite} -D "([^"]+)"', text))]
        if [cond for _, cond in found] != [want_if]:
            errs.append(f"ci.yml: `ci-gate` needs one step that downloads the previous main report `witness-{suite}` with `if: {want_if}`, found {found}")
        else:
            prev = f'prev=(--prev "{found[0][0]}/pw-{suite}.json" --fail-repeat-flaky)'
            witness = next((text for text, _ in steps if re.search(rf"witness\.py \S+ \S+ --lane {suite} ", text)), "")
            if prev not in witness or not re.search(rf'--lane {suite} .*"\$\{{prev\[@\]\}}"', witness):
                errs.append(f"ci.yml: the `{suite}` witness of `ci-gate` does not pass `{prev}` on (a test flaky in two main runs in a row must fail)")
        if not re.search(rf'--merged-out "\S+/pw-{suite}\.json"', gate) or not re.search(rf"^          name: witness-{suite}$", gate, re.M):
            errs.append(f"ci.yml: `ci-gate` does not upload the merged `pw-{suite}.json` as `witness-{suite}` (the next main run's previous report)")
        if not re.search(rf"witness\.py playwright \S+ --lane {suite} --parts ", gate):
            errs.append(f"ci.yml: `ci-gate` does not witness `{suite}` over its shards (`--lane {suite} --parts`)")


# file -> (the profile it changes, the settings it may change, why no other)
CI_PROFILES = {
    "ci/dev-profile.toml": ("dev", {"opt-level", "debug"}, "assertions and overflow checks stay on"),
    "ci/fast-profile.toml": ("fast", {"opt-level", "codegen-units"}, "the binaries behave as shipped ones"),
}


def check_ci_profiles(root, errs):
    """Each file holds one table per workspace crate and only the settings its
    header argues for: a crate without a table silently compiles at the slow
    settings, and a `*` table rebuilds the cached dependencies."""
    crates = set()
    for manifest in glob.glob(os.path.join(root, "crates", "*", "Cargo.toml")):
        crates.add(tomllib.load(open(manifest, "rb"))["package"]["name"])
    for file, (profile, allowed, why) in CI_PROFILES.items():
        path = os.path.join(root, file)
        if not os.path.exists(path):
            continue
        doc = tomllib.load(open(path, "rb"))
        held = doc.get("profile", {}).get(profile, {})
        if set(doc) != {"profile"} or set(doc["profile"]) != {profile} or set(held) != {"package"}:
            errs.append(f"{file}: must hold only [profile.{profile}.package.<crate>] tables")
            continue
        tables = held["package"]
        for name in sorted(crates - set(tables)):
            errs.append(f"{file}: workspace crate `{name}` has no table")
        for name in sorted(set(tables) - crates):
            errs.append(f"{file}: `{name}` is not a workspace crate (a dependency or a pattern rebuilds the Actions cache)")
        for name, table in sorted(tables.items()):
            if not set(table) <= allowed:
                errs.append(f"{file}: `{name}` sets more than {' and '.join(sorted(allowed, reverse=True))} ({why})")


def run(root, today):
    errs = []
    check_workflows(root, errs)
    check_quiet_grep(root, errs)
    check_code_jobs(root, errs)
    check_no_rust_jobs(root, errs)
    check_no_rust_reads(root, errs)
    check_no_rust_prose(root, errs)
    check_witness(root, errs)
    check_checkout_pins(root, errs)
    check_deny_review_by(root, today, errs)
    check_ci_code_recipe(root, errs)
    check_redeploy_code_stamp(root, errs)
    check_yaml_names(root, errs)
    check_dependabot_lockstep(root, errs)
    check_publishing(root, errs)
    check_bun_lock(root, errs)
    check_build_tools(root, errs)
    check_model_digests(root, errs)
    check_nextest_legs(root, errs)
    check_e2e_shards(root, errs)
    check_gate_conditions(root, errs)
    check_job_level_skips(root, errs)
    check_generated_types(root, errs)
    check_local_embedder(root, errs)
    check_ci_profiles(root, errs)
    return errs


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--today", default=None)
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    a = ap.parse_args(argv)
    today = datetime.date.fromisoformat(a.today) if a.today else datetime.date.today()
    root = os.path.abspath(a.root)
    errs = run(root, today)
    for e in errs:
        print(f"SELFCHECK FAIL: {e}", file=sys.stderr)
    if errs:
        return 1
    notices = pending(root)
    for notice in notices:
        # On GitHub the line becomes an annotation of the run, so that it is
        # seen on a green one.
        print(f"::warning title=SELFCHECK PENDING::{notice}" if os.environ.get("GITHUB_ACTIONS") == "true" else f"SELFCHECK PENDING: {notice}")
    print("ci-selfcheck: workflows, code-* filter, no-rust verdict, reader and prose scans, witness floors, checkout pins, deny review-by, ci-code recipe, redeploy-code stamp, yaml names, dependabot lockstep, publishing grants and caches, bun lock, build tools, model digest table, nextest legs, Playwright shards, ci-gate conditions, job-level skips, generated types, local-embedder files, CI profiles: ok"
          + (f" ({len(notices)} downloads PENDING a sha256)" if notices else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
