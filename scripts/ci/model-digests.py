#!/usr/bin/env python3
"""Print and check the committed sha256 values of kb's model files.

The table is crates/kb-core/model-digests.toml. kb-embedder compares a
downloaded model with it before it loads the first file
(crates/kb-core/src/embed_digests.rs). This script never downloads anything:
it hashes what a download already left in a models folder.

Usage:
  model-digests.py print FOLDER [NAME ...]
        TOML entries for the named models (default: every model kb knows that
        is in FOLDER and not in the table yet), to append to the table. FOLDER
        is the cache kb-embedder fills: `~/.cache/kb/models`, or
        /var/lib/kb/cache/kb/models inside the image. A file that no longer has
        the content its cache entry was stored under is an error. That proves
        the file is what was downloaded, NOT that the right thing was
        downloaded: compare the .onnx value with the one on the model's page.
  model-digests.py missing
        The models kb knows and the table does not, one per line.
  model-digests.py --self-test
  --root DIR   tree to read (default: the one holding this script)

selfcheck.py uses table_problems() (an error) and missing() (a notice).
Stdlib only (python >= 3.11 for tomllib).
"""
import argparse
import glob
import hashlib
import json
import os
import re
import sys
import tempfile
import tomllib

REGISTRY = "crates/kb-core/src/embed.rs"
TABLE = "crates/kb-core/model-digests.toml"
# What the embedder opens beside the .onnx file (TOKENIZER_FILES of embed.rs).
TOKENIZER_FILES = ("config.json", "special_tokens_map.json", "tokenizer.json", "tokenizer_config.json")


class Problem(Exception):
    """A message for the user, no traceback."""


def read(root, rel):
    with open(os.path.join(root, rel), encoding="utf-8") as fh:
        return fh.read()


def registry(root):
    """The names of the embedding and reranker models of embed.rs, in order."""
    text, names = read(root, REGISTRY), []
    for const in ("SUPPORTED_MODELS", "SUPPORTED_RERANKERS"):
        block = re.search(rf"^pub const {const}: [^\n]*= &\[\n(.*?)^\];", text, re.M | re.S)
        found = re.findall(r'^        name: "([^"]+)",$', block.group(1), re.M) if block else []
        if not found:
            raise Problem(f"{REGISTRY}: no model names found in {const}")
        names += found
    return names


def table(root):
    try:
        return tomllib.loads(read(root, TABLE)).get("model", [])
    except (FileNotFoundError, tomllib.TOMLDecodeError) as exc:
        raise Problem(f"{TABLE}: {exc}") from exc


def missing(root):
    pinned = {entry.get("name") for entry in table(root)}
    return [name for name in registry(root) if name not in pinned]


def table_problems(root):
    """What is wrong with the entries that are there. An absent entry is not a
    problem here, `missing` lists those."""
    out, seen = [], set()
    try:
        known, entries = registry(root), table(root)
    except Problem as exc:
        return [str(exc)]
    if not isinstance(entries, list) or not all(isinstance(e, dict) for e in entries):
        return [f"{TABLE}: `model` is not a list of [[model]] tables"]
    for entry in entries:
        name = entry.get("name")
        where = f"{TABLE}: model `{name}`"
        if set(entry) != {"name", "repo", "revision", "files"}:
            out.append(f"{where}: needs exactly name, repo, revision and [model.files]")
            continue
        if name not in known:
            out.append(f"{where}: is not a model of {REGISTRY}")
        if name in seen:
            out.append(f"{where}: has two entries")
        seen.add(name)
        if not re.fullmatch(r"[\w.-]+/[\w.-]+", str(entry["repo"])):
            out.append(f"{where}: `repo` is not <owner>/<name>")
        if not re.fullmatch(r"[0-9a-f]{40}", str(entry["revision"])):
            out.append(f"{where}: `revision` is not a full commit id (a branch name moves)")
        files = entry["files"]
        if not isinstance(files, dict):
            out.append(f"{where}: `files` is not a table")
            continue
        for file, digest in files.items():
            if not re.fullmatch(r"[0-9a-f]{64}", str(digest)):
                out.append(f"{where}: {file} has no lowercase sha256")
        for file in TOKENIZER_FILES:
            if file not in files:
                out.append(f"{where}: {file} is missing, and the embedder opens it")
        if not any(file.endswith(".onnx") for file in files):
            out.append(f"{where}: no .onnx file")
    return out


def digests(path):
    """(sha256, git blob id) of a file."""
    sha = hashlib.sha256()
    blob = hashlib.sha1(b"blob %d\0" % os.path.getsize(path))
    with open(path, "rb") as fh:
        while chunk := fh.read(1 << 20):
            sha.update(chunk)
            blob.update(chunk)
    return sha.hexdigest(), blob.hexdigest()


