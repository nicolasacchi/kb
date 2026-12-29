//! SEC-17 — the source-scan lint that keeps the `Revspec`/`RefRange`
//! newtypes from decaying back into a convention.
//!
//! # This test's contract, stated plainly
//!
//! It is a SOURCE SCAN with an allowlist, not a dataflow analysis. It
//! cannot prove that no unvalidated `String` reaches `git`; nothing short
//! of a real taint analysis could, and this crate is not going to grow
//! one. What it CAN do — and what makes it worth its weight, in the spirit
//! of `schema::drift` — is make the surface it guards **impossible to grow
//! silently**:
//!
//! 1. The set of files that spawn a `git` subprocess is PINNED. Adding a
//!    new one fails this test with a message telling the author to make
//!    the new site take `Revspec`/`RefRange` and then add the file here —
//!    so a new git-spawning module is a reviewed decision, not a diff
//!    nobody read.
//! 2. The VALIDATION PREDICATE exists in exactly one place. Any file other
//!    than `git/revspec.rs` that re-implements the `starts_with('-')` +
//!    `contains("..")` shape is a second validator, and a second validator
//!    is how the two drift. (`history::reject_dash_prefixed` is the ONE
//!    named exception, and its own doc says why: git permits a ref whose
//!    NAME starts with `-`, so a name read out of `for-each-ref` still
//!    needs a check a type cannot give it.)
//! 3. Every git invocation that passes a caller-supplied PATHSPEC puts
//!    `--` before it.
//! 4. Network-capable git verbs may appear (argv-shaped) only in
//!    `NETWORK_GIT_FILES`, and there only at a bounded door
//!    (`run_git_bounded` or `StoreGit`), with one documented local-path
//!    exception in `checkout.rs`. Same scan-not-proof caveat: a verb in a
//!    variable or a `const` slips through, and that is stated, not fixed.
//! 5. Production code builds a `git` command in exactly two files:
//!    `git/spawn.rs` (`user_git`, which turns off every program a
//!    repository's configuration can name) and `review_store/git.rs`
//!    (`StoreGit`, which does the same and clears the environment).
//! 6. Production code reaches the blocking pool only through
//!    `exec::spawn_blocking`, which takes the request along. git started
//!    behind a bare `tokio::task::spawn_blocking` would count as background
//!    work: it gets the long limits and outlives the client that asked.
//!
//! Failure of any of the six is a real signal; passing all six is not
//! a proof. That asymmetry is the honest description of what a source-scan
//! lint buys, and it is written here rather than in a commit message so
//! the next person to extend it knows what they are extending.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src dir").flatten() {
        let p = entry.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

/// `needle` appears on a line that is not a comment.
///
/// Line-oriented, and that is the whole of its cleverness: it strips lines
/// whose first non-space characters are `//` (ordinary comments AND `///`
/// doc comments) and then looks for the needle. It does not parse Rust, so
/// it would still see a needle inside a string literal or a `/* */` block
/// — neither of which this crate's guards use.
///
/// Needed because the two sites this lint CAUGHT (`checkout.rs`,
/// `behavioral/ingest.rs`) were migrated onto `Revspec` and now carry
/// comments *explaining* the removed `starts_with('-')` guard. A scan that
/// cannot tell code from prose about code punishes the fix it asked for.
fn contains_outside_comments(src: &str, needle: &str) -> bool {
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .any(|l| l.contains(needle))
}

