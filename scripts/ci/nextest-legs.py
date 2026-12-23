#!/usr/bin/env python3
"""Split a nextest lane of ci.yml into matrix legs without losing a test.

Compiling, not running, is the wall of the nextest lanes (workspace-test on a
4-vCPU hosted runner: 994 s of build for 503 s of tests), so each lane runs as
several matrix legs and every leg builds only its own test binaries. Two
properties make that safe, and this script is what holds them:

  * ONE feature resolution. Cargo resolves features from the PACKAGE selection;
    the target filters `--lib`, `--bins` and `--test NAME` never change it. A
    leg therefore keeps the lane's literal selection on its cargo line and gets
    only target flags from here, so all legs share one dependency build and one
    cache family.
  * NO silently skipped test. Legs are not hand-written target lists. Each
    lane has exactly one `rest` leg that takes every tests/ target no other leg
    claims, exactly one leg with `--lib` and one with `--bins`; a new test file
    lands in `rest` (or in its package's leg) with no edit anywhere. `check`
    proves the legs partition the lane's targets and that ci.yml's matrix lists
    the very same legs.

The split is data: ci/nextest-legs.toml (its header explains the keys).

Usage (stdout carries only the answer; problems go to stderr, exit 1):
  nextest-legs.py legs <lane>         leg names, one per line, toml order
  nextest-legs.py args <lane> <leg>   ONE line of cargo target flags for the leg:
                                      `--lib` and/or `--bins`, then `--test NAME` sorted
  nextest-legs.py table [<lane>]      lane, leg, package, kind, target
  nextest-legs.py check               every lane partitions cleanly and matches ci.yml
  nextest-legs.py --self-test         the partition rules against embedded metadata
  --root DIR                          tree to read (default: the one holding this script)

`legs` and `--self-test` need no cargo: the witness jobs count legs before any
toolchain is installed. `args`, `table` and `check` read `cargo metadata
--locked --no-deps`, which builds nothing.
Stdlib only (python >= 3.11 for tomllib).
"""
import argparse
import copy
import json
import os
import re
import shutil
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover
    sys.exit("nextest-legs.py needs python >= 3.11 (tomllib)")

CONFIG = "ci/nextest-legs.toml"
USAGE = "usage: nextest-legs.py [--root DIR] (legs <lane> | args <lane> <leg> | table [<lane>] | check | --self-test)"
LANE_KEYS = {"job", "selection", "leg"}
LEG_KEYS = {"name", "lib", "bins", "rest", "test_packages", "tests"}
# `--lib` selects a package's library target whatever its crate type.
LIB_KINDS = {"lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"}
KIND_ORDER = {"lib": 0, "bin": 1, "test": 2}


class ConfigError(Exception):
    """ci/nextest-legs.toml has the wrong shape."""


def die(msg):
    print(f"nextest-legs: {msg}", file=sys.stderr)
    sys.exit(1)


