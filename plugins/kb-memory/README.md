# kb-memory

Claude Code memory via the kb daemon. Three surfaces:

- **Hooks** (`hooks/`) — deterministic, **LLM-free** hooks (the plugin's
  `hooks.json` registers 24 commands on 15 events) that wire kb in
  as Claude Code's memory. The core four are: `UserPromptSubmit` recall, `SessionStart` protocol
  re-injection, verbatim `Stop`-hook transcript capture, and a `Stop`-hook
  reminder to save durable facts when commits were made since the last saved
  memory. The same corpus also serves other coding-agent harnesses — Codex,
  opencode, Grok Build, and omp (Oh My Pi) — via per-harness
  capture/nudge adapters and, for omp, a TS extension (`kb-omp.ts`) plus
  `install-omp-hooks.sh`. Full detail, install modes, and the memory protocol
  are in [`hooks/README.md`](hooks/README.md). For omp, one step: run that
  script (it also links the skills and commands below for omp), fast-forward
  the checkout to update, and restart the omp sessions. For Claude Code,
  update the plugin (`/plugin update kb-memory@kb-plugins`); running Claude
  sessions keep the old hooks until they restart.
- **`/kb-distill`** (`skills/kb-distill/SKILL.md`) — the episodic→semantic
  bridge: distills one captured session (or a `--since` window) into 1–3
  durable, provenance-stamped memories — what was decided, what shipped, what
  failed and why. Quality-gated (outcome + why + citation required), deduped
  against existing memory (`kb recall --no-floor`, `--supersedes` on overlap),
  idempotent (`--session-id` stamps lift `memory_count`, so re-runs skip),
  `--dry-run` supported. Write vocabulary is ADD/SUPERSEDE only — it never
  runs `kb forget`; corpus-wide merges stay with `/kb-reflect` (human-gated).
- **`/kb-verify`** (`skills/kb-verify/SKILL.md`, CT-C2) — does memory still
  match the code? Sweeps code-citing memories through kb-code's doclens
  (fresh resolution, never cached — invariant #2) and files dated
  `[kb-drift]` comments on citations that no longer resolve (one open
  comment per (memory, path), re-runs are no-ops), plus a born-stale check
  and an escalation path to `kb memory flag` when the FACT itself is wrong.
  Write vocabulary is COMMENT/FLAG only — never `forget`/`--supersedes`.
  `--dry-run` supported.
- **`/kb-weekly`** (`skills/kb-weekly/SKILL.md`) — one project's ledger (a
  week — or any N-day window — of sessions/commits/decisions/research)
  turned into a short narrative "week in review" note: facts from
  `GET /api/sessions/ledger` (daemon-computed, LLM-free), prose from the
  agent, saved back as a kb note in the sessions corpus.
- **`/kb-slate-tidy`** (`skills/kb-slate-tidy/SKILL.md`) — housekeeping for a
  project's `kb slate` board (see [`docs/slate.md`](../../docs/slate.md)): reads
  `kb slate open --all --json` plus `history`, drops noise the running session
  or a presumed-ended session authored (NEVER a live other session's
  `now`/`warn`/`take`/`hand`), merges near-duplicate `found`s with
  `--supersedes`, and closes (`done`) asks whose asker's session has ended.
  Every action is an ordinary attributed slate post — no separate "tidy
  report" kind exists.
- **`/kb-slate-distill`** (`skills/kb-slate-distill/SKILL.md`) — the slate's
  own episodic→semantic bridge: reads a closed or rotated slate's posts
  (current generation via the API, archived generations by reading
  `ledger.<gen>.jsonl` directly — the one sanctioned read-only exception,
  since no route serves them) and writes 1-5 `kb remember` memories
  (decisions plus the `tried` dead ends with their reasons), one narrative
  note, and a dated plan-file Status line. Same write discipline as
  `/kb-distill`: ADD/SUPERSEDE only, dedup via `kb recall`, provenance-linked.