fn rel(p: &Path) -> String {
    p.strip_prefix(src_root())
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Every file allowed to spawn `git`, through the shared `user_git` or (in
/// `git/spawn.rs`, `review_store/git.rs` and test fixtures) directly.
/// Growing this list is the reviewed decision this test exists to force —
/// see the module doc.
const GIT_SPAWNING_FILES: &[&str] = &[
    "blame/incremental.rs",
    // The history of many lines of one file. No caller-supplied REF: the
    // revisions are `HEAD` and shas git printed itself. The caller-supplied
    // PATH goes after `--` (asserted below), or behind a sha or a line range
    // in one argv entry (`<sha>:<path>`, `-L1,:<path>`).
    "blame/lineage.rs",
    "blame/mod.rs",
    "blame/timeline.rs",
    "behavioral/ingest.rs",
    "checkout.rs",
    "config.rs",
    // Only its `#[cfg(test)]` fixture. The pass itself reads through
    // `history::run_git_raw` and takes no argument from a caller.
    "derived_gc.rs",
    "diff.rs",
    "doclens/remap.rs",
    "doclens/resolve_tests.rs",
    "doclens/sync_tests.rs",
    "git/commit.rs",
    // RS-U4 — `StoreRoot`/`WorkTreeRoot`/`GitCtx`. Production code spawns
    // nothing (it only classifies roots and sets the read-only alternates
    // env on callers' own commands); the `Command::new("git")` is the
    // `#[cfg(test)]` fixture builder (a work tree + an empty bare store).
    "git/roots.rs",
    // SEC-K2 — `user_git`, the shared spawner itself.
    "git/spawn.rs",
    "git/tests.rs",
    // V70-A3X's working-tree status/tree reader. Audited when the lint first
    // caught it: it spawns `git` twice and takes NO caller-supplied REF, so
    // there is nothing for `Revspec`/`RefRange` to wrap. Its one
    // caller-supplied value is a PATHSPEC (`list_worktree_dir`'s `dir`), and
    // it is already passed after an explicit `--`; the other call is a fixed
    // `status --porcelain=v2 -z` with no interpolation. The third
    // `Command::new("git")` in the file is a `#[cfg(test)]` fixture helper.
    "git_status.rs",
    "github.rs",
    "history/branches.rs",
    "history/commit.rs",
    "history/compare.rs",
    "history/file_history.rs",
    // V76-R3d — production code spawns nothing (`run_git_raw`); the only
    // `Command::new("git")` is the `#[cfg(test)]` fixture helper aliased
    // as `StdCommand` (the `file_history.rs` case). Pathspecs go after `--`.
    "history/scrub.rs",
    "history/merge_check.rs",
    "history/mod.rs",
    // V75-M3's conflict radar. It spawns `git` directly for the same
    // reason `history/merge_check.rs` does and one more: `merge-tree
    // --write-tree` exits 1 for an ordinary conflict (so `run_git_raw`'s
    // any-non-zero-is-a-failure contract would misclassify it), AND every
    // child must carry the SEC-15 scratch-ODB environment, which
    // `run_git_raw` does not set. Both caller-supplied values are
    // `Revspec`s (`?against=` and each enumerated candidate ref); the only
    // other interpolated argv entry is `<tree oid>:<path>`, where the oid
    // is 40 hex characters git itself printed and the path can therefore
    // never be read as a flag.
    "history/radar.rs",
    "history/range_diff.rs",
    "history/scratch.rs",
    "history/stacks.rs",
    "ingest.rs",
    "join/backfill.rs",
    "join/backfill_tests.rs",
    "join/ladder_tests.rs",
    "join/local.rs",
    // V72-H4a's `git.behavior` lane. Audited when the lint caught it: the
    // PRODUCTION code in this file spawns nothing — every one of its four
    // git invocations goes through `history::run_git_raw` — and the only
    // `Command::new("git")` is the `#[cfg(test)]` fixture builder that
    // constructs a synthetic repo, exactly the case `git_status.rs`'s own
    // note records. Its one caller-supplied value is a PATHSPEC (the facts
    // route's `?path=`), passed after an explicit `--` and asserted by
    // `caller_supplied_pathspecs_are_preceded_by_a_double_dash` below; the
    // only other interpolated argv entries are shas the daemon read out of
    // its OWN `git log` output and re-validated as 40 hex characters.
    "lanes/git_behavior.rs",
    // `#[cfg(test)]` fixture helper only (fixed arguments, a temporary repo);
    // the watcher's own listing is in `mirror/reconcile.rs`.
    "mirror/mod.rs",
    "mirror/reconcile.rs",
    "provenance/report.rs",
    "recipes.rs",
    "repo_state.rs",
    // V80-F3 — `review_finding_touches.rs` spawns git ONLY inside its
    // `#[cfg(test)]` fixture helper (`git -C <tmpdir> init/add/commit`, no
    // caller-supplied ref or pathspec); the derivation itself calls the
    // already-audited `diff.rs`/`history::diff_files` with `Revspec`-typed
    // shas. The lint is not cfg-aware, so the file is listed like
    // `git/tests.rs` is.
    "review_finding_touches.rs",
    // v0.44 F9 — `review_since.rs` spawns git ONLY inside its
    // `#[cfg(test)]` fixture helper (`git -C <tmpdir> init/commit/rebase`,
    // no caller-supplied ref or pathspec); production reads go through
    // `diff::diff_range_u0` with two daemon-minted patchset shas that
    // `patchset_hunks` checks are 40-hex first, and no pathspec at all.
    "review_since.rs",
    // RS-U2 — the internal review store's hardened spawner: the ONLY git
    // spawn in this crate that may carry a credential. `env_clear()` +
    // allowlist, `-c` hardening, process-group timeouts, redacted stderr,
    // argv built solely from static flags and validated atoms
    // (`review_store::url::{RemoteName, RefName, FetchRefspec, RemoteUrl}`,
    // `Revspec`), with dynamic positionals after `--end-of-options`. Its
    // URL/ref validators check for option-shaped values by POSITIVE grammar
    // (fixed scheme / `git@` / `/` prefix, `Revspec::parse` for ref names),
    // so the dash predicate still lives in `git/revspec.rs` alone. See
    // `review_store_spawns_only_through_its_hardened_sites` below for the
    // extra invariants this directory carries.
    "review_store/git.rs",
    // RS-U2 — `#[cfg(test)]` fixture repos + raw-push/hostile-config probes.
    "review_store/git/tests.rs",
    // RS-U3 — `#[cfg(test)]` fixture clones for the seeding/registration
    // tests (synthetic acme/widgets; no caller-supplied values).
    "review_store/seed/tests.rs",
    // RS-U6 — `#[cfg(test)]` fixtures for the base model: a local bare
    // "forge" (synthetic acme/widgets, `refs/pull/<n>/head` pushed by hand),
    // a member clone and an author clone. Production base-model code spawns
    // nothing: it goes through `StoreGit` and the `reviews.rs` helpers.
    "review_base/tests.rs",
    // RS-U9 — `#[cfg(test)]` fixture clones + loose-blob/pack-objects
    // helpers for the maintenance/GC/backup-bundle/restore-guard tests
    // (synthetic acme/widgets; no caller-supplied values). Production code
    // in `review_store/maint.rs` spawns nothing directly — every git call
    // goes through the already-audited `StoreGit`.
    "review_store/maint/tests.rs",
    // RS-U10b — `#[cfg(test)]` fixtures for `review sync`'s store path
    // (the same synthetic acme/widgets forge + member + author clones as
    // `review_base/tests.rs`). `review_sync.rs` itself spawns nothing.
    "review_sync/tests.rs",
    "reviews.rs",
    "scip.rs",
    "sessiondiff/git_diff.rs",
    "sessiondiff/session_diff_tests.rs",
    "sink.rs",
    "agentview/impact.rs",
    // V76-R3b — worktree lifecycle (create/lock/unlock/repair/prune/
    // remove). Audited when added: every caller-supplied PATH is passed
    // after an explicit `--` via `run_git_path`; every caller-supplied
    // branch is a `Revspec`; lock `--reason=` is a single argv entry so a
    // reason cannot be option-parsed. Fixture helpers under `#[cfg(test)]`
    // also spawn `git`. Classify itself shells only through
    // `workspace::common_dir`/`root_commit` (`history::run_git_raw`).
    "worktrees.rs",
    // V76-B3 — `#[cfg(test)]` fixture helpers only (a throwaway repo for the
    // patchset-tree resolution tests); production resolution reads blobs
    // through gix (`git/blob.rs`), spawning nothing.
    "prose_refs/tests.rs",
    // `#[cfg(test)]` fixture only: fixed arguments, one commit in a temporary
    // repo, for the question at a rev. `usages.rs` itself spawns nothing.
    "usages_answers_tests.rs",
];

#[test]
fn the_set_of_git_spawning_files_is_pinned() {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    let found: BTreeSet<String> = files
        .iter()
        .filter(|p| {
            std::fs::read_to_string(p)
                .map(|s| {
                    contains_outside_comments(&s, "Command::new(\"git\")")
                        || contains_outside_comments(&s, "user_git(")
                })
                .unwrap_or(false)
        })
        .map(|p| rel(p))
        .collect();
    let allowed: BTreeSet<String> = GIT_SPAWNING_FILES.iter().map(|s| s.to_string()).collect();

    let added: Vec<&String> = found.difference(&allowed).collect();
    assert!(
        added.is_empty(),
        "SEC-17: these files newly spawn `git`: {added:?}\n\
         Make every CALLER-SUPPLIED ref/range argument a `crate::git::Revspec` \
         or `RefRange` (their only constructors are the validator), put `--` \
         before any caller-supplied pathspec, then add the file to \
         GIT_SPAWNING_FILES in this test."
    );
    let removed: Vec<&String> = allowed.difference(&found).collect();
    assert!(
        removed.is_empty(),
        "SEC-17: these files no longer spawn `git` — drop them from \
         GIT_SPAWNING_FILES so the list keeps meaning something: {removed:?}"
    );
}

#[test]
fn production_git_calls_go_through_a_spawner_that_disables_repository_programs() {
    let direct: Vec<String> = production_sources()
        .into_iter()
        .filter(|(_, src)| contains_outside_comments(src, "Command::new(\"git\")"))
        .map(|(r, _)| r)
        .collect();
    assert_eq!(
        direct,
        ["git/spawn.rs", "review_store/git.rs"],
        "SEC-K2: build the command with `crate::git::user_git(root, args)`. A bare \
         `Command::new(\"git\")` lets the repository's own configuration choose hooks, \
         a filesystem monitor and diff programs to run."
    );
}

#[test]
fn blocking_work_takes_its_request_along() {
    let direct: Vec<String> = production_sources()
        .into_iter()
        .filter(|(_, src)| contains_outside_comments(src, "task::spawn_blocking("))
        .map(|(r, _)| r)
        .collect();
    assert_eq!(
        direct,
        ["exec.rs"],
        "use `crate::exec::spawn_blocking(f)` instead of tokio's: only then is git started in \
         `f` stopped when the client leaves, and does a limit it reaches show in the reply."
    );
}

#[test]
fn the_revspec_validation_predicate_lives_in_exactly_one_place() {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    // The shape of a hand-rolled revspec guard: a leading-dash rejection.
    // `git/revspec.rs` owns it; `history/mod.rs` keeps ONE documented
    // exception for repo-ENUMERATED names (see its doc).
    //
    // This test found two more on its first run — `checkout::switch_repo`
    // (the daemon's first sanctioned working-tree mutation, whose target
    // is a request-body field) and `behavioral::ingest::commit_reachable`
    // — and both were migrated onto `Revspec` rather than added here. A
    // lint whose failure mode is "extend the allowlist" is a lint that
    // stops meaning anything.
    const OWNER: &str = "git/revspec.rs";
    const EXCEPTION: &str = "history/mod.rs";
    let offenders: Vec<String> = files
        .iter()
        .filter(|p| {
            let r = rel(p);
            r != OWNER && r != EXCEPTION
        })
        .filter(|p| {
            std::fs::read_to_string(p)
                .map(|s| contains_outside_comments(&s, "starts_with('-')"))
                .unwrap_or(false)
        })
        .map(|p| rel(p))
        .collect();
    assert!(
        offenders.is_empty(),
        "SEC-17: a second revspec validator in {offenders:?}. The predicate \
         belongs to `git::revspec::Revspec::parse` — call it (or take the \
         type) rather than re-deriving the rule."
    );
}

#[test]
fn caller_supplied_pathspecs_are_preceded_by_a_double_dash() {
    // The two helpers that take BOTH a revspec and a caller-supplied path
    // in one argv. Asserted on the source rather than by execution because
    // the failure mode is silent (git re-reads the path as a revspec, or
    // vice versa) and only shows up on a pathological filename.
    let diff = std::fs::read_to_string(src_root().join("diff.rs")).unwrap();
    let sep = diff
        .find("args.push(\"--\");")
        .expect("diff_file separates pathspecs with `--`");
    let path_push = diff
        .find("args.push(path);")
        .expect("diff_file pushes the pathspec");
    assert!(
        sep < path_push,
        "diff_file must push `--` BEFORE the pathspec"
    );

    let fh = std::fs::read_to_string(src_root().join("history/file_history.rs")).unwrap();
    assert!(
        fh.contains("\"--\""),
        "file_history must separate its pathspec with `--`"
    );

    // V72-H4a — `lanes/git_behavior.rs` takes a caller-supplied PATH
    // (`?path=` off the facts route) into two `git log` invocations. It
    // spawns nothing itself (every call goes through
    // `history::run_git_raw`, which is why it is absent from
    // GIT_SPAWNING_FILES), but the pathspec rule is about ARGV, not about
    // who spawns — so it is asserted here beside the other two.
    let gb = std::fs::read_to_string(src_root().join("lanes/git_behavior.rs")).unwrap();
    let sep = gb
        .find("\"--\",")
        .expect("git_behavior separates its pathspec with `--`");
    let path_arg = gb
        .find("            path,")
        .expect("git_behavior passes the caller-supplied path as an argv entry");
    assert!(
        sep < path_arg,
        "git_behavior must push `--` BEFORE the pathspec"
    );

    // V75-M3 — `history/facts.rs` takes a caller-supplied PATH
    // (`touches:<path>`, off the branch-facts route's kbcq/1 query) into a
    // `git diff --name-only <range> -- <path>`. It spawns nothing itself
    // (every call goes through `history::run_git_raw`, which is why it is
    // absent from GIT_SPAWNING_FILES), but the pathspec rule is about
    // ARGV, not about who spawns.
    //
    // Asserted on the WHITESPACE-STRIPPED source rather than on two
    // `find` offsets: this argv is one short slice literal that rustfmt is
    // free to keep on one line or break across five, and an assertion that
    // fails on FORMATTING is the failure mode `contains_outside_comments`
    // above already exists to avoid.
    let facts: String = std::fs::read_to_string(src_root().join("history/facts.rs"))
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        facts.contains("\"--\",path]"),
        "facts::touches_path must place `--` immediately before its caller-supplied pathspec"
    );

    // `blame/lineage.rs` gives the caller-supplied PATH to one `git diff` and
    // one `git log`.
    let lineage: String = std::fs::read_to_string(src_root().join("blame/lineage.rs"))
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    for argv in ["&[\"HEAD\",\"--\",path]", "&[from,\"--\",path]"] {
        assert!(
            lineage.contains(argv),
            "blame/lineage must place `--` immediately before its caller-supplied pathspec: {argv}"
        );
    }

    // `blame/timeline.rs` is the ONE documented non-case: it embeds the
    // path inside `-L<start>,<end>:<path>`, an option VALUE rather than a
    // pathspec position, so `--` neither applies nor helps. Recorded here
    // so the next reader does not "fix" it.
    let tl = std::fs::read_to_string(src_root().join("blame/timeline.rs")).unwrap();
    assert!(
        tl.contains("\"-L{},{end}:{path}\""),
        "blame/timeline still embeds its path in `-L`; revisit the `--` \
         exception recorded in this test if that changed"
    );

    // V76-R3b — every caller-supplied worktree PATH is preceded by `--`
    // inside `run_git_path` (create/lock/unlock/repair/remove).
    let wt: String = std::fs::read_to_string(src_root().join("worktrees.rs"))
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        wt.contains("args.push(\"--\");args.push(path_s.as_ref());"),
        "worktrees::run_git_path must push `--` immediately before its caller-supplied path"
    );

    // V76-R3d — `history/scrub.rs` takes a caller-supplied PATH into
    // `git log --follow … -- <path>` (one walk, `collect_stops`). The
    // floor is derived from that walk (`file_floor(stops: &[Stop])`), so
    // there is no second git invocation to lint — pin that it stays pure.
    let scrub = std::fs::read_to_string(src_root().join("history/scrub.rs")).unwrap();
    let sep = scrub
        .find("args.push(\"--\");")
        .expect("collect_stops separates its pathspec with `--`");
    let path_push = scrub
        .find("args.push(path);")
        .expect("collect_stops pushes the pathspec");
    assert!(
        sep < path_push,
        "collect_stops must push `--` BEFORE the pathspec"
    );
    assert!(
        scrub.contains("fn file_floor(stops: &[Stop])"),
        "file_floor must derive the floor from the followed walk, never a second git call"
    );
}

