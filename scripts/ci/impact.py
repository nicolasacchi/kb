#!/usr/bin/env python3
"""Module-scoped lanes: skip a lane of ci.yml when a pull request cannot reach it.

The runner pool saturates, so runner-minutes a pull request cannot influence
are queue time for every other job. A PR confined to one product module
(kb-code, kb-term, the kb-memory plugin, the embedder, ...) used to run the
whole root Playwright suite and more. This script answers, per lane, "can the
changed files reach this lane?" from one declarative table, ci/impact.toml
(its header explains the keys).

EXCLUSIONS, NOT NEEDS. The table records what a lane is UNAFFECTED by, never
what it needs. A new module, a new lane, a new directory or a path nobody
listed therefore runs: forgetting an entry costs runner time, never coverage.

The verdict of a lane is `false` (skip) ONLY when ALL of these hold:
  * the event is a pull_request (push to main and workflow_dispatch run
    everything: main is the reference, a dispatch is somebody asking for a
    full gate);
  * the base commit resolves and `git diff --name-only --no-renames BASE HEAD`
    is non-empty (`--no-renames`: with rename detection a file MOVED out of a
    consumed tree lists only its destination);
  * no changed path has a `[shared].names` basename, at any depth;
  * NO changed path matches the lane's `reads` (the files of those modules, and
    the prose, the lane does open: a prefix when the entry ends with `/`, else
    exact);
  * EVERY changed path is under a prefix of a module the lane lists in
    `unaffected_by`, or is prose (`[prose].paths`);
  * when a prose path outside those modules is among them, so is at least one
    path inside them that is not documentation, or EVERY changed path is on
    docs-only.sh's allowlist.
Anything else -- an unknown path, an empty list, an unresolvable base -- is
`true`.

PROSE IS NEUTRAL, NOT EVIDENCE. Most pull requests touch docs/*.md, a README
or CLAUDE.md next to their code; such a file does not keep a lane from being
skipped unless the lane reads it. It never causes a skip either, with one
exception: a pull request whose every path is on the allowlist of docs-only.sh
(files no job reads) skips every lane but one that lists such a file in
`reads`. That list exists once, in docs-only.sh, and `verdict` asks the script
for it (`docs-only.sh --regex`). Any other change made only of prose runs. The
other filters (docs-only.sh, no-rust.sh, code-changed.sh) keep their own
verdicts; where a job has one of them too, its effective verdict is that AND
this one.

WHAT MAKES A SKIP SOUND is the evidence behind each `unaffected_by` entry (a
comment in the toml), kept honest by `check`, which `just ci-selfcheck` runs:
  1. ownership: module prefixes are disjoint and exist, lanes name real
     modules, every `reads` entry exists and is prose or under a module its
     lane lists, every `[prose].paths` pattern matches something;
  2. crate graph: no workspace crate a lane's `packages` link (cargo metadata
     path dependencies; `link` says which edge kinds count) lives in a module
     the lane claims to be unaffected by, and the `src/` and the build script
     of every linked crate are under the lane's `roots`, so guard 3 sees what
     they include;
  3. reader scan: no file under a lane's `roots` names a prose file, or a path
     of such a module
     (repo-relative, embedded in a longer string, a `../` climb resolved from
     the file's directory or any directory above it, or quoted segments
     handed to a join call, also one per line) unless `reads` covers it or an
     `ignore` entry records why it is not a read. A directory that holds prose
     (`docs`, `plugins`) counts when the statement anchors it at the
     repository root (a climb, a `root` variable): it is what a walk starts
     from, and a walk reads whatever it can reach. The scan holds an entry to
     its `kind`: `cfg-test` (the line is inside a module-level `#[cfg(test)]`
     item, which no `cargo build` binary contains), `text` (a string nobody
     opens: in Rust the statement must not be an include or a path call) or
     `runtime` (opened only by the running program: allowed in a lane that
     prunes, never for an include macro or a build script);
  4. ci.yml asks for every lane's verdict, prunes every lane marked `prune`,
     and names no lane the toml lacks.
On top of that, the lanes that compile no Rust delete the trees and the prose
they claim not to read right after checkout, on EVERY run (`prune`): whatever such a lane
opens at RUN time -- a test, a script, a binary under test -- fails on the
pull request that starts reading a claimed tree, instead of surviving until a
skip hides it. Prune does NOT reach what is compiled INTO the binaries of e2e
and term-e2e: build-fast builds them on a full checkout. Their compile-time
inputs are held by guards 2 and 3 alone, which is why the linked crates'
sources are scan roots and why an ignored hit there has to prove its kind.

RESIDUAL RISK: a path assembled at run time or across statements, and a test
that walks a whole tree, are invisible to guard 3. `prune` catches them where
the read happens at run time in a lane that prunes. Nothing catches them on
the pull request in the Rust-compiling lanes (term-int, drift: cargo needs
every workspace member's manifest, so they cannot prune), nor a compile-time
read of build-fast's binaries that no literal names (a build script or macro
that computes its path): such a lane would skip past the change. Push to main
always runs everything, so that break surfaces on the merge commit -- the same
residue no-rust.sh documents.

Usage (stdout carries only the answer; the reason and problems go to stderr):
  impact.py verdict <lane> [--output-key KEY] [--names-file FILE]
        env EVENT_NAME, BASE_SHA, HEAD_SHA, IMPACT_NAMES. Appends
        `KEY=true|false` (default KEY `run`) to $GITHUB_OUTPUT, stdout when
        unset. --names-file: verdict from a newline-separated name list (the
        self-tests; ignores the event). On workflow_dispatch a non-empty
        IMPACT_NAMES (newline-separated paths, the `impact_names` input) is
        evaluated instead of answering `true`, so the skip wiring can be
        exercised before merge; a pull_request or a push ignores it. A name
        with whitespace or a comma in it exits 1: it is a list on one line.
        A verdict that cannot be computed (git error, bad toml, no usable
        docs-only allowlist) exits 1: an empty verdict would read as "skip" in
        every `if: ... == 'true'`.
  impact.py skip-message <lane>   one sentence naming the modules the lane is unaffected by
  impact.py prune <lane>          what the lane claims not to read, one repo-relative path
                                  per line: every prefix of its `unaffected_by` modules and
                                  every `[prose].paths` match, minus what `reads` names (for a `reads` entry inside a
                                  prefix, the siblings along the way instead of the prefix).
                                  Existing paths only; nothing without `prune = true`.
  impact.py lanes                 lane ids, one per line, toml order
  impact.py prose-regex           the ERE of `[prose].paths` (no-rust.sh matches with it)
  impact.py check [--skip-workflow]   guards 1-4; one line per violation, exit 1
                                  (--skip-workflow leaves guard 4 out: a tree whose
                                  ci.yml does not call this script yet)
  impact.py --self-test           the verdict, prune and guard logic against embedded tables,
                                  and the command line against a throwaway git repository
  --root DIR                      tree to read (default: the one holding this script)

Only `check` needs cargo (`cargo metadata --locked --no-deps`, which builds
nothing); `verdict` and --self-test need git and bash, no network.
Stdlib only (python >= 3.11 for tomllib).
"""
import argparse
import bisect
import copy
import fnmatch
import json
import os
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover
    sys.exit("impact.py needs python >= 3.11 (tomllib)")

CONFIG = "ci/impact.toml"
DOCS_ONLY = "scripts/ci/docs-only.sh"
WORKFLOW = ".github/workflows/ci.yml"
USAGE = ("usage: impact.py [--root DIR] (verdict <lane> [--output-key KEY] [--names-file FILE] | skip-message <lane> "
         "| prune <lane> | lanes | prose-regex | check [--skip-workflow] | --self-test)")
TOP_KEYS = {"module", "shared", "prose", "lane"}
LANE_KEYS = {"unaffected_by", "reads", "prune", "packages", "link", "roots", "ignore"}
IGNORE_KEYS = {"file", "path", "kind", "reason"}
# Why an ignored scan hit is not a read of what the lane builds or runs; the
# reader scan verifies each (ignore_refusal).
IGNORE_KINDS = ("cfg-test", "text", "runtime")
# Which cargo dependency kinds reach a lane's binaries. `normal`: the lane
# only runs binaries `cargo build` produced, which never contain a
# dev-dependency. `all`: the lane compiles test targets.
LINK_KINDS = {"normal": (None, "build"), "all": (None, "build", "dev")}
NAME = re.compile(r"[A-Za-z0-9_-]+")
SCAN_EXT = (".ts", ".tsx", ".mjs", ".cjs", ".js", ".sh", ".py", ".rs")
# Configuration that pulls other trees into a node lane: npm scripts, and the
# `include`/`paths`/`references` of a TypeScript project.
SCAN_NAMES = re.compile(r"package\.json|tsconfig(\.[A-Za-z0-9_-]+)?\.json")
# Never source: installed, built or VCS trees.
SCAN_SKIP_DIRS = {"node_modules", "target", "dist", ".git"}
# What `| xargs rm -rf --` passes through as one argument.
XARGS_SAFE = re.compile(r"[A-Za-z0-9._/@+,=:-]+")


class ConfigError(Exception):
    """ci/impact.toml has the wrong shape."""


class InputError(Exception):
    """The event handed over something no verdict can be computed from."""


def die(msg):
    print(f"impact: {msg}", file=sys.stderr)
    sys.exit(1)


# --- the table ---------------------------------------------------------------

def _strings(value, where):
    if not isinstance(value, list) or not all(isinstance(x, str) and x for x in value):
        raise ConfigError(f"{where} must be a list of non-empty strings")
    if len(set(value)) != len(value):
        raise ConfigError(f"{where} lists an entry twice")
    return list(value)


def _repo_path(path, where):
    """A path as git prints it: repo-relative, no `.`/`..`/empty segment."""
    if path.startswith("/") or any(seg in ("", ".", "..") for seg in path.removesuffix("/").split("/")):
        raise ConfigError(f"{where}: `{path}` is not a repo-relative path (no leading `/`, no `.`, `..` or empty segment)")
    return path


# A `[prose].paths` pattern. The set is one both an ERE and Python's `re` read
# the same way once `.` is escaped.
PROSE_PATTERN = re.compile(r"[A-Za-z0-9._-]+(?:/[A-Za-z0-9._*-]+)*/?")


def prose_ere(patterns):
    """The class as one anchored ERE: `*` matches inside one path segment, a
    pattern that ends with `/` is a prefix, any other one is the whole path."""
    return "^(" + "|".join(p.replace(".", "\\.").replace("*", "[^/]*") + ("" if p.endswith("/") else "$") for p in patterns) + ")"


def table_of(doc):
    """{modules: {name: [prefix]}, shared: {basename}, prose: [pattern],
    prose_re: compiled, lanes: {name: {...}}}.

    Shape only. An unknown key is an error rather than ignored: a misspelt
    `reads` would drop a reader and let the lane skip past it.
    """
    for key in sorted(set(doc) - TOP_KEYS):
        raise ConfigError(f"unknown top-level key `{key}`")
    raw = doc.get("module")
    if not isinstance(raw, dict) or not raw:
        raise ConfigError("no [module] table")
    modules = {}
    for name, prefixes in raw.items():
        if not NAME.fullmatch(name):
            raise ConfigError(f"module name {name!r} must match [A-Za-z0-9_-]+")
        modules[name] = _strings(prefixes, f"module `{name}`")
        if not modules[name]:
            raise ConfigError(f"module `{name}` has no prefix")
        for prefix in modules[name]:
            if not _repo_path(prefix, f"module `{name}`").endswith("/"):
                raise ConfigError(f"module `{name}`: `{prefix}` is matched as a directory prefix and must end with `/`")
    shared = doc.get("shared")
    if not isinstance(shared, dict) or set(shared) != {"names"}:
        raise ConfigError("[shared] must hold exactly `names` (without it every manifest could be skipped past)")
    names = _strings(shared["names"], "[shared].names")
    for name in names:
        if "/" in name:
            raise ConfigError(f"[shared].names: `{name}` is matched against the basename and must not contain `/`")
    prose = doc.get("prose")
    if not isinstance(prose, dict) or set(prose) != {"paths"}:
        raise ConfigError("[prose] must hold exactly `paths`")
    patterns = _strings(prose["paths"], "[prose].paths")
    if not patterns:
        raise ConfigError("[prose].paths is empty (its regex would match every path)")
    for pattern in patterns:
        if not PROSE_PATTERN.fullmatch(_repo_path(pattern, "[prose].paths")) or "**" in pattern:
            raise ConfigError(f"[prose].paths: `{pattern}` must be a repo-relative path whose first segment is literal "
                              "(`*` matches inside one later segment, `**` does not exist)")
    raw = doc.get("lane")
    if not isinstance(raw, dict) or not raw:
        raise ConfigError("no [lane.<name>] table")
    lanes = {}
    for lname, lane in raw.items():
        where = f"lane `{lname}`"
        # the id is a shell word of ci.yml and what guard 4 greps for
        if not NAME.fullmatch(lname):
            raise ConfigError(f"lane name {lname!r} must match [A-Za-z0-9_-]+")
        if not isinstance(lane, dict):
            raise ConfigError(f"{where} is not a table")
        for key in sorted(set(lane) - LANE_KEYS):
            raise ConfigError(f"{where}: unknown key `{key}`")
        if "unaffected_by" not in lane:
            raise ConfigError(f"{where}: no `unaffected_by` (an empty list is a lane that always runs)")
        norm = {key: _strings(lane.get(key, []), f"{where}: `{key}`") for key in ("unaffected_by", "reads", "packages", "roots")}
        for key in ("reads", "roots"):
            for path in norm[key]:
                _repo_path(path, f"{where}: `{key}`")
        norm["prune"] = lane.get("prune", False)
        if not isinstance(norm["prune"], bool):
            raise ConfigError(f"{where}: `prune` must be true or false")
        norm["link"] = lane.get("link")
        if norm["packages"] and norm["link"] not in LINK_KINDS:
            raise ConfigError(f"{where}: `packages` needs `link = \"normal\"` (the lane runs prebuilt binaries) "
                              "or `link = \"all\"` (it compiles test targets)")
        if not norm["packages"] and norm["link"] is not None:
            raise ConfigError(f"{where}: `link` without `packages`")
        ignores = lane.get("ignore", [])
        if not isinstance(ignores, list):
            raise ConfigError(f"{where}: `ignore` must be [[lane.{lname}.ignore]] tables")
        norm["ignore"] = []
        for i, entry in enumerate(ignores, 1):
            if (not isinstance(entry, dict) or set(entry) - IGNORE_KEYS or not {"file", "path", "kind"} <= set(entry)
                    or not all(isinstance(v, str) and v.strip() for v in entry.values())):
                raise ConfigError(f"{where}: ignore #{i} needs `file`, `path` and `kind` (and a `reason`), all non-empty strings")
            kind = entry["kind"]
            if kind not in IGNORE_KINDS:
                raise ConfigError(f"{where}: ignore #{i}: `kind` must be one of {', '.join(IGNORE_KINDS)}")
            if kind == "cfg-test":
                if not entry["file"].endswith(".rs"):
                    raise ConfigError(f"{where}: ignore #{i}: `kind = \"cfg-test\"` is for Rust sources, not `{entry['file']}`")
            elif "reason" not in entry:
                raise ConfigError(f"{where}: ignore #{i}: `kind = \"{kind}\"` needs a `reason` (nothing else says why it is not a read)")
            if kind == "runtime" and (not norm["prune"] or entry["file"].rsplit("/", 1)[-1] == "build.rs"):
                raise ConfigError(f"{where}: ignore #{i}: `kind = \"runtime\"` needs `prune = true` on the lane (the prune step is "
                                  "what keeps a run-time read from succeeding) and cannot cover a build script, which runs at compile time")
            _repo_path(entry["file"], f"{where}: ignore #{i} `file`")
            norm["ignore"].append(dict(entry))
        lanes[lname] = norm
    return {"modules": modules, "shared": frozenset(names), "prose": patterns, "prose_re": re.compile(prose_ere(patterns)), "lanes": lanes}


