#!/usr/bin/env bash
# Restart-or-start half of `just redeploy` / `just redeploy-code`, kept out of
# the justfile so scripts/redeploy-units-selftest.sh can drive it with stub
# systemctl / ss / curl on PATH (no live services touched).
#
#   redeploy-units.sh kb   CONFIG KB_BIN
#   redeploy-units.sh code KB_CODE_SERVER_BIN SPA_DIST [CONFIG]
#
# Per target:
#   1. A systemd user unit that manages the process is RESTARTED, not
#      shadowed by a second copy. Override: KB_REDEPLOY_UNIT (kb) /
#      KB_REDEPLOY_CODE_UNIT (code), a unit name, or `none` to force a spawn.
#      Otherwise a unit is found by its ExecStart: the kb binary with
#      `daemon` and the same --config (code: kb-code-server, and the same
#      --config when one is given). No unit name is hard-coded.
#   2. With no unit, the process starts under `env -i` plus an allow-list
#      (never the caller's environment, which may hold unrelated tokens).
#   3. The old process is stopped by what holds the listen port (read from
#      the config), not by matching a command line.
#   4. Then it verifies: the pid is alive, it is the one holding the port,
#      and /healthz answers. Any failure exits non-zero.
#
# Test/tuning knobs: KB_REDEPLOY_WAIT (seconds to wait, default 20),
# KB_REDEPLOY_LOG_DIR (default <state-dir>/kb/redeploy).
set -euo pipefail

WAIT="${KB_REDEPLOY_WAIT:-20}"
KB_DEFAULT_ADDR="127.0.0.1:4000"
CODE_DEFAULT_ADDR="127.0.0.1:4747"

die() { echo "!!! $*" >&2; exit 1; }
say() { echo ">>> $*"; }

# Variables a spawned daemon may inherit. HOME/PATH/USER/LANG/LC_*/XDG_* are
# the process basics; KB_* are the documented kb knobs (KB_HOME, KB_*_DIR,
# KB_SPA_DIST, KB_ALLOW_NO_AUTH, the share-token names ...); KB_CODE_* are
# kb-code's; CLAUDE_CONFIG_DIR locates Claude Code's directory; RUST_LOG is the
# log filter. Everything else is dropped.
allowlisted_env() {
  local v
  while IFS= read -r v; do
    case "$v" in
      HOME | PATH | USER | LOGNAME | LANG | RUST_LOG | CLAUDE_CONFIG_DIR | KB_* | XDG_* | LC_*) printf '%s\n' "$v" ;;
    esac
  done < <(compgen -e)
}

canon() { realpath -m -- "$1" 2>/dev/null || printf '%s' "$1"; }

# True when the padded argv string " ... " carries `--config <cfg>` (or
# `--config=<cfg>`) for this config, raw or canonical. No word splitting: a
# path with spaces or glob characters stays intact.
argv_has_config() { # argv_has_config <argv> <cfg>
  local argv=" $1 " cfg="$2" c
  for c in "$cfg" "$(canon "$cfg")"; do
    case "$argv" in
      *" --config $c "* | *" --config=$c "*) return 0 ;;
    esac
  done
  return 1
}
argv_any_config() { case " $1 " in *" --config "* | *" --config="*) return 0 ;; esac; return 1; }

# Print "<unit>\t<ExecStart path>" for the unit managing this process, or
# nothing. Exits 2 when ambiguous.
# find_unit <kind: kb|code> <config-or-empty>
find_unit() {
  local kind="$1" cfg="$2" override
  if [ "$kind" = kb ]; then override="${KB_REDEPLOY_UNIT:-}"; else override="${KB_REDEPLOY_CODE_UNIT:-}"; fi
  if [ -n "$override" ]; then
    [ "$override" = none ] || printf '%s\t\n' "$override"
    return 0
  fi
  command -v systemctl >/dev/null 2>&1 || return 0
  local u state line path argv bin found=() n
  while read -r u state _; do
    case "$u" in *.service) ;; *) continue ;; esac
    case "$u" in *@.service) continue ;; esac
    case "$state" in masked*) continue ;; esac
    line="$(systemctl --user show -p ExecStart --value -- "$u" 2>/dev/null || true)"
    [ -n "$line" ] || continue
    path="${line#*path=}"; path="${path%% ; *}"
    argv="${line#*argv[]=}"
    [ "$argv" != "$line" ] || continue
    argv="${argv%% ; *}"
    bin="$(basename -- "$path")"
    if [ "$kind" = kb ]; then
      [ "$bin" = kb ] || continue
      case " $argv " in *" daemon "*) ;; *) continue ;; esac
      if ! argv_has_config "$argv" "$cfg"; then
        argv_any_config "$argv" || echo "!!! warning: $u runs kb daemon without --config; not matched to $cfg (set KB_REDEPLOY_UNIT to manage it)" >&2
        continue
      fi
    else
      [ "$bin" = kb-code-server ] || continue
      if [ -n "$cfg" ] && argv_any_config "$argv" && ! argv_has_config "$argv" "$cfg"; then continue; fi
    fi
    # A unit that is not enabled only counts while it is running.
    case "$state" in
      enabled* | static | generated | alias | linked*) ;;
      *) systemctl --user is-active --quiet -- "$u" 2>/dev/null || continue ;;
    esac
    found+=("$u"$'\t'"$path")
  done < <(systemctl --user list-unit-files --type=service --no-legend --no-pager 2>/dev/null || true)
  n="${#found[@]}"
  if [ "$n" -gt 1 ]; then
    echo "!!! ${n} systemd user units match (${found[*]%%$'\t'*}); set KB_REDEPLOY_UNIT / KB_REDEPLOY_CODE_UNIT (or none)" >&2
    return 2
  fi
  [ "$n" = 1 ] && printf '%s\n' "${found[0]}"
  return 0
}