/// Strip a file's `#[cfg(test)]` tail (inline test modules are allowed to
/// spawn fixtures) — every `review_store` file keeps its tests last.
fn non_test_part(src: &str) -> &str {
    [
        "#[cfg(test)]\nmod tests",
        "#[cfg(test)]\npub(crate) mod tests",
    ]
    .iter()
    .filter_map(|m| src.find(m))
    .min()
    .map_or(src, |i| &src[..i])
}

#[test]
fn review_store_spawns_only_through_its_hardened_sites() {
    // RS-U2. `review_store/` is where credentials meet subprocesses, so it
    // carries three invariants beyond GIT_SPAWNING_FILES:
    //
    // 1. Only `git.rs` (StoreGit) and `cred.rs` (GhCli) construct a
    //    `Command` in production code, and both clear the environment.
    // 2. No production code builds a push-family argv: the store never
    //    writes to a remote (README §8). `git.rs`'s run-time refusal list
    //    (`WRITE_TO_REMOTE`) must stay in place too.
    // 3. The token pipe is created CLOEXEC (`pipe2(…, O_CLOEXEC)`), so no
    //    concurrently spawned child outside the git tree can inherit it.
    let dir = src_root().join("review_store");
    let mut files = Vec::new();
    rust_files(&dir, &mut files);
    assert!(!files.is_empty(), "review_store/ moved? update this lint");
    for p in &files {
        let r = rel(p);
        if r.ends_with("/tests.rs") {
            continue;
        }
        let src = std::fs::read_to_string(p).unwrap();
        let body = non_test_part(&src);
        if contains_outside_comments(body, "Command::new(") {
            assert!(
                r == "review_store/git.rs" || r == "review_store/cred.rs",
                "RS-U2: {r} spawns a process; route it through StoreGit or GhCli"
            );
            assert!(
                contains_outside_comments(body, ".env_clear()"),
                "RS-U2: {r} spawns without env_clear()"
            );
        }
        for push in [
            "GitArgs::new(\"push\")",
            "GitArgs::new(\"send-pack\")",
            "GitArgs::new(\"receive-pack\")",
        ] {
            assert!(
                !contains_outside_comments(body, push),
                "RS-U2: {r} builds a push-family argv ({push}); the store never pushes"
            );
        }
    }
    let git = std::fs::read_to_string(dir.join("git.rs")).unwrap();
    assert!(
        git.contains(
            "const WRITE_TO_REMOTE: &[&str] = &[\"push\", \"send-pack\", \"receive-pack\"];"
        ),
        "RS-U2: StoreGit's run-time push refusal list changed"
    );
    assert!(
        git.contains("libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC)"),
        "RS-U2: the credential pipe must be created O_CLOEXEC"
    );
}