def covers(entry, path):
    """A `reads`/`ignore` entry matches: as a prefix when it ends with `/`, else exactly."""
    return (path + "/").startswith(entry) if entry.endswith("/") else path == entry


def names_prose(table, entry):
    """A `reads` entry can hit prose: it is a prose path, or a directory with
    prose below it (`plugins/` above `plugins/*/README.md`)."""
    return bool(table["prose_re"].match(entry)) or (entry.endswith("/") and any(p.startswith(entry) for p in table["prose"]))


def lane_prefixes(table, lane):
    """[(prefix, module)] of the modules a lane lists that exist."""
    return [(p, m) for m in lane["unaffected_by"] for p in table["modules"].get(m, ())]


def ownership_problems(table):
    """Guard 1, the half that needs no filesystem.

    These are what the verdict's arithmetic rests on, so every command
    refuses a table that has one: with overlapping prefixes a path under
    `crates/x/` would count as "in a listed module" for a lane that lists only
    the outer one.
    """
    out = []
    owned = [(p, m) for m, prefixes in table["modules"].items() for p in prefixes]
    for i, (a, ma) in enumerate(owned):
        for b, mb in owned[i + 1:]:
            if a.startswith(b) or b.startswith(a):
                out.append(f"module prefixes `{a}` ({ma}) and `{b}` ({mb}) overlap: a path would belong to two modules")
    for lname, lane in table["lanes"].items():
        for mod in lane["unaffected_by"]:
            if mod not in table["modules"]:
                out.append(f"lane `{lname}`: `unaffected_by` names `{mod}`, which is not a module")
        claimed = lane_prefixes(table, lane)
        for entry in lane["reads"]:
            if not any(entry.startswith(p) for p, _ in claimed) and not names_prose(table, entry):
                out.append(f"lane `{lname}`: `reads` entry `{entry}` is under no module the lane lists in `unaffected_by` "
                           "and is no [prose] path (it can never be what makes the lane run)")
        for entry in lane["roots"]:
            for p, mod in claimed:
                if entry.startswith(p) or p.startswith(entry):
                    out.append(f"lane `{lname}`: root `{entry}` and module `{mod}` (`{p}`) overlap: "
                               "the lane cannot run a tree it claims to be unaffected by")
    return out


def load_table(root):
    path = os.path.join(root, CONFIG)
    try:
        with open(path, "rb") as fh:
            table = table_of(tomllib.load(fh))
    except FileNotFoundError:
        die(f"{CONFIG} not found under {root}")
    except tomllib.TOMLDecodeError as exc:
        die(f"{CONFIG} is not valid TOML ({exc})")
    except ConfigError as exc:
        die(f"{CONFIG}: {exc}")
    if report([f"{CONFIG}: {p}" for p in ownership_problems(table)]):
        sys.exit(1)
    return table


def pick_lane(table, lname):
    if lname not in table["lanes"]:
        die(f"no lane `{lname}` in {CONFIG} (lanes: {', '.join(table['lanes'])})")
    return table["lanes"][lname]


def report(problems):
    for p in problems:
        print(f"impact: {p}", file=sys.stderr)
    return 1 if problems else 0


# --- verdict -----------------------------------------------------------------

def docs_only_re(root):
    """docs-only.sh's allowlist, compiled, from the script itself.

    Asked for on every verdict, not only for a change made of prose: a list
    that broke must fail the pull request that broke it.
    """
    try:
        res = subprocess.run(["bash", os.path.join(root, DOCS_ONLY), "--regex"], capture_output=True, text=True)
    except FileNotFoundError:
        die(f"bash not found: the verdict needs the allowlist of {DOCS_ONLY}")
    if res.returncode != 0:
        die(f"`{DOCS_ONLY} --regex` failed ({res.returncode}): {res.stderr.strip()[-500:]}")
    ere = res.stdout.strip()
    try:
        allowed = re.compile(ere) if re.fullmatch(r"\^\(.+\)", ere) else None
    except re.error:
        allowed = None
    # an empty alternative matches every path, so it also matches the empty one
    if allowed is None or allowed.match(""):
        die(f"unusable `{DOCS_ONLY} --regex`: {ere!r}")
    return allowed


def lane_runs(table, lname, paths, docs_only):
    """(run, why) for a changed-path list. False only on the rules of the
    header. `docs_only` is the compiled allowlist of docs-only.sh."""
    lane = table["lanes"][lname]
    if not paths:
        return True, "the change list is empty"
    claimed = lane_prefixes(table, lane)
    allowed = tuple(p for p, _ in claimed)
    read_dirs = tuple(r for r in lane["reads"] if r.endswith("/"))
    read_files = frozenset(lane["reads"]) - set(read_dirs)
    shared = table["shared"]
    neutral, code = 0, False
    for path in paths:
        if path.rsplit("/", 1)[-1] in shared:
            return True, f"`{path}` is a shared file name (any manifest or build script can reach any lane)"
        if path in read_files or path.startswith(read_dirs):
            return True, f"`{path}` is a file the lane reads"
        prose = bool(table["prose_re"].match(path))
        if not path.startswith(allowed):
            if prose:
                neutral += 1
                continue
            owner = next((m for m, prefixes in table["modules"].items() if path.startswith(tuple(prefixes))), None)
            if owner is None:
                return True, f"`{path}` belongs to no module"
            return True, f"`{path}` is in module `{owner}`, which the lane does not list in `unaffected_by`"
        # documentation inside a module is no reason to skip past prose outside it
        code = code or not (prose or path.endswith(".md"))
    if neutral and not code:
        # a lane without modules is one that always runs
        if claimed and all(docs_only.match(path) for path in paths):
            return False, f"every changed path is on the allowlist of {DOCS_ONLY}, and none is a file the lane reads"
        return True, f"only documentation changed, and not all of it is on the allowlist of {DOCS_ONLY}"
    mods = sorted({m for p, m in claimed if any(path.startswith(p) for path in paths)})
    also = f", {neutral} are prose the lane does not read" if neutral else ""
    return False, f"{len(paths) - neutral} of {len(paths)} changed path(s) are in {', '.join(mods)}, which cannot reach the lane{also}"


def name_lines(text):
    """The paths of a newline-separated list (a dispatch input may carry CRLF)."""
    return [line.strip() for line in text.split("\n") if line.strip()]


def injected_names(text):
    """IMPACT_NAMES as paths. A hand-typed list on ONE line would be read as a
    single unknown path and answer `true` for every lane, which looks like a
    working test of the wiring; refuse it instead."""
    names = name_lines(text)
    for name in names:
        if re.search(r"[\s,]", name):
            raise InputError(f"IMPACT_NAMES: `{name}` contains whitespace or a comma -- one path per line")
    return names


def decide(table, lname, env, diff, docs_only):
    """(run, why) for an event. `diff(base, head)` returns the changed paths,
    or None when the base cannot be resolved."""
    event = env.get("EVENT_NAME", "")
    injected = env.get("IMPACT_NAMES", "")
    if event == "workflow_dispatch" and injected.strip():
        run, why = lane_runs(table, lname, injected_names(injected), docs_only)
        return run, f"IMPACT_NAMES: {why}"
    if event != "pull_request":
        return True, f"event `{event or 'unset'}` runs every lane"
    paths = diff(env.get("BASE_SHA", ""), env.get("HEAD_SHA", "") or "HEAD")
    if paths is None:
        return True, "the base commit cannot be resolved"
    return lane_runs(table, lname, paths, docs_only)


def git_changed(root, base, head):
    """Changed paths BASE..HEAD exactly as git stores them (-z: no quoting),
    or None when BASE is not a commit of this clone."""
    if not base:
        return None
    try:
        probe = subprocess.run(["git", "cat-file", "-e", base + "^{commit}"], cwd=root, capture_output=True)
        if probe.returncode != 0:
            return None
        res = subprocess.run(["git", "diff", "--name-only", "--no-renames", "-z", base, head, "--"], cwd=root, capture_output=True)
    except FileNotFoundError:
        die("git not found: the verdict needs the diff")
    if res.returncode != 0:
        die(f"`git diff --name-only --no-renames {base} {head}` failed ({res.returncode}): "
            f"{res.stderr.decode('utf-8', 'replace').strip()[-500:]}")
    return [os.fsdecode(p) for p in res.stdout.split(b"\0") if p]


def cmd_verdict(root, lname, key, names_file):
    table = load_table(root)
    pick_lane(table, lname)
    if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_-]*", key):
        die(f"--output-key {key!r} is not a step-output name")
    docs_only = docs_only_re(root)
    if names_file is not None:
        try:
            with open(names_file, encoding="utf-8", errors="surrogateescape") as fh:
                paths = name_lines(fh.read())
        except OSError as exc:
            die(f"--names-file: {exc}")
        run, why = lane_runs(table, lname, paths, docs_only)
    else:
        try:
            run, why = decide(table, lname, os.environ, lambda base, head: git_changed(root, base, head), docs_only)
        except InputError as exc:
            die(str(exc))
    line = f"{key}={'true' if run else 'false'}"
    print(f"impact: lane `{lname}`: {line}: {why}", file=sys.stderr)
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a", encoding="utf-8") as fh:
            fh.write(line + "\n")
    else:
        print(line)
    return 0


def skip_message(table, lname):
    lane = table["lanes"][lname]
    mods = "; ".join(f"{m}: {' '.join(table['modules'][m])}" for m in lane["unaffected_by"])
    reads = f", and none is a file it reads ({', '.join(lane['reads'])})" if lane["reads"] else ""
    return (f"Skipped: no changed path can reach the `{lname}` lane -- every one is in a module {CONFIG} records it as "
            f"unaffected by ({mods}), or documentation beside such a change ([prose] there), or they all are on the "
            f"documentation allowlist of {DOCS_ONLY}{reads}.")


# --- prune -------------------------------------------------------------------

def prose_paths(patterns, children):
    """The existing files and directories (no trailing `/`) `patterns` match,
    sorted. `children` as for prune_list, with `""` for the repository root."""
    out = set()
    for pattern in patterns:
        segs = pattern.removesuffix("/").split("/")
        found = [""]
        for i, seg in enumerate(segs):
            want_dir = i < len(segs) - 1 or pattern.endswith("/")
            found = [f"{base}/{name}".lstrip("/") for base in found for name, is_dir in children(base) or ()
                     if is_dir == want_dir and _seg_match(seg, name)]
        out.update(found)
    return sorted(out)


