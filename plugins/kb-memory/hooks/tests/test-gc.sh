#!/usr/bin/env bash
# test-gc.sh - hook state is removed once a day, detached; a removed capture
# lock file excludes nobody; dropping a row from a table that does not exist
# leaves no empty temporary file.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-gc.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-gc-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want '$2', got '$3')"; fi; }

mkdir -p "$TMPROOT/bin"
export PATH="$TMPROOT/bin:$PATH" GC_CALLS="$TMPROOT/calls"
cat >"$TMPROOT/bin/kb" <<'KB'
#!/usr/bin/env bash
[ "$1" != doctor ] || printf '%s\n' "$*" >>"$GC_CALLS"
KB
chmod +x "$TMPROOT/bin/kb"
calls() { [ -f "$GC_CALLS" ] && wc -l <"$GC_CALLS" | tr -d ' ' || printf 0; }

export KB_CAPTURE_SYNC=1
. "$HOOKS_DIR/kb-hook-lib.sh"
hook_deadline_init

echo "== once a day =="
KB_HOOK_GC=0 hook_gc_daily
check "KB_HOOK_GC=0 starts nothing" 0 "$(calls)"
hook_gc_daily
hook_gc_daily
check "one cleanup for two starts of the same day" 1 "$(calls)"
check "it asks for the removals only" "doctor --hooks --fix --gc-only" "$(cat "$GC_CALLS")"
printf '2000-01-01\n' >"$XDG_CACHE_HOME/kb/hooks-gc-day"
hook_gc_daily
check "the next day starts another" 2 "$(calls)"

echo "== kb-wake.sh starts it =="
rm -f "$GC_CALLS" "$XDG_CACHE_HOME/kb/hooks-gc-day"
printf '%s' '{"session_id":"gc-sid","cwd":"/nonexistent"}' | bash "$HOOKS_DIR/kb-wake.sh" >/dev/null 2>&1
check "a session start runs the cleanup" 1 "$(calls)"

echo "== a lock file removed under a waiter =="
if command -v flock >/dev/null 2>&1; then
  export KB_CAPTURE_LOCKS="$TMPROOT/locks"
  mkdir -p "$KB_CAPTURE_LOCKS"
  : >"$TMPROOT/t.jsonl"
  lock="$KB_CAPTURE_LOCKS/$(hook_capture_key "$TMPROOT/t.jsonl").cap.lock"
  # Holds the lock, removes the file the way the cleanup does, then lets go.
  (
    exec 9>"$lock"
    flock 9
    : >"$TMPROOT/holding"
    sleep 1
    rm -f "$lock"
  ) &
  for _ in $(seq 100); do [ -f "$TMPROOT/holding" ] && break; sleep 0.05; done
  held() { if flock -n "$lock" true 2>/dev/null; then printf free; else printf held; fi; }
  got="$(hook_capture_lock_run "$TMPROOT/t.jsonl" 8000 held)"
  wait
  check "the capture holds the lock of the file now at that path" held "$got"

  # Where /dev/fd cannot be compared, a capture still runs instead of looping.
  eval "$(sed -n '/^cap_req_bump() {/,/^}/p' "$HOOKS_DIR/kb-capture-omp.sh")"
  (
    [() { case " $* " in *" -ef "*) return 1 ;; esac; builtin [ "$@"; }
    hook_capture_lock_run "$TMPROOT/t.jsonl" 0 printf ran >"$TMPROOT/ran"
    cap_req_bump "$TMPROOT/k"
    : >"$TMPROOT/ended"
  ) &
  pid=$!
  for _ in $(seq 100); do [ -f "$TMPROOT/ended" ] && break; sleep 0.05; done
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  check "no usable /dev/fd: the capture runs" ran "$(cat "$TMPROOT/ran" 2>/dev/null)"
  check "no usable /dev/fd: the request is counted once" 1 "$(cat "$TMPROOT/k.req" 2>/dev/null)"
  unset KB_CAPTURE_LOCKS
else
  echo "skip    - no flock"
fi

echo "== no table, no temporary file =="
eval "$(sed -n '/^cap_tab_del() {/,/^}/p' "$HOOKS_DIR/kb-capture-omp.sh")"
mkdir -p "$TMPROOT/tab"
cap_tab_del "$TMPROOT/tab/k.seg" 1
check "nothing is left behind" 0 "$(find "$TMPROOT/tab" -type f | wc -l | tr -d ' ')"
printf '1\ta\tx\n2\tb\ty\n' >"$TMPROOT/tab/k.seg"
cap_tab_del "$TMPROOT/tab/k.seg" 1
check "a row is still dropped" "$(printf '2\tb\ty')" "$(cat "$TMPROOT/tab/k.seg")"

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
