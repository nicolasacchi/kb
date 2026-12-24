#!/usr/bin/env bash
# Sourced by the hook tests, never executed.
#
# Counts the programs a hook starts. A tool-call hook runs hundreds of times in
# a session, so its process count is a property worth pinning.
#
# exec_shims <dir> - fill <dir> with one shim per program the hooks may use. A
# shim appends its own name to $EXEC_LOG, then becomes the real program. Run a
# hook with PATH=<dir> alone: a program without a shim is then not found at all,
# so a new one cannot go uncounted. The hook's own interpreter counts too (its
# shebang looks `bash` up on PATH). Shell builtins do not show.
exec_shims() {
  local dir="$1" t real
  mkdir -p "$dir" || return 1
  for t in awk basename bash cat chmod cksum cp curl cut date dirname env find flock git grep \
    head hostname jq ln mkdir mktemp mv readlink realpath rm rmdir sed setsid sha256sum sleep \
    sort stat tail timeout touch tr true uname wc; do
    real="$(type -P "$t")" || continue
    printf '#!%s\nprintf "%%s\\n" %s >>"$EXEC_LOG"\nexec "%s" "$@"\n' "$BASH" "$t" "$real" >"$dir/$t"
    chmod +x "$dir/$t" || return 1
  done
}

# exec_names - the logged names, sorted, on one line.
exec_names() { LC_ALL=C sort "$EXEC_LOG" 2>/dev/null | paste -sd' ' -; }
