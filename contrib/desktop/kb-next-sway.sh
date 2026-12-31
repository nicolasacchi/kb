#!/bin/sh
# One key: go to the window of the project that has waited for you the longest.
# If it has no window, open one. Nobody waits: nothing happens.
# Needs kb, jq, swaymsg. KB_URL: another address than http://localhost:4000.
url=${KB_URL:-http://localhost:4000}
new_window() { firefox --new-window "$1"; } # or: chromium --app="$1"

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

# Every sign in the name gets a backslash, so it stands for itself.
title=$(first 'gsub("(?<c>[^A-Za-z0-9 _-])"; "\\\(.c)")')
swaymsg "[title=\"^$title: \"] focus" >/dev/null 2>&1 || new_window "$page"