def prune_list(table, lname, children):
    """What `prune` prints. `children(dir)` is [(name, is_dir)] sorted, or
    None when `dir` is not a directory."""
    lane = table["lanes"][lname]
    if not lane["prune"]:
        return []
    out = []

    def walk(directory, kept):
        for name, is_dir in children(directory):
            child = f"{directory}/{name}"
            if child in kept or child + "/" in kept:
                continue  # the read itself
            if any(r.startswith(child + "/") for r in kept):
                # on the way to a read: keep the directory, drop its other entries
                if is_dir:
                    walk(child, kept)
                continue
            out.append(child)

    for prefix, _ in lane_prefixes(table, lane):
        top = prefix.removesuffix("/")
        if children(top) is None or any(covers(r, top) for r in lane["reads"]):
            continue
        kept = [r for r in lane["reads"] if r.startswith(prefix)]
        if not kept:
            out.append(top)
        else:
            walk(top, kept)
    printed = tuple(p + "/" for p in out)
    for path in prose_paths(table["prose"], children):
        if (path + "/").startswith(printed) or any(covers(r, path) for r in lane["reads"]):
            continue
        kept = [r for r in lane["reads"] if r.startswith(path + "/")]
        if kept:
            walk(path, kept)
        else:
            out.append(path)
    return out


def fs_children(root):
    def children(directory):
        full = os.path.join(root, directory)
        if os.path.islink(full) or not os.path.isdir(full):
            return None
        with os.scandir(full) as it:
            return sorted((e.name, e.is_dir(follow_symlinks=False)) for e in it)
    return children


def cmd_prune(root, lname):
    table = load_table(root)
    pick_lane(table, lname)
    paths = prune_list(table, lname, fs_children(root))
    for path in paths:
        # the caller pipes this into `xargs rm -rf --`, which splits on blanks
        # and quotes: a name it would cut in two must not turn into two others
        if not XARGS_SAFE.fullmatch(path):
            die(f"prune {lname}: `{path}` has a character xargs would split or unquote; refusing to print any path")
    if paths:
        print("\n".join(paths))
    return 0


# --- guard 1 (filesystem half) -------------------------------------------------

def existence_problems(table, root):
    out = []

    def need(path, what):
        full = os.path.join(root, path)
        ok = os.path.isdir(full) if path.endswith("/") else os.path.isfile(full)
        if not ok:
            out.append(f"{what} `{path}` does not exist as a {'directory' if path.endswith('/') else 'file'} (renamed or deleted?)")

    for mod, prefixes in table["modules"].items():
        for prefix in prefixes:
            need(prefix, f"module `{mod}`: prefix")
    for pattern in table["prose"]:
        if not prose_paths([pattern], fs_children(root)):
            out.append(f"[prose].paths: `{pattern}` matches nothing (renamed or deleted?)")
    for lname, lane in table["lanes"].items():
        for key in ("reads", "roots"):
            for path in lane[key]:
                need(path, f"lane `{lname}`: `{key}` entry")
        for entry in lane["ignore"]:
            need(entry["file"], f"lane `{lname}`: ignore file")
    return out


# --- guard 2: crate graph ------------------------------------------------------

def cargo_packages(root):
    # rustup installs into ~/.cargo/bin, which non-login shells often lack on PATH
    cargo = os.environ.get("CARGO") or shutil.which("cargo") or os.path.expanduser("~/.cargo/bin/cargo")
    cmd = [cargo, "metadata", "--locked", "--no-deps", "--format-version", "1"]
    try:
        res = subprocess.run(cmd, cwd=root, capture_output=True, text=True)
    except FileNotFoundError:
        die("cargo not found (`check` reads the crate graph; every other command works without it)")
    if res.returncode != 0:
        die(f"`{' '.join(cmd)}` failed ({res.returncode}):\n{res.stderr[-2000:]}")
    return json.loads(res.stdout)["packages"]


def workspace_crates(packages, root):
    """{name: (repo-relative dir with a trailing `/`, [(dependency name, kind)],
    repo-relative build script or None)}, path dependencies on other workspace
    members only."""
    by_dir = {os.path.dirname(p["manifest_path"]): p["name"] for p in packages}
    root = os.path.realpath(root)  # cargo prints resolved paths

    def rel(path):
        return os.path.relpath(path, root).replace(os.sep, "/")

    out = {}
    for pkg in packages:
        deps = [(by_dir[d["path"]], d.get("kind")) for d in pkg["dependencies"] if d.get("path") in by_dir]
        build = next((rel(t["src_path"]) for t in pkg.get("targets", ()) if "custom-build" in t["kind"]), None)
        out[pkg["name"]] = (rel(os.path.dirname(pkg["manifest_path"])) + "/", deps, build)
    return out


def linked_crates(crates, start, kinds):
    """{crate: chain} of every workspace crate reachable from `start` over
    dependency edges of `kinds`. Dev edges are followed at every depth although
    cargo only builds the dev-dependencies of the selected packages: the wider
    closure can only make a claim fail, never pass."""
    chains = {name: name for name in start}
    todo = list(start)
    while todo:
        name = todo.pop()
        for dep, kind in crates[name][1]:
            if kind in kinds and dep not in chains:
                chains[dep] = f"{chains[name]} -> {dep}" + (f" ({kind})" if kind else "")
                todo.append(dep)
    return chains


def graph_problems(table, crates):
    out = []
    for lname, lane in table["lanes"].items():
        if not lane["packages"]:
            continue
        unknown = [p for p in lane["packages"] if p not in crates]
        for name in unknown:
            out.append(f"lane `{lname}`: `packages` names `{name}`, which is not a workspace member")
        if unknown:
            continue
        for name, chain in sorted(linked_crates(crates, lane["packages"], LINK_KINDS[lane["link"]]).items()):
            home = crates[name][0]
            for prefix, mod in lane_prefixes(table, lane):
                if home.startswith(prefix) or prefix.startswith(home):
                    out.append(f"lane `{lname}` claims to be unaffected by module `{mod}`, but it links `{name}` ({home}): {chain}")
            # the build script runs at compile time and can include or emit anything
            for source in (home + "src/", crates[name][2]):
                if source and not any(covers(r, source) for r in lane["roots"]):
                    out.append(f"lane `{lname}` links `{name}` ({chain}) but `{source}` is under none of its `roots`: "
                               "the reader scan would not see what that crate includes")
    return out


# --- guard 3: reader scan --------------------------------------------------------

# A run of path characters with at least one `/`. `$`, quotes, `:`, `#`, `?`
# and braces end it, so `"$ROOT/plugins/x"`, `path:crates/x:12` and
# `${base}/crates/x?line=1` all yield the path inside.
PATH_TOKEN = re.compile(r"[A-Za-z0-9_.@+*-]*(?:/[A-Za-z0-9_.@+*-]*)+")
_SEGMENT = r"""["'`]/?[A-Za-z0-9_.@+*-]+(?:/[A-Za-z0-9_.@+*-]+)*/?["'`]"""
SEGMENT = re.compile(_SEGMENT)


def _segment_run(head, sep):
    """(run, head): quoted segments with `sep` between them, and what comes
    right before a run that is the argument of a join."""
    return (re.compile(rf"{_SEGMENT}(?P<more>(?:\s*(?:{sep})\s*{_SEGMENT})+)?"), re.compile(rf"(?:{head})\s*\Z"))


# A path handed over segment by segment: `resolve(root, "crates", "kb-term")`,
# `.join("..").join("kb-term")`. Matched over the whole file, not per line:
# rustfmt puts one `.join(...)` on each line. A run that is the argument of a
# join needs no further sign of being a path, and there one name is a path too.
SEGMENT_RUN = _segment_run(r"\.(?:join|push)\(", r",|\)\s*\.(?:join|push)\(")
# pathlib: `ROOT / "tests" / "e2e"`, `.joinpath("a", "b")`. Not `.join(`: in
# Python that is str.join.
SEGMENT_RUN_PY = _segment_run(r"\.joinpath\(|(?<=[\w)\]])\s*/", r",|/|\)\s*\.joinpath\(|\)\s*/")
# Other runs are joined only in a statement that hands them to a path call:
# without it every list of words (`["spa", "web"]`) is a path.
PATH_CALL = re.compile(r"\b(?:join|resolve|push|Path|PathBuf|dirname)\b")
# A single name is a path when it is joined to the repository root
# (`repo_root().join("web")`, `ROOT / "web"`). Joined to anything else it is
# a file name: `dir.join("kb-embedder")` looks for a binary, not for the crate.
ROOT_RECEIVER = re.compile(r"[A-Za-z_]*root[A-Za-z_]*(?:\(\))?\s*\Z", re.I)
JOINS_ONE_NAME = (".rs", ".py")
STRING = re.compile(r'"(?:[^"\\]|\\.)*"')
# `$ROOT`, `${ROOT}`: a variable is not a path segment (`"$HERE/.."` names nothing).
SHELL_VAR = re.compile(r"\$\{?[A-Za-z_][A-Za-z0-9_]*\}?")
HASH_COMMENT = re.compile(r"\s*#")
# `// ...`, `/* ...`, and the ` * ...` / ` */` lines of a block comment; a
# Rust `*slot = ...` is code.
SLASH_COMMENT = re.compile(r"\s*(?://|/\*|\*(?:\s|/|$))")


def _normal(segments):
    """The path of `segments` with `.` and `..` resolved; None when it climbs
    above its start or names nothing."""
    out = []
    for seg in segments:
        if seg in ("", "."):
            continue
        if seg == "..":
            if not out:
                return None
            out.pop()
        else:
            out.append(seg)
    return "/".join(out) or None


def statement_start(lines, number, limit=60):
    """The (1-based) line the statement around line `number` starts on: the
    one after the nearest line ending in `;`, `{` or `}` -- or, when the line
    is not inside an open call, after the nearest line ending in `,` (the
    previous match arm or argument is another expression)."""
    first = number
    while first > 1 and number - first < limit and not lines[first - 2].rstrip().endswith((";", "{", "}")):
        first -= 1
    depth = 0
    for i in range(first, number):
        code = STRING.sub('""', lines[i - 1]).rstrip()
        depth += len(re.findall(r"[(\[]", code)) - len(re.findall(r"[)\]]", code))
        if depth <= 0 and code.endswith(","):
            first, depth = i + 1, 0
    return first


def named_paths(token, file, homes, exists):
    """{path: spelled} -- every repo-relative path a path token found in `file`
    can denote:
      * the token from each of its segment boundaries: a repo-relative path,
        also inside a URL or behind `$ROOT/` (`spelled`: the token itself
        says where the path starts);
      * the token resolved against the file's directory and every directory
        above it: include_str!, import.meta and `dirname $0` are
        file-relative, CARGO_MANIFEST_DIR is the crate root;
      * a token of two or more names under each of `homes`, the directories
        that hold a module (`kb-cli/src/x.rs` joined to a handle on `crates/`).
    The last two are guesses about where the token is anchored, so they count
    only when the path exists (`"proto": "kb-term/1"` is not a file of
    crates/kb-term/); a spelled path counts either way, it may name a build
    product. Over-approximates on purpose: a wrong guess is one `ignore`
    entry, a missed read is a lane that skips past its input. A bare climb
    (`../..`) names nothing: what is read through it is named somewhere else.
    A token that starts with a glob (`**/api/x`, the `*/` that ends a
    comment) is anchored nowhere, so it is taken from its boundaries only."""
    segs = token.split("/")
    named = [seg for seg in segs if seg not in ("", ".", "..")]
    out = {}
    if not named:
        return out
    for i in range(len(segs)):
        path = _normal(segs[i:])
        if path:
            out[path] = True
    if "*" in named[0]:
        return out
    bases = [home.split("/") for home in homes] if len(named) > 1 else []
    base = posixpath.dirname(file)
    while base:
        bases.append(base.split("/"))
        base = posixpath.dirname(base)
    for base in bases:
        path = _normal(base + segs)
        if path and path not in out and ("*" in path or exists(path)):
            out[path] = False
    return out


def _seg_match(seg, want):
    return seg == want or ("*" in seg and fnmatch.fnmatchcase(want, seg))


def touches(path, prefix, spelled):
    """`path` (a glob segment matches any name) is the prefix's directory or
    something under it -- or, when the source spells it out, a directory above
    it: `crates/*/src` and a bare `plugins/` reach every tree below them, while
    `"$id/.."` merely resolves to one."""
    have, want = path.split("/"), prefix.removesuffix("/").split("/")
    return (spelled or len(have) >= len(want)) and all(_seg_match(a, b) for a, b in zip(have, want))


def file_paths(file, text, tops, homes, exists):
    """[(line number, path, spelled)] for one file: every repo-relative path
    its non-comment lines can name (named_paths) whose first segment is one of
    `tops`, the top-level directories that hold a module. A path joined from
    segments is reported on the line its first segment is on."""
    comment = HASH_COMMENT if file.endswith((".sh", ".py")) else SLASH_COMMENT
    lines = text.split("\n")
    found = {}

    def name(number, token):
        paths = found.setdefault(number, {})
        for path, spelled in named_paths(token, file, homes, exists).items():
            if path.split("/", 1)[0] in tops:
                paths[path] = paths.get(path, False) or spelled

    starts, offset = [], 0
    for number, line in enumerate(lines, 1):
        starts.append(offset)
        offset += len(line) + 1
        if "/" in line and not comment.match(line):
            for token in set(PATH_TOKEN.findall(SHELL_VAR.sub("$", line))):
                name(number, token)
    runs, joined = SEGMENT_RUN_PY if file.endswith(".py") else SEGMENT_RUN
    one_name = file.endswith(JOINS_ONE_NAME)
    for run in runs.finditer(text):
        more, at = run.group("more"), run.start()
        if not more and not one_name:
            continue  # one quoted word
        head = joined.search(text, max(0, at - 40), at)
        if not more and not (head and ROOT_RECEIVER.search(text, max(0, head.start() - 60), head.start())):
            continue
        first = bisect.bisect_right(starts, at)
        if comment.match(lines[first - 1]):
            continue
        last = bisect.bisect_right(starts, run.end() - 1)
        if head or PATH_CALL.search("\n".join(lines[statement_start(lines, first) - 1:last])):
            name(first, "/".join(s[1:-1].strip("/") for s in SEGMENT.findall(run.group(0))))
    return [(number, path, spelled) for number in sorted(found) for path, spelled in sorted(found[number].items())]


