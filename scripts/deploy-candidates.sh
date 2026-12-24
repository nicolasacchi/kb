#!/usr/bin/env bash
# Read-only: what can be deployed RIGHT NOW? (BPH-A3)
#
# Lists the first-parent commits of origin/main newer than the DEPLOYED sha
# and, for each: does a ghcr image main-<sha12> exist, does it contain a given
# fix commit, which migration files it adds over the deployed sha, and whether
# kb-code changed (a kb-code redeploy is then needed too). It prints the newest
# row that is imaged AND contains the fix, with no migration delta when one
# exists, and the pinned-image deploy line to use.
#
# Image probes use `docker manifest inspect` (a registry read: no GitHub REST
# budget, no token needed for a public package). Nothing is pulled, built,
# tagged or deployed, and no file is written.
#
# Usage:
#   scripts/deploy-candidates.sh --deployed <sha> [--needs <sha>] [--limit N]
#                                [--image <ref-without-tag>] [--remote origin]
#   scripts/deploy-candidates.sh --self-test     (pure helper checks, no network)
#
#   --deployed  the sha the running image was built from (its
#               org.opencontainers.image.version label, e.g.
#               docker inspect <container image> --format
#               '{{index .Config.Labels "org.opencontainers.image.version"}}')
#   --needs     a commit the candidate must contain (the fix)
#   --limit     max candidates probed, newest first (default 40)
#   --image     image repository (default ghcr.io/<owner>/kb from the
#               remote URL; override for a mirror)
set -euo pipefail

deployed="" needs="" limit=40 image="" remote="origin"

die() { echo "deploy-candidates: $*" >&2; exit 2; }

# is_sha STR -> 0 when 7-40 lowercase hex (used to refuse anything that is
# not a plain sha before it reaches git or a registry URL).
is_sha() { [[ "$1" =~ ^[0-9a-f]{7,40}$ ]]; }

# migration_delta DEPLOYED CAND -> migration files added/changed, one per line.
migration_delta() {
  git diff --name-only --diff-filter=AMR "$1" "$2" -- crates/kb-core/migrations 2>/dev/null || true
}

# kbcode_changed DEPLOYED CAND -> prints yes|no
kbcode_changed() {
  if git diff --quiet "$1" "$2" -- crates/kb-code-server crates/kb-code-cli web-code 2>/dev/null; then
    echo no
  else
    echo yes
  fi
}

if [ "${1:-}" = "--self-test" ]; then
  is_sha abc1234 || { echo "FAIL is_sha accepts short hex" >&2; exit 1; }
  is_sha 'abc; rm -rf /' && { echo "FAIL is_sha accepted junk" >&2; exit 1; }
  is_sha ABCDEF1 && { echo "FAIL is_sha accepted uppercase" >&2; exit 1; }
  echo "deploy-candidates selftest OK"
  exit 0
fi

while [ "$#" -gt 0 ]; do
  case "$1" in
    --deployed) deployed="${2:?}"; shift 2 ;;
    --needs)    needs="${2:?}"; shift 2 ;;
    --limit)    limit="${2:?}"; shift 2 ;;
    --image)    image="${2:?}"; shift 2 ;;
    --remote)   remote="${2:?}"; shift 2 ;;
    -h|--help)  sed -n '2,/^set -euo/p' "$0" | sed '$d'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done
[ -n "$deployed" ] || die "--deployed <sha> is required"
is_sha "$deployed" || die "--deployed must be a hex sha"
[ -z "$needs" ] || is_sha "$needs" || die "--needs must be a hex sha"
[[ "$limit" =~ ^[0-9]+$ ]] || die "--limit must be a number"

git fetch -q "$remote" main
deployed_full="$(git rev-parse --verify --quiet "${deployed}^{commit}")" || die "deployed sha $deployed is not in this clone"
needs_full=""
if [ -n "$needs" ]; then
  needs_full="$(git rev-parse --verify --quiet "${needs}^{commit}")" || die "needs sha $needs is not in this clone"
fi

if [ -z "$image" ]; then
  url="$(git remote get-url "$remote")"
  slug="$(printf '%s' "$url" | sed -E 's#^(git@[^:]+:|https?://[^/]+/)##; s#\.git$##' | tr '[:upper:]' '[:lower:]')"
  image="ghcr.io/${slug}"
fi

have_docker=1
command -v docker >/dev/null 2>&1 || have_docker=0
[ "$have_docker" = 1 ] || echo "note: docker not found, image column is 'unknown'" >&2

printf '%-12s %-7s %-9s %-10s %-9s %s\n' SHA IMAGE HAS-FIX MIGRATIONS KB-CODE SUBJECT
best=""
while read -r full; do
  [ -n "$full" ] || continue
  s12="${full:0:12}"
  if [ "$have_docker" = 1 ]; then
    if docker manifest inspect "${image}:main-${s12}" >/dev/null 2>&1; then img=yes; else img=no; fi
  else
    img=unknown
  fi
  if [ -z "$needs_full" ]; then fix=n/a
  elif git merge-base --is-ancestor "$needs_full" "$full" 2>/dev/null; then fix=yes
  else fix=no; fi
  mig="$(migration_delta "$deployed_full" "$full" | wc -l | tr -d ' ')"
  kc="$(kbcode_changed "$deployed_full" "$full")"
  subj="$(git log -1 --format=%s "$full" | cut -c1-70)"
  printf '%-12s %-7s %-9s %-10s %-9s %s\n' "$s12" "$img" "$fix" "$mig" "$kc" "$subj"
  if [ -z "$best" ] && [ "$img" = yes ] && { [ "$fix" = yes ] || [ "$fix" = n/a ]; }; then
    best="$s12:$mig:$kc"
  fi
done < <(git rev-list --first-parent --max-count="$limit" "${deployed_full}..${remote}/main")

echo
if [ -n "$best" ]; then
  IFS=: read -r b12 bmig bkc <<<"$best"
  echo "newest imaged candidate${needs:+ containing $needs}: $b12 (migrations added: $bmig, kb-code changed: $bkc)"
  [ "$bmig" = 0 ] || echo "WARNING: it adds $bmig migration file(s); a rollback needs the schema-epoch check (kb-sibling/1 refuses a binary behind the volume)."
  echo "deploy it pinned: KB_DEPLOY_IMAGE=${image}:main-${b12} <your redeploy script>"
else
  echo "no imaged candidate${needs:+ containing $needs} newer than the deployed sha within --limit $limit."
  echo "A hotfix lane exists: see docs/self-host.md 'Hotfix lanes'."
fi
