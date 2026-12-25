#!/usr/bin/env bash
# The publishing rules of .github/workflows/release.yml, kept out of the YAML so
# scripts/ci/release-plan-selftest.sh can drive them.
#
#   release-plan.sh plan     What may this run publish? Prints GITHUB_OUTPUT
#                            lines: publish, version, prerelease, notes_file,
#                            image. Run it from the root of the tagged tree.
#       EVENT_NAME REF_TYPE REF_NAME REPO   the run's GitHub context
#       DRY_RUN                 workflow_dispatch input; anything but `false`
#                               publishes nothing
#       CHECKED_SHA HEAD_SHA    the commit verify-ci graded, the commit built
#
#   release-plan.sh latest   May this run move `latest`, the version users get
#                            when they name none? Prints true or false.
#       EVENT_NAME REF_NAME     as above
#       stdin                   one `refs/tags/<tag>` per line, all v* tags
#
#   release-plan.sh state    Prints the state of the release: none, draft or
#                            published. A published release is an error unless
#                            OVERWRITE_PUBLISHED=true. Needs gh and GH_TOKEN;
#                            a read-only token sees a draft as `none`.
#       REF_NAME REPO           as above
set -euo pipefail

STABLE_TAG='^v[0-9]+(\.[0-9]+){1,2}$'
PRERELEASE_TAG='^v[0-9]+(\.[0-9]+){1,2}-[0-9A-Za-z][0-9A-Za-z.]*$'

err() { printf 'release-plan: error: %s\n' "$*" >&2; exit 1; }

plan() {
  : "${EVENT_NAME:?}" "${REF_NAME:?}" "${REPO:?}"
  local publish=false prerelease=false version="" notes=""
  case "$EVENT_NAME" in
    push) publish=true ;;
    workflow_dispatch) if [ "${DRY_RUN:-}" = false ]; then publish=true; fi ;;
    *) err "unexpected event '${EVENT_NAME}'" ;;
  esac

  if [ "$publish" = true ]; then
    [ "${REF_TYPE:-}" = tag ] \
      || err "'${REF_NAME}' is not a tag; pick a v* tag as the ref, or leave dry_run on"
    if [[ "$REF_NAME" =~ $PRERELEASE_TAG ]]; then
      prerelease=true
    elif ! [[ "$REF_NAME" =~ $STABLE_TAG ]]; then
      err "'${REF_NAME}' is not a release tag (vX.Y, vX.Y.Z or vX.Y.Z-rcN)"
    fi
    # The green-CI gate must have looked at the commit that gets built.
    if [ -z "${CHECKED_SHA:-}" ] || [ "${CHECKED_SHA}" != "${HEAD_SHA:-}" ]; then
      err "ci was checked for '${CHECKED_SHA:-}', but ${REF_NAME} is '${HEAD_SHA:-}'"
    fi
    version="${REF_NAME#v}"
    if [ -f "packaging/release-notes/${REF_NAME}.md" ]; then
      notes="packaging/release-notes/${REF_NAME}.md"
    fi
  fi

  printf 'publish=%s\nversion=%s\nprerelease=%s\nnotes_file=%s\nimage=ghcr.io/%s\n' \
    "$publish" "$version" "$prerelease" "$notes" \
    "$(printf '%s' "$REPO" | tr '[:upper:]' '[:lower:]')"
}

latest() {
  : "${EVENT_NAME:?}" "${REF_NAME:?}"
  if [ "$EVENT_NAME" != push ] || ! [[ "$REF_NAME" =~ $STABLE_TAG ]]; then
    echo false
    return 0
  fi
  local highest
  highest="$(sed -n -E 's#^refs/tags/v([0-9]+(\.[0-9]+){1,2})$#\1#p' | sort -V | tail -n 1)"
  [ -n "$highest" ] || err "the tag list is empty, so 'highest version' cannot be decided"
  if [ "$highest" = "${REF_NAME#v}" ]; then echo true; else echo false; fi
}

state() {
  : "${REF_NAME:?}" "${REPO:?}"
  local draft errors
  errors="$(mktemp)"
  if draft="$(gh release view "$REF_NAME" -R "$REPO" --json isDraft --jq .isDraft 2>"$errors")"; then
    rm -f "$errors"
    case "$draft" in
      true) echo draft ;;
      false)
        [ "${OVERWRITE_PUBLISHED:-}" = true ] \
          || err "release ${REF_NAME} is already published and users may have verified its files; to replace them, dispatch this workflow on the tag with dry_run=false and overwrite_published=true"
        echo published ;;
      *) err "gh returned isDraft='${draft}'" ;;
    esac
  elif grep -F 'release not found' "$errors" >/dev/null; then
    rm -f "$errors"
    echo none
  else
    # An API failure must not read as "no release yet".
    cat "$errors" >&2
    rm -f "$errors"
    err "could not look up release ${REF_NAME}"
  fi
}

case "${1:-}" in
  plan) plan ;;
  latest) latest ;;
  state) state ;;
  *) err "usage: release-plan.sh plan|latest|state" ;;
esac
