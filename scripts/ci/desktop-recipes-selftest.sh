#!/usr/bin/env bash
# Self-test for the example recipes of docs/desktop.md (contrib/desktop/). No
# desktop, no bar, no kb: each command a recipe calls is a stub that writes down
# what it was given. It proves the shapes, the quoting of odd project names and
# what happens when nobody waits or kb does not answer. It does NOT prove that a
# real bar or window manager does what its documentation says.
#
# It also holds the rule those recipes come from: kb itself names no window
# manager and no bar.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
recipes="$repo/contrib/desktop"
command -v jq >/dev/null || { echo "jq is missing" >&2; exit 1; }
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fails=0
fail() { echo "FAIL: $*" >&2; fails=$((fails + 1)); }
same() { [ "$2" = "$3" ] || fail "$1: expected [$3], got [$2]"; }

# --- the stubs ----------------------------------------------------------------
mkdir "$work/bin"
stub() { cat > "$work/bin/$1"; chmod +x "$work/bin/$1"; }
# kb says $NEEDS and ends with $CODE, the way the real verb does.
stub kb <<'SH'
#!/bin/sh
printf '%s\n' "$*" >> "$LOG.kb"
case "$1 ${2:-}" in group*) [ -n "$GROUPS_NOW" ] || exit 1; printf '%s\n' "$GROUPS_NOW"; exit 0 ;; esac
case "$OLD_KB $*" in "1 "*--groups*) exit 2 ;; esac
[ -z "$NEEDS" ] || printf '%s\n' "$NEEDS"
exit "$CODE"
SH
for browser in firefox chromium notify-send; do
  stub "$browser" <<'SH'
#!/bin/sh
{ basename "$0"; printf '%s\n' "$@"; } >> "$LOG"
SH
done
# $HAVE: then only a command that holds it finds a window.
stub swaymsg <<'SH'
#!/bin/sh
printf '%s\n' "$#" "$1" > "$LOG.sway"
printf '%s\n' "$1" >> "$LOG.sways"
[ -z "$HAVE" ] && exit "$NO_WINDOW"
case $1 in *"$HAVE"*) exit 0 ;; esac
exit 2
SH
# $OLD: before the Lua configuration (0.54), which refuses the Lua form in words
# and ends with 0 all the same.
stub hyprctl <<'SH'
#!/bin/sh
case "$1 $2" in
  clients*) printf '%s\n' "$WINDOWS"; exit ;;
  "dispatch hl."*) [ -z "$OLD" ] || { echo "Invalid dispatcher"; exit 0; } ;;
esac
printf '%s\n' "$@" >> "$LOG.hypr"
echo ok
SH
export PATH="$work/bin:$PATH" LOG="$work/log" NEEDS="" CODE=0 NO_WINDOW=0 WINDOWS="[]" OLD="" HAVE="" OLD_KB="" GROUPS_NOW=""
unset KB_URL
fresh() { rm -f "$LOG" "$LOG".*; }

nobody='{"schema":"kb-needs/1","reached":true,"waiting":0,"working":2,"waiting_since":null,"just_started":false}'
two='{"schema":"kb-needs/1","reached":true,"waiting":2,"working":3,"waiting_since":200,"just_started":false}'
fresh_kb="${nobody/\"just_started\":false/\"just_started\":true}"
unsure='{"schema":"kb-needs/1","reached":true,"waiting":null,"working":2,"waiting_since":null,"just_started":false,"not_known":1}'
lost='{"schema":"kb-needs/1","reached":false,"waiting":null,"working":null,"waiting_since":null,"just_started":false}'
waits_in() { # the document with one project where somebody waits
  jq -cn --argjson doc "$two" --argjson name "$1" \
    '$doc + {projects: [{project: $name, waiting: 1, waiting_since: 200}, {project: "later", waiting: 1, waiting_since: 300}]}'
}

