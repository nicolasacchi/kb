#!/usr/bin/env python3
"""Proves scripts/ci/selfcheck.py FAILS on each defect it claims to catch."""
import datetime
import os
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import selfcheck  # noqa: E402

GOOD_WF = """name: x
on: push
permissions: {}
defaults:
  run:
    shell: bash
jobs:
  a:
    permissions:
      contents: read
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
      - run: echo hi
"""


GOOD_RELEASE = """name: release
on: push
permissions: {}
defaults:
  run:
    shell: bash
jobs:
  build:
    permissions:
      contents: read
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          persist-credentials: false
      - uses: actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1 # v7.1.0
        with:
          package-manager-cache: false
      - run: scripts/ci/fetch-bun.sh
      - name: Build
        run: |
          npm ci
          cargo build --release
      - name: Build tmux
        env:
          KB_TMUX_REBUILD: "1"
        run: scripts/ci/build-tmux.sh
  publish:
    # cargo build is what this job must never do
    permissions:
      # the release
      contents: write
      id-token: write
    runs-on: ubuntu-latest
    steps:
      - name: Publish what cargo build made
        run: |
          docker push x
          docker buildx imagetools inspect x
          gh release upload v1.2 dist/*
"""


LEGS_TOML = """[lane.main]
job = "main-test"
selection = "--workspace --exclude slow"
[[lane.main.leg]]
name = "unit"
lib = true
[[lane.main.leg]]
name = "cli"
bins = true
[[lane.main.leg]]
name = "rest"
rest = true
"""

LEGS_WF = """name: x
jobs:
  main-test:
    permissions:
      contents: read
    strategy:
      fail-fast: false
      matrix:
        leg: [unit, cli, rest]
    steps:
      - id: leg
        run: echo "targets=$(python3 scripts/ci/nextest-legs.py args main "${{ matrix.leg }}")" >> "$GITHUB_OUTPUT"
      - run: cargo nextest run --locked --profile ci --workspace --exclude slow "${targets[@]}"
      - name: cargo test --doc
        if: ${{ steps.fast.outputs.run == 'true' && matrix.leg == 'cli' }}
        run: cargo test --locked --doc --workspace
"""


SHARDS_WF = """name: x
jobs:
  code-e2e:
    strategy:
      fail-fast: false
      matrix:
        shards: ["1+2"]
    steps:
      - run: python3 ../../scripts/ci/e2e-pair.py cut code-e2e --shards "${{ matrix.shards }}" --list all.json --out "$RUNNER_TEMP/x"
      - run: npx playwright test --shard="$KB_E2E_SHARD" --list
      - run: exec python3 ../../scripts/ci/e2e-pair.py run code-e2e --shards "${{ matrix.shards }}" --out "$RUNNER_TEMP/x" -- npx playwright test
  ci-gate:
    steps:
      - name: previous report
        if: ${{ !cancelled() && github.event_name == 'push' && needs.build-fast.outputs.code_e2e != 'false' }}
        run: gh run download "$id" -n witness-code-e2e -D "$RUNNER_TEMP/prev-code"
      - name: witness
        if: ${{ !cancelled() && needs.build-fast.outputs.code_e2e != 'false' }}
        run: |
          prev=(--prev "$RUNNER_TEMP/prev-code/pw-code-e2e.json" --fail-repeat-flaky)
          parts="$(python3 scripts/ci/e2e-shards.py count code-e2e)"
          python3 scripts/ci/witness.py playwright "$RUNNER_TEMP/code-shards" --lane code-e2e --parts "$parts" --merged-out "$RUNNER_TEMP/w/pw-code-e2e.json" "${prev[@]}"
      - name: union
        if: ${{ !cancelled() && needs.build-fast.outputs.code_e2e != 'false' }}
        run: python3 scripts/ci/e2e-shards.py union code-e2e "$RUNNER_TEMP/code-shards"
      - uses: actions/upload-artifact@x
        with:
          name: witness-code-e2e
"""

UNION_IF = "      - name: union\n        if: ${{ !cancelled() && needs.build-fast.outputs.code_e2e != 'false' }}\n"

# One witness step per lane that ci-gate decides.
GATE_WF = "name: x\njobs:\n  ci-gate:\n    steps:\n" + "".join(
    f"      - name: {lane} witness\n        if: ${{{{ !cancelled() && {output} != 'false' }}}}\n"
    f"        run: python3 scripts/ci/witness.py kind reports --lane {lane} --parts 2\n"
    for lane, output in selfcheck.GATE_LANES.items()
)

# build-fast deciding two lanes, one of them on the kb-code filter, and the
# results check of ci-gate that accepts their skips on SKIPS.
SKIPS = {"e2e-shard": "e2e", "code-e2e": "code_e2e"}
SKIPS_WF = """name: x
jobs:
  build-fast:
    outputs:
      e2e: ${{ steps.lanes.outputs.e2e }}
      code_e2e: ${{ steps.lanes.outputs.code_e2e }}
    steps:
      - name: impact
        id: e2e
        run: python3 scripts/ci/impact.py verdict e2e --output-key e2e
      - name: filter
        id: code_e2e
        run: scripts/ci/code-changed.sh
      - name: verdicts
        id: lanes
        env:
          E2E: ${{ steps.e2e.outputs.e2e }}
          CODE_E2E: ${{ steps.code_e2e.outputs.run }}
        run: |
          {
            echo "e2e=$E2E"
            echo "code_e2e=$CODE_E2E"
          } | tee -a "$GITHUB_OUTPUT"
  e2e-shard:
    needs: [build-fast]
    if: needs.build-fast.outputs.e2e == 'true'
    steps:
      - run: echo
  code-e2e:
    needs: [build-fast]
    if: needs.build-fast.outputs.code_e2e == 'true'
    steps:
      - run: echo
  lint:
    steps:
      - if: steps.x.outputs.run == 'true'
        run: echo
  ci-gate:
    if: ${{ !cancelled() }}
    steps:
      - name: results
        if: ${{ always() }}
        env:
          RESULTS: ${{ toJSON(needs) }}
        run: python3 scripts/ci/gate-results.py
"""


def _job(name, *runs):
    steps = "".join(f"      - run: {r}\n" for r in runs)
    return f"  {name}:\n    permissions:\n      contents: read\n    steps:\n{steps}"


# The gate shape of ci.yml: four lanes on no-rust.sh, ci-gate (the lane's
# witness) printing the skip message, build-fast on the bare kb-code filter,
# two Rust and one node code-* jobs.
GATES_WF = "name: x\njobs:\n" + "".join(
    [_job(j, "scripts/ci/no-rust.sh", "cargo test", "scripts/ci/no-rust.sh --skip-message") for j in selfcheck.NO_RUST_JOBS]
    + [_job("ci-gate", "scripts/ci/no-rust.sh --skip-message", "python3 scripts/ci/witness.py")]
    + [_job("build-fast", "scripts/ci/code-changed.sh", "cargo build", "scripts/ci/code-changed.sh --skip-message")]
    + [_job(j, "scripts/ci/code-changed.sh --lane rust", "cargo test", "scripts/ci/code-changed.sh --skip-message --lane rust")
       for j in selfcheck.RUST_CODE_JOBS]
    + [_job("code-spa", "scripts/ci/code-changed.sh", "npm test", "scripts/ci/code-changed.sh --skip-message")]
)

NO_RUST_SH = """#!/usr/bin/env bash
PREFIXES=(
  "web/"
  "web-code/"
  "ui/"
  "tests/e2e/"
)
RUST_READ_PREFIXES=(
  # regenerated by a test job
  "web/src/api/generated/"
)
RUST_READ_EXACT=(
  "web/src/covered.json"
)
"""

