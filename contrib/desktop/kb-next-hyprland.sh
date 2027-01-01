#!/bin/sh
# One key: go to the window of the project that has waited for you the longest,
# or of its named group. If neither has a window, open one. Nobody waits: nothing
# happens.
# Needs kb, jq, hyprctl. KB_URL: another address than http://localhost:4000.
url=${KB_URL:-http://localhost:4000}
new_window() { chromium --app="$1"; } # on Omarchy: omarchy-launch-webapp "$1"

for tool in jq hyprctl; do
  command -v "$tool" >/dev/null || { notify-send "kb: the key needs $tool"; exit 1; }
done

needs() { kb sessions needs --json --projects "$@" --daemon "$url" 2>/dev/null; }
out=$(needs --groups)
code=$?
if [ "$code" = 2 ]; then # a kb from before --groups
  out=$(needs)
  code=$?
fi
case $code in
  0) exit 0 ;;
  3) ;;
  *) notify-send "kb cannot say who waits"; exit 1 ;;
esac
first() { printf '%s\n' "$out" | jq -r ".projects[0].project // empty | $1"; }
# The named group of the one who waits the longest, if that one is in a group.
group() {
  printf '%s\n' "$out" | jq -r ".waiting_since as \$top | .groups[0] // empty |
    select(\$top != null and .waiting_since == \$top) | $1"
}
# Focus the window whose title begins with this name; fails when there is none.
# A browser shows several spaces of a title as one.
focus() {
  [ -n "$1" ] || return 1
  window=$(hyprctl clients -j | jq -r --arg start "$1: " \
    '($start | gsub("\\s+"; " ")) as $start | first(.[] | select(.title | startswith($start)) | .address)')
  [ -n "$window" ] || return 1
  # The second form is for a Hyprland from before the Lua configuration, which
  # says "Invalid dispatcher" to the first one and still ends with 0.
  said=$(hyprctl dispatch "hl.dsp.focus({ window = \"address:$window\" })" 2>&1)
  [ "$said" = ok ] || hyprctl dispatch focuswindow "address:$window" >/dev/null
}

focus "$(first .)" && exit 0
focus "$(group .name)" && exit 0

name=$(first '@uri')
id=$(group '.id | @uri')
if [ -n "$name" ]; then
  new_window "$url/w/p/$name?needs=1"
elif [ -n "$id" ]; then
  new_window "$url/w/g/$id?needs=1"
else # in no project and no group
  new_window "$url/terminals?needs=1"
fi
