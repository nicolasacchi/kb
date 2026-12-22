#!/usr/bin/env bash
# Proves scripts/ci/release-plan.sh: what a run may publish, who may move
# `latest`, and that a published release is never overwritten by accident.
# No network; `gh` is a stub.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/release-plan.sh"
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
fail() { echo "RELEASE-PLAN-SELFTEST FAIL: $*" >&2; exit 1; }

mkdir -p "$work/tree/packaging/release-notes" "$work/bin"
echo "notes" > "$work/tree/packaging/release-notes/v1.2.md"

plan() { # plan [VAR=value ...] ; output in $work/out, stderr in $work/err
  ( cd "$work/tree" && env -i PATH="$PATH" EVENT_NAME=push REF_TYPE=tag REF_NAME=v1.2 \
      REPO=Owner/Kb CHECKED_SHA=abc HEAD_SHA=abc "$@" bash "$script" plan ) \
    >"$work/out" 2>"$work/err"
}
has() { grep -qxF "$1" "$work/out" || { cat "$work/out" >&2; fail "$2: no line '$1'"; }; }

# ---- plan --------------------------------------------------------------------
plan || fail "a tag push must plan"
has publish=true "stable tag"
has version=1.2 "stable tag"
has prerelease=false "stable tag"
has notes_file=packaging/release-notes/v1.2.md "stable tag"
has image=ghcr.io/owner/kb "stable tag"

plan REF_NAME=v1.2.3-rc1 || fail "a release candidate must plan"
has publish=true "release candidate"
has prerelease=true "release candidate"
has notes_file= "release candidate"

# The default dispatch, and one whose input is missing, publish nothing.
for dry in DRY_RUN=true DRY_RUN=; do
  plan EVENT_NAME=workflow_dispatch REF_TYPE=branch REF_NAME=main "$dry" || fail "$dry must plan"
  has publish=false "dispatch with $dry"
  plan EVENT_NAME=workflow_dispatch "$dry" || fail "$dry on a tag must plan"
  has publish=false "dispatch on a tag with $dry"
done
plan EVENT_NAME=workflow_dispatch DRY_RUN=false || fail "a dispatch on a tag must plan"
has publish=true "dispatch on a tag with DRY_RUN=false"

if plan EVENT_NAME=workflow_dispatch DRY_RUN=false REF_TYPE=branch REF_NAME=main; then
  fail "publishing from a branch must be refused"
fi
if plan REF_TYPE=branch; then fail "a branch named like a version must be refused"; fi
for tag in v1 vnext v1.2_x v1.2-; do
  if plan REF_NAME="$tag"; then fail "'$tag' must be refused"; fi
  grep -qF "not a release tag" "$work/err" || fail "'$tag': no clear message"
done
if plan EVENT_NAME=workflow_dispatch DRY_RUN=false CHECKED_SHA=other; then
  fail "a green ci run of another commit must not release this one"
fi
if plan EVENT_NAME=schedule; then fail "an unknown event must be refused"; fi

# ---- latest --------------------------------------------------------------------
printf 'refs/tags/%s\n' v1.2 v1.9 v1.10 v1.10.1 v1.11-rc1 vnext v2x > "$work/refs"
latest() { # latest <event> <tag>
  env -i PATH="$PATH" EVENT_NAME="$1" REF_NAME="$2" bash "$script" latest < "$work/refs"
}
expect() { # expect <want> <event> <tag>
  got="$(latest "$2" "$3")" || fail "latest $2 $3 failed"
  [ "$got" = "$1" ] || fail "latest $2 $3: got '$got', want '$1'"
}
expect true  push v1.10.1
expect false push v1.10             # an older line, or a re-run of an old tag
expect false push v1.9
expect false push v1.11-rc1         # a release candidate
expect false push v0.0.0-rc1        # the documented throwaway tag
expect false workflow_dispatch v1.10.1
: > "$work/refs"
if latest push v1.10.1 >/dev/null 2>&1; then fail "an empty tag list must not decide 'latest'"; fi

# ---- state ---------------------------------------------------------------------
cat > "$work/bin/gh" <<'GH'
#!/bin/sh
case "$FAKE_RELEASE" in
  none)  echo "release not found" >&2; exit 1 ;;
  error) echo "HTTP 502" >&2; exit 1 ;;
  *)     echo "$FAKE_RELEASE" ;;
esac
GH
chmod +x "$work/bin/gh"
state() { # state <FAKE_RELEASE> [VAR=value ...]
  fake="$1"; shift
  env -i PATH="$work/bin:$PATH" REF_NAME=v1.2 REPO=owner/kb FAKE_RELEASE="$fake" "$@" \
    bash "$script" state 2>"$work/err"
}
[ "$(state none)" = none ] || fail "no release must read as none"
[ "$(state true)" = draft ] || fail "a draft must read as draft"
if state false >/dev/null; then fail "a published release must be refused"; fi
grep -qF "already published" "$work/err" || fail "no already-published message"
if state false OVERWRITE_PUBLISHED=false >/dev/null; then fail "overwrite_published=false must refuse"; fi
[ "$(state false OVERWRITE_PUBLISHED=true)" = published ] || fail "the explicit input must allow it"
if state error OVERWRITE_PUBLISHED=true >/dev/null; then fail "an API failure must not read as 'none'"; fi

echo "release-plan selftest OK"