# --- the number on a bar ------------------------------------------------------
bar() { NEEDS="$1" CODE="$2" sh "$recipes/kb-bar.sh"; }
same "bar, nobody waits" "$(bar "$nobody" 0)" ""
same "bar, two wait" "$(bar "$two" 3)" '{"text":"2 waiting","tooltip":"3 working","class":"active"}'
same "bar, kb does not answer" "$(bar "$lost" 1 | jq -r .text)" "kb ?"
same "bar, kb cannot be sure" "$(bar "$unsure" 1 | jq -r .text)" "kb ?"
same "bar, kb was not told yet" "$(bar "${unsure/\"not_known\":1/\"not_known\":null}" 1 | jq -r .text)" "kb ?"
same "bar, two wait and one is not known" "$(bar "${two/\}/,\"not_known\":1\}}" 3 | jq -r .tooltip)" "3 working, 1 not known"
same "bar, no kb or one without the verb" "$(bar "" 127 | jq -r .text)" "kb ?"
same "bar, kb has just started" "$(bar "$fresh_kb" 0 | jq -r .text)" "kb …"
same "bar, one JSON line" "$(bar "$two" 3 | wc -l | tr -d ' ')" 1
# A follower: one line in, one line out, an empty one when it is over.
got="$(NEEDS="$two"$'\n'"$nobody" CODE=0 sh "$recipes/kb-bar.sh" --follow; echo end)"
same "bar, following" "$got" '{"text":"2 waiting","tooltip":"3 working","class":"active"}'$'\n\n''end'
grep -q -- '--follow' "$LOG.kb" || fail "bar --follow does not follow"
got="$(NEEDS="" CODE=2 sh "$recipes/kb-bar.sh" --follow | jq -r .text)"
same "bar, following a kb without the verb" "$got" "kb ?"
if grep -q -- '--projects' "$LOG.kb"; then fail "the bar asks for project names"; fi

# --- the key ------------------------------------------------------------------
for wm in sway hyprland; do
  key="$recipes/kb-next-$wm.sh"
  fresh; NEEDS="$nobody" CODE=0 sh "$key" || fail "$wm: nobody waits is no error"
  [ ! -e "$LOG" ] && [ ! -e "$LOG.sway" ] && [ ! -e "$LOG.hypr" ] || fail "$wm: nobody waits, and something happened"
  fresh; if NEEDS="$lost" CODE=1 sh "$key"; then fail "$wm: kb does not answer, exit 0"; fi
  same "$wm: kb does not answer" "$(cat "$LOG")" $'notify-send\nkb cannot say who waits'
  fresh; NEEDS="$(waits_in null)" CODE=3 sh "$key"
  same "$wm: no project" "$(tail -n 1 "$LOG" | sed 's/^--app=//')" "http://localhost:4000/terminals?needs=1"
done