def model_dir(folder, name):
    """`models--<owner>--<name>` of the hub cache, or None."""
    found = [d for d in sorted(glob.glob(os.path.join(glob.escape(folder), "models--*")))
             if os.path.basename(d).split("--", 2)[2:] == [name]]
    if len(found) > 1:
        raise Problem(f"{folder} holds {name} from more than one owner: {', '.join(map(os.path.basename, found))}")
    return found[0] if found else None


def entry_for(directory):
    """The TOML entry of one model folder."""
    _, owner, name = os.path.basename(directory).split("--", 2)
    try:
        with open(os.path.join(directory, "refs", "main"), encoding="utf-8") as fh:
            revision = fh.read().strip()
    except FileNotFoundError as exc:
        raise Problem(f"{directory}: no refs/main, the download did not finish") from exc
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise Problem(f"{directory}: refs/main does not name a commit")
    snapshot = os.path.join(directory, "snapshots", revision)
    files = {}
    for base, _, names in os.walk(snapshot):
        for file in names:
            path = os.path.join(base, file)
            rel = os.path.relpath(path, snapshot).replace(os.sep, "/")
            sha, blob = digests(path)
            # The cache stores a file under the id the source gave it: the
            # sha256 of a large file, the git blob id of a small one.
            stored = os.path.basename(os.path.realpath(path))
            if re.fullmatch(r"[0-9a-f]{64}|[0-9a-f]{40}", stored) and stored not in (sha, blob):
                raise Problem(f"{path}: the content does not match the id it was downloaded under ({stored}); "
                              "delete the folder and download the model again")
            files[rel] = sha
    absent = [f for f in TOKENIZER_FILES if f not in files]
    if absent or not any(f.endswith(".onnx") for f in files):
        raise Problem(f"{snapshot}: incomplete, missing {', '.join(absent) or 'the .onnx file'}")
    lines = ["", "[[model]]", f"name = {json.dumps(name)}", f"repo = {json.dumps(f'{owner}/{name}')}",
             f"revision = {json.dumps(revision)}", "[model.files]"]
    return "\n".join(lines + [f"{json.dumps(f)} = {json.dumps(files[f])}" for f in sorted(files)]) + "\n"


def print_entries(root, folder, names, out):
    known, todo = registry(root), missing(root)
    for name in names:
        if name not in known:
            raise Problem(f"unknown model {name}; kb knows {', '.join(known)}")
        if name not in todo:
            raise Problem(f"{name} has an entry in {TABLE} already; delete that one first")
    printed = 0
    for name in names or todo:
        directory = model_dir(folder, name)
        if directory:
            out.write(entry_for(directory))
            printed += 1
        elif names:
            raise Problem(f"{name} is not in {folder}")
        else:
            print(f"not in {folder}, still without an entry: {name}", file=sys.stderr)
    if not printed:
        raise Problem(f"nothing to print from {folder}")


# --- self-test ------------------------------------------------------------------

FAKE_REGISTRY = """pub const SUPPORTED_MODELS: &[ModelInfo] = &[
    ModelInfo {
        name: "small-v1",
    },
    ModelInfo {
        name: "large-v1",
    },
];
pub const SUPPORTED_RERANKERS: &[RerankerInfo] = &[
    RerankerInfo {
        name: "rerank-v1",
    },
];
"""


