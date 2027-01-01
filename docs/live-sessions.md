# Live sessions cockpit — who holds the ball, right now

Design: [`docs/research/kb-live-sessions-cockpit-2026-08.html`](research/kb-live-sessions-cockpit-2026-08.html)
(the "LSC" milestone). Semantics + posture are the LSC amendment in
[`architecture-invariants.md`](architecture-invariants.md) §11; this doc is
the operator-facing how-to: what's wired by default, every env switch that
exists, how to read the output honestly, and how to wire a push
notification without writing daemon code.

This is a **read-only** feature by default. The cockpit itself never
answers a prompt, approves a permission, or resumes a session for you;
it tells you which of your agent sessions needs you and hands you the
command to act yourself. One recorded exception, off by default: when
the operator sets `[terminal] enabled = true`, the SPA (and only the
SPA: never `kb`, never an agent) may launch, attach to, type into and
kill a session through the terminal tier (see the KT amendment in
architecture-invariants #11; the terminal tier, kb-term, is in
progress and off unless enabled). Even then the state shown here comes
from beats; the one thing a terminal adds is its end. When the terminal a
session is verified-bound to has ended, the row is ended with it, because
a harness that was killed or crashed sends no beat of its own.

## The model, in one paragraph

Every session is scored on two **independent** axes: *who holds the
ball* (`agent` / `human` / `none`) and *how long since it moved*.
Silence never flips the holder axis — a 20-minute build appends nothing
to a transcript, but the agent still owns the turn. Silence only
**escalates** a lane: `working` → `stalled` (45 min silent) →
`presumed_ended` (8h silent, an inference, not a fact); `waiting` →
`cold` (8h silent). An explicit end signal is `finished` — a fact,
never inferred. See the six-state table below.

## Reading the output honestly

The six wire/`--json`/`--state`-filter values are plain enum strings —
`working`, `stalled`, `waiting`, `cold`, `finished`, `presumed_ended`. The
human (non-`--json`) table renders `stalled` and `presumed_ended` with a
trailing `?` (`stalled?`, `presumed_ended?`) as an explicit doubt marker
(`state_prefix` in `sessions_status.rs`) — that `?` is display-only, never
part of the wire value.

| State | Holder | Meaning |
|---|---|---|
| `working` | agent | Recently active; the agent owns the turn. |
| `stalled` (shown `stalled?`) | agent | Silent > 45 min but still agent-held — could be a long tool call, could be dead. Never reclassified as `waiting`: the transcript says the agent has the turn, and silence isn't evidence to the contrary. |
| `waiting` | human | The agent handed control back; you are the bottleneck. May carry `background`: counts by bucket of work the harness reported still running at the turn end; a hint, never a state. |
| `cold` | human | Waiting > 8h — still resumable, sorted below `waiting`, out of the notification path. |
| `finished` | none | An explicit end signal fired (`SessionEnd` or equivalent), or the kb terminal the session is bound to ended. A **fact**. |
| `presumed_ended` (shown `presumed_ended?`) | none | Agent-held, silent > 8h, and no end signal ever landed — a dead process that never wrote a close. An **inference**, never rendered as the same claim as `finished`. |

Every row also carries `source` and `confidence` — read these before
trusting a row:

| `source` | `confidence` | What it means |
|---|---|---|
| `hook` | `observed` | A push beat landed for this session. The freshest, most trustworthy signal. |
| `transcript` | `inferred` | `--local` mode: read straight from the harness's own on-disk transcript/event file. No daemon involved. |
| `capture` | `presumed` | Daemon mode's Tier-0 fallback: no beat has landed for this session since the daemon last started (the registry is in memory only), so the row is aged off the last **landed capture** instead (`kb sessions capture` / the Stop hook). Coarser — only as fresh as the last capture, not truly live. Once a beat lands, the `hook` row replaces it, even when a newer capture lands later. |

**Push wiring is uneven across harnesses on purpose, and it changes which
column above you're reading:**

| Harness | Push (`hook`/`observed`) wiring today | `--local` (pull) |
|---|---|---|
| Claude Code | Full lifecycle: `SessionStart`/`UserPromptSubmit`/`Stop`/`StopFailure`/`SessionEnd`/`Notification` + a throttled `PostToolUse` heartbeat + a deduped `PreToolUse` tool-start beat. | Reads `~/.claude/projects` directly. |
| omp | Full lifecycle from the `kb-omp.ts` extension: start, prompt, `session_stop` as `turn_end` (with the final line), end, a tool-start beat from `tool_call`, and blocked/unblocked for tool approvals, the `ask` form and plan review. **No filesystem live adapter**, on purpose (see below). | **None, by choice** (no filesystem adapter; see below). |
| Codex | `UserPromptSubmit`/`Stop` only — no verified `SessionEnd`/`Notification`-equivalent hook exists yet, so "finished" stays ambiguous for codex (it exits after `exec`, lingers interactively). | Reads `~/.codex/sessions`. |
| opencode | **Not wired until you apply it** — see below; the plugin file lives outside this repo. | Reads `~/.local/share/opencode/opencode.db` (sqlite; opencode has no durable busy/idle state at all, so this lane is `Presumed`-only by construction — "who spoke last", never a real live signal). |
| Grok | **None.** `kb-beat.sh`'s own dispatch calls this out: "best-effort — no live-verified push-hook payload shape exists yet; dormant". | Reads `~/.grok/sessions/<url-encoded-cwd>/<session_id>/events.jsonl` directly — this is the ONLY way to see a live grok session; deliberately does not read `active_sessions.json` (verified empty for headless use) or the grokclaude job tier (proven stale `"running"` status). |

**omp has no filesystem live adapter, deliberately.** omp is first-class inside
kb-term, where its beats exist, and the daemon registry plus its capture rows
already cover it. An omp session that runs outside kb-term, or with `KB_BEAT=0`,
therefore shows only through its captures, and `kb sessions status --local` does
not list it. The trigger to build one (a bounded tail read of omp's session files,
like the four siblings) is: such a session is missing from `kb sessions status` and
the operator wants it there.

