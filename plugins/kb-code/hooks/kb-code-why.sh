#!/usr/bin/env bash
# kb-code-why.sh — PreToolUse hook: inject trailer/exact-confidence
# provenance ("which session wrote this code") right before Claude edits a
# file, so it sees who/why before it touches the code.
#
# ---------------------------------------------------------------------------
# VERIFIED INJECTION MECHANISM (W5.3 step 1 — review-mandated)
#
# Checked against the current Claude Code hooks docs
# (https://code.claude.com/docs/en/hooks, redirected from
# docs.claude.com/en/docs/claude-code/hooks) AND cross-verified via the
# claude-code-guide agent: `PreToolUse` DOES support
# `hookSpecificOutput.additionalContext` (placed "next to the tool result" —
# i.e. injected right where the tool is about to run), matched on
# `tool_name` via a regex matcher ("Edit|Write" below), with the target file
# at `tool_input.file_path`. This is the SAME mechanism kb-memory's
# UserPromptSubmit `kb-recall.sh` already uses in production (`hookSpecific
# Output.hookEventName` + `additionalContext`), just on a different event.
# So the design target (PreToolUse on Edit/Write) IS the verified path —
# no UserPromptSubmit/PostToolUse fallback needed.
# ---------------------------------------------------------------------------
#
# Deterministic and LLM-free, same discipline as kb-recall.sh: fails OPEN
# everywhere. Any error (missing deps, daemon down, bad JSON, no match) ->
# exit 0, nothing printed, the Edit/Write proceeds unaffected. NEVER
# fabricates: only `confidence: trailer` or `confidence: exact` attributions
# are ever injected — a wrong session in context is worse than none, so
# `fuzzy`/`none` are always silent.
#
# Env:
#   KB_CODE_WHY_HOOK=off        kill switch — exit 0 immediately.
#   KB_CODE_DAEMON_URL          kb-code daemon base (default
#                                http://127.0.0.1:4747).
#   KB_CODE_TOKEN               optional bearer for a non-loopback publish
#                                (docker-proxy is not loopback to the
#                                daemon). Prefer KB_CODE_TOKEN_FILE.
#   KB_CODE_TOKEN_FILE          optional path to the same bearer (no
#                                newline). Used when KB_CODE_TOKEN is unset.
#   KB_CODE_REPO_MAP            optional `<checkout path>=<repo name>` pairs,
#                                separated by `:` like PATH. Names the
#                                registered repo of a checkout that the rules
#                                below cannot recognise (a work tree or the
#                                main checkout it belongs to; exact paths).
#   KB_DAEMON_URL                kb daemon base, used ONLY to build the
#                                "kb session" deep link (default
#                                http://127.0.0.1:4000) — same env var name
#                                kb-recall.sh already uses for the same
#                                daemon.
#
# Which repo a file belongs to (the first rule that answers wins, and no
# answer is silence: a wrong repo is worse than none):
#   1. a registered path is a prefix of the file's path, and no other git work
#      tree starts between the two;
#   2. KB_CODE_REPO_MAP names the file's work tree or its main checkout;
#   3. the main checkout of the file's linked worktree is a registered path;
#   4. a registered repo has the main checkout's directory name AND the commit
#      it has checked out (`head.sha`) is an ancestor or a descendant of the
#      HEAD of the file's work tree or of the main checkout. This is what works
#      when kb-code runs in a container and its paths mean nothing here. Neither
#      half is enough alone: another project can have the name, and a fetched
#      fork or a merged subtree leaves its commits here too. A checkout under
#      another name needs KB_CODE_REPO_MAP.
# With 2-4 the file on disk may differ from the one kb-code blames, so the
# line is looked up in kb-code's version of the file, not in the edited one.
# `kb doctor --hooks` follows the same rules
# (crates/kb-cli/src/commands/doctor/why_hook.rs): change both together.
#
# State (per Claude Code session, capped + deduped — see the module doc in
# the W5.3 plan): `~/.cache/kb-code/why-hook-seen-<session_id>` records
# "<repo>\t<rel_path>" lines already injected this session (never repeated);
# its LINE COUNT doubles as the injection counter (global cap: 3/session).
# `why-hook-miss-<session_id>` holds the same kind of line for a file whose
# answer was not good enough to inject: it is not asked about again this
# session (a commit made later in the session stays unseen for that file). A
# request that failed is not recorded.
# Repo list is cached 5 minutes in `~/.cache/kb-code/repos-cache-<hash of
# the daemon url>.json` (marker-style: write to .tmp, then atomic mv — same
# pattern kb-recall.sh's session marker uses).
#
# Deviation / known limitation: kb-code-server's `GET /api/why` response
# carries which kb CORPUS a resolved session lives in on the LINE-GRADE
# path only (`.attribution.kb` — see `provenance::why`'s `AttributionOut`);
# best-effort (absent when neither the join ladder nor its loopback-only
# enrichment follow-up resolved one) and NOT populated on the file-grade
# path (`.sessions[].kb`, no such field). The "kb session" link below is
# scoped with `?kb=` when `.attribution.kb` is present, else falls back to
# `?focus=` alone — best-effort, not always corpus-pre-scoped.