def lanes_of(doc):
    """{lane: {job, selection, legs: [{name, lib, bins, rest, test_packages, tests}]}}.

    Shape only. An unknown key is an error rather than ignored: a misspelt
    `test_packages` would claim nothing and quietly move its tests to `rest`.
    """
    lanes = doc.get("lane")
    if not isinstance(lanes, dict) or not lanes:
        raise ConfigError("no [lane.<name>] table")
    out = {}
    for lname, lane in lanes.items():
        where = f"lane `{lname}`"
        if not isinstance(lane, dict):
            raise ConfigError(f"{where} is not a table")
        for key in sorted(set(lane) - LANE_KEYS):
            raise ConfigError(f"{where}: unknown key `{key}`")
        for key in ("job", "selection"):
            if not isinstance(lane.get(key), str) or not lane[key].strip():
                raise ConfigError(f"{where}: `{key}` must be a non-empty string")
        raw = lane.get("leg")
        if not isinstance(raw, list) or not raw:
            raise ConfigError(f"{where}: no [[lane.{lname}.leg]] entries")
        legs = []
        for i, leg in enumerate(raw, 1):
            if not isinstance(leg, dict) or not isinstance(leg.get("name"), str):
                raise ConfigError(f"{where}: leg #{i} has no `name`")
            name = leg["name"]
            # the name becomes a matrix value, an artifact name and a shell word
            if not re.fullmatch(r"[A-Za-z0-9_-]+", name):
                raise ConfigError(f"{where}: leg name {name!r} must match [A-Za-z0-9_-]+")
            if any(name == seen["name"] for seen in legs):
                raise ConfigError(f"{where}: two legs are named `{name}`")
            for key in sorted(set(leg) - LEG_KEYS):
                raise ConfigError(f"{where}: leg `{name}`: unknown key `{key}`")
            norm = {"name": name}
            for key in ("lib", "bins", "rest"):
                norm[key] = leg.get(key, False)
                if not isinstance(norm[key], bool):
                    raise ConfigError(f"{where}: leg `{name}`: `{key}` must be true or false")
            for key in ("test_packages", "tests"):
                norm[key] = leg.get(key, [])
                if not isinstance(norm[key], list) or not all(isinstance(x, str) for x in norm[key]):
                    raise ConfigError(f"{where}: leg `{name}`: `{key}` must be a list of strings")
            legs.append(norm)
        out[lname] = {"job": lane["job"], "selection": lane["selection"], "legs": legs}
    return out


def load_lanes(root):
    path = os.path.join(root, CONFIG)
    try:
        with open(path, "rb") as fh:
            return lanes_of(tomllib.load(fh))
    except FileNotFoundError:
        die(f"{CONFIG} not found under {root}")
    except tomllib.TOMLDecodeError as exc:
        die(f"{CONFIG} is not valid TOML ({exc})")
    except ConfigError as exc:
        die(f"{CONFIG}: {exc}")


def flag_problems(lname, lane):
    """The cargo-free rules: `rest`, `lib` and `bins` each sit on exactly one leg."""
    why = {
        "rest": "it is the leg that catches every test target nobody listed",
        "lib": "on two legs the library unit tests run twice, on none they never run",
        "bins": "on two legs the binary unit tests run twice, on none they never run",
    }
    out = []
    for key in ("rest", "lib", "bins"):
        have = [leg["name"] for leg in lane["legs"] if leg[key]]
        if len(have) != 1:
            out.append(f"lane `{lname}`: `{key} = true` must be on exactly one leg, found {len(have)} "
                       f"({', '.join(have) or 'none'}): {why[key]}")
    return out


def selected_packages(selection, members, bad):
    """The workspace members a cargo package selection picks, in `members` order.

    Understands what the lanes use: `--workspace` with `--exclude X`, or a
    list of `-p X`. Anything else is reported through `bad`, never guessed.
    """
    toks = selection.split()
    whole, picked, excluded = False, [], []
    i = 0
    while i < len(toks):
        tok = toks[i]
        if tok == "--workspace":
            whole = True
        elif tok in ("-p", "--package", "--exclude"):
            i += 1
            if i == len(toks):
                bad(f"selection ends after `{tok}`")
                break
            (excluded if tok == "--exclude" else picked).append(toks[i])
        else:
            bad(f"selection token `{tok}` is not `--workspace`, `--exclude X` or `-p X`")
        i += 1
    for name in picked + excluded:
        if name not in members:
            bad(f"selection names `{name}`, which is not a workspace member")
    if whole and picked:
        bad("selection mixes `--workspace` and `-p`")
    if excluded and not whole:
        bad("selection uses `--exclude` without `--workspace`")
    names = [m for m in members if (m not in excluded if whole else m in picked)]
    if not names:
        bad("selection selects no package")
    return names