# --- guard 3: what an `ignore` entry has to prove -------------------------------

# Comments, strings and char literals (skipped: a brace inside one is not
# structure; a lifetime is not a char literal), the start of an attribute, and
# the brackets and `;` that delimit items.
RUST_LEX = re.compile(r'''//[^\n]*|/\*.*?\*/|b?r(#*)".*?"\1|b?"(?:[^"\\]|\\.)*"'''
                      r'''|b?'(?:[^'\\\n]|\\(?:[^xu\n]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]{1,8}\}))'|#!?\[|[{}()\[\];]''', re.S)
ATTR_LEX = re.compile(r'"(?:[^"\\]|\\.)*"|[\[\]]')
PATH_ATTR = r'#\[\s*path\s*=\s*"([^"]+)"\s*\]'
MOD_DECL = re.compile(r"(?:#\[.*?\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)\s*;", re.S)
# In a Rust statement: the file's content is compiled in, or a path is built.
INCLUDE = re.compile(r"\binclude(?:_str|_bytes)?!")
READ_CALL = re.compile(r"\binclude(?:_str|_bytes)?!|\bread_to_string\b|\bread_dir\b|\bfs::read\b|\bFile::open\b"
                       r"|\bPath::new\b|\bPathBuf::from\b|\.(?:join|push)\(")


def _is_cfg_test(attr):
    """`attr`: an attribute's content without whitespace. `cfg(test)`, or a
    `cfg(all(...))` with `test` among its conditions; `any(test, ..)` and
    `not(test)` also hold outside tests."""
    if attr == "cfg(test)":
        return True
    if not (attr.startswith("cfg(all(") and attr.endswith("))")):
        return False
    depth, part, parts = 0, "", []
    for ch in attr[8:-2]:
        depth += (ch == "(") - (ch == ")")
        if ch == "," and depth == 0:
            parts.append(part)
            part = ""
        else:
            part += ch
    return "test" in parts + [part]


def cfg_test_items(text):
    """([(first line, last line)], [(module, #[path] or None)]) of a Rust
    source: the extents of its module-level `#[cfg(test)]` items, and the
    out-of-line modules (`#[cfg(test)] mod x;`) among them.

    Only attributes at brace depth 0 count, so an item ends at the `}` or `;`
    that brings the depth back to 0. A `#[cfg(test)]` further in (on a field,
    an arm, a nested module) is not recognised: its extent is not a matter of
    counting braces, and a line wrongly taken for test code is the one error
    this check must not make."""
    def line(offset):
        return text.count("\n", 0, offset) + 1

    ranges, mods = [], []
    depth, start, pos = 0, None, 0
    while True:
        m = RUST_LEX.search(text, pos)
        if m is None:
            return ranges, mods
        tok, pos = m.group(0), m.end()
        if tok in ("#[", "#!["):
            level = 1
            for part in ATTR_LEX.finditer(text, pos):
                level += {"[": 1, "]": -1}.get(part.group(0), 0)
                if level == 0:
                    break
            else:
                return ranges, mods  # unterminated attribute: nothing further can be trusted
            attr, pos = re.sub(r"\s+", "", text[pos:part.start()]), part.end()
            if depth == 0 and _is_cfg_test(attr):
                if tok == "#![":
                    return [(1, line(len(text)))], []
                if start is None:
                    start = m.start()
            continue
        depth += (tok in ("{", "(", "[")) - (tok in ("}", ")", "]"))
        if start is not None and depth == 0 and tok in ("}", ";"):
            ranges.append((line(start), line(m.start())))
            item = text[start:m.end()]
            decl = MOD_DECL.fullmatch(item)
            if decl:
                before = re.search(PATH_ATTR + r"\s*(?:#\[[^\]]*\]\s*)*\Z", text[max(0, start - 300):start])
                inside = re.search(PATH_ATTR, item)
                mods.append((decl.group(1), (inside or before).group(1) if inside or before else None))
            start = None


def module_files(declarer, module, path):
    """The files `mod <module>;` in `declarer` can name."""
    home = posixpath.dirname(declarer)
    if path is not None:
        return {posixpath.normpath(f"{home}/{path}")}
    stem = posixpath.basename(declarer).removesuffix(".rs")
    if stem not in ("mod", "lib", "main"):
        home = f"{home}/{stem}"
    return {f"{home}/{module}.rs", f"{home}/{module}/mod.rs"}


def ignore_refusal(entry, file, number, lines, in_cfg_test):
    """Why one scan hit does not satisfy the `kind` of the ignore entry that
    covers it; None when it does. An ignore that only asserted its reason
    could hide a shipped read: a non-test include_str! added next to a test
    one in the same file names the same path."""
    kind = entry["kind"]
    if kind == "cfg-test":
        if in_cfg_test(file, number):
            return None
        return "the line is not inside a module-level `#[cfg(test)]` item (nor is the file a `#[cfg(test)] mod` of a neighbour)"
    if not file.endswith(".rs"):
        return None
    statement = "\n".join(lines[statement_start(lines, number) - 1:number])
    if kind == "text" and READ_CALL.search(statement):
        return "the statement is an include or a path call, not a string nobody opens"
    if kind == "runtime" and INCLUDE.search(statement):
        return "an include macro compiles the file into the artifact"
    return None


def module_homes(prefixes):
    """(tops, homes): the first segments of the module prefixes, and the
    directories directly above a module that are not the repo root."""
    return ({p.split("/", 1)[0] for p in prefixes},
            sorted({posixpath.dirname(p.removesuffix("/")) for p in prefixes} - {""}))


def lane_hits(named, prefixes):
    """[(line number, path, module)]: what of file_paths' output lies in
    `prefixes` ([(prefix, module)], a lane's `unaffected_by` trees)."""
    hits = []
    for number, path, spelled in named:
        mod = next((m for p, m in prefixes if touches(path, p, spelled)), None)
        if mod is not None:
            hits.append((number, path, mod))
    return hits


# The statement resolves a path from the repository root: a climb, a variable
# or function named after it, or a macro that embeds a directory.
ROOT_ANCHOR = re.compile(r"(?<!\.)\.\./|(?<![/\w])\w*root|CARGO_MANIFEST_DIR|\binclude_dir!", re.I)


def prose_hits(file, lines, named, prose, exists):
    """[(line number, path, is_file)]: what of file_paths' output is prose.
    `prose` is prose_paths' output.
      * a file: it has to exist, because documentation is no build product
        (`docs/beta.md` in a fixture is data);
      * a directory or a glob with prose in it: only where the statement
        anchors it at the repository root (`/api/kb/x/docs/` is a URL).
    A name at the top level (`README.md`) has to be anchored too: every
    fixture repository has one, and `docs/README.md` ends in it."""
    comment = HASH_COMMENT if file.endswith((".sh", ".py")) else SLASH_COMMENT
    hits = []
    for number, path, spelled in named:
        leaf = next((p for p in prose if touches(path, p, spelled)), None)
        if leaf is None:
            continue
        line = lines[number - 1]
        if "/" not in path and "." in path:
            # nothing but climbs or a variable before the name
            if re.search(r"""(?:^|["'`\s(=]|\}|\$[A-Za-z_]\w*)/?(?:\.\.?/)*""" + re.escape(path) + r"(?![\w./-])", line):
                hits.append((number, path, True))
        elif "*" not in path and path.count("/") >= leaf.count("/") and (path != leaf or path.endswith(".md")):
            if exists(path):
                hits.append((number, path, True))
        elif any(ROOT_ANCHOR.search(x) for x in lines[statement_start(lines, number) - 1:number] if not comment.match(x)):
            hits.append((number, path, False))
    return hits


def scan_files(root, roots):
    """Repo-relative source files under a lane's roots, sorted."""
    out = set()
    for entry in roots:
        if not entry.endswith("/"):
            out.add(entry)
            continue
        for directory, dirs, files in os.walk(os.path.join(root, entry)):
            dirs[:] = [d for d in dirs if d not in SCAN_SKIP_DIRS]
            rel = os.path.relpath(directory, root).replace(os.sep, "/")
            out.update(f"{rel}/{name}" for name in files if name.endswith(SCAN_EXT) or SCAN_NAMES.fullmatch(name))
    return sorted(out)


def reader_problems(table, read_text, files_of, exists, prose=()):
    """Guard 3. `files_of(roots)` lists the files to scan, `read_text(file)`
    returns one, `exists(path)` says whether a guessed path is in the tree,
    `prose` is prose_paths' output."""
    out = []
    tops, homes = module_homes([p for group in table["modules"].values() for p in group])
    tops |= {p.split("/", 1)[0] for p in prose}
    named, documents = {}, {}  # lanes share roots: tokenize a file once
    rust = {}

    def items(file):
        if file not in rust:
            rust[file] = cfg_test_items(read_text(file))
        return rust[file]

    for lname, lane in table["lanes"].items():
        if not lane["roots"]:
            continue
        prefixes = lane_prefixes(table, lane)
        files = files_of(lane["roots"])

        outlined = {}

        def in_cfg_test(file, number):
            if any(first <= number <= last for first, last in items(file)[0]):
                return True
            # an out-of-line test module: `#[cfg(test)] mod x;` in a file beside or above this one
            if file not in outlined:
                home, stem = posixpath.dirname(file), posixpath.basename(file).removesuffix(".rs")
                outlined[file] = any(
                    other != file and other.endswith(".rs") and (posixpath.dirname(other) == home or other == home + ".rs")
                    and (stem in read_text(other) or stem == "mod")
                    and any(file in module_files(other, module, path) for module, path in items(other)[1])
                    for other in files)
            return outlined[file]

        used = set()
        for file in files:
            if file not in named:
                text = read_text(file)
                named[file] = file_paths(file, text, tops, homes, exists)
                documents[file] = prose_hits(file, text.split("\n"), named[file], prose, exists) if prose else []
            lines = None
            hits = lane_hits(named[file], prefixes)
            in_module = {(number, path) for number, path, _ in hits}
            hits += [(number, path, None) for number, path, _ in documents[file] if (number, path) not in in_module]
            for number, path, mod in hits:
                if any(covers(r, path) for r in lane["reads"]):
                    continue
                hit = next((i for i, e in enumerate(lane["ignore"]) if e["file"] == file and covers(e["path"], path)), None)
                if hit is not None:
                    used.add(hit)
                    lines = lines or read_text(file).split("\n")
                    why = ignore_refusal(lane["ignore"][hit], file, number, lines, in_cfg_test)
                    if why:
                        out.append(f"{file}:{number}: names `{path}`, which [[lane.{lname}.ignore]] records as "
                                   f"`{lane['ignore'][hit]['kind']}`, but {why}: move the path to the lane's `reads`"
                                   + (f" or drop `{mod}` from its `unaffected_by`" if mod else ""))
                    continue
                if mod is None:
                    out.append(f"{file}:{number}: names `{path}` (prose), which lane `{lname}` claims not to read: add it to the "
                               f"lane's `reads`, or record why it is not a read in [[lane.{lname}.ignore]]")
                    continue
                out.append(f"{file}:{number}: names `{path}` (module `{mod}`), which lane `{lname}` claims not to read: "
                           f"add it to the lane's `reads`, drop `{mod}` from its `unaffected_by`, or record why it is "
                           f"not a read in [[lane.{lname}.ignore]]")
        for i, entry in enumerate(lane["ignore"]):
            if i not in used:
                out.append(f"lane `{lname}`: ignore entry `{entry['file']}` -> `{entry['path']}` matches nothing the scan finds "
                           "(the reference is gone: delete the entry)")
    return out


# --- guard 4: ci.yml -----------------------------------------------------------

WORKFLOW_CALL = re.compile(r"impact\.py\s+(verdict|prune|skip-message)\s+(\S+)")


def workflow_problems(table, text):
    """ci.yml and the toml name the same lanes. A lane nobody asks about is a
    claim nobody tests; a verdict for an unknown lane fails its step; a lane
    marked `prune = true` that no job prunes claims a self-check it lacks."""
    calls = {"verdict": set(), "prune": set(), "skip-message": set()}
    out = []
    for number, line in enumerate(text.split("\n"), 1):
        if re.match(r"^\s*#", line):
            continue
        for what, lname in WORKFLOW_CALL.findall(line):
            lname = lname.strip("'\"")
            calls[what].add(lname)
            if lname not in table["lanes"]:
                out.append(f"ci.yml:{number}: `impact.py {what} {lname}` names no lane of {CONFIG} "
                           "(the lane id comes right after the command)")
            elif what == "prune" and not table["lanes"][lname]["prune"]:
                out.append(f"ci.yml:{number}: `impact.py prune {lname}` prints nothing: the lane has no `prune = true` in {CONFIG}")
    for lname, lane in table["lanes"].items():
        if lname not in calls["verdict"]:
            out.append(f"{CONFIG}: lane `{lname}` is never asked for in ci.yml (`impact.py verdict {lname}`)")
        if lane["prune"] and lname not in calls["prune"]:
            out.append(f"{CONFIG}: lane `{lname}` has `prune = true`, but no ci.yml step runs `impact.py prune {lname}`")
    return out


