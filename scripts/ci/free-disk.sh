#!/usr/bin/env bash
# Reclaim space on a hosted runner's root disk, but only when it is small.
#
# The lance/datafusion dependency graph plus its test-binary links can fill
# a small root disk, and a full disk shows up as a SIGBUS'd linker, not as
# ENOSPC. The hosted image used to leave only ~14 GB free on /, so every
# Rust job dropped the preinstalled SDKs first. It now leaves ~109 GB, and
# the removal is pure metadata churn (the Android SDK tree alone is ~9 GB)
# that measured 30-90 s per job in front of every compile. So: remove only
# when less than KB_FREE_DISK_MIN_GB (default 60) is available; a runner
# image that regresses to the small disk gets the old behaviour back
# without a workflow edit.
#
# Inline `rm` on purpose: no third-party action to pin or trust.
#
# Usage: free-disk.sh [--aggressive]
#   --aggressive  also drop the SDKs only code-test had to reclaim: with
#                 kb-core changed, the warm cache plus the rebuilt kb-code
#                 test binaries once filled ~41 GB ("No space left on
#                 device" while linking). Rust, nextest and protoc are
#                 installed by later steps and witness.py uses the system
#                 python3, so nothing on that list is needed.
set -euo pipefail

usage() {
  printf 'usage: free-disk.sh [--aggressive]\n'
  printf '  KB_FREE_DISK_MIN_GB  reclaim only below this many GB available on / (default 60)\n'
}

aggressive=0
for arg in "$@"; do
  case "${arg}" in
    --aggressive) aggressive=1 ;;
    -h|--help) usage; exit 0 ;;
    *)
      printf 'free-disk: unknown argument: %s\n' "${arg}" >&2
      usage >&2
      exit 2 ;;
  esac
done

min_gb="${KB_FREE_DISK_MIN_GB:-60}"
case "${min_gb}" in
  ''|*[!0-9]*)
    printf 'free-disk: KB_FREE_DISK_MIN_GB must be a whole number of GB, got "%s"\n' "${min_gb}" >&2
    exit 2 ;;
esac

df -h /

# `-BG` rounds UP to whole GB, so the comparison errs by under 1 GB.
avail_gb="$(df --output=avail -BG / | tail -1 | tr -dc 0-9)"
if [ -n "${avail_gb}" ] && [ "${avail_gb}" -ge "${min_gb}" ]; then
  printf 'free-disk: %s GB available on / (>= %s GB): skipping the SDK removal\n' "${avail_gb}" "${min_gb}"
  exit 0
fi

# Below the threshold (or df printed nothing parseable: reclaim rather than
# gamble on the linker). These are system directories, so only a CI runner
# may lose them; a developer machine with a small disk keeps its SDKs.
if [ "${CI:-}" != "true" ]; then
  printf 'free-disk: %s GB available on / (< %s GB) but CI is not "true": not removing system SDK directories\n' \
    "${avail_gb:-unknown}" "${min_gb}"
  exit 0
fi

# The glob (julia*) expands here; an unmatched pattern stays literal and
# `rm -rf` of a missing path is a no-op.
if [ "${aggressive}" = "1" ]; then
  dirs=(
    /usr/share/dotnet /usr/local/lib/android /opt/ghc
    /opt/hostedtoolcache /usr/local/.ghcup
    /usr/local/share/boost /usr/share/swift /usr/lib/jvm
    /opt/microsoft /usr/local/share/powershell /opt/az
    /usr/share/miniconda /usr/local/julia*
    /usr/local/lib/node_modules /opt/google/chrome
    /usr/local/share/chromium
  )
else
  dirs=(
    /usr/share/dotnet /usr/local/lib/android /opt/ghc
    /opt/hostedtoolcache/CodeQL /usr/local/.ghcup
    /usr/local/share/boost
  )
fi

printf 'free-disk: %s GB available on / (< %s GB): removing %s preinstalled SDK directories\n' \
  "${avail_gb:-unknown}" "${min_gb}" "${#dirs[@]}"

# Concurrently: serial removal measured 0.4-2.8 min. Each rm is its own
# subshell so a missing directory can never make `wait` fail under `set -e`.
for d in "${dirs[@]}"; do
  ( sudo rm -rf "${d}" || true ) &
done
wait
df -h /
