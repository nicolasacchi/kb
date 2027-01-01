#!/usr/bin/env bash
# kb-capture-omp — capture adapter: Oh My Pi (omp) session JSONL → kb
# session-capture HTML (Claude-Code-shaped JSONL inside a <pre>).
# Sibling of kb-capture-codex.sh / kb-capture-grok.sh.
#
# omp sessions live at
#   ~/.omp/agent/sessions/<encoded-cwd>/<timestamp>_<sessionId>.jsonl
# (encoded-cwd: "-<relative>" under home, "--<abs>--" otherwise; the omp
# extension hands us the exact path via ctx.sessionManager.getSessionFile(),
# so nothing is derived here). Two modes:
#   hook mode : stdin carries {session_file, session_id?, cwd?} — written by
#               plugins/kb-memory/hooks/kb-omp.ts on session_stop /
#               session.compacting / session_shutdown
#   CLI mode  : kb-capture-omp.sh <session.jsonl>...   (backfill; sid + cwd
#               are read from the file's own `session` header)
#
# Deterministic and LLM-free. Landing (v0.45 N4): the translated JSONL (its
# first record is an `adapter-meta` line carrying `harness: "omp"`, the enrich
# ladder's rung 1) goes through `kb sessions capture` (the Rust engine). When
# that fails, or `kb` is missing, the UNSCRUBBED translation is parked in the
# private capture spool (kb-hook-lib.sh hook_adapter_land) and replayed
# through the same scrubbed path by the next successful capture; this adapter
# NEVER writes HTML itself, so nothing raw can reach the corpus. The spool
# replay never overwrites a fresher capture of the same session (the Rust
# writer drops a stale spooled snapshot; see README). Staged subagent sidecars
# are folded into the capture by the live `kb sessions capture` call and are
# parked beside the main transcript only when the landing fails.
#
# omp JSONL → Claude-shape mapping (verified against a live v3 session file):
#   fixed-width 256-byte title slot line    → dropped from the body, but its
#     trimmed value (the freshest title — omp rewrites this line in place on
#     every retitle; the "session" header's own .title is a one-time
#     snapshot from session creation and can go stale) is threaded into the
#     capture as adapter-meta.aiTitle when non-empty (OK4) — the field
#     crates/kb-core/src/sessions.rs and sessions/view.rs both already read
#     generically off ANY JSONL line (last non-empty wins, no type gate), a
#     sanctioned hook, not a workaround. `kb sessions capture` itself has no
#     --title flag and wrap_envelope() hardcodes "Session transcript <ts>";
#     aiTitle is the only sanctioned path.
#   type:"session" header                   → adapter-meta first line
#                                             (id/cwd/title recorded for recovery)
#   THE LEAF CHAIN — entries are an append-only tree (id/parentId); a single
#     backward pass from the last entry (or the entry its activeLeafId names)
#     collects the live branch. A trailing reset_boundary (/clear) cuts
#     everything at-or-before it. Every OK4 addition below is scoped to $live
#     (leaf-chain only).
#   WAYS-LEFT — messages off the live chain, written after the last /clear, are
#     kept where they stand in the file and carry, as the LAST key,
#     `leftBehind: {after: <the row where their branch parted, in uuid form>}`
#     (null = before the first message). The lines of the live chain do not
#     change. kb shows them folded and keeps them out of the digest and the
#     code lane. Only user, assistant, toolResult and compaction rows are kept;
#     a kb.recall record or a session_exit of a left branch is not. When the
#     chain does not reach the first entry, nothing is kept beside it.
#     harness_usage stays once per responseId, a live line first.
#   branch_summary (leaf chain)             → a `system` line with
#     subtype "branch_summary" and the text as `content` (4000 chars): what omp
#     itself wrote about the branch that was left. Not a message.
#   message role=user                       → user text line (text parts joined)
#   message role=assistant                  → assistant line with the FULL
#     content array translated in place: text→text, thinking→thinking,
#     toolCall{id,name,arguments}→tool_use (names canonicalized bash→Bash,
#     write→Write, …; Write/Edit arguments.path aliased as file_path — the key
#     parse_session_activity reads for the edited-set). usage{input,output,
#     cacheRead,cacheWrite} → usage{input_tokens,output_tokens} per line.
#     STATSX3: a sibling message.harness_usage{schema:"omp-usage/1",
#     response_id,input,output,cache_read,cache_write,cost{…},duration_ms,
#     ttft_ms,completed_at,stop_reason,provider,context{…}} rides beside the UNCHANGED
#     usage (raw, cache not folded), once per responseId (first leaf-chain
#     entry wins); present only when the message carries one of those fields.
#     OMP-CAP-A: the omp `ask` tool becomes `AskUserQuestion` (the only extra
#     canon entry). Call input: arguments.questions[] -> {questions:[{question,
#     header,options:[{label,description}],multiSelect}]} (omp `multi` maps to
#     multiSelect; caps 8 questions / 12 options / 300 chars); arguments.html
#     (seen in sessions, not in the 18.13.3 package) -> one {question} per
#     <legend> (tags stripped, entities decoded, cap 8, HTML never copied);
#     any other shape -> {questions:[]}. arguments.i and other keys are never
#     copied.
#   message role=toolResult                 → user tool_result line
#     (content texts joined, then cut to the first 16384 characters, counted
#     as code points, never bytes; isError → is_error). OK4: prefixed with a
#     `[intent] <text>` line (cap 500 chars, applied AFTER the 16384-char
#     result cap so the intent always survives)
#     when a leaf-chain custom/tool_execution_start entry carries a matching
#     data.toolCallId → data.intent.
#     OMP-CAP-B: a bash result (toolName case-insensitive) whose details
#     (message, falling back to the entry) holds an integer exitCode in 1..255
#     and no `async` key adds `harness_exit: <n>` as the LAST key of the
#     tool_result block, whether isError is true or false. Every other case
#     (no code, 0, out of range, non-integer, async, error without a code,
#     any other tool) adds nothing: absent means unknown, never passed.
#     omp 18.13.3 sets `details.exitCode` only on a non-zero exit; unverified
#     for 19.4.9 (L10).
#     OMP-CAP-A: a non-error result whose message toolName is `ask` ALSO emits
#     an event-level toolUseResult (sibling of message; details is read from
#     the toolResult message, falling back to the entry): details.answers[]
#     {name,question,answer} | details.results[] {question,selectedOptions[],
#     customInput?} | single details {question,selectedOptions,customInput?} →
#     {questions:[{question}],answers:{<question>:<answer>}}; a non-empty
#     customInput is appended as the LAST element; note/timedOut/cancelled/
#     navigation are never copied. No answers or isError → no toolUseResult.
#     TOOLVIEW: the same event-level toolUseResult carries the typed result of
#     two more tools (toolName case-insensitive, non-error results only, same
#     details lookup; the ask rule above is tried first and the three are
#     mutually exclusive by tool name):
#       edit, when details.diff is a string → {filePath?, ompDiff}: ompDiff is
#         omp's numbered diff (` 119|ctx`, `-121|old`, `+121|new`) cut to
#         16384 chars; filePath is details.path when that is a string, else
#         the key is absent (the reader falls back to the call's file_path).
#       todo, when details.phases is an array → {ompTodos:[{phase,content,
#         status}]}: phases[].tasks[] flattened in order, at most 100
#         entries; content cut to 200 chars (a task whose content is not a
#         string is skipped), phase is the phase name cut to 200 chars ("" when
#         absent or not a string), status the task status cut to 32 chars
#         ("" when absent or not a string). details.op/storage/
#         firstChangedLine are never copied.
#     PEERMSG: a write to `agent://<n>` whose details.message says it was sent
#     (op "send") and has a toLabel went to ANOTHER session, whose title that
#     is: {ompSentTo: <toLabel, 300 chars>}. A message to a helper of this
#     session has no toLabel and stays a plain write.
#     Every other tool, an error result, and an edit/todo without those
#     details add NO toolUseResult key: the line is byte-identical to before.
#   model_change                            → fallback .model for assistant
#     lines whose message carries none
#   compaction (leaf chain)                 → OK4: synthetic assistant
#     message `[compaction] <headline>` + summary body + files read/modified
#     from .details, ~4000-char total cap — the agent's own distillation of
#     discarded history, kept searchable instead of silently dropped.
#   custom/session_exit (leaf chain, final) → OK4: when data.kind != "normal"
#     or data.pendingToolCalls is non-empty, one trailing synthetic assistant
#     message `[session-exit] kind=<kind>; pending tool calls: <N>`. A clean
#     exit (kind == "normal", nothing pending) emits nothing — no noise.
#   custom/kb.recall (leaf chain)    → OK4: reconstructed as the EXACT
#     Claude-shaped hook_additional_context attachment record
#     (type:"attachment", attachment.type:"hook_additional_context",
#     hookEvent:"UserPromptSubmit") the kb-core memory_recalls parser
#     (crates/kb-core/src/sessions/view.rs) consumes, carrying one
#     reconstructed `<!--kb-recall/1 kb=<kb> id=<id>-->` marker line per
#     recorded marker. When the marker has a title, a
#     `- <title>  [<kb>]  (id <id>)` bullet is emitted on the line before
#     it so the free-text fallback grammar still parses; a title-less
#     marker stays bare (view.rs counts one row per marker) and still
#     lights up memory_recalls/recalled-by for omp sessions. Distinct
#     from custom_message below: this is kb's OWN prior recall
#     re-synthesized from durable marker data the extension recorded
#     (kb.recall), never the free-text context kb injected.
#   OMPTAIL - stable line ids: every line translated from a `message` entry
#     (user, assistant, toolResult) or a compaction entry carries, as the LAST
#     key of the event object (before `leftBehind`, if any), `uuid` = the entry id followed by the session
#     id from its 9th character on (the session id with its first 8-hex group
#     replaced by the entry id). Only when the entry id is exactly 8 lowercase
#     hex chars AND the session id is a lowercase dashed UUID (8-4-4-4-12);
#     otherwise the line carries no `uuid`. The session id is the file's own
#     header id: a segmented part k>=2 (whose lines carry `<id>-pNN` as
#     sessionId) uses the RAW session id, so a part, the single capture and
#     the live tail's Rust twin of this program all mint the same uuid. A
#     sidecar uses its own header id. No `parentUuid` is emitted. The
#     kb.recall attachment keeps its own `uuid` (the bare entry id) and the
#     synthetic [session-exit] line has none.
#   custom_message/irc:incoming (leaf chain) → PEERMSG: when details.fromLabel
#     is there, ANOTHER session sent it (the label is its title; a helper of
#     this session has none, and its messages have their place already). It
#     becomes the attachment record Claude Code writes for the same thing:
#     attachment {type:"queued_command", isMeta:true, origin:{kind:"peer",
#     name, body}}. The number omp knows the other session by is a process id
#     and is not copied. An attachment closes no turn: it can come between a
#     call and its result.
#   every other custom_message / role=custom → dropped (kb's own injected
#     recall/wake context must not echo back into the sessions corpus)
#   title_change, thinking_level_change, ... → dropped
#
# v0.46 SEG-PR2 - SEGMENTED capture (off by default, see the README): a session
# whose leaf chain outgrows the segment target (16 MiB of raw bytes) is not
# converted by ONE `jq -s` slurp of the whole file (O(session) CPU and RSS - a
# 500 MB session never finished inside the hard deadline) but as an ORDERED
# CHAIN of ordinary capture sessions planned by `kb sessions segment-plan`:
# part 1 under the bare session id, part k>=2 under `<id>-p<NN>`, each
# translated from only its own byte range of the file with the SAME TRANSLATE
# program (derived from it by three guarded substitutions, never a copy). A
# go-back across a closed part leaves that part as it is: the planner cuts all
# kept rows in file order (--keep-left), and the open part starts with a row
# {"type":"left-behind","ids":[…]} that names what is left in the parts before
# it; for the lines before that row it replaces the marks they carry. A
# session whose plan has ONE part takes the unchanged single-capture path.
# Enabled by KB_CAPTURE_SEGMENTS=1 in the environment OR the flag file
# ${XDG_CONFIG_HOME:-~/.config}/kb/capture-segments (checked at every capture,
# so a RUNNING omp needs no restart); KB_CAPTURE_SEGMENTS=0 forces it off.
#
# OK4 — subagent sidecars: when the session file <ts>_<sid>.jsonl has a
# sibling directory <ts>_<sid>/ (omp's own on-disk convention for a
# Task-tool delegation — one <AgentName>.jsonl per subagent directly inside
# it, no `subagents/` level and no `agent-` filename prefix, unlike Claude
# Code's own layout), each direct-child *.jsonl is translated with this SAME
# TRANSLATE program into <scratch>/<raw-session-id>/subagents/
# agent-<sanitized-name>.jsonl before `kb sessions capture` runs, so its
# sidecar walk (crates/kb-cli/src/commands/sessions_capture.rs:
# transcript.parent().join(&raw_sid).join("subagents")) finds them. The main
# transcript lands at <scratch>/transcript.jsonl; <raw-session-id> is read
# back off the just-translated main transcript's own adapter-meta sessionId
# — exactly the value `kb sessions capture` itself will resolve as raw_sid
# (it prefers the transcript's own sessionId over any --session-id hint,
# invariant #11), so the two can never disagree even under a hook-mode
# --session-id override. No sibling dir ⇒ this whole step is a no-op and the
# capture is byte-identical to the pre-OK4 script.
#
# A file omp stopped writing: omp can lose the right to write a session's file
# and go on working. kb-omp.ts then keeps a copy of the session in omp's own
# format (hook_unsaved_dir), and this script reads its bytes from there for as
# long as the file is an earlier state of it (cap_pick_source). Everything else
# still goes by the session file's path, so the capture is the one the file
# would have given.
set -u
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

# Hook mode: become a session leader so everything this capture spawns is
# ours to reap (see "lifecycle" below) and a caller's group-wide signal or
# a terminal never reaches us by accident. `setsid` from a non-leader keeps
# the PID, so a caller that signals the PID it spawned (the pre-OC
# kb-omp.ts: SIGTERM to the shell only) still reaches this script, whose
# trap then reaps its own session. stdin passes through the exec.
if [ "$#" -eq 0 ] && [ -z "${KB_CAPTURE_ISOLATED:-}" ] \
  && command -v setsid >/dev/null 2>&1 && command -v ps >/dev/null 2>&1; then
  _sid="$(ps -o sid= -p "$$" 2>/dev/null | tr -d ' ')"
  _pgid="$(ps -o pgid= -p "$$" 2>/dev/null | tr -d ' ')"
  if [ -n "$_sid" ] && [ "$_sid" != "$$" ] && [ "$_pgid" != "$$" ]; then
    export KB_CAPTURE_ISOLATED=1
    exec setsid "${BASH:-bash}" "$0"
  fi
fi