# Reads the deny list covers, runtime dist directories, and strings that only
# LOOK like SPA paths (fixture data, comments): none of them is a finding.
CLEAN_RS = """//! reads include_str!("../../../web/src/in-a-doc-comment.json")
const A: &str = include_str!("../../../web/src/covered.json");
/* include_str!("../../../web/src/in-a-block-comment.json") */
fn f(root: &std::path::Path) {
    let _ = root.join("web/src/api/generated");
    let _ = root.join("web/src/api/generated/Hit.ts");
    let _ = root.join("web/dist/index.html");
    let _ = root.join("web-code/dist");
    let _ = root.join("share/kb/web/dist");
    let _ = vec!["web/**", "web/src/app.ts", "tests/e2e/a.spec.ts"];
    let _ = ("ui/src/tokens.css", Some("css"));
    let _ = "npx vitest run web/src/x.test.ts"; // root.join("web/src/trailing-comment.ts")
    let _ = lang_of("web-code/src/main.tsx");
}
"""


PROSE_TOML = """[module]
web = ["web/"]
[shared]
names = ["Cargo.toml"]
[prose]
paths = ["docs/*.md", "docs/research/", "README.md", "plugins/*/skills/*/SKILL.md"]
[lane.e2e]
unaffected_by = ["web"]
"""

NO_RUST_PROSE_SH = NO_RUST_SH + """RUST_READ_PROSE=(
  # include_str! of a unit test
  "docs/listed.md"
  "plugins/"
)
"""

# Reads the list covers, and strings that only mention a document.
CLEAN_PROSE_RS = """// include_str!("../../../docs/new.md")
const A: &str = include_str!("../../../docs/listed.md");
const HINT: &str = "install it first (see docs/new.md)";
fn f(d: &std::path::Path) {
    let _ = std::fs::read_dir(repo_root().join("plugins"));
    let _ = d.join("docs/research");
    let _ = d.join("docs/fixture.md");
    let _ = d.join("README.md");
    let _ = client.get(format!("/api/kb/x/docs/{id}"));
}
"""

PROSE_WF = "name: x\njobs:\n" + _job("workspace-test", "scripts/ci/no-rust.sh", "just bindings-check", "scripts/ci/tool.sh")
PROSE_JUST = "bindings-check: bindings\n    cat docs/listed.md\n\nbindings:\n    cargo test\n\nother:\n    cat docs/new.md\n"


