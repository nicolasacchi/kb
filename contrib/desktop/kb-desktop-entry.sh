#!/bin/sh
# Print an entry for the applications menu that opens one project:
#   kb-desktop-entry.sh shop > ~/.local/share/applications/kb-shop.desktop
# Needs jq. KB_URL: another address than http://localhost:4000.
url=${KB_URL:-http://localhost:4000}

case ${1:-} in
  "" | *[[:cntrl:]]*) echo "usage: kb-desktop-entry.sh PROJECT" >&2; exit 2 ;;
esac
name=$(jq -rn --arg name "$1" '$name | @uri')
# THE LINE TO CHANGE once kb has window addresses: page="$url/w/p/$name"
page="$url/terminals?project=$name"

# In a .desktop file a % is written %%, and a backslash \\.
page=$(printf '%s' "$page" | sed 's/%/%%/g')
label=$(printf '%s' "$1" | sed 's/\\/\\\\/g')
open="firefox --new-window \"$page\"" # or: open="chromium \"--app=$page\""

printf '%s\n' '[Desktop Entry]' 'Type=Application' "Name=kb: $label" \
  "Exec=$open" 'Icon=utilities-terminal' 'Categories=Development;'