def cmd_check(root, skip_workflow):
    table = load_table(root)
    problems = existence_problems(table, root)
    scanned = set()

    def read_text(file):
        scanned.add(file)
        with open(os.path.join(root, file), encoding="utf-8", errors="replace") as fh:
            return fh.read()

    if not problems:  # a root that is gone cannot be scanned
        problems += reader_problems(table, read_text, lambda roots: scan_files(root, roots),
                                    lambda path: os.path.lexists(os.path.join(root, path)),
                                    prose_paths(table["prose"], fs_children(root)))
    problems += graph_problems(table, workspace_crates(cargo_packages(root), root))
    if not skip_workflow:
        try:
            with open(os.path.join(root, WORKFLOW), encoding="utf-8") as fh:
                problems += workflow_problems(table, fh.read())
        except FileNotFoundError:
            problems.append(f"{WORKFLOW} not found")
    if report(problems):
        return 1
    lanes = table["lanes"]
    print(f"impact: {len(lanes)} lanes over {len(table['modules'])} modules: ownership, crate graph "
          f"({sum(1 for v in lanes.values() if v['packages'])} lanes), reader scan ({len(scanned)} files)"
          + (", ci.yml references SKIPPED" if skip_workflow else ", ci.yml references") + ": ok")
    return 0


# --- self-test -----------------------------------------------------------------

FAKE_CONFIG = """
[module]
code = ["crates/code-server/", "crates/code-cli/"]
term = ["crates/term/"]
web = ["web/"]
plugin = ["plugins/code/"]
[shared]
names = ["Cargo.toml", "Cargo.lock", "build.rs", "package.json"]
[prose]
paths = ["docs/*.md", "docs/research/", "README.md", "plugins/*/README.md", "plugins/*/skills/*/SKILL.md"]
[lane.e2e]
unaffected_by = ["code", "term", "plugin"]
prune = true
packages = ["server"]
link = "normal"
roots = ["tests/e2e/", "crates/server/src/", "crates/core/"]
[lane.unit]
unaffected_by = ["code", "plugin"]
reads = ["crates/code-server/themes/registry.json", "plugins/code/hooks/", "docs/tokens.md"]
prune = true
roots = ["web/src/"]
[lane.int]
unaffected_by = ["code", "web"]
packages = ["term"]
link = "all"
roots = ["crates/term/"]
"""

# cargo metadata --no-deps, cut down to what workspace_crates reads
FAKE_PACKAGES = [
    {"name": "core", "manifest_path": "/r/crates/core/Cargo.toml", "dependencies": [
        {"name": "serde", "kind": None}], "targets": [
        {"kind": ["lib"], "src_path": "/r/crates/core/src/lib.rs"},
        {"kind": ["custom-build"], "src_path": "/r/crates/core/build.rs"}]},
    {"name": "server", "manifest_path": "/r/crates/server/Cargo.toml", "dependencies": [
        {"name": "core", "kind": None, "path": "/r/crates/core"},
        {"name": "term", "kind": "dev", "path": "/r/crates/term"}]},
    {"name": "term", "manifest_path": "/r/crates/term/Cargo.toml", "dependencies": []},
    {"name": "code-server", "manifest_path": "/r/crates/code-server/Cargo.toml", "dependencies": [
        {"name": "server", "kind": None, "path": "/r/crates/server"}]},
]

FAKE_WORKFLOW = """jobs:
  a:
    steps:
      - run: python3 scripts/ci/impact.py verdict e2e --output-key e2e
      - run: scripts/ci/impact.py verdict unit
      - run: scripts/ci/impact.py verdict int
      - run: python3 scripts/ci/impact.py prune e2e | xargs -r rm -rf --
      - run: python3 scripts/ci/impact.py prune unit | xargs -r rm -rf --
      - run: scripts/ci/impact.py skip-message int
"""

# what `docs-only.sh --regex` prints; docs/bench/ is in no [prose] pattern of FAKE_CONFIG
FAKE_DOCS_ONLY = re.compile(r"^(docs/research/|docs/bench/|README\.md$)")

# a checkout for prune: {directory: [(name, is_dir)]}
FAKE_TREE = {
    "": [("README.md", False), ("crates", True), ("docs", True), ("plugins", True), ("web", True)],
    "docs": [("research", True), ("setup.html", False), ("tokens.md", False), ("web.md", False)],
    "docs/research": [("plan.html", False)],
    "plugins": [("README.md", False), ("code", True), ("other", True)],
    "plugins/other": [("README.md", False), ("skills", True)],
    "plugins/other/skills": [("verify", True)],
    "plugins/other/skills/verify": [("SKILL.md", False), ("run.sh", False)],
    "crates/code-server": [("Cargo.toml", False), ("src", True), ("themes", True)],
    "crates/code-server/themes": [("registry.json", False), ("registry.schema.json", False)],
    "crates/code-cli": [("src", True)],
    "crates/term": [("src", True)],
    "plugins/code": [("README.md", False), ("hooks", True), ("skills", True)],
}


