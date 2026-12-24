#!/usr/bin/env python3
"""The key of ci.yml's `build-fast` binaries, and the rule for reusing them.

`build-fast` compiles the binaries every Playwright lane waits for. Most
commits change no file that build reads, so the job names its tarball after a
digest of everything the build does read, and a later pull request with the
same digest downloads the tarball instead of compiling.

WHAT THE KEY COVERS (`key`): mode, blob id and path of every committed file in
the input set, the text of the whole `build-fast` job and of the workflow's
`env:` block without their comments (any step before cargo can change what it
builds), the rustc version of rust-toolchain.toml, the environment that changes
code generation, and the runner image generation. The input set:
  * the whole directory of every workspace crate the built packages link
    (normal and build dependencies; the packages are the `-p` flags of the
    `cargo build` step in ci.yml), and the manifest of every other member,
    because cargo reads all of them;
  * FIXED_INPUTS: the root manifest and lock, the build profile, the toolchain and
    protoc set-up;
  * every script and local action the job names;
  * EXTERNAL_INPUTS: files outside those crates that they compile in.
A tests/ file of a linked crate is in the set although no binary contains it:
too wide costs a build, too narrow runs the specs against the wrong binaries.

WHAT KEEPS THE SET HONEST (`check`, run by `just ci-selfcheck`). A string of
shipped Rust can only leave its crate through a `..` segment, so:
  * the argument of every include macro must be readable here (string
    literals, `concat!`, `env!("CARGO_MANIFEST_DIR")`) and lie in the set;
  * no other string with a `..` segment may reach an existing path outside it;
  * a build script or proc macro runs arbitrary code, so each one is listed in
    BUILD_SCRIPTS by hand, and none of its strings may start with a top-level
    name of the repository that is outside the set;
  * a variable read with `env!` or `option_env!` must be part of the key;
  * no symlink in the set points out of it;
  * the manifests read here must give the crate graph `cargo metadata` gives.
Code in a module-level `#[cfg(test)]` item, in a file only such an item
declares, or in a crate's tests/, benches/ or examples/ is not in a binary.
Not covered: a dependency from crates.io that reads the repository by itself.

THE REUSE RULE (`reuse`). Only a pull request or a manual run on a branch
reuses. main always builds: it proves the build and is the only writer of the
rust cache. An artifact counts only when its run belongs to this very
repository AND to main or the branch that asks: a fork's pull request, or
another branch, can put anything into an artifact of that name. An artifact
built on main is preferred. Whatever goes wrong (no answer, a malformed one, a
failed download, a binary that does not load, a stamp of a modified tree) is a
miss.

Usage:
  fast-bins-key.py key      print the key (needs $ImageOS: a runner, or set it)
  fast-bins-key.py inputs   print the input set, one path or `dir/` per line
  fast-bins-key.py check    the guards above; one line per violation, exit 1
  fast-bins-key.py reuse --key KEY --out FILE
        look for the artifact and leave its tarball in FILE. Prints one line
        (key, hit or miss; of a hit the run, the head commit and branch of
        that run, and the stamp in the binaries: a pull request is built
        from its merge commit, so the two commits differ) and appends
        `hit=true|false` to $GITHUB_OUTPUT. Always exits 0. env EVENT_NAME,
        REF, HEAD_BRANCH, REPO, REPO_ID, GH_TOKEN.
  fast-bins-key.py --self-test
  --root DIR                tree to read (default: the one holding this script)

Only `check` needs cargo (`cargo metadata --no-deps`, which builds nothing)
and only `reuse` needs the network. Stdlib only (python >= 3.11).
"""
import argparse
import bisect
import collections
import datetime
import glob
import hashlib
import json
import os
import platform
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import impact  # noqa: E402  the crate closure and the cfg(test) reader
import selfcheck  # noqa: E402  the job splitter of ci.yml

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover
    sys.exit("fast-bins-key.py needs python >= 3.11 (tomllib)")

ME = "scripts/ci/fast-bins-key.py"
JOB = "build-fast"
ARTIFACT = "fast-bins"
TARBALL = "fast-bins.tar.zst"
STAMP = "build-sha"
STAMP_TEXT = re.compile(r"[0-9a-f]{7,40}")
# An entry that ends with `/` is a directory, any other one is one file. Each
# must match something in the tree.
FIXED_INPUTS = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "ci/fast-profile.toml", ".github/actions/setup-rust/", "scripts/ci/install-protoc.sh", ME)
# Read by cargo and rustup when they exist.
OPTIONAL_INPUTS = (".cargo/", "rust-toolchain")
# Files outside the linked crates that their shipped code compiles in, each
# with its reader. `check` names the entry to add.
EXTERNAL_INPUTS = {
    "schemas/": "kb-cli's `kb validate` embeds the registry (src/commands/validate.rs)",
    "web/src/terminal/commands/defaults.json": "kb-server's built-in command table (src/terminal/command_store.rs)",
}
# Build scripts of linked crates, each read by a person: what it opens.
BUILD_SCRIPTS = {
    "crates/kb-buildstamp/build.rs": "asks git for the stamp; the `build-sha` file in the tarball carries it to the consumers",
}
# Environment that changes the binaries. The two KB_BUILD_* are the stamps an
# unstamped CI build leaves unset.
KEY_ENV = ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_INCREMENTAL", "RUSTC", "RUSTC_WRAPPER", "CC", "CXX", "CFLAGS", "CXXFLAGS",
           "KB_BUILD_SHA", "KB_BUILD_VERSION")
KEY_ENV_PREFIXES = ("CARGO_PROFILE_", "CARGO_BUILD_", "CARGO_TARGET_")
# Set by kb-buildstamp's build script, per commit. Never in the key.
STAMP_ENV = ("KB_GIT_SHA", "KB_GIT_DESCRIBE")
# Cargo targets `cargo build` does not compile.
TEST_DIRS = ("tests", "benches", "examples")
REUSE_EVENTS = ("pull_request", "workflow_dispatch")
MAIN = "refs/heads/main"


class KeyInputError(Exception):
    """The tree has a shape no key can be computed for."""


class Miss(Exception):
    """Why no artifact is reused."""


def read(root, rel):
    with open(os.path.join(root, rel), encoding="utf-8", errors="replace") as fh:
        return fh.read()


# --- the build, as ci.yml writes it ------------------------------------------

JOB_FILE = re.compile(r"(?<![\w./-])(?:\./)?(scripts/[\w./-]*\w|\.github/actions/[\w-]+)")


def job_text(workflow):
    """The build job without comment lines."""
    job = selfcheck.jobs_of(workflow).get(JOB)
    if job is None:
        raise KeyInputError(f"{impact.WORKFLOW} has no job `{JOB}`")
    return selfcheck.code_of(job)