/// RS-U4 — the review-store type split (`git::roots`) makes every caller of
/// `files_changed`/`read_blob_text`/`run_git_raw`/`read_repo_file`/
/// `reviews::run_git` classify its root or fail to compile. Two review
/// reads never pass through any of those functions — they open a
/// `GitRepo` straight onto the user clone — so no type can catch them:
///
/// * `prose_refs.rs` resolves `[[code:…]]` refs against a patchset tip via
///   `Store::repo_root(id)` + `GitRepo::open`;
/// * `refs_typeahead.rs` lists `refs/kbc/*` via `GitRepo::list_kbc_refs`.
///
/// This is the manual tripwire for them: the set of files reaching either
/// door is PINNED. A new file on either list fails with instructions; a
/// file dropping off (because it was migrated onto `GitCtx`) fails too, so
/// the list is shrunk deliberately rather than silently rotting.
#[test]
fn review_store_bypass_tripwire() {
    fn files_with(needle: &str, skip: &[&str]) -> BTreeSet<String> {
        let mut files = Vec::new();
        rust_files(&src_root(), &mut files);
        files
            .iter()
            .filter(|p| {
                std::fs::read_to_string(p)
                    .map(|s| {
                        s.lines()
                            .filter(|l| !l.trim_start().starts_with("//"))
                            .filter(|l| !skip.iter().any(|k| l.contains(k)))
                            .any(|l| l.contains(needle))
                    })
                    .unwrap_or(false)
            })
            .map(|p| rel(p))
            .collect()
    }

    // `Store::repo_root(id)` — the user clone's path, straight from the DB.
    // ingest.rs, resolve.rs and usages.rs are WORK-TREE reads (indexing, the
    // live file, which files have a name in their text); prose_refs.rs is the
    // known REVIEW bypass.
    let repo_root_callers = files_with(".repo_root(", &["fn repo_root("]);
    let expected: BTreeSet<String> = ["ingest.rs", "prose_refs.rs", "resolve.rs", "usages.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        repo_root_callers, expected,
        "RS-U4 tripwire: the set of files calling `Store::repo_root(id)` changed. \
         A review/PR read must build a `git::roots::GitCtx` (GitCtx::for_repo / \
         resolve_entry) instead of opening the user clone; a genuine work-tree \
         read may be added here with a one-line classification."
    );

    // `GitRepo::list_kbc_refs()` — `refs/kbc/*` enumerated in the user
    // clone. `reviews::list_kbc_refs(root)` (typed) is a different fn.
    let kbc_ref_listers = files_with(".list_kbc_refs()", &["fn list_kbc_refs("]);
    let expected: BTreeSet<String> = ["refs_typeahead.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        kbc_ref_listers, expected,
        "RS-U4 tripwire: the set of files listing `refs/kbc/*` through an \
         untyped `GitRepo` changed. Review refs live in the review store once \
         it is ready — go through `git::roots::GitCtx`."
    );

    // The two known bypass sites stay marked in the source, so a reader
    // at the site sees the same warning this test gives.
    for f in ["prose_refs.rs", "refs_typeahead.rs"] {
        let src = std::fs::read_to_string(src_root().join(f)).unwrap();
        assert!(
            src.contains("RS-U4 bypass"),
            "{f} lost its `RS-U4 bypass` marker comment"
        );
    }
}