class SelfCheck(unittest.TestCase):
    def tree(self, wf=GOOD_WF, deny="# review by 2026-12-31\n"):
        d = tempfile.mkdtemp()
        os.makedirs(os.path.join(d, ".github/workflows"))
        with open(os.path.join(d, ".github/workflows/x.yml"), "w") as fh:
            fh.write(wf)
        with open(os.path.join(d, "deny.toml"), "w") as fh:
            fh.write(deny)
        return d

    def errs(self, fn, d, *a):
        e = []
        fn(d, *a, e) if a else fn(d, e)
        return e

    def test_good_workflow_is_clean(self):
        d = self.tree()
        self.assertEqual(self.errs(selfcheck.check_workflows, d), [])
        self.assertEqual(self.errs(selfcheck.check_checkout_pins, d), [])

    def test_missing_default_shell(self):
        d = self.tree(GOOD_WF.replace("defaults:\n  run:\n    shell: bash\n", ""))
        self.assertTrue(any("shell: bash" in e for e in self.errs(selfcheck.check_workflows, d)))

    def test_missing_workflow_and_job_permissions(self):
        d = self.tree(GOOD_WF.replace("permissions: {}\n", "").replace("    permissions:\n      contents: read\n", ""))
        e = self.errs(selfcheck.check_workflows, d)
        self.assertTrue(any("workflow-level" in x for x in e))
        self.assertTrue(any("job `a`" in x for x in e))

    def test_quiet_grep_in_a_pipe(self):
        d = self.tree(GOOD_WF.replace("echo hi", "git diff --name-only | grep -qE '^x'"))
        self.assertTrue(any("grep -q" in x for x in self.errs(selfcheck.check_workflows, d)))
        # a comment that merely mentions it is fine
        d = self.tree(GOOD_WF.replace("      - run: echo hi", "      # was: git diff | grep -qE x\n      - run: echo hi"))
        self.assertEqual(self.errs(selfcheck.check_workflows, d), [])

    def test_quiet_grep_in_composite_action_and_justfile(self):
        d = self.tree()
        os.makedirs(os.path.join(d, ".github/actions/a"))
        with open(os.path.join(d, ".github/actions/a/action.yml"), "w") as fh:
            fh.write("runs:\n  steps:\n    - run: |\n        git log | grep -Eq '^x'\n")
        e = self.errs(selfcheck.check_quiet_grep, d)
        self.assertTrue(any("action.yml:4" in x for x in e), e)
        os.remove(os.path.join(d, ".github/actions/a/action.yml"))
        with open(os.path.join(d, "justfile"), "w") as fh:
            fh.write("t:\n    # git log | grep -q x\n    git log | grep -q x\n")
        e = self.errs(selfcheck.check_quiet_grep, d)
        self.assertEqual(len(e), 1, e)
        self.assertIn("justfile:3", e[0])

    def test_checkout_pin_label_and_floating_tag(self):
        d = self.tree(GOOD_WF.replace("# v7.0.1", "# v4"))
        self.assertTrue(any("version label" in x for x in self.errs(selfcheck.check_checkout_pins, d)))
        d = self.tree(GOOD_WF.replace("3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1", "v7"))
        self.assertTrue(any("not a commit SHA" in x for x in self.errs(selfcheck.check_checkout_pins, d)))

    def test_deny_review_by_expiry(self):
        d = self.tree()
        self.assertEqual(self.errs(selfcheck.check_deny_review_by, d, datetime.date(2026, 12, 31)), [])
        self.assertTrue(any("EXPIRED" in x for x in self.errs(selfcheck.check_deny_review_by, d, datetime.date(2027, 1, 1))))
        d = self.tree(deny="nothing here\n")
        self.assertTrue(any("vacuous" in x for x in self.errs(selfcheck.check_deny_review_by, d, datetime.date(2026, 1, 1))))
        d = self.tree(deny='[advisories]\nignore = [{ id = "RUSTSEC-0000-0000", reason = "x" }]\n')
        self.assertTrue(any("vacuous" in x for x in self.errs(selfcheck.check_deny_review_by, d, datetime.date(2026, 1, 1))))
        d = self.tree(deny="[advisories]\nignore = []\n")
        self.assertEqual(self.errs(selfcheck.check_deny_review_by, d, datetime.date(2026, 1, 1)), [])

    def test_ci_code_recipe_must_run_nextest_and_doctests(self):
        good = "ci-code:\n    cargo clippy -p a\n    cargo nextest run --locked --profile ci-code -p a\n    cargo test --locked --doc -p a\n\nnext:\n    echo\n"
        d = self.tree()
        with open(os.path.join(d, "justfile"), "w") as fh:
            fh.write(good)
        self.assertEqual(self.errs(selfcheck.check_ci_code_recipe, d), [])
        for bad, needle in [
            (good.replace("cargo nextest run --locked --profile ci-code -p a", "cargo test -p a --no-fail-fast"), "nextest"),
            (good.replace("    cargo test --locked --doc -p a\n", ""), "--doc"),
            (good.replace("--profile ci-code", "--profile ci"), "nextest"),
        ]:
            with open(os.path.join(d, "justfile"), "w") as fh:
                fh.write(bad)
            e = self.errs(selfcheck.check_ci_code_recipe, d)
            self.assertTrue(any(needle in x for x in e), (needle, e))

    def test_redeploy_code_must_stamp_the_server_build(self):
        good = 'redeploy-code:\n    #!/usr/bin/env bash\n    # cargo build --release -p kb-code-server\n    KB_BUILD_VERSION="$v" KB_BUILD_SHA="$s" {{prio}} cargo build --release -p kb-code-server -p kb-code-cli\n\nnext:\n    echo\n'
        d = self.tree()
        for text, needle in [
            (good, None),
            (good.replace('KB_BUILD_VERSION="$v" ', ""), "KB_BUILD_VERSION"),
            (good.replace('KB_BUILD_SHA="$s" ', ""), "KB_BUILD_SHA"),
            (good.replace('    KB_BUILD_VERSION="$v" KB_BUILD_SHA="$s" ', '    KB_BUILD_VERSION="$v"\n    KB_BUILD_SHA="$s"\n    '), "KB_BUILD_SHA"),
            (good.replace(" -p kb-code-server -p kb-code-cli", " -p kb-code-cli"), "no `cargo build"),
        ]:
            with open(os.path.join(d, "justfile"), "w") as fh:
                fh.write(text)
            e = self.errs(selfcheck.check_redeploy_code_stamp, d)
            if needle is None:
                self.assertEqual(e, [])
            else:
                self.assertTrue(any(needle in x for x in e), (needle, e))

    def test_unquoted_name_with_colon_space_is_flagged(self):
        d = self.tree(GOOD_WF.replace("name: x", "name: cargo-mutants (label: mutants)"))
        self.assertTrue(any("invalid YAML" in x for x in self.errs(selfcheck.check_yaml_names, d)))
        d = self.tree(GOOD_WF.replace("name: x", 'name: "cargo-mutants (label: mutants)"'))
        self.assertEqual(self.errs(selfcheck.check_yaml_names, d), [])
        d = self.tree()
        self.assertEqual(self.errs(selfcheck.check_yaml_names, d), [])

    def test_dependabot_lockstep_members_must_be_fully_ignored(self):
        good = "version: 2\nupdates:\n  - package-ecosystem: cargo\n    ignore:\n" + "".join(
            f'      - dependency-name: "{n}"\n' for n in selfcheck.LOCKSTEP_MEMBERS
        ) + "  - package-ecosystem: npm\n    ignore:\n      - dependency-name: \"x\"\n"
        d = self.tree()
        os.makedirs(os.path.join(d, ".github"), exist_ok=True)
        path = os.path.join(d, ".github/dependabot.yml")

        def errs_for(text):
            with open(path, "w") as fh:
                fh.write(text)
            return self.errs(selfcheck.check_dependabot_lockstep, d)

        self.assertEqual(errs_for(good), [])
        self.assertTrue(any("`arrow-*`" in x for x in errs_for(good.replace('      - dependency-name: "arrow-*"\n', ""))))
        narrowed = good.replace('"ego-tree"\n', '"ego-tree"\n        update-types: ["version-update:semver-major"]\n')
        self.assertTrue(any("`ego-tree`" in x and "narrowed" in x for x in errs_for(narrowed)))
        # an entry that exists only in a non-cargo block does not count
        only_npm = good.replace('      - dependency-name: "scraper"\n', "") + '      - dependency-name: "scraper"\n'
        self.assertTrue(any("`scraper`" in x for x in errs_for(only_npm)))

    def release_errs(self, wf, name=selfcheck.RELEASE_WF):
        """The errors for `wf` as workflow `name`, beside a good release.yml."""
        d = self.tree()
        for file, text in ((selfcheck.RELEASE_WF, GOOD_RELEASE), (name, wf)):
            with open(os.path.join(d, ".github/workflows", file), "w") as fh:
                fh.write(text)
        return self.errs(selfcheck.check_publishing, d)

    def test_a_release_job_with_a_grant_may_not_build(self):
        self.assertEqual(self.release_errs(GOOD_RELEASE), [])
        for bad in [
            "cargo build --release",
            "KB_X=1 cargo +stable install foo",
            "npm ci",
            "cd web && npx vite build",
            "bun install",
            "make -j4",
            "sudo apt-get install -y gcc",
            "docker build -t x .",
            "docker buildx build .",
            "docker buildx create --use",
        ]:
            e = self.release_errs(GOOD_RELEASE.replace("docker push x", bad))
            self.assertTrue(any("`publish`" in x and "contents, id-token" in x for x in e), (bad, e))
        for action in [
            "./.github/actions/setup-rust",
            "actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1",
            "docker/build-push-action@c3c9e263c25d99ce0380d002d59b67737d91b0dc",
            "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
        ]:
            e = self.release_errs(GOOD_RELEASE + f"      - uses: {action}\n")
            self.assertTrue(any("`publish`" in x for x in e), (action, e))

    def test_a_release_build_job_may_not_hold_a_grant(self):
        for grant in ["contents: write", "id-token: write", "packages: write"]:
            e = self.release_errs(GOOD_RELEASE.replace("      contents: read\n", f"      {grant}\n"))
            self.assertTrue(any("`build`" in x for x in e), (grant, e))
        e = self.release_errs(GOOD_RELEASE.replace("    permissions:\n      contents: read\n", "    permissions: write-all\n"))
        self.assertTrue(any("`build`" in x and "write-all" in x for x in e), e)
        e = self.release_errs(GOOD_RELEASE.replace("permissions: {}\n", "permissions:\n  contents: write\n"))
        self.assertTrue(any("workflow-level" in x for x in e), e)

    def test_release_check_is_not_vacuous(self):
        e = self.release_errs(GOOD_RELEASE.replace(": write", ": read"))
        self.assertTrue(any("vacuous" in x for x in e), e)

    def test_every_publishing_workflow_is_held_to_the_rule(self):
        package = GOOD_RELEASE.replace("      contents: write\n      id-token: write\n", "      packages: write\n")
        self.assertIn("packages: write", package)
        self.assertEqual(self.release_errs(package, "new-image.yml"), [])
        e = self.release_errs(package.replace("docker push x", "docker build ."), "new-image.yml")
        self.assertTrue(any("new-image.yml: job `publish` holds packages write" in x for x in e), e)
        e = self.release_errs(package + "      - uses: actions/cache@55cc834 # v1\n", "new-image.yml")
        self.assertTrue(any("new-image.yml: a step uses a cache" in x for x in e), e)
        # A workflow in which nothing can publish may build and cache as it likes.
        harmless = package.replace("packages: write", "actions: write").replace("docker push x", "cargo build")
        self.assertEqual(self.release_errs(harmless, "new-image.yml"), [])

    def test_a_committing_workflow_is_exempt_for_its_commit_grant_only(self):
        name = selfcheck.COMMITTING_WORKFLOWS[0]
        commits = GOOD_RELEASE.replace("      id-token: write\n", "").replace("docker push x", "npm install --package-lock-only")
        self.assertEqual(self.release_errs(commits, name), [])
        self.assertNotEqual(self.release_errs(commits, "other.yml"), [])
        e = self.release_errs(commits.replace("contents: write", "contents: write\n      packages: write"), name)
        self.assertTrue(any(f"{name}: job `publish` holds packages write" in x for x in e), e)

    def test_a_release_takes_only_the_verified_bun(self):
        fetch = "      - run: scripts/ci/fetch-bun.sh\n"
        self.assertIn(fetch, GOOD_RELEASE)
        for bad in (
            "      - uses: oven-sh/setup-bun@0c5077e51419868618aeaa5fe8019c62421857d6 # v2.2.0\n",
            "      - run: scripts/ci/fetch-bun.sh --or-installed\n",
        ):
            e = self.release_errs(GOOD_RELEASE.replace(fetch, bad))
            self.assertTrue(any("nobody compared" in x for x in e), (bad, e))
        self.assertEqual(self.release_errs(GOOD_RELEASE.replace(fetch, "      - run: scripts/ci/fetch-bun.sh --check-pin\n" + fetch)), [])

    def test_bun_installs_are_frozen_and_have_their_lock(self):
        frozen = GOOD_WF.replace("echo hi", "bun install --frozen-lockfile")
        d = self.tree(frozen)
        self.assertTrue(any("bun.lock is not there" in x for x in self.errs(selfcheck.check_bun_lock, d)))
        os.makedirs(os.path.join(d, os.path.dirname(selfcheck.TAP_LOCK)))
        with open(os.path.join(d, selfcheck.TAP_LOCK), "w") as fh:
            fh.write("{}\n")
        self.assertEqual(self.errs(selfcheck.check_bun_lock, d), [])
        with open(os.path.join(d, ".github/workflows/x.yml"), "w") as fh:
            fh.write(frozen.replace(" --frozen-lockfile", ""))
        e = self.errs(selfcheck.check_bun_lock, d)
        self.assertEqual(len(e), 1, e)
        self.assertIn("without `--frozen-lockfile`", e[0])
        # no Bun, no lock needed; a comment installs nothing
        self.assertEqual(self.errs(selfcheck.check_bun_lock, self.tree(GOOD_WF + "      # bun install\n")), [])

    def test_build_tools_are_not_taken_by_a_movable_tag(self):
        digest = "@sha256:" + "a" * 64
        buildx = "      - uses: docker/setup-buildx-action@f87e5991a6d7451dcb8d9637bfbc97413f497069 # v4.4.1\n"
        d = self.tree()
        for line, count in (("FROM x\n", 0), ("# syntax=docker/dockerfile:1.7\nFROM x\n", 1), (f"# syntax=docker/dockerfile:1.7{digest}\nFROM x\n", 0)):
            with open(os.path.join(d, "Dockerfile.y"), "w") as fh:
                fh.write(line)
            e = self.errs(selfcheck.check_build_tools, d)
            self.assertEqual(len(e), count, (line, e))
        self.assertEqual(len(self.errs(selfcheck.check_build_tools, self.tree(GOOD_WF + buildx))), 1)
        pinned = buildx + f"        with:\n          driver-opts: image=moby/buildkit:v1{digest}\n"
        self.assertEqual(self.errs(selfcheck.check_build_tools, self.tree(GOOD_WF + pinned)), [])

    def test_a_missing_sha256_is_listed_and_a_present_one_is_not(self):
        here = os.path.dirname(os.path.abspath(__file__))
        d = self.tree()
        os.makedirs(os.path.join(d, "scripts/ci"))
        os.makedirs(os.path.join(d, "crates/kb-core/src"))
        shutil.copy(os.path.join(here, "../../crates/kb-core/src/embed.rs"), os.path.join(d, "crates/kb-core/src"))

        def notices(bun, table, analyzer):
            for file, text in (
                ("scripts/ci/fetch-bun.sh", f'BUN_SHA256="{bun}"\n'),
                ("Dockerfile", "RUN /tmp/kb model download bge-small-en-v1.5\n"),
                ("Dockerfile.rust", f'ARG RUST_ANALYZER_SHA256="{analyzer}"\n'),
                ("crates/kb-core/model-digests.toml", table),
            ):
                with open(os.path.join(d, file), "w") as fh:
                    fh.write(text)
            return selfcheck.pending(d)

        found = notices("", "", "")
        for needle in ("Bun has no", "rust-analyzer has no", "model bge-small-en-v1.5 is baked into the published image", "model bge-base-en-v1.5 has no"):
            self.assertEqual(len([x for x in found if needle in x]), 1, (needle, found))
        found = notices("a" * 64, '[[model]]\nname = "bge-small-en-v1.5"\n', "a" * 64)
        self.assertFalse([x for x in found if "Bun" in x or "rust-analyzer" in x or "bge-small-en-v1.5" in x], found)
        self.assertTrue(found)

    def test_a_release_may_not_use_a_cache(self):
        for action in ["actions/cache@55cc834", "actions/cache/restore@55cc834", "Swatinem/rust-cache@c8037a8"]:
            for indent_job in ("  publish:\n", None):
                step = f"      - uses: {action} # v1\n"
                wf = GOOD_RELEASE.replace(indent_job, step + indent_job) if indent_job else GOOD_RELEASE + step
                e = self.release_errs(wf)
                self.assertTrue(any("uses a cache" in x for x in e), (action, e))
        for setting in ["persist-credentials: false", "package-manager-cache: false", 'KB_TMUX_REBUILD: "1"']:
            e = self.release_errs(GOOD_RELEASE.replace(setting, "other: x"))
            self.assertTrue(any(setting in x for x in e), (setting, e))

    def test_nextest_leg_matrix_must_match_the_legs_toml(self):
        d = self.tree()
        os.makedirs(os.path.join(d, "ci"))

        def errs_for(wf=LEGS_WF, toml=LEGS_TOML):
            with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as fh:
                fh.write(wf)
            with open(os.path.join(d, "ci/nextest-legs.toml"), "w") as fh:
                fh.write(toml)
            return self.errs(selfcheck.check_nextest_legs, d)

        self.assertEqual(errs_for(), [])
        # a trailing comment and quoted names are still the same matrix
        self.assertEqual(errs_for(LEGS_WF.replace("leg: [unit, cli, rest]", "leg: ['unit', \"cli\", rest]  # see ci/nextest-legs.toml")), [])
        for label, wf, needle in [
            ("missing leg", LEGS_WF.replace("[unit, cli, rest]", "[unit, cli]"), "matrix is `leg: [unit, cli]`"),
            ("reordered legs", LEGS_WF.replace("[unit, cli, rest]", "[cli, unit, rest]"), "same legs, same order"),
            ("extra leg", LEGS_WF.replace("[unit, cli, rest]", "[unit, cli, rest, more]"), "matrix is `leg: [unit, cli, rest, more]`"),
            ("no matrix", LEGS_WF.replace("        leg: [unit, cli, rest]\n", ""), "no single `matrix:`"),
            ("matrix only in a comment", LEGS_WF.replace("        leg: [unit", "        # leg: [unit"), "no single `matrix:`"),
            ("another selection", LEGS_WF.replace("--exclude slow", "--exclude other"), "literal package selection"),
            ("no args call", LEGS_WF.replace("nextest-legs.py args main", "nextest-legs.py legs main"), "nextest-legs.py args main"),
            ("args call of a longer-named lane", LEGS_WF.replace("args main ", "args main-2 "), "nextest-legs.py args main"),
            ("args call only in a comment", LEGS_WF.replace("        run: echo", "        # run: echo"), "nextest-legs.py args main"),
            ("job renamed", LEGS_WF.replace("  main-test:", "  other-test:"), "job `main-test`"),
        ]:
            e = errs_for(wf)
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(needle, e[0], label)
        # the toml side: a leg added there and not to the matrix, a lane that names no job
        e = errs_for(toml=LEGS_TOML + '[[lane.main.leg]]\nname = "heavy"\n')
        self.assertTrue(any("has `leg: [unit, cli, rest, heavy]`" in x for x in e), e)
        e = errs_for(toml=LEGS_TOML.replace('job = "main-test"\n', ""))
        self.assertTrue(any("needs `job`" in x for x in e), e)
        self.assertTrue(any("vacuous" in x for x in errs_for(toml="# nothing\n")))
        # a lane that declares a bundle must generate it before it asks for the targets
        bundled = LEGS_TOML + '[lane.main.bundle]\npackages = ["server"]\n'
        args_line = '        run: echo "targets=$(python3 scripts/ci/nextest-legs.py args main'
        gen_line = '        run: python3 scripts/ci/nextest-legs.py bundle main "${{ matrix.leg }}"\n'
        self.assertIn(args_line, LEGS_WF)
        self.assertEqual(errs_for(LEGS_WF.replace("      - id: leg\n", "      - id: gen\n" + gen_line + "      - id: leg\n"), bundled), [])
        for label, wf in [
            ("no bundle call", LEGS_WF),
            ("bundle call after args", LEGS_WF.replace("      - run: cargo nextest", "      - id: gen\n" + gen_line + "      - run: cargo nextest")),
            ("bundle call of another lane", LEGS_WF.replace("      - id: leg\n", "      - id: gen\n" + gen_line.replace("bundle main", "bundle main-2") + "      - id: leg\n")),
            ("bundle call only in a comment", LEGS_WF.replace("      - id: leg\n", "      # " + gen_line.strip() + "\n      - id: leg\n")),
        ]:
            e = errs_for(wf, bundled)
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn("nextest-legs.py bundle main` before", e[0], label)
        os.remove(os.path.join(d, "ci/nextest-legs.toml"))
        self.assertTrue(any("not found" in x for x in self.errs(selfcheck.check_nextest_legs, d)))

    def test_leg_keyed_steps_must_name_a_leg_of_the_lane(self):
        d = self.tree()
        os.makedirs(os.path.join(d, "ci"))

        def errs_for(wf=LEGS_WF, toml=LEGS_TOML):
            with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as fh:
                fh.write(wf)
            with open(os.path.join(d, "ci/nextest-legs.toml"), "w") as fh:
                fh.write(toml)
            return self.errs(selfcheck.check_nextest_legs, d)

        key = "matrix.leg == 'cli'"
        doc_run = "        run: cargo test --locked --doc --workspace\n"
        self.assertIn(key, LEGS_WF)
        self.assertIn(doc_run, LEGS_WF)
        self.assertEqual(errs_for(), [])
        # a lane whose toml and matrix both have a `server` leg may key a step on it
        server_toml = LEGS_TOML.replace('name = "cli"', 'name = "server"')
        server_wf = LEGS_WF.replace("[unit, cli, rest]", "[unit, server, rest]")
        self.assertEqual(errs_for(server_wf.replace(key, "matrix.leg == 'server'"), server_toml), [])
        # a key that only a comment mentions is not a step condition
        self.assertEqual(errs_for(LEGS_WF.replace("      - name: cargo test --doc\n", "      # was: matrix.leg == 'gone'\n      - name: cargo test --doc\n")), [])
        for label, wf, toml, needle in [
            ("keyed on a leg the toml does not have", LEGS_WF.replace(key, "matrix.leg == 'server'"), LEGS_TOML, "`matrix.leg` `server`"),
            ("legs renamed in the toml and the matrix, the step left behind", server_wf, server_toml, "`matrix.leg` `cli`"),
            ("negated key", LEGS_WF.replace(key, "matrix.leg != 'server'"), LEGS_TOML, "`matrix.leg` `server`"),
            ("operands swapped", LEGS_WF.replace(key, "'server' == matrix.leg"), LEGS_TOML, "`matrix.leg` `server`"),
            ("a second key in another step", LEGS_WF + "      - if: ${{ matrix.leg == 'heavy' }}\n        run: echo\n", LEGS_TOML, "`matrix.leg` `heavy`"),
            ("no doctest step", LEGS_WF.replace(doc_run, "        run: echo\n"), LEGS_TOML, "no `cargo test --doc` step"),
            ("doctest step only named, not run", LEGS_WF.replace(doc_run, "        run: cargo test --locked --workspace\n"), LEGS_TOML, "no `cargo test --doc` step"),
            ("doctest step only in a comment", LEGS_WF.replace(doc_run, "        # run: cargo test --locked --doc --workspace\n        run: echo\n"), LEGS_TOML,
             "no `cargo test --doc` step"),
        ]:
            e = errs_for(wf, toml)
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(needle, e[0], label)
            self.assertIn("`main-test`", e[0], label)
        # every unknown name is reported, once each
        e = errs_for(LEGS_WF.replace(key, "matrix.leg == 'a' || matrix.leg == 'b' || matrix.leg == 'a'"))
        self.assertEqual(len(e), 2, e)

    def gates_tree(self, wf=GATES_WF):
        d = self.tree()
        with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as fh:
            fh.write(wf)
        os.makedirs(os.path.join(d, "scripts/ci"))
        # the real filter script: check_code_jobs also reads its EXACT list
        shutil.copy(os.path.join(os.path.dirname(os.path.abspath(__file__)), "code-changed.sh"), os.path.join(d, "scripts/ci"))
        return d

    def test_no_rust_verdict_is_called_by_exactly_the_audited_jobs(self):
        self.assertEqual(self.errs(selfcheck.check_no_rust_jobs, self.gates_tree()), [])
        lane = _job("embedder-test", "scripts/ci/no-rust.sh", "cargo test", "scripts/ci/no-rust.sh --skip-message")
        fast = _job("build-fast", "scripts/ci/code-changed.sh", "cargo build", "scripts/ci/code-changed.sh --skip-message")
        gate = _job("ci-gate", "scripts/ci/no-rust.sh --skip-message", "python3 scripts/ci/witness.py")
        for label, wf, needle in [
            ("a lane on another filter", GATES_WF.replace(lane, lane.replace("no-rust.sh\n", "code-changed.sh\n")),
             "`embedder-test` does not call scripts/ci/no-rust.sh"),
            ("verdict call only in a comment", GATES_WF.replace(lane, lane.replace("- run: scripts/ci/no-rust.sh\n", "# - run: scripts/ci/no-rust.sh\n")),
             "`embedder-test` does not call scripts/ci/no-rust.sh"),
            ("skip step prints another message", GATES_WF.replace(lane, lane.replace("no-rust.sh --skip-message", "code-changed.sh --skip-message")),
             "`embedder-test` skip step does not use no-rust.sh --skip-message"),
            ("an unaudited job adopts the verdict", GATES_WF.replace(fast, fast.replace("code-changed.sh\n", "no-rust.sh\n")),
             "`build-fast` calls scripts/ci/no-rust.sh"),
            ("the gate computes its own verdict", GATES_WF.replace(gate, gate.replace("no-rust.sh --skip-message", "no-rust.sh")),
             "`ci-gate` may only print"),
            ("a lane is gone", GATES_WF.replace(lane, ""), "job `embedder-test` not found"),
        ]:
            e = self.errs(selfcheck.check_no_rust_jobs, self.gates_tree(wf))
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(needle, e[0], label)

    def test_code_jobs_call_the_filter_in_their_own_lane(self):
        self.assertEqual(self.errs(selfcheck.check_code_jobs, self.gates_tree()), [])
        spa = _job("code-spa", "scripts/ci/code-changed.sh", "npm test", "scripts/ci/code-changed.sh --skip-message")
        test = _job("code-test", "scripts/ci/code-changed.sh --lane rust", "cargo test", "scripts/ci/code-changed.sh --skip-message --lane rust")
        call = "cargo build"  # build-fast's step after its filter call; no other job has it
        for label, wf, needles in [
            ("a node lane on the Rust filter", GATES_WF.replace(spa, spa.replace("code-changed.sh\n", "code-changed.sh --lane rust\n")),
             ["`code-spa` does not call scripts/ci/code-changed.sh", "`code-spa` uses `--lane rust`"]),
            ("a Rust lane on the bare filter", GATES_WF.replace(test, test.replace("code-changed.sh --lane rust\n", "code-changed.sh\n", 1)),
             ["`code-test` does not call scripts/ci/code-changed.sh --lane rust", "`code-test` calls the bare"]),
            ("no skip message", GATES_WF.replace(test, test.replace("code-changed.sh --skip-message --lane rust", "echo skipped")),
             ["`code-test` skip step does not use code-changed.sh --skip-message"]),
            ("build-fast no longer runs the filter of code-e2e", GATES_WF.replace(f"      - run: scripts/ci/code-changed.sh\n      - run: {call}\n", f"      - run: {call}\n"),
             ["`build-fast` does not call scripts/ci/code-changed.sh"]),
            ("build-fast on the Rust filter", GATES_WF.replace(f"code-changed.sh\n      - run: {call}\n", f"code-changed.sh --lane rust\n      - run: {call}\n"),
             ["`build-fast` does not call scripts/ci/code-changed.sh", "`build-fast` uses `--lane rust`"]),
            ("a code job is gone", GATES_WF.replace(spa, ""), ["job `code-spa` not found"]),
        ]:
            e = self.errs(selfcheck.check_code_jobs, self.gates_tree(wf))
            self.assertEqual(len(e), len(needles), (label, e))
            for needle, got in zip(needles, e):
                self.assertIn(needle, got, label)
        # the filter must keep watching the scripts the code-* jobs execute
        for path in ("scripts/ci/free-disk.sh", "scripts/ci/install-protoc.sh",
                     "scripts/check-ts-shadows.sh", "scripts/check-wire-ratchet.sh"):
            d = self.gates_tree()
            script = os.path.join(d, "scripts/ci/code-changed.sh")
            text = open(script, encoding="utf-8").read()
            self.assertIn(f'  "{path}"\n', text)
            with open(script, "w", encoding="utf-8") as fh:
                fh.write(text.replace(f'  "{path}"\n', ""))
            e = self.errs(selfcheck.check_code_jobs, d)
            self.assertEqual(len(e), 1, e)
            self.assertIn(f'no longer lists "{path}"', e[0])

    def test_no_rust_deny_list_must_cover_every_rust_read(self):
        d = self.tree()
        os.makedirs(os.path.join(d, "scripts/ci"))
        os.makedirs(os.path.join(d, "crates/x/src"))

        def errs_for(rs=CLEAN_RS, script=NO_RUST_SH, justfile=None):
            with open(os.path.join(d, "crates/x/src/lib.rs"), "w") as fh:
                fh.write(rs)
            with open(os.path.join(d, "scripts/ci/no-rust.sh"), "w") as fh:
                fh.write(script)
            if justfile is None:
                if os.path.exists(os.path.join(d, "justfile")):
                    os.remove(os.path.join(d, "justfile"))
            else:
                with open(os.path.join(d, "justfile"), "w") as fh:
                    fh.write(justfile)
            return self.errs(selfcheck.check_no_rust_reads, d)

        self.assertEqual(errs_for(), [])
        # each line is appended to the clean file, so it sits on line `at`
        at = CLEAN_RS.count("\n") + 1
        for label, line, rel in [
            ("uncovered include_str!", 'const B: &str = include_str!("../../web/src/new.json");', "web/src/new.json"),
            ("uncovered include in a raw string", 'const B: &str = include_str!(r#"../../web/src/new.json"#);', "web/src/new.json"),
            ("a char literal quote before the read", "fn q() -> (char, &'static str) { ('\"', include_str!(\"../../ui/src/new.css\")) }", "ui/src/new.css"),
            ("CARGO_MANIFEST_DIR-relative read", 'const P: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web-code/new.html");', "web-code/new.html"),
            ("bare path handed to join", 'fn g(root: &std::path::Path) { let _ = root.join("ui/src/tokens.css"); }', "ui/src/tokens.css"),
            ("bare path handed to read_to_string", 'fn g() { let _ = std::fs::read_to_string("tests/e2e/fixtures/a.json"); }', "tests/e2e/fixtures/a.json"),
            ("the parent of a covered directory", 'fn g(root: &std::path::Path) { let _ = root.join("web/src/api"); }', "web/src/api"),
            ("a look-alike of the runtime dist directory", 'fn g(root: &std::path::Path) { let _ = root.join("web/distx/index.html"); }', "web/distx/index.html"),
            ("a look-alike of a covered file", 'const B: &str = include_str!("../../web/src/covered.json.bak");', "web/src/covered.json.bak"),
        ]:
            e = errs_for(CLEAN_RS + line + "\n")
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(f"crates/x/src/lib.rs:{at}: Rust reads `{rel}`", e[0], label)
        # a call broken over two lines is reported at the literal's line
        e = errs_for(CLEAN_RS + "fn g() {\n    let _ = std::fs::read_to_string(\n        \"web/src/new.json\",\n    );\n}\n")
        self.assertEqual(len(e), 1, e)
        self.assertIn(f"crates/x/src/lib.rs:{at + 2}: Rust reads `web/src/new.json`", e[0])

        # the justfile's ts-rs export targets
        export = "types:\n    TS_RS_EXPORT_DIR={{justfile_directory()}}/%s TS_RS_LARGE_INT=number cargo test --lib\n"
        self.assertEqual(errs_for(justfile=export % "web/src/api/generated"), [])
        self.assertEqual(errs_for(justfile="types:\n    # TS_RS_EXPORT_DIR=web-code/src/api/generated\n" + export % "target/ts-export"), [])
        e = errs_for(justfile=export % "web-code/src/api/generated")
        self.assertEqual(len(e), 1, e)
        self.assertIn("justfile:2: TS_RS_EXPORT_DIR `web-code/src/api/generated`", e[0])

        # the script side: lists the scan cannot read, or that cannot work
        self.assertTrue(any("vacuous" in x for x in errs_for(script="#!/usr/bin/env bash\n")))
        self.assertTrue(any("vacuous" in x for x in errs_for(script=NO_RUST_SH.replace("RUST_READ_EXACT=(", "READS=("))))
        e = errs_for(script=NO_RUST_SH.replace('"web/src/covered.json"', '"web/src/covered.json"\n  "schemas/index.json"'))
        self.assertTrue(any("`schemas/index.json` is under none of PREFIXES" in x for x in e), e)
        e = errs_for(script=NO_RUST_SH.replace('"web/src/api/generated/"', '"web/src/api/generated"'))
        self.assertTrue(any("must end with `/`" in x for x in e), e)
        os.remove(os.path.join(d, "scripts/ci/no-rust.sh"))
        self.assertTrue(any("not found" in x for x in self.errs(selfcheck.check_no_rust_reads, d)))

    def test_no_rust_prose_list_must_cover_every_rust_read(self):
        d = self.tree()

        def put(rel, text):
            path = os.path.join(d, rel)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as fh:
                fh.write(text)

        for rel in ("docs/listed.md", "docs/new.md", "docs/research/plan.html", "README.md", "plugins/p/skills/s/SKILL.md"):
            put(rel, "x\n")

        def errs_for(rs=CLEAN_PROSE_RS, script=NO_RUST_PROSE_SH, toml=PROSE_TOML, wf=PROSE_WF, justfile=PROSE_JUST, tool="echo hi\n", crate="x"):
            shutil.rmtree(os.path.join(d, "crates"), ignore_errors=True)
            put(f"crates/{crate}/src/lib.rs", rs)
            put("scripts/ci/no-rust.sh", script)
            put("ci/impact.toml", toml)
            put(".github/workflows/ci.yml", wf)
            put("justfile", justfile)
            put("scripts/ci/tool.sh", tool)
            return self.errs(selfcheck.check_no_rust_prose, d)

        self.assertEqual(errs_for(), [])
        at = CLEAN_PROSE_RS.count("\n") + 1
        for label, line, rel in [
            ("include_str! of an unlisted document", 'const B: &str = include_str!("../../../docs/new.md");', "docs/new.md"),
            ("a joined path", 'fn g() { let _ = repo_root().join("docs/new.md"); }', "docs/new.md"),
            ("joined segment by segment", 'fn g() { let _ = repo_root().join("docs").join("new.md"); }', "docs/new.md"),
            ("a constant opened somewhere else", 'const DOC: &str = "docs/new.md";', "docs/new.md"),
            ("a file in a prose directory", 'const B: &str = include_str!("../../../docs/research/plan.html");', "docs/research/plan.html"),
            ("the top-level readme", 'const B: &str = include_str!("../../../README.md");', "README.md"),
            ("a walk of a directory with documents in it", 'fn g() { let _ = std::fs::read_dir(repo_root().join("docs")); }', "docs"),
        ]:
            e = errs_for(CLEAN_PROSE_RS + line + "\n")
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(f"crates/x/src/lib.rs:{at}: a Rust lane reads `{rel}`", e[0], label)
            # a crate none of the lanes compiles is code-changed.sh's business
            self.assertEqual(errs_for(CLEAN_PROSE_RS + line + "\n", crate="kb-lip"), [], label)

        # the steps, the recipes they call (and those these depend on) and the scripts they run
        for label, kw, where in [
            ("a step", {"wf": PROSE_WF + "      - run: cat docs/new.md\n"}, "ci.yml job `workspace-test`"),
            ("a recipe a called one depends on", {"justfile": PROSE_JUST.replace("cargo test", "cat docs/new.md")}, "justfile recipe `bindings`"),
            ("a script", {"tool": 'cat "$ROOT/docs/new.md"\n'}, "scripts/ci/tool.sh:1"),
        ]:
            e = errs_for(**kw)
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn("a Rust lane reads `docs/new.md`", e[0], label)
            self.assertIn(where, e[0], label)

        # lists the scan cannot read, or that cannot work
        self.assertTrue(any("vacuous" in x for x in errs_for(script=NO_RUST_SH)))
        self.assertTrue(any("vacuous" in x for x in errs_for(toml=PROSE_TOML.replace("[prose]", "[prosa]"))))
        e = errs_for(script=NO_RUST_PROSE_SH.replace('"plugins/"', '"plugins/"\n  "schemas/index.json"'))
        self.assertTrue(any("`schemas/index.json` is no [prose] path" in x for x in e), e)
        e = errs_for(script=NO_RUST_PROSE_SH.replace('"plugins/"', '"plugins/"\n  "docs/gone.md"'))
        self.assertTrue(any("`docs/gone.md` does not exist" in x for x in e), e)
        put("scripts/ci/docs-only.sh", 'PREFIXES=(\n  "docs/research/"\n)\nEXACT=(\n  "CLA.md"\n)\n')
        e = errs_for()
        self.assertEqual(len(e), 1, e)
        self.assertIn("does not cover docs-only.sh's `CLA.md`", e[0])

    def test_playwright_matrix_and_gate_must_match_the_shards_script(self):
        d = self.tree()

        def errs_for(wf, count=2):
            with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as fh:
                fh.write(wf)
            return self.errs(lambda root, errs: selfcheck.check_e2e_shards(root, errs, {"code-e2e": count}), d)

        self.assertEqual(errs_for(SHARDS_WF), [])
        # the same shards on two runners, and six on three
        self.assertEqual(errs_for(SHARDS_WF.replace('["1+2"]', '["1", "2"]')), [])
        self.assertEqual(errs_for(SHARDS_WF.replace('["1+2"]', '["1+6", "2+5", "3+4"]'), 6), [])
        for label, old, new, needle in [
            ("a shard missing from the matrix", '"1+2"', '"1"', "holds each of 1..2 once"),
            ("a shard twice", '"1+2"', '"1+2", "2"', "holds each of 1..2 once"),
            ("a shard the script does not cut", '"1+2"', '"1+2", "3"', "holds each of 1..2 once"),
            ("matrix only in a comment", "        shards: [", "        # shards: [", "holds each of 1..2 once"),
            ("every runner cuts the same shard", 'cut code-e2e --shards "${{ matrix.shards }}"', 'cut code-e2e --shards "1"', "does not call `e2e-pair.py cut"),
            ("a runner runs one shard of its pair", 'run code-e2e --shards "${{ matrix.shards }}"', 'run code-e2e --shards "1"', "does not call `e2e-pair.py run"),
            ("the listing ignores the cut", '--shard="$KB_E2E_SHARD"', '--shard="1/2"', "must be the KB_E2E_SHARD"),
            ("no union", "e2e-shards.py union code-e2e", "e2e-shards.py union e2e", "`e2e-shards.py union code-e2e`"),
            ("a literal part count", "e2e-shards.py count code-e2e", "echo 2", "`e2e-shards.py count code-e2e`"),
            ("a witness over one report", " --parts \"$parts\"", "", "over its shards"),
            ("the union reads an empty output as a skip", UNION_IF, UNION_IF.replace("!= 'false'", "== 'true'"), "`e2e-shards.py union code-e2e` step with `if:"),
            ("the union has no condition", UNION_IF, "      - name: union\n", "`e2e-shards.py union code-e2e` step with `if:"),
            ("no previous report", "gh run download", "echo", "downloads the previous main report"),
            ("the previous report on no push", "github.event_name == 'push' && ", "false && ", "downloads the previous main report"),
            ("a repeated flake passes", " --fail-repeat-flaky", "", "flaky in two main runs"),
            ("the previous report from another directory", "/prev-code/pw", "/prev/pw", "flaky in two main runs"),
            ("the flags are built and not passed", ' "${prev[@]}"', "", "flaky in two main runs"),
            ("the merged report is not uploaded", "name: witness-code-e2e", "name: other", "next main run's previous report"),
            ("job renamed", "  code-e2e:", "  other:", "job `code-e2e`"),
        ]:
            self.assertIn(old, SHARDS_WF, label)
            e = errs_for(SHARDS_WF.replace(old, new))
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(needle, e[0], label)
        # the script's side: one shard more than the matrix
        self.assertTrue(any("holds each of 1..3 once" in x for x in errs_for(SHARDS_WF, 3)))

    def test_an_empty_output_must_not_skip_a_verdict_of_the_gate(self):
        d = self.tree()

        def errs_for(wf):
            with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as fh:
                fh.write(wf)
            return self.errs(selfcheck.check_gate_conditions, d)

        self.assertEqual(errs_for(GATE_WF), [])
        skip = "      - if: ${{ !cancelled() && needs.code-test.outputs.run == 'false' }}\n        run: echo skipped\n"
        self.assertEqual(errs_for(GATE_WF + skip), [])
        for lane, output in selfcheck.GATE_LANES.items():
            for label, new in [("== 'true'", f"{output} == 'true'"), ("a bare output", output), ("!= ''", f"{output} != ''"), ("inverted", f"{output} == 'false'")]:
                e = errs_for(GATE_WF.replace(f"{output} != 'false'", new))
                self.assertTrue(any(f"lane `{lane}`" in x for x in e), (lane, label, e))
            e = errs_for(GATE_WF.replace(f"--lane {lane} ", f'--lane {lane} --only-if "${{{{ {output} }}}}" '))
            self.assertEqual(len(e), 1, (lane, e))
            self.assertIn("--only-if", e[0], lane)
            e = errs_for(GATE_WF.replace(f"--lane {lane} ", "--lane other "))
            self.assertTrue(any(f"lane `{lane}`" in x for x in e), (lane, e))
        # a step that is no witness: the download that feeds one
        e = errs_for(GATE_WF + skip.replace("== 'false'", "== 'true'"))
        self.assertEqual(len(e), 1, e)
        self.assertIn("must compare `needs.code-test.outputs.run` with 'false'", e[0])

    def workflow_errs(self, check, wf):
        d = self.tree()
        with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as fh:
            fh.write(wf)
        return self.errs(check, d)

    def test_a_job_level_skip_needs_the_job_the_producer_and_the_gate_to_agree(self):
        def errs_for(wf=SKIPS_WF, skippable=SKIPS):
            return self.workflow_errs(lambda root, errs: selfcheck.check_job_level_skips(root, errs, skippable), wf)

        self.assertEqual(errs_for(), [])
        code_if = "    if: needs.build-fast.outputs.code_e2e == 'true'\n"
        results = "        run: python3 scripts/ci/gate-results.py\n"
        for label, old, new, needle in [
            ("the job has no `if:`", code_if, "", "`code-e2e` needs the job-level"),
            ("the `if:` only in a comment", code_if, "    # " + code_if.strip() + "\n", "`code-e2e` needs the job-level"),
            ("the job reads another lane's output", code_if, code_if.replace("code_e2e", "e2e"), "`code-e2e` needs the job-level"),
            ("the job runs on anything but 'false'", code_if, code_if.replace("== 'true'", "!= 'false'"), "`code-e2e` needs the job-level"),
            ("the job does not wait for the producer", "    needs: [build-fast]\n" + code_if, code_if, "needs `needs: [build-fast]`"),
            ("a new job with an `if:`", "  lint:\n", "  lint:\n    if: github.event_name == 'push'\n", "`lint` has a job-level `if:`"),
            ("the output is not declared", "      code_e2e: ${{ steps.lanes.outputs.code_e2e }}\n", "", "the output `code_e2e`"),
            ("the output is not written", '            echo "code_e2e=$CODE_E2E"\n', "", "the output `code_e2e`"),
            ("the output is a constant", 'echo "code_e2e=$CODE_E2E"', 'echo "code_e2e=false"', "the output `code_e2e`"),
            ("the output from another verdict", "CODE_E2E: ${{ steps.code_e2e.outputs.run }}", "CODE_E2E: ${{ steps.e2e.outputs.e2e }}", "the output `code_e2e`"),
            ("the filter in the Rust mode", "run: scripts/ci/code-changed.sh\n", "run: scripts/ci/code-changed.sh --lane rust\n", "the output `code_e2e`"),
            ("the filter's step renamed", "        id: code_e2e\n", "        id: filter\n", "the output `code_e2e`"),
            ("the verdict of another lane", "impact.py verdict e2e ", "impact.py verdict term-e2e ", "the output `e2e`"),
            ("the gate reads no results", results, "        run: echo\n", "nothing else reads the job results"),
            ("the gate's exit status is dropped", results, results.rstrip("\n") + " || true\n", "nothing else reads the job results"),
            ("the gate may fail", results, "        continue-on-error: true\n" + results, "nothing else reads the job results"),
            ("the results of one job", "toJSON(needs)", "toJSON(needs.build-fast)", "nothing else reads the job results"),
            ("a red verdict hides the results", "        if: ${{ always() }}\n", "", "nothing else reads the job results"),
        ]:
            self.assertIn(old, SKIPS_WF, label)
            e = errs_for(SKIPS_WF.replace(old, new))
            self.assertEqual(len(e), 1, (label, e))
            self.assertIn(needle, e[0], label)
        for label, skippable, needle in [
            ("the gate does not accept the skip", {"e2e-shard": "e2e"}, "`code-e2e` has a job-level `if:`"),
            ("the gate accepts it on another output", {**SKIPS, "code-e2e": "e2e"}, "`code-e2e` needs the job-level"),
            ("the gate accepts a job that never skips", {**SKIPS, "lint": "e2e"}, "`lint` needs the job-level"),
            ("the gate names no job", {**SKIPS, "gone": "e2e"}, "names `gone`, which is not a job"),
        ]:
            self.assertTrue(any(needle in x for x in errs_for(skippable=skippable)), label)

    def test_generated_types_are_one_step_that_can_fail_its_job(self):
        wf = "name: x\njobs:\n" + "".join(f"  {job}:\n    steps:\n      - name: types\n        run: {recipe}\n" for job, recipe in selfcheck.GENERATED_TYPES.items())
        self.assertEqual(self.workflow_errs(selfcheck.check_generated_types, wf), [])
        for job, recipe in selfcheck.GENERATED_TYPES.items():
            run = f"        run: {recipe}\n"
            for label, new in [("gone", "        run: echo\n"), ("only in a comment", f"        # run: {recipe}\n"), ("may fail", "        continue-on-error: true\n" + run)]:
                e = self.workflow_errs(selfcheck.check_generated_types, wf.replace(run, new))
                self.assertEqual(len(e), 1, (job, label, e))
                self.assertIn(f"`{job}` needs exactly one step `run: {recipe}`", e[0], label)

    def test_local_embedder_is_used_only_where_the_embedder_lane_tests(self):
        root = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, root)
        os.makedirs(os.path.join(root, "crates/kb-core/src"))

        def errors(name, text):
            with open(os.path.join(root, "crates/kb-core/src", name), "w", encoding="utf-8") as f:
                f.write(text)
            errs = []
            selfcheck.check_local_embedder(root, errs)
            return "\n".join(errs)

        gate = '#[cfg(feature = "local-embedder")]\nfn f() {}\n'
        self.assertEqual(errors("embed.rs", gate), "")
        self.assertEqual(errors("other.rs", '// the `local-embedder` feature\n'), "")
        self.assertIn("crates/kb-core/src/other.rs", errors("other.rs", gate))

    def test_ci_profiles_hold_one_plain_table_per_workspace_crate(self):
        def errors(toml, file="ci/dev-profile.toml"):
            root = tempfile.mkdtemp()
            self.addCleanup(shutil.rmtree, root)
            os.makedirs(os.path.join(root, "ci"))
            for crate in ("alpha", "beta"):
                os.makedirs(os.path.join(root, "crates", crate))
                with open(os.path.join(root, "crates", crate, "Cargo.toml"), "w", encoding="utf-8") as f:
                    f.write(f'[package]\nname = "{crate}"\n')
            with open(os.path.join(root, file), "w", encoding="utf-8") as f:
                f.write(toml)
            errs = []
            selfcheck.check_ci_profiles(root, errs)
            return "\n".join(errs)

        alpha = "[profile.dev.package.alpha]\nopt-level = 0\ndebug = false\n"
        beta = "[profile.dev.package.beta]\ndebug = false\n"
        self.assertEqual(errors(alpha + beta), "")
        self.assertIn("`beta` has no table", errors(alpha))
        self.assertIn("`*` is not a workspace crate", errors(alpha + beta + '[profile.dev.package."*"]\nopt-level = 1\n'))
        self.assertIn("`beta` sets more than", errors(alpha + beta + "debug-assertions = false\n"))
        self.assertIn("must hold only", errors("[profile.dev]\nopt-level = 0\n" + alpha + beta))
        self.assertIn("must hold only", errors(alpha + beta + '[build]\nrustflags = ["-Awarnings"]\n'))

        fast = "ci/fast-profile.toml"
        good = "".join(f"[profile.fast.package.{c}]\nopt-level = 0\ncodegen-units = 256\n" for c in ("alpha", "beta"))
        self.assertEqual(errors(good, fast), "")
        self.assertIn("ci/fast-profile.toml: `beta` sets more than", errors(good + "debug-assertions = true\n", fast))
        self.assertIn("must hold only [profile.fast.package.<crate>]", errors(alpha + beta, fast))

    def test_the_real_tree_passes(self):
        root = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
        self.assertEqual(selfcheck.run(root, datetime.date.today()), [])


if __name__ == "__main__":
    unittest.main(verbosity=1)