- **`/kb-upkeep`** (`skills/kb-upkeep/SKILL.md`) — one bounded pass over
  what `kb chores` lists: at most 3 sessions distilled into `kb propose`
  candidates (never `kb remember`); the slate and memory triage are reported,
  not changed. `--dry-run` supported. It can run
  [on a timer](#running-upkeep-on-a-timer).
- **Weekly care of the memories** ([`care/`](care/README.md)) — a program for a
  systemd timer, not a skill: once a week at most three proposals (a memory that is
  wrong, one that a newer one covers, one worth keeping), each answered with one press
  on the Memory page or in the Inbox. The model it asks has no tools.
- **`/kb-browser`** (`skills/kb-browser/SKILL.md`) — for an agent that uses a
  browser in a kb terminal: when to let the person log in there, what to write in
  the question so that it gets its button, and what to do after they gave it back
  (see [The shared browser](../../docs/kb-term.md#the-shared-browser)).
- **`/kb-setup`** (`commands/kb-setup.md`) — a guided first-run bootstrap. It
  checks `kb` on PATH (offering [`scripts/install.sh`](../../scripts/install.sh)
  if missing), checks a daemon with `kb status`, and — after your approval —
  writes a minimal `~/.config/kb/kb.toml` with a **memory** corpus (global) and
  a **sessions** corpus, creates their dirs, starts the daemon, and verifies.
  Stepwise with user-visible checkpoints; it stops before writing or starting
  anything.

## Quick start

```
/plugin marketplace add nicolasacchi/kb
/plugin install kb-memory@kb-plugins
/kb-setup
```

`/kb-setup` gets you from nothing to a running daemon with memory + sessions
corpora. Then enable the hooks (they ship with this plugin) for automatic
recall/capture, paste [`hooks/CLAUDE.memory.md`](hooks/CLAUDE.memory.md) into
your project's `CLAUDE.md`, distill finished sessions into durable facts with
`/kb-distill` (this plugin — the Stop-hook nudge tells you when), and
consolidate corpus-wide later with `/kb-reflect` (the `kb-reflect` plugin).

## Running upkeep on a timer

For a few questions a week and nothing else, take the
[weekly care](care/README.md): it costs less and needs no permission list. This is for
who wants the whole distill queue worked through.

Try it by hand first: `/kb-upkeep --dry-run`. The skill asks for Sonnet in
its frontmatter (`model: sonnet`), so a timed run does not use your larger
model.

**With kb's web terminal.** In **New session**, pick Claude and a project
folder, use `/kb-memory:kb-upkeep --kb <memory-corpus>` as the first prompt,
then **Save this launch** with **Start by itself at a set time**. See
[saved launches](../../docs/kb-term.md#open-it-on-the-web). The terminal stays
open and counts for `[terminal] max_terms`: read it, then end it. It runs with
your own Claude Code permissions, not the list below: in the default mode a
permission question waits there for you; do not use it with permission checks
turned off.

**With cron**, on any machine that has `claude`, `kb` and a reachable daemon
(`KB_DAEMON_URL` when it is not local), save this script, make it executable
and call it from the crontab:

```sh
#!/bin/sh
# ~/bin/kb-upkeep.sh
cd "$HOME/your-project" || exit 1
exec claude -p "/kb-memory:kb-upkeep --kb <memory-corpus>" \
  --model sonnet --permission-mode dontAsk \
  --tools "Bash,Read,Edit,Write,Skill" \
  --allowedTools \
  "Skill(kb-memory:kb-distill *)" \
  "Read(~/.local/state/kb-upkeep/seen)" \
  "Edit(~/.local/state/kb-upkeep/seen)" \
  "Bash(kb chores *)" \
  "Bash(kb proposals list *)" \
  "Bash(kb propose *)" \
  "Bash(kb sessions list *)" \
  "Bash(kb sessions show *)" \
  "Bash(kb context *)" \
  "Bash(kb search *)" \
  "Bash(kb slate open *)" \
  "Bash(kb memory triage *)" \
  --disallowedTools \
  "Bash(kb remember *)" \
  "Bash(kb forget *)" \
  "Bash(kb proposals approve *)" \
  "Bash(kb proposals reject *)" \
  "Bash(kb *--daemon*)"
```

```
30 7 * * * "$HOME/bin/kb-upkeep.sh" >> "$HOME/.local/state/kb-upkeep.log" 2>&1
```

- Replace `<memory-corpus>` with the corpus that holds your memories. Without
  `--kb`, a run on a daemon with several kbs may queue nothing.
- Cron has a short `PATH`: set it in the crontab so that `claude` and `kb` are
  found.
- The folder decides which project's slate is reported.
- Run one upkeep job per machine at a time.

The run reads captured session text with nobody watching, so it may run only
the `kb` commands listed. `dontAsk` refuses whatever would need your approval,
but Claude Code still reads files in the working folder and runs its built-in
read-only commands (`cat`, `grep`, `ls`) without asking. Start it in a folder
with no secret files, or deny reading them in your settings. Approving stays
with you: candidates wait in `kb proposals` and in the web inbox. Do not
shorten the list to `Bash(kb *)`: that would let the run approve its own
candidates, or share and delete. Allow rules in your own Claude Code settings
still apply on top of this list. The deny list holds even against those, but
it names only the memory writes and `--daemon`, which could send text to
another server. A candidate that quotes `--daemon` is refused too, and
reported.

## Prerequisites

- `kb` + `kb-embedder` on PATH — build from source, or
  `curl -fsSL https://raw.githubusercontent.com/nicolasacchi/kb/main/scripts/install.sh | sh`.
- `jq` (used by the hooks).

See [`hooks/README.md`](hooks/README.md) for daemon topology options
(one-per-project vs. one shared docker daemon), `KB_DAEMON_URL` /
`KB_SESSIONS_DIR`, and the manual (settings.json) install path.