# Names a folder can have. None may run, split, or match another window.
names=('shop' '-n' 'a.b' 'two words' 'caffè' "it's" '50%' 'a&b=c#d' '[x]{2}(y)|z^$*+?' \
  'say "hi"' 'back\slash' 'end\' 'q\"q' '$(touch pwned)' '`touch pwned`' 'x; exec y, z')
cd "$work" || exit 1
for name in "${names[@]}"; do
  json="$(jq -cn --arg n "$name" '$n')"
  encoded="$(jq -rn --arg n "$name" '$n | @uri')"
  page="http://localhost:4000/w/p/$encoded?needs=1"

  # The window is there: it is named exactly, and no browser starts.
  fresh; NEEDS="$(waits_in "$json")" CODE=3 sh "$recipes/kb-next-sway.sh"
  [ ! -e "$LOG" ] || fail "sway, $name: a browser started although the window is there"
  # Read the criteria back as sway 1.12 does (sway/criteria.c: a quote ends the
  # value unless a backslash stands before it, then \" becomes ").
  python3 -I - "$name" "$LOG.sway" <<'PY' || fail "sway, $name: criteria"
import re, sys
name = sys.argv[1]
count, command = open(sys.argv[2], encoding="utf-8").read().rstrip("\n").split("\n", 1)
assert count == "1", count
head, tail = '[title="', '"] focus'
assert command.startswith(head), command
end = next(i for i in range(len(head), len(command)) if command[i] == '"' and command[i - 1] != "\\")
assert command[end:] == tail, command
rule = re.compile(command[len(head):end].replace('\\"', '"'))
assert rule.search(f"{name}: (2) build · claude"), rule.pattern
for other in (f"x{name}: ", f"{name}x: ", f"{name} "):
    assert not rule.search(other), (rule.pattern, other)
if "." in name:
    assert not rule.search(name.replace(".", "x") + ": "), rule.pattern
PY
  # It is not: one is opened, with one address.
  fresh; NEEDS="$(waits_in "$json")" CODE=3 NO_WINDOW=2 sh "$recipes/kb-next-sway.sh"
  same "sway, $name: new window" "$(cat "$LOG")" $'firefox\n--new-window\n'"$page"

  windows="$(jq -cn --arg n "$name" '[{address: "0x1", title: ("x" + $n + ": a")}, {address: "0x2", title: ($n + "x: a")}, {address: "0x3", title: ($n + ": a")}, {address: "0x4", title: ($n + ": b")}]')"
  fresh; NEEDS="$(waits_in "$json")" CODE=3 WINDOWS="$windows" sh "$recipes/kb-next-hyprland.sh"
  same "hyprland, $name: window" "$(cat "$LOG.hypr")" $'dispatch\nhl.dsp.focus({ window = "address:0x3" })'
  [ ! -e "$LOG" ] || fail "hyprland, $name: a browser started although the window is there"
  fresh; NEEDS="$(waits_in "$json")" CODE=3 WINDOWS="$windows" OLD=1 sh "$recipes/kb-next-hyprland.sh"
  same "an older hyprland, $name: window" "$(cat "$LOG.hypr" 2>/dev/null)" $'dispatch\nfocuswindow\naddress:0x3'
  fresh; NEEDS="$(waits_in "$json")" CODE=3 WINDOWS="$(jq -c '.[:2]' <<<"$windows")" sh "$recipes/kb-next-hyprland.sh"
  same "hyprland, $name: new window" "$(cat "$LOG")" $'chromium\n--app='"$page"

  # The menu entry: read it back as the Desktop Entry Specification says.
  sh "$recipes/kb-desktop-entry.sh" "$name" > "$work/kb.desktop" || fail "entry, $name"
  python3 -I - "$name" "http://localhost:4000/w/p/$encoded" "$work/kb.desktop" <<'PY' || fail "entry, $name: content"
import sys
name, page, path = sys.argv[1:]
lines = open(path, encoding="utf-8").read().splitlines()
assert lines[0] == "[Desktop Entry]", lines
keys = dict(line.split("=", 1) for line in lines[1:])
assert keys["Name"].replace("\\\\", "\\") == "kb: " + name, keys
program, option, address = keys["Exec"].split(" ")
assert (program, option) == ("firefox", "--new-window"), keys
assert address[0] == address[-1] == '"', keys
assert address[1:-1].replace("%%", "%") == page, keys
PY
  if command -v desktop-file-validate >/dev/null; then
    desktop-file-validate "$work/kb.desktop" || fail "entry, $name: not valid"
  fi
done
[ ! -e pwned ] || fail "a project name was run"
for bad in "" $'two\nlines'; do
  if sh "$recipes/kb-desktop-entry.sh" "$bad" >/dev/null 2>&1; then fail "entry: a bad name is taken"; fi
done
fresh; KB_URL=http://localhost:4100 NEEDS="$(waits_in '"shop"')" CODE=3 NO_WINDOW=2 sh "$recipes/kb-next-sway.sh"
grep -q -- '--daemon http://localhost:4100$' "$LOG.kb" || fail "KB_URL does not reach kb"
grep -q '^http://localhost:4100/' "$LOG" || fail "KB_URL does not reach the browser"

# A browser shows several spaces of a title as one, and so does the window.
fresh; NEEDS="$(waits_in '"two   words"')" CODE=3 sh "$recipes/kb-next-sway.sh"
same "sway, several spaces" "$(cat "$LOG.sways")" '[title="^two words: "] focus'
fresh; NEEDS="$(waits_in '"two   words"')" CODE=3 WINDOWS='[{"address":"0x5","title":"two words: a"}]' sh "$recipes/kb-next-hyprland.sh"
same "hyprland, several spaces" "$(tail -n 1 "$LOG.hypr" 2>/dev/null)" 'hl.dsp.focus({ window = "address:0x5" })'

# A program that is missing is named, instead of a wrong page or a second window.
mkdir "$work/few"
for tool in sh basename cat; do ln -s "$(command -v "$tool")" "$work/few/$tool"; done
for tool in kb firefox chromium notify-send; do ln -s "$work/bin/$tool" "$work/few/$tool"; done
for wm in sway hyprland; do
  case $wm in sway) ask=swaymsg ;; *) ask=hyprctl ;; esac
  for missing in jq "$ask"; do
    rm -f "$work/few/jq"
    [ "$missing" = jq ] || ln -s "$(command -v jq)" "$work/few/jq"
    fresh; if NEEDS="$(waits_in '"shop"')" CODE=3 PATH="$work/few" sh "$recipes/kb-next-$wm.sh" 2>/dev/null; then fail "$wm: no $missing, exit 0"; fi
    same "$wm: no $missing" "$(cat "$LOG")" $'notify-send\nkb: the key needs '"$missing"
  done