omp's check verdicts: a failed bash call whose capture carries `harness_exit` is a
Fail with basis `exit` (certain); a result with no such key falls back to the
output grammar. The verdict is derived at read time and surfaced, never scored
(architecture invariant #11).

A harness with no push wiring still shows up in the **default,
daemon-backed** `kb sessions status` once it has landed at least one
capture — just at `confidence: presumed`, aged off that capture, never
truly live. `kb sessions status --local` bypasses all of this: it reads
each harness's own files directly, regardless of whether any beat hook
is wired.

### Opening a live session on the web

The Terminals page lists the live sessions: those in a terminal of kb as that
terminal's row, the others under **Running outside kb**. A caller without terminals
has them at the top of the Worklog, under **Running now**. A row of these lists
links to the session's page (`/sessions/<id>`), and the page works before the session's first capture exists: a session the daemon
knows only from beats answers a live-only card (`capture_pending`), shown as
the title, one button (**Open terminal** or **Go on**), the live state and a note
that the transcript lands at the end of the first turn; the resume command is
behind "...". Of a captured Claude Code session it reads
`cd '<folder>' && claude -r <id>`, so it works from any folder: `claude -r` finds a session only from the folder
it was started in. Only a caller that may use the terminals gets the folder. omp finds the folder by itself, so
its line stays `omp -r <id>`. Where kb does not know the folder, or cannot write it safely, and before the
first capture, the line is `claude -r <id>`: run it in the session's own folder. The page turns into the full card by itself once the first capture lands. See
[kb-term.md](kb-term.md#open-it-on-the-web).

### `last:` — what the session last started

A quiet agent-held row can name the last tool it started: `stalled? · last:
Bash 38m` in the table of `kb sessions status`. It appears only on `stalled` and `presumed_ended` rows, and on a
`working` row once it has been silent for 5 minutes (`TOOL_EVIDENCE_QUIET_SECS`);
never on a waiting, cold or finished row, and never on a capture-derived
(Tier-0) row. It is **name only**: an MCP tool shows as `mcp`, and a name that
fails the label grammar (`^[A-Za-z][A-Za-z0-9_.-]{0,31}$`) shows as `unknown`.
Arguments and paths are never sent. Claude and omp send it (omp from its
`tool_call` event, through the same `kb-beat-pretool.sh`); the other harnesses
carry no field. In daemon mode the fact comes from the
`PreToolUse` beat; `--local` reads the transcript's last `tool_use` record
(inside the 256 KiB tail window) instead.

**Started is not running.** kb hears tool starts, never ends, so the label says
`last:` and the `?` stays. Reading it:

- `stalled? · last: Bash` — a long command or a hung one. Check before killing it.
- `stalled? · last: AskUserQuestion` — it is waiting on you.
- bare `stalled?` — no tool started this turn, so the model call itself is quiet.
- `presumed ended · last: Bash 9h` — the process died mid-call.

The evidence is a label on the row, never an input to the state: it cannot
move a row between lanes, change `stalled`, or appear in a `session.state`
event.

### Resuming on their own

A Claude session whose model ended its turn while background agents were still
running used to read as "waiting on you", although the next input would be the
harness's own task notification. Claude's `Stop` payload lists the in-flight
background tasks; `kb-beat.sh` turns that into counts on the `turn_end` beat
(`detail.background`: `agent` for subagents, workflows and teammates, `shell`,
and `other`), never a task id, description or command. A `waiting` row whose
`background.agent` is above zero moves out of WAITING ON YOU into its own
RESUMING ON THEIR OWN lane of `kb sessions status`, reads
`2 agents running · resumes on its own`, and is not counted by the header
chip. `cold` rows never resume.

- Only agents earn "resumes on its own". A shell-only (or other-only) row stays
  in WAITING, captioned `1 background shell`, because a shell may never wake
  the session.
- `detail.background` comes from Claude and from omp. omp's extension reports how
  many of its own subagents still run (`agent`) and how many background shells do
  (`shell`): the running jobs omp lists, other than its `task` agents, and the
  services `bash` started under a name whose process still lives. omp does not
  list such a service, and it goes on running after omp has ended.
  `detail.background_known: true` marks a trustworthy count, a known zero
  included. When omp does not give its job list, or a subagent has no usable id,
  the marker is left out, which the pause policy reads as unknown, not zero. Claude's
  Stop hook sends the marker when its task list is there and every entry has a type;
  only [Move here](kb-term.md#move-here) asks for it from Claude. The
  pause policy reads every count as a veto ([terminal-pause.md](terminal-pause.md)).
- omp ends a turn (`session_stop`) while its background shells still run: on omp
  19.9.0 the end came at once with a `sleep` in the background. `kb-omp.ts` sends
  `turn_end` only on that event, and not when its own distill nudge continues the
  turn: the stop after that sends it (pinned by `test-omp-beats.sh`). A live omp
  is not run in CI. The other harnesses were not probed and send nothing.
- `KB_BEAT_BACKGROUND=0` omits the field.

Known limits:

- A background subagent's own tool calls already send `tool` heartbeats, so a
  busy subagent flips its parent row back to working within a few minutes; this
  lane covers the gap before the first heartbeat and a subagent sitting inside
  one long tool call.
- A background shell may never wake the session, hence the caption only.
- The `session.state` event does not carry the counts, only the flag
  `agents_working`. It is `true` while a turn ended with background agents
  still reported, and a change of it alone fires the event. kb's own pages and
  push messages hold "finished" on it for at most an hour (see
  [kb-term.md](kb-term.md#finished-with-background-agents)). Your own push
  recipe has to read the flag itself.
- The label reflects what the harness reported at the turn end. A background
  agent that crashes or is abandoned without reporting back leaves the row in
  RESUMING until a tool or prompt beat clears it or the row goes cold (8 h).
- The counts are a label on the row, never an input to the state: they cannot
  change `derive_state`, the cold horizon, or a lane other than the split above.

### Another session in the same omp

`/new`, `/resume`, `/fork` and an approved plan put omp into another session
without ending the process. The extension then sends `end` for the old session,
`start` for the new one and its status, in that order, so the terminal follows at
once and the old row reads finished; the old session is captured once more. A
prompt that comes meanwhile is told after the `start`. `/clear` keeps the session,
so nothing is sent. Going back to an earlier session starts its row again.

While omp's main agent waits for its subagents, their tool calls send the main
session's throttled heartbeat (no tool name, no path), so a long run does not read
`stalled?`. This happens only inside an open turn with no question open: a session
that waits for you stays waiting.

### Going back in the same conversation

When you go back to an earlier message (Esc Esc), the session stays the same and what
came after that message is left behind. kb keeps it, in both tools:

- In the Conversation view it is one folded line at its place: "Here the conversation
  went back. 3 messages were left behind." **Show** opens them there, **Hide** folds
  them again. The newer line of the conversation goes on below.
- Find, and the search over past conversations (the page Terminals, the page Search and
  `kb search`), still find text in these messages. The result says `left behind`, and so
  does `kb show`.
- Recall and search by meaning do not return them: they are not what the conversation
  came to.
- The tokens were spent, so usage counts them.

**When the line appears.** In Claude Code with your next message: until then Claude Code
writes nothing about it. In omp at once, when kb's omp extension runs in a kb terminal;
else with the next message too. After a restart of the kb daemon it is the next message
again. Going back does not change your files, and kb writes nothing into the session's
own file.

**Older omp captures** hold the last line of the conversation alone. A session that goes
on is captured again with everything. For the others run
`plugins/kb-memory/hooks/kb-omp-left.sh` once: it lists the omp sessions that have
messages left behind and changes nothing; `--apply` captures those again.

## After a restart of the daemon

Who holds the ball is kept in memory only, so a daemon that restarts knows no
session until it hears from it, and a session that waits for you says nothing.
Nothing is stored for that: a stored question could have been answered while kb was
down. The source is asked again:

- **A session in a kb terminal** (Claude Code or omp): the runner says which
  session each terminal holds, and the daemon asks it a few seconds after its
  start ([kb-term.md](kb-term.md)). That tells that the session is there, not how
  it stands: until something says so the row reads waiting, since the restart, with
  `confidence: "presumed"`. Until then the page of such a session, and a dispatch
  from it or to it, ask the runner themselves.
- **Claude Code, in a kb terminal or outside:** each Claude writes down for itself
  whether it works, rests or waits for you, for what, and since when. The runner
  reads that with [who holds a session](kb-term.md#who-holds-a-session), and the
  daemon asks a few seconds after its start. An open question is there again with
  the time it had and its kind (a permission or a question); its text comes with
  the next one. It ends when Claude's own record says so (within about 5 seconds)
  or as every question ends. Outside a kb terminal the end of the main turn also ends
  the question of a background agent; when the record still tells of it, it is back
  some seconds later. One that was answered while kb was down is not in the
  record, so it does not come back. The first hook of the session replaces all of
  it. The row says `confidence: "inferred"` until then.
- **omp, anywhere:** its extension stays connected to the daemon (the
  `kb slate watch` child). When it connects to a new run of the daemon it sends
  the session's last state again, working, waiting or blocked on you, with the
  time it had. The waiting clock goes on where it was, no message is sent to a
  device, and a state that is older than something the daemon has already heard
  is dropped. It takes the place of what the terminal's runner said. Subagents
  send nothing of their own.
- **Every other session** comes back with its next action. Its last capture still
  shows it, as presumed.
- **A question or a permission that kb itself held** for its card (`[dispatch]`)
  ends with the restart. The hook that waited leaves, and the agent asks in its own
  dialog.

**What kb cannot know yet it says.** `GET /api/sessions/live-status` has
`after_start: {looked, not_known}`: whether the programs were asked yet, and how
many sessions from before the start may wait without kb knowing it.
[`kb sessions needs`](desktop.md#the-status-line) then never says that nobody waits,
and `kb inbox` names it beside the blocked sessions. It counts a session until it is
known, and nothing any more 8 hours after the start.

Limits for Claude Code: the runner of the terminals has to run, in a version that
reads the record (restart it after an update; kb asks it once a minute). Without one kb counts as `not_known`
every session that was saved in the 8 hours before the start and has said nothing
since. One that has ended looks the same, and one that asks in its very first turn
was never saved, so it is missing there. The runner sees its own machine only. A plan
that waits for your approval shows as a permission.

Limits for omp: a session needs its slate child, so not with `KB_SLATE_PUSH=0`,
without a git repository, or after the child was given up (20 restarts in a row
without a new run of the daemon, about a quarter of an hour without one). The
state arrives within about a minute after the daemon is back, and until then the
session counts as `not_known`. Model, title and
context share come back with the next status beat. A turn that was silent for 8
hours is not brought back, why a turn failed is not said again, and background
agents are no longer counted once the turn ended an hour or more ago. An open page
does not announce a question a second time that it had seen before the restart.

## Status beats

A beat with `event: "status"` carries an optional typed status object (model,
context percentage, cost in USD, permission mode, branch) for display. It is
merged into the live registry row in memory only, field by field, and never
changes the holder, the derived state or the lease. It creates no row: a status
for an unknown session, or one whose harness does not match, answers
`applied: false`. Invalid fields are dropped rather than rejected. The row
shows it as `status` on `live-status`, re-validated for non-loopback readers.
`session.status` (session id and harness only) fires when the merged status
changed; repeating an identical status emits nothing. An `end` beat clears it.

## Request and name

A `blocked` beat may carry `detail.request`: `{kind: "permission"|"question"|"plan",
tool?, summary?, question?, options?}` (summary at most 120 characters, question
240, up to four options of 80). It belongs to its question and goes with it, see
[Blocked on you](#blocked-on-you): a later `blocked` beat without one only confirms
the question, so a generic Notification beat does not erase what a tool-specific
beat said. Harnesses that cannot supply the text (Claude permission prompts) send kind
and tool only. When a Claude subagent asks for a permission, the request also
has `asked_by` (at most 64 characters): the subagent's `agent_type`, which is its
agent name and not the label it was launched with. [The permission
card](web-ui.md#the-permission-card) then names it ("The helper "judge" of Claude wants
to run a command"), and lines without a card say "Asked by <name> (<tool>)". An older hook sends none, and an older
daemon ignores it. It is never part of a device message. A beat may also carry a top-level `first_prompt` (at most 70
characters, sent once; the first one wins and `end` clears it), and a `status`
beat may carry a top-level `title`, the harness's own session name.

Every string is flattened to one line, capped, and secrets-scrubbed on the way
in; if a token pattern survives the scrub the whole request (or the whole prompt
hint) is dropped, never a partial. Nothing is persisted: it is registry memory,
shown and never scored, and it cannot change the derived state.

`live-status` rows carry `request`, `name` and `name_source`. The name comes from
one ladder in the daemon: the name a person gave the session (`operator`), then the
harness's native title (`native`), then the kb
title, then the first prompt (`derived`), then `<project> · <first 8 chars of the
id>` (`fallback`). Non-loopback callers get the request and name re-validated and
re-scrubbed; a name that fails falls to the next rung. `session.state` fires when
the request changes while the row stays blocked and carries only `request_kind`
(`permission|question|plan`), never any text. `kb sessions status` prints the
name in its NAME column and the request on an indented line under a blocked row.

## What it told you

`kb tell "<one line>"` from an agent in a kb terminal puts that line on the session's
row (`told: {text, at_unix}` on `live-status`) and sends it to your devices, see
[kb-term.md](kb-term.md#an-agent-tells-you-something). The newest line stays until the
session ends; beats neither carry nor clear it. Like the request it is registry memory,
shown and never scored. `session.state` fires once for it, with the state as it is and
nothing that says there is a line.

## `kb sessions status`

```
kb sessions status                 # daemon-backed (GET /api/sessions/live-status)
kb sessions status --local         # direct-disk, zero daemon, every harness
kb sessions status --json          # machine surface — same shape either way
kb sessions status --state waiting --project kb
kb sessions status --harness codex
kb sessions status --limit 5       # caps EACH lane independently
```

Flags that actually exist (`kb sessions status --help`):

| Flag | Meaning |
|---|---|
| `--local` | Direct-disk snapshot, zero daemon, fans out across every harness (`kb_core::sessions::live_adapters::scan_all`). Omit for the daemon-backed default. |
| `--root DIR` | Overrides **only** the Claude Code transcripts root (`[sessions] live_transcripts_dir` from `kb.toml`, else `~/.claude/projects`). The other harnesses always use their real default locations — there are no per-harness root flags yet. |
| `--state S,…` | csv over `working,stalled,waiting,cold,finished,presumed_ended`. |
| `--project P` | Restrict to one project: the `project` of a row (the repository, for a worktree too), or the name of a folder. |
| `--harness H` | One value from `claude,codex,opencode,grok,omp` (rejected otherwise). Kimi support was removed: a stored legacy `kimi` row still lists, but it is no longer a filter value. |
| `--limit N` | Caps rows **per lane**, so a small limit still shows a balanced snapshot rather than letting a busy IN PROGRESS lane crowd WAITING out. |
| `--json` | Machine surface — the human table and `--json` are built from the exact same filtered/sorted rows. |
| `--no-color` | Plain output. |
| `--daemon URL` | Daemon URL override (daemon-backed mode only). |

There is **no `--watch` flag** — it was deliberately not built. For a
live stream of beat-driven transitions, pipe the event bus instead (it
does not carry `stalled`, `cold` or `presumed_ended`, which appear only
when you read `status`; see the note under Path B below):

```
kb events --follow --types session.state --json
```

For only the number of sessions that wait, on a status bar or in a script, use
`kb sessions needs` ([desktop.md](desktop.md)).

## File presence

A Claude write-tool call (`Edit`, `Write`, `MultiEdit`, `NotebookEdit`) sends
a `tool` beat that also names the file it touched, so kb-code can mark files
agents are in right now. `kb-beat.sh` sends `detail.paths` (absolute,
lexically normalised, at most 8, anything over 1024 bytes, with a control
character or with a `..` escape is dropped), plus the session's repo identity:
`detail.root` (the worktree root), `detail.project` (the basename of the
main checkout, so every worktree of one repo shares a label) and, when the
session runs in a linked worktree, `detail.worktree` (the basename of that
worktree's directory, never a path; absent for the main checkout). The identity is
computed once per session and cwd and cached under the cache dir, never on each
beat. `KB_BEAT_PATHS=0` removes all of these fields.

The daemon keeps, per session, the last 48 touches in memory only (nothing is
written to disk; a restart empties them), as paths **relative to the beat's
`root`** plus `project`; a path outside the root is dropped, and neither the
absolute path nor the root is stored. Touches older than an hour are pruned,
and a repeat touch of the same file moves to the newest position (its
timestamp is refreshed) rather than adding a row. A write-tool call
sends exactly one `tool` beat: `kb-beat-throttle.sh` forwards it past its
min-interval gate (a `KB_BEAT_HEARTBEAT=0` still silences only the ordinary
heartbeat; `KB_BEAT_PATHS=0` leaves a write tool throttled like any other
tool, since there is nothing to report). A beat whose `root` is `/` is ignored; otherwise the daemon trusts the
root the beat states and only relativises against it (attribution, not
authorization). A touch emits no event: `session.state` still fires only on a state change.

`GET /api/sessions/live-touches` serves them (`kb-live-touches/1`:
`{project, worktree?, rel, session_id, harness, state, age_secs, tool}` per touch
(`worktree` is the linked worktree's basename and is absent for the main
checkout, so the same `rel` in two worktrees is two touches), freshest
first, at most 500 with `truncated`). It rides `auth_bearer` like
`live-status` and is identical for loopback and bearer callers, because the
response cannot contain an absolute path and the caller supplies no roots.
`?project=` (repeatable, max 32) narrows it, `?max_age_secs=` defaults to 900
(clamped to 60..3600) and `?harness=` is a csv.

| Harness | File presence | Notes |
|---|---|---|
| Claude Code | yes | `Edit`/`Write`/`MultiEdit`/`NotebookEdit`, through `kb-beat-throttle.sh` on `PostToolUse`. |
| codex | yes | `apply_patch` only (the patch-in-`command` shape is from the codex docs, not observed live); the file names come from the patch headers (`PostToolUse`, `kb-beat-throttle.sh codex`). The patch text itself is never sent. |
| omp | yes, in part | `edit`/`write` with a `path` input (sent from `tool_call`, which fires before the tool runs: a path beat is pre-execution intent and can name an edit that is then refused or fails; the omp shape is from `types.ts`, not observed live). omp's hashline and apply_patch edit modes keep their paths in a text input, which is not read: those calls report no file. |
| opencode | only with a plugin edit | No in-repo opencode plugin; the README snippet forwards `edit`/`write`, and its `filePath` key is unverified against a live opencode. |
| grok | no | Its edit tool's input keys are not documented, so none are guessed. |

Known gaps: files changed through `Bash` (a `sed -i`, a formatter, a `git
checkout`) and files only read are invisible; a path reached through a symlink
that differs from the git top-level is dropped as outside the root. In a
container deployment the hook runs on the host, so the daemon only ever sees
the relative paths and the project label, never the host's directory layout.

## Wiring the beat hooks

### What's wired by default

Claude Code's own `hooks.json` (`plugins/kb-memory/hooks/hooks.json`) is
already wired for `SessionStart`/`UserPromptSubmit`/`Stop`/`StopFailure`/`SessionEnd`/
`Notification`, plus `kb-beat-throttle.sh` on `PostToolUse`, which also
carries the write-tool file-presence beat (below): an `Edit`/`Write`/
`MultiEdit`/`NotebookEdit` call skips the min-interval gate and goes straight
to `kb-beat.sh claude tool`, so one hook process tree serves each edit — the same
plugin install that wires memory recall/capture wires this too, no
extra step. The gate is the same one every capture hook already uses:
if `KB_SESSIONS_DIR` isn't set for a project, every beat script no-ops
silently (`kb` isn't configured here, so there's nothing to push to).

Every beat script is fail-open by construction: no `curl`/`jq`, no
daemon, a 404 route, a malformed payload — every path is a silent
`exit 0`. A beat can never fail a hook chain or slow down typing (the
POST itself is fire-and-forget: a detached background subshell with
`curl --max-time 2 --connect-timeout 1`).

A `turn_end` beat of Claude Code or omp also says when the turn ended in an
error: `detail.failed` is `{why: limit|server|other, until?}`, never the error
text. The kinds and the rules are in the hooks README, "A turn that ended in an
error" (`plugins/kb-memory/hooks/README.md`).

### Env vars (verified against `plugins/kb-memory/hooks/kb-beat.sh` and
`kb-beat-throttle.sh`)

| Var | Default | Effect |
|---|---|---|
| `KB_SESSIONS_DIR` | unset | **Required gate** for every beat (both scripts) — kb not configured for this project ⇒ silent no-op. Same variable the capture hooks already use. |
| `KB_BEAT` | unset | `0`/`false`/`FALSE`/`no`/`NO` kills **every** beat (lifecycle AND heartbeat), both scripts. |
| `KB_BEAT_HEARTBEAT` | unset | `0`/`false`/`FALSE`/`no`/`NO` disables **only** the `PostToolUse` mid-turn heartbeat (`kb-beat-throttle.sh`); lifecycle beats (`start`/`prompt`/`turn_end`/`end`/`blocked`, and the `unblocked` that resolves a block) keep firing. |
| `KB_BEAT_TOOLS` | unset | `0`/`false`/`FALSE`/`no`/`NO` disables only the tool-start beat (`kb-beat-pretool.sh`: Claude's `PreToolUse`, omp's `tool_call`). `KB_BEAT_HEARTBEAT=0` also silences it, since it is a mid-turn beat. |
| `KB_BEAT_TOOLS_MIN_INTERVAL_SECS` | `180` | Min seconds between tool-start beats while the SAME tool name repeats; a change of name always sends. |
| `KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS` | `180` | Min seconds between heartbeat beats for one session (`kb-beat-throttle.sh`; keyed on the time stored in a per-session marker file, since there's no capture artifact to stat here). |
| `KB_DAEMON_URL` | `http://127.0.0.1:4000` | Daemon base URL the beat POSTs to. A daemon on another machine also needs the one-line `daemon-url` file (below), or the beat goes out without the token. |
| `KB_TERM_DAEMON_URL` | unset | The daemon of the web terminals, when they have [one of their own](kb-term-install.md#terminals-on-a-daemon-of-their-own): the same beat goes there too. Loopback only. |
| `KB_TERM_TOKEN_FILE` | unset | Absolute path of a file with the token of THAT daemon. The token below never goes to it. |
| `KB_BEAT_PATH` | `/api/sessions/beat` | The beat route path. Left overridable so a future repoint doesn't require touching the script. A value that does not start with `/` is ignored. |
| `KB_BEAT_CONTENT` | unset | `0` omits `last_line` (the `Stop`-carried `last_assistant_message`, capped 240 chars; for omp the text blocks only of `session_stop`'s final message, main agent only) even when available. The daemon keeps it as one secrets-scrubbed line and drops it whole when a token survives the scrub. |
| `KB_BEAT_ASK` | unset | `0` turns off only omp's ask-form blocked beat; approvals and plan review keep raising theirs. |
| `KB_BEAT_PATHS` | unset | `0` removes `detail.tool` / `detail.paths` / `detail.root` / `detail.project` / `detail.worktree` from write-tool beats (see [File presence](#file-presence)). |
| `KB_BEAT_BACKGROUND` | unset | `0` omits `detail.background` (Claude `Stop`'s `background_tasks`, or omp's counts of in-flight subagents and background shells, by closed bucket; see [Resuming on their own](#resuming-on-their-own)) even when available. |
| `KB_BEAT_LEASE_SECS` | `900` | `lease_secs` sent with every beat. |
| `KB_TERM_ID` | unset | Set by the kb-term launcher, not by you. Echoed as the beat's top-level `term` (lowercase letters and digits, at most 32). The capture hooks save it with the session, so that `kb sessions handoff` finds the session by its terminal ([kb-term.md](kb-term.md#finding-a-session-by-its-terminal)). |
| `KB_BEAT_DRYRUN` | unset | `1` prints the JSON body to stdout instead of POSTing — no backgrounding, no curl. Used by `tests/test-beat.sh`; also a handy manual sanity check: `echo '{"session_id":"x","cwd":"/tmp"}' | KB_SESSIONS_DIR=/tmp KB_BEAT_DRYRUN=1 plugins/kb-memory/hooks/kb-beat.sh claude start`. |

The beat auth token (when present) is read from
`${XDG_CONFIG_HOME:-$HOME/.config}/kb/token` — the same file `kb token
generate`/`kb token rotate` writes (`kb token path` prints the resolved
path), and the same one every other `kb` CLI daemon call reads.

The token is sent only when `KB_DAEMON_URL` is a loopback address
(`localhost`, `127.x.x.x` or `[::1]`), or is the URL you stored in the file
`daemon-url` in that same directory. An environment variable alone is not
enough, because a repository can set one. To use a daemon on another machine,
store its URL once:

```bash
echo 'https://kb.example.com' > "${XDG_CONFIG_HOME:-$HOME/.config}/kb/daemon-url"
```

The first line must equal `KB_DAEMON_URL` (a trailing `/` does not matter).
With any other URL the beat still goes out, without the token, and one line
is written to `${XDG_CACHE_HOME:-$HOME/.cache}/kb/token-withheld.log`. The
same rule covers the recall and session-start hooks. The hooks that carry an
answer back (`kb-perm.sh`, `kb-ask.sh` and omp's permission relay) do not
contact such a URL at all: its answer would stand in for yours.

### Registering the beat for harnesses whose config lives outside this repo

Codex registration is a one-time edit to a file outside this
repo (`~/.codex/hooks.json`). The
exact snippets — including the caveat that codex has no verified
`SessionEnd` yet, so `start`/`end` stay unwired for it (its `PermissionRequest`
and `PostToolUse` entries carry blocked and file presence) — live
in [`plugins/kb-memory/hooks/README.md`](../plugins/kb-memory/hooks/README.md#codex-cli-registration)
section; don't duplicate them here, they'll drift.

opencode is the one that needs **manual** action even though the plugin
file already exists: `~/.config/opencode/plugin/kb-memory.ts` is an
operator-managed file outside this repo, and its `event` handler is
currently filtered to `session.idle` (capture) only. The exact TS diff
to widen it — mapping `session.status{busy|idle}` /
`permission.asked` / `permission.replied` to beat events — is documented
in [`plugins/kb-memory/hooks/README.md` → "opencode registration
(LSC-3 beats)"](../plugins/kb-memory/hooks/README.md#opencode-registration-lsc-3-beats).
Until you apply it, opencode sessions are visible only through
`kb sessions status --local`'s direct sqlite read (`Presumed` confidence,
"who spoke last" only — opencode keeps no durable busy/idle state
anywhere, so this ceiling is structural, not a missing feature).

Grok has no push registration to apply in this phase at all — there is
no hook payload shape for it yet. Grok sessions are visible via
`--local` (which reads `events.jsonl` directly) or, once a capture has
landed, as a Tier-0 `presumed` row in the daemon-backed default.

## Blocked on you

An agent that is stopped on a permission prompt or a question still holds
the turn, so the state stays `working` (or `stalled`); what changes is the
`blocked` flag on that row. It means that at least one question of the session is
open now. It is a presentation, not a seventh
state: the Sessions page lists those rows first under **Needs you**, the
header chip leads with `N blocked`, `kb sessions status` marks the row
`needs you: permission: <tool>`, kb-code's Home puts a line for it first in
its own "Needs you" section, and `session.state` fires when the flag flips.

**Which Claude Code Notifications block.** The hook decides (the harness
vocabulary lives in the caller). Claude Code sends `notification_type`;
only the first three rows beat `blocked`, everything else sends no beat at
all, including types added later.

| `notification_type` | Result |
|---|---|
| `permission_prompt` | `blocked` (the reason covers plan approvals and sandbox network prompts too) |
| `elicitation_dialog` | `blocked` |
| `elicitation_url_dialog` | `blocked` |
| `idle_prompt`, `auth_success`, `agent_needs_input`, `worker_permission_prompt`, `agent_completed`, `elicitation_complete`, `elicitation_response`, `plugin_notification`, any unknown type | no beat |
| none (older Claude Code) | `blocked` only if the message starts `Claude needs your permission`; anything else, no beat |

The last point fixes a live misclassification: Claude sends `idle_prompt`
about a minute after a turn ends, and the hook used to turn every
Notification into `blocked`, so an idle session flipped from `waiting` back
to `working` and later read `stalled?`. The reason text is capped at 120
characters; `detail.tool` is parsed only from the canonical
`Claude needs your permission to use <Tool>` text and only when it is a plain
tool name.

**When a question begins.** With a `blocked` beat, and never by anything else. The
daemon keeps every open question of a session (at most eight), each with one start
time for its whole life; the row shows one of them, the one the screen shows or else
the oldest, and says how many more there are (`asks_more`). A later notification of the same
question confirms it and does not start it again. A `tool` heartbeat changes
nothing, so a parallel subagent's work cannot clear a prompt nobody answered.

**When a question ends.** With the first of these, and the pages hear of it at once:

| What ends it | Which question |
|---|---|
| `unblocked` with `detail.scope: "call"` | the one of that call (`detail.call`, `detail.agent`) |
| `unblocked` with `detail.scope: "agent"` | every one of that agent |
| `unblocked` without a scope | all of the session |
| `prompt`, `turn_end` | those of the main thread, and of a background agent too, unless the session is in a kb terminal whose screen can close it |
| `start`, `end`, the end of its kb terminal | all |
| your answer on the Dispatch board, or a standing rule | the one it answers, as soon as the hook has the answer |
| the screen of its kb terminal (Claude Code) | the one whose prompt is gone |

**The screen of a kb terminal.** Claude Code has no hook between "permission
granted" and the end of the tool, and none at all when nothing ran. So while a
Claude session in a [verified kb terminal](kb-term.md#binding-a-terminal-to-a-session)
asks, the daemon looks at that screen: every second (every 3 s once the question is
ten minutes old), and shortly after somebody typed there through kb. An answer is
known within about 2 s, wherever it was given: a button of kb, a keyboard, a phone,
another device, or a terminal on the host. Only a proof closes the question: the box
one types in is the last thing on the screen and no prompt is there, in two reads at
least 300 ms apart. A cut prompt is still a question. A question whose prompt kb never
saw also stays while somebody types there through kb and while its card waits on the
Dispatch board: Claude Code may not have drawn it yet. The screen raises no question
and does not change the state, and nothing of it is kept, logged or sent. While
nobody asks, no screen is read. For omp none is ever read: it reports every answer.

**When kb is not sure.** A screen that shows neither a prompt nor the input box for
3 s (the transcript view, an editor), one that cannot be read, and a question of a
Claude Code, codex or Grok session outside a kb terminal after 30 s: the row keeps
the question and says `asks_unsure`, which the pages show as "May still be waiting
for you". It is sure again with the next look that sees something.

**Order.** The hooks send `at_ms`, the time they started. A `blocked` beat that
arrives after the end of its own call is recognised by it, for 10 s, and asks
nothing.

**A turn you stopped.** `turn_end` with `detail.stopped: true` (Esc) sets `stopped` on
the row until the next start, prompt, tool or question. It is not work that is done:
no "finished" goes to a device, a message marked "Send when done" waits for the
end of the next turn, and a held dispatch message stays held, except the one whose
own interrupt stopped the turn.

| Harness | How a question is raised and ends |
|---|---|
| Claude Code | Raised by its hooks (table above); ends by all the ways of the table above. |
| omp | Explicit events for three kinds of block: `tool_approval_requested` / `tool_approval_resolved` (the beat has the first line of the command, or the path or address, as Claude's has, else omp's reason); the `ask` form (`detail.tool: "ask"`, cleared by that call's `tool_result`; `KB_BEAT_ASK=0` turns this one off; the beat names the first question of the form only, and Up, Down and Enter answer each question and the Submit at its end from the web app: Enter takes the marked option, digits do nothing, and omp has no other way to answer it from outside); and plan review (`detail.tool: "plan_review"`, cleared by `plan_review_resolved`). They share one open-block set per session, and `unblocked` goes out when the last one closes; a subagent never touches it, and a session stop or shutdown drops it without a beat, except that a session stop keeps an open plan review: the session stays blocked until the review is answered, even if a turn starts and ends meanwhile. No plan text or form input is ever read. The operator can answer a plan review from the web app, on the Dispatch board's Needs you card: "Approve plan" runs the plan (omp's `execute` choice, which starts from a fresh context); "Keep planning" sends the operator's message, or a fixed sentence when none is typed, back as feedback. Only the plan title is sent to the daemon. If omp refuses the choice (the option is disabled or not offered for that plan), nothing happens in omp and the review stays open at the terminal, although the card is gone. |
| opencode | Only if its README plugin snippet is applied. |
| codex | `PermissionRequest` hook raises it; ends with the `unblocked` of the next `PostToolUse`, a prompt, or turn end; its screen is not read. Needs the hook entries in `~/.codex/hooks.json` (README). |
| Grok | A `permission_prompt` Notification raises it; ends by the same beats as for Claude; its screen is not read. Needs a hook file the operator adds (README); grok has no grant event. |

**Honest gaps.**

- Outside a kb terminal nothing tells of your answer before the tool has ended.
  Claude Code, codex and Grok keep "Needs you" until then, and after 30 s the row says
  that kb is not sure. A denied prompt ends there at your next prompt or at turn end.
- In a kb terminal the same holds for codex and Grok: kb knows the look of the
  prompts of Claude Code only.
- An answer is known about 2 s after it, not at once: that is how long two looks
  take. While a view covers the whole screen of the terminal (the transcript,
  an editor) kb cannot see it and says that it is not sure.
- With an older hook, which names no call, two questions that one agent asks at the
  same time are one for kb: it shows the newer.
- A prompt you answer within about 6 seconds may never notify, so it may never
  show.
- Files changed through a shell command are invisible on every harness.
- A daemon restart loses the flag for some seconds (the registry is in
  memory; Tier-0 rows are never blocked), then the programs are asked, see
  [After a restart of the daemon](#after-a-restart-of-the-daemon).
- Eight hours of silence ends the claim: the row becomes `presumed_ended`
  and leaves the lane. In a kb terminal it does not take that long: the row
  becomes `finished` as soon as the daemon learns that the terminal the
  session is bound to has ended. A kill or the terminal's `exit` frame says so
  at once. A program that exits or crashes leaves its pane behind and sends
  nothing, so the daemon sees it in the next list of terminals; while a page
  shows a turn that has been quiet for five minutes, it asks for one at most
  every five minutes. A session resumed meanwhile in another terminal or
  outside kb is not touched, and a later beat makes the row live again. A
  session outside a kb terminal still waits out the eight hours.

## Notification, without writing daemon code

kb has one sanctioned outbound path — the `[webhooks]` event→URL bridge
(see [`configuration.md` → `[webhooks]`](configuration.md#webhooks)) —
and one machine-readable event stream (`kb events --follow`). The
`session.state` SSE kind (fires **only on a change of the derived
view `(state, blocked)`, of the pending request's fingerprint or of the open questions**, never per beat) is what either path subscribes to. No new outbound code
was written for this: both routes below are configuration, or a small
example script, never a daemon change — kb's own recorded posture is
"no push mechanics in the daemon" (see README → Non-goals), and building
an ntfy client into kb would cross it.

The payload on `session.state` is deliberately small:
`{session_id, harness, state, holder, project, since_unix, blocked,
blocked_tool?, request_kind?, agents_working?, asked_unix?, asks_unsure?, stopped?, resent?}` —
`blocked_tool` is a validated tool-name token and appears only while blocked;
`asked_unix`, also only while blocked, is when the shown question was asked, the same in
every event about it; `asks_unsure: true` says that kb cannot see whether it still waits;
`stopped: true` that you stopped the turn; `resent: true` marks what a session said again after a
restart of the daemon (the `[webhooks]` bridge leaves such an event out; a script
on the event stream should too); `request_kind` is the closed word `permission|question|plan`
and never any request text. There is **no** `title`/`last_line`/`detail_reason`
(those only ever ride the request/response bodies, never the broadcast). It
fires on a change of `(state, blocked)`, so becoming blocked or unblocked
is its own event even though the state stays `working`. It also fires when
the session told you something (`kb tell`, nothing in the payload says so) and when
only the pending request or the shown question changes on an already-blocked row, so a second
`blocked` frame can follow the first: a webhook or ntfy consumer should
de-duplicate on `session_id` plus `asked_unix`. Because it fires
only when a beat arrives, a question ends or the session's kb terminal ends, its `state` is only
`working`, `waiting` or `finished`, but for the end of a question, which tells the
state as it stands then (see the note under Path B).

This example assumes you already run delivery infrastructure such as ntfy
(`https://ntfy.example.com`, default access `deny-all` — publishing needs a
token or an explicit per-topic grant) fronted by a reverse proxy, possibly
alongside Alertmanager webhooking into its own topic for infra alerts.
Session notifications should use their **own** ntfy topic (e.g.
`kb-sessions`), separate from any topic Alertmanager owns.

### Path A — kb's own `[webhooks]` bridge

```toml
[webhooks]
url = "https://ntfy.example.com/kb-sessions"
types = ["session.state"]
timeout_ms = 3000
# allow_private = true   # only if this URL resolves to an RFC1918/LAN address
#                         # from the daemon's own network namespace — public
#                         # unicast (the normal case for a Traefik-fronted
#                         # public domain) needs nothing extra.
```

Fields verified against `WebhooksSection`
(`crates/kb-core/src/config.rs`): `url` (required, `http`/`https` only),
`types` (exact-match allowlist on the event envelope's `type` — there is
no payload-level filter, so this forwards **every** `session.state`
transition matching the type, not just `waiting`; blocked and unblocked edges
are forwarded too), `timeout_ms`
(default 5000), `allow_private` (default `false`; loopback + public
unicast always pass, link-local/metadata/multicast are refused even with
it on — see `crates/kb-core/src/webhook_url.rs`).

Like the event stream it subscribes to, this bridge only sees beat-driven
`session.state` events, so it cannot deliver `stalled`, `cold` or
`presumed_ended` either (see the note under Path B).

**Two real limits to know before you rely on this path:**

1. **`[webhooks]` has no header/auth field** (`url`/`types`/`timeout_ms`/
   `allow_private` is the whole struct) — it can only reach an endpoint
   that accepts an unauthenticated POST. Against a `deny-all` ntfy
   instance, that means granting anonymous **write-only** access
   to the one dedicated topic (never loosening the server default),
   mirroring the pattern ntfy itself documents for UnifiedPush:
   ```
   docker exec <ntfy-container> ntfy access '*' kb-sessions write-only
   ```
   This does not affect any other topic (`alerts` stays deny-all); a
   read stays refused (`write-only`, not `rw`).
2. **The notification body is the raw event envelope**, not a rendered
   message. kb POSTs `{v, id, type, ts, payload}` as
   `Content-Type: application/json` to the exact configured URL — since
   that URL is topic-suffixed (not ntfy's root), ntfy treats the whole
   request body as literal message text (ntfy's "publish as JSON"
   shortcut only triggers on a POST to the **root** URL with a `topic`
   key in the body, which this isn't). The phone buzzes with the raw
   JSON blob as the message and the topic's short URL as the title
   (ntfy's own default when no `Title`/`X-Title` header is sent — kb's
   bridge sends none). Functional, honest, and zero daemon code — but
   not pretty, and not filtered to "only tell me when I'm the
   bottleneck". For that, use Path B.

Per [`configuration.md`](configuration.md#webhooks)'s existing caveat:
the bridge is **fire-and-forget and eventually-consistent** — a slow or
unreachable receiver makes the subscriber lag and drop events, never
back-pressures the daemon. Never build a synchronous decision on it.

### Path B — the shell one-liner (filtered, readable, your own auth)

```bash
kb events --follow --types session.state --json \
  | jq --unbuffered -r '
      select(.payload.blocked == true or .payload.state == "waiting") |
      if .payload.blocked == true
      then "\(.payload.project // "?") · \(.payload.harness) session \(.payload.session_id[0:8]) needs your permission (\(.payload.blocked_tool // "prompt"))"
      else "\(.payload.project // "?") · \(.payload.harness) session \(.payload.session_id[0:8]) is waiting on you"
      end
    ' \
  | while IFS= read -r line; do
      curl -fsS \
        -H "Authorization: Bearer $NTFY_TOKEN" \
        -H "Title: kb session waiting" \
        -H "Priority: default" \
        -d "$line" \
        "https://ntfy.example.com/kb-sessions"
    done
```

`kb events --help`-verified flags used: `--follow` (required — the only
mode today), `--types` (comma-separated globs, server-side filtered),
`--json` (NDJSON envelopes `{id, type, ts, v, payload}` instead of the
human one-line form). `$NTFY_TOKEN` is a per-user ntfy access token
(`docker exec <ntfy-container> ntfy token add <user>`, per your ntfy
deployment's own token-rotation instructions) — never hardcode it in the script; export
it in the shell/systemd-unit environment that runs this loop. Because
this path shapes the message itself (via `jq`) and authenticates with a
real token, it doesn't need ntfy's deny-all loosened at all, and it can
filter to exactly the transitions worth a buzz (`waiting`, or a blocked
prompt, as the script above does).

**This stream cannot tell you that a session outside a kb terminal silently
died.** `session.state` fires only when a beat arrives, or with `finished` when
the kb terminal the session is bound to ends, so its `state` is
`working`, `waiting` or `finished`; when the daemon itself finds that a question is
over it can be the `stalled` or `cold` of that moment. Silence escalation (`stalled` after 45 min, `cold` and
`presumed_ended` after 8h) is computed when you read
`GET /api/sessions/live-status` or run `kb sessions status`, and no event
is emitted when it happens, so a filter on `.payload.state == "presumed_ended"`
(or `"stalled"`, or `"cold"`) never matches. To hear about a silent death,
poll the read surface from a timer instead:

```
kb sessions status --state stalled,presumed_ended --json
```

It returns the rows in that state right now (a flat JSON array; each row
has `session_id` and `state`), not transitions, and a `presumed_ended` row
stays listed for days (until 7 days after its last beat, when the
registry's TTL drops it, or until the daemon restarts), so remember which `session_id`s you have already been
told about.

This inherits `kb events --follow`'s own reconnect discipline
(`Last-Event-ID` resume + exponential backoff) — it survives a daemon
restart without missing a beat past the one in flight, unlike Path A's
best-effort broadcast.

### Which path to use

Path A is the zero-script option, sanctioned entirely by configuration —
reach for it first if "every state transition buzzes as raw JSON" is
acceptable (e.g. as a coarse liveness feed, or while testing that the
wiring works at all). Path B is a few extra lines but gives you a
filtered, human-readable message over your own authenticated channel —
reach for it for the actual "ping me only when I'm the bottleneck" use
case the design set out to satisfy.

## See also

- [`architecture-invariants.md` §11](architecture-invariants.md) — the
  full LSC amendment: the two-axis model, the abandon horizon, the
  in-memory registry + Tier-0 degraded view, and the posture rationale
  for why `/beat`/`/live-status` are `auth_bearer` while `/presence`/
  `/{id}/live` stay loopback-only.
- [`http-api.md`](http-api.md) — `POST /api/sessions/beat`,
  `GET /api/sessions/live-status`, `GET /api/sessions/live-touches`.
- [`docs/research/kb-live-sessions-cockpit-2026-08.html`](research/kb-live-sessions-cockpit-2026-08.html) —
  the design round: harness-by-harness evidence, the wire contract, and
  the refusals (no control surface, no persisted state, no per-user
  scoping). Its "no control surface" refusal is amended, not repealed:
  see the paragraph at the top of this page and the KT amendment in
  architecture-invariants #11.
- [`configuration.md` → `[webhooks]`](configuration.md#webhooks) — the
  full field reference and SSRF policy behind Path A.
- [`plugins/kb-memory/hooks/README.md`](../plugins/kb-memory/hooks/README.md) —
  every hook's full behavior, including `kb-beat.sh`/`kb-beat-throttle.sh`'s
  own table rows and the codex/opencode registration snippets.
