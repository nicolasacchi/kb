#!/bin/sh
# One key: go to the window of the project that has waited for you the longest.
# If it has no window, open one. Nobody waits: nothing happens.
# Needs kb, jq, hyprctl. KB_URL: another address than http://localhost:4000.
url=${KB_URL:-http://localhost:4000}
new_window() { chromium --app="$1"; } # on Omarchy: omarchy-launch-webapp "$1"

out=$(kb sessions needs --json --projects --daemon "$url" 2>/dev/null)
case $? in
  0) exit 0 ;;
  3) ;;
  *) notify-send "kb cannot say who waits"; exit 1 ;;
esac
first() { printf '%s\n' "$out" | jq -r ".projects[0].project // empty | $1"; }

name=$(first '@uri')
if [ -z "$name" ]; then # it runs in no project
  new_window "$url/terminals?needs=1"
  exit
fi
# THE LINE TO CHANGE once kb has window addresses: page="$url/w/p/$name"
page="$url/terminals?needs=1&project=$name"

window=$(hyprctl clients -j | jq -r --arg start "$(first .): " \
  'first(.[] | select(.title | startswith($start)) | .address)')
if [ -z "$window" ]; then
  new_window "$page"
else # the second form is for a Hyprland from before the Lua configuration, which
  # says "Invalid dispatcher" to the first one and still ends with 0
  said=$(hyprctl dispatch "hl.dsp.focus({ window = \"address:$window\" })" 2>&1)
  [ "$said" = ok ] || hyprctl dispatch focuswindow "address:$window" >/dev/null
fi