// ---------------------------------------------------------------------
// AH11 - network-capable git verbs and the doors they may pass through.
// ---------------------------------------------------------------------

/// Git verbs that can cross the network (or hand out credentials).
const NETWORK_VERBS: &[&str] = &[
    "fetch",
    "ls-remote",
    "clone",
    "push",
    "pull",
    "remote",
    "credential",
    "send-pack",
    "receive-pack",
];

/// The 1-based original line numbers (and verbs) where `src` spells a
/// network verb in an argv-shaped position. Comment lines are skipped.
///
/// This is deliberately NOT a bare `"v"` substring scan: that would
/// false-positive on stage labels (`stage: "fetch",` in the review job
/// module, `set_stage(&job, "fetch")` in the sync module), enum labels
/// (`Self::Push => "push",` in the review base module) and JSON keys
/// (`"fetch": {` in the review store routes). The recognised shapes are a
/// bare `"v",` element of a multi-line arg list, an inline slice `["v"`,
/// a call opener `("v"`, and `"v".to_string()`.
///
/// The `f("v"` / `x["v"` shapes still over-match some non-argv code (for
/// example a `key("fetch")` helper in the review store git module), which
/// is harmless only while that file is pinned for real argv. A verb held
/// in a variable or a `const` is not seen at all.
fn network_verb_lines(src: &str) -> Vec<(usize, &'static str)> {
    let mut out = Vec::new();
    for (i, line) in src.lines().enumerate() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        for v in NETWORK_VERBS {
            let q = format!("\"{v}\"");
            if line.trim() == format!("{q},")
                || line.contains(&format!("[{q}"))
                || line.contains(&format!("({q}"))
                || line.contains(&format!("{q}.to_string()"))
            {
                out.push((i + 1, *v));
            }
        }
    }
    out
}