def cli_cases(expect):
    """The command line end to end, against a throwaway repository: the git
    diff, the emitted line and the exit codes are what ci.yml consumes, and no
    embedded table reaches them. `cargo` is a stub that prints FAKE_PACKAGES."""
    me = os.path.abspath(__file__)
    dropped = ("EVENT_NAME", "BASE_SHA", "HEAD_SHA", "IMPACT_NAMES", "GITHUB_OUTPUT", "CARGO")
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_") and k not in dropped}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    with tempfile.TemporaryDirectory(prefix="impact-selftest-") as tmp:
        root = os.path.join(tmp, "repo")

        def put(rel, text="x\n"):
            path = os.path.join(root, rel)  # an absolute `rel` stays where it is
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(text)

        def git(*args):
            cmd = ["git", "-C", root, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", *args]
            return subprocess.run(cmd, env=env, capture_output=True, text=True, check=True).stdout.strip()

        def commit(message):
            git("add", "-A")
            git("commit", "-q", "-m", message)
            return git("rev-parse", "HEAD")

        def run(*args, **extra):
            res = subprocess.run([sys.executable, me, "--root", root, *args], env={**env, **extra}, capture_output=True, text=True)
            return res.returncode, res.stdout, res.stderr

        def verdict(label, want, *args, **extra):
            code, out, _ = run("verdict", *args, **extra)
            expect(label, (code, out), (0, want + "\n"))

        def refused(label, *args, **extra):
            code, out, _ = run(*args, **extra)
            expect(label + ": non-zero exit, nothing on stdout", (code != 0, out), (True, ""))

        put("ci/impact.toml", FAKE_CONFIG)
        put(WORKFLOW, FAKE_WORKFLOW)
        # the real script: its `--regex` is an interface of `verdict`
        with open(os.path.join(os.path.dirname(me), "docs-only.sh"), encoding="utf-8") as fh:
            docs_only = fh.read()
        put(DOCS_ONLY, docs_only)
        for rel in ("crates/code-server/themes/registry.json", "crates/code-server/src/lib.rs", "crates/code-cli/src/main.rs",
                    "crates/term/src/lib.rs", "crates/server/src/lib.rs", "crates/core/src/lib.rs", "crates/core/build.rs",
                    "web/src/app.tsx", "plugins/code/hooks/pre.ts", "plugins/code/README.md", "tests/e2e/a.spec.ts",
                    "README.md", "docs/tokens.md", "docs/web.md", "docs/research/plan.html", "plugins/code/skills/verify/SKILL.md"):
            put(rel)
        put("web/src/lib/moved.ts", "export const moved = 'the same bytes on both sides of the rename';\n")
        subprocess.run(["git", "init", "-q", root], env=env, capture_output=True, text=True, check=True)
        base = commit("base")
        put("crates/term/src/lib.rs", "pub fn changed() {}\n")
        term = commit("a change inside one module")
        git("mv", "web/src/lib/moved.ts", "crates/term/src/moved.ts")
        moved = commit("a file moves from an unlisted module into a listed one")

        pr = {"EVENT_NAME": "pull_request", "BASE_SHA": base, "HEAD_SHA": term}
        verdict("cli: a change inside a listed module skips", "run=false", "e2e", **pr)
        verdict("cli: the same change runs a lane that does not list the module", "run=true", "unit", **pr)
        verdict("cli: --output-key names the output", "e2e=false", "e2e", "--output-key", "e2e", **pr)
        out_file = os.path.join(tmp, "github-output")
        put(out_file, "earlier=1\n")
        code, out, _ = run("verdict", "e2e", "--output-key", "term_e2e", **pr, GITHUB_OUTPUT=out_file)
        with open(out_file, encoding="utf-8") as fh:
            expect("cli: with GITHUB_OUTPUT the line is appended there and stdout stays empty", (code, out, fh.read()),
                   (0, "", "earlier=1\nterm_e2e=false\n"))
        # the default diff of this very git reports the move as its destination only
        expect("cli: rename detection would hide the source of a move", git("diff", "--name-only", term, moved), "crates/term/src/moved.ts")
        verdict("cli: a move out of an unlisted module runs (--no-renames)", "run=true", "e2e", **dict(pr, BASE_SHA=term, HEAD_SHA=moved))
        git("mv", "web/src/app.tsx", "docs/app.md")
        put("crates/term/src/lib.rs", "pub fn again() {}\n")
        into_docs = commit("a file moves from an unlisted module into docs/, beside a change that skips")
        verdict("cli: a move from code into docs/ runs", "run=true", "e2e", **dict(pr, BASE_SHA=moved, HEAD_SHA=into_docs))
        git("mv", "docs/app.md", "web/src/app.tsx")
        put("docs/web.md", "changed\n")
        restored = commit("back, and a document changes")
        put("crates/term/src/lib.rs", "pub fn third() {}\n")
        beside = commit("a change that skips")
        put("docs/web.md", "changed again\n")
        commit("a document beside it")
        verdict("cli: code and a document the lane does not read skip", "run=false", "e2e", **dict(pr, BASE_SHA=restored, HEAD_SHA="HEAD"))
        verdict("cli: the document alone runs", "run=true", "e2e", **dict(pr, BASE_SHA=beside, HEAD_SHA="HEAD"))
        before = git("rev-parse", "HEAD")
        put("docs/research/plan.html", "changed\n")
        record = commit("a design record alone")
        verdict("cli: a document on docs-only.sh's allowlist alone skips", "run=false", "e2e", **dict(pr, BASE_SHA=before, HEAD_SHA=record))
        verdict("cli: the same change on a push runs", "run=true", "e2e", **dict(pr, EVENT_NAME="push", BASE_SHA=before, HEAD_SHA=record))
        git("mv", "web/src/app.tsx", "docs/research/app.tsx")
        hidden = commit("code moves into the allowlisted directory")
        verdict("cli: a move from code into the allowlisted directory runs", "run=true", "e2e", **dict(pr, BASE_SHA=record, HEAD_SHA=hidden))
        for label, script in (("fails", "exit 3\n"), ("prints nothing", "exit 0\n"), ("is empty", "echo '^()'\n"),
                              ("has an empty alternative", "echo '^(docs/research/|)'\n"), ("is not anchored", "echo 'docs/research/'\n"),
                              ("is no regex", "echo '^(docs/(research/)'\n")):
            put(DOCS_ONLY, script)
            refused(f"cli: an allowlist that {label}, whatever changed", "verdict", "e2e", **pr)
        os.remove(os.path.join(root, DOCS_ONLY))
        refused("cli: no docs-only.sh", "verdict", "e2e", **pr)
        put(DOCS_ONLY, docs_only)
        verdict("cli: an unset HEAD_SHA diffs against HEAD", "run=true", "e2e", EVENT_NAME="pull_request", BASE_SHA=term)
        verdict("cli: an unresolvable base runs", "run=true", "e2e", **dict(pr, BASE_SHA="0" * 40))
        verdict("cli: an empty diff runs", "run=true", "e2e", **dict(pr, BASE_SHA=term))
        verdict("cli: a push runs", "run=true", "e2e", **dict(pr, EVENT_NAME="push"))
        refused("cli: a HEAD_SHA git cannot resolve", "verdict", "e2e", **dict(pr, HEAD_SHA="no-such-rev"))
        refused("cli: an unknown lane", "verdict", "e2e-shard", **pr)
        refused("cli: an output key that is not a name", "verdict", "e2e", "--output-key", "a b", **pr)
        names = os.path.join(tmp, "names")
        put(names, "crates/term/src/a.rs\nplugins/code/x.md\n")
        verdict("cli: --names-file skips", "run=false", "e2e", "--names-file", names)
        verdict("cli: --names-file ignores the event", "run=false", "e2e", "--names-file", names, EVENT_NAME="push")
        dispatch = {"EVENT_NAME": "workflow_dispatch"}
        verdict("cli: IMPACT_NAMES on a dispatch", "run=false", "e2e", **dispatch, IMPACT_NAMES="crates/term/a.rs\ncrates/code-cli/b.rs")
        refused("cli: IMPACT_NAMES separated by blanks", "verdict", "e2e", **dispatch, IMPACT_NAMES="crates/term/a.rs web/src/x.ts")
        refused("cli: IMPACT_NAMES separated by commas", "verdict", "e2e", **dispatch, IMPACT_NAMES="crates/term/a.rs,web/src/x.ts")
        put("ci/impact.toml", FAKE_CONFIG.replace('term = ["crates/term/"]', 'term = ["crates/term/", "crates/"]'))
        refused("cli: no verdict from a table with overlapping prefixes", "verdict", "e2e", **pr)
        put("ci/impact.toml", FAKE_CONFIG)

        code, out, _ = run("prune", "unit")
        expect("cli: prune prints the claimed trees but the reads", (code, out.split("\n")),
               (0, ["crates/code-server/src", "crates/code-cli", "plugins/code/README.md", "plugins/code/skills", "README.md",
                    "docs/research", "docs/web.md", ""]))
        expect("cli: prose-regex prints the class as one anchored ERE", run("prose-regex")[:2],
               (0, r"^(docs/[^/]*\.md$|docs/research/|README\.md$|plugins/[^/]*/README\.md$|plugins/[^/]*/skills/[^/]*/SKILL\.md$)" + "\n"))
        expect("cli: prune prints nothing for a lane that does not prune", run("prune", "int")[:2], (0, ""))
        put("plugins/code/two words.md")
        refused("cli: prune with a name xargs would split", "prune", "unit")
        os.remove(os.path.join(root, "plugins/code/two words.md"))

        cargo = os.path.join(tmp, "cargo")
        packages = json.loads(json.dumps(FAKE_PACKAGES).replace("/r/", os.path.realpath(root) + "/"))
        put(cargo, "#!/bin/sh\ncat <<'JSON'\n" + json.dumps({"packages": packages}) + "\nJSON\n")
        os.chmod(cargo, 0o755)

        def check(label, want_code, want_err, *args):
            code, out, err = run("check", *args, CARGO=cargo)
            expect(label, (code, bool(out), want_err in err), (want_code, want_code == 0, True))

        check("cli: check passes on the clean tree", 0, "")
        put("tests/e2e/b.spec.ts", 'const wire = readFileSync("../../crates/term/src/lib.rs");\n')
        check("cli: check exits 1 on an unlisted reader", 1, "tests/e2e/b.spec.ts:1: names `crates/term/src/lib.rs`")
        os.remove(os.path.join(root, "tests/e2e/b.spec.ts"))
        put("tests/e2e/b.spec.ts", 'const doc = readFileSync("../../docs/web.md");\n')
        check("cli: check exits 1 on an unlisted reader of a document", 1, "tests/e2e/b.spec.ts:1: names `docs/web.md` (prose), which lane `e2e`")
        os.remove(os.path.join(root, "tests/e2e/b.spec.ts"))
        put("ci/impact.toml", FAKE_CONFIG.replace('"docs/research/", ', '"docs/research/", "docs/gone/", '))
        check("cli: check exits 1 on a prose pattern that matches nothing", 1, "[prose].paths: `docs/gone/` matches nothing")
        put("ci/impact.toml", FAKE_CONFIG.replace('"crates/server/src/", "crates/core/"]', '"crates/server/src/"]'))
        check("cli: check exits 1 on a linked crate outside the roots", 1, "links `core`")
        put("ci/impact.toml", FAKE_CONFIG)
        put(WORKFLOW, FAKE_WORKFLOW.replace("verdict int", "verdict nope"))
        check("cli: check exits 1 when ci.yml and the table disagree", 1, "`impact.py verdict nope` names no lane")
        check("cli: --skip-workflow leaves ci.yml out", 0, "", "--skip-workflow")
        os.remove(os.path.join(root, WORKFLOW))
        check("cli: check exits 1 without a workflow", 1, f"{WORKFLOW} not found")


def self_test():
    base = tomllib.loads(FAKE_CONFIG)
    failures = []
    ran = 0

    def table_with(edit=None):
        raw = copy.deepcopy(base)
        if edit:
            edit(raw)
        return table_of(raw)

    def expect(label, got, want):
        nonlocal ran
        ran += 1
        if got != want:
            failures.append(f"{label}: want {want!r}, got {got!r}")

    def runs(label, lname, paths, want, table=None):
        expect(label, lane_runs(table or table_with(), lname, paths, FAKE_DOCS_ONLY)[0], want)

    def problems(label, got, want):
        """`want`: one substring per expected problem, () for none."""
        nonlocal ran
        ran += 1
        if len(got) != len(want) or not all(any(w in p for p in got) for w in want):
            failures.append(f"{label}: want problems {list(want)}, got {got}")

    def shape(label, want, edit):
        nonlocal ran
        ran += 1
        try:
            table_with(edit)
        except ConfigError as exc:
            if want not in str(exc):
                failures.append(f"{label}: want a config error with {want!r}, got {exc}")
        else:
            failures.append(f"{label}: the config was accepted")

    # the verdict
    runs("one module, listed by the lane", "e2e", ["crates/term/src/pty.rs"], False)
    runs("the same change, a lane that does not list the module", "unit", ["crates/term/src/pty.rs"], True)
    runs("mixed modules, all listed", "e2e", ["crates/term/src/a.rs", "crates/code-cli/src/b.rs", "plugins/code/x.md"], False)
    runs("mixed modules, one not listed", "e2e", ["crates/term/src/a.rs", "web/src/app.tsx"], True)
    runs("the unlisted module comes first", "e2e", ["web/src/app.tsx", "crates/term/src/a.rs"], True)
    runs("a file the lane reads", "unit", ["crates/code-server/themes/registry.json"], True)
    runs("its neighbour, which the lane does not read", "unit", ["crates/code-server/themes/registry.schema.json"], False)
    runs("an exact `reads` entry is not a prefix", "unit", ["crates/code-server/themes/registry.json.bak"], False)
    runs("under a `reads` directory", "unit", ["plugins/code/hooks/pre.ts"], True)
    runs("beside a `reads` directory", "unit", ["plugins/code/hooksmith.md"], False)
    runs("a read among unaffected paths", "unit", ["crates/code-cli/src/a.rs", "plugins/code/hooks/pre.ts"], True)
    runs("a manifest inside a listed module", "e2e", ["crates/code-server/Cargo.toml"], True)
    runs("a build script at depth", "e2e", ["crates/term/tools/gen/build.rs"], True)
    runs("the lockfile", "e2e", ["Cargo.lock"], True)
    runs("a shared name is a basename, not a suffix", "e2e", ["crates/term/src/notCargo.toml"], False)
    runs("an unknown path", "e2e", ["docs/guide/index.html"], True)
    runs("an unknown path among listed ones", "e2e", ["crates/term/src/a.rs", "scripts/ci/impact.py"], True)
    runs("a sibling that only shares a string prefix", "e2e", ["crates/term-extra/src/a.rs"], True)
    runs("the module directory itself is not under its prefix", "e2e", ["crates/term"], True)
    runs("an empty list", "e2e", [], True)
    big = [f"crates/term/src/generated/module_{i:05d}/some_longer_file_name.rs" for i in range(3400)]
    expect("the big list is 200 KB", len("\n".join(big)) >= 200_000, True)
    runs("a 200 KB list inside one module", "e2e", big, False)
    runs("the same list with one outside path at the end", "e2e", big + ["web/src/app.tsx"], True)
    runs("no lane skips on an empty `unaffected_by`", "e2e", ["crates/term/src/a.rs"], True,
         table_with(lambda raw: raw["lane"]["e2e"].update(unaffected_by=[])))

    # prose: neutral beside a change that skips, never the reason to skip
    skips = "crates/term/src/a.rs"
    runs("code and a document no lane reads", "e2e", [skips, "docs/web.md"], False)
    runs("the document first", "e2e", ["docs/web.md", skips], False)
    runs("code and a design record", "e2e", [skips, "docs/research/plan.html"], False)
    runs("code and prose of a module the lane does not list", "int", ["web/src/app.tsx", "plugins/code/README.md"], False)
    runs("code and a document the lane reads", "unit", ["crates/code-cli/src/a.rs", "docs/tokens.md"], True)
    runs("the same document, a lane that does not read it", "e2e", ["crates/code-cli/src/a.rs", "docs/tokens.md"], False)
    runs("prose and code that needs the lane", "e2e", ["docs/web.md", "web/src/app.tsx"], True)
    runs("prose alone", "e2e", ["docs/web.md", "README.md"], True)
    runs("prose and documentation of a listed module", "e2e", ["docs/web.md", "plugins/code/README.md"], True)
    runs("prose and any other markdown of a listed module", "e2e", ["docs/web.md", "crates/term/NOTES.md"], True)
    runs("documentation of a listed module alone is the module's", "e2e", ["plugins/code/README.md"], False)
    runs("a file beside the class", "e2e", [skips, "docs/setup.html"], True)
    runs("a pattern stays inside its segment", "e2e", [skips, "docs/deep/web.md"], True)
    runs("a README the class does not name", "e2e", [skips, "schemas/README.md"], True)
    runs("a near miss of an exact path", "e2e", [skips, "README.md.bak"], True)
    runs("a manifest still runs beside prose", "e2e", [skips, "docs/web.md", "Cargo.lock"], True)

    # a change made only of docs-only.sh's allowlist skips every lane but a reader
    record = "docs/research/plan.html"
    for lname in ("e2e", "unit", "int"):
        runs(f"{lname}: every path on the allowlist", lname, [record, "README.md"], False)
        runs(f"{lname}: one other document among them", lname, [record, "docs/web.md"], True)
        runs(f"{lname}: one unknown path among them", lname, [record, "scripts/ci/impact.py"], True)
        runs(f"{lname}: a manifest in the allowlisted directory", lname, [record, "docs/research/package.json"], True)
    reader = table_with(lambda raw: raw["lane"]["unit"]["reads"].append("docs/research/"))
    runs("a lane that reads one of the documents", "unit", [record, "README.md"], True, reader)
    runs("the same change, a lane that does not", "e2e", [record, "README.md"], False, reader)
    runs("the documents it does not read", "unit", ["README.md"], False, reader)
    runs("allowlisted, but not in the [prose] class", "e2e", ["docs/bench/run.html"], True)
    runs("the allowlist and documentation of a listed module", "e2e", [record, "plugins/code/README.md"], True)
    runs("the allowlist and a change that needs the lane", "e2e", [record, "web/src/app.tsx"], True)
    runs("the allowlist does not skip a lane that lists no module", "e2e", [record], True,
         table_with(lambda raw: raw["lane"]["e2e"].update(unaffected_by=[])))

    # events
    table = table_with()
    term = lambda base, head: ["crates/term/src/a.rs"]  # noqa: E731
    web = lambda base, head: ["web/src/app.tsx"]  # noqa: E731

    def never(base, head):
        raise AssertionError("the diff must not be asked for")

    def event(label, env, diff, want):
        expect(label, decide(table, "e2e", env, diff, FAKE_DOCS_ONLY)[0], want)

    pr = {"EVENT_NAME": "pull_request", "BASE_SHA": "b", "HEAD_SHA": "h"}
    event("pull_request inside a listed module", pr, term, False)
    event("pull_request outside", pr, web, True)
    event("pull_request with an unresolvable base", pr, lambda base, head: None, True)
    event("pull_request with an empty diff", pr, lambda base, head: [], True)
    event("push runs", {"EVENT_NAME": "push", "BASE_SHA": "b"}, never, True)
    event("workflow_dispatch runs", {"EVENT_NAME": "workflow_dispatch"}, never, True)
    event("merge_group runs", {"EVENT_NAME": "merge_group", "BASE_SHA": "b"}, never, True)
    event("no event runs", {}, never, True)
    event("dispatch with IMPACT_NAMES inside a listed module", {"EVENT_NAME": "workflow_dispatch", "IMPACT_NAMES": "crates/term/a.rs\r\n\ncrates/code-cli/b.rs\n"}, never, False)
    event("dispatch with IMPACT_NAMES on the allowlist", {"EVENT_NAME": "workflow_dispatch", "IMPACT_NAMES": "docs/research/a.html"}, never, False)
    event("push of an allowlisted document runs", {"EVENT_NAME": "push", "BASE_SHA": "b"}, never, True)
    event("dispatch with IMPACT_NAMES outside", {"EVENT_NAME": "workflow_dispatch", "IMPACT_NAMES": "crates/term/a.rs\nweb/x.ts"}, never, True)
    event("dispatch with a blank IMPACT_NAMES runs", {"EVENT_NAME": "workflow_dispatch", "IMPACT_NAMES": " \n"}, never, True)
    event("pull_request ignores IMPACT_NAMES", dict(pr, IMPACT_NAMES="crates/term/a.rs"), web, True)
    event("pull_request ignores IMPACT_NAMES (the other way)", dict(pr, IMPACT_NAMES="web/x.ts"), term, False)
    event("push ignores IMPACT_NAMES", {"EVENT_NAME": "push", "IMPACT_NAMES": "crates/term/a.rs"}, never, True)
    event("pull_request ignores a malformed IMPACT_NAMES", dict(pr, IMPACT_NAMES="a b"), term, False)
    for bad in ("crates/term/a.rs web/x.ts", "crates/term/a.rs,crates/term/b.rs", "crates/term/a.rs\ncrates/term/b c.rs"):
        ran += 1
        try:
            decide(table, "e2e", {"EVENT_NAME": "workflow_dispatch", "IMPACT_NAMES": bad}, never, FAKE_DOCS_ONLY)
        except InputError:
            pass
        else:
            failures.append(f"IMPACT_NAMES {bad!r} was accepted")
    seen = []
    decide(table, "e2e", {"EVENT_NAME": "pull_request", "BASE_SHA": "b"}, lambda base, head: seen.append((base, head)) or [], FAKE_DOCS_ONLY)
    expect("an unset HEAD_SHA diffs against HEAD", seen, [("b", "HEAD")])
    expect("the skip message names the modules and the reads", all(
        s in skip_message(table, "unit") for s in ("`unit`", "code: crates/code-server/ crates/code-cli/", "plugins/code/hooks/")), True)

    # prune
    tree = lambda d: FAKE_TREE.get(d)  # noqa: E731
    documents = ["README.md", "docs/research"]
    others = ["docs/web.md", "plugins/other/README.md", "plugins/other/skills/verify/SKILL.md"]
    expect("prose_paths expands the class to what exists", prose_paths(table["prose"], tree),
           [*documents, "docs/tokens.md", "docs/web.md", "plugins/code/README.md", *others[1:]])
    expect("prune without reads prints the prefixes that exist", prune_list(table, "e2e", tree),
           ["crates/code-server", "crates/code-cli", "crates/term", "plugins/code", *documents, "docs/tokens.md", "docs/web.md",
            "plugins/other/README.md", "plugins/other/skills/verify/SKILL.md"])
    pruned = prune_list(table, "unit", tree)
    expect("prune keeps a read and every directory above it", pruned,
           ["crates/code-server/Cargo.toml", "crates/code-server/src", "crates/code-server/themes/registry.schema.json",
            "crates/code-cli", "plugins/code/README.md", "plugins/code/skills", *documents, *others])
    lane = table["lanes"]["unit"]
    expect("prune never prints a read, a parent of one, or a path outside the listed modules and the prose", [
        p for p in pruned
        if any(covers(r, p) or r.startswith(p + "/") for r in lane["reads"]) or not (any((p + "/").startswith(x) for x, _ in lane_prefixes(table, lane)) or table["prose_re"].match(p) or p == "docs/research")
    ], [])
    expect("prune prints nothing for a lane without `prune = true`", prune_list(table, "int", tree), [])
    expect("prune skips a prefix that is not on disk", prune_list(table, "e2e", lambda d: FAKE_TREE.get(d) if d != "crates/term" else None),
           ["crates/code-server", "crates/code-cli", "plugins/code", *documents, "docs/tokens.md", *others])
    expect("a read that is a whole prefix leaves it alone", prune_list(
        table_with(lambda raw: raw["lane"]["unit"].update(reads=["plugins/code/"])), "unit", tree),
        ["crates/code-server", "crates/code-cli", *documents, "docs/tokens.md", *others])
    expect("a read inside a prose directory keeps it", prune_list(
        table_with(lambda raw: raw["lane"]["unit"].update(reads=["docs/research/plan.html", "plugins/"])), "unit", tree),
        ["crates/code-server", "crates/code-cli", "README.md", "docs/tokens.md", "docs/web.md"])

    # guard 1
    problems("the embedded table is clean", ownership_problems(table), ())
    problems("nested prefixes", ownership_problems(table_with(lambda raw: raw["module"].update(crates=["crates/"]))),
             ["`crates/code-server/` (code) and `crates/` (crates) overlap", "`crates/code-cli/` (code) and `crates/` (crates) overlap",
              "`crates/term/` (term) and `crates/` (crates) overlap"])
    problems("one prefix in two modules", ownership_problems(table_with(lambda raw: raw["module"].update(spa=["web/"]))),
             ["`web/` (web) and `web/` (spa) overlap", "root `web/src/` and module `spa`"][:1])
    problems("unknown module in unaffected_by", ownership_problems(table_with(lambda raw: raw["lane"]["e2e"]["unaffected_by"].append("ghost"))),
             ["lane `e2e`: `unaffected_by` names `ghost`"])
    problems("reads outside the listed modules", ownership_problems(table_with(lambda raw: raw["lane"]["unit"]["reads"].append("crates/term/golden/"))),
             ["lane `unit`: `reads` entry `crates/term/golden/` is under no module the lane lists"])
    problems("reads in no module at all", ownership_problems(table_with(lambda raw: raw["lane"]["unit"]["reads"].append("schemas/a.json"))),
             ["`reads` entry `schemas/a.json`"])
    problems("reads may name prose, or a directory above it", ownership_problems(
        table_with(lambda raw: raw["lane"]["int"].update(reads=["docs/web.md", "plugins/"]))), ())
    problems("a root inside a claimed module", ownership_problems(table_with(lambda raw: raw["lane"]["int"]["roots"].append("web/src/"))),
             ["lane `int`: root `web/src/` and module `web`"])
    shape("misspelt lane key", "unknown key `read`", lambda raw: raw["lane"]["unit"].update(read=["x"]))
    shape("prefix without a trailing slash", "must end with `/`", lambda raw: raw["module"].update(term=["crates/term"]))
    shape("prefix that climbs", "not a repo-relative path", lambda raw: raw["module"].update(term=["crates/../term/"]))
    shape("shared name with a directory", "must not contain `/`", lambda raw: raw["shared"].update(names=["web/package.json"]))
    shape("no shared table", "[shared] must hold exactly `names`", lambda raw: raw.pop("shared"))
    shape("no prose table", "[prose] must hold exactly `paths`", lambda raw: raw.pop("prose"))
    shape("an empty prose class", "would match every path", lambda raw: raw["prose"].update(paths=[]))
    shape("a prose pattern anchored nowhere", "first segment is literal", lambda raw: raw["prose"].update(paths=["*/README.md"]))
    shape("a prose pattern with **", "`**` does not exist", lambda raw: raw["prose"].update(paths=["docs/**/a.md"]))
    shape("lane without unaffected_by", "no `unaffected_by`", lambda raw: raw["lane"]["e2e"].pop("unaffected_by"))
    shape("packages without link", "`packages` needs `link", lambda raw: raw["lane"]["e2e"].pop("link"))
    shape("unknown link", "`packages` needs `link", lambda raw: raw["lane"]["e2e"].update(link="dev"))
    shape("lane id that is not a shell word", "must match", lambda raw: raw["lane"].update({"e2e shard": {"unaffected_by": []}}))

    def ignoring(lname, **entry):
        return lambda raw: raw["lane"][lname].update(ignore=[entry])

    shape("ignore without a kind", "needs `file`, `path` and `kind`", ignoring("e2e", file="a.ts", path="web/", reason="text"))
    shape("ignore with an unknown kind", "`kind` must be one of", ignoring("e2e", file="a.rs", path="web/", kind="test", reason="r"))
    shape("text without a reason", "needs a `reason`", ignoring("e2e", file="a.ts", path="web/", kind="text"))
    shape("cfg-test outside Rust", "is for Rust sources", ignoring("e2e", file="a.ts", path="web/", kind="cfg-test"))
    shape("runtime in a lane that does not prune", "needs `prune = true`", ignoring("int", file="a.rs", path="web/", kind="runtime", reason="r"))
    shape("runtime for a build script", "cannot cover a build script", ignoring("e2e", file="crates/core/build.rs", path="web/", kind="runtime", reason="r"))

    # guard 2
    crates = workspace_crates(FAKE_PACKAGES, "/r")
    expect("workspace path dependencies only", crates["server"], ("crates/server/", [("core", None), ("term", "dev")], None))
    expect("the build script of a crate", crates["core"][2], "crates/core/build.rs")
    expect("a prebuilt binary does not link a dev-dependency", sorted(linked_crates(crates, ["server"], LINK_KINDS["normal"])), ["core", "server"])
    expect("a test build does", sorted(linked_crates(crates, ["server"], LINK_KINDS["all"])), ["core", "server", "term"])

    def e2e_roots(*roots):
        return lambda raw: raw["lane"]["e2e"].update(roots=["tests/e2e/", "crates/server/src/", *roots])

    problems("the fake graph is clean", graph_problems(table, crates), ())
    problems("a linked crate outside the roots", graph_problems(table_with(e2e_roots()), crates),
             ["links `core` (server -> core) but `crates/core/src/` is under none", "but `crates/core/build.rs` is under none"])
    problems("src/ alone leaves the build script unscanned", graph_problems(table_with(e2e_roots("crates/core/src/")), crates),
             ["links `core` (server -> core) but `crates/core/build.rs` is under none"])
    problems("the build script as a root of its own", graph_problems(table_with(e2e_roots("crates/core/src/", "crates/core/build.rs")), crates), ())
    problems("link = all reaches the dev-dependency the lane claims", graph_problems(
        table_with(lambda raw: raw["lane"]["e2e"].update(link="all")), crates),
        ["unaffected by module `term`, but it links `term` (crates/term/): server -> term (dev)", "`crates/term/src/` is under none"])
    problems("a package inside a claimed module", graph_problems(
        table_with(lambda raw: raw["lane"]["e2e"]["packages"].append("code-server")), crates),
        ["unaffected by module `code`, but it links `code-server`", "`crates/code-server/src/` is under none"])
    problems("unknown package", graph_problems(table_with(lambda raw: raw["lane"]["int"].update(packages=["tmux"])), crates),
             ["`packages` names `tmux`"])

    # guard 3
    on_disk = {"crates/term/tests/golden/req.json", "crates/code-cli/src/inbox.rs", "crates/term/golden", "crates/term/src", "crates/term",
               "web/src/x.json"}

    tops, homes = module_homes([p for group in table["modules"].values() for p in group])

    def scan(label, file, line, want, lname="e2e"):
        named = file_paths(file, line, tops, homes, on_disk.__contains__)
        expect(label, sorted({path for _, path, _ in lane_hits(named, lane_prefixes(table, table["lanes"][lname]))}), want)

    scan("repo-relative literal", "tests/e2e/a.spec.ts", 'readFileSync("crates/term/src/wire.rs")', ["crates/term/src/wire.rs"])
    scan("climb from the file", "tests/e2e/fixtures/a.ts", 'new URL("../../../crates/term/golden/", import.meta.url)', ["crates/term/golden"])
    scan("sibling crate from the manifest dir", "crates/server/src/terminal/wire.rs",
         'include_str!("../../../term/tests/golden/req.json")', ["crates/term/tests/golden/req.json"])
    scan("sibling crate without a climb", "crates/server/src/a.rs", 'crates_dir().join("code-cli/src/inbox.rs")', ["crates/code-cli/src/inbox.rs"])
    scan("behind a shell variable", "tests/e2e/run.sh", 'cat "$ROOT/plugins/code/hooks/pre.ts"', ["plugins/code/hooks/pre.ts"])
    scan("inside a url or a ref", "tests/e2e/a.spec.ts", 'refs: ["path:crates/code-server/src/store.rs:141"]', ["crates/code-server/src/store.rs"])
    scan("segments joined on one line", "tests/e2e/a.spec.ts", 'resolve(__dirname, "..", "..", "crates", "term", "tap")', ["crates/term/tap"])
    scan("chained joins", "crates/server/src/a.rs", 'manifest.join("..").join("term").join("src")', ["crates/term/src"])
    scan("a join chain the formatter split over lines", "crates/server/src/a.rs",
         'fn golden() -> PathBuf {\n    PathBuf::from(env!("CARGO_MANIFEST_DIR"))\n        .join("..")\n        .join("term")\n        .join("golden")\n}',
         ["crates/term/golden"])
    scan("arguments one per line", "tests/e2e/a.spec.ts", 'const TAP = resolve(\n  REPO_ROOT,\n  "crates",\n  "term",\n  "tap",\n);', ["crates/term/tap"])
    scan("words one per line are not a path", "tests/e2e/a.spec.ts", 'const VIEWERS = [\n  "crates",\n  "term",\n];', [])
    scan("a pathlib chain", "tests/e2e/gen.py", 'HOOKS = ROOT / "plugins" / "code" / "hooks"', ["plugins/code/hooks"])
    scan("str.join is not a path", "tests/e2e/gen.py", 'print(", ".join(names), "plugins".join(x))', [])
    scan("one name joined to the repository root", "crates/term/tests/a.rs", 'let spa = repo_root().join("web");', ["web"], "int")
    scan("one name joined to the root, pathlib", "crates/term/tools/gen.py", 'SPA = REPO_ROOT / "web"', ["web"], "int")
    scan("one name joined to anything else", "crates/term/tests/a.rs", 'let out = tmp.path().join("web");', [], "int")
    scan("a directory above a module, joined to the root", "crates/server/src/a.rs", 'read_dir(repo_root().join("plugins"))', ["plugins"])
    scan("a glob over every crate", "tests/e2e/run.sh", 'for d in "$ROOT"/crates/*/src; do', ["crates/*/src"])
    scan("a directory above a claimed module", "tests/e2e/a.spec.ts", 'readdirSync(join(root, "plugins/"))', ["plugins"])
    scan("a spelled path that is not on disk", "tests/e2e/a.spec.ts", 'serve(join(root, "plugins/code/dist/"))', ["plugins/code/dist"])
    scan("a guess that is not on disk", "crates/server/src/ws.rs", 'const HELLO: &str = r#"{"proto":"term/1"}"#;', [])
    scan("one name is a word, not a path", "tests/e2e/a.spec.ts", 'expect(p).toMatch(/^\\/run\\/term\\/s\\//)', [])
    scan("a list of words is not a path", "crates/server/src/a.rs", 'assert_eq!(viewers, vec!["crates", "term"]);', [])
    scan("a variable is not a segment", "crates/server/tests/run.sh", 'ROOT="$(cd "$HERE/.." && pwd)"', [])
    scan("a module the lane does not claim", "tests/e2e/a.spec.ts", 'readFileSync("../../web/dist/index.html")', [])
    scan("the same module under another lane", "crates/term/tests/a.rs", 'include_str!("../../../web/src/x.json")', ["web/src/x.json"], "int")
    scan("a comment line", "tests/e2e/a.spec.ts", '  // see crates/term/src/wire.rs', [])
    scan("a block comment line", "tests/e2e/a.spec.ts", '   * reads crates/term/src/wire.rs', [])
    scan("a dereference is not a comment", "crates/server/src/a.rs", '*slot = root.join("crates/term/src/wire.rs");', ["crates/term/src/wire.rs"])
    scan("an npm script", "tests/e2e/package.json", '    "gen": "node ../../plugins/code/hooks/gen.mjs",', ["plugins/code/hooks/gen.mjs"])
    scan("a shell comment line", "tests/e2e/run.sh", '# cat crates/term/src/wire.rs', [])
    scan("a bare climb names nothing", "crates/server/src/a.rs", 'manifest.join("../..")', [])
    scan("an import inside the lane's own tree", "tests/e2e/a.spec.ts", 'import { x } from "./fixtures/term";', [])

    def readers(label, want, edit=None, files=None, exists=lambda path: True):
        files = files or {"web/src/theme.test.ts": 'const a = read("../../crates/code-server/themes/registry.json");\n'
                                                   'const b = "see crates/code-cli/README.md";\n'}
        got = reader_problems(table_with(edit), files.__getitem__, lambda roots: sorted(f for f in files if f.startswith(tuple(roots))),
                              exists, prose_paths(table["prose"], tree))
        problems(label, got, want)

    note = {"file": "web/src/theme.test.ts", "path": "crates/code-cli/README.md", "kind": "text", "reason": "an error string, never opened"}
    readers("a hit covered by reads, another one not", ["web/src/theme.test.ts:2: names `crates/code-cli/README.md` (module `code`), which lane `unit`"])
    readers("an ignore entry covers the other", (), lambda raw: raw["lane"]["unit"].update(ignore=[note]))
    readers("an ignore entry for another file does not", ["web/src/theme.test.ts:2", "matches nothing the scan finds"],
            lambda raw: raw["lane"]["unit"].update(ignore=[dict(note, file="web/src/other.test.ts")]))
    readers("an ignore entry that no longer matches", ["`crates/code-cli/gone.md` matches nothing"],
            lambda raw: raw["lane"]["unit"].update(ignore=[note, dict(note, path="crates/code-cli/gone.md")]))
    readers("dropping the read uncovers it", ["web/src/theme.test.ts:1: names `crates/code-server/themes/registry.json`", "web/src/theme.test.ts:2"],
            lambda raw: raw["lane"]["unit"].update(reads=["plugins/code/hooks/"]))
    readers("a file outside the roots is not scanned", (), files={"scripts/x.sh": "cat crates/code-cli/src/a.rs\n"})

    # guard 3: prose
    def cites(label, want, line, file="tests/e2e/a.spec.ts", edit=None):
        readers(label, want, edit, {file: line + "\n"}, lambda path: path not in ("docs/beta.md", "docs/fixture"))

    cites("a new reader of a document", ["a.spec.ts:1: names `docs/web.md` (prose), which lane `e2e` claims not to read"], 'readFileSync("../../docs/web.md")')
    cites("a document behind a root variable", ["names `docs/web.md`"], 'cat "$ROOT/docs/web.md"', "tests/e2e/run.sh")
    cites("a document joined by segments", ["names `docs/web.md`"], 'repo_root().join("docs").join("web.md")', "crates/server/src/a.rs")
    cites("a document in no module, under a pattern with two stars", ["names `plugins/other/skills/verify/SKILL.md`"],
          'const S: &str = include_str!("../../../plugins/other/skills/verify/SKILL.md");', "crates/server/src/a.rs")
    cites("a file inside a prose directory", ["names `docs/research/plan.html`"], 'readFileSync("../../docs/research/plan.html")')
    cites("a document the lane lists", (), 'readFileSync("../../docs/tokens.md")', "web/src/a.test.ts")
    cites("a document that does not exist is fixture data", (), 'write("docs/beta.md")')
    cites("a file beside the class", (), 'readFileSync("../../docs/setup.html")')
    cites("a walk of a directory with documents in it", ["names `docs` (prose)"], 'std::fs::read_dir(repo_root().join("docs"))', "crates/server/src/a.rs")
    cites("a glob over the documents", ["names `docs/*.md` (prose)"], 'for f in "$ROOT"/docs/*.md; do', "tests/e2e/run.sh")
    cites("a url segment is no directory", (), 'request.get(`${BASE}/api/kb/x/docs/${id}`)')
    cites("a readme joined to the root", ["names `README.md` (prose)"], 'read(repo_root().join("README.md"))', "crates/server/src/a.rs")
    cites("a readme reached by a climb", ["names `README.md` (prose)"], 'include_str!("../../../README.md")', "crates/server/src/a.rs")
    cites("somebody else's readme", (), 'open("/work/demo/README.md")')
    cites("a comment line", (), '// see docs/web.md')
    listed = {"file": "crates/server/src/a.rs", "path": "docs/web.md", "kind": "text", "reason": "an advice string"}
    cites("an advice string, recorded as text", (), 'const HINT: &str = "see docs/web.md";', "crates/server/src/a.rs", ignoring("e2e", **listed))
    cites("a read is not text", ["records as `text`, but the statement is an include or a path call"],
          'const DOC: &str = include_str!("../../../docs/web.md");', "crates/server/src/a.rs", ignoring("e2e", **listed))

    # guard 3: an ignore entry is held to its kind
    golden = 'include_str!("../../term/tests/golden/req.json")'
    shipped = f"pub const SHIPPED: &str = {golden};\n"
    tests = f"#[cfg(test)]\nmod tests {{\n    const GOLDEN: &str = {golden};\n}}\n"
    wire = "crates/server/src/wire.rs"

    def kinds(label, want, files, **entry):
        entry = {"file": wire, "path": "crates/term/tests/golden/", **entry}
        readers(label, want, ignoring("e2e", **entry), files)

    kinds("cfg-test: an include inside the test module", (), {wire: "pub fn live() {}\n\n" + tests}, kind="cfg-test")
    kinds("cfg-test: the same include in shipped code", ["wire.rs:1: names `crates/term/tests/golden/req.json`, which [[lane.e2e.ignore]] records as `cfg-test`, but the line is not inside"],
          {wire: shipped}, kind="cfg-test")
    kinds("cfg-test: a shipped include added beside the test one", ["wire.rs:1: names"], {wire: shipped + "\n" + tests}, kind="cfg-test")
    kinds("cfg-test: a shipped include after the test module", ["wire.rs:6: names"], {wire: tests + "\n" + shipped}, kind="cfg-test")
    kinds("cfg-test: a test module one level down does not count", ["wire.rs:4: names"],
          {wire: "mod inner {\n    #[cfg(test)]\n    mod tests {\n        const G: &str = " + golden + ";\n    }\n}\n"}, kind="cfg-test")
    plan, plan_tests = "crates/server/src/plan.rs", "crates/server/src/plan_tests.rs"
    outline = {plan_tests: f"const GOLDEN: &str = {golden};\n"}
    kinds("cfg-test: an out-of-line test module", (), {plan: '#[cfg(test)]\n#[path = "plan_tests.rs"]\nmod tests;\n', **outline},
          kind="cfg-test", file=plan_tests)
    kinds("cfg-test: an out-of-line module by its name", (), {plan: "#[cfg(test)]\nmod plan_tests;\n",
                                                              "crates/server/src/plan/plan_tests.rs": outline[plan_tests]},
          kind="cfg-test", file="crates/server/src/plan/plan_tests.rs")
    kinds("cfg-test: the same file as an ordinary module", ["plan_tests.rs:1: names"], {plan: '#[path = "plan_tests.rs"]\nmod tests;\n', **outline},
          kind="cfg-test", file=plan_tests)
    hint = {wire: 'const HINT: &str = "see crates/term/tests/golden/README.md";\n'}
    kinds("text: a string nobody opens", (), hint, kind="text", reason="an advice string")
    kinds("text: an include is not text", ["records as `text`, but the statement is an include or a path call"], {wire: shipped}, kind="text", reason="r")
    kinds("text: nor is one whose path is on the next line", ["wire.rs:2: names"],
          {wire: 'const G: &str = include_str!(\n    "../../term/tests/golden/req.json"\n);\n'}, kind="text", reason="r")
    kinds("text: nor a path join", ["records as `text`"], {wire: 'let dir = root.join("crates/term/tests/golden");\n'}, kind="text", reason="r")
    kinds("text: the arm before it is another statement", (),
          {wire: 'match hooks {\n    Some(dir) => dir.join(NAME).display().to_string(),\n    None => "see crates/term/tests/golden/README.md".into(),\n}\n'},
          kind="text", reason="an advice string")
    kinds("runtime: a directory the program looks for", (), {wire: 'let dir = root.join("crates/term/tests/golden");\n'}, kind="runtime", reason="r")
    kinds("runtime: an include is compiled in", ["records as `runtime`, but an include macro"], {wire: shipped}, kind="runtime", reason="r")
    kinds("text outside Rust needs only its reason", (), {"tests/e2e/a.spec.ts": 'const ref = join(root, "crates/term/tests/golden/x.json");\n'},
          kind="text", reason="r", file="tests/e2e/a.spec.ts")

    def items(label, source, want):
        expect(label, cfg_test_items(source)[0], want)

    items("braces in strings, chars and comments are not structure",
          "fn a<'a>(x: &'a str) -> char { '{' }\n#[cfg(test)]\nmod tests {\n    fn s() -> &'static str { \"}\" }\n    // }\n    /* } */\n}\nfn after() {}\n", [(2, 7)])
    items("a raw string", '#[cfg(test)]\nconst A: &str = r#"}"; "#;\nfn after() {}\n', [(1, 2)])
    items("an item that ends at its semicolon", "#[cfg(test)]\nconst A: [u8; 2] = [1, 2];\nconst B: u8 = 0;\n", [(1, 2)])
    items("cfg(all(test, ..)) is test code", "#[cfg(all(test, unix))]\nmod tests {\n}\n", [(1, 3)])
    items("cfg(any(test, ..)) and cfg(not(test)) are not", "#[cfg(any(test, unix))]\nmod a {\n}\n#[cfg(not(test))]\nmod b {\n}\n", [])
    items("an inner attribute covers the file", "#![cfg(test)]\nfn a() {}\nfn b() {}\n", [(1, 4)])
    items("two test items", "#[cfg(test)]\nuse a::{b, c};\nfn live() {}\n#[cfg(test)]\n#[allow(dead_code)]\nfn helper() {\n}\n", [(1, 2), (4, 7)])

    # guard 4
    yml = FAKE_WORKFLOW
    problems("every lane asked for and pruned", workflow_problems(table, yml), ())
    problems("a lane ci.yml never asks for", workflow_problems(table, yml.replace("      - run: scripts/ci/impact.py verdict int\n", "")),
             ["lane `int` is never asked for"])
    problems("a commented-out call does not count", workflow_problems(table, yml.replace("      - run: scripts/ci/impact.py verdict int", "      # scripts/ci/impact.py verdict int")),
             ["lane `int` is never asked for"])
    problems("ci.yml asks for an unknown lane", workflow_problems(table, yml + "      - run: scripts/ci/impact.py verdict e2e-shard\n"),
             ["ci.yml:10: `impact.py verdict e2e-shard` names no lane"])
    problems("an option before the lane id", workflow_problems(table, yml.replace("verdict e2e --output-key e2e", "verdict --output-key e2e e2e")),
             ["`impact.py verdict --output-key` names no lane", "lane `e2e` is never asked for"])
    problems("prune of a lane that does not prune", workflow_problems(table, yml + "      - run: scripts/ci/impact.py prune int\n"),
             ["`impact.py prune int` prints nothing"])
    problems("a prune lane nobody prunes", workflow_problems(table, yml.replace("prune unit", "skip-message unit")),
             ["lane `unit` has `prune = true`, but no ci.yml step"])
    problems("skip-message of an unknown lane", workflow_problems(table, yml.replace("skip-message int", "skip-message nope")),
             ["`impact.py skip-message nope` names no lane"])

    try:
        cli_cases(expect)
    except (OSError, subprocess.CalledProcessError) as exc:
        failures.append(f"the command-line cases need git and a writable temporary directory: {exc}"
                        + (f": {exc.stderr.strip()}" if getattr(exc, "stderr", None) else ""))

    for f in failures:
        print(f"SELFTEST FAIL: {f}", file=sys.stderr)
    if failures:
        return 1
    print(f"impact self-test: {ran} cases ok")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, usage=USAGE[7:])
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--output-key", default=None)
    ap.add_argument("--names-file", default=None)
    ap.add_argument("--skip-workflow", action="store_true")
    ap.add_argument("words", nargs="*", metavar="COMMAND")
    a = ap.parse_intermixed_args(argv)
    if a.self_test and not a.words:
        return self_test()
    root = os.path.abspath(a.root)
    cmd, rest = (a.words[0], a.words[1:]) if a.words else (None, [])
    arity = {"verdict": 1, "skip-message": 1, "prune": 1, "lanes": 0, "prose-regex": 0, "check": 0}
    if (a.self_test or arity.get(cmd) != len(rest) or (cmd != "verdict" and (a.output_key is not None or a.names_file is not None))
            or (cmd != "check" and a.skip_workflow)):
        die(USAGE)
    if cmd == "verdict":
        return cmd_verdict(root, rest[0], a.output_key or "run", a.names_file)
    if cmd == "check":
        return cmd_check(root, a.skip_workflow)
    table = load_table(root)
    if cmd == "lanes":
        print("\n".join(table["lanes"]))
        return 0
    if cmd == "prose-regex":
        print(prose_ere(table["prose"]))
        return 0
    pick_lane(table, rest[0])
    if cmd == "skip-message":
        print(skip_message(table, rest[0]))
        return 0
    return cmd_prune(root, rest[0])


if __name__ == "__main__":
    sys.exit(main())
