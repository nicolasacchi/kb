#!/usr/bin/env bash
# kb-omp-left.sh - a repair to run once, by hand (WAYS-LEFT).
#
# omp captures used to hold the live conversation alone: what a person went back
# from was not in them. A session that goes on is captured again by itself, with
# everything. This script finds the sessions that do not go on, and captures
# again only those whose file really holds messages that were left behind.
#
#   kb-omp-left.sh            say which they are; changes nothing
#   kb-omp-left.sh --apply    capture them again (needs KB_SESSIONS_DIR)
#   kb-omp-left.sh [--apply] FILE...    look at these session files only
#
# It reads omp's session files and never writes to them. It prints file names
# and counts, no text of a conversation. Running it again does no harm.
set -u

apply=""
files=()
for a in "$@"; do
  case "$a" in
    --apply) apply=1 ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "kb-omp-left.sh: unknown option $a" >&2; exit 2 ;;
    *) files+=("$a") ;;
  esac
done
command -v jq >/dev/null 2>&1 || { echo "kb-omp-left.sh: jq is needed" >&2; exit 1; }
here="$(cd "$(dirname "$0")" && pwd)" || exit 1
if [ -n "$apply" ] && [ -z "${KB_SESSIONS_DIR:-}" ]; then
  echo "kb-omp-left.sh: KB_SESSIONS_DIR is not set, so nothing can be captured" >&2
  exit 1
fi

if [ "${#files[@]}" -eq 0 ]; then
  root="${PI_CODING_AGENT_DIR:-$HOME/.omp/agent}/sessions"
  # <cwd>/<session>.jsonl; the files of subagents lie one level deeper.
  while IFS= read -r -d '' f; do files+=("$f"); done \
    < <(find "$root" -mindepth 2 -maxdepth 2 -type f -name '*.jsonl' -print0 2>/dev/null | sort -z)
fi

# How many messages of a session file were left behind, by the rule of
# TRANSLATE in kb-capture-omp.sh: what is off the chain that ends at the last
# entry (or the one it names), after the last /clear of that chain. 0 when the
# chain does not reach the first entry: nothing is known then.
left_in() {
  jq -cR 'fromjson? | select(type == "object")
      | if .type == "session" then {h: 1, id}
        else select(.type != "title" and (.id | type) == "string")
          | {id, p: .parentId, c: (.type == "reset_boundary"),
             m: (.type == "message" and ((.message.role // "") | IN("user", "assistant", "toolResult"))),
             late: ((.activeLeafId? // null) as $a | $a != null and $a != .id),
             a: .activeLeafId}
        end' "$1" 2>/dev/null \
  | jq -s '(map(select(.h)) | first) as $head | map(select(.h | not)) as $es
      | ($es | length) as $n
      | if $n == 0 then 0 else
          ($es[-1]) as $last
          | (if $last.a != null and any($es[]; .id == $last.a) then $last.a else $last.id end) as $leaf
          | (reduce range($n - 1; -1; -1) as $i ({cur: $leaf, on: {}, clear: -1, root: null};
              if .cur != null and $es[$i].id == .cur then
                .on[$i | tostring] = true | .root = $es[$i]
                | (if $es[$i].c and .clear < 0 then .clear = $i else . end)
                | .cur = $es[$i].p
              else . end)) as $w
          | if $w.root == null or ($head != null and $w.root.p != null and $w.root.p != $head.id) then 0
            else [range($w.clear + 1; $n) | select(($w.on[tostring] | not) and $es[.].m and ($es[.].late | not))] | length
            end
        end' 2>/dev/null
}

seen=0 found=0 again=0
for f in ${files[@]+"${files[@]}"}; do
  [ -f "$f" ] && [ -r "$f" ] || { echo "cannot read $f" >&2; continue; }
  seen=$((seen + 1))
  n="$(left_in "$f")"
  case "$n" in ''|0|*[!0-9]*) continue ;; esac
  found=$((found + 1))
  printf '%6d left behind  %s\n' "$n" "$f"
  [ -n "$apply" ] || continue
  if said="$("$here/kb-capture-omp.sh" "$f" 2>&1 >/dev/null </dev/null)" && [ -z "$said" ]; then
    again=$((again + 1))
  else
    printf '        not captured: %s\n' "${said:-the capture failed}" >&2
  fi
done
echo "$found of $seen omp sessions have messages that were left behind."
if [ -n "$apply" ]; then
  echo "$again captured again."
  [ "$again" -eq "$found" ]
elif [ "$found" -gt 0 ]; then
  echo "Nothing was changed. Add --apply to capture them again."
fi