done
rm -f "$work/few/jq"
if PATH="$work/few" sh "$recipes/kb-desktop-entry.sh" shop > "$work/none" 2>/dev/null; then fail "entry: no jq, exit 0"; fi
[ ! -s "$work/none" ] || fail "entry: no jq, and an entry with a wrong address"

# --- a named group ------------------------------------------------------------
# The one who waits the longest (since 200) is in the group "Rel. 2".
in_group() { jq -c --argjson since "$2" '. + {groups: [{id: "g7", name: "Rel. 2", waiting: 1, waiting_since: $since}]}' <<<"$(waits_in "$1")"; }
grouped="$(in_group '"shop"' 200)"
windows='[{"address":"0x7","title":"Rel. 2: build"}]'
# The project has no window, its group has one: that one gets the focus.
fresh; NEEDS="$grouped" CODE=3 HAVE='Rel' sh "$recipes/kb-next-sway.sh"
same "sway, the group's window" "$(tail -n 1 "$LOG.sways")" '[title="^Rel\. 2: "] focus'
[ ! -e "$LOG" ] || fail "sway: a browser started although the group has a window"
fresh; NEEDS="$grouped" CODE=3 WINDOWS="$windows" sh "$recipes/kb-next-hyprland.sh"
same "hyprland, the group's window" "$(cat "$LOG.hypr")" $'dispatch\nhl.dsp.focus({ window = "address:0x7" })'
[ ! -e "$LOG" ] || fail "hyprland: a browser started although the group has a window"
# The project's window goes first.
fresh; NEEDS="$grouped" CODE=3 HAVE='shop' sh "$recipes/kb-next-sway.sh"
same "sway, the project before the group" "$(cat "$LOG.sways")" '[title="^shop: "] focus'
fresh; NEEDS="$grouped" CODE=3 WINDOWS="$(jq -c '. + [{address: "0x1", title: "shop: a"}]' <<<"$windows")" sh "$recipes/kb-next-hyprland.sh"
same "hyprland, the project before the group" "$(tail -n 1 "$LOG.hypr")" 'hl.dsp.focus({ window = "address:0x1" })'
for wm in sway hyprland; do
  # Somebody else's group is not where the longest wait is.
  fresh; NEEDS="$(in_group '"shop"' 300)" CODE=3 NO_WINDOW=2 WINDOWS="$windows" sh "$recipes/kb-next-$wm.sh"
  same "$wm, a later group" "$(tail -n 1 "$LOG" | sed 's/^--app=//')" "http://localhost:4000/w/p/shop?needs=1"
  # No project: the window of the group, and one is opened when there is none.
  fresh; NEEDS="$(in_group null 200)" CODE=3 NO_WINDOW=2 sh "$recipes/kb-next-$wm.sh"
  same "$wm, only a group" "$(tail -n 1 "$LOG" | sed 's/^--app=//')" "http://localhost:4000/w/g/g7?needs=1"
  fresh; NEEDS="$(waits_in '"shop"')" CODE=3 NO_WINDOW=2 OLD_KB=1 sh "$recipes/kb-next-$wm.sh"
  same "$wm, a kb without --groups" "$(tail -n 1 "$LOG" | sed 's/^--app=//')" "http://localhost:4000/w/p/shop?needs=1"