def workflow_env(workflow):
    """The workflow-level `env:` block without comment lines, "" without one."""
    block = re.search(r"(?ms)^env:.*?(?=^\S|\Z)", selfcheck.code_of(workflow))
    return block.group(0) if block else ""


def job_files(job):
    """The scripts and local actions the job names, as input entries."""
    return sorted({f + "/" if f.startswith(".github/actions/") else f for f in JOB_FILE.findall(job)})


def build_steps(job):
    """(compile step, package step) of the build job."""
    steps = re.split(r"(?m)^(?=      - )", job)[1:]
    out = []
    for what in ("cargo build", "tar -C target/fast"):
        found = [s for s in steps if re.search(r"(?m)^\s+(?:- )?(?:run:\s+)?" + re.escape(what) + r"\s", s)]
        if len(found) != 1:
            raise KeyInputError(f"{impact.WORKFLOW}: job `{JOB}` has {len(found)} steps that run `{what} ...`, expected exactly one")
        out.append(found[0])
    return tuple(out)


def built_packages(compile_step):
    names = re.findall(r"(?:-p|--package)[ =]([A-Za-z0-9_-]+)", compile_step)
    if not names:
        raise KeyInputError(f"{impact.WORKFLOW}: the `cargo build` step of `{JOB}` names no `-p <package>`")
    return names


def packed_names(package_step):
    """What the tarball holds: the words after the archive's own name."""
    line = next(ln for ln in package_step.split("\n") if "tar -C target/fast" in ln)
    names = line.partition(TARBALL + '"')[2].split()
    if "kb" not in names or STAMP not in names:
        raise KeyInputError(f"{impact.WORKFLOW}: `{line.strip()}` must pack `kb` and `{STAMP}` after `{TARBALL}\"`")
    return names


# --- the crate graph, read from the manifests --------------------------------

def manifest_packages(root):
    """The workspace members in the shape of `cargo metadata`'s `packages`, as
    far as impact.workspace_crates reads it. The runner's cargo would first
    download the pinned toolchain, which a reused build never needs."""
    root = os.path.realpath(root)

    def load(rel):
        try:
            with open(os.path.join(root, rel), "rb") as fh:
                return tomllib.load(fh)
        except (OSError, tomllib.TOMLDecodeError) as exc:
            raise KeyInputError(f"{rel}: {exc}") from None

    top = load("Cargo.toml")
    space = top.get("workspace", {})
    for source in top.get("patch", {}).values():
        for name, spec in source.items():
            if isinstance(spec, dict) and "path" in spec:
                raise KeyInputError(f"Cargo.toml: [patch] takes `{name}` from `{spec['path']}`, which this script does not follow")
    shared = space.get("dependencies", {})
    members = sorted({os.path.relpath(d, root).replace(os.sep, "/")
                      for pattern in space.get("members", []) for d in glob.glob(os.path.join(root, pattern))})
    if not members:
        raise KeyInputError("Cargo.toml lists no workspace member that exists")
    packages = []
    for member in members:
        rel = f"{member}/Cargo.toml"
        doc = load(rel)
        home = os.path.join(root, member)
        deps = []
        for table in [doc, *doc.get("target", {}).values()]:
            for key, kind in (("dependencies", None), ("build-dependencies", "build"), ("dev-dependencies", "dev")):
                for name, spec in table.get(key, {}).items():
                    base = home
                    if isinstance(spec, dict) and spec.get("workspace"):
                        base, spec = root, shared.get(name)
                    if not isinstance(spec, dict) or "path" not in spec:
                        continue
                    path = os.path.normpath(os.path.join(base, spec["path"]))
                    if os.path.relpath(path, root).replace(os.sep, "/") not in members:
                        raise KeyInputError(f"{rel}: `{name}` is a path dependency outside the workspace members, "
                                            "which this script does not follow")
                    deps.append({"path": path, "kind": kind})
        build = doc["package"].get("build", "build.rs" if os.path.exists(os.path.join(home, "build.rs")) else False)
        packages.append({
            "name": doc["package"]["name"], "manifest_path": os.path.join(home, "Cargo.toml"), "dependencies": deps,
            "targets": [{"kind": ["custom-build"], "src_path": os.path.normpath(os.path.join(home, build))}] if build else [],
            "proc_macro": bool(doc.get("lib", {}).get("proc-macro")),
        })
    return packages


class Build:
    """What ci.yml builds from `root`: the job, the linked crates and the
    input set."""

    def __init__(self, root):
        self.root = root
        workflow = read(root, impact.WORKFLOW)
        self.job, self.workflow_env = job_text(workflow), workflow_env(workflow)
        self.compile_step, self.package_step = build_steps(self.job)
        self.packages = manifest_packages(root)
        self.crates = impact.workspace_crates(self.packages, root)
        start = built_packages(self.compile_step)
        for name in start:
            if name not in self.crates:
                raise KeyInputError(f"{impact.WORKFLOW}: `{JOB}` builds `-p {name}`, which is not a workspace member")
        self.linked = sorted(impact.linked_crates(self.crates, start, impact.LINK_KINDS["normal"]))
        self.homes = [self.crates[name][0] for name in self.linked]
        self.required = list(dict.fromkeys([
            *self.homes, *(home + "Cargo.toml" for home, _, _ in self.crates.values() if home not in self.homes),
            *FIXED_INPUTS, *job_files(self.job), *EXTERNAL_INPUTS]))

    def covers(self, path):
        return any(impact.covers(entry, path) for entry in (*self.required, *OPTIONAL_INPUTS))


def key_of(root, env):
    build = Build(root)
    image = env.get("ImageOS", "").strip()
    if not image:
        raise KeyInputError("ImageOS is not set: a hosted runner sets it, and binaries of two images must not share a key")
    channel = tomllib.loads(read(root, "rust-toolchain.toml")).get("toolchain", {}).get("channel", "")
    if not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        raise KeyInputError(f"rust-toolchain.toml: channel `{channel}` is not an exact X.Y.Z")
    res = subprocess.run(["git", "-C", root, "ls-tree", "-r", "-z", "--full-tree", "HEAD"], capture_output=True, check=True)
    files, seen = [], set()
    for entry in filter(None, res.stdout.decode("utf-8", "surrogateescape").split("\0")):
        meta, _, path = entry.partition("\t")
        mode, _, blob = meta.split()
        hit = [e for e in (*build.required, *OPTIONAL_INPUTS) if impact.covers(e, path)]
        if hit:
            seen.update(hit)
            files.append([mode, blob, path])
    for entry in build.required:
        if entry not in seen:
            raise KeyInputError(f"input `{entry}` matches no committed file")
    picked = {k: v for k, v in env.items() if k in KEY_ENV or k.startswith(KEY_ENV_PREFIXES)}
    text = json.dumps({"files": sorted(files), "job": build.job, "workflow_env": build.workflow_env, "rustc": channel,
                       "env": picked, "image": image, "arch": platform.machine()}, sort_keys=True)
    return hashlib.sha256(text.encode("utf-8", "surrogateescape")).hexdigest()[:40]


