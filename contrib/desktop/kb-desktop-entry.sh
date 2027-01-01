#!/bin/sh
# Print an entry for the applications menu that opens one project or one named
# group:
#   kb-desktop-entry.sh shop > ~/.local/share/applications/kb-shop.desktop
#   kb-desktop-entry.sh --group Release > ~/.local/share/applications/kb-release.desktop
# Needs jq, and for a group kb. KB_URL: another address than http://localhost:4000.
url=${KB_URL:-http://localhost:4000}
usage() { echo "usage: kb-desktop-entry.sh PROJECT | --group NAME" >&2; exit 2; }

kind=p
if [ "$#" = 2 ] && [ "$1" = --group ]; then
  kind=g
  shift
fi
case ${1:-} in
  "" | --group | *[[:cntrl:]]*) usage ;;
esac
command -v jq >/dev/null || { echo "jq is missing" >&2; exit 1; }
what=$1
if [ "$kind" = g ]; then # the address of a group has its id
  groups=$(kb group --json --daemon "$url") ||
    { echo "kb does not say which groups there are" >&2; exit 1; }
  id=$(printf '%s\n' "$groups" | jq -r --arg name "$what" \
    'first(.groups[] | select(.closed_unix == null and .name == $name) | .id)')
  [ -n "$id" ] || { echo "there is no open group of that name: $what" >&2; exit 1; }
else
  id=$what
fi
address=$(jq -rn --arg id "$id" '$id | @uri')
page="$url/w/$kind/$address"

# In a .desktop file a % is written %%, and a backslash \\.
page=$(printf '%s' "$page" | sed 's/%/%%/g')
label=$(printf '%s' "$what" | sed 's/\\/\\\\/g')
open="firefox --new-window \"$page\"" # or: open="chromium \"--app=$page\""

printf '%s\n' '[Desktop Entry]' 'Type=Application' "Name=kb: $label" \
  "Exec=$open" 'Icon=utilities-terminal' 'Categories=Development;'