/// Every production `.rs` under `src/`, keyed by its source-relative path,
/// with whole-file test modules excluded and inline test tails truncated
/// (truncation is at the tail, so line numbers stay the original ones).
fn production_sources() -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|p| {
            let r = rel(p);
            if r == "tests.rs"
                || r.ends_with("/tests.rs")
                || r.ends_with("_tests.rs")
                || r.starts_with("tests/")
                || r.contains("/tests/")
            {
                return None;
            }
            let src = std::fs::read_to_string(p).expect("read source file");
            Some((r, non_test_part(&src).to_string()))
        })
        .collect()
}

/// Files that name a network-capable git verb as argv. v0.44 A6.f3/M3: a
/// bare `fetch_pr_ref`/start-pr fetch with no deadline held the job and
/// `repo_guard` for hours. Sorted.
const NETWORK_GIT_FILES: &[&str] = &[
    // DOCUMENTED EXCEPTION: fetch_sha_no_ref is a LOCAL, uncredentialed,
    // ref-less fetch from the review store's own git dir (a filesystem path,
    // never a URL); local git, so no deadline
    "checkout.rs",
    // run_git_bounded itself + fetch_origin_ref, the one fetch into a member's
    // own clone (its destination namespaces are checked there)
    "github.rs",
    // StoreGit: ls-remote of the base remote (LS_REMOTE_TIMEOUT) + a local member-clone fetch (WORK_FETCH_TIMEOUT)
    "review_base/capture.rs",
    // StoreGit, the hardened runner itself (env_clear, WRITE_TO_REMOTE refusal, per-call timeout)
    "review_store/git.rs",
    // StoreGit local bundle fetch (MAINT_TIMEOUT)
    "review_store/maint.rs",
    // StoreGit seed fetches (fetch_stdin, fetch_by_sha), explicit timeouts
    "review_store/seed.rs",
];