# --- check: what shipped Rust reads at compile time ---------------------------

INCLUDE = re.compile(r"\b(include(?:_str|_bytes|_dir)?)\s*!\s*[(\[{]")
ENV_READ = re.compile(r"\b(?:option_)?env\s*!\s*\(")
MOD = re.compile(r"(?m)^[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)\s*;")
MOD_PATH = re.compile(impact.PATH_ATTR + r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?\Z")
# A file without any of these cannot leave its crate and reads no environment.
WORTH_LEXING = re.compile(r"\.\.[/\\\"]|\binclude\w*\s*!|env\s*!")
RAW = re.compile(r'b?r?(#*)"(.*)"\1', re.S)


class Source:
    """One Rust file: `code` is its text with comments and literals blanked
    (same offsets), `strings` its string literals as (offset, content)."""

    def __init__(self, text):
        self.text = text
        self.strings, parts, at = [], [], 0
        for m in impact.RUST_LEX.finditer(text):
            tok = m.group(0)
            literal = RAW.fullmatch(tok)
            if literal:
                self.strings.append((m.start(), literal.group(2)))
            elif not tok.startswith(("//", "/*", "'", "b'")):
                continue
            parts += [text[at:m.start()], re.sub(r"[^\n]", " ", tok)]
            at = m.end()
        self.code = "".join(parts) + text[at:]

    def line(self, offset):
        return self.text.count("\n", 0, offset) + 1

    def argument(self, start):
        """(code, strings, end) of the macro argument that opens before `start`."""
        depth, end = 1, start
        while end < len(self.code) and depth:
            depth += {"(": 1, "[": 1, "{": 1, ")": -1, "]": -1, "}": -1}.get(self.code[end], 0)
            end += 1
        lo, hi = bisect.bisect_left(self.strings, (start,)), bisect.bisect_left(self.strings, (end,))
        return self.code[start:end - 1], [s for _, s in self.strings[lo:hi]], end


def included_path(file, home, code, strings):
    """The repo-relative path an include macro names, None for a build
    script's output. Raises ValueError when only the compiler can tell."""
    words = re.sub(r"[\s,()\[\]{}]+", " ", code).split()
    if set(words) - {"concat!", "env!"} or not strings:
        raise ValueError
    if words.count("env!") > 1 or ("env!" in words and "concat!" not in words):
        raise ValueError
    if "env!" in words:
        if strings[0] == "OUT_DIR":
            return None
        if strings[0] != "CARGO_MANIFEST_DIR":
            raise ValueError
        return posixpath.normpath(home.rstrip("/") + "".join(strings[1:]))
    text = "".join(strings)
    if text.startswith("$CARGO_MANIFEST_DIR/"):
        return posixpath.normpath(home + text.partition("/")[2])
    if text.startswith(("/", "$")):
        raise ValueError
    return posixpath.normpath(posixpath.join(posixpath.dirname(file), text))


class Reader:
    """The compile-time readers of the linked crates."""

    def __init__(self, build):
        self.build = build
        self.files = {f for f in impact.scan_files(build.root, build.homes) if f.endswith(".rs")}
        self.by_dir = collections.defaultdict(list)
        self.texts, self.sources, self.ranges, self.tests = {}, {}, {}, {}
        for file in sorted(self.files):
            self.by_dir[posixpath.dirname(file)].append(file)
        self.with_path_attr = [f for f in sorted(self.files) if "#[path" in self.text(f)]

    def text(self, file):
        if file not in self.texts:
            self.texts[file] = read(self.build.root, file)
        return self.texts[file]

    def source(self, file):
        if file not in self.sources:
            self.sources[file] = Source(self.text(file))
        return self.sources[file]

    def in_test(self, file, number):
        if file not in self.ranges:
            self.ranges[file] = impact.cfg_test_items(self.text(file))[0]
        return any(first <= number <= last for first, last in self.ranges[file]) or self.is_test_file(file)

    def is_test_file(self, file):
        """Every `mod x;` that can name the file is itself test code. A file
        nobody seems to declare counts as shipped."""
        if file not in self.tests:
            self.tests[file] = False  # a declaration cycle is not test code
            home, stem = posixpath.dirname(file), posixpath.basename(file).removesuffix(".rs")
            near = {*self.by_dir[home], home + ".rs", *self.with_path_attr}
            if stem == "mod":
                near |= {*self.by_dir[posixpath.dirname(home)], posixpath.dirname(home) + ".rs"}
            found = []
            for other in sorted((near & self.files) - {file}):
                if "mod " not in self.text(other):
                    continue
                source = self.source(other)
                for m in MOD.finditer(source.code):
                    at = m.start(1)
                    path = MOD_PATH.search(source.text[max(0, m.start() - 300):source.text.rindex("mod", 0, at)])
                    if file in impact.module_files(other, m.group(1), path.group(1) if path else None):
                        found.append((other, source.line(at)))
            self.tests[file] = bool(found) and all(self.in_test(other, number) for other, number in found)
        return self.tests[file]

    def problems(self):
        scripts = {script for _, _, script in (self.build.crates[n] for n in self.build.linked) if script}
        todo = [f for f in sorted(self.files | scripts) if self.home_of(f) and self.top_dir(f) not in TEST_DIRS]
        done, out = set(), []
        while todo:
            file = todo.pop()
            if file in done or not os.path.exists(os.path.join(self.build.root, file)):
                continue
            done.add(file)
            if file in scripts:
                out += self.script_problems(file)
            if not WORTH_LEXING.search(self.text(file)):
                continue
            found, more = self.file_problems(file)
            out += found
            todo += more
        return sorted(set(out)), len(done)

    def home_of(self, file):
        return next((home for home in self.build.homes if file.startswith(home)), None)

    def top_dir(self, file):
        return file.removeprefix(self.home_of(file)).split("/", 1)[0]

    def file_problems(self, file):
        """(violations of one shipped file, further Rust it compiles in)."""
        source, home = self.source(file), self.home_of(file)
        out, more, macro_strings = [], [], []

        def outside(offset, path):
            number = source.line(offset)
            if not self.build.covers(path) and not self.in_test(file, number):
                out.append(f"{file}:{number}: compiles in `{path}`, which the key of the fast binaries does not cover: "
                           f"add it to EXTERNAL_INPUTS in {ME}, or move the read into a `#[cfg(test)]` module")

        for m in INCLUDE.finditer(source.code):
            code, strings, end = source.argument(m.end())
            macro_strings.append((m.start(), end))
            try:
                if m.group(1) == "include_dir" and strings and not strings[0].startswith("$"):
                    raise ValueError  # resolved against the directory cargo runs rustc in
                path = included_path(file, home, code, strings)
            except ValueError:
                number = source.line(m.start())
                if not self.in_test(file, number):
                    out.append(f"{file}:{number}: `{m.group(1)}!` with an argument {ME} cannot read: write the path as a string literal, "
                               "or as concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/...\")")
                continue
            if path is None:
                continue
            outside(m.start(), path)
            if m.group(1) == "include":
                more.append((m.start(), path))
        for offset, text in source.strings:
            segments = text.split("/")
            if ".." not in segments or not set(segments) - {"", ".", ".."}:
                continue
            if any(lo < offset < hi for lo, hi in macro_strings):
                continue
            for base in dict.fromkeys((posixpath.dirname(file), home)):
                path = posixpath.normpath(posixpath.join(base, text.lstrip("/")))
                if not path.startswith("../") and os.path.lexists(os.path.join(self.build.root, path)):
                    outside(offset, path)
                    if path.endswith(".rs"):
                        more.append((offset, path))
        for m in ENV_READ.finditer(source.code):
            strings = source.argument(m.end())[1]
            name = strings[0] if strings else None
            if name is None or name in KEY_ENV or name in STAMP_ENV or name.startswith("CARGO_") or name == "OUT_DIR":
                continue
            number = source.line(m.start())
            if not self.in_test(file, number):
                out.append(f"{file}:{number}: compiles in the environment variable `{name}`, which the key does not cover: "
                           f"add it to KEY_ENV in {ME}")
        # a shipped file may pull Rust out of tests/; a file outside the crates has no readers of its own
        return out, [p for offset, p in more if self.home_of(p) and not self.in_test(file, source.line(offset))]

    def script_problems(self, file):
        out = []
        if file not in BUILD_SCRIPTS:
            out.append(f"{file}:1: a build script the key knows nothing about: add what it reads to EXTERNAL_INPUTS and the script to "
                       f"BUILD_SCRIPTS in {ME}")
        source = self.source(file)
        for offset, text in source.strings:
            named = [s for s in text.split("/") if s not in ("", ".", "..")]
            if named and os.path.lexists(os.path.join(self.build.root, named[0])) and not self.build.covers("/".join(named)):
                out.append(f"{file}:{source.line(offset)}: the build script names `{'/'.join(named)}`, which the key does not cover: "
                           f"add it to EXTERNAL_INPUTS in {ME}")
        return out


def symlink_problems(build):
    res = subprocess.run(["git", "-C", build.root, "ls-files", "-s", "-z"], capture_output=True, text=True, check=True)
    out = []
    for entry in filter(None, res.stdout.split("\0")):
        meta, _, path = entry.partition("\t")
        if not build.covers(path):
            continue
        if meta.startswith("160000"):
            out.append(f"{path}: a submodule in the input set; the key would hold its commit, not its files")
        elif meta.startswith("120000"):
            target = os.path.join(build.root, path)
            if os.path.lexists(target):
                to = posixpath.normpath(posixpath.join(posixpath.dirname(path), os.readlink(target)))
                if not build.covers(to):
                    out.append(f"{path}: a symlink to `{to}`, which the key does not cover: add it to EXTERNAL_INPUTS in {ME}")
    return out


def cargo_problems(build, metadata):
    """The manifests as read here against cargo's own reading."""
    out = []

    def shape(crates):
        return {name: (home, sorted({(d, k or "") for d, k in deps}), script) for name, (home, deps, script) in crates.items()}

    ours, cargos = shape(build.crates), shape(impact.workspace_crates(metadata, build.root))
    for name in sorted(set(ours) | set(cargos)):
        if ours.get(name) != cargos.get(name):
            out.append(f"crate `{name}`: {ME} reads {ours.get(name)} from the manifests, cargo metadata says {cargos.get(name)}")
    root = os.path.realpath(build.root)
    for pkg in metadata:
        if pkg["name"] not in build.linked:
            continue
        for target in pkg["targets"]:
            source = os.path.relpath(target["src_path"], root).replace(os.sep, "/")
            if not build.covers(source):
                out.append(f"crate `{pkg['name']}`: target `{target['name']}` is built from `{source}`, which the key does not cover")
    return out


def problems_of(root, metadata=None):
    """(violations, a line that says what was looked at)."""
    try:
        build = Build(root)
        packed_names(build.package_step)
    except KeyInputError as exc:
        return [str(exc)], ""
    out = [f"input `{entry}` does not exist: drop it from {ME}" for entry in build.required
           if not os.path.exists(os.path.join(root, entry))]
    out += [f"crate `{p['name']}` is a proc macro: it runs at compile time and can read any file, which {ME} does not follow"
            for p in build.packages if p["proc_macro"] and p["name"] in build.linked]
    found, scanned = Reader(build).problems()
    out += found + symlink_problems(build)
    if metadata is not None:
        out += cargo_problems(build, metadata)
    return out, f"{len(build.linked)} linked crates ({', '.join(build.linked)}), {scanned} Rust files, {len(EXTERNAL_INPUTS)} inputs outside them"


# --- reuse --------------------------------------------------------------------

def reuse_refusal(event, ref):
    """Why this run may not reuse, None when it may."""
    if ref == MAIN:
        return "main always builds"
    if event not in REUSE_EVENTS:
        return f"event `{event}` never reuses"
    return None


def _id(value):
    return isinstance(value, int) and not isinstance(value, bool) and value > 0


def artifact_refusal(row, name, repo_id, branch, now):
    """Why one row of the artifact list cannot be used, None when it can."""
    if not isinstance(row, dict) or not isinstance(row.get("workflow_run"), dict):
        return "malformed"
    run = row["workflow_run"]
    if row.get("name") != name:
        return "another name"
    if run.get("head_repository_id") != repo_id or run.get("repository_id") != repo_id:
        return "built for another repository (a fork)"
    if run.get("head_branch") not in {"main", branch or "main"}:
        return "built on another branch"
    if row.get("expired") is not False:
        return "expired"
    if not (_id(row.get("id")) and _id(run.get("id"))
            and isinstance(row.get("created_at"), str) and re.fullmatch(r"[0-9a-f]{40}", str(run.get("head_sha")))):
        return "malformed"
    try:
        if datetime.datetime.fromisoformat(row["expires_at"]) <= now:
            return "expired"
    except (KeyError, TypeError, ValueError):
        return "malformed"
    return None


def pick(text, name, repo_id, branch, now):
    """The artifact to reuse from the API's answer: of those built on main or
    on `branch`, one built on main first, then the newest."""
    if not _id(repo_id):
        raise Miss("no repository id to compare with")
    try:
        doc = json.loads(text)
    except ValueError:
        raise Miss("the artifact list is not JSON") from None
    rows = doc.get("artifacts") if isinstance(doc, dict) else None
    if not isinstance(rows, list):
        raise Miss("the artifact list has no `artifacts`")
    good, refused = [], collections.Counter()
    for row in rows:
        why = artifact_refusal(row, name, repo_id, branch, now)
        if why:
            refused[why] += 1
        else:
            good.append(row)
    if not good:
        raise Miss("; ".join(f"{n} refused: {why}" for why, n in sorted(refused.items())) or "no artifact of that name")
    return max(good, key=lambda row: (row["workflow_run"]["head_branch"] == "main", row["created_at"]))


def gh_api(path, to=None):
    """One GET, into the file `to` when given."""
    cmd = ["gh", "api", path]
    if to is None:
        res = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
    else:
        with open(to, "wb") as fh:
            res = subprocess.run(cmd, stdout=fh, stderr=subprocess.PIPE, text=True, timeout=300)
    if res.returncode != 0:
        raise Miss(f"`gh api` failed: {res.stderr.strip()[-200:]}")
    return res.stdout


def unpack(archive, names, scratch):
    """(tarball, stamp) from a downloaded artifact, after running it as far as
    this machine can: every binary loads and `kb` reports the stamp."""
    with zipfile.ZipFile(archive) as z:
        if z.namelist() != [TARBALL]:
            raise Miss(f"the artifact holds {z.namelist()}, expected {TARBALL}")
        tarball = z.extract(TARBALL, scratch)
    bins = os.path.join(scratch, "bins")
    os.mkdir(bins)
    subprocess.run(["tar", "-I", "zstd", "-xf", tarball, "-C", bins], check=True, timeout=120)
    if sorted(os.listdir(bins)) != sorted(names):
        raise Miss(f"the tarball holds {sorted(os.listdir(bins))}, expected {sorted(names)}")
    with open(os.path.join(bins, STAMP), encoding="utf-8") as fh:
        stamp = fh.read().strip()
    if stamp.endswith("-dirty"):
        raise Miss(f"built from a modified tree (`{stamp[:60]}`)")
    if not STAMP_TEXT.fullmatch(stamp):
        raise Miss(f"`{STAMP}` holds `{stamp[:60]}`, not a commit")
    for name in names:
        path = os.path.join(bins, name)
        if name == STAMP:
            continue
        if not os.access(path, os.X_OK):
            raise Miss(f"`{name}` is not executable")
        ldd = subprocess.run(["ldd", path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)
        if "not found" in ldd.stdout:
            raise Miss(f"`{name}` cannot load on this image")
    said = subprocess.run([os.path.join(bins, "kb"), "version", "--json"], capture_output=True, text=True, check=True, timeout=60)
    if json.loads(said.stdout)["build_sha"] != stamp:
        raise Miss(f"`kb version` and `{STAMP}` disagree")
    return tarball, stamp


def reuse(root, key, out, env, api=gh_api, now=None):
    """(hit, the log line). Leaves the tarball at `out` on a hit."""
    try:
        why = reuse_refusal(env.get("EVENT_NAME"), env.get("REF"))
        if why:
            raise Miss(why)
        if not key:
            raise Miss("no key")
        name = f"{ARTIFACT}-{key}"
        names = packed_names(build_steps(job_text(read(root, impact.WORKFLOW)))[1])
        repo_id = int(env["REPO_ID"])
        text = api(f"repos/{env['REPO']}/actions/artifacts?name={name}&per_page=100")
        row = pick(text, name, repo_id, env.get("HEAD_BRANCH"), now or datetime.datetime.now(datetime.timezone.utc))
        with tempfile.TemporaryDirectory(prefix="fast-bins-", dir=os.path.dirname(os.path.abspath(out))) as scratch:
            archive = os.path.join(scratch, "artifact.zip")
            api(f"repos/{env['REPO']}/actions/artifacts/{row['id']}/zip", archive)
            tarball, stamp = unpack(archive, names, scratch)
            os.replace(tarball, out)
    except Exception as exc:  # nothing about somebody else's artifact may fail this build
        reason = str(exc) if isinstance(exc, Miss) else f"{type(exc).__name__}: {exc}"
        return False, f"fast-bins: key={key or '-'} miss ({' '.join(reason.split())})"
    run = row["workflow_run"]
    return True, f"fast-bins: key={key} hit run={run['id']} run_head={run['head_sha']} branch={run['head_branch']} stamp={stamp}"


# --- self-test ----------------------------------------------------------------

FAKE_WORKFLOW = """env:
  # a workflow comment
  COLOUR: always

defaults:
  run:
    shell: bash

jobs:
  build-fast:
    steps:
      - uses: actions/checkout@v0
      - uses: ./.github/actions/setup-rust
        with:
          components: none
      - run: scripts/ci/prepare.sh
      - name: Build
        # a comment, not an input
        run: cargo build --locked --profile fast -p app -p tool
      - name: Package
        run: |
          tar -C target/fast -I 'zstd -3 -T0' -cf "$RUNNER_TEMP/fast-bins.tar.zst" app kb build-sha
  other:
    steps:
      - run: cargo build -p side
"""
FAKE_TREE = {
    impact.WORKFLOW: FAKE_WORKFLOW,
    "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n[workspace.dependencies]\nbase = { path = "crates/base" }\n',
    "Cargo.lock": "lock 1\n",
    "rust-toolchain.toml": '[toolchain]\nchannel = "1.2.3"\n',
    "ci/fast-profile.toml": "profile 1\n",
    ".github/actions/setup-rust/action.yml": "name: x\n",
    "scripts/ci/install-protoc.sh": "protoc\n",
    "scripts/ci/prepare.sh": "prepare\n",
    ME: "this script\n",
    "schemas/one.json": "{}\n",
    "schemas/two.json": "{}\n",
    "web/src/terminal/commands/defaults.json": "[]\n",
    "web/src/app.ts": "app\n",
    "docs/synthetic-note.md": "note\n",
    "crates/app/Cargo.toml": '[package]\nname = "app"\n[dependencies]\nbase = { workspace = true }\n[dev-dependencies]\nside = { path = "../side" }\n',
    "crates/app/src/main.rs": 'mod cmd;\n#[cfg(test)]\nmod checks;\nconst S: &str = include_str!("../../../schemas/one.json");\n'
                              '#[cfg(test)]\nmod tests {\n    const T: &str = include_str!("../../../web/src/app.ts");\n}\n',
    "crates/app/src/cmd.rs": '// include_str!("../../../web/src/app.ts") in a comment\n'
                             'const D: &str = include_str!(\n    "../../../web/src/terminal/commands/defaults.json"\n);\n',
    "crates/app/src/checks.rs": 'const T: &str = include_str!("../../../web/src/app.ts");\n',
    "crates/app/tests/it.rs": 'const T: &str = include_str!("../../../web/src/app.ts");\n',
    "crates/base/Cargo.toml": '[package]\nname = "base"\n',
    "crates/base/src/lib.rs": 'pub const V: &str = env!("CARGO_PKG_VERSION");\n',
    "crates/tool/Cargo.toml": '[package]\nname = "tool"\n',
    "crates/tool/src/main.rs": "fn main() {}\n",
    "crates/side/Cargo.toml": '[package]\nname = "side"\n',
    "crates/side/src/lib.rs": 'const T: &str = include_str!("../../../web/src/app.ts");\n',
}


class FakeRepo:
    """A throwaway git repository that holds FAKE_TREE."""

    def __init__(self, tmp):
        self.root = os.path.join(tmp, "repo")
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        for rel, text in FAKE_TREE.items():
            self.put(rel, text)
        self.git("init", "-q")
        self.commit()

    def put(self, rel, text):
        path = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)

    def git(self, *args):
        subprocess.run(["git", "-C", self.root, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", *args],
                       env=self.env, check=True, capture_output=True)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", "x")

    def with_change(self, rel, text, then):
        """`then()` with one file changed and committed, the tree restored after."""
        self.put(rel, text)
        self.commit()
        try:
            return then()
        finally:
            self.git("reset", "-q", "--hard", "HEAD~1")


def fake_artifact(out_dir, stamp="abcdef012345", said=None, names=("app", "kb", STAMP), member=TARBALL):
    """A zip as the API serves it; the binaries are shell scripts."""
    bins = os.path.join(out_dir, "src")
    shutil.rmtree(bins, ignore_errors=True)
    os.makedirs(bins)
    for name in names:
        with open(os.path.join(bins, name), "w", encoding="utf-8") as fh:
            fh.write(f"{stamp}\n" if name == STAMP else "#!/bin/sh\necho '" + json.dumps({"build_sha": said or stamp}) + "'\n")
        os.chmod(os.path.join(bins, name), 0o644 if name == STAMP else 0o755)
    tarball, archive = os.path.join(out_dir, "a.tar.zst"), os.path.join(out_dir, "a.zip")
    subprocess.run(["tar", "-C", bins, "-I", "zstd", "-cf", tarball, *names], check=True)
    with zipfile.ZipFile(archive, "w") as z:
        z.write(tarball, member)
    return archive


def self_test():
    failed, ran = [], 0

    def expect(label, got, want):
        nonlocal ran
        ran += 1
        if got != want:
            failed.append(f"{label}: got {got!r}, want {want!r}")

    def expect_problem(label, problems, *parts):
        expect(label, [len(problems)] + [part in " ".join(problems) for part in parts], [1] + [True] * len(parts))

    runner = {"ImageOS": "ubuntu24", "RUSTFLAGS": "-D warnings"}
    with tempfile.TemporaryDirectory(prefix="fast-bins-selftest-") as tmp:
        repo = FakeRepo(tmp)
        root = repo.root

        # --- the key
        def key(env=runner):
            return key_of(root, env)

        def refused(env=runner):
            try:
                key(env)
            except KeyInputError:
                return True
            return False

        base = key()
        expect("a key is 40 hex digits", bool(re.fullmatch(r"[0-9a-f]{40}", base)), True)
        repo.commit()
        expect("the same tree under another commit keeps the key", key(), base)
        expect("the key ignores unrelated environment", key({**runner, "GITHUB_RUN_ID": "7"}), base)
        for label, rel, text in (
            ("a crate file", "crates/app/src/cmd.rs", "// changed\n"),
            ("a file of a transitive crate", "crates/base/src/lib.rs", "// changed\n"),
            ("a new file of a linked crate", "crates/tool/queries/q.scm", "q\n"),
            ("the lock", "Cargo.lock", "lock 2\n"),
            ("the root manifest", "Cargo.toml", FAKE_TREE["Cargo.toml"] + "# changed\n"),
            ("the manifest of a member nobody links", "crates/side/Cargo.toml", '[package]\nname = "side"\nversion = "1.0.0"\n'),
            ("an include target outside crates/", "schemas/one.json", '{"a": 1}\n'),
            ("an include target under web/", "web/src/terminal/commands/defaults.json", "[1]\n"),
            ("the toolchain", "rust-toolchain.toml", '[toolchain]\nchannel = "1.2.4"\n'),
            ("the build profile", "ci/fast-profile.toml", "profile 2\n"),
            ("the protoc installer", "scripts/ci/install-protoc.sh", "changed\n"),
            ("the toolchain action", ".github/actions/setup-rust/action.yml", "name: y\n"),
            ("a cargo configuration that appears", ".cargo/config.toml", "[build]\n"),
            ("the cargo command", impact.WORKFLOW, FAKE_WORKFLOW.replace("--profile fast", "--profile fast --features x")),
            ("the environment of the cargo step", impact.WORKFLOW, FAKE_WORKFLOW.replace("      - name: Package", "        env:\n          CC: clang\n      - name: Package")),
            ("a new step before the build", impact.WORKFLOW,
             FAKE_WORKFLOW.replace("      - name: Build\n", "      - run: sed -i s/a/b/ crates/app/src/main.rs\n      - name: Build\n")),
            ("a changed `with:`", impact.WORKFLOW, FAKE_WORKFLOW.replace("components: none", "components: more")),
            ("the workflow's environment", impact.WORKFLOW, FAKE_WORKFLOW.replace("COLOUR: always", "COLOUR: never")),
            ("a script the job runs", "scripts/ci/prepare.sh", "changed\n"),
            ("the content of the tarball", impact.WORKFLOW, FAKE_WORKFLOW.replace(" app kb ", " app kb more ")),
        ):
            expect(f"{label} moves the key", repo.with_change(rel, text, key) != base, True)
        for label, rel, text in (
            ("a web/ file that is no input", "web/src/app.ts", "changed\n"),
            ("documentation", "docs/synthetic-note.md", "changed\n"),
            ("a crate only tests link", "crates/side/src/lib.rs", "// changed\n"),
            ("a comment in the job", impact.WORKFLOW, FAKE_WORKFLOW.replace("# a comment", "# another comment\n        # over two lines")),
            ("a comment in the workflow's environment", impact.WORKFLOW, FAKE_WORKFLOW.replace("a workflow comment", "another one")),
            ("another job", impact.WORKFLOW, FAKE_WORKFLOW.replace("-p side", "-p side --release")),
        ):
            expect(f"{label} keeps the key", repo.with_change(rel, text, key), base)
        for label, env in (("RUSTFLAGS", {**runner, "RUSTFLAGS": "-C opt-level=1"}), ("ImageOS", {**runner, "ImageOS": "ubuntu26"}),
                           ("a profile override", {**runner, "CARGO_PROFILE_FAST_LTO": "true"})):
            expect(f"{label} moves the key", key(env) != base, True)
        expect("no ImageOS, no key", refused({}), True)
        expect("two cargo builds in the job, no key",
               repo.with_change(impact.WORKFLOW, FAKE_WORKFLOW.replace("      - uses: actions/checkout@v0", "      - run: cargo build -p base"), refused), True)
        expect("a toolchain that is no exact version, no key",
               repo.with_change("rust-toolchain.toml", '[toolchain]\nchannel = "stable"\n', refused), True)
        os.chmod(os.path.join(root, "crates/tool/src/main.rs"), 0o755)
        repo.commit()
        expect("a file mode moves the key", key() != base, True)
        repo.git("reset", "-q", "--hard", "HEAD~1")

        # --- the guards
        def problems():
            return problems_of(root)[0]

        def after(rel, text):
            return repo.with_change(rel, text, problems)

        expect("the fixture tree is clean", problems(), [])
        main_rs, manifest = FAKE_TREE["crates/app/src/main.rs"], FAKE_TREE["crates/app/Cargo.toml"]
        lib = "crates/base/src/lib.rs"
        for label, text, parts in (
            ("include_str!", 'pub fn f() {}\nconst A: &str = include_str!("../../../web/src/app.ts");\n', (f"{lib}:2:", "`web/src/app.ts`", "EXTERNAL_INPUTS")),
            ("include_bytes! over two lines", 'const A: &[u8] =\n    include_bytes!(\n        "../../../web/src/app.ts"\n    );\n', (f"{lib}:2:", "`web/src/app.ts`")),
            ("a raw string", 'const A: &str = include_str!(r#"../../../web/src/app.ts"#);\n', (f"{lib}:1:", "`web/src/app.ts`")),
            ("concat! from the manifest directory", 'const A: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/app.ts"));\n',
             (f"{lib}:1:", "`web/src/app.ts`")),
            ("concat! in pieces", 'const A: &str = include_str!(concat!("../../..", "/web/src/", "app.ts"));\n', (f"{lib}:1:", "`web/src/app.ts`")),
            ("include_dir!", 'static D: Dir = include_dir!("$CARGO_MANIFEST_DIR/../../web");\n', (f"{lib}:1:", "`web`")),
            ("an embed attribute", '#[derive(Embed)]\n#[folder = "../../web/src"]\nstruct A;\n', (f"{lib}:2:", "`web/src`")),
            ("a module path", '#[path = "../../side/src/lib.rs"]\nmod x;\n', (f"{lib}:1:", "`crates/side/src/lib.rs`")),
            ("a path a macro passes on", "macro_rules! inc {\n    ($p:expr) => {\n        include_str!($p)\n    };\n}\n", (f"{lib}:3:", "cannot read")),
            ("cfg(any(test, ..)) is shipped", '#[cfg(any(test, unix))]\nconst A: &str = include_str!("../../../web/src/app.ts");\n', (f"{lib}:2:",)),
            ("a variable the key does not hold", 'const A: Option<&str> = option_env!("COLOUR");\n', (f"{lib}:1:", "`COLOUR`", "KEY_ENV")),
        ):
            expect_problem(f"check: {label}", after(lib, text), *parts)
        for label, text in (
            ("the output of a build script", 'include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n'),
            ("a file of the crate itself", 'const A: &str = include_str!("lib.rs");\n'),
            ("a declared directory", 'const A: &str = include_str!("../../../schemas/two.json");\n'),
            ("a string with dots that reaches nothing", 'const A: &str = "../../../web/none.ts";\nconst B: &str = "../..";\n'),
            ("a test module inside", '#[cfg(test)]\nmod tests {\n    const A: &str = include_str!("../../../web/src/app.ts");\n}\n'),
        ):
            expect(f"check: {label} is fine", after(lib, text), [])
        expect_problem("check: a test file that shipped code declares too",
                       after("crates/app/src/main.rs", main_rs.replace("#[cfg(test)]\nmod checks;", "mod checks;")), "crates/app/src/checks.rs:1:")
        expect_problem("check: a tests/ file that shipped code compiles in",
                       after("crates/app/src/main.rs", main_rs + '#[path = "../tests/it.rs"]\nmod it;\n'), "crates/app/tests/it.rs:1:")
        expect_problem("check: an undeclared build script", after("crates/base/build.rs", "fn main() {}\n"), "crates/base/build.rs:1:", "BUILD_SCRIPTS")
        BUILD_SCRIPTS["crates/base/build.rs"] = "self-test"
        try:
            expect_problem("check: a build script that joins a path",
                           after("crates/base/build.rs", 'fn main() {\n    let p = root().join("web").join("src");\n}\n'), "crates/base/build.rs:2:", "`web`")
            expect("check: a declared build script that reads its own crate", after("crates/base/build.rs", 'fn main() {\n    read("src/lib.rs");\n}\n'), [])
        finally:
            del BUILD_SCRIPTS["crates/base/build.rs"]
        expect_problem("check: a path dependency outside the workspace", after("crates/app/Cargo.toml", manifest + 'x = { path = "../../web" }\n'), "`x`")
        expect_problem("check: a linked proc macro", after("crates/base/Cargo.toml", '[package]\nname = "base"\n[lib]\nproc-macro = true\n'), "`base`")
        expect_problem("check: the tarball without the stamp", after(impact.WORKFLOW, FAKE_WORKFLOW.replace(" build-sha\n", "\n")), STAMP)
        os.symlink("../../web/src/app.ts", os.path.join(root, "crates/base/link.ts"))
        repo.commit()
        expect_problem("check: a symlink out of the set", problems(), "crates/base/link.ts", "`web/src/app.ts`")
        repo.git("reset", "-q", "--hard", "HEAD~1")
        build = Build(root)
        same = [{**p, "targets": [{**t, "name": "x"} for t in p["targets"]]} for p in manifest_packages(root)]
        expect("check: cargo agrees", cargo_problems(build, same), [])
        same[0]["dependencies"] = []
        expect_problem("check: cargo disagrees", cargo_problems(build, same), "crate `app`")

        # --- the reuse rule
        now = datetime.datetime(2030, 1, 10, tzinfo=datetime.timezone.utc)
        name = f"{ARTIFACT}-{base}"

        def row(**over):
            run = {"id": 70, "repository_id": 5, "head_repository_id": 5, "head_branch": "topic", "head_sha": "a" * 40, **over.pop("run", {})}
            return {"id": 9, "name": name, "expired": False, "created_at": "2030-01-08T00:00:00Z", "expires_at": "2030-01-15T00:00:00Z",
                    "workflow_run": run, **over}

        def picked(*rows, text=None, branch="topic"):
            try:
                return pick(json.dumps({"artifacts": list(rows)}) if text is None else text, name, 5, branch, now)["id"]
            except Miss:
                return None

        expect("an artifact of the own branch is taken", picked(row()), 9)
        expect("an artifact of main is taken", picked(row(run={"head_branch": "main"})), 9)
        expect("a third branch is refused", picked(row(run={"head_branch": "other"})), None)
        expect("a run that does not know its branch takes main only",
               [picked(row(run={"head_branch": b}), branch=own) for own in (None, "") for b in ("main", "topic", "", None)], [9, None, None, None] * 2)
        expect("a fork's artifact is refused", picked(row(run={"head_repository_id": 6})), None)
        expect("a fork's main is refused", picked(row(run={"head_repository_id": 6, "head_branch": "main"})), None)
        expect("an artifact with no head repository is refused", picked(row(run={"head_repository_id": None})), None)
        expect("an expired artifact is refused", picked(row(expired=True)), None)
        expect("an artifact past its date is refused", picked(row(expires_at="2030-01-09T00:00:00Z")), None)
        expect("an artifact that does not say whether it expired is refused", picked(row(expired=None)), None)
        expect("an artifact of another name is refused", picked(row(name=ARTIFACT)), None)
        expect("main is preferred over a newer branch build",
               picked(row(id=1, created_at="2030-01-09T00:00:00Z"), row(id=2, run={"head_branch": "main"})), 2)
        expect("the newest of two is taken", picked(row(id=1), row(id=2, created_at="2030-01-09T00:00:00Z")), 2)
        for label, text in (("an empty answer", ""), ("half a JSON", '{"artifacts": ['), ("a list", "[]"), ("an error object", '{"message": "x"}'),
                            ("rows that are no objects", '{"artifacts": [1, null, {"workflow_run": 3}]}'), ("no rows", '{"artifacts": []}')):
            expect(f"{label} is a miss", picked(text=text), None)
        expect("main never reuses", [bool(reuse_refusal(e, MAIN)) for e in ("push", "workflow_dispatch", "pull_request")], [True] * 3)
        expect("a push never reuses", bool(reuse_refusal("push", "refs/heads/topic")), True)
        expect("a pull request and a manual run may", [reuse_refusal(e, "refs/heads/topic") for e in REUSE_EVENTS], [None, None])

        # --- the download
        out = os.path.join(tmp, TARBALL)
        calls = []

        def attempt(archive, text=None, **env):
            """(hit, line, whether the tarball arrived)."""
            def api(path, to=None):
                calls.append(path)
                if to is None:
                    return json.dumps({"artifacts": [row()]}) if text is None else text
                if archive is None:
                    raise Miss("`gh api` failed: HTTP 410")
                shutil.copyfile(archive, to)
                return ""

            if os.path.exists(out):
                os.unlink(out)
            given = {"EVENT_NAME": "pull_request", "REF": "refs/pull/1/merge", "HEAD_BRANCH": "topic", "REPO": "o/r", "REPO_ID": "5", **env}
            hit, line = reuse(root, base, out, given, api, now)
            return hit, line, os.path.exists(out)

        good = fake_artifact(tmp)
        expect("a hit names key, run, the head of that run and the stamp", attempt(good),
               (True, f"fast-bins: key={base} hit run=70 run_head={'a' * 40} branch=topic stamp=abcdef012345", True))
        calls.clear()
        hit, line, there = attempt(good, EVENT_NAME="push", REF=MAIN)
        expect("a push to main misses without asking", (hit, line, there, calls), (False, f"fast-bins: key={base} miss (main always builds)", False, []))
        for label, got in (
            ("a failed download", attempt(None)),
            ("a malformed list", attempt(good, text="<html>")),
            ("an artifact of another branch", attempt(good, HEAD_BRANCH="other")),
            ("a stamp of a modified tree", attempt(fake_artifact(tmp, stamp="abcdef012345-dirty"))),
            ("no repository id", attempt(good, REPO_ID="")),
            ("an artifact that is no zip", attempt(os.path.join(tmp, "a.tar.zst"))),
            ("a zip with another member", attempt(fake_artifact(tmp, member="other"))),
            ("a tarball without a binary", attempt(fake_artifact(tmp, names=("kb", STAMP)))),
            ("a stamp that is no commit", attempt(fake_artifact(tmp, stamp="unknown"))),
            ("a kb that reports another stamp", attempt(fake_artifact(tmp, said="0123456789ab"))),
        ):
            expect(f"{label} is a miss and leaves nothing", (got[0], got[1].count("\n"), " miss (" in got[1], got[2]), (False, 0, True, False))
    for line in failed:
        print(f"fast-bins-key self-test: {line}", file=sys.stderr)
    print(f"fast-bins-key self-test: {ran - len(failed)} of {ran} cases ok")
    return 1 if failed else 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--key", default="")
    ap.add_argument("--out")
    ap.add_argument("command", nargs="?", choices=("key", "inputs", "check", "reuse"))
    a = ap.parse_args(argv)
    if a.self_test == bool(a.command) or (a.command == "reuse") != bool(a.out):
        ap.error("give one of key, inputs, check, `reuse --key KEY --out FILE`, --self-test")
    if a.self_test:
        return self_test()
    root = os.path.abspath(a.root)
    if a.command == "reuse":
        hit, line = reuse(root, a.key, a.out, os.environ)
        print(line)
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as fh:
                fh.write(f"hit={'true' if hit else 'false'}\n")
        return 0
    if a.command == "check":
        problems, seen = problems_of(root, impact.cargo_packages(root))
        for line in problems:
            print(f"fast-bins-key: {line}", file=sys.stderr)
        if not problems:
            print(f"fast-bins-key: {seen}: ok")
        return 1 if problems else 0
    try:
        if a.command == "inputs":
            build = Build(root)
            print("\n".join(sorted((*build.required, *OPTIONAL_INPUTS))))
        else:
            print(key_of(root, os.environ))
    except KeyInputError as exc:
        print(f"fast-bins-key: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