def partition(lname, lane, packages):
    """({leg: [(kind, package, target)]}, problems) for one lane.

    `packages` is cargo metadata's `packages` list (workspace members only,
    i.e. `--no-deps`). kind is lib | bin | test. The legs dict is empty when
    the lane's shape is wrong, so nobody builds flags from half a partition.
    """
    problems = []

    def bad(msg):
        problems.append(f"lane `{lname}`: {msg}")

    members = {p["name"]: p for p in packages}
    names = selected_packages(lane["selection"], list(members), bad)
    problems += flag_problems(lname, lane)
    if problems:
        return {}, problems

    libs, bins, tests = [], [], []
    for pkg in names:
        for target in members[pkg]["targets"]:
            kinds, tname = set(target["kind"]), target["name"]
            if "test" in kinds:
                tests.append((pkg, tname))
            elif not target.get("test"):
                continue  # benches, examples, build scripts: cargo test does not run them
            elif kinds & LIB_KINDS:
                libs.append((pkg, tname))
            elif "bin" in kinds:
                bins.append((pkg, tname))
            else:
                bad(f"{'/'.join(sorted(kinds))} target `{pkg}/{tname}` has `test = true`, "
                    "but a leg can only select --lib, --bins and --test targets")

    owner = {}
    for leg in lane["legs"]:
        claimed = set()
        for pkg in leg["test_packages"]:
            if pkg not in names:
                bad(f"leg `{leg['name']}`: `test_packages` names `{pkg}`, which is not a package of the lane")
            claimed.update(t for t in tests if t[0] == pkg)
        for tname in leg["tests"]:
            hits = [t for t in tests if t[1] == tname]
            if not hits:
                bad(f"leg `{leg['name']}`: `tests` names `{tname}`, which is not a test target of the lane (renamed or deleted?)")
            claimed.update(hits)
        for t in sorted(claimed):
            if t in owner:
                bad(f"test target `{t[0]}/{t[1]}` is claimed by legs `{owner[t]}` and `{leg['name']}`")
            else:
                owner[t] = leg["name"]
    rest = next(leg["name"] for leg in lane["legs"] if leg["rest"])
    for t in tests:
        owner.setdefault(t, rest)

    # cargo matches `--test NAME` in every selected package, so one name must
    # not be split between legs: both legs would build and run both targets.
    by_name = {}
    for (pkg, tname), leg in owner.items():
        by_name.setdefault(tname, {}).setdefault(leg, []).append(pkg)
    for tname, where in sorted(by_name.items()):
        if len(where) > 1:
            spread = ", ".join(f"{pkg}/{tname} (leg `{leg}`)" for leg, pkgs in where.items() for pkg in pkgs)
            bad(f"`--test {tname}` matches targets of two legs: {spread}; list it under one leg's `tests`")

    legs = {}
    for leg in lane["legs"]:
        got = [("lib", *t) for t in libs if leg["lib"]] + [("bin", *t) for t in bins if leg["bins"]]
        got += sorted(("test", *t) for t, who in owner.items() if who == leg["name"])
        if not got:
            bad(f"leg `{leg['name']}` selects no target (with no target flag cargo would build and run the whole lane)")
        legs[leg["name"]] = got
    return legs, problems


def leg_args(leg, targets):
    """The cargo target flags of one leg: `--lib`/`--bins` first, then `--test NAME` sorted."""
    flags = []
    if leg["lib"]:
        flags.append("--lib")
    if leg["bins"]:
        flags.append("--bins")
    for tname in sorted({name for kind, _, name in targets if kind == "test"}):
        flags += ["--test", tname]
    return flags


def cargo_packages(root):
    # rustup installs into ~/.cargo/bin, which non-login shells often lack on PATH
    cargo = os.environ.get("CARGO") or shutil.which("cargo") or os.path.expanduser("~/.cargo/bin/cargo")
    cmd = [cargo, "metadata", "--locked", "--no-deps", "--format-version", "1"]
    try:
        res = subprocess.run(cmd, cwd=root, capture_output=True, text=True)
    except FileNotFoundError:
        die("cargo not found (only `legs` and --self-test work without it)")
    if res.returncode != 0:
        die(f"`{' '.join(cmd)}` failed ({res.returncode}):\n{res.stderr[-2000:]}")
    return json.loads(res.stdout)["packages"]