/// A NON-comment line with 1-based index in `[n - back, n]` (clamped to
/// the file) contains `needle`.
fn has_within_previous(lines: &[&str], n: usize, back: usize, needle: &str) -> bool {
    let lo = n.saturating_sub(back).max(1);
    (lo..=n).any(|i| {
        lines
            .get(i - 1)
            .is_some_and(|l| !l.trim_start().starts_with("//") && l.contains(needle))
    })
}

#[test]
fn network_git_verbs_appear_only_in_the_pinned_files() {
    let mut found: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    for (r, src) in production_sources() {
        for (_, v) in network_verb_lines(&src) {
            found.entry(r.clone()).or_default().insert(v);
        }
    }
    let have: BTreeSet<&str> = found.keys().map(String::as_str).collect();
    let pinned: BTreeSet<&str> = NETWORK_GIT_FILES.iter().copied().collect();
    let added: Vec<_> = have.difference(&pinned).copied().collect();
    let removed: Vec<_> = pinned.difference(&have).copied().collect();
    assert!(
        added.is_empty(),
        "AH11: these files name a network-capable git verb: {added:?} (verbs: {:?}). Route the call through crate::github::run_git_bounded (one-shot, deadline, own process group) or review_store::StoreGit (GitArgs/GitCall, explicit .timeout(..)), map Timeout to the existing 504 / FailureClass::Timeout, then add the file to NETWORK_GIT_FILES. Do NOT wrap spawn_blocking in tokio::time::timeout. If the hit is not git argv at all, reshape that literal instead of listing a non-git file.",
        added.iter().map(|f| &found[*f]).collect::<Vec<_>>()
    );
    assert!(
        removed.is_empty(),
        "AH11: these files no longer name a network-capable git verb: {removed:?}. Drop them from NETWORK_GIT_FILES so the list keeps meaning something."
    );
}