def self_test():
    import io

    failures = []

    def expect(label, got, want):
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    def refused(label, needle, call):
        try:
            call()
        except Problem as exc:
            if needle not in str(exc):
                failures.append(f"{label}: message lacks {needle!r}: {exc}")
        else:
            failures.append(f"{label}: was accepted")

    revision = "0123456789abcdef0123456789abcdef01234567"
    with tempfile.TemporaryDirectory() as tmp:
        root, folder = os.path.join(tmp, "tree"), os.path.join(tmp, "models")
        os.makedirs(os.path.join(root, "crates/kb-core/src"))

        def put_table(text):
            with open(os.path.join(root, TABLE), "w", encoding="utf-8") as fh:
                fh.write(text)

        def download(owner, name):
            """What the hub client leaves: files under blobs/, links to them in a snapshot."""
            base = os.path.join(folder, f"models--{owner}--{name}")
            snapshot = os.path.join(base, "snapshots", revision)
            for sub in ("blobs", "refs"):
                os.makedirs(os.path.join(base, sub))
            with open(os.path.join(base, "refs/main"), "w", encoding="utf-8") as fh:
                fh.write(revision)
            for file in (*TOKENIZER_FILES, "onnx/model.onnx"):
                content = f"{name} {file}".encode()
                small = hashlib.sha1(b"blob %d\0" % len(content) + content).hexdigest()
                blob = hashlib.sha256(content).hexdigest() if file.endswith(".onnx") else small
                with open(os.path.join(base, "blobs", blob), "wb") as fh:
                    fh.write(content)
                link = os.path.join(snapshot, file)
                os.makedirs(os.path.dirname(link), exist_ok=True)
                os.symlink(os.path.relpath(os.path.join(base, "blobs", blob), os.path.dirname(link)), link)
            return base

        with open(os.path.join(root, REGISTRY), "w", encoding="utf-8") as fh:
            fh.write(FAKE_REGISTRY)
        put_table("# no entries yet\n")
        expect("registry", registry(root), ["small-v1", "large-v1", "rerank-v1"])
        expect("missing, empty table", missing(root), ["small-v1", "large-v1", "rerank-v1"])
        expect("an empty table is well formed", table_problems(root), [])

        small = download("acme", "small-v1")
        out = io.StringIO()
        print_entries(root, folder, ["small-v1"], out)
        printed = out.getvalue()
        put_table("# header\n" + printed)
        expect("the printed entry is accepted", table_problems(root), [])
        expect("missing, one entry", missing(root), ["large-v1", "rerank-v1"])
        entry = table(root)[0]
        expect("repo", entry["repo"], "acme/small-v1")
        expect("revision", entry["revision"], revision)
        expect("onnx digest", entry["files"]["onnx/model.onnx"], hashlib.sha256(b"small-v1 onnx/model.onnx").hexdigest())
        expect("every file is listed", sorted(entry["files"]), sorted([*TOKENIZER_FILES, "onnx/model.onnx"]))
        refused("a second entry", "already", lambda: print_entries(root, folder, ["small-v1"], io.StringIO()))
        refused("an unknown model", "unknown model", lambda: print_entries(root, folder, ["nope"], io.StringIO()))
        refused("a model that is not there", "is not in", lambda: print_entries(root, folder, ["large-v1"], io.StringIO()))

        for label, text, needle in (
            ("branch as revision", printed.replace(revision, "main"), "full commit id"),
            ("short digest", printed.replace(entry["files"]["config.json"], "abc"), "config.json has no lowercase sha256"),
            ("tokenizer file left out", re.sub(r'(?m)^"tokenizer\.json".*\n', "", printed), "tokenizer.json is missing"),
            ("no weights", re.sub(r'(?m)^"onnx.*\n', "", printed), "no .onnx file"),
            ("unknown model", printed.replace('name = "small-v1"', 'name = "other"'), "is not a model of"),
            ("the same model twice", printed + printed, "two entries"),
            ("extra key", printed.replace("[model.files]", 'note = "x"\n[model.files]'), "needs exactly"),
            ("broken toml", printed + "[[model", TABLE),
        ):
            put_table(text)
            found = table_problems(root)
            if len(found) != 1 or needle not in found[0]:
                failures.append(f"{label}: got {found}, want one problem with {needle!r}")

        put_table("")
        for file in ("config.json", "onnx/model.onnx"):
            path = os.path.realpath(os.path.join(small, "snapshots", revision, file))
            with open(path, "rb") as fh:
                before = fh.read()
            with open(path, "wb") as fh:
                fh.write(b"tampered")
            refused(f"a changed {file}", "does not match the id", lambda: entry_for(small))
            with open(path, "wb") as fh:
                fh.write(before)
        os.remove(os.path.join(small, "snapshots", revision, "tokenizer.json"))
        refused("an incomplete download", "missing tokenizer.json", lambda: entry_for(small))

    for failure in failures:
        print(f"MODEL-DIGESTS SELFTEST FAIL: {failure}", file=sys.stderr)
    if failures:
        return 1
    print("model-digests selftest OK")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description="Print and check the committed sha256 values of kb's model files.")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    ap.add_argument("command", nargs="?", choices=["print", "missing"])
    ap.add_argument("folder", nargs="?")
    ap.add_argument("names", nargs="*")
    a = ap.parse_args(argv)
    if a.self_test:
        return self_test()
    try:
        if a.command == "print" and a.folder:
            print_entries(a.root, os.path.abspath(a.folder), a.names, sys.stdout)
        elif a.command == "missing" and not a.folder:
            for name in missing(a.root):
                print(name)
        else:
            ap.error("give `print FOLDER [NAME ...]`, `missing` or --self-test")
    except Problem as exc:
        print(f"model-digests: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