# addr_of <config-or-empty> <default>: `addr = "host:port"` of [server].
addr_of() {
  local cfg="$1" def="$2" a=""
  if [ -n "$cfg" ] && [ -f "$cfg" ]; then
    a="$(awk '
      /^[[:space:]]*\[/ { sec = ($0 ~ /^[[:space:]]*\[server\][[:space:]]*(#.*)?$/) }
      sec && /^[[:space:]]*addr[[:space:]]*=/ { gsub(/^[^=]*=[[:space:]]*"?|"?[[:space:]]*(#.*)?$/, ""); print; exit }
    ' "$cfg")"
  fi
  printf '%s\n' "${a:-$def}"
}

# Default kb-code config path, mirroring KbPaths (KB_CONFIG_DIR, KB_HOME,
# XDG_CONFIG_HOME) on Linux.
default_code_config() {
  local d
  if [ -n "${KB_CONFIG_DIR:-}" ]; then d="$KB_CONFIG_DIR"
  elif [ -n "${KB_HOME:-}" ]; then d="$KB_HOME/config"
  else d="${XDG_CONFIG_HOME:-$HOME/.config}/kb"; fi
  printf '%s/kb-code.toml\n' "$d"
}

port_of() { printf '%s\n' "${1##*:}"; }
# Probe host for the health URL: a wildcard bind answers on loopback.
url_of() {
  local host="${1%:*}"
  case "$host" in 0.0.0.0 | '[::]' | '::' | '') host=127.0.0.1 ;; esac
  printf 'http://%s:%s/healthz\n' "$host" "$(port_of "$1")"
}

# pids listening on a TCP port, one per line.
holders() {
  ss -H -ltnp "sport = :$1" 2>/dev/null | grep -o 'pid=[0-9]*' | cut -d= -f2 | sort -u || true
}

# comm_of <pid>: the process's command name (what it was executed as).
comm_of() { cat "/proc/$1/comm" 2>/dev/null || ps -o comm= -p "$1" 2>/dev/null || true; }

# stop_port <port>: refuse a holder that is not kb / kb-code-server (unless
# KB_REDEPLOY_FORCE=1), then TERM, wait, KILL, wait, fail if still held.
stop_port() {
  local port="$1" pids _ p c
  pids="$(holders "$port")"
  [ -n "$pids" ] || return 0
  for p in $pids; do
    c="$(comm_of "$p")"
    case "$c" in
      kb | kb-code-server) ;;
      *) [ "${KB_REDEPLOY_FORCE:-}" = 1 ] || die "port $port is held by pid $p (${c:-unknown}), not kb or kb-code-server; not killing it (KB_REDEPLOY_FORCE=1 overrides)" ;;
    esac
  done
  echo "    port $port held by pid(s) ${pids//$'\n'/ }; sending TERM"
  # shellcheck disable=SC2086
  kill -TERM $pids 2>/dev/null || true
  for _ in $(seq 1 $((WAIT * 5))); do [ -z "$(holders "$port")" ] && return 0; sleep 0.2; done
  pids="$(holders "$port")"
  echo "    still held by ${pids//$'\n'/ }; sending KILL"
  # shellcheck disable=SC2086
  kill -KILL $pids 2>/dev/null || true
  for _ in $(seq 1 25); do [ -z "$(holders "$port")" ] && return 0; sleep 0.2; done
  die "port $port is still held after KILL"
}

# start_clean <log> <cmd...>: print the new pid on stdout.
start_clean() {
  local log="$1"; shift
  local envs=() v
  while IFS= read -r v; do envs+=("$v=${!v}"); done < <(allowlisted_env)
  mkdir -p -- "$(dirname -- "$log")"
  env -i "${envs[@]}" nohup "$@" >"$log" 2>&1 &
  local pid=$!
  disown "$pid" 2>/dev/null || true
  printf '%s\n' "$pid"
}

# verify <pid> <addr> <label> <log>
verify() {
  local pid="$1" addr="$2" label="$3" log="$4" port url ok=0
  port="$(port_of "$addr")"; url="$(url_of "$addr")"
  for _ in $(seq 1 $((WAIT * 5))); do
    kill -0 "$pid" 2>/dev/null || die "$label (pid $pid) is not running; see $log"
    if grep -qx "$pid" < <(holders "$port") && curl -fsS -o /dev/null --max-time 2 "$url" 2>/dev/null; then ok=1; break; fi
    sleep 0.2
  done
  if [ "$ok" != 1 ]; then
    echo "!!! $label: pid $pid alive but not confirmed within ${WAIT}s (port $port holders: $(holders "$port" | tr '\n' ' '); health $url); see $log" >&2
    exit 1
  fi
  echo "    verified: $label pid $pid holds :$port and $url answers"
}

log_dir() {
  printf '%s\n' "${KB_REDEPLOY_LOG_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/kb/redeploy}"
}

restart_unit() { # restart_unit <unit> <unit-binary> <fresh-binary> <label> <addr>
  local unit="$1" ubin="$2" fresh="$3" label="$4" addr="$5" pid
  if [ -n "$ubin" ] && [ "$(canon "$ubin")" != "$(canon "$fresh")" ]; then
    if [ "${KB_REDEPLOY_ALLOW_STALE_BIN:-}" = 1 ]; then
      echo "!!! warning: $unit runs $ubin, not the fresh build $fresh; restarting anyway" >&2
    else
      die "$unit runs $ubin, not the fresh build $fresh; point its ExecStart at the build or install it, or set KB_REDEPLOY_ALLOW_STALE_BIN=1"
    fi
  fi
  say "restarting systemd user unit $unit"
  systemctl --user restart -- "$unit" || die "systemctl restart $unit failed"
  pid="$(systemctl --user show -p MainPID --value -- "$unit")"
  { [ -n "$pid" ] && [ "$pid" != 0 ]; } || die "$unit has no MainPID after restart"
  verify "$pid" "$addr" "$label ($unit)" "journalctl --user -u $unit"
}

main_kb() {
  local cfg="$1" bin="$2" unit addr pid log
  [ -x "$bin" ] || die "kb binary not executable: $bin"
  addr="$(addr_of "$cfg" "$KB_DEFAULT_ADDR")"
  unit="$(find_unit kb "$cfg")" || exit 1
  if [ -n "$unit" ]; then restart_unit "${unit%%$'\t'*}" "${unit#*$'\t'}" "$bin" "kb daemon" "$addr"; return; fi
  say "no systemd unit manages the daemon for $cfg; starting with a clean environment"
  "$bin" --config "$cfg" daemon stop >/dev/null 2>&1 || true
  stop_port "$(port_of "$addr")"
  log="$(log_dir)/kb-daemon-$(basename -- "$cfg").log"
  pid="$(start_clean "$log" "$bin" --config "$cfg" daemon)"
  verify "$pid" "$addr" "kb daemon" "$log"
  echo "    log: $log"
}

main_code() {
  local bin="$1" spa="$2" cfg="${3:-}" unit addr pid log
  [ -x "$bin" ] || die "kb-code-server not executable: $bin"
  addr="$(addr_of "${cfg:-$(default_code_config)}" "$CODE_DEFAULT_ADDR")"
  unit="$(find_unit code "$cfg")" || exit 1
  if [ -n "$unit" ]; then restart_unit "${unit%%$'\t'*}" "${unit#*$'\t'}" "$bin" "kb-code-server" "$addr"; return; fi
  say "no systemd unit manages kb-code-server; starting with a clean environment"
  stop_port "$(port_of "$addr")"
  log="$(log_dir)/kb-code-server.log"
  if [ -n "$cfg" ]; then
    pid="$(KB_CODE_SPA_DIST="$spa" start_clean "$log" "$bin" --config "$cfg")"
  else
    pid="$(KB_CODE_SPA_DIST="$spa" start_clean "$log" "$bin")"
  fi
  verify "$pid" "$addr" "kb-code-server" "$log"
  echo "    log: $log"
}

case "${1:-}" in
  kb) [ $# -eq 3 ] || die "usage: $0 kb CONFIG KB_BIN"; main_kb "$2" "$3" ;;
  code) [ $# -ge 3 ] && [ $# -le 4 ] || die "usage: $0 code BIN SPA_DIST [CONFIG]"; main_code "$2" "$3" "${4:-}" ;;
  *) die "usage: $0 kb CONFIG KB_BIN | code BIN SPA_DIST [CONFIG]" ;;
esac
