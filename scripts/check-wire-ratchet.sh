#!/usr/bin/env bash
# check-wire-ratchet.sh — the "typed by default" ratchet (I3).
#
# Two counts that may only go DOWN, committed in scripts/ci/wire-ratchet.toml:
#   hand_exports  `export interface|type` declarations in web-code/src/api/types.ts
#                 (each one a hand mirror of a daemon wire shape that tsc cannot
#                 compare against the Rust struct);
#   json_sites    `Json(json!(…))` / `Json(serde_json::json!(…))` response bodies in
#                 crates/kb-code-server/src (an untyped body no generator can see).
#
# BPH A2 adds the same three counts for kb's own SPA and daemon (the terminal list
# row was a hand mirror that said `cwd: string` where the wire says `string | null`,
# and a stale row blanked the app):
#   kb_hand_exports  `export interface|type` in web/src/api/*.ts, tests excluded;
#   kb_json_sites    `Json(json!(…))` response bodies in crates/kb-server/src;
#   kb_opaque_bodies a `serde_json::Value` (or `Map<String, Value>`) field inside a
#                    `Serialize` struct in crates/kb-server/src/routes: a response
#                    body part no generator can type (e.g. `TermsList.terms`).
# A count ABOVE its ceiling fails: ship the new route/type with a `#[ts(export)]`
# struct instead. A count below the ceiling fails too, with the new number to
# commit, so the ceiling follows every reduction and cannot be spent later.
# Compile-free (grep only).
set -euo pipefail
cd "$(dirname "$0")/.."
FILE=scripts/ci/wire-ratchet.toml

hand=$(grep -cE '^export (interface|type) [A-Za-z_]' web-code/src/api/types.ts || true)
json=$(grep -rhoE 'Json\((serde_json::)?json!\(' crates/kb-code-server/src --include='*.rs' | wc -l | tr -d ' ')

kb_hand=$(find web/src/api -maxdepth 1 -name '*.ts' ! -name '*.test.ts' -print0 \
  | xargs -0 grep -hE '^export (interface|type) [A-Za-z_]' | wc -l | tr -d ' ')
kb_json=$(grep -rhoE 'Json\((serde_json::)?json!\(' crates/kb-server/src --include='*.rs' | wc -l | tr -d ' ')
kb_opaque=$(find crates/kb-server/src/routes -name '*.rs' -print0 | xargs -0 cat | awk '
  /#\[derive\(.*Serialize/ { pend = 1 }
  /^[[:space:]]*(pub(\([a-z]+\))?[[:space:]]+)?(struct|enum)[[:space:]]/ { ser = pend; pend = 0; next }
  /^}/ { ser = 0 }
  ser && /^[[:space:]]+(pub(\([a-z]+\))?[[:space:]]+)?[a-z_0-9]+:[[:space:]]*(Option<)?(Vec<)?serde_json::(Value|Map<String, serde_json::Value>)>*,/ { n++ }
  END { print n + 0 }')

want() { sed -nE "s/^$1[[:space:]]*=[[:space:]]*([0-9]+).*/\1/p" "$FILE" | head -1; }
status=0
check() {
  local key=$1 have=$2 ceil
  ceil=$(want "$key")
  if [ -z "$ceil" ]; then echo "missing $key in $FILE"; status=1; return; fi
  if [ "$have" -gt "$ceil" ]; then
    echo "RATCHET: $key is $have, ceiling $ceil — type the new wire shape (ts-export) instead of adding to it"
    status=1
  elif [ "$have" -lt "$ceil" ]; then
    echo "RATCHET: $key dropped to $have (ceiling $ceil) — lower the ceiling in $FILE to $have in this commit"
    status=1
  fi
}
check hand_exports "$hand"
check json_sites "$json"
check kb_hand_exports "$kb_hand"
check kb_json_sites "$kb_json"
check kb_opaque_bodies "$kb_opaque"
[ "$status" -eq 0 ] && echo "wire ratchet: hand_exports=$hand json_sites=$json kb_hand_exports=$kb_hand kb_json_sites=$kb_json kb_opaque_bodies=$kb_opaque (at ceiling)"
exit "$status"