done

# The menu entry of a group: its id is in the address, its name on the label.
listed='{"rev":1,"groups":[{"id":"old","name":"Release","closed_unix":5},{"id":"g7","name":"Release"}]}'
GROUPS_NOW="$listed" sh "$recipes/kb-desktop-entry.sh" --group Release > "$work/kb.desktop" || fail "entry, a group"
same "entry, a group: label" "$(grep '^Name=' "$work/kb.desktop")" "Name=kb: Release"
same "entry, a group: address" "$(grep '^Exec=' "$work/kb.desktop")" 'Exec=firefox --new-window "http://localhost:4000/w/g/g7"'
for bad in "Nothing" "release"; do
  if GROUPS_NOW="$listed" sh "$recipes/kb-desktop-entry.sh" --group "$bad" >/dev/null 2>&1; then fail "entry: group $bad is taken"; fi
done
if sh "$recipes/kb-desktop-entry.sh" --group Release >/dev/null 2>&1; then fail "entry: a group without kb"; fi

# --- the snippets -------------------------------------------------------------
jq -e '.type == "command"' "$recipes/omarchy-bar.json" >/dev/null || fail "omarchy-bar.json"
{ echo '{'; grep -v '^//' "$recipes/waybar.jsonc"; echo '}'; } |
  jq -e '."custom/kb"["return-type"] == "json"' >/dev/null || fail "waybar.jsonc"
if command -v luac >/dev/null; then luac -p "$recipes/hyprland.lua" || fail "hyprland.lua"; fi
# A script a snippet names is here, and the guide names each file.
for f in $(grep -oh 'kb-desktop/kb-[a-z-]*\.sh' "$recipes"/* | sort -u); do
  [ -x "$recipes/${f#kb-desktop/}" ] || fail "$f is named, and is not here"
done
for f in "$recipes"/*; do
  grep -q "contrib/desktop/$(basename "$f")" "$repo/docs/desktop.md" || fail "docs/desktop.md does not name $(basename "$f")"
done

# --- kb names no desktop ------------------------------------------------------
# The one file left out tests how a desktop's own variables are read.
named="$(git -C "$repo" grep -nIiwE 'sway|swaymsg|hyprland|hyprctl|waybar|omarchy' -- \
  crates plugins ui web/src web-code/src ':!crates/kb-term/src/runner/desktop.rs' || true)"
[ -z "$named" ] || fail "kb names a window manager or a bar; that belongs in contrib/desktop/ and docs/desktop.md:"$'\n'"$named"

[ "$fails" -eq 0 ] || { echo "$fails failed" >&2; exit 1; }
echo "desktop recipes selftest OK"