def pick_lane(lanes, lname):
    if lname not in lanes:
        die(f"no lane `{lname}` in {CONFIG} (lanes: {', '.join(lanes)})")
    return lanes[lname]


def report(problems):
    for p in problems:
        print(f"nextest-legs: {p}", file=sys.stderr)
    return 1 if problems else 0


def cmd_legs(root, lname):
    lane = pick_lane(load_lanes(root), lname)
    if report(flag_problems(lname, lane)):
        return 1
    print("\n".join(leg["name"] for leg in lane["legs"]))
    return 0


def cmd_args(root, lname, legname):
    lane = pick_lane(load_lanes(root), lname)
    leg = next((x for x in lane["legs"] if x["name"] == legname), None)
    if leg is None:
        die(f"lane `{lname}` has no leg `{legname}` (legs: {', '.join(x['name'] for x in lane['legs'])})")
    legs, problems = partition(lname, lane, cargo_packages(root))
    if report(problems):
        return 1
    print(" ".join(leg_args(leg, legs[legname])))
    return 0


def cmd_table(root, only):
    lanes = load_lanes(root)
    if only is not None:
        lanes = {only: pick_lane(lanes, only)}
    packages = cargo_packages(root)
    rows, problems = [("lane", "leg", "package", "kind", "target")], []
    for lname, lane in lanes.items():
        legs, found = partition(lname, lane, packages)
        problems += found
        for legname, targets in legs.items():
            for kind, pkg, tname in sorted(targets, key=lambda t: (KIND_ORDER[t[0]], t[1], t[2])):
                rows.append((lname, legname, pkg, kind, tname))
    widths = [max(len(r[i]) for r in rows) for i in range(4)]
    for r in rows:
        print("  ".join(c.ljust(w) for c, w in zip(r, widths)) + "  " + r[4])
    return report(problems)


def cmd_check(root):
    lanes = load_lanes(root)
    packages = cargo_packages(root)
    problems, summary = [], []
    for lname, lane in lanes.items():
        legs, found = partition(lname, lane, packages)
        problems += found
        summary.append(f"{lname} " + " ".join(f"{n}={len(t)}" for n, t in legs.items()))
    # The workflow half (matrix == legs, literal selection, the `args` call) is
    # selfcheck.py's cargo-free check; calling it keeps the two from disagreeing.
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import selfcheck
    selfcheck.check_nextest_legs(root, problems)
    if report(problems):
        return 1
    print("nextest-legs: every test target is in exactly one leg and ci.yml's matrices match (targets per leg: "
          + "; ".join(summary) + "): ok")
    return 0


# --- self-test -------------------------------------------------------------

def _pkg(name, lib=False, bins=(), tests=(), extra=()):
    targets = [{"name": name, "kind": ["lib"], "test": True}] if lib else []
    targets += [{"name": b, "kind": ["bin"], "test": True} for b in bins]
    targets += [{"name": t, "kind": ["test"], "test": True} for t in tests]
    return {"name": name, "targets": targets + list(extra)}


FAKE_PACKAGES = [
    _pkg("core", lib=True, tests=["goldens", "ingest"], extra=[
        {"name": "perf", "kind": ["bench"], "test": False},
        {"name": "build-script-build", "kind": ["custom-build"], "test": False},
    ]),
    _pkg("server", lib=True, bins=["server"], tests=["memo", "e2e", "api"]),
    _pkg("cli", bins=["tool"], tests=["cli_http"]),
    _pkg("embedder", bins=["embedder"], tests=["embed"]),
]

FAKE_CONFIG = """
[lane.main]
job = "main-test"
selection = "--workspace --exclude embedder"
[[lane.main.leg]]
name = "unit"
lib = true
test_packages = ["core"]
[[lane.main.leg]]
name = "cli"
bins = true
test_packages = ["cli"]
[[lane.main.leg]]
name = "heavy"
tests = ["e2e"]
[[lane.main.leg]]
name = "rest"
rest = true
"""


