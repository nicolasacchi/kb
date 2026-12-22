//! Build-stamp: bake the git commit + `git describe` version into
//! `KB_GIT_SHA` / `KB_GIT_DESCRIBE`, re-run when HEAD moves.
//!
//! PF-B1 — this is the union of the two build scripts that used to live in
//! kb-server and kb-cli, moved into a leaf crate so the per-commit re-stamp
//! recompiles ~20 lines instead of the kb-server lib and every crate
//! downstream of it (kb-cli, kb-code-server, kb-code-cli, all kb-server
//! test binaries). Consumers read `kb_buildstamp::{BUILD_SHA, VERSION}`;
//! kb-server itself never links this crate — its bins inject the values
//! at runtime via `kb_server::set_build_stamp` (only BIN targets may
//! depend on a per-commit-changing crate, and cargo cannot scope a
//! dependency to one target of a package).
//!
//! The SPA bundle carries the same sha stamp (see `web/vite.config.ts`);
//! the shell compares the two and warns when they diverge. A stale daemon
//! serving a freshly-rebuilt SPA is the drift that white-screens the app
//! when the HTTP contract has changed under it — this makes that loud.
//! Absent git the sha is `unknown` and the comparison silently no-ops.

use std::path::Path;
use std::process::Command;

fn main() {
    // An explicit `KB_BUILD_SHA` override wins over the git probe — the
    // Docker build sets it from a `--build-arg` because `.git` is excluded
    // from the build context. Falls back to git, then to "unknown".
    let stamp = match std::env::var("KB_BUILD_SHA") {
        Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => {
            let sha = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".into());
            let dirty = match git(&["status", "--porcelain"]) {
                Some(s) if !s.is_empty() => "-dirty",
                _ => "",
            };
            format!("{sha}{dirty}")
        }
    };
    println!("cargo:rustc-env=KB_GIT_SHA={stamp}");
    println!("cargo:rerun-if-env-changed=KB_BUILD_SHA");

    // Human-facing version: `git describe` (nearest tag + commits-since
    // + short sha, e.g. `v0.13-42-g9fd65fd`, or exactly `v0.13` on the tag).
    // The workspace Cargo version is pinned at 0.0.0 (real versioning lives
    // in git tags), so CARGO_PKG_VERSION reads 0.0.0 forever; this stamp
    // backs `/api/identity.version` and `kb --version`. `KB_BUILD_VERSION`
    // overrides for builds without `.git` in context (Docker), falling back
    // to `0.0.0-dev`.
    // `--match v[0-9]*` pins describe to the release-tag series — without it
    // the nearest tag by graph distance wins, and a side-series tag
    // (kb-code-v3.4) hijacks the stamp into `kb-code-v3.4-30-g…` (the SPA
    // settings badge then renders `vkb-code-…` and its `^v\d` pin breaks).
    let version = match std::env::var("KB_BUILD_VERSION") {
        Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => git(&[
            "describe", "--tags", "--match", "v[0-9]*", "--always", "--dirty",
        ])
        .unwrap_or_else(|| "0.0.0-dev".into()),
    };
    // Tags are v-prefixed (v0.13) but version strings are conventionally
    // bare — the SPA settings badge renders `v{version}` and would show
    // "vv0.13…" otherwise.
    let version = version.strip_prefix('v').unwrap_or(&version);
    println!("cargo:rustc-env=KB_GIT_DESCRIBE={version}");
    println!("cargo:rerun-if-env-changed=KB_BUILD_VERSION");

    // Re-run when HEAD or the checked-out ref moves so the stamp stays
    // current without a manual `cargo clean`.
    //
    // A path is emitted ONLY when it exists. Cargo treats a missing
    // `rerun-if-changed` path as always stale, so a single absent one makes
    // EVERY cargo invocation re-run this script and relink every kb-cli
    // target (140 s per extra cargo call measured in CI). Absent paths are
    // the normal case, not a corner: `packed-refs` does not exist after a
    // fresh `git init` + `git fetch` (how CI checks out) and never exists
    // under a linked worktree's own git dir, and a branch whose ref is
    // packed has no loose `refs/heads/…` file.
    //
    // Hence two directories. Per-worktree state (`HEAD`, its reflog) lives
    // in the git dir; refs and `packed-refs` live in the COMMON dir, which
    // is the same directory in a plain checkout and the main repository's
    // `.git` in a linked worktree.
    //
    // `logs/HEAD` is what makes skipping absent paths safe: the reflog moves
    // on every commit, checkout and reset, so a packed-only branch ref (no
    // loose file to watch) still re-stamps. When a watched loose ref is later
    // packed away, its path goes missing, cargo re-runs the script once, and
    // the next run emits the paths that exist then.
    if let Some(git_dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        let git_dir = Path::new(&git_dir);
        // `--path-format=absolute` needs git >= 2.31; an older git falls
        // back to the git dir, which is right everywhere but in a linked
        // worktree (where `HEAD` + `logs/HEAD` still cover every move).
        let common_dir = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        let common_dir = common_dir.as_deref().map_or(git_dir, Path::new);

        let head = git_dir.join("HEAD");
        let mut watched = vec![git_dir.join("logs/HEAD"), common_dir.join("packed-refs")];
        if let Ok(text) = std::fs::read_to_string(&head) {
            if let Some(r) = text.strip_prefix("ref:") {
                watched.push(common_dir.join(r.trim()));
            }
        }
        watched.push(head);
        for path in watched.iter().filter(|p| p.exists()) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