if [ -n "${KB_CODE_WHY_HOOK:-}" ]; then
  kill_switch="$(printf '%s' "$KB_CODE_WHY_HOOK" | tr '[:upper:]' '[:lower:]')"
  case "$kill_switch" in
  off | 1 | true | yes) exit 0 ;;
  esac
fi

command -v jq >/dev/null 2>&1 || exit 0
command -v curl >/dev/null 2>&1 || exit 0

# The short fields in ONE jq, joined by the ASCII unit separator (a tab would let
# `read` swallow an empty field). The last one only ends the one before it.
input="$(cat)" || exit 0
fields="$(printf '%s' "$input" | jq -r \
  '[.tool_name, .session_id, .tool_input.file_path, ""] | map(. // "" | tostring) | join("\u001f")' 2>/dev/null)"
IFS=$'\x1f' read -r -d '' tool_name session_id file_path _ <<<"$fields"
case "$tool_name" in
Edit | Write) ;;
*) exit 0 ;;
esac
[ -n "$session_id" ] || exit 0
[ -n "$file_path" ] || exit 0
# No pre-existing file -> nothing to attribute (a brand-new Write, or an
# Edit that will fail anyway). Also rejects anything non-absolute up front
# ([[ pattern below only recognizes a leading "/"; Windows is out of scope
# per this repo's own cross-platform stance).
case "$file_path" in
/*) ;;
*) exit 0 ;;
esac
[ -f "$file_path" ] || exit 0

# Loopback daemons must not ride HTTP(S)_PROXY — same hygiene as
# kb-recall.sh.
export NO_PROXY="127.0.0.1,localhost${NO_PROXY:+,$NO_PROXY}"
export no_proxy="127.0.0.1,localhost${no_proxy:+,$no_proxy}"
unset HTTP_PROXY HTTPS_PROXY http_proxy https_proxy ALL_PROXY all_proxy

kb_code_daemon="${KB_CODE_DAEMON_URL:-http://127.0.0.1:4747}"
kb_daemon="${KB_DAEMON_URL:-http://127.0.0.1:4000}"
# --max-time: 1.5s by default — a hook must NEVER block the agent; give-up-
# silently is the design. KB_CODE_HOOK_MAX_TIME exists for the TEST harness
# (a loaded parallel test box can push daemon responses past 1.5s, which
# flaked 6 hook tests on 2026-08-02 — prod default unchanged).
curl_common=(-fsS --max-time "${KB_CODE_HOOK_MAX_TIME:-1.5}" --noproxy "127.0.0.1,localhost")
kb_code_token="${KB_CODE_TOKEN:-}"
if [ -z "$kb_code_token" ] && [ -n "${KB_CODE_TOKEN_FILE:-}" ] && [ -r "${KB_CODE_TOKEN_FILE}" ]; then
  kb_code_token="$(tr -d '\r\n' <"${KB_CODE_TOKEN_FILE}" 2>/dev/null)" || kb_code_token=""
fi

# GET from the kb-code daemon. The token goes to curl through a pipe
# (`-H @file`; printf is a shell builtin): an argument is readable by every
# user on the machine for as long as curl runs.
kb_code_get() {
  if [ -n "$kb_code_token" ]; then
    curl "${curl_common[@]}" \
      -H @<(printf 'Authorization: Bearer %s\n' "$kb_code_token") "$1" 2>/dev/null
  else
    curl "${curl_common[@]}" "$1" 2>/dev/null
  fi
}

MAX_INJECTIONS=3

cache_dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb-code"
mkdir -p "$cache_dir" 2>/dev/null || exit 0
seen_file="$cache_dir/why-hook-seen-$session_id"
miss_file="$cache_dir/why-hook-miss-$session_id"

# --- global cap -------------------------------------------------------------
if [ -f "$seen_file" ]; then
  seen_count="$(wc -l <"$seen_file" 2>/dev/null | tr -d '[:space:]')"
  [ -n "$seen_count" ] || seen_count=0
  if [ "$seen_count" -ge "$MAX_INJECTIONS" ] 2>/dev/null; then
    exit 0
  fi
fi

# --- repo list, 5-minute TTL, marker-style cache -----------------------------
daemon_hash="$(printf '%s' "$kb_code_daemon" | cksum | cut -d' ' -f1)"
repos_cache="$cache_dir/repos-cache-$daemon_hash.json"
now_epoch="$(date +%s)"
fresh=0
if [ -f "$repos_cache" ]; then
  mtime="$(stat -c %Y "$repos_cache" 2>/dev/null || stat -f %m "$repos_cache" 2>/dev/null || echo 0)"
  age=$((now_epoch - mtime))
  [ "$age" -ge 0 ] && [ "$age" -lt 300 ] && fresh=1
fi
if [ "$fresh" -ne 1 ]; then
  repos_body="$(kb_code_get "$kb_code_daemon/api/repos")" || exit 0
  [ -n "$repos_body" ] || exit 0
  printf '%s' "$repos_body" >"$repos_cache.tmp" 2>/dev/null || exit 0
  mv "$repos_cache.tmp" "$repos_cache" 2>/dev/null || exit 0
fi
repos_json="$(cat "$repos_cache" 2>/dev/null)" || exit 0
[ -n "$repos_json" ] || exit 0

# --- rule 1: longest-prefix repo match + repo-relative path -----------------
# Done in jq (not bash parameter-expansion prefix stripping) so a repo path
# containing glob-special characters can never be misread as a pattern.
repo_name="" rel_path="" repo_root=""
fields="$(printf '%s' "$repos_json" | jq -r --arg fp "$file_path" '
  (.repos // [])
  | map(.path |= rtrimstr("/"))
  | map(select(.path as $p | $fp | startswith($p + "/")))
  | sort_by(.path | length)
  | last
  | if . == null then empty
    else [.name, $fp[(.path | length) + 1:], .path, ""] | join("\u001f")
    end
' 2>/dev/null)"
[ -n "$fields" ] && IFS=$'\x1f' read -r -d '' repo_name rel_path repo_root _ <<<"$fields"

# The work tree the file is in: the nearest directory above it with a `.git`.
work_tree=""
case "$file_path" in
*/../* | */./* | *//*) ;;
*)
  dir="${file_path%/*}"
  while [ -n "$dir" ]; do
    if [ -e "$dir/.git" ]; then
      work_tree="$dir"
      break
    fi
    dir="${dir%/*}"
  done
  ;;
esac
# A worktree kept INSIDE a registered checkout is not that checkout.
case "$work_tree" in
"${repo_root:-/}"/*) repo_name="" ;;
esac

# --- rules 2-4: the file's own repository ------------------------------------
# `blamed_file` / `blamed_rev`: where kb-code's version of the file can be read
# when it is not the edited file itself.
direct=1 blamed_file="" blamed_rev=""
git_time="${KB_CODE_HOOK_MAX_TIME:-1.5}"
bounded() {
  if command -v timeout >/dev/null 2>&1; then
    timeout "$git_time" "$@" 2>/dev/null
  else
    "$@" 2>/dev/null
  fi
}
run_git() { bounded git -C "$work_tree" "$@"; }
# Whether commit $1 is an ancestor or a descendant of the HEAD of the work tree
# or of the main checkout. All the git calls share ONE time limit.
same_line_of_history() {
  # shellcheck disable=SC2016 # expanded by the inner bash
  bounded bash -c '
    for ref in HEAD main-worktree/HEAD; do
      tip="$(git -C "$1" rev-parse --verify --quiet "$ref^{commit}")" || continue
      base="$(git -C "$1" merge-base "$2" "$tip")" || continue
      [ "$base" = "$2" ] || [ "$base" = "$tip" ] && exit 0
    done
    exit 1' _ "$work_tree" "$1"
}
if [ -z "$repo_name" ]; then
  [ -n "$work_tree" ] || exit 0
  command -v git >/dev/null 2>&1 || exit 0
  # Nothing inherited may point git at another repository, and a missing
  # object must not be fetched over the network.
  unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE GIT_OBJECT_DIRECTORY \
    GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_NAMESPACE
  export GIT_NO_LAZY_FETCH=1 GIT_TERMINAL_PROMPT=0
  direct=0
  rel_path="${file_path:$((${#work_tree} + 1))}"

  # The main checkout is the parent of the common `.git`. A bare repository
  # has none, and only lends its name.
  common_dir="$(run_git rev-parse --path-format=absolute --git-common-dir)" || exit 0
  main_root=""
  case "$common_dir" in
  */.git)
    main_root="${common_dir%/.git}"
    main_name="${main_root##*/}"
    ;;
  *)
    main_name="${common_dir##*/}"
    main_name="${main_name%.git}"
    ;;
  esac

  fields="$(printf '%s' "$repos_json" | jq -r \
    --arg map "${KB_CODE_REPO_MAP:-}" --arg wt "$work_tree" \
    --arg main "$main_root" --arg name "$main_name" '
    def only: if length == 1 then .[0] else null end;
    ($map | split(":") | map(select(contains("="))
        | {path: (split("=")[:-1] | join("=") | rtrimstr("/")), name: (split("=")[-1])})
        | map(select(.path != ""))) as $map
    | (($map | map(select(.path == $wt)) | first)
        // ($map | map(select($main != "" and .path == $main)) | first)) as $mapped
    | (.repos // []) as $repos
    | (if $mapped != null then ($repos | map(select(.name == $mapped.name)) | only)
       else
         ($repos | map(select($main != "" and (.path | rtrimstr("/")) == $main)) | only)
         // ($repos | map(select(.name == $name)) | only)
       end)
    | if . == null then empty
      else (if $main != "" and (.path | rtrimstr("/")) == $main then "path" else "" end) as $by_path
        | [ .name, $by_path,
            (if $mapped == null and $by_path == "" then "name" else "" end),
            (.head.sha? // "" | tostring | select(test("^[0-9a-f]{40,64}$")) // ""),
            "" ] | join("\u001f")
      end' 2>/dev/null)"
  [ -n "$fields" ] || exit 0
  IFS=$'\x1f' read -r -d '' repo_name by_path by_name blamed_rev _ <<<"$fields"
  if [ -n "$by_name" ]; then
    # Only the name so far: the histories must agree.
    [ -n "$blamed_rev" ] && same_line_of_history "$blamed_rev" || exit 0
  elif [ -n "$blamed_rev" ]; then
    run_git cat-file -e "$blamed_rev^{commit}" || blamed_rev=""
  fi
  # The main checkout's own file when that is what kb-code reads (uncommitted
  # changes included), else the file at the commit kb-code has checked out.
  if [ -n "$main_root" ] && { [ -n "$by_path" ] ||
    { [ -n "$blamed_rev" ] && [ "$(work_tree="$main_root" && run_git rev-parse HEAD)" = "$blamed_rev" ]; }; }; then
    blamed_file="$main_root/$rel_path"
  fi
fi
[ -n "$repo_name" ] && [ -n "$rel_path" ] || exit 0

# --- dedupe: never repeat an (repo, path) pair already injected this session
dedupe_key="$repo_name	$rel_path"
if [ -f "$seen_file" ] && grep -qxF "$dedupe_key" "$seen_file" 2>/dev/null; then
  exit 0
fi
# --- ... and never ask twice about a file that had nothing to inject --------
if [ -f "$miss_file" ] && grep -qxF "$dedupe_key" "$miss_file" 2>/dev/null; then
  exit 0
fi

# --- best-effort line number (Edit only) — locate old_string's first
# non-blank line in the CURRENT on-disk file (pre-edit, since PreToolUse
# fires before the tool runs) via a fixed-string grep. Falls back to a
# file-grade query when it can't be found (new content, ambiguous, Write).
# For a file matched by rules 2-4 the search runs in kb-code's version.
line=""
if [ "$tool_name" = "Edit" ]; then
  old_string="$(printf '%s' "$input" | jq -r '.tool_input.old_string // empty' 2>/dev/null)"
  if [ -n "$old_string" ]; then
    first_line="$(printf '%s' "$old_string" | awk 'NF{print; exit}')"
    if [ -n "$first_line" ]; then
      if [ "$direct" -eq 1 ]; then
        blamed_file="$file_path"
      fi
      if [ -n "$blamed_file" ]; then
        line="$(grep -n -F -m1 -- "$first_line" "$blamed_file" 2>/dev/null | head -n1 | cut -d: -f1)"
      elif [ -n "$blamed_rev" ]; then
        line="$(run_git cat-file blob "$blamed_rev:$rel_path" | grep -n -F -m1 -- "$first_line" 2>/dev/null | cut -d: -f1)"
      fi
    fi
  fi
fi

# --- the why query ------------------------------------------------------
encode() { jq -rn --arg v "$1" '$v | @uri'; }
why_url="$kb_code_daemon/api/why?repo=$(encode "$repo_name")&path=$(encode "$rel_path")"
if [ -n "$line" ]; then
  why_url="$why_url&line=$(encode "$line")"
fi
why_body="$(kb_code_get "$why_url")" || exit 0
[ -n "$why_body" ] || exit 0

# Line grade (`attribution`) or file grade (`sessions[0]`), in ONE jq. A body
# that is not the expected JSON gives no fields: silent, and not recorded.
answer="$(printf '%s' "$why_body" | jq -r '
  (if has("attribution") then
     [ .attribution.confidence // "none", .attribution.session_id, .attribution.display_name,
       .attribution.kb, .region.author_time,
       (.kb_context.decisions[0].prompt // .kb_context.decisions[0].answer) ]
   else
     [ .sessions[0].confidence // "none", .sessions[0].session_id, .sessions[0].display_name,
       null, null, null ]
   end) + [""]
  | map(. // "" | tostring | gsub("\u001f"; "")) | join("\u001f")' 2>/dev/null)" || exit 0
[ -n "$answer" ] || exit 0
IFS=$'\x1f' read -r -d '' confidence hit_session_id display_name hit_kb author_time decision _ <<<"$answer"

# --- confidence gate: trailer/exact ONLY, never fuzzy/none -------------------
case "$confidence" in
trailer | exact) ;;
*) hit_session_id="" ;;
esac
if [ -z "$hit_session_id" ]; then
  printf '%s\n' "$dedupe_key" >>"$miss_file" 2>/dev/null || true
  exit 0
fi

# --- build the 3-5 line context block ---------------------------------------
sanitize() {
  # collapse to one line, trim, cap length.
  local s max
  s="$(printf '%s' "$1" | tr '\n\t\r' '   ' | tr -s ' ')"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  max="${2:-180}"
  if [ "${#s}" -gt "$max" ]; then
    s="${s:0:$((max - 1))}…"
  fi
  printf '%s' "$s"
}

name="$display_name"
[ -n "$name" ] || name="session $hit_session_id"
name="$(sanitize "$name" 120)"

date_str=""
if [ -n "$author_time" ] && [ "$author_time" != "null" ]; then
  date_str="$(date -d "@$author_time" '+%Y-%m-%d' 2>/dev/null || date -r "$author_time" '+%Y-%m-%d' 2>/dev/null || echo "")"
fi

link="$kb_daemon/sessions?focus=$(encode "$hit_session_id")"
if [ -n "$hit_kb" ] && [ "$hit_kb" != "null" ]; then
  link="$link&kb=$(encode "$hit_kb")"
fi

block="kb-code provenance — ${rel_path}:"
if [ -n "$date_str" ]; then
  block="$block
- Session: ${name} (committed ${date_str})"
else
  block="$block
- Session: ${name}"
fi
if [ -n "$decision" ] && [ "$decision" != "null" ]; then
  block="$block
- Decision: $(sanitize "$decision" 200)"
fi
block="$block
- kb session: ${link}"

jq -n --arg ctx "$block" \
  '{hookSpecificOutput: {hookEventName: "PreToolUse", additionalContext: $ctx}}' 2>/dev/null || exit 0

printf '%s\n' "$dedupe_key" >>"$seen_file" 2>/dev/null || true
