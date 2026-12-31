#!/bin/sh
# The number on a bar: how many sessions wait for you. Nobody waits: nothing.
# "kb ?" when nobody can say.
# For any bar that reads one line of {"text", "tooltip", "class"}.
#   kb-bar.sh            one line, for a bar that runs it again and again
#   kb-bar.sh --follow   a new line at each change, for a bar that listens
# Needs kb and jq. KB_URL: another address than http://localhost:4000.
url=${KB_URL:-http://localhost:4000}

line='
  if .reached != true then {text: "kb ?", tooltip: "kb does not answer", class: "unknown"}
  elif .waiting == null then {text: "kb ?", tooltip: (if .not_known then "\(.not_known) may wait, kb does not know" else "kb has just started and does not know yet" end), class: "unknown"}
  elif .waiting > 0 then {text: "\(.waiting) waiting", tooltip: ("\(.working) working" + if (.not_known // 0) > 0 then ", \(.not_known) not known" else "" end), class: "active"}
  elif .just_started then {text: "kb …", tooltip: "kb has just started and may not know everyone yet", class: "unknown"}
  else null end
  | if . then tojson else "" end'

if [ "${1:-}" = --follow ]; then
  { kb sessions needs --json --follow --daemon "$url" 2>/dev/null || echo '{}'; } |
    jq --unbuffered -r "$line"
else
  out=$(kb sessions needs --json --daemon "$url" 2>/dev/null)
  [ -n "$out" ] || out='{}'
  printf '%s\n' "$out" | jq -r "$line"
fi