TRANSLATE='
  def ms2iso: if (. | type) == "number" then ((. / 1000) | todate) else null end;
  def canon:
    {bash:"Bash", read:"Read", write:"Write", edit:"Edit", grep:"Grep",
     glob:"Glob", task:"Task", web_search:"WebSearch", ask:"AskUserQuestion"}[ascii_downcase]
    // ((.[0:1] | ascii_upcase) + .[1:]);
  # STATSX3 - numeric-only, non-negative coercion for harness_usage fields.
  def hnum: if type == "number" and . >= 0 then . else empty end;
  def hopt($k; $v): ([$v | hnum] | .[0]) as $x | if $x == null then {} else {($k): $x} end;
  # OMP-CAP-A - omp ask -> Claude AskUserQuestion. Field NAMES only are read;
  # every string is capped, non-string fields are dropped, nothing else is copied.
  def ocap($n): if type == "string" then .[0:$n] else empty end;
  def ostr($k; $n): ((.[$k] // null) | [ocap($n)] | .[0]) as $x | if $x == null then {} else {($k): $x} end;
  def aopt: if type == "object" then (ostr("label"; 300) + ostr("description"; 300)) else empty end;
  def askq:
    ostr("question"; 300) + ostr("header"; 300)
    + (if ((.options // null) | type) == "array"
       then {options: ([.options[] | objects | aopt] | .[:12])} else {} end)
    + (if (.multi | type) == "boolean" then {multiSelect: .multi}
       elif (.multiSelect | type) == "boolean" then {multiSelect: .multiSelect}
       else {} end);
  def legends:
    [limit(8; .[0:200000] | match("<legend(?:\\s[^>]*)?>([\\s\\S]{0,1000}?)</legend>"; "g")
       | .captures[0].string
       | gsub("<[^>]*>"; "")
       | gsub("&lt;"; "<") | gsub("&gt;"; ">") | gsub("&quot;"; "\"")
       | gsub("&#39;"; "\u0027") | gsub("&amp;"; "&")
       | gsub("\\s+"; " ") | gsub("^ | $"; "")
       | .[0:300] | select(. != ""))];
  def askin:
    if type != "object" then {questions: []}
    elif ((.questions // null) | type) == "array"
    then {questions: ([.questions[] | objects | askq] | .[:8])}
    elif ((.html // null) | type) == "string"
    then {questions: [.html | legends[] | {question: .}]}
    else {questions: []} end;
  def astr($n): if type == "string" then .[0:$n] elif type == "number" or type == "boolean" then (tostring | .[0:$n]) else empty end;
  def askpair:
    select(type == "object") |
    ((.question // .name // null) | if type == "string" and . != "" then .[0:300] else empty end) as $q |
    ((.customInput // null) | if type == "string" and . != "" then [.[0:2000]] else [] end) as $c |
    (if ((.selectedOptions // null) | type) == "array" or ($c | length) > 0
     then ([(.selectedOptions // [])[]? | astr(2000)] + $c)
     elif (if has("answer") then .answer else null end | type) == "array" then [.answer[] | astr(2000)]
     else ((if has("answer") then .answer else null end) | [astr(2000)] | .[0]) end) as $a |
    select($a != null and $a != [] and $a != "") |
    {q: $q, a: $a};
  def askresult($d):
    ([(if (($d.answers // null) | type) == "array" then $d.answers[]
       elif (($d.results // null) | type) == "array" then $d.results[]
       else $d end) | askpair] | .[:8]) as $ps |
    if ($ps | length) == 0 then null
    else {questions: ($ps | map({question: .q})),
          answers: ($ps | map({key: .q, value: .a}) | from_entries)} end;
  def ju: (($ENV.KB_JOB_ULID // "") | if test("^[A-Za-z0-9_-]{1,64}$") then . else "" end);
  def blobsha: if type == "string" then (capture("^blob:sha256:(?<h>[0-9a-f]{64})$")? | .h) // null else null end;
  # OMPTAIL - stable line id of the entry at `.`: its 8-hex id + the session
  # id tail. The length checks make the anchors exact (jq lets `$` match
  # before a trailing newline). {} when either shape fails.
  def luuid($tail):
    (.id // null) as $i |
    if $tail != null and ($i | type) == "string" and ($i | length) == 8
       and ($i | test("^[0-9a-f]{8}$"))
    then {uuid: ($i + $tail)} else {} end;
  # WAYS-LEFT - the mark of a row that is off the live chain (its key "kb~left",
  # set below, holds the id of the row where its branch parted). {} for a live row.
  def lmark($tail):
    if has("kb~left") then
      (.["kb~left"]) as $a |
      {leftBehind: {after: (if $a == null then null else (({id: $a} | luuid($tail) | .uuid) // $a) end)}}
    else {} end;
  def imgblock:
    select(type == "object" and .type == "image") |
    ((.mimeType // .mime_type // .media_type // "")
       | if type == "string" and startswith("image/") then . else "image/*" end) as $mt |
    ((.data // .image_url // .url // null) | if type == "object" then (.url // null) else . end | blobsha) as $h |
    {type: "image", source: ({type: "blob_ref", media_type: $mt} + (if $h != null then {sha256: $h} else {} end))};
  # WAYS-LEFT - a part of a segmented capture comes with the answer of the
  # planner, which saw the whole file: which of its rows were left behind.
  (map(select(.type == "kb-left-behind")) | first // null) as $plan |
  map(select(.type != "kb-left-behind")) |
  # OK4 — capture the title-slot line'"'"'s value BEFORE it is filtered out
  # below (it is dropped from the body either way, same as before).
  (map(select(.type == "title")) | first // {}) as $tslot |
  (($tslot.title // "") | gsub("^\\s+|\\s+$"; "")) as $ttitle |
  # --- leaf chain: single backward pass (parents always precede children) ---
  map(select(.type != "title")) as $es |
  ($es | length) as $n |
  if $n == 0 then empty else
  ($es | map(select(.type == "session")) | first // {}) as $hdr |
  (if ($hdr.id // "") != "" then $hdr.id else ($es[0].id // "unknown") end) as $sid |
  # OMPTAIL - sid[8:36] of a lowercase dashed UUID, else null. A segmented
  # part k>=2 rebinds $sid to <id>-pNN: its uuids use the raw session id.
  (($ARGS.named.segmeta.rawSessionId // $sid)
   | if type == "string" and length == 36
        and test("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
     then .[8:36] else null end) as $utail |
  ($hdr.cwd // "unknown") as $cwd |
  (($hdr.title // "")) as $stitle |
  # Linear walk (v0.45 OC): only the scalar cursor lives in the loop state and
  # the chain is COLLECTED by foreach. The earlier reduce carried the growing
  # `keep` array in its state and prepended to it, copying the whole array on
  # every kept record (O(chain^2): ~38 s at 20k records, ~3 min at 40k).
  # Semantics are unchanged: a null cursor stops the walk, and the first
  # backward match wins on a duplicate id. The walk starts at the last row, or
  # at the row the last one names as the current one (activeLeafId).
  (($es[$n - 1] | .activeLeafId? // null) as $al |
   if $al != null and any($es[]; .id == $al) then $al
   else ($es[$n - 1].id // null) end) as $leaf |
  (if $plan != null
   then ($plan.left // {}) as $pl | [range($n) | select(tostring as $k | $pl | has($k) | not)]
   else ([foreach range(($n - 1); -1; -1) as $i (
     {cur: $leaf, hit: false};
     if .cur != null and ($es[$i].id // null) == .cur
     then {cur: ($es[$i].parentId // null), hit: true}
     else {cur: .cur, hit: false} end;
     if .hit then $i else empty end)] | reverse) end) as $chain |
  # /clear boundary: everything at-or-before the LAST reset_boundary is hidden
  ([ range($chain | length) | select($es[$chain[.]].type == "reset_boundary") ]
   | last // -1) as $rb |
  ($chain[$rb + 1:]) as $ci |
  ([$ci[] | $es[.]]) as $live |
  ($live | map(select(.type == "model_change") | .model) | last // "omp") as $dmodel |
  # STATSX3 - first leaf-chain entry per responseId (first chain entry wins;
  # from_entries keeps the last duplicate key, so feed it reversed).
  ([$live[] | select(.type == "message" and ((.message // {}) | type) == "object"
                     and .message.role == "assistant"
                     and ((.message.responseId // null) | type) == "string"
                     and .message.responseId != "")
    | {key: .message.responseId, value: .id}] | reverse | from_entries) as $firstresp |
  # WAYS-LEFT - every row after the /clear in file order; one that is off the
  # chain carries its mark. A run of left rows shares the row it parted from.
  # Only scalars in the loop state, like the walk above. A late record of omp
  # that names another row as the current one is on no branch. When the chain
  # does not reach the first row (a parent is missing) nothing is known about the
  # rows beside it: none is marked, and none is kept, as before.
  (if $plan == null and (($chain | length) == 0
       or (($es[$chain[0]].parentId // null) as $p | $p != null and $p != $hdr.id))
   then $live else
   [foreach range((if $rb < 0 then 0 else $chain[$rb] + 1 end); $n) as $i (
     {k: 0, left: false, prev: null, after: null};
     $es[$i] as $e |
     if $ci[.k] == $i then {k: (.k + 1), left: false, prev: null, after: null}
     elif $plan != null then {k: .k, left: true, prev: null, after: $plan.left[$i | tostring]}
     elif ($e.activeLeafId? // null) != null and $e.activeLeafId != $e.id then .left = null
     else {k: .k, left: true, prev: ($e.id // null),
           after: (if .prev != null and ($e.parentId // null) == .prev then .after
                   else ($e.parentId // null) end)} end;
     if .left == null then empty
     elif .left then $es[$i] + {"kb~left": .after}
     else $es[$i] end)] end) as $kept |
  ($kept | map(select(has("kb~left")))) as $lrows |
  ([$lrows[] | select(.type == "message" and ((.message // {}) | type) == "object"
                      and .message.role == "assistant"
                      and ((.message.responseId // null) | type) == "string"
                      and .message.responseId != "")
    | {key: .message.responseId, value: .id}] | reverse | from_entries) as $leftresp |
  ($lrows | map(select(.type == "custom" and .customType == "tool_execution_start"))
   | map({key: (.data.toolCallId // ""), value: (.data.intent // "")})
   | from_entries) as $lintents |
  # OK4 — per-tool intent index: tool_execution_start.data.toolCallId ->
  # data.intent (leaf-chain-scoped — keyed off $live), so the matching
  # toolResult line below can carry why the call happened.
  ($live | map(select(.type == "custom" and .customType == "tool_execution_start"))
   | map({key: (.data.toolCallId // ""), value: (.data.intent // "")})
   | from_entries) as $intents |
  # --- emit ---
  ({sessionId: $sid, type: "adapter-meta", adapter: "kb-capture-omp/1",
    harness: "omp", cwd: $cwd, title: $stitle, session_file: $file,
    timestamp: ($hdr.timestamp // "unknown")}
   + (if ju != "" then {job_ulid: ju} else {} end)
   + ([$es[] | select(.type == "custom" and .customType == "kb.run")
       | (.data | objects | .oneShot) == true]
      | if length > 0 then {one_shot: all} else {} end)
   + (if $ttitle != "" then {aiTitle: $ttitle} else {} end)
   + ($ARGS.named.lineage // {})),
  # WAYS-LEFT - what was left behind in the parts before this one, which stay
  # as they are. The newest such row speaks for every line before it.
  (if $plan != null and (($plan.earlier // null) | type) == "array" and $utail != null
   then {sessionId: $sid, type: "left-behind",
         ids: [$plan.earlier[] | {id: .} | luuid($utail) | .uuid | strings]}
   else empty end),
  ($kept[] |
   if .type == "message" then
     ((.message // {}) | if type == "object" then . else {} end) as $m |
     (.timestamp // ($m.timestamp | ms2iso) // "unknown") as $ts |
     if $m.role == "user" then
       ([$m.content[]? | objects | select(.type == "text") | .text | if type == "object" or type == "array" then tojson else . end] | join("\n")) as $t |
      select($t != "") |
      {sessionId: $sid, timestamp: $ts, cwd: $cwd, type: "user",
       message: {role: "user", content: [{type: "text", text: $t}] + ([$m.content[]? | imgblock])}}
      + luuid($utail) + lmark($utail)
     elif $m.role == "assistant" then
       ([$m.content[]? | objects |
         if .type == "text" and ((.text // "") != "") then
           {type: "text", text: .text}
         elif .type == "thinking" and ((.thinking // "") != "") then
           {type: "thinking", thinking: .thinking}
         elif .type == "toolCall" then
           # A malformed record (non-string name, non-object arguments, a
           # non-string path) must not abort the translation: it degrades to a
           # tool_use that keeps what it can ({arguments: <raw>} for a non-object).
           ((.name // "tool") | if type == "string" then . else "tool" end | canon) as $tn |
           ((.arguments // {}) as $a0 |
            (if ($a0 | type) == "object" then $a0 else {arguments: $a0} end) as $a |
            if $tn == "AskUserQuestion" then ($a0 | askin)
            elif (($tn | ascii_downcase) == "write"
                or ($tn | ascii_downcase) == "edit") and (($a.path | type) == "string")
            then ($a + {file_path: $a.path})
            else $a end) as $args |
           {type: "tool_use", id: (.id // ""), name: $tn, input: $args}
         else empty end]) as $blocks |
       (($m.usage // null) | if type == "object" then . else {} end) as $u |
       (if (($m.responseId // null) | type) == "string" and $m.responseId != ""
        then $m.responseId else ("entry:" + ((.id // "") | tostring)) end) as $rid |
       (if (($m.responseId // null) | type) == "string" and $m.responseId != ""
        then (if has("kb~left")
              then ($firstresp | has($m.responseId) | not) and $leftresp[$m.responseId] == .id
              else $firstresp[$m.responseId] == .id end)
        else true end) as $isfirst |
       ((($u.cost // null) | if type == "object" then . else {} end) as $c |
        (hopt("input"; $c.input) + hopt("output"; $c.output)
         + hopt("cache_read"; $c.cacheRead) + hopt("cache_write"; $c.cacheWrite)
         + hopt("total"; $c.total))) as $cost |
       ((($m.contextSnapshot // null) | if type == "object" then . else {} end) as $cs |
        (hopt("prompt_tokens"; $cs.promptTokens)
         + hopt("non_message_tokens"; $cs.nonMessageTokens)
         + hopt("tool_schema_tokens"; $cs.toolSchemaTokens)
         + hopt("compaction_epoch"; $cs.compactionEpoch))) as $ctx |
       (if $isfirst and
           ((($u.cost // null) | type) == "object"
            or ($m.duration // null) != null
            or ($m.responseId // null) != null
            or ($m.contextSnapshot // null) != null
            or ((($u.cacheRead // null) | hnum // 0) > 0)
            or ((($u.cacheWrite // null) | hnum // 0) > 0))
        then
          ({schema: "omp-usage/1", response_id: $rid}
           + hopt("input"; $u.input) + hopt("output"; $u.output)
           + {cache_read: (($u.cacheRead // null) | hnum // 0),
              cache_write: (($u.cacheWrite // null) | hnum // 0)}
           + (if $cost != {} then {cost: $cost} else {} end)
           + hopt("duration_ms"; $m.duration) + hopt("ttft_ms"; $m.ttft)
           + hopt("completed_at"; $m.completedAt)
           + (if ($m.stopReason | type) == "string" then {stop_reason: $m.stopReason} else {} end)
           + (if ($m.provider | type) == "string" and ($m.provider | length) > 0
                 and ($m.provider | length) <= 40
              then {provider: $m.provider} else {} end)
           + (if $ctx != {} then {context: $ctx} else {} end))
        else null end) as $hu |
       ({role: "assistant", model: ($m.model // $dmodel), content: $blocks}
        + (if ($m.usage // null) != null then
            {usage: {input_tokens: (($m.usage.input // 0)
                                    + ($m.usage.cacheRead // 0)
                                    + ($m.usage.cacheWrite // 0)),
                     output_tokens: ($m.usage.output // 0)}}
           else {} end)
        + (if $hu != null then {harness_usage: $hu} else {} end)) as $am |
       {sessionId: $sid, timestamp: $ts, cwd: $cwd, type: "assistant",
        message: $am}
       + luuid($utail) + lmark($utail)
     elif $m.role == "toolResult" then
       (([$m.content[]? | objects | (.text // "") | if type == "object" or type == "array" then tojson else . end] | join("\n")) | .[0:16384]) as $o |
       ((if has("kb~left") then $lintents else $intents end)[$m.toolCallId // ""] // "") as $intent |
       (if $intent != "" then "[intent] " + ($intent[0:500]) + "\n" + $o else $o end) as $ofinal |
       # OMP-CAP-A - an answered, non-error ask also rides an event-level
       # toolUseResult (sibling of message), the place view.rs reads answers.
       # TOOLVIEW - so do a successful edit (omp numbered diff) and a todo
       # call (its task list). Keyed by tool name, so at most one rule applies
       # and the ask rule is tried first; null adds no key at all.
       (if (($m.toolName // null) | type) == "string" and ($m.toolName | ascii_downcase) == "ask"
           and $m.isError != true
        then askresult((($m.details // .details // null) | if type == "object" then . else {} end))
        elif (($m.toolName // null) | type) == "string" and $m.isError != true
        then (($m.details // .details // null) | if type == "object" then . else {} end) as $dt |
             ($m.toolName | ascii_downcase) as $rn |
             if $rn == "edit" and (($dt.diff // null) | type) == "string"
             then (if (($dt.path // null) | type) == "string" then {filePath: $dt.path} else {} end)
                  + {ompDiff: ($dt.diff[0:16384])}
             elif $rn == "todo" and (($dt.phases // null) | type) == "array"
             then {ompTodos: [limit(100;
                    $dt.phases[] | objects
                    | ((.name // "") | if type == "string" then .[0:200] else "" end) as $ph
                    | (.tasks // null) | arrays | .[] | objects
                    | select((.content | type) == "string")
                    | {phase: $ph, content: (.content[0:200]),
                       status: ((.status // "") | if type == "string" then .[0:32] else "" end)})]}
             elif $rn == "write" and (($dt.message // null) | type) == "object"
                 and $dt.message.op == "send"
                 and (($dt.message.toLabel // null) | type) == "string" and $dt.message.toLabel != ""
             then {ompSentTo: ($dt.message.toLabel[0:300])}
             else null end
        else null end) as $tur |
       # OMP-CAP-B - the exit status omp records for a FAILED bash call.
       (if (($m.toolName // null) | type) == "string" and ($m.toolName | ascii_downcase) == "bash"
        then (($m.details // .details // null) | if type == "object" then . else {} end) as $dt |
             (if ($dt | has("async")) then null else $dt.exitCode end) as $xc |
             (if ($xc | type) == "number" and $xc == ($xc | floor) and $xc >= 1 and $xc <= 255
              then $xc else null end)
        else null end) as $hx |
       {sessionId: $sid, timestamp: $ts, cwd: $cwd, type: "user",
        message: {role: "user", content: [
          {type: "tool_result", tool_use_id: ($m.toolCallId // ""),
           is_error: ($m.isError // false),
           content: [{type: "text", text: $ofinal}] + ([$m.content[]? | imgblock])}
          + (if $hx != null then {harness_exit: $hx} else {} end)]}}
       + (if $tur != null then {toolUseResult: $tur} else {} end)
       + luuid($utail) + lmark($utail)
     else empty end
   elif .type == "compaction" then
     # OK4 — the agent already distilled this discarded history itself;
     # emit it as a synthetic assistant message so it stays searchable
     # instead of silently vanishing at the compaction boundary.
     (.shortSummary // .summary // "") as $headline |
     (.summary // "") as $body |
     ((.details.readFiles // []) | join(", ")) as $reads |
     ((.details.modifiedFiles // []) | join(", ")) as $mods |
     ("[compaction] " + $headline
      + (if $body != "" then "\n\n" + $body else "" end)
      + (if $reads != "" then "\n\nfiles read: " + $reads else "" end)
      + (if $mods != "" then "\nfiles modified: " + $mods else "" end)
     ) as $ctext |
     {sessionId: $sid, timestamp: (.timestamp // "unknown"), cwd: $cwd, type: "assistant",
      message: {role: "assistant", model: $dmodel,
        content: [{type: "text", text: ($ctext[0:4000])}]}}
     + luuid($utail) + lmark($utail)
   elif .type == "branch_summary" and (has("kb~left") | not) then
     # WAYS-LEFT - what omp wrote about the branch that was left, when its
     # setting for that is on. It is the text of the place, not a message.
     (.summary // "" | if type == "string" then .[0:4000] else "" end) as $bs |
     select($bs != "") |
     {sessionId: $sid, timestamp: (.timestamp // "unknown"), cwd: $cwd,
      type: "system", subtype: "branch_summary", content: $bs}
     + luuid($utail)
   elif .type == "custom_message" and (has("kb~left") | not) and .customType == "irc:incoming" then
     # PEERMSG - what another session sent. Only that has a label for the sender.
     ((.details // null) | if type == "object" then . else {} end) as $pm |
     select((($pm.fromLabel // null) | type) == "string" and $pm.fromLabel != ""
            and (($pm.message // null) | type) == "string" and $pm.message != "") |
     {sessionId: $sid, timestamp: (.timestamp // "unknown"), cwd: $cwd, type: "attachment",
      attachment: {type: "queued_command", isMeta: true,
        origin: {kind: "peer", name: ($pm.fromLabel[0:300]), body: $pm.message}}}
     + luuid($utail)
   elif .type == "custom" and (has("kb~left") | not) and (.customType | endswith("kb.recall")) then
     # OK4 — reconstruct the EXACT Claude-shaped hook_additional_context
     # attachment record the kb-core memory_recalls parser (view.rs)
     # consumes, so a translated omp session carries the kb-recall/1
     # markers that light up recalled-by/used. NOT a custom_message (those
     # stay dropped below) — this is kb'"'"'s own prior recall re-synthesized
     # from the durable marker data the extension recorded, never an echo
     # of the free-text context kb injected.
     (.data // {}) as $d |
     # Title bullet (when recorded) keeps the free-text fallback alive.
     # A title-less marker stays bare — one row per marker in view.rs.
     ([$d.markers[]? |
       (.kb // "") as $kb | (.id // "") as $id |
       ((.title // "") | gsub("^\\s+|\\s+$"; "")) as $title |
       (if $title != "" then
          "- " + $title + "  [" + $kb + "]  (id " + $id + ")\n"
        else "" end)
       + "<!--kb-recall/1 kb=" + $kb + " id=" + $id + "-->"]
      | join("\n")) as $markers |
     select($markers != "") |
     {sessionId: $sid, timestamp: (.timestamp // "unknown"), cwd: $cwd, type: "attachment",
      parentUuid: null, isSidechain: false, uuid: (.id // "unknown"),
      attachment: {type: "hook_additional_context",
        content: ["Relevant memories from kb (recall — these persist across sessions):\n" + $markers],
        hookName: "UserPromptSubmit", toolUseID: "UserPromptSubmit",
        hookEvent: "UserPromptSubmit"}}
   else empty end
  ),
  # OK4 — a non-normal exit (or one with pending tool calls) is signal, not
  # noise; a normal, clean exit emits nothing.
  (
    ($live | map(select(.type == "custom" and .customType == "session_exit")) | last) as $exit |
    if $exit != null then
      (($exit.data // {}).kind // "normal") as $kind |
      ((($exit.data // {}).pendingToolCalls // []) | length) as $pending |
      if ($kind != "normal") or ($pending > 0) then
        {sessionId: $sid, timestamp: ($exit.timestamp // "unknown"), cwd: $cwd, type: "assistant",
         message: {role: "assistant", model: $dmodel, content: [
           {type: "text",
            text: ("[session-exit] kind=" + $kind + "; pending tool calls: " + ($pending | tostring))}
         ]}}
      else empty end
    else empty end
  )
  end
'

# v0.44 X6 (INT4) - every `kb` call is bounded by the shared hook deadline
# (kb-hook-lib.sh run_to), so a hung daemon/CLI can never hang the session
# end; the harness timeout is the last resort, not the design. A standalone
# copy without the lib runs its calls unbounded, as before.
. "$(dirname "$0")/kb-hook-lib.sh" 2>/dev/null || {
  # Standalone copy without the lib: capture only, no spool, never any HTML.
  run_to() { shift; "$@"; }
  hook_deadline_init() { :; }
  hook_capture_term() { :; }
  hook_capture_parent() { :; }
  hook_agent_safe_name() { return 1; }
  hook_spool_put_sidecars() { return 1; }
  hook_capture_lock_dir() { return 1; }
  hook_unsaved_dir() { return 1; }
  hook_capture_key() { return 1; }
  hook_adapter_land() {
    command -v kb >/dev/null 2>&1 || { echo "kb-capture-omp.sh: kb not found - session $1 not captured" >&2; return 0; }
    kb sessions capture --transcript "$2" --session-id "$1" ${4:+--stamp "$4"} \
      --out "$KB_SESSIONS_DIR" >/dev/null 2>&1 \
      || echo "kb-capture-omp.sh: kb sessions capture failed - session $1 not captured" >&2
    return 0
  }
}
KB_HOOK_BUDGET_SECS="${KB_CAPTURE_BUDGET_SECS:-25}"


# --- lifecycle (v0.45 OC) ----------------------------------------------------
# A growing session is captured from three triggers (every turn end, a
# compaction, shutdown), from several omp processes at once, and a large one
# can take minutes. This script therefore owns its lifecycle:
#   * EXCLUSION   one active conversion per canonical session file, across
#                 processes (flock, key = hash of the realpath). A request that
#                 finds the lock held only BUMPS a request counter and returns;
#                 the owner re-reads the source afresh and runs another pass
#                 until no request arrived during the last one (coalescing,
#                 never a silent drop). Independent sessions never contend.
#   * FRESHNESS   only the lock holder publishes, strictly in order, and it
#                 re-converts the live file on every pass, so a stale
#                 conversion cannot overwrite a fresher one. A pass is skipped
#                 only when the input fingerprint (parent inode:size:mtime-ns,
#                 a hash of the first 512 bytes = the in-place title slot, the
#                 sidecar listing, this script's version) equals the one
#                 recorded after the last SUCCESSFUL landing AND the capture
#                 file still exists. The fingerprint is taken BEFORE reading, so
#                 an append during conversion forces another pass; it is
#                 recorded only when hook_adapter_land returned 0 (rc 1 = only
#                 parked in the spool, rc 2 = lost), so failed work is never
#                 recorded as captured. CLI backfill never skips.
#   * OWNERSHIP   in hook mode the script makes itself a session leader
#                 (setsid; same PID, so a caller that signals the PID it spawned
#                 still reaches us). Every long child runs in the background
#                 under `timeout` (the remaining hard deadline) and is awaited
#                 with `wait`, which a trapped signal interrupts - a foreground
#                 child would defer the trap until it exited. TERM/INT/HUP and
#                 EXIT reap every process of OUR session (not our process
#                 group: timeout(1) moves its child into a group of its own),
#                 remove the scratch files and release the lock. Nothing
#                 outside our session is ever signalled.
#   * DEADLINE    KB_CAPTURE_HARD_SECS (default 120, the caller's own timeout)
#                 per pass: each child is capped at what is left of it.
CAP_HARD="${KB_CAPTURE_HARD_SECS:-120}"
CAP_LOCK_WAIT="${KB_CAPTURE_LOCK_WAIT_SECS:-60}"
CAP_ORPHAN_WAIT="${KB_CAPTURE_ORPHAN_WAIT_SECS:-8}"
CAP_VERSION="kb-capture-omp/1+oc2"
CAP_TMP=()
CAP_CLEANED=""
CAP_HAVE_TIMEOUT=""
command -v timeout >/dev/null 2>&1 && CAP_HAVE_TIMEOUT=1

# Pids of every process this script owns (never $$ itself).
cap_owned_pids() {
  command -v ps >/dev/null 2>&1 || return 0
  local mysid
  mysid="$(ps -o sid= -p "$$" 2>/dev/null | tr -d ' ')"
  if [ "$mysid" = "$$" ]; then
    ps -s "$$" -o pid= 2>/dev/null | tr -d ' ' | grep -vx "$$"
  else
    # Not a session leader (setsid unavailable / CLI mode): our descendants.
    ps -e -o pid=,ppid= 2>/dev/null | awk -v root="$$" '
      { pp[$1] = $2 }
      END {
        mark[root] = 1; changed = 1
        while (changed) {
          changed = 0
          for (p in pp) if (!(p in mark) && (pp[p] in mark)) { mark[p] = 1; changed = 1; print p }
        }
      }'
  fi
  return 0
}

cap_alive() { # alive and not a zombie
  local st
  st="$(ps -o stat= -p "$1" 2>/dev/null | tr -d ' ')"
  [ -n "$st" ] && [ "${st#Z}" = "$st" ]
}

cap_reap() {
  local pids p i alive
  pids="$(cap_owned_pids)"
  [ -n "$pids" ] || return 0
  for p in $pids; do kill -TERM "$p" 2>/dev/null; done
  for i in $(seq 1 25); do
    alive=""
    for p in $pids; do
      if cap_alive "$p"; then alive=1; break; fi
    done
    [ -z "$alive" ] && return 0
    sleep 0.1
  done
  for p in $pids; do cap_alive "$p" && kill -KILL "$p" 2>/dev/null; done
  return 0
}

# --- survivor watchdog -------------------------------------------------------
# A SIGKILL of this script (an external kill, the OOM killer, the caller's
# group-kill backstop) runs no trap, and `timeout(1)` moves its child into a
# process group of its own, so even a group-wide kill misses jq/kb. Two things
# make that case safe anyway:
#   1. a tiny watchdog, in a session of its own (it survives a kill of ours),
#      polls the owner. When the owner is gone it reaps every process still
#      carrying this run's KB_CAPTURE_RUN marker (plus the owner's session),
#      then removes the run's scratch directory;
#   2. the watchdog INHERITS the per-session lock (fd 9; the conversion
#      children do not - cap_bg closes it for them). So the lock outlives a
#      SIGKILLed owner until the orphans are dead: no new owner can start, and
#      no orphan can publish after a fresher conversion, while it is held.
#      A request arriving in that window sees the recorded owner is dead and
#      waits (bounded) for the lock instead of dropping its request.
# The watchdog is per lock HOLD (capture_one stops it before releasing the
# lock); normal exits and trapped signals stop it themselves.
CAP_RUN=""
CAP_WD=""
CAP_WD_SRC='
owner="$1"; marker="$2"; run="$3"; start="$4"
alive() {
  local st lst
  st="$(ps -o stat= -p "$owner" 2>/dev/null | tr -d " ")"
  [ -n "$st" ] && [ "${st#Z}" = "$st" ] || return 1
  lst="$(ps -o lstart= -p "$owner" 2>/dev/null)"
  [ "$lst" = "$start" ]
}
sp=""
trap '"'"'[ -n "$sp" ] && kill "$sp" 2>/dev/null; exit 0'"'"' TERM
while alive && [ -d "$run" ]; do
  sleep 0.5 9>&- & sp=$!
  wait "$sp"
done
[ -d "$run" ] || exit 0
# TERM the owner session at once (one ps), THEN find the marker carriers:
# ONE grep over every environ (no per-pid fork), so the scan is a single
# process whose cost scales with the process count but never delays the TERM.
pids="$(ps -s "$owner" -o pid= 2>/dev/null | tr -d " ")"
for p in $pids; do kill -TERM "$p" 2>/dev/null; done
more="$(grep -laz -x -F "KB_CAPTURE_RUN=$marker" /proc/[0-9]*/environ 2>/dev/null \
  | sed -n "s#^/proc/\\([0-9][0-9]*\\)/environ\$#\\1#p")"
for p in $more; do
  [ "$p" = "$$" ] && continue
  case " $pids " in *" $p "*) continue ;; esac
  pids="$pids $p"; kill -TERM "$p" 2>/dev/null
done
live() { # the subset of "$@" that is alive and not a zombie (ONE ps)
  [ "$#" -gt 0 ] || return 0
  ps -o pid=,stat= -p "$(IFS=,; echo "$*")" 2>/dev/null | awk '"'"'substr($2,1,1) != "Z" { print $1 }'"'"'
}
for i in $(seq 1 20); do
  sleep 0.1
  left="$(live $pids)"
  [ -z "$left" ] && break
done
for p in $left; do kill -KILL "$p" 2>/dev/null; done
rm -rf "$run"
'

cap_run_init() { # once per process: the run dir + the watchdog
  [ -z "$CAP_RUN" ] || return 0
  CAP_RUN="$(mktemp -d)" || { CAP_RUN=""; return 0; }
  export KB_CAPTURE_RUN="$$.$RANDOM$RANDOM"
  if [ -n "${KB_CAPTURE_NO_WATCHDOG:-}" ] || ! command -v setsid >/dev/null 2>&1 \
    || ! command -v ps >/dev/null 2>&1; then
    return 0
  fi
  local start
  start="$(ps -o lstart= -p "$$" 2>/dev/null)"
  [ -n "$start" ] || return 0
  env -u KB_CAPTURE_RUN setsid "${BASH:-bash}" -c "$CAP_WD_SRC" cap-watchdog \
    "$$" "$KB_CAPTURE_RUN" "$CAP_RUN" "$start" </dev/null >/dev/null 2>&1 &
  CAP_WD=$!
  return 0
}

# Stop this lock hold's watchdog (it holds the lock fd, so it must be GONE
# before the lock is released) and drop the run dir.
cap_wd_stop() {
  local i
  if [ -n "$CAP_WD" ]; then
    kill -TERM "$CAP_WD" 2>/dev/null
    for i in $(seq 1 40); do cap_alive "$CAP_WD" || break; sleep 0.05; done
    cap_alive "$CAP_WD" && kill -KILL "$CAP_WD" 2>/dev/null
    wait "$CAP_WD" 2>/dev/null
    CAP_WD=""
  fi
  [ -n "$CAP_RUN" ] && rm -rf "$CAP_RUN" 2>/dev/null
  CAP_RUN=""
  return 0
}

cap_cleanup() {
  [ -z "$CAP_CLEANED" ] || return 0
  CAP_CLEANED=1
  trap '' TERM INT HUP
  cap_reap
  local i=0
  while [ "$i" -lt "${#CAP_TMP[@]}" ]; do
    [ -n "${CAP_TMP[$i]}" ] && rm -rf "${CAP_TMP[$i]}" 2>/dev/null
    i=$((i + 1))
  done
  cap_wd_stop
  { exec 9>&-; } 2>/dev/null
  return 0
}
cap_on_signal() { cap_cleanup; exit 143; }

cap_track() { CAP_TMP+=("$1"); }
cap_untrack() { # rm now and forget
  local i=0
  while [ "$i" -lt "${#CAP_TMP[@]}" ]; do
    [ "${CAP_TMP[$i]}" = "$1" ] && CAP_TMP[$i]=""
    i=$((i + 1))
  done
  rm -rf "$1" 2>/dev/null
}

# Run "$@" in the background and wait for it. `wait` is interruptible by a
# trapped signal; a foreground child is not.
# The child does NOT inherit the lock fd (9): the lock must die with the owner.
cap_bg() {
  "$@" 9>&- &
  local p=$!
  wait "$p"
  local rc=$?
  return "$rc"
}
# Same, but keeps fd 9: only for `flock ... 9` itself.
cap_bg_lock() {
  "$@" &
  local p=$!
  wait "$p"
  return $?
}
# A deadline kill / TERM is fatal for the pass; any other failure is not.
cap_fatal_rc() { [ "$1" = 124 ] || [ "$1" = 137 ] || [ "$1" = 143 ]; }

# Cap an EXTERNAL command at what is left of this pass's hard deadline.
capt() {
  local left=$((CAP_HARD - SECONDS))
  [ "$left" -gt 0 ] || return 124
  if [ -n "$CAP_HAVE_TIMEOUT" ]; then
    timeout -k 2 "$left" "$@"
  else
    "$@"
  fi
}

# The authoritative edited-set (lenient: a torn trailing line is skipped).
cap_edited_set() {
  capt grep '"toolCall"' "$1" 2>/dev/null \
    | capt jq -R -c 'fromjson? | objects | select(.type == "message")
             | (.message | objects | .content | arrays | .[] | objects)
             | select(.type == "toolCall")
             | select(((.name // "") | tostring | ascii_downcase) == "write"
                      or ((.name // "") | tostring | ascii_downcase) == "edit")
             | [(.arguments | objects | (.path // .file_path // empty) | strings)]' 2>/dev/null \
    | capt jq -s -c 'add // [] | unique'
  local st=("${PIPESTATUS[@]}") s
  # Only a deadline kill / TERM fails the pass. A data error in the edited-set
  # extraction loses the snapshot (callers fall back to []), never the capture.
  for s in "${st[@]}"; do cap_fatal_rc "$s" && return 124; done
  [ "${st[2]}" -eq 0 ] || return 1
  return 0
}

# Where the bytes of the session come from: its own file, or the copy
# kb-omp.ts keeps when omp stopped writing that file ($CAP_SRC, set per pass by
# cap_pick_source). The session file's PATH stays the identity everywhere: the
# lock, the subagent directory, the lineage and the recorded session_file.
CAP_SRC=""

# The id of the last complete entry of $1; '' when there is none.
cap_last_id() {
  capt tail -c 8388608 -- "$1" 2>/dev/null | capt jq -R -r 'fromjson? | objects | .id // empty | strings' 2>/dev/null \
    | capt tail -n 1
}
cap_has_id() { [ -n "$2" ] && capt grep -a -q -F "\"id\":\"$2\"" -- "$1" 2>/dev/null; }

# cap_pick_source <session file> [session id] - sets CAP_SRC. The copy counts
# only while the file is an earlier state of it: a file that has the copy's last
# entry has caught up (the copy goes), and one that went on by itself (the
# session was opened again from the file) is the session, the copy stays for its
# owner. Costs nothing while no copy exists.
cap_pick_source() {
  local f="$1" id="${2:-}" dir copy have
  CAP_SRC="$f"
  dir="$(hook_unsaved_dir 2>/dev/null)" && [ -d "$dir" ] || return 0
  if [ -z "$id" ] && [ -f "$f" ]; then
    id="$(head -c 262144 "$f" | jq -r 'select(.type == "session") | .id // empty' 2>/dev/null | head -1)"
  fi
  [ -n "$id" ] || return 0
  copy="$dir/$(hook_sid_key "$id").jsonl"
  [ -f "$copy" ] && [ ! -L "$copy" ] && [ -O "$copy" ] || return 0
  if [ ! -f "$f" ]; then CAP_SRC="$copy"; return 0; fi
  have="$(cap_last_id "$copy")"
  [ -n "$have" ] || return 0
  if cap_has_id "$f" "$have"; then
    rm -f -- "$copy" "${copy%.jsonl}.note" 2>/dev/null
  elif cap_has_id "$copy" "$(cap_last_id "$f")"; then
    CAP_SRC="$copy"
  fi
  return 0
}

# Input fingerprint (see the header). rc 1 = cannot be computed (never skip).
# $1 = where the bytes are, $2 = the session file.
cap_fingerprint() {
  local f="$1" sdir="${2%.jsonl}" a b c=""
  a="$(stat -c '%i:%s:%.9Y' -- "$f" 2>/dev/null)" || return 1
  [ -n "$a" ] || return 1
  b="$(head -c 512 -- "$f" 2>/dev/null | cksum)"
  if [ -d "$sdir" ]; then
    c="$(find "$sdir" -maxdepth 1 -name '*.jsonl' -printf '%f %s %T@ %i\n' 2>/dev/null | LC_ALL=C sort)"
  fi
  printf '%s\n%s\n%s\n%s\n' "$CAP_VERSION" "$a" "$b" "$c" | { sha256sum 2>/dev/null || cksum; } | cut -d' ' -f1-2
}

cap_capture_exists() { compgen -G "$KB_SESSIONS_DIR/session-*-$(hook_sid_key "$1").html" >/dev/null 2>&1; }

cap_req_bump() { # <base>
  local rc try
  for try in 1 2 3 4 5; do
    (
      flock 8 || exit 0
      # The cleanup removed the file while this one waited: lock the new one.
      # Bounded: without a usable /dev/fd the test never succeeds.
      [ /dev/fd/8 -ef "$1.reqlock" ] || [ "$try" = 5 ] || exit 3
      n="$(cat "$1.req" 2>/dev/null)"
      case "$n" in '' | *[!0-9]*) n=0 ;; esac
      printf '%s\n' "$((n + 1))" >"$1.req"
    ) 8>"$1.reqlock" 9>&- 2>/dev/null
    rc=$?
    [ "$rc" = 3 ] || return 0
  done
  return 0
}
# The lock owner's identity (pid|start time), so a request that finds the lock
# held can tell a live owner (coalesce and return) from a SIGKILLed one whose
# watchdog is still reaping (wait for the lock, then serve the request).
cap_owner_write() { # <base>
  printf '%s|%s\n' "$$" "$(ps -o lstart= -p "$$" 2>/dev/null)" >"$1.owner" 2>/dev/null
  return 0
}
cap_owner_dead() { # <base>: rc 0 only when the recorded owner is provably gone
  local rec pid start st lst
  rec="$(cat "$1.owner" 2>/dev/null)"
  pid="${rec%%|*}"; start="${rec#*|}"
  case "$pid" in '' | *[!0-9]*) return 1 ;; esac
  st="$(ps -o stat= -p "$pid" 2>/dev/null | tr -d ' ')"
  [ -n "$st" ] && [ "${st#Z}" = "$st" ] || return 0
  lst="$(ps -o lstart= -p "$pid" 2>/dev/null)"
  [ "$lst" != "$start" ]
}
cap_req_read() { local n; n="$(cat "$1.req" 2>/dev/null)"; printf '%s' "${n:-0}"; }

cap_is_plain_token() { # <value>
  [ "${#1}" -le 128 ] || return 1
  case "$1" in
    ''|*[!A-Za-z0-9._:-]*) return 1 ;;
  esac
  case "$1" in
    [A-Za-z0-9]*) return 0 ;;
    *) return 1 ;;
  esac
}

cap_is_ts_prefix() { # <value>
  case "$1" in
    ''|[!0-9]*) return 1 ;;
  esac
  case "$1" in
    *[!0-9TZ.:-]*) return 1 ;;
  esac
  case "$1" in
    *-*|*T*) return 0 ;;
    *) return 1 ;;
  esac
}

# cap_lineage <session_file> [bytes]: print {"parentSessionId":...,"rootSessionId":...}
# (absent keys omitted; {} for top-level or on ANY failure — capture must
# never fail on it). Implements the Rust fold_lineage rules with jq/bash.
cap_lineage() {
  local f="$1" src="${2:-$1}" hdr hid ps root parent depth_one=""
  [ -f "$src" ] || { printf '{}'; return 0; }
  hdr="$(head -c 262144 "$src" | jq -c 'select(.type=="session") | {id, parentSession}' 2>/dev/null | head -1 || true)"
  [ -n "$hdr" ] || { printf '{}'; return 0; }
  hid="$(jq -r '.id // empty' <<<"$hdr" 2>/dev/null || true)"
  ps="$(jq -r '.parentSession // empty' <<<"$hdr" 2>/dev/null || true)"
  [ -n "$hid" ] || { printf '{}'; return 0; }

  # Root: id after the FINAL _ of the OUTERMOST <ts>_<id> ancestor dir.
  # The prefix must have a timestamp shape (the Rust fold_lineage twin's
  # is_ts_prefix): a *_* bucket dir (my_bucket) is NOT a stem — skip it
  # and keep scanning. A timestamp-shaped dir whose suffix is not a
  # plain token is an unsafe stem: no lineage at all.
  local dir rest comp found="" root_idx=-1 idx=0
  dir="$(dirname -- "$f")"
  # Walk ancestors from the top: split dir into components.
  local IFS='/'
  set -f
  set -- $dir
  set +f
  local -a parts=("$@")
  unset IFS
  local n=${#parts[@]}
  for ((idx=0; idx<n; idx++)); do
    comp="${parts[$idx]}"
    case "$comp" in
      *_*)
        root="${comp##*_}"
        if cap_is_ts_prefix "${comp%"_$root"}" && cap_is_plain_token "$root" && [ -n "${comp%"_$root"}" ] && [ "$root" != "$hid" ]; then
          found=1; root_idx=$idx; break
        elif cap_is_ts_prefix "${comp%"_$root"}" && [ -n "${comp##*_}" ] && [ "${comp%"_${comp##*_}"}" != "$comp" ]; then
          # An own-id stem (id == hid, plain token) is skipped, not a dead
          # end: keep scanning for a deeper root (Rust fold_lineage
          # `continue` on id == header_id).
          if [ "$root" = "$hid" ] && cap_is_plain_token "$root"; then
            continue
          fi
          # unsafe stem: no lineage at all
          printf '{}'; return 0
        fi
        ;;
    esac
  done
  [ -n "$found" ] || { printf '{}'; return 0; }
  # Depth-1 = the file sits directly inside the root stem dir. With the
  # leading-empty IFS=/ split, that is n == root_idx + 1 exactly; a
  # `<= root_idx + 2` test misclassifies depth-2 files as depth-1.
  if [ "$n" -eq $((root_idx + 1)) ]; then depth_one=1; fi

  # Parent: an explicitly read parent header wins; else dir fallback.
  if [ -n "$ps" ]; then
    local ph=""
    [ -f "$ps" ] && ph="$(head -c 262144 "$ps" | jq -r 'select(.type=="session") | .id // empty' 2>/dev/null | head -1 || true)"
    if [ -n "$ph" ]; then
      if [ "$ph" = "$hid" ]; then
        parent=""
      elif cap_is_plain_token "$ph"; then
        parent="$ph"
      else
        parent="$root"
      fi
    else
      parent="$root"
    fi
    # self-parent drops to no parent key
    if [ "$parent" = "$hid" ]; then parent=""; fi
  else
    if [ -n "$depth_one" ]; then
      parent="$root"
    else
      # deeper: sibling <dir>/<Name>.jsonl header id, else root floor
      local sib sph=""
      # Sibling <dir>/<Name>.jsonl: the parent session file lives in the
      # dir AROUND the <Name> dir, named by that dir (brief step 4).
      local pdir
      pdir="$(dirname -- "$f")"
      sib="$(dirname -- "$pdir")/$(basename -- "$pdir").jsonl"
      if [ -f "$sib" ] && [ "$sib" != "$f" ]; then
        sph="$(head -c 262144 "$sib" | jq -r 'select(.type=="session") | .id // empty' 2>/dev/null | head -1 || true)"
      fi
      if [ -n "$sph" ] && [ "$sph" != "$hid" ] && cap_is_plain_token "$sph"; then
        parent="$sph"
      else
        parent="$root"
      fi
    fi
  fi

  if [ -n "$parent" ] && [ -n "$root" ]; then
    jq -nc --arg p "$parent" --arg r "$root" '{parentSessionId: $p, rootSessionId: $r}' 2>/dev/null || printf '{}'
  elif [ -n "$root" ]; then
    jq -nc --arg r "$root" '{rootSessionId: $r}' 2>/dev/null || printf '{}'
  else
    printf '{}'
  fi
}

# cap_origin <src>: print {"originKind":...,"originSessionId":...,"originAt":...},
# where omp made this file out of another session (`/fork`, `/branch`, a rewind
# into a new file, a continuation, a side question); {} for every other file and
# on ANY failure. The twin of `omp_origin` in kb_core::sessions::links, which
# reads these fields back from the adapter-meta row; the shared fixture
# session_link_cases.json pins both. A helper (`task`) and a trigger kb does not
# know are no origin. A file that omp goes on in keeps `branchOf` and `forkedAt`
# of the file before it: they are not about this one.
# shellcheck disable=SC2016 # jq's own variables
CAP_ORIGIN='
  def session_of:
    if type != "string" then empty
    else (split("/") | last // "") as $name
      | (if ($name | endswith(".jsonl")) then ($name[:-6] | split("_") | last // "")
         elif $name == . then $name else empty end)
      | select(test("\\A[A-Za-z0-9][A-Za-z0-9._:-]{0,127}\\z"))
    end;
  select(.type == "session")
  | (if (.continuationOf != null and .continuationOf != false) then "continued"
     elif (.forkTrigger | IN("fork", "rewind", "edit", "retry")) then "way"
     elif (.forkTrigger | IN("btw", "tan")) then "question"
     else empty end) as $kind
  | (first((if $kind == "continued" then .continuationOf else .branchOf end), .parentSession
      | session_of) // empty) as $of
  | select($of != (.id // ""))
  | {originKind: $kind, originSessionId: $of}
    + (.forkedAt | if $kind != "continued" and type == "string" and test("\\A[0-9A-Fa-f]{8}\\z")
       then {originAt: .} else {} end)'
cap_origin() {
  local src="$1" origin at when
  origin="$(head -c 262144 "$src" 2>/dev/null | capt jq -c "$CAP_ORIGIN" 2>/dev/null | head -1 || true)"
  case "$origin" in '{'*) ;; *) printf '{}'; return 0 ;; esac
  at="$(jq -r '.originAt // empty' <<<"$origin" 2>/dev/null || true)"
  if [ -n "$at" ]; then
    # The message by its id AND its time: eight characters alone are not enough
    # to be the same one. A copy that does not have that row says no place.
    when="$(capt grep -a -F "\"$at\"" -- "$src" 2>/dev/null \
      | capt jq -R -r --arg at "$at" 'fromjson? | select(.id? == $at) | .timestamp | strings' 2>/dev/null | head -1 || true)"
    origin="$(jq -c --arg at "$at" --arg when "$when" \
      'if $when == "" then del(.originAt) else .originAt = ($at + "@" + $when) end' <<<"$origin" 2>/dev/null || true)"
  fi
  printf '%s' "${origin:-"{}"}"
}

# cap_header <src>: all that the adapter-meta row says of other sessions.
cap_header() {
  local lineage origin
  lineage="$(cap_lineage "$tpath" "$1" || true)"
  origin="$(cap_origin "$1" || true)"
  jq -nc --argjson l "${lineage:-"{}"}" --argjson o "${origin:-"{}"}" '$l + $o' 2>/dev/null || printf '{}'
}

# Stage ONE subagent sidecar: lenient pre-clean, then the SAME TRANSLATE
# program, into <out>. A sidecar that cannot be translated is dropped (the main
# transcript and the healthy sidecars still land); rc 1 only for a deadline
# kill / TERM, which aborts the pass. CAP_STAGE_FINAL is set when the outcome
# follows from the bytes of the file (translated, empty, or a jq data error =
# exit 5), so it may be cached; a full disk or a missing tool leaves it empty.
CAP_STAGE_FINAL=""
cap_stage_sidecar() { # <src.jsonl> <out-file> <scratch clean file>
  local f="$1" out="$2" subtmp="$3" srcrc
  CAP_STAGE_FINAL=""
  cap_bg capt jq -R -c 'fromjson? // empty' "$f" >"$subtmp" 2>/dev/null
  srcrc=$?
  if [ "$srcrc" -ne 0 ]; then
    cap_fatal_rc "$srcrc" && return 1
    rm -f "$subtmp" "$out"; return 0
  fi
  cap_bg capt jq -c -s --arg file "$f" "$TRANSLATE" "$subtmp" >"$out" 2>/dev/null
  srcrc=$?
  if [ "$srcrc" -ne 0 ]; then
    cap_fatal_rc "$srcrc" && return 1
    [ "$srcrc" -eq 5 ] && CAP_STAGE_FINAL=1
    rm -f "$subtmp" "$out"; return 0
  fi
  CAP_STAGE_FINAL=1
  rm -f "$subtmp"
  [ -s "$out" ] || rm -f "$out"
  return 0
}

# --- segmented capture (v0.46 SEG-PR2) ---------------------------------------
# One pass, under the per-session lock, over the plan `kb sessions segment-plan`
# computes for the session file:
#   * the plan is ONLY a set of cut points; what has been LANDED is this
#     script's own table (<lock-base>.seg: idx, part id, input key), committed
#     tmp+rename after every part that landed with rc 0, so a SIGKILL anywhere
#     loses at most the part in flight and the next pass resumes from the table.
#     (The planner's own divergence/orphan fields are not trusted for this: the
#     planner persists its new plan when it reports them, so a crash right after
#     would lose them. Comparing the plan against the table is crash-proof.)
#   * the LIVE TAIL (the last part) lands first, so the session is searchable at
#     once; then up to KB_CAPTURE_SEG_FREEZE_PER_PASS (4) FROZEN parts, oldest
#     first. A frozen part is converted once and landed once; its key is
#     (first id, last id, entry count, its sidecars), so it is revisited only
#     when the chain behind it changed or one of ITS subagent sidecars did.
#   * a part that converted but did not land (rc 1 = spooled, rc 2 = lost) keeps
#     its converted files under <lock-base>.parts/NN/ and the retry lands them
#     without converting again; landed is recorded only on rc 0.
#   * a rewind or /clear behind a frozen boundary re-lands the changed parts in
#     place (same ids) and drops the parts the chain no longer reaches through
#     `kb sessions drop-part` (the daemon's own delete cascade does the rest;
#     this script never removes a corpus file).
#   * more work than one pass may do sets CAP_MORE and capture_one runs another
#     pass; nothing is recorded as done until every part is landed.
CAP_MORE=""
CAP_SC_NEW=0       # sidecars translated THIS pass (progress that survives a deadline kill)
CAP_PART_NEW=0     # ... and by the part being converted now
CAP_STAGE_LIMIT=0  # $SECONDS mark after which no further sidecar is started
CAP_SEG_SINGLE=""
CAP_SEG_PROBED=""
CAP_SEG_WARNED=""
CAP_SEG_P1=""
CAP_SEG_PN=""
CAP_SEG_VER="$CAP_VERSION+seg1"
CAP_SEG_KEEP=() # (--keep-left) when this kb's planner knows it

# KB_CAPTURE_TRACE=<file>: one line per conversion / landing (the tests count
# them: a frozen part must be converted exactly once).
cap_trace() {
  [ -n "${KB_CAPTURE_TRACE:-}" ] && printf '%s\n' "$*" >>"$KB_CAPTURE_TRACE" 2>/dev/null
  return 0
}

cap_seg_flag() {
  case "${KB_CAPTURE_SEGMENTS:-}" in
    1 | on | true | yes) return 0 ;;
    0 | off | false | no) return 1 ;;
  esac
  [ -e "${XDG_CONFIG_HOME:-${HOME:-/nonexistent}/.config}/kb/capture-segments" ]
}

cap_seg_warn() {
  [ -n "$CAP_SEG_WARNED" ] && return 0
  CAP_SEG_WARNED=1
  echo "kb-capture-omp.sh: segmented capture is enabled but $* - using the single-capture path" >&2
  return 0
}

# The two per-part programs are DERIVED from TRANSLATE: three exact-text
# substitutions, each verified to apply, so a later edit of TRANSLATE that
# breaks one fails closed (single-capture path + one warning) instead of
# drifting.
#   $dmodel   -> the planner's per-part value (stable under appends)
#   $sid      -> the part id (parts k>=2 only; part 1 keeps the header id)
#   adapter-meta gains $segmeta ({segmentOf, segmentIdx, rawSessionId})
#   $exit     -> only the live tail emits the [session-exit] marker
cap_seg_build_programs() {
  local t="$TRANSLATE" a b c d ra rb rc rd
  shopt -u patsub_replacement 2>/dev/null
  a='(if ($hdr.id // "") != "" then $hdr.id else ($es[0].id // "unknown") end) as $sid |'
  b='($live | map(select(.type == "model_change") | .model) | last // "omp") as $dmodel |'
  c='+ (if $ttitle != "" then {aiTitle: $ttitle} else {} end)
   + ($ARGS.named.lineage // {})),'
  d='($live | map(select(.type == "custom" and .customType == "session_exit")) | last) as $exit |'
  # Legacy emits ONE [session-exit], for the session's LAST exit, at the very
  # end: only the live tail may emit it (falling back to the last exit found
  # in the earlier parts, $xexit), never a frozen part.
  rd='(if $emitexit then ((($live | map(select(.type == "custom" and .customType == "session_exit")) | last) // $xexit)) else null end) as $exit |'
  ra='($psid) as $sid |'
  rb='($pdmodel) as $dmodel |'
  rc='+ (if $ttitle != "" then {aiTitle: $ttitle} else {} end)
   + ($ARGS.named.lineage // {}) + $segmeta),'
  case "$t" in *"$a"*) ;; *) return 1 ;; esac
  case "$t" in *"$b"*) ;; *) return 1 ;; esac
  case "$t" in *"$c"*) ;; *) return 1 ;; esac
  case "$t" in *"$d"*) ;; *) return 1 ;; esac
  t="${t/"$d"/$rd}"
  CAP_SEG_P1="${t/"$b"/$rb}"
  t="$CAP_SEG_P1"
  t="${t/"$a"/$ra}"
  t="${t/"$c"/$rc}"
  CAP_SEG_PN="$t"
  return 0
}

# Is segmented capture on AND usable? Probed once per run.
cap_seg_ready() {
  cap_seg_flag || return 1
  if [ -n "$CAP_SEG_PROBED" ]; then [ "$CAP_SEG_PROBED" = 1 ]; return; fi
  CAP_SEG_PROBED=0
  if ! declare -F hook_spool_count_group >/dev/null 2>&1 || ! declare -F hook_kb_in_path >/dev/null 2>&1; then
    cap_seg_warn "kb-hook-lib.sh lacks the segmented-capture helpers"; return 1
  fi
  hook_kb_in_path || { cap_seg_warn "kb is not on PATH"; return 1; }
  cap_run_init
  local help="${CAP_RUN:+$CAP_RUN/plan.help}"
  cap_bg capt kb sessions segment-plan --help >"${help:-/dev/null}" 2>/dev/null \
    || { cap_seg_warn "this kb has no 'sessions segment-plan'"; return 1; }
  # A kb from before --keep-left plans the live chain alone: the messages of a
  # left branch are then not in the parts, as before.
  if [ -n "$help" ] && grep -q -- '--keep-left' "$help"; then
    CAP_SEG_KEEP=(--keep-left)
    CAP_SEG_VER="$CAP_SEG_VER+left1"
  fi
  cap_seg_build_programs || { cap_seg_warn "the translator no longer matches the segment programs"; return 1; }
  CAP_SEG_PROBED=1
  return 0
}

# The landed table: idx <TAB> part id <TAB> key.
cap_tab_get() { awk -F'\t' -v i="$2" '$1 == i { print $3; exit }' "$1" 2>/dev/null; }
cap_tab_pid() { awk -F'\t' -v i="$2" '$1 == i { print $2; exit }' "$1" 2>/dev/null; }
cap_tab_idxs() { awk -F'\t' '{ print $1 }' "$1" 2>/dev/null; }
cap_tab_set() { # <file> <idx> <part id> <key>
  local tmp="$1.tmp.$$"
  { awk -F'\t' -v i="$2" '$1 != i' "$1" 2>/dev/null; printf '%s\t%s\t%s\n' "$2" "$3" "$4"; } \
    | LC_ALL=C sort -t "$(printf '\t')" -n -k1,1 >"$tmp" 2>/dev/null \
    && mv -f "$tmp" "$1" 2>/dev/null
}
cap_tab_del() { # <file> <idx>
  local tmp="$1.tmp.$$"
  # No table: the redirect below would create an empty <file>.tmp that stays.
  [ -f "$1" ] || return 0
  awk -F'\t' -v i="$2" '$1 != i' "$1" >"$tmp" 2>/dev/null && mv -f "$tmp" "$1" 2>/dev/null
  [ -s "$1" ] || rm -f "$1"
  return 0
}

# Raw-byte target per part: halved (and persisted) when a translated part came
# out over the size cap; else KB_CAPTURE_SEGMENT_BYTES; else 16 MiB.
cap_seg_target() {
  local t
  t="$(cat "$1.target" 2>/dev/null)"
  case "$t" in '' | *[!0-9]*) t="${KB_CAPTURE_SEGMENT_BYTES:-}" ;; esac
  case "$t" in '' | *[!0-9]* | 0) t=16777216 ;; esac
  printf '%s' "$t"
}

# ISO timestamp of the source line starting at byte offset $2 of $1 (empty when
# it carries none). Reads one line, never the file.
cap_iso_at() {
  capt tail -c +"$(($2 + 1))" -- "$1" 2>/dev/null | capt head -n 1 \
    | capt jq -r '(.timestamp // (.message.timestamp | if type == "number" then (. / 1000 | todate) else empty end)) // empty' 2>/dev/null
}
# Same, run as a tracked background job - NOT inside $(...), which would defer
# a TERM behind a cold read; the answer is left in CAP_ISO.
CAP_ISO=""
cap_iso_bg() {
  CAP_ISO=""
  if [ -z "${CAP_RUN:-}" ]; then CAP_ISO="$(cap_iso_at "$@")"; return 0; fi
  cap_bg cap_iso_at "$@" >"$CAP_RUN/iso.out"
  read -r CAP_ISO <"$CAP_RUN/iso.out" 2>/dev/null || true
  rm -f "$CAP_RUN/iso.out"
  return 0
}
cap_epoch_of() { [ -n "$1" ] && date -u -d "$1" +%s 2>/dev/null; }

# A part id for index $2 of raw id $1: part 1 is the bare id.
cap_part_id() { if [ "$2" -le 1 ]; then printf '%s' "$1"; else printf '%s-p%02d' "$1" "$2"; fi; }
# The raw id a part id belongs to (strips one trailing -p<digits>).
cap_part_raw() { if [[ "$1" =~ ^(.+)-p[0-9]+$ ]]; then printf '%s' "${BASH_REMATCH[1]}"; else printf '%s' "$1"; fi; }

# The session_exit candidates in bytes [$2, $3) of $1, one compact JSON object
# per line. Every external stage is capped by the pass deadline (capt) and the
# pipeline runs under cap_bg, so a TERM is not deferred behind a cold read.
cap_exit_scan() { # <src> <from> <to>
  capt tail -c +"$(($2 + 1))" -- "$1" 2>/dev/null | capt head -c "$(($3 - $2))" \
    | capt grep -a -E '"customType": ?"session_exit"' \
    | capt jq -c 'select(.type == "custom" and .customType == "session_exit" and (.id | type) == "string")' 2>/dev/null
}

# The session_exit of the RESOLVED chain that legacy would carry, among the
# bytes BEFORE offset $2 of $1 (the live tail's start), as one JSON line (empty
# when none). Legacy reads only $live - the leaf chain after the last
# reset_boundary - so a raw `last exit in the file` is wrong for an exit on an
# abandoned branch or at/before a /clear. Candidates (every exit seen, newest
# 64) are cached incrementally in `<base>.exits` (scanned offset, then one
# candidate per line; a shrunk source rescans from 0); chain membership and
# order come from the planner (`--print-chain`, only when a candidate exists).
# Needs $plan/$target/$tpath from the caller. rc 0 ok, 1 failed (the part must
# not be converted with a guessed marker).
cap_seg_last_exit() { # <tpath> <upto> <base>
  local src="$1" upto="$2" cf="$3.exits" off=0 cached
  local cand="$CAP_RUN/exit.cand" new="$CAP_RUN/exit.new" chain="$CAP_RUN/exit.chain" want last src_rc
  : >"$cand"
  cached="$(head -n 1 "$cf" 2>/dev/null)"
  case "$cached" in '' | *[!0-9]*) ;; *) off="$cached"; tail -n +2 "$cf" >"$cand" 2>/dev/null ;; esac
  if [ "$off" -gt "$upto" ]; then off=0; : >"$cand"; fi
  if [ "$off" -lt "$upto" ]; then
    cap_bg cap_exit_scan "$src" "$off" "$upto" >"$new"
    local sts=$?
    cap_fatal_rc "$sts" && return 1
    cat "$new" >>"$cand" 2>/dev/null
    rm -f "$new"
    tail -n 64 "$cand" >"$cand.t" 2>/dev/null && mv -f "$cand.t" "$cand"
    { printf '%s\n' "$upto"; cat "$cand"; } >"$cf.$$" 2>/dev/null && mv -f "$cf.$$" "$cf" 2>/dev/null
  fi
  [ -s "$cand" ] || return 0
  cap_bg capt kb sessions segment-plan --source "$src" --state "$plan" --target-bytes "$target" \
    --adapter-ver "$CAP_SEG_VER" "${CAP_SEG_KEEP[@]+"${CAP_SEG_KEEP[@]}"}" --print-chain --no-write >"$chain" 2>/dev/null
  src_rc=$?
  if [ "$src_rc" -ne 0 ]; then rm -f "$chain" "$cand"; return 1; fi
  want="$CAP_RUN/exit.want"
  jq -r '.id' "$cand" >"$want" 2>/dev/null
  last="$(jq -r '.chain_ids[]?' "$chain" 2>/dev/null \
    | awk 'NR == FNR { w[$0] = 1; next } ($0 in w) { l = $0 } END { print l }' "$want" -)"
  rm -f "$chain" "$want"
  [ -n "$last" ] || { rm -f "$cand"; return 0; }
  jq -c --arg id "$last" 'select(.id == $id)' "$cand" 2>/dev/null | tail -n 1
  rm -f "$cand"
  return 0
}

# Room in the private spool for one more parked part of this session?
cap_seg_spool_room() { # <raw id> <part id>
  local dir cap="${KB_CAPTURE_SEG_SPOOL_MAX:-8}"
  dir="$(hook_spool_dir)" || return 0
  [ -f "$dir/$(hook_spool_key "$2").jsonl" ] && return 0 # already parked: overwrites in place
  [ "$(hook_spool_count_group "$1")" -lt "$cap" ]
}

# --- sidecar placement + the per-sidecar translation cache (v0.48 SEG-PERF) ---
# (The unsegmented path uses the same translation cache: cap_sc_index.)
# The first timestamp of every sidecar is read ONCE (per path/size/mtime/inode)
# into <lock-base>.sc.tsv. A real omp sidecar starts with the fixed-width TITLE
# SLOT ({"type":"title", ..., "updatedAt"} - no "timestamp"), then the session
# header (line 2, "timestamp"), so the first THREE lines are read: the first
# "timestamp" (header; else a message's), else the slot's "updatedAt". The
# placement rule is the old one: the last part that starts strictly before it
# (a tie goes to the earlier part). A sidecar with no readable timestamp is
# placed by its mtime (the subagent's END time - closer than the tail); only
# a file that cannot even be stat'ed goes to the tail, and it is counted.
CAP_SC_AWK='
function iso2epoch(s,  y, m, d, H, M, S, r, off, sg, oh, om, era, yoe, doy, doe) {
  if (s !~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9][T ][0-9][0-9]:[0-9][0-9]:[0-9][0-9]/) return ""
  y = substr(s, 1, 4) + 0; m = substr(s, 6, 2) + 0; d = substr(s, 9, 2) + 0
  H = substr(s, 12, 2) + 0; M = substr(s, 15, 2) + 0; S = substr(s, 18, 2) + 0
  if (m < 1 || m > 12 || d < 1 || d > 31) return ""
  r = substr(s, 20); off = 0
  sub(/^\.[0-9]+/, "", r)
  if (r ~ /^[+-][0-9][0-9]:?[0-9][0-9]$/) {
    sg = (substr(r, 1, 1) == "-") ? -1 : 1
    oh = substr(r, 2, 2) + 0
    om = (index(r, ":") > 0) ? substr(r, 5, 2) + 0 : substr(r, 4, 2) + 0
    off = sg * (oh * 3600 + om * 60)
  }
  if (m <= 2) y--
  era = int(y / 400); yoe = y - era * 400
  doy = int((153 * (m + ((m > 2) ? -3 : 9)) + 2) / 5) + d - 1
  doe = yoe * 365 + int(yoe / 4) - int(yoe / 100) + doy
  return (era * 146097 + doe - 719468) * 86400 + H * 3600 + M * 60 + S - off
}
function firstts(p,  n, line, ts, up, ms, v) {
  ts = ""; up = ""; ms = ""; n = 0
  while (n < 3 && (getline line < p) > 0) {
    n++
    if (ts == "" && match(line, /"timestamp": ?"[^"]*"/)) {
      v = substr(line, RSTART, RLENGTH); sub(/^"timestamp": ?"/, "", v); sub(/"$/, "", v); ts = iso2epoch(v)
    }
    if (up == "" && match(line, /"updatedAt": ?"[^"]*"/)) {
      v = substr(line, RSTART, RLENGTH); sub(/^"updatedAt": ?"/, "", v); sub(/"$/, "", v); up = iso2epoch(v)
    }
    if (ms == "" && match(line, /"timestamp": ?[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]+/)) {
      v = substr(line, RSTART, RLENGTH); sub(/^"timestamp": ?/, "", v); ms = int(v / 1000)
    }
  }
  close(p)
  if (ts != "") return ts
  if (up != "") return up
  return ms
}
BEGIN {
  FS = "\t"
  m = split(eps, E, " ")
  for (q = 1; q <= m; q++) { split(E[q], kv, ":"); EP[kv[1] + 0] = kv[2] + 0 }
  while ((getline ln < cache) > 0) { split(ln, f, "\t"); csig[f[1]] = f[2] "|" f[3] "|" f[4]; cts[f[1]] = f[5] }
  close(cache)
  nts = 0; nmt = 0; nun = 0; tot = 0
}
{
  p = $1; sig = $2 "|" $3 "|" $4; tot++
  if ((p in csig) && csig[p] == sig) ts = cts[p]; else ts = firstts(p)
  s = ""; src = "none"
  if (ts != "") { s = ts + 0; src = "ts"; nts++ }
  else if (int($3) > 0) { s = int($3); src = "mtime"; nmt++ }
  else nun++
  i = 1
  if (src == "none") i = nparts
  else for (j = 2; j <= nparts; j++) if ((j in EP) && EP[j] < s) i = j
  print i "\t" p "\t" $2 "\t" $3 "\t" $4 "\t" src > asg
  print p "\t" $2 "\t" $3 "\t" $4 "\t" ts > newcache
}
END { printf "total=%d ts=%d mtime=%d unplaced=%d\n", tot, nts, nmt, nun }
'

# <sdir> <lock-base> <n parts>: writes $CAP_RUN/sc.asg (part, path, size, mtime,
# inode, source) + refreshes <base>.sc.tsv; prints the counters. Runs under
# cap_bg (one find + one awk: no fork per sidecar).
cap_sc_compute() {
  local sdir="$1" base="$2" nn="$3" j eps=""
  for ((j = 2; j <= nn; j++)); do [ -n "${EP[$j]:-}" ] && eps="$eps $j:${EP[$j]}"; done
  : >"$CAP_RUN/sc.asg"; : >"$CAP_RUN/sc.newtab"
  capt find "$sdir" -maxdepth 1 -type f -name '*.jsonl' -printf '%p\t%s\t%T@\t%i\n' 2>/dev/null \
    | LC_ALL=C sort \
    | capt awk -v eps="$eps" -v nparts="$nn" -v cache="$base.sc.tsv" -v asg="$CAP_RUN/sc.asg" \
      -v newcache="$CAP_RUN/sc.newtab" "$CAP_SC_AWK"
}

# Fill SCF[part] (newline-separated paths), SCL[part] (their stat lines), SAFE[path]
# and SCK[path] (the cache key: inode.size.mtime) for the sidecars of $sdir.
# Caller's arrays (dynamic scope): EP SCF SCL SAFE SCK KEYS. rc 1 = fatal.
cap_seg_assign_sidecars() { # <sdir> <lock-base> <n parts>
  local sdir="$1" base="$2" nn="$3" line i path size mt ino src b safe counts
  cap_bg cap_sc_compute "$sdir" "$base" "$nn" >"$CAP_RUN/sc.counts"
  cap_fatal_rc "$?" && return 1
  counts="$(cat "$CAP_RUN/sc.counts" 2>/dev/null)"
  [ -s "$CAP_RUN/sc.newtab" ] && mv -f "$CAP_RUN/sc.newtab" "$base.sc.tsv" 2>/dev/null
  while IFS=$'\t' read -r i path size mt ino src; do
    [ -n "$path" ] || continue
    SCF[$i]+="$path"$'\n'
    SCL[$i]+="$path $size $mt $ino"$'\n'
    SCK[$path]="$ino.$size.$mt.$CAP_TV"
    b="$(basename "$path" .jsonl)"
    if [[ "$b" =~ ^[A-Za-z0-9-]{1,80}$ ]]; then safe="$b"; else safe="$(hook_agent_safe_name "$b" "$sdir")" || safe=""; fi
    [ -n "$safe" ] && SAFE[$path]="$safe"
  done <"$CAP_RUN/sc.asg"
  for i in "${!SCL[@]}"; do
    KEYS[$i]="${KEYS[$i]}|s:$(printf '%s' "${SCL[$i]}" | cksum | cut -d' ' -f1)-${#SCL[$i]}"
  done
  cap_trace "sidecars $counts"
  local tot nm nu
  tot="${counts#total=}"; tot="${tot%% *}"
  nm="${counts#*mtime=}"; nm="${nm%% *}"
  nu="${counts#*unplaced=}"
  case "$tot$nm$nu" in *[!0-9]*) return 0 ;; esac
  if [ $((nm + nu)) -gt 20 ] && [ $(((nm + nu) * 4)) -gt "$tot" ]; then
    echo "kb-capture-omp.sh: $((nm + nu)) of $tot subagent sidecars of $rawsid have no readable timestamp (placed by mtime / the tail) - the omp file format may have changed" >&2
  fi
  return 0
}

# The translator half of a cache key: everything besides the file itself that
# the translated bytes depend on (the program and the job id it stamps).
cap_sc_tv() { printf '%s' "$CAP_VERSION$TRANSLATE${KB_JOB_ULID:-}" | cksum | cut -d' ' -f1; }

# Open a translation cache dir for this pass; rc 1 = not usable. The touch marks
# it as in use: cap_sc_expire goes by the age of the directory, and a pass that
# finds everything cached writes nothing into it.
cap_sc_open() { # <cache dir>
  [ -d "$1" ] || { mkdir -p "$1" && chmod 700 "$1"; } 2>/dev/null || return 1
  touch -- "$1" 2>/dev/null
  [ -w "$1" ]
}

# The cache for the UNSEGMENTED path, which has no part assignment to fill it:
# one find gives every sidecar its key. Fills the caller's SCK/SAFE and prunes
# stale entries. rc 1 = no usable cache (the caller translates directly). A file
# find does not list (a symlink, an odd name) gets no key and is not cached.
cap_sc_index() { # <sdir> <cache dir>
  local sdir="$1" dir="$2" lst="$CAP_RUN/sc.lst" k path b safe
  [ -n "$CAP_RUN" ] || return 1
  CAP_TV="$(cap_sc_tv)"
  [ -n "$CAP_TV" ] || return 1
  cap_bg capt find "$sdir" -maxdepth 1 -type f -name '*.jsonl' -printf '%i.%s.%T@\t%p\n' 2>/dev/null >"$lst"
  cap_fatal_rc "$?" && return 1
  [ -s "$lst" ] || return 1
  while IFS=$'\t' read -r k path; do
    [ -n "$path" ] || continue
    b="${path##*/}"; b="${b%.jsonl}"
    if [[ "$b" =~ ^[A-Za-z0-9-]{1,80}$ ]]; then safe="$b"; else safe="$(hook_agent_safe_name "$b" "$sdir")" || continue; fi
    SCK[$path]="$k.$CAP_TV"
    SAFE[$path]="$safe"
  done <"$lst"
  rm -f "$lst"
  [ "${#SAFE[@]}" -gt 0 ] || return 1
  cap_sc_open "$dir" || return 1
  cap_sc_prune "$dir"
}

# Remove the translation caches no capture has used for 14 days (a session that
# comes back translates its sidecars again). Only directories named like a cache
# directly inside the lock dir, never <own>, and never one whose session is
# being captured now: the cache is renamed away under that session's lock (held
# for the rename only) and deleted afterwards. A `.gone.` directory is what a
# killed earlier run left behind.
CAP_SC_MAX_AGE_MIN=20160
cap_sc_expire() { # <lock dir> <own cache dir name>
  local ldir="$1" own="$2" name p gone
  while IFS= read -r name; do
    [[ "$name" =~ ^[0-9a-f]{24}\.sc(\.gone\.[0-9]+)?$ ]] || continue
    [ "$name" != "$own" ] || continue
    p="${ldir:?}/$name"
    if [ "${name##*.}" = sc ]; then
      gone="$p.gone.$$"
      (
        flock -n 8 || exit 1
        # Aged when listed, but a capture may have used it since.
        [ -n "$(find "$p" -maxdepth 0 -type d -mmin +"$CAP_SC_MAX_AGE_MIN" 2>/dev/null)" ] || exit 1
        mv -T -- "$p" "$gone"
      ) 2>/dev/null 8>"${p%.sc}.lock" || continue
      p="$gone"
    fi
    rm -rf -- "$p" 2>/dev/null
  done < <(find "${ldir:?}/" -mindepth 1 -maxdepth 1 -type d -name '*.sc*' -mmin +"$CAP_SC_MAX_AGE_MIN" -printf '%f\n' 2>/dev/null)
  return 0
}

# Drop cache entries whose sidecar is gone or changed (keeps only the current key
# of each safe name). Caller's SAFE/SCK; $1 = cache dir.
cap_sc_prune() {
  local scdir="$1" f keep="$CAP_RUN/sc.keep" p
  [ -d "$scdir" ] || return 0
  : >"$keep"
  for p in "${!SAFE[@]}"; do printf '%s\n' "${SAFE[$p]}.${SCK[$p]}" >>"$keep"; done
  while IFS= read -r f; do
    [ -n "$f" ] && rm -f -- "${scdir:?}/$f"
  done < <(find "$scdir" -maxdepth 1 -type f -printf '%f\n' 2>/dev/null \
    | awk 'NR == FNR { k[$0] = 1; next } { n = $0; sub(/\.jsonl$/, "", n); sub(/\.none$/, "", n); if (!(n in k)) print $0 }' "$keep" -)
  return 0
}

# Cached file -> <dest>. A copy that fails half way must not be captured.
cap_sc_put() { # <cached file> <dest>
  ln -f "$1" "$2" 2>/dev/null || cp -f "$1" "$2" 2>/dev/null || rm -f -- "$2"
  return 0
}

# Stage ONE sidecar into <dest>: from the translation cache when its
# (inode, size, mtime) entry exists - an unchanged sidecar is never translated
# twice, whatever else about its part changed - else translate it now and keep
# the result. rc 0 ok (or dropped as untranslatable: remembered by a `.none`
# marker), 1 deadline kill / TERM, 6 out of time (progress is cached; the first
# sidecar of a part always translates, so a squeezed deadline still advances).
# rc 0 with neither <dest> nor a `.none` marker = the cache could not serve it.
cap_sc_stage() { # <src> <safe> <dest>
  local f="$1" safe="$2" dest="$3" c rc
  c="${scdir:?}/$safe.${SCK[$f]}"
  if [ -s "$c.jsonl" ]; then cap_sc_put "$c.jsonl" "$dest"; return 0; fi
  [ -e "$c.none" ] && return 0
  if [ "$SECONDS" -ge "$CAP_STAGE_LIMIT" ] && [ "$CAP_PART_NEW" -gt 0 ]; then return 6; fi
  rm -f -- "$scdir/$safe".*.jsonl "$scdir/$safe".*.none 2>/dev/null
  cap_trace "translate sidecar=$safe"
  rc=0
  cap_stage_sidecar "$f" "$c.tmp.$$" "$CAP_RUN/sub.clean.jsonl" || rc=$?
  if [ "$rc" -ne 0 ]; then rm -f -- "$c.tmp.$$"; return 1; fi
  if [ -s "$c.tmp.$$" ]; then
    mv -f "$c.tmp.$$" "$c.jsonl" 2>/dev/null || { rm -f -- "$c.tmp.$$"; return 0; }
    cap_sc_put "$c.jsonl" "$dest"
  else
    rm -f -- "$c.tmp.$$"
    # A failure that may pass (a full disk) is not remembered as untranslatable.
    [ -n "$CAP_STAGE_FINAL" ] || return 0
    : >"$c.none"
  fi
  # Counted only when remembered: the count is what allows another pass.
  CAP_SC_NEW=$((CAP_SC_NEW + 1)); CAP_PART_NEW=$((CAP_PART_NEW + 1))
  return 0
}

# Convert part $1 into <lock-base>.parts/NN/ (transcript.jsonl, the part's own
# sidecars under <part id>/subagents/, and `key` written LAST - a directory
# without it is a torn conversion and is redone). Arrays/vars are the caller's
# (bash dynamic scope). rc 0 ok, 1 failed/fatal, 5 translated part over the
# size cap (the target was halved, the pass must re-plan).
cap_seg_convert() {
  local k="$1" pid="${PIDS[$1]}" d raw tmp trc erc edited snapsid dm segj lin
  lin="$(cap_header "$CAP_SRC" || true)"
  [ -n "$lin" ] || lin='{}'
  d="${pdir:?}/$(printf '%02d' "$k")"
  raw="$CAP_RUN/part.raw"
  tmp="$d/transcript.jsonl.tmp"
  rm -rf -- "${d:?}"
  mkdir -p "$d" 2>/dev/null || return 1
  cap_bg capt kb sessions segment-plan --source "$CAP_SRC" --state "$plan" --target-bytes "$target" \
    --adapter-ver "$CAP_SEG_VER" "${CAP_SEG_KEEP[@]+"${CAP_SEG_KEEP[@]}"}" --emit "$k" --no-write >"$raw" 2>/dev/null
  trc=$?
  if [ "$trc" -ne 0 ] || [ ! -s "$raw" ]; then rm -rf -- "${d:?}"; rm -f "$raw"; return 1; fi
  cap_bg cap_edited_set "$raw" >"$CAP_RUN/edited.json"
  erc=$?
  if cap_fatal_rc "$erc"; then rm -rf -- "${d:?}"; rm -f "$raw"; return 1; fi
  edited=""
  [ "$erc" -eq 0 ] && edited="$(cat "$CAP_RUN/edited.json" 2>/dev/null)"
  [ -n "$edited" ] || edited='[]'
  dm="${DMS[$k]}"
  local emitexit=false xexit=null
  if [ "$k" -eq "$n" ]; then
    emitexit=true
    # A tracked background job with its answer in a file - NEVER $(...): bash
    # defers a trapped TERM until a command substitution returns, and the exit
    # scan + planner chain walk can be slow on a cold multi-GB source.
    cap_bg cap_seg_last_exit "$CAP_SRC" "${STARTS[$n]}" "$base" >"$CAP_RUN/xexit.out"
    erc=$?
    if [ "$erc" -ne 0 ]; then rm -rf -- "${d:?}"; rm -f "$raw" "$CAP_RUN/xexit.out"; return 1; fi
    xexit="$(cat "$CAP_RUN/xexit.out" 2>/dev/null)"
    rm -f "$CAP_RUN/xexit.out"
    [ -n "$xexit" ] || xexit=null
  fi
  cap_trace "convert part=$k state=${STATES[$k]}"
  if [ "$k" -le 1 ]; then
    snapsid="$sid"
    cap_bg capt jq -c -s --arg file "$tpath" --argjson lineage "$lin" --argjson pdmodel "$dm" \
      --argjson emitexit "$emitexit" --argjson xexit "$xexit" "$CAP_SEG_P1" "$raw" >"$tmp" 2>/dev/null
  else
    snapsid="$pid"
    segj="$(jq -n -c --arg of "$rawsid" --argjson idx "$k" '{segmentOf: $of, segmentIdx: $idx, rawSessionId: $of}')"
    cap_bg capt jq -c -s --arg file "$tpath" --argjson lineage "$lin" --arg psid "$pid" --argjson pdmodel "$dm" \
      --argjson segmeta "$segj" \
      --argjson emitexit "$emitexit" --argjson xexit "$xexit" "$CAP_SEG_PN" "$raw" >"$tmp" 2>/dev/null
  fi
  trc=$?
  rm -f "$raw"
  if cap_fatal_rc "$trc" || [ ! -s "$tmp" ]; then rm -rf -- "${d:?}"; return 1; fi
  # Subagent sidecars assigned to THIS part (translation cache: cap_sc_stage).
  if [ -n "${SCF[$k]:-}" ]; then
    local f safe so="$d/$pid/subagents" scrc
    mkdir -p "$so" 2>/dev/null
    while IFS= read -r f; do
      [ -f "$f" ] || continue
      safe="${SAFE[$f]:-}"
      [ -n "$safe" ] || continue
      cap_sc_stage "$f" "$safe" "$so/agent-$safe.jsonl"
      scrc=$?
      if [ "$scrc" -eq 0 ] && [ ! -e "$so/agent-$safe.jsonl" ] && [ ! -e "$scdir/$safe.${SCK[$f]}.none" ]; then
        # The cache could not be written or read: translate it directly. A part
        # lands once, so what is missing from it now stays missing.
        cap_stage_sidecar "$f" "$so/agent-$safe.jsonl" "$CAP_RUN/sub.clean.jsonl"
        scrc=$?
      fi
      if [ "$scrc" -ne 0 ]; then rm -rf -- "${d:?}"; return "$scrc"; fi
    done <<<"${SCF[$k]}"
  fi
  cap_bg capt jq -n -c --arg sid "$snapsid" --argjson edited "$edited" \
    'select(($edited | length) > 0) |
     {sessionId: $sid, type: "file-history-snapshot",
      snapshot: {trackedFileBackups: ($edited | map({key: ., value: {}}) | from_entries)}}' \
    >>"$tmp" 2>/dev/null
  if cap_fatal_rc "$?"; then rm -rf -- "${d:?}"; return 1; fi
  mv -f "$tmp" "$d/transcript.jsonl"
  # Size safety: a translated part over the cap is never truncated and never
  # landed oversized - the raw target halves (per session: the planner has one
  # target) and the next pass re-plans.
  local sz maxp="${KB_CAPTURE_SEG_MAX_PART_BYTES:-41943040}" nt
  sz="$(stat -c %s -- "$d/transcript.jsonl" 2>/dev/null || echo 0)"
  if [ "$sz" -gt "$maxp" ]; then
    rm -rf -- "${d:?}"
    nt=$((target / 2))
    if [ "$nt" -lt "${KB_CAPTURE_SEG_MIN_TARGET:-65536}" ]; then
      echo "kb-capture-omp.sh: part $k of $rawsid translates to $sz bytes and the target cannot shrink further - not captured" >&2
      return 1
    fi
    printf '%s\n' "$nt" >"$base.target" 2>/dev/null
    cap_trace "halve target=$nt"
    CAP_MORE=1
    return 5
  fi
  printf '%s\n' "${KEYS[$k]}" >"$d/key"
  return 0
}

# Convert (unless a cached conversion for this exact key exists) and land part
# $1. rc 0 landed (recorded), 1 failed - the converted files stay for the
# retry, 3 no spool room, 4 out of time, 5 target halved.
cap_seg_do_part() {
  local k="$1" pid="${PIDS[$1]}" d stamp iso rc=0 crc
  d="${pdir:?}/$(printf '%02d' "$k")"
  if [ $((CAP_HARD - SECONDS)) -le 15 ]; then
    echo "kb-capture-omp.sh: under 15 s of the pass deadline left - part $k of ${rawsid:-the session} waits for the next pass" >&2
    return 4
  fi
  if [ "$(cat "$d/key" 2>/dev/null)" != "${KEYS[$k]}" ] || [ ! -s "$d/transcript.jsonl" ]; then
    # No sidecar is STARTED after this mark: the landing needs its own time
    # (KB_CAPTURE_SEG_LAND_RESERVE_SECS; default a quarter of the pass deadline,
    # 8..25 s). While frozen parts still wait,
    # the tail is held to half of what is left (the rest is theirs), so an
    # expensive tail cannot starve the catch-up; its translated sidecars are
    # cached, so the next pass resumes instead of redoing them.
    local res="${KB_CAPTURE_SEG_LAND_RESERVE_SECS:-}"
    if [ -z "$res" ]; then res=$((CAP_HARD / 4)); [ "$res" -lt 8 ] && res=8; [ "$res" -gt 25 ] && res=25; fi
    local lim=$((CAP_HARD - res))
    if [ "$k" -eq "$n" ] && [ "${FROZEN_PENDING:-0}" -gt 0 ] && [ -z "${FREEZE_FIRST:-}" ]; then
      lim=$((SECONDS + (lim - SECONDS) / 2))
    fi
    CAP_STAGE_LIMIT="$lim"
    CAP_PART_NEW=0
    cap_seg_convert "$k"
    crc=$?
    [ "$crc" -eq 0 ] || return "$crc"
  fi
  if ! cap_seg_spool_room "$rawsid" "$pid"; then
    echo "kb-capture-omp.sh: ${KB_CAPTURE_SEG_SPOOL_MAX:-8} parts of $rawsid are already parked in the spool - not landing part $k yet" >&2
    return 3
  fi
  if [ "$k" -le 1 ]; then
    stamp="$cts"
  else
    cap_iso_bg "$CAP_SRC" "${STARTS[$k]}"
    iso="$CAP_ISO"
    stamp="$(date -u -d "$iso" +%Y%m%dT%H%M%SZ 2>/dev/null)"
    [ -n "$stamp" ] || stamp="$cts"
  fi
  # The landing cap fits the part: base 20 s + one second per
  # KB_CAPTURE_LAND_BYTES_PER_SEC (8 MiB) of payload (transcript + sidecars),
  # at most KB_CAPTURE_LAND_MAX_SECS (90) and never past the pass deadline.
  local payload lcap lmax lleft
  payload="$(find "$d" -type f -printf '%s\n' 2>/dev/null | awk '{ s += $1 } END { printf "%d", s }')"
  lcap=$((${KB_CAPTURE_LAND_SECS:-20} + payload / ${KB_CAPTURE_LAND_BYTES_PER_SEC:-8388608}))
  lmax="${KB_CAPTURE_LAND_MAX_SECS:-90}"
  [ "$lcap" -gt "$lmax" ] && lcap="$lmax"
  lleft=$((CAP_HARD - SECONDS - 2))
  [ "$lcap" -gt "$lleft" ] && lcap="$lleft"
  [ "$lcap" -ge 5 ] || lcap=5
  # Write-ahead: from here on the part may reach the corpus WITHOUT a landed
  # row (parked in the spool and published by ANOTHER session's replay, or
  # kill -9 between the landing and the row). `<base>.seg.pend` remembers it so
  # a later shrink/fork still finds it; the landed row replaces it on success.
  [ "$k" -le 1 ] || cap_tab_set "$pend" "$k" "$pid" "${KEYS[$k]}"
  local KB_HOOK_BUDGET_SECS="$lcap" KB_HOOK_LAND_SECS="$lcap"
  [ "$KB_HOOK_BUDGET_SECS" -ge "${KB_CAPTURE_BUDGET_SECS:-25}" ] || KB_HOOK_BUDGET_SECS="${KB_CAPTURE_BUDGET_SECS:-25}"
  [ "$KB_HOOK_BUDGET_SECS" -ge $((lcap + 5)) ] || KB_HOOK_BUDGET_SECS=$((lcap + 5))
  hook_deadline_init
  cap_bg hook_adapter_land "$pid" "$d/transcript.jsonl" "${cwd:-unknown}" "$stamp" omp || rc=$?
  cap_trace "land part=$k rc=$rc"
  if [ "$rc" -eq 1 ] && [ -d "$d/$pid/subagents" ]; then
    # Parked sidecars are capped: past the cap they stay in the translation
    # cache and the next pass regenerates them, never a second 100 MB copy.
    local scsz
    scsz="$(find "$d/$pid/subagents" -type f -printf '%s\n' 2>/dev/null | awk '{ s += $1 } END { printf "%d", s }')"
    if [ "$scsz" -le "${KB_CAPTURE_SEG_SPOOL_SC_MAX:-67108864}" ]; then
      hook_spool_put_sidecars "$pid" "$d/$pid/subagents" || true
    else
      cap_trace "spool sidecars skipped part=$k bytes=$scsz"
    fi
  fi
  # A landing that reports success but leaves no capture file is a failure
  # (kb missing, an engine that wrote elsewhere): never recorded, and it must
  # not keep the coalescing loop re-landing the same parts.
  if [ "$rc" -eq 0 ] && ! cap_capture_exists "$pid"; then
    echo "kb-capture-omp.sh: landing part $k of $rawsid reported success but no capture file exists - not recorded" >&2
    rc=1
  fi
  if [ "$rc" -eq 0 ]; then
    cap_tab_set "$tab" "$k" "$pid" "${KEYS[$k]}"
    cap_tab_del "$pend" "$k"
    rm -rf -- "${d:?}"
    return 0
  fi
  return 1
}

# Forget every LOCAL trace of continuation parts beyond index $1: spool items
# (a part parked after a failed landing has NO table row, and the next landing
# of any session replays the spool - a stale part would be published as a
# ghost) and the converted-part caches. Needs $tab/$pdir from the caller.
cap_seg_purge_local() { # <keep idx count> [raw id]
  local keep="$1" raw="${2:-${rawsid:-${sid:-}}}" id k d
  [ -n "$raw" ] || return 0
  if declare -F hook_spool_group_ids >/dev/null 2>&1; then
    while IFS= read -r id; do
      [ -n "$id" ] && [ "$id" != "$raw" ] || continue
      [[ "$id" =~ ^.+-p([0-9]+)$ ]] || continue
      k=$((10#${BASH_REMATCH[1]}))
      if [ "$k" -gt "$keep" ]; then hook_spool_drop "$id"; cap_trace "purge spool part=$k"; fi
    done < <(hook_spool_group_ids "$raw")
  fi
  for d in "${pdir:?}"/[0-9][0-9]*; do
    [ -d "$d" ] || continue
    k=$((10#$(basename "$d")))
    [ "$k" -gt "$keep" ] && rm -rf -- "${d:?}"
  done
  return 0
}

# Drop the continuation parts the table holds beyond index $1 (the new part
# count; 1 = every continuation part) through `kb sessions drop-part`. A row is
# removed only when kb confirmed. rc 0 = nothing left; rc 1 = a drop is
# outstanding, so the caller must NOT record the input as done (the next
# unchanged trigger has to come back and retry it).
cap_seg_drop_orphans() { # <keep idx count>
  local keep="$1" i pid raw left=0 t
  cap_seg_purge_local "$keep"
  # The landed table AND the write-ahead one (parts that may have reached the
  # corpus without a landed row).
  for t in "$tab" "$pend"; do
    for i in $(cap_tab_idxs "$t"); do
      [ "$i" -gt "$keep" ] || continue
      pid="$(cap_tab_pid "$t" "$i")"
      raw="$(cap_part_raw "$pid")"
      if [ "$i" -le 1 ] || [ "$raw" = "$pid" ]; then cap_tab_del "$t" "$i"; continue; fi
      if cap_bg capt kb sessions drop-part --help >/dev/null 2>&1; then
        if cap_bg capt kb sessions drop-part --session-id "$pid" --segment-of "$raw" --out "$KB_SESSIONS_DIR" >/dev/null 2>&1; then
          cap_trace "drop part=$i"
          hook_spool_drop "$pid"
          rm -rf -- "${pdir:?}/$(printf '%02d' "$i")"
          cap_tab_del "$t" "$i"
        else
          left=1
        fi
      else
        cap_seg_warn "this kb has no 'sessions drop-part', so superseded parts stay in the corpus"
        left=1
      fi
    done
  done
  [ "$left" -eq 0 ]
}

# The session now fits in ONE part again (a /clear): after the single-capture
# path re-landed the bare id in place, drop every stale continuation part.
cap_seg_reset() { # <lock-base>
  local tab="$1.seg" pend="$1.seg.pend" pdir="$1.parts"
  local drc=0
  cap_seg_drop_orphans 1 || drc=1
  cap_tab_del "$tab" 1
  return "$drc"
}

# ONE segmented pass. rc 0 = done or progressed (CAP_MORE says another pass is
# due), 1 = nothing recordable, 9 = not segmented (<= 1 part: the caller runs
# the single-capture path).
cap_seg_pass() { # <tpath> <sid> <cwd> <base> <cts> <fp>
  local tpath="$1" sid="$2" cwd="$3" base="$4" cts="$5" fp="$6"
  [ -n "$base" ] || return 9
  cap_run_init
  [ -n "$CAP_RUN" ] || return 9
  local plan="$base.plan" tab="$base.seg" pend="$base.seg.pend" pdir="$base.parts" planj="$CAP_RUN/plan.json"
  local target prc n rawsid title i tkey
  target="$(cap_seg_target "$base")"
  cap_bg capt kb sessions segment-plan --source "$CAP_SRC" --state "$plan" --target-bytes "$target" \
    --adapter-ver "$CAP_SEG_VER" "${CAP_SEG_KEEP[@]+"${CAP_SEG_KEEP[@]}"}" >"$planj" 2>"$CAP_RUN/plan.err"
  prc=$?
  cap_fatal_rc "$prc" && return 1
  if [ "$prc" -ne 0 ] || [ "$(jq -r '.schema // empty' "$planj" 2>/dev/null)" != "segment-plan/1" ]; then
    echo "kb-capture-omp.sh: segment-plan failed (rc $prc): $(head -c 300 "$CAP_RUN/plan.err" 2>/dev/null)" >&2
    local size
    size="$(stat -c %s -- "$CAP_SRC" 2>/dev/null)"
    # Small enough for the single-capture path anyway: fall back to it.
    if [ -n "$size" ] && [ "$size" -le "$target" ]; then return 9; fi
    return 1
  fi
  n="$(jq -r '.parts | length' "$planj" 2>/dev/null)"
  case "$n" in '' | *[!0-9]*) return 1 ;; esac
  if [ "$n" -le 1 ]; then CAP_SEG_SINGLE=1; return 9; fi
  rawsid="$(jq -r '.session_id // empty' "$planj")"
  [ -n "$rawsid" ] || rawsid="$sid"
  title="$(jq -r '.title // ""' "$planj")"
  tkey="$(printf '%s' "$title" | cksum | cut -d' ' -f1)"

  local -a PIDS=() KEYS=() STATES=() STARTS=() DMS=() SCF=() F=()
  mapfile -t F < <(jq -r '.parts[] | ((.idx | tostring), .state, (.first_id | tojson), (.last_id | tojson),
      (.n_entries | tostring), (.start_offset | tostring), (.dmodel | tojson))' "$planj")
  [ "${#F[@]}" -eq $((n * 7)) ] || return 1
  local o
  for ((i = 1; i <= n; i++)); do
    o=$(((i - 1) * 7))
    PIDS[$i]="$(cap_part_id "$rawsid" "$i")"
    STATES[$i]="${F[$((o + 1))]}"
    STARTS[$i]="${F[$((o + 5))]}"
    DMS[$i]="${F[$((o + 6))]}"
    KEYS[$i]="${F[$((o + 1))]}|${F[$((o + 2))]}|${F[$((o + 3))]}|${F[$((o + 4))]}"
    [ "${STATES[$i]}" = live ] && KEYS[$i]="${KEYS[$i]}|t:$tkey"
  done

  # Subagent sidecars go to the part whose time range holds their FIRST
  # timestamp (cap_seg_assign_sidecars: title slot / header / mtime, cached).
  local sdir="${tpath%.jsonl}" j scdir="$base.sc"
  local -a EP=() SCL=()
  local -A SCK=() SAFE=()
  CAP_TV="$(cap_sc_tv)"
  CAP_SC_NEW=0
  if [ -d "$sdir" ] && compgen -G "$sdir/*.jsonl" >/dev/null 2>&1; then
    for ((j = 2; j <= n; j++)); do
      cap_iso_bg "$CAP_SRC" "${STARTS[$j]}"
      EP[$j]="$(cap_epoch_of "$CAP_ISO")"
    done
    cap_seg_assign_sidecars "$sdir" "$base" "$n" || return 1
    cap_sc_open "$scdir"
    cap_sc_prune "$scdir"
  fi

  mkdir -p "$pdir" 2>/dev/null && chmod 700 "$pdir" 2>/dev/null
  # A chain that shrank (rewind, /clear): a parked part beyond the new count
  # must never be replayed, whatever else happens in this pass.
  cap_seg_purge_local "$n" "$rawsid"
  rm -f "$base".seg.tmp.* "$base".seg.pend.tmp.* "$base".done.[0-9]* "$base".exits.[0-9]* "$base".exit.[0-9]* "$plan".tmp* 2>/dev/null
  local timedout="" landed=0 failed=0 stop="" per="${KB_CAPTURE_SEG_FREEZE_PER_PASS:-4}" frozen_done=0 rc frozen_left=""
  local -a NEED=()
  local FROZEN_PENDING=0 FREEZE_FIRST="" did_tail=""
  for ((i = n; i >= 1; i--)); do
    if [ "$(cap_tab_get "$tab" "$i")" != "${KEYS[$i]}" ] || ! cap_capture_exists "${PIDS[$i]}"; then
      NEED[$i]=1
      [ "$i" -lt "$n" ] && FROZEN_PENDING=$((FROZEN_PENDING + 1))
    fi
  done
  # Order. Normally the live tail lands FIRST (the session is searchable at
  # once) and frozen parts follow, oldest first. After a tail that FAILED
  # (<lock-base>.tailfail: a landing killed at its cap, a conversion that did
  # not finish) the next pass goes FROZEN-FIRST, so one bad tail can never
  # starve the catch-up; the tail is then retried once no frozen part is left
  # waiting. The marker clears when the tail lands. A tail that merely ran out
  # of time (rc 4/6) is not a failure: its translated sidecars are cached, the
  # frozen parts go on in the same pass, and another pass follows.
  [ -e "$base.tailfail" ] && [ "$FROZEN_PENDING" -gt 0 ] && FREEZE_FIRST=1
  if [ -n "${NEED[$n]:-}" ] && [ -z "$FREEZE_FIRST" ]; then
    did_tail=1
    cap_seg_do_part "$n"
    rc=$?
    case "$rc" in
      0) landed=$((landed + 1)); rm -f "$base.tailfail" ;;
      4 | 6) timedout=1 ;;
      5) stop=1 ;;
      *) failed=1; : >"$base.tailfail" 2>/dev/null ;;
    esac
  fi
  # A frozen part that fails (a landing killed at its cap) is skipped for the
  # rest of the pass and counts against the per-pass budget: it must never
  # block the parts behind it, nor the tail.
  local tailbad="$failed"
  for ((i = 1; i < n; i++)); do
    [ "$tailbad" -eq 0 ] && [ -z "$stop" ] || break
    [ -n "${NEED[$i]:-}" ] || continue
    if [ "$frozen_done" -ge "$per" ]; then CAP_MORE=1; frozen_left=1; break; fi
    cap_seg_do_part "$i"
    rc=$?
    case "$rc" in
      0) landed=$((landed + 1)); frozen_done=$((frozen_done + 1)) ;;
      4 | 6) timedout=1; stop=1 ;; # out of time: progress is on disk, go again (only if something landed)
      5) stop=1 ;;
      *) failed=1; frozen_done=$((frozen_done + 1)) ;;
    esac
  done
  # In frozen-first mode the tail is attempted once even when the frozen
  # budget ran out or a frozen part failed (it is the tip of the session).
  if [ -n "${NEED[$n]:-}" ] && [ -z "$did_tail" ] && [ "$tailbad" -eq 0 ] && [ -z "$stop" ] \
    && { [ -z "$frozen_left" ] || [ -n "$FREEZE_FIRST" ]; }; then
    cap_seg_do_part "$n"
    rc=$?
    case "$rc" in
      0) landed=$((landed + 1)); rm -f "$base.tailfail" ;;
      4 | 6) timedout=1 ;;
      5) stop=1 ;;
      *) failed=1; : >"$base.tailfail" 2>/dev/null ;;
    esac
  fi
  cap_trace "pass landed=$landed translated=$CAP_SC_NEW frozen_left=${frozen_left:-0} t=$SECONDS"
  # Another pass only after progress (a landing, a sidecar translated, or a
  # re-plan after halving): a failing kb must never spin the coalescing loop.
  [ -n "$timedout" ] && [ $((landed + CAP_SC_NEW)) -gt 0 ] && CAP_MORE=1
  if [ "$failed" -ne 0 ] || { [ $((landed + CAP_SC_NEW)) -eq 0 ] && [ -z "$stop" ]; }; then CAP_MORE=""; fi
  [ "$failed" -eq 0 ] || return 1
  [ -z "$CAP_MORE" ] || return 0
  [ -z "$stop" ] || return 1
  [ -z "$timedout" ] || return 1
  # Everything on the plan is landed: drop what the plan no longer reaches.
  local drops=0
  cap_seg_drop_orphans "$n" || drops=1
  rmdir "$pdir" 2>/dev/null
  if [ -n "$fp" ] && [ "$drops" -eq 0 ]; then
    printf '%s\n' "$fp" >"$base.done.$$" 2>/dev/null && mv -f "$base.done.$$" "$base.done" 2>/dev/null
  fi
  return 0
}

# capture_pass <session.jsonl> [sid] [cwd] [force] [lock-base] - ONE conversion
# + landing. rc 0 = captured or legitimately skipped, 1 = not captured.
capture_pass() {
  hook_deadline_init # per-session budget (a backfill runs many)
  local tpath="$1" sid="${2:-}" cwd="${3:-}" force="${4:-0}" base="${5:-}"
  cap_pick_source "$tpath" "$sid"
  [ -f "$CAP_SRC" ] || return 0

  local hdr created cts fp=""
  hdr="$(head -c 262144 "$CAP_SRC" \
    | jq -c 'select(.type == "session") | {id, cwd, timestamp}' 2>/dev/null | head -1)"
  # Caller-provided sid (hook mode / TS) wins; CLI mode falls back to the
  # file's own session header.
  if [ -z "$sid" ]; then
    sid="$(jq -r '.id // empty' <<<"$hdr" 2>/dev/null)"
  fi
  [ -n "$sid" ] || return 0
  if [ -z "$cwd" ]; then
    cwd="$(jq -r '.cwd // empty' <<<"$hdr" 2>/dev/null)"
  fi

  created="$(jq -r '.timestamp // empty' <<<"$hdr" 2>/dev/null)"
  cts="$(date -u -d "$created" +%Y%m%dT%H%M%SZ 2>/dev/null)"
  [ -n "${cts:-}" ] || cts="$(date -u +%Y%m%dT%H%M%SZ)"

  if [ -n "$base" ]; then
    fp="$(cap_fingerprint "$CAP_SRC" "$tpath")" || fp=""
    if [ "$force" != 1 ] && [ -n "$fp" ] \
      && [ "$(cat "$base.done" 2>/dev/null)" = "$fp" ] && cap_capture_exists "$sid"; then
      return 0 # nothing changed since the last successful landing
    fi
  fi

  # v0.46 SEG-PR2: segmented capture (flag + usable kb only). rc 9 = this
  # session is one part: fall through to the unchanged single-capture path.
  CAP_SEG_SINGLE=""
  if [ -n "$base" ] && cap_seg_ready; then
    local sprc
    cap_seg_pass "$tpath" "$sid" "$cwd" "$base" "$cts" "$fp"
    sprc=$?
    [ "$sprc" -eq 9 ] || return "$sprc"
  fi

  # OK4 - a scratch DIR (not a bare file), so a sibling subagent dir can be
  # staged at <scratch>/<raw-session-id>/subagents/ beside the main
  # translated transcript - exactly the shape sessions_capture.rs's sidecar
  # walk resolves (transcript.parent().join(&raw_sid).join("subagents")).
  local scratch tmpclean tmpjsonl edited erc trc srcrc
  cap_run_init
  scratch="$(mktemp -d "${CAP_RUN:-${TMPDIR:-/tmp}}/p.XXXXXX")" || return 1
  cap_track "$scratch"
  tmpclean="$scratch/clean.jsonl"
  tmpjsonl="$scratch/transcript.jsonl"

  cap_bg cap_edited_set "$CAP_SRC" >"$scratch/edited.json"
  erc=$?
  cap_fatal_rc "$erc" && { cap_untrack "$scratch"; return 1; }
  edited=""
  [ "$erc" -eq 0 ] && edited="$(cat "$scratch/edited.json" 2>/dev/null)"
  [ -n "$edited" ] || edited='[]'

  # Lenient pre-clean (same policy as omp's own loader): drop unparsable
  # lines instead of aborting - a torn trailing line from a crash or an
  # active append must never kill the whole capture.
  if ! cap_bg capt jq -R -c 'fromjson? // empty' "$CAP_SRC" >"$tmpclean" 2>/dev/null; then
    cap_untrack "$scratch"; return 1
  fi
  # jq -s streams its output, so a data error part-way through leaves every
  # record translated before it in $tmpjsonl: that partial transcript is landed
  # (as the former script did) rather than the whole session being lost and
  # retried forever. Only a deadline kill / TERM aborts the pass.
  local lin
  lin="$(cap_header "$CAP_SRC" || true)"
  [ -n "$lin" ] || lin='{}'
  cap_bg capt jq -c -s --arg file "$tpath" --argjson lineage "$lin" "$TRANSLATE" "$tmpclean" >"$tmpjsonl" 2>/dev/null
  trc=$?
  if cap_fatal_rc "$trc"; then cap_untrack "$scratch"; return 1; fi
  rm -f "$tmpclean"
  if [ ! -s "$tmpjsonl" ]; then cap_untrack "$scratch"; return 0; fi

  # OK4 - subagent sidecars: <session-file-stem>/ is omp's own on-disk
  # convention for a Task-tool delegation's per-agent JSONL (verified live:
  # ~/.omp/agent/sessions/<cwd>/<ts>_<sid>/<AgentName>.jsonl - no
  # subagents/ level, no agent- prefix, unlike Claude Code). raw_sid is read
  # back off the just-translated main transcript's own adapter-meta
  # sessionId rather than the bash $sid var above, since that is exactly
  # what `kb sessions capture` itself resolves as raw_sid (it prefers the
  # transcript's own sessionId over any --session-id hint - invariant #11),
  # so the two can never disagree even under a hook-mode --session-id
  # override.
  local sdir="${tpath%.jsonl}" rsid=""
  if [ -d "$sdir" ]; then
    rsid="$(head -1 "$tmpjsonl" | jq -r '.sessionId // empty' 2>/dev/null)"
    if [ -n "$rsid" ]; then
      local subdir_out="$scratch/$rsid/subagents"
      mkdir -p "$subdir_out" 2>/dev/null
      local f b safe subtmp scdir=""
      local -A SCK=() SAFE=()
      # Under the per-session lock a finished subagent is translated once and
      # then taken from the translation cache (cap_sc_stage). Without a lock
      # there is no safe place to keep it: every sidecar is translated.
      if [ -n "$base" ] && cap_sc_index "$sdir" "$base.sc"; then
        scdir="$base.sc"
        # No landing shares this budget: only the hard deadline stops staging.
        CAP_STAGE_LIMIT=2147483647
        CAP_PART_NEW=0
      fi
      for f in "$sdir"/*.jsonl; do
        [ -f "$f" ] || continue
        if [ -n "$scdir" ] && [ -n "${SCK[$f]:-}" ]; then
          safe="${SAFE[$f]}"
          cap_sc_stage "$f" "$safe" "$subdir_out/agent-$safe.jsonl" \
            || { cap_untrack "$scratch"; return 1; }
          if [ -e "$subdir_out/agent-$safe.jsonl" ] || [ -e "$scdir/$safe.${SCK[$f]}.none" ]; then continue; fi
          # The cache could not be written or read: translate it directly.
        fi
        b="$(basename "$f" .jsonl)"
        safe="$(hook_agent_safe_name "$b" "$sdir")" || continue
        subtmp="$scratch/sub.clean.jsonl"
        # A sidecar that cannot be translated is dropped (the main transcript
        # and the healthy sidecars still land); only a deadline kill or a
        # TERM aborts the pass.
        cap_stage_sidecar "$f" "$subdir_out/agent-$safe.jsonl" "$subtmp" \
          || { cap_untrack "$scratch"; return 1; }
      done
    fi
  fi

  # Trailing authoritative-edited-set snapshot (parse_session_activity reads it).
  cap_bg capt jq -n -c --arg sid "$sid" --argjson edited "$edited" \
    'select(($edited | length) > 0) |
     {sessionId: $sid, type: "file-history-snapshot",
      snapshot: {trackedFileBackups: ($edited | map({key: ., value: {}}) | from_entries)}}' \
    >>"$tmpjsonl" 2>/dev/null
  srcrc=$?
  # The snapshot is optional: a failure other than a deadline kill / TERM only
  # drops it (jq emits the line whole, so nothing partial is appended).
  if cap_fatal_rc "$srcrc"; then cap_untrack "$scratch"; return 1; fi

  # The kb calls get their own fresh budget: conversion has its own hard
  # deadline and must not eat the landing's.
  hook_deadline_init
  local rc=0
  cap_bg hook_adapter_land "$sid" "$tmpjsonl" "${cwd:-unknown}" "$cts" omp || rc=$?
  # rc 1 = parked in the spool: park the translated subagent sidecars with it
  # so the replay folds them in (v0.45 N10).
  if [ "$rc" -eq 1 ] && [ -n "${rsid:-}" ] && [ -d "$scratch/$rsid/subagents" ]; then
    hook_spool_put_sidecars "$rsid" "$scratch/$rsid/subagents" || true
  fi
  cap_untrack "$scratch"
  # Recorded ONLY for a real landing, and only for the state read BEFORE the
  # conversion (an append during it makes the next fingerprint differ).
  # (the record itself is written below, once no drop-part is outstanding)
  local drops=0
  # The session fits in one part again (a /clear after segmenting): the bare id
  # was just re-landed in place, so the continuation parts are stale.
  if [ "$rc" -eq 0 ] && [ -n "$CAP_SEG_SINGLE" ] && [ -n "$base" ]; then
    cap_seg_reset "$base" || drops=1
  elif [ "$rc" -eq 0 ] && [ -n "$base" ] && [ -s "$base.seg" ]; then
    # The legacy path (segmentation off, or unusable) just landed the WHOLE
    # session over part 1: part 1 is no longer what the table says. Forget its
    # row so re-enabling re-lands it small (the -pNN parts stay as landed).
    cap_tab_del "$base.seg" 1
  fi
  # Not recorded while a drop is outstanding: the fingerprint shortcut would
  # otherwise skip every later unchanged trigger and the orphan part would stay
  # in the corpus for good.
  if [ "$rc" -eq 0 ] && [ -n "$base" ] && [ -n "$fp" ] && [ "$drops" -eq 0 ]; then
    printf '%s\n' "$fp" >"$base.done.$$" 2>/dev/null && mv -f "$base.done.$$" "$base.done" 2>/dev/null
  fi
  [ "$rc" -eq 0 ]
}

# capture_one <session.jsonl> [sid] [cwd] [force] - the lock + coalescing
# driver around capture_pass. force=1 (CLI backfill) waits for the lock and
# never skips on an unchanged fingerprint.
capture_one() {
  local tpath="$1" sid="${2:-}" cwd="${3:-}" force="${4:-0}"
  SECONDS=0
  cap_pick_source "$tpath" "$sid"
  [ -f "$CAP_SRC" ] || return 0
  local ldir key base g cur first=1 reopened=0
  if command -v flock >/dev/null 2>&1 && ldir="$(hook_capture_lock_dir 2>/dev/null)" \
    && key="$(hook_capture_key "$tpath" 2>/dev/null)" \
    && mkdir -p "$ldir" 2>/dev/null && chmod 700 "$ldir" 2>/dev/null; then
    base="$ldir/$key"
  else
    SECONDS=0
    capture_pass "$tpath" "$sid" "$cwd" "$force" "" || true # no lock available: as before
    return 0
  fi
  cap_req_bump "$base"
  while :; do
    if ! { exec 9>"$base.lock"; } 2>/dev/null; then
      SECONDS=0
      capture_pass "$tpath" "$sid" "$cwd" "$force" "" || true
      return 0
    fi
    if [ "$first" = 1 ] && [ "$force" = 1 ]; then
      if ! cap_bg_lock flock -w "$CAP_LOCK_WAIT" 9; then
        exec 9>&-
        echo "kb-capture-omp.sh: capture of $tpath is busy - not captured" >&2
        return 0
      fi
    elif ! flock -n 9; then
      # A live owner will see the bumped request counter: return. A dead one
      # (SIGKILLed; its watchdog still holds the lock while it reaps the
      # orphans) will not: wait for the lock and serve the request ourselves.
      if cap_owner_dead "$base" && cap_bg_lock flock -w "$CAP_ORPHAN_WAIT" 9; then
        :
      else
        exec 9>&-
        return 0
      fi
    fi
    # The cleanup (`kb doctor --hooks --fix`) may have removed the file between
    # the open and the lock: a lock on that file excludes nobody.
    if ! [ /dev/fd/9 -ef "$base.lock" ] && [ "$reopened" -lt 5 ]; then
      reopened=$((reopened + 1))
      exec 9>&-
      continue
    fi
    cap_owner_write "$base"
    first=0
    while :; do
      g="$(cap_req_read "$base")"
      SECONDS=0
      CAP_MORE=""
      CAP_SC_NEW=0
      capture_pass "$tpath" "$sid" "$cwd" "$force" "$base" || true
      # The caches only grow when a sidecar was translated: look for unused ones
      # then, so an ordinary pass pays nothing for it.
      [ "$CAP_SC_NEW" -gt 0 ] && cap_bg cap_sc_expire "$ldir" "$key.sc"
      # A segmented catch-up that has more parts to land runs another pass
      # (progress is on disk, so a TERM/deadline kill resumes, never restarts).
      [ -n "$CAP_MORE" ] && continue
      cur="$(cap_req_read "$base")"
      [ "$cur" = "$g" ] && break
    done
    cap_wd_stop # the watchdog holds the lock fd too: it must be gone first
    exec 9>&-
    # A request that landed after the last check but before the release found
    # the lock held and returned: re-check AFTER releasing, then go again.
    cur="$(cap_req_read "$base")"
    [ "$cur" = "$g" ] && return 0
  done
}

trap cap_on_signal TERM INT HUP
trap cap_cleanup EXIT
[ "$#" -gt 0 ] || trap '' PIPE # a shutdown capture outlives omp's pipes

if [ "$#" -gt 0 ]; then
  # CLI mode (backfill): sid + cwd come from each file's own session header.
  for arg in "$@"; do
    capture_one "$arg" "" "" 1
  done
else
  hook_capture_term
  input="$(cat)"
  tpath="$(printf '%s' "$input" | jq -r '.session_file // .transcript_path // empty' 2>/dev/null)"
  sid="$(printf '%s' "$input" | jq -r '.session_id // empty' 2>/dev/null)"
  cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null)"
  [ -n "$tpath" ] || exit 0
  hook_capture_parent "$sid"
  capture_one "$tpath" "$sid" "$cwd" 0
fi
exit 0
