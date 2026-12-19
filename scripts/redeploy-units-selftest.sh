#!/usr/bin/env bash
# Self-test for scripts/redeploy-units.sh (run by `just ci-selfcheck`).
# Drives the real script against stub systemctl / ss / curl on PATH and stub
# daemon binaries; no live service, port or unit is touched.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
fail=0
# shellcheck disable=SC2329  # invoked by the EXIT trap
cleanup() {
  [ -f "$work/allpids" ] && while read -r p; do kill -KILL "$p" 2>/dev/null || true; done <"$work/allpids"
  rm -rf "$work"
}
trap cleanup EXIT

S="$work/stub"; mkdir -p "$work/bin" "$S/exec"

cat >"$work/bin/systemctl" <<'STUB'
#!/usr/bin/env bash
# only `--user` forms the script uses
shift # --user
case "$1" in
  list-unit-files) cat "$KB_TEST_STUB/units" ;;
  show)
    # show -p PROP --value -- UNIT
    prop="$3"; unit="$6"
    case "$prop" in
      ExecStart) cat "$KB_TEST_STUB/exec/$unit" 2>/dev/null ;;
      MainPID) cat "$KB_TEST_STUB/mainpid" ;;
    esac ;;
  is-active) [ -e "$KB_TEST_STUB/active" ] ;;
  restart) echo "$3" >>"$KB_TEST_STUB/restarts" ;;
  *) exit 1 ;;
esac
STUB
cat >"$work/bin/ss" <<'STUB'
#!/usr/bin/env bash
# ss -H -ltnp "sport = :PORT": one line per LIVE pid listed in holders.PORT
port="${3##*:}"
[ -f "$KB_TEST_STUB/holders.$port" ] || exit 0
while read -r p; do
  kill -0 "$p" 2>/dev/null && echo "LISTEN 0 128 127.0.0.1:$port 0.0.0.0:* users:((\"x\",pid=$p,fd=3))"
