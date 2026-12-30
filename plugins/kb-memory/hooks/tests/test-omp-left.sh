#!/usr/bin/env bash
# test-omp-left.sh - kb-omp-left.sh, the repair that captures again the omp
# sessions whose older capture lacks what was left behind (WAYS-LEFT).
#
# Hermetic: synthetic session files under a throwaway HOME and a recording
# stand-in for kb-capture-omp.sh.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-left.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-left-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
is() { # is <name> <got> <want>
  if [ "$2" = "$3" ]; then PASS=$((PASS + 1)); echo "ok      - $1"
  else FAIL=$((FAIL + 1)); echo "not ok  - $1"; printf '   got:  %s\n   want: %s\n' "$2" "$3"; fi
}

echo "== kb-omp-left.sh =="
mkdir -p "$TMPROOT/hooks" "$TMPROOT/agent/sessions/-work/deep"
cp "$HOOKS_DIR/kb-omp-left.sh" "$TMPROOT/hooks/"
printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$1" >>"%s"\ncase "$1" in *fails*) echo "not captured" >&2 ;; esac\nexit 0\n' \
  "$TMPROOT/asked" >"$TMPROOT/hooks/kb-capture-omp.sh"
chmod +x "$TMPROOT/hooks/kb-capture-omp.sh"
export PI_CODING_AGENT_DIR="$TMPROOT/agent"
unset KB_SESSIONS_DIR
S="$TMPROOT/agent/sessions/-work"

head='{"type":"title","v":1,"title":"t"}
{"type":"session","id":"s1","cwd":"/work"}'
row() { # row <id> <parent or -> <role>
  local p="\"$2\""; [ "$2" = - ] && p=null
  printf '{"type":"message","id":"%s","parentId":%s,"message":{"role":"%s","content":"a synthetic secret"}}\n' "$1" "$p" "$3"
}
base() { printf '%s\n' "$head"; row a - user; row b a assistant; }
straight() { base; row c b user; row d c assistant; }

straight >"$S/straight.jsonl"
# Went back from c and d, a note of omp among them that is no message.
{ straight; printf '{"type":"custom","id":"n","parentId":"d","customType":"x"}\n'; row e b user; } >"$S/back.jsonl"
# A late record of omp hangs beside the chain and is no branch.
{ straight; printf '{"type":"model_usage","id":"u","parentId":"b","activeLeafId":"d"}\n'; } >"$S/late.jsonl"
# What was left before a /clear is hidden with the rest.
{ straight; row e b user; printf '{"type":"reset_boundary","id":"r","parentId":"e"}\n'; row f r user; } >"$S/clear.jsonl"
# A row is missing: nothing is known.
{ printf '%s\n' "$head"; row a - user; row c b user; row d c assistant; } >"$S/hole.jsonl"
{ printf 'no json\n'; straight; printf '{"type":"mess\n'; row e a user; } >"$S/fails.jsonl"
: >"$S/empty.jsonl"
# A subagent's file.
cp "$S/back.jsonl" "$S/deep/agent.jsonl"
before="$(cat "$S"/*.jsonl | cksum)"

out="$("$TMPROOT/hooks/kb-omp-left.sh" 2>&1)"; rc=$?
is "the dry run names the sessions with a left branch, and how many messages" "$out" "     2 left behind  $S/back.jsonl
     3 left behind  $S/fails.jsonl
2 of 7 omp sessions have messages that were left behind.
Nothing was changed. Add --apply to capture them again."
is "it ends well" "$rc" 0
is "it captured nothing" "$([ -e "$TMPROOT/asked" ] && echo yes || echo no)" no

out="$("$TMPROOT/hooks/kb-omp-left.sh" --apply 2>&1)"; rc=$?
is "without a place for captures --apply refuses" "$rc/$([ -e "$TMPROOT/asked" ] && echo yes || echo no)" "1/no"

export KB_SESSIONS_DIR="$TMPROOT/captures"
out="$("$TMPROOT/hooks/kb-omp-left.sh" --apply 2>/dev/null)"; rc=$?
is "--apply captures those again and no other" "$(cat "$TMPROOT/asked")" "$S/back.jsonl
$S/fails.jsonl"
is "a capture that says something went wrong is not counted" "$(printf '%s\n' "$out" | tail -1)/$rc" "1 captured again./1"

rm -f "$TMPROOT/asked"
"$TMPROOT/hooks/kb-omp-left.sh" --apply "$S/straight.jsonl" "$S/back.jsonl" >/dev/null 2>&1; rc=$?
is "named files alone" "$(cat "$TMPROOT/asked")/$rc" "$S/back.jsonl/0"
is "no session file was written" "$(cat "$S"/*.jsonl | cksum)" "$before"

echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
