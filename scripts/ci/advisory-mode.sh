#!/usr/bin/env bash
# Decides whether a dependency-advisory scan (npm audit, cargo-deny advisories)
# may FAIL the job it runs in, and appends `blocking=true|false` to
# $GITHUB_OUTPUT (stdout when unset).
#
# Why this exists (BPH-A3): an advisory published overnight against a
# dependency that is ALREADY in production turned every branch red, and through
# `ci-gate` blocked build-image and release, so a fix could not ship. Blocking
# that fix protects nothing: prod already runs the dependency. The scan is
# therefore blocking only where a change can INTRODUCE a dependency problem:
#
#   pull_request that touches one of the given path patterns  -> blocking=true
#   pull_request that touches none of them                    -> blocking=false
#   push (main, hotfix/**, release/**), workflow_dispatch,
#   anything unknown, or an unusable base                     -> blocking=false
#
# Alert-only means the step still runs and its failure is surfaced by the
# caller as a warning + job-summary line (see the `Advisory (alert-only)`
# steps in ci.yml); it just does not fail the job. Fail-safe direction: when
# the PR diff cannot be computed we choose blocking=true, because an
# unreadable diff on a PR must not silently waive the gate.
#
# Usage (inputs via env, never interpolated into the command line):
#   EVENT_NAME=pull_request BASE_SHA=... HEAD_SHA=... \
#     scripts/ci/advisory-mode.sh '<ERE>' ['<ERE>' ...]
#   scripts/ci/advisory-mode.sh --names-file FILE '<ERE>' ...   (self-test)
set -euo pipefail

emit() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "blocking=$1" >> "$GITHUB_OUTPUT"; else echo "blocking=$1"; fi
}

names="$(mktemp)"
trap 'rm -f "$names"' EXIT

if [ "${1:-}" = "--names-file" ]; then
  cat "${2:?--names-file needs a path}" > "$names"
  shift 2
  EVENT_NAME=pull_request
else
  if [ "${EVENT_NAME:-}" != pull_request ]; then
    emit false
    exit 0
  fi
  if [ -z "${BASE_SHA:-}" ] || [ -z "${HEAD_SHA:-}" ]; then
    emit true
    exit 0
  fi
  # `git diff A B` only needs the two trees, so a shallow fetch of the base
  # commit is enough even when the checkout is depth 1.
  git cat-file -e "${BASE_SHA}^{commit}" 2>/dev/null \
    || git fetch --no-tags --depth=1 origin "$BASE_SHA" >/dev/null 2>&1 || true
  if ! git diff --name-only "$BASE_SHA" "$HEAD_SHA" > "$names" 2>/dev/null; then
    emit true
    exit 0
  fi
fi

[ "$#" -ge 1 ] || { echo "usage: advisory-mode.sh <ERE>..." >&2; exit 2; }
for pat in "$@"; do
  # grep reads a FILE (no pipe writer to SIGPIPE); rc 1 = no match, >1 = error.
  rc=0
  grep -E "$pat" "$names" >/dev/null || rc=$?
  case "$rc" in
    0) emit true; exit 0 ;;
    1) ;;
    *) echo "grep failed ($rc)" >&2; emit true; exit 0 ;;
  esac
done
emit false