done <"$KB_TEST_STUB/holders.$port"
exit 0
STUB
cat >"$work/bin/curl" <<'STUB'
#!/usr/bin/env bash
echo "${@: -1}" >>"$KB_TEST_STUB/curl.urls"
[ -f "$KB_TEST_STUB/health_ok" ]
STUB
# A daemon stub: records its environment and pid, takes the port, then idles.
cat >"$work/bin/daemon-stub" <<'STUB'
#!/usr/bin/env bash
case "$*" in *" stop") echo stop >>"$KB_TEST_STUB/stops"; exit 0 ;; esac
env >"$KB_TEST_STUB/env.out"
echo "$*" >"$KB_TEST_STUB/argv.out"
[ -n "${KB_TEST_EXIT:-}" ] && exit 1
echo "$$" >>"$KB_TEST_STUB/holders.$KB_TEST_PORT"
echo "$$" >>"$KB_TEST_STUB/../allpids"
exec sleep 60
STUB
chmod +x "$work"/bin/*
cp "$work/bin/daemon-stub" "$work/bin/kb"   # `kb --config C daemon stop` is called too
cp "$work/bin/daemon-stub" "$work/bin/kb-code-server"
BIN_KB="$work/bin/kb"; BIN_CODE="$work/bin/kb-code-server"

reset() {
  rm -rf "$S"; mkdir -p "$S/exec"; : >"$S/units"; touch "$S/health_ok"
  cfg="$work/kb.toml"; printf '[server]\naddr = "127.0.0.1:4555"\n' >"$cfg"
}
# run <args...> -> sets out, rc. Hostile caller env: a secret, plus a KB_ knob.
run() {
  out="$(env KB_TEST_STUB="$S" KB_REDEPLOY_WAIT=2 KB_REDEPLOY_LOG_DIR="$work/logs" \
    PATH="$work/bin:$PATH" HOME="$work/home" SECRET_API_TOKEN=hunter2 AWS_SECRET_ACCESS_KEY=x \
    KB_TEST_PORT="${PORT:-4555}" "$@" 2>&1)"
  rc=$?
}
# Holders are COPIES of bash named kb / nginx, so /proc/PID/comm reads kb / nginx. A
# symlink to sleep is not portable: multi-call coreutils (uutils, the default on newer
# Ubuntu runners) refuse to run under an unknown name, and the holder dies at once.
mkdir -p "$work/orph"; cp "$(command -v bash)" "$work/orph/kb"; cp "$(command -v bash)" "$work/orph/nginx"
orphan() { # orphan <port> [name]: a process holding the port, started with an odd command line
  ( setsid bash -c 'echo $$ >>"$1"; exec "$2" -c "for _ in \$(seq 600); do sleep 0.1; done"' _ "$S/holders.$1" "$work/orph/${2:-kb}" >/dev/null 2>&1 & )
  for _ in $(seq 1 25); do [ -s "$S/holders.$1" ] && break; sleep 0.1; done
  cat "$S/holders.$1" >>"$work/allpids"
}
check() { # check <label> <cond-exit> [detail]
  if [ "$2" -eq 0 ]; then echo "ok: $1"; else echo "SELFTEST FAIL: $1" >&2; echo "${3:-$out}" | tail -12 >&2; fail=1; fi
}
has() { grep -q -- "$1" <<<"$out"; }

unit_line() { # unit_line <unit> <argv...>  (state via UNIT_STATE, default enabled)
  echo "$1.service ${UNIT_STATE:-enabled} enabled" >>"$S/units"
  echo "{ path=$2 ; argv[]=$* ; ignore_errors=no ; start_time=[n/a] }" | sed "s/argv\[\]=$1 /argv[]=/" >"$S/exec/$1.service"
}

# 1. unit found by ExecStart (kb binary + daemon + same config): restarted, not spawned
reset; unit_line kbu "$BIN_KB" --config "$cfg" daemon
unit_line other "$BIN_KB" --config /elsewhere/kb.toml daemon
unit_line unrelated /usr/bin/sleep 5
orphan 4555; mp="$(head -1 "$S/holders.4555")"; echo "$mp" >"$S/mainpid"
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "kb: matching unit restarted, exit 0" "$rc"
check "kb: only the matching unit was restarted" "$([ "$(cat "$S/restarts")" = kbu.service ] && echo 0 || echo 1)"
check "kb: nothing spawned beside the unit" "$([ ! -e "$S/env.out" ] && echo 0 || echo 1)"
check "kb: verified the unit's MainPID" "$(has "verified: kb daemon (kbu.service) pid $mp" && echo 0 || echo 1)"

# 2. explicit override wins, and `none` forces a spawn even when a unit matches
reset; unit_line kbu "$BIN_KB" --config "$cfg" daemon
orphan 4555; head -1 "$S/holders.4555" >"$S/mainpid"
run env KB_REDEPLOY_UNIT=custom.service bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "override unit restarted" "$([ "$(cat "$S/restarts")" = custom.service ] && echo 0 || echo 1)"
reset; unit_line kbu "$BIN_KB" --config "$cfg" daemon
run env KB_REDEPLOY_UNIT=none bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "override none spawns, no restart" "$([ ! -e "$S/restarts" ] && [ -e "$S/env.out" ] && echo 0 || echo 1)"

# 3. two matching units: refuse, name the override
reset; unit_line a "$BIN_KB" --config "$cfg" daemon; unit_line b "$BIN_KB" --config "$cfg" daemon
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "ambiguous units fail" "$([ "$rc" -ne 0 ] && has KB_REDEPLOY_UNIT && echo 0 || echo 1)"

# 4. no unit: clean environment; the old holder (odd command line) is stopped by port
reset; unit_line other "$BIN_KB" --config /elsewhere/kb.toml daemon
orphan 4555; old="$(head -1 "$S/holders.4555")"
run env KB_HOME=/kbhome LC_ALL=C XDG_STATE_HOME="$work/xdg" bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "spawn: exit 0 and verified" "$rc"
check "spawn: old holder gone" "$(kill -0 "$old" 2>/dev/null && echo 1 || echo 0)"
check "spawn: caller secrets not inherited" "$(grep -q 'SECRET_API_TOKEN\|AWS_SECRET' "$S/env.out" && echo 1 || echo 0)"
check "spawn: allow-list passed (HOME, PATH, KB_HOME, LC_ALL, XDG_*)" "$(grep -q '^HOME=' "$S/env.out" && grep -q '^PATH=' "$S/env.out" && grep -q '^KB_HOME=/kbhome' "$S/env.out" && grep -q '^LC_ALL=C' "$S/env.out" && grep -q '^XDG_STATE_HOME=' "$S/env.out" && echo 0 || echo 1)"
offenders="$(cut -d= -f1 "$S/env.out" | grep -vE '^(HOME|PATH|USER|LOGNAME|LANG|RUST_LOG|KB_.*|XDG_.*|LC_.*|PWD|SHLVL|_|OLDPWD)$' || true)"
check "spawn: only allow-listed names" "$([ -z "$offenders" ] && echo 0 || echo 1)" "$offenders"
check "spawn: health URL derived from the config port" "$(grep -q '127.0.0.1:4555/healthz' "$S/curl.urls" && echo 0 || echo 1)"

# 5. kb-code: stop by port read from config, never by cmdline; SPA dist reaches it
reset; ccfg="$work/kb-code.toml"; printf '[server]\naddr = "127.0.0.1:4888"\n' >"$ccfg"
orphan 4888; old="$(head -1 "$S/holders.4888")"
PORT=4888 run bash "$here/redeploy-units.sh" code "$BIN_CODE" /spa/dist "$ccfg"
check "code: exit 0" "$rc"
check "code: old server on the config's port stopped" "$(kill -0 "$old" 2>/dev/null && echo 1 || echo 0)"
check "code: --config forwarded, KB_CODE_SPA_DIST set" "$(grep -q -- '--config' "$S/argv.out" && grep -q '^KB_CODE_SPA_DIST=/spa/dist' "$S/env.out" && echo 0 || echo 1)"
# default port 4747 and the default config path come from KB_HOME
reset; mkdir -p "$work/kbh/config"; printf '[server]\naddr = "127.0.0.1:4777"\n' >"$work/kbh/config/kb-code.toml"
PORT=4777 run env KB_HOME="$work/kbh" bash "$here/redeploy-units.sh" code "$BIN_CODE" /spa/dist
check "code: default config path from KB_HOME gives the port" "$(grep -q ':4777/healthz' "$S/curl.urls" && echo 0 || echo 1)"
# code unit by ExecStart (kb-code-server), not spawned
reset; unit_line cu "$BIN_CODE"; orphan 4747; head -1 "$S/holders.4747" >"$S/mainpid"
PORT=4747 run env XDG_CONFIG_HOME="$work/none" bash "$here/redeploy-units.sh" code "$BIN_CODE" /spa/dist
check "code: unit restarted by ExecStart match" "$([ "$rc" -eq 0 ] && [ "$(cat "$S/restarts")" = cu.service ] && [ ! -e "$S/env.out" ] && echo 0 || echo 1)"

# 6. failure paths are loud
reset; PORT=4555 run env KB_TEST_EXIT=1 bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "process exiting at once fails" "$([ "$rc" -ne 0 ] && has 'not running' && echo 0 || echo 1)"
reset; rm "$S/health_ok"
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "health never answering fails" "$([ "$rc" -ne 0 ] && has 'not confirmed' && echo 0 || echo 1)"
reset; unit_line kbu "$BIN_KB" --config "$cfg" daemon
orphan 4555; echo $$ >"$S/mainpid" # alive, but not the port holder
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "a live pid that does not hold the port fails" "$([ "$rc" -ne 0 ] && has 'not confirmed' && echo 0 || echo 1)"

# 7. review fixes
# 7a. config path with a space still matches the unit (no word splitting, no second copy)
reset; cfg="$work/my dir/kb.toml"; mkdir -p "$work/my dir"; printf '[server]\naddr = "127.0.0.1:4555"\n' >"$cfg"
unit_line sp "$BIN_KB" --config "$cfg" daemon
orphan 4555; head -1 "$S/holders.4555" >"$S/mainpid"
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "space in config path: unit matched and restarted, nothing spawned" "$([ "$rc" -eq 0 ] && [ "$(cat "$S/restarts")" = sp.service ] && [ ! -e "$S/env.out" ] && echo 0 || echo 1)"
# 7b. masked unit ignored; disabled+inactive ignored; disabled+active used
reset; UNIT_STATE=masked unit_line m "$BIN_KB" --config "$cfg" daemon
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "masked unit ignored (spawned instead)" "$([ "$rc" -eq 0 ] && [ ! -e "$S/restarts" ] && [ -e "$S/env.out" ] && echo 0 || echo 1)"
reset; UNIT_STATE=disabled unit_line d "$BIN_KB" --config "$cfg" daemon
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "disabled inactive unit ignored" "$([ "$rc" -eq 0 ] && [ ! -e "$S/restarts" ] && [ -e "$S/env.out" ] && echo 0 || echo 1)"
reset; UNIT_STATE=disabled unit_line d "$BIN_KB" --config "$cfg" daemon; touch "$S/active"
orphan 4555; head -1 "$S/holders.4555" >"$S/mainpid"
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "disabled but active unit restarted" "$([ "$rc" -eq 0 ] && [ "$(cat "$S/restarts")" = d.service ] && echo 0 || echo 1)"
# 7c. unrelated holder (nginx) must survive and the run must fail
reset; orphan 4555 nginx; old="$(head -1 "$S/holders.4555")"
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "non-kb holder refused and still alive" "$([ "$rc" -ne 0 ] && has 'not killing' && kill -0 "$old" 2>/dev/null && echo 0 || echo 1)"
kill -KILL "$old" 2>/dev/null || true
# 7d. unit runs a different binary than the build: fail, unless allowed
reset; unit_line stale /opt/old/kb --config "$cfg" daemon
orphan 4555; head -1 "$S/holders.4555" >"$S/mainpid"
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "stale unit binary fails before restart" "$([ "$rc" -ne 0 ] && has 'not the fresh build' && [ ! -e "$S/restarts" ] && echo 0 || echo 1)"
run env KB_REDEPLOY_ALLOW_STALE_BIN=1 bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "KB_REDEPLOY_ALLOW_STALE_BIN=1 restarts with a warning" "$([ "$rc" -eq 0 ] && has 'warning' && [ "$(cat "$S/restarts")" = stale.service ] && echo 0 || echo 1)"
# 7e. unit with daemon but no --config: warned, not silently ignored
reset; unit_line nocfg "$BIN_KB" daemon
run bash "$here/redeploy-units.sh" kb "$cfg" "$BIN_KB"
check "kb unit without --config produces a warning" "$(has 'without --config' && echo 0 || echo 1)"

exit "$fail"