def self_test():
    base = tomllib.loads(FAKE_CONFIG)
    failures = []
    ran = 0

    def lane_with(edit):
        raw = copy.deepcopy(base)
        if edit:
            edit(raw["lane"]["main"])
        return lanes_of(raw)["main"]

    def plus(pkg, *tests, extra=()):
        """FAKE_PACKAGES with more targets on one package."""
        out = copy.deepcopy(FAKE_PACKAGES)
        targets = next(p for p in out if p["name"] == pkg)["targets"]
        targets += [{"name": t, "kind": ["test"], "test": True} for t in tests]
        targets += list(extra)
        return out

    def case(label, want, edit=None, packages=FAKE_PACKAGES, flags=None):
        """`want`: one substring per expected problem, () for a clean partition.
        `flags`: {leg: expected `args` line}, compared when given."""
        nonlocal ran
        ran += 1
        lane = lane_with(edit)
        legs, problems = partition("main", lane, packages)
        if len(problems) != len(want) or not all(any(w in p for p in problems) for w in want):
            failures.append(f"{label}: want problems {list(want)}, got {problems}")
            return
        for legname, line in (flags or {}).items():
            got = " ".join(leg_args(next(x for x in lane["legs"] if x["name"] == legname), legs[legname]))
            if got != line:
                failures.append(f"{label}: leg `{legname}`: want `{line}`, got `{got}`")

    def shape(label, want, edit):
        nonlocal ran
        ran += 1
        try:
            lane_with(edit)
        except ConfigError as exc:
            if want not in str(exc):
                failures.append(f"{label}: want a config error with {want!r}, got {exc}")
        else:
            failures.append(f"{label}: the config was accepted")

    def leg(lane, name):
        return next(x for x in lane["leg"] if x["name"] == name)

    case("the partition", (), flags={
        "unit": "--lib --test goldens --test ingest",
        "cli": "--bins --test cli_http",
        "heavy": "--test e2e",
        "rest": "--test api --test memo",
    })
    # every test target of the lane is in exactly one leg; the excluded
    # package's and the bench are in none
    ran += 1
    legs, _ = partition("main", lane_with(None), FAKE_PACKAGES)
    placed = sorted(t for targets in legs.values() for t in targets)
    want = sorted([("lib", "core", "core"), ("lib", "server", "server"), ("bin", "server", "server"), ("bin", "cli", "tool"),
                   ("test", "core", "goldens"), ("test", "core", "ingest"), ("test", "server", "memo"),
                   ("test", "server", "e2e"), ("test", "server", "api"), ("test", "cli", "cli_http")])
    if placed != want:
        failures.append(f"the partition is not exactly the lane's targets: {placed}")

    case("a new unlisted test lands in rest", (), packages=plus("server", "brand_new"),
         flags={"rest": "--test api --test brand_new --test memo", "heavy": "--test e2e"})
    case("a new test of a claimed package lands in that package's leg", (), packages=plus("core", "brand_new"),
         flags={"unit": "--lib --test brand_new --test goldens --test ingest", "rest": "--test api --test memo"})
    case("unknown name in tests", ["`tests` names `gone`"], lambda lane: leg(lane, "heavy")["tests"].append("gone"))
    case("unknown package in test_packages", ["`test_packages` names `ghost`"],
         lambda lane: leg(lane, "cli")["test_packages"].append("ghost"))
    case("package outside the selection in test_packages", ["`test_packages` names `embedder`"],
         lambda lane: leg(lane, "cli")["test_packages"].append("embedder"))
    case("duplicate claim", ["`core/goldens` is claimed by legs `unit` and `heavy`"],
         lambda lane: leg(lane, "heavy")["tests"].append("goldens"))
    case("one test name in two packages straddling two legs", ["`--test memo` matches targets of two legs"],
         packages=plus("cli", "memo"))
    case("the same shared name under one leg's tests is fine", (),
         lambda lane: (leg(lane, "cli").update(test_packages=[], tests=["cli_http"]), leg(lane, "heavy")["tests"].append("memo")),
         packages=plus("cli", "memo"), flags={"heavy": "--test e2e --test memo", "rest": "--test api"})
    case("empty leg", ["leg `heavy` selects no target"], lambda lane: leg(lane, "heavy").update(tests=[]))
    case("empty rest leg", ["leg `rest` selects no target"], lambda lane: leg(lane, "heavy")["tests"].extend(["api", "memo"]))
    case("two rest legs", ["`rest = true` must be on exactly one leg, found 2"], lambda lane: leg(lane, "heavy").update(rest=True))
    case("no rest leg", ["`rest = true` must be on exactly one leg, found 0"], lambda lane: leg(lane, "rest").update(rest=False))
    case("lib claimed twice", ["`lib = true` must be on exactly one leg, found 2"], lambda lane: leg(lane, "cli").update(lib=True))
    case("lib never claimed", ["`lib = true` must be on exactly one leg, found 0"], lambda lane: leg(lane, "unit").update(lib=False))
    case("bins claimed twice", ["`bins = true` must be on exactly one leg, found 2"], lambda lane: leg(lane, "unit").update(bins=True))
    case("bins never claimed", ["`bins = true` must be on exactly one leg, found 0"], lambda lane: leg(lane, "cli").update(bins=False))
    case("an example with test = true has no leg flag", ["example target `core/demo` has `test = true`"],
         packages=plus("core", extra=[{"name": "demo", "kind": ["example"], "test": True}]))
    no_lib_tests = copy.deepcopy(FAKE_PACKAGES)
    for p in no_lib_tests:
        for t in p["targets"]:
            if t["kind"] == ["lib"]:
                t["test"] = False
    case("a lib with test = false is not a target", ["leg `unit` selects no target"],
         lambda lane: leg(lane, "unit").update(test_packages=[]), packages=no_lib_tests)
    case("-p selection", (), lambda lane: (lane.update(selection="-p server -p cli"), leg(lane, "unit").update(test_packages=[])),
         flags={"unit": "--lib", "cli": "--bins --test cli_http", "heavy": "--test e2e", "rest": "--test api --test memo"})
    case("selection names a package that does not exist", ["selection names `nope`"],
         lambda lane: lane.update(selection="--workspace --exclude embedder --exclude nope"))
    case("selection with an unknown flag", ["selection token `--all-features`"],
         lambda lane: lane.update(selection="--workspace --exclude embedder --all-features"))
    shape("misspelt leg key", "unknown key `test_package`", lambda lane: leg(lane, "cli").update(test_package=["cli"]))
    shape("two legs with one name", "two legs are named `cli`", lambda lane: leg(lane, "heavy").update(name="cli"))
    shape("leg name that is not a shell word", "must match", lambda lane: leg(lane, "heavy").update(name="heavy leg"))
    shape("lane without a selection", "`selection` must be a non-empty string", lambda lane: lane.pop("selection"))

    for f in failures:
        print(f"SELFTEST FAIL: {f}", file=sys.stderr)
    if failures:
        return 1
    print(f"nextest-legs self-test: {ran} cases ok")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, usage=USAGE[7:])
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("words", nargs="*", metavar="COMMAND")
    a = ap.parse_intermixed_args(argv)
    if a.self_test and not a.words:
        return self_test()
    root = os.path.abspath(a.root)
    cmd, rest = (a.words[0], a.words[1:]) if a.words else (None, [])
    arity = {"legs": (1, 1), "args": (2, 2), "table": (0, 1), "check": (0, 0)}
    if a.self_test or cmd not in arity or not arity[cmd][0] <= len(rest) <= arity[cmd][1]:
        die(USAGE)
    if cmd == "legs":
        return cmd_legs(root, rest[0])
    if cmd == "args":
        return cmd_args(root, rest[0], rest[1])
    if cmd == "table":
        return cmd_table(root, rest[0] if rest else None)
    return cmd_check(root)


if __name__ == "__main__":
    sys.exit(main())
