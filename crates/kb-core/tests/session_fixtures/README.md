# Session-transcript golden fixtures

**Every fixture in this directory is SYNTHETIC.** Each one is hand-authored (or
generated from a hand-authored script): the record *shapes* — record kinds,
field names, block layouts, wrapper envelopes, `parentUuid` chains — copy real
Claude Code captures, and **none of the content does**. Every prompt, path,
title, commit subject, tool argument and tool output below was invented for the
fixture.

**Rule for this whole directory: never paste real transcript content into the
repo.** kb is public; a captured `~/.claude/projects/*/*.jsonl` is not. Read a
real capture to learn a shape, then re-type the shape with invented text — the
way every fixture here was authored. This rule is also quoted by
`../coderef_fixtures/README.md`.

Two sets live here, split by which engine they pin:

- **`synthetic-*.jsonl`** — the `session-view/1` engine (`sessions/view.rs`),
  consumed by `../session_closure.rs`, `sessions/view.rs`'s own test module and
  `session_render_tests.rs`.
- **the five digest-pipeline fixtures** (`tiny-noop`, `tiny-rate-limited`,
  `subagent-delegation`, `ask-user-question`, `tool-heavy-research`) — the
  digest pipeline (`parse_session_html_full` → `session_digest` /
  `session_digest_excerpt`), pinned by `../session_digest_snapshots.rs`, plus
  the terminal reader in `kb-cli`'s `commands/session_read.rs`.

## Synthetic shape fixtures (sessions-rethink W0)

| fixture | records | shape it models | closure |
|---|---|---|---|
| `synthetic-workflow-heavy.jsonl` | 40 | the workflow/subagent session: `Workflow`/`TaskCreate`/`TaskUpdate`/`TaskOutput` tool_use, `<task-notification>` user records, a sidechain lane, requestId-split assistant events (empty thinking + prose + tool_use under one `requestId`), `[mode]`/`permission-mode`/`ai-title`/`last-prompt`/`queue-operation` metadata, a hook attachment, a `file-history-snapshot`, a `git commit` Bash call | the invented closing summary, followed by a ghost empty-thinking fragment (the requestId-shatter tail the extractor must reach back through) |
| `synthetic-kb-commands.jsonl` | 24 | the kb-command session: `kb recall` / `kb search` / `kb remember` / `kb recollect` Bash calls with their outputs, `hook_additional_context` recall injections | the substantial closing wins over the later terse "Tests green." one-liner; the capture ends on a tool_result |
| `synthetic-husk.jsonl` | 6 | the trivial husk (P10): `[mode]` + caveat + `/clear` + a queued-command attachment, no assistant turn at all | `None` |
| `synthetic-images.jsonl` | 15 | the picture-reference session (T20): a human text+image turn (base64), an assistant blob_ref image, an unrecognised image shape (legacy literal), a `Read` tool_result carrying text+base64 (raw elided), a `Bash` tool_result carrying text+blob_ref, a sized blob_ref image, an image-only user message (no turn), and a text-only `Grep` result (raw byte-identical) | the invented substantial closing prose; the image never becomes the outcome |

## The digest-pipeline set

Each of these five is parsed through the FULL digest pipeline the daemon runs —
`parse_session_html_full` (the kb-capture.sh envelope) → `session_digest` /
`session_digest_excerpt` — and the result is pinned with an insta snapshot in
`../snapshots/session_digest_snapshots__digest_*.snap`. The same five are
re-rendered through the `session-view/1` engine by `kb-cli`'s
`session_read.rs` tests (header, turn window, `--full`, `--turn`, `--grep`).

