#!/usr/bin/env bash
# check-claude-md.sh: keeps the root CLAUDE.md small enough to be loaded.
#
# Every agent session loads the root CLAUDE.md in full. Its invariant index used
# to take a copy of every amendment, so the file reached 103 KB (about 26k tokens
# per session) while docs/architecture-invariants.md held the same text. The rule
# is: an amendment goes to the full entry there; the index line changes only when
# the rule a session would break by accident changes.
#
# Fatal (exit 1):
#   * the file is larger than MAX_BYTES;
#   * a line is longer than MAX_LINE bytes (each index entry is one line, so this
#     is what stops one entry from growing);
#   * the index does not hold entries 1 to 35, each exactly once.
#
# Both caps may only go DOWN. When one fails, move text to
# docs/architecture-invariants.md, a crate's CLAUDE.md or docs/; do not raise it.
#
# Usage: scripts/check-claude-md.sh [--self-test]
set -euo pipefail

MAX_BYTES=34000
MAX_LINE=2400
ENTRIES=35

check() { # $1=file
  local file="$1" bytes long n count rc=0
  bytes="$(wc -c < "$file")"
  if [ "$bytes" -gt "$MAX_BYTES" ]; then
    echo "FAIL: CLAUDE.md is $bytes bytes (cap $MAX_BYTES)." >&2; rc=1
  fi
  long="$(LC_ALL=C awk -v max="$MAX_LINE" 'length($0) > max { printf "  line %d: %d bytes\n", NR, length($0) }' "$file")"
  if [ -n "$long" ]; then
    printf 'FAIL: CLAUDE.md has lines over %d bytes:\n%s\n' "$MAX_LINE" "$long" >&2; rc=1
  fi
  for ((n = 1; n <= ENTRIES; n++)); do
    count="$(awk -v n="$n" '$0 ~ "^ ?" n "\\. \\*\\*" { c++ } END { print c + 0 }' "$file")"
    if [ "$count" -ne 1 ]; then
      echo "FAIL: CLAUDE.md index entry $n appears $count times (want 1)." >&2; rc=1
    fi
  done
  if [ "$rc" -ne 0 ]; then
    echo "Amendments and history go to docs/architecture-invariants.md and docs/, not to this file." >&2
    return 1
  fi
  echo "CLAUDE.md gate: $bytes of $MAX_BYTES bytes, no line over $MAX_LINE, $ENTRIES index entries"
}

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [ "${1:-}" = "--self-test" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  bad=0
  expect() { # $1=label $2=wanted rc $3=wanted text
    local rc=0 out
    out="$(check "$tmp/f" 2>&1)" || rc=$?
    if [ "$rc" -ne "$2" ] || [[ "$out" != *"$3"* ]]; then
      printf 'SELFTEST FAIL: %s: rc=%s, want %s with "%s"\n%s\n' "$1" "$rc" "$2" "$3" "$out" >&2; bad=1
    else
      echo "selftest ok: $1"
    fi
  }
  small() { for ((i = 1; i <= ENTRIES; i++)); do printf '%2d. **Rule**: text\n' "$i"; done > "$tmp/f"; }
  small; expect "a small complete file passes" 0 "gate:"
  small; head -c $((MAX_LINE + 1)) /dev/zero | tr '\0' 'x' >> "$tmp/f"; expect "a long line fails" 1 "lines over"
  small; head -c "$MAX_LINE" /dev/zero | tr '\0' 'x' >> "$tmp/f"; expect "a line at the cap passes" 0 "gate:"
  small; for ((i = 0; i < MAX_BYTES / 50; i++)); do printf '%050d\n' 0; done >> "$tmp/f"; expect "a large file of short lines fails" 1 "(cap"
  small; sed -i '/^ 7\. /d' "$tmp/f"; expect "a missing entry fails" 1 "entry 7 appears 0"
  small; echo '12. **Again**: text' >> "$tmp/f"; expect "a doubled entry fails" 1 "entry 12 appears 2"
  [ "$bad" -eq 0 ] && echo "check-claude-md self-test ok"
  exit "$bad"
fi

check "$root/CLAUDE.md"