#[test]
fn network_verbs_in_pinned_files_sit_at_a_bounded_door() {
    let read = |f: &str| {
        let src = std::fs::read_to_string(src_root().join(f)).expect("read pinned file");
        non_test_part(&src).to_string()
    };
    let hint = "the v0.44 A6.f3/M3 bare fetch with no deadline held repo_guard for hours; route it through crate::github::run_git_bounded or StoreGit";

    // Four lines back: the exploded call puts the root, the alternates and
    // the slice opener between the door and the verb.
    let src = read("github.rs");
    let lines: Vec<&str> = src.lines().collect();
    for (n, v) in network_verb_lines(&src) {
        assert!(
            has_within_previous(&lines, n, 4, "run_git_bounded("),
            "github.rs:{n}: `{v}` is not at a run_git_bounded( door; {hint}"
        );
    }

    // review_store/git.rs is the StoreGit runner itself and is not
    // shape-checked here.
    for f in [
        "review_base/capture.rs",
        "review_store/maint.rs",
        "review_store/seed.rs",
    ] {
        let src = read(f);
        for (n, v) in network_verb_lines(&src) {
            let line = src.lines().nth(n - 1).unwrap_or("");
            assert!(
                line.contains("GitArgs::new(") || line.contains("GitCall::new("),
                "{f}:{n}: `{v}` is not on a GitArgs::new(/GitCall::new( line; {hint}"
            );
        }
    }

    let src = read("checkout.rs");
    let lines: Vec<&str> = src.lines().collect();
    let sig = lines
        .iter()
        .position(|l| {
            l.contains("fn fetch_sha_no_ref(repo_root: &Path, store_git_dir: &Path, sha: &str)")
        })
        .map(|i| i + 1)
        .expect("checkout.rs must still define fetch_sha_no_ref");
    let end = lines
        .iter()
        .enumerate()
        .skip(sig)
        .find(|(_, l)| **l == "}")
        .map(|(i, _)| i + 1)
        .expect("fetch_sha_no_ref must close");
    for (n, v) in network_verb_lines(&src) {
        assert!(
            sig < n && n < end,
            "checkout.rs:{n}: `{v}` is outside fetch_sha_no_ref, the one local-path exception; {hint}"
        );
    }
}

#[test]
fn network_verb_matcher_has_the_shapes_it_claims() {
    for (line, verb) in [
        ("            \"fetch\",", "fetch"),
        (".args([\"fetch\", \"origin\"])", "fetch"),
        ("let a = GitArgs::new(\"ls-remote\")", "ls-remote"),
        ("GitCall::new(\"fetch\", args)", "fetch"),
        ("                \"fetch\".to_string(),", "fetch"),
    ] {
        let hits = network_verb_lines(line);
        assert!(
            hits.iter().any(|(n, v)| *n == 1 && *v == verb),
            "{line:?} must match {verb}, got {hits:?}"
        );
    }
    for line in [
        "stage: \"fetch\",",
        "crate::review_jobs::set_stage(&job, \"fetch\");",
        "Self::Push => \"push\",",
        "\"fetch\": {",
        "// git fetch",
        "/// [\"fetch\"]",
    ] {
        assert!(
            network_verb_lines(line).is_empty(),
            "{line:?} must not match"
        );
    }

    let snip = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let check = |s: &[&str], n: usize, back: usize| {
        let owned = snip(s);
        let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
        has_within_previous(&lines, n, back, "run_git_bounded(")
    };
    assert!(check(
        &[
            "run_git_bounded(",
            "a,",
            "b,",
            "&[\"fetch\", \"origin\", &r],"
        ],
        4,
        3
    ));
    assert!(!check(
        &[
            "Command::new(\"git\")",
            ".arg(\"-C\")",
            ".arg(root)",
            ".args([\"fetch\", \"origin\"])"
        ],
        4,
        3
    ));
    assert!(!check(
        &["run_git_bounded(", "a,", "b,", "c,", "&[\"fetch\"],"],
        5,
        3
    ));
    assert!(!check(
        &["// run_git_bounded(", "a,", "b,", "&[\"fetch\"],"],
        4,
        3
    ));

    let sources = production_sources();
    assert!(
        sources.len() > 100,
        "production_sources saw only {} files; src/ moved?",
        sources.len()
    );
    assert!(sources.iter().any(|(r, _)| r == "github.rs"));
    assert!(
        sources
            .iter()
            .all(|(r, _)| !r.contains("/tests/") && !r.ends_with("tests.rs")),
        "test-module files must be excluded"
    );
}