| fixture | records | what it exercises |
|---|---|---|
| `tiny-noop.jsonl` | 7 | the degenerate session: a bare `/clear`, no assistant turn, no `first_user_prompt`, no model, a `hook_cancelled` attachment, an empty `file-history-snapshot`. The digest degrades to `project: … branch: …` and an EMPTY excerpt |
| `tiny-rate-limited.jsonl` | 18 | a tiny session whose only assistant record is harness-synthesised: `isApiErrorMessage: true` + `model:"<synthetic>"` — it sets `model` but must NEVER become the closure (no `closed:` line). Eight attachment kinds incl. `skill_listing` and two `hook_additional_context` recall injections; no `ai-title` record |
| `subagent-delegation.jsonl` | 53 | ONE completed (synchronous) delegation via `tool_use name:"Agent"` — **not** `"Task"` (see the GC-B8 defects below) — whose `toolUseResult` carries `totalTokens`/`totalToolUseCount`/`toolStats.editFileCount`; a heredoc `git commit -m "$(cat <<'EOF' …)" && git push` whose SUBJECT must come from the heredoc body; one `is_error` tool_result; a populated `file-history-snapshot` (the authoritative edited set); a second `cwd` in the modal tally |
| `ask-user-question.jsonl` | 38 | THREE genuine `AskUserQuestion` steering decisions (one `tool_use`; the paired `toolUseResult` carries `questions[]` + `answers{}`, and the ORDER comes from `questions[]`), plus THREE completed subagent delegations summed together |
| `tool-heavy-research.jsonl` | 75 | the tool-heavy research turn: TWO **async** (`status:"async_launched"`) Agent launches that must land in `subagent_launched_unstatted` and never contribute a zero-valued `subagent_count`; a `WebFetch`; two `kb search` Bash calls; a `Skill` invocation; `ToolSearch`/`TaskCreate`/`TaskUpdate`/`Write`/`Edit`/`Read`; four `is_error` results; a first prompt longer than `PROMPT_PREVIEW_MAX_CHARS` (so the 200-char truncation is exercised); two human turns |

### The evidence fixture (OL IDEA3)

| fixture | records | what it exercises |
|---|---|---|
| `verify-after-edit.jsonl` | 12 | the session evidence card (`sessions::checks`): `Edit` -> a wrapped, PIPED `cargo test -p widget 2>&1 \| tail -5` whose `test result: ok.` line decides (the exit status is `tail`'s) -> `Edit` -> a BACKGROUND `cargo clippy` settled by a `<task-notification>` -> a closing text that names only one of the two edited files. Consumed by `../session_checks.rs`; also one of the six fixtures the R1 digest isolation pin runs over |

### The omp fixtures (OMP-CORE)

Two already-translated captures of the omp capture adapter (an `adapter-meta`
first line carrying `harness: "omp"`, Claude-named tool calls, an event-level
`toolUseResult` on answered asks, `harness_exit` as the LAST key of a failed
bash `tool_result` block). Invented text, invented ids and paths throughout.

| fixture | records | what it exercises |
|---|---|---|
| `omp-ask-exit.jsonl` | 8 | one options ask (answered), a failing `cargo test -p demo` whose result block carries `harness_exit: 101` and no output marker (a certain Fail with basis exit; with the key stripped, Unknown), and a synthetic `[compaction]` assistant message. Consumed by `../session_checks.rs` and `../session_digest_snapshots.rs` |
| `omp-ask-shapes.jsonl` | 11 | the other ask shapes: options plus operator-typed text appended as the LAST answer, one question per html legend, and a trailing UNANSWERED ask (pending in `conversation()` and in `SessionStats`); a passing `cargo test` with no key (Pass by output) and a `cargo clippy` error result with no code (Unknown, never a Fail by exit). Consumed by `../session_checks.rs` and `../session_digest_snapshots.rs` |

### The messages between sessions fixture (PEERMSG)

| fixture | records | what it exercises |
|---|---|---|
| `peer-messages.jsonl` | 16 | messages between two sessions (`Item::PeerMessage`, `sessions/peer.rs`): one received as an `isMeta` user record with `origin.kind: "peer"`, one that came while the agent worked (a `queued_command` attachment), one that nothing answered before the person wrote; one sent to an address and one to a name (the result carries `msg_id`); a message to a helper (its result has a `pin` and no `msg_id`) and the helper's own answer (`senderTaskId`, `handback`), which are none. Consumed by `sessions/peer.rs`, the chunking golden in `sessions/view.rs` and `session_render_tests.rs` |

### The typed tool view fixture (TOOLVIEW)

| fixture | records | what it exercises |
|---|---|---|
| `typed-tool-views.jsonl` | 26 | the typed reading of a tool call (`ToolView` in `sessions/view.rs`), thirteen calls: an `Edit` whose event-level `toolUseResult` carries a `structuredPatch` (the real hunk), an `Edit` with no structured result (the call-time hunk synthesized from `old_string`/`new_string`), a `MultiEdit` (one synthesized hunk per edit), a `Write` with a `structuredPatch`, a failing `Bash` whose result block carries `harness_exit: 101`, an interrupted `Bash`, a background `Bash`, a `TodoWrite`, an `Agent` call whose result carries `agentId`/`status`/`totalToolUseCount`/`totalTokens`/`totalDurationMs`, an omp-shaped `Edit` result with a two-hunk `ompDiff`, an omp-shaped `todo` result with `ompTodos` (one entry with an empty phase and status), and one record holding TWO tool_results plus an event-level `toolUseResult`, which must upgrade neither call. Consumed by `sessions/view.rs`'s own test module (each view's fields and the `view_append` equivalence across chunk sizes) |

### Properties the consumers actually assert

The snapshots pin everything, but three test files assert *values* directly —
change a fixture and these break first:

- `sessions.rs::activity_subagent_stats_from_transcript_fixtures` — `subagent-delegation`
  = 1 completed delegation, 98,275 tokens, 40 tool calls, 0 files edited, 0
  unstatted · `tool-heavy-research` = 0 completed, 0 tokens, 2 unstatted ·
  `ask-user-question` = 3 completed, 42,968 + 52,473 + 65,620 tokens, 28 + 27 +
  35 tool calls, 0 unstatted.
- `session_digest_snapshots.rs` — every fixture is valid JSONL (one JSON value
  per non-empty line) and the pipeline is deterministic across a repeat parse.
- `kb-cli`'s `session_read.rs` — every fixture renders non-empty and
  deterministically; `ask-user-question` has at least one human turn with prose
  (the outline's first row backs the `--grep` test); `tool-heavy-research` has
  at least five turns (the tail-window test needs something to elide);
  `tiny-noop` renders no "not shown" note and answers a non-matching `--grep`
  with `no turn matches --grep`.

### Why they are synthetic (2026-09)

This set used to be five REAL Claude Code transcripts, truncated to a
representative line prefix and run through `session_scrub::scrub_transcript`
(`secrets` + `paths` layers). A path/secret scrub is not an entropy pass: the
operator's own prompts, project names, skill listings, injected memories and
hostnames all survived it. They were replaced wholesale with the synthetic set
described above — the same rule the `synthetic-*.jsonl` set has always followed.
Record counts, session ids and digest text therefore all changed, and the five
`session_digest_snapshots__digest_*.snap` snapshots were re-recorded against the
new fixtures. What did NOT change is the set of *properties* pinned above: each
replacement was authored to keep the shape, and the asserted subagent numbers
are byte-for-byte the ones the previous set carried.

Regenerate or extend by editing the JSONL directly (one JSON value per line;
`every_fixture_is_valid_jsonl` / `synthetic_fixtures_are_valid_jsonl` pin
validity), then re-record the snapshots with `INSTA_UPDATE=always cargo test -p
kb-core --test session_digest_snapshots`.

## Defects this fixture set surfaced — FIXED by GC-B8 (commit `cd2782de`)

These were found by reading real captures during the GC-C1 pass; GC-B8 fixed all
three and re-recorded the affected snapshots, so the snapshots pin the
**correct** behavior. The synthetic set keeps the shapes that expose them:

- **Entropy-layer JSON corruption** — `scrub_transcript` with `entropy: true`
  corrupted lines into invalid JSON. Root cause: the entropy regex's char class
  included `/`, so when a high-entropy run began immediately after a
  JSON-escaped `\/`, the replacement swallowed the `/` but left the preceding
  `\` dangling, producing an invalid `\[` escape. **Fixed**: `/` is excluded
  from the run char class (a `/` inside a real secret just splits one match into
  two, each still redacted once it clears the length floor).
- **The "subagent iceberg" (`session-memory-deep-review-2026-07.html`)** — real
  transcripts from this Claude Code build name the subagent-launching tool call
  `"Agent"`, never `"Task"`, so `sessions::classify_research`'s `"Task" => …`
  match arm never fired against real data and every subagent delegation was
  invisible to the digest (`research` came back `[]`/undercounted). **Fixed**:
  the match is version-tolerant (`"Task" | "Agent"`). `subagent-delegation.jsonl`
  and `tool-heavy-research.jsonl` both still say `"Agent"` — do not "modernise"
  them to `"Task"`, that is the regression they pin.
- **Commit-subject corruption (review's B5)** — a heredoc commit form
  (`git commit -m "$(cat <<'EOF' … )"`) had its `subject` recorded as the literal
  string `"$(cat <<'EOF'"` rather than the message. **Fixed**:
  `extract_commit_message` threads the full multi-line command through and parses
  the heredoc body's first non-empty line as the subject (covering `<<EOF` /
  `<<'EOF'` / `<<"EOF"`; the plain `-m "subject"` fast path unchanged).
  `subagent-delegation.jsonl` keeps the heredoc form for exactly this reason.
