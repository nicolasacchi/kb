# Pause to free memory

When the host runs short of memory, kb can stop one idle terminal on purpose,
before the host's out-of-memory killer picks a victim blindly. The terminal
stays in the hub as a row that says it was paused to make room, and one tap on
Resume brings the same session back under the same terminal id.

This page is the operator guide: the vocabulary, what is and is not paused, how
to turn it on, how to resume and pin, how to tune and watch it, the host drill,
the rollout checklist and the rollback. The surface itself is documented where
it lives: routes in [`http-api.md`](http-api.md), the `[terminal.pause]` keys in
[`configuration.md`](configuration.md), the terminal tier in
[`kb-term.md`](kb-term.md), and the invariant text in
[`architecture-invariants.md`](architecture-invariants.md) (#4, #6, #11, #13,
#23 and #24 carry the amendments).

## What it does

Three words, three tones, used everywhere (hub, terminal page, notifications):

| Word | Tone | Meaning |
|---|---|---|
| **Paused** | calm | kb chose to stop it to free memory (or you chose, from the menu). Resumable. |
| **Stopped by the out-of-memory killer** | warning | The host chose. Written only from a systemd or kernel fact, never guessed. Resumable. |
| **Ended** | neutral | The session finished on its own. |

A pause is a graceful stop of a whole terminal: the harness gets its own exit
keys, then the unit's control group is stopped. A paused terminal holds no
process at all, which is the point: all of its memory, tool children and
in-process subagents included, comes back. Nothing is frozen and nothing is
resumed automatically.

What is lost, and the card says so: background processes, running dev servers,
open shells and any subagent that was still running. Files in the working
directory stay on disk, and the card flags a working directory with uncommitted
changes. The conversation itself is the harness's own session and is resumed by
its session id.

What it never does:

- It never pauses a session that is working, waiting on a question, blocked on
  an approval or a plan, or has anything running in the background. When memory
  is tight and nothing is idle, kb says so (`Memory is tight and nothing idle
  can be paused`) and the host's killer remains the backstop.
- It never limits how many terminals you can have and never gates a launch. A
  paused row does not count toward `max_terms`, and Resume never refuses
  because memory is tight.
- It never resumes anything by itself, not after a pause and not after a reboot.
- It never reads prompt or transcript text to decide. Only ids, enums, counts
  and bytes are used.

## When a terminal is eligible

All of these must hold (the daemon decides from its own data, and the runner
re-checks the host-side half at the moment of the pause):

1. The terminal is bound to a verified session and the registry has seen a live
   beat from it since the daemon started (a row rebuilt after a restart is never
   eligible until its next beat).
2. The human holds the turn (Waiting or Cold) and it has been silent for
   `idle_secs` (30 min; 10 min after 5 min of unrelieved pressure).
3. No pending question, approval or plan review.
4. **The harness reports its in-flight background work, and the total is zero.**
   See the table below.
5. No dispatch act in flight to or from the terminal and no queued draft.
6. It is not pinned (Keep running), was not resumed in the last hour, and has
   been up at least 10 minutes.
7. Resume is provable (a harness with resume arguments, a verified session id,
   a working directory that exists). A plain shell terminal is never eligible.
8. Pausing would free at least `min_gain_mib` (512) of anonymous memory.
9. Runner side: nobody is looking at it or typing in it (5 min), it is not
   burning CPU, the foreground command in the pane is the harness itself
   (a shell or `tail -f` in the pane vetoes), exactly one pane, an empty prompt
   line.

### Which harnesses pause automatically

| Harness | Automatic pause | Why |
|---|---|---|
| claude | yes | The Stop hook reports `background_tasks`; kb-beat counts them into `detail.background`. |
| omp | yes | The kb-omp extension counts its own in-flight subagents and reports them as `detail.background.agent` on the turn-end beat (BPH-S4). |
| codex, grok, opencode | no, manual only | They report no in-flight count, so kb cannot tell idle from busy. A harness without a count is "unknown background", which is never eligible. Manual Pause works for all of them. |

A harness joins the automatic list only when it reports an equivalent signal.

### How omp reports it

omp runs `task` agents, `eval` `agent()`, `/tan` and advisor agents inside one
process. The extension notes the agent id of every subagent from its first
event until that subagent's own stop or shutdown event, and the main agent
writes the count on its turn-end beat. Subagents never write a beat.

- 0 in flight: nothing is sent (the same as a Claude turn with no background).
- 4 or 9 in flight (the shapes of the two incident sessions): the beat carries
  `detail.background {agent: 4}` or `{agent: 9}`, capped at 99. The row reads
  Waiting with a count, and the automatic pause vetoes it (`busy`).
- If the extension cannot trust its count (a subagent without a usable id), it
  sends nothing for that session and the policy treats the background state as
  unknown. A positive count always vetoes.
- `KB_BEAT_BACKGROUND=0` omits the attribute for every harness.

Limits worth knowing: the count is only as good as the events omp delivers to
the extension, and a subagent that dies without a stop event keeps the count up
until the main session shuts down. That errs towards not pausing, never towards
pausing a busy session.

## Turn it on

Automatic pausing is off by default in the code. It is a standing operator
decision, set in `kb.toml`:

```toml
[terminal.pause]
mode = "on"
```

Or in the SPA: Settings, Terminals, Memory, `Free memory automatically`. The
setting persists to the loaded config file and is read on every tick, so no
restart is needed (invariant #13).

| Mode | What happens |
|---|---|
| `off` | No policy acts. Manual Pause, Resume and the honest ended rows still work. The kill switch. |
| `dry_run` | The policy decides and records `would_pause` rows and `Would pause` suggestions, and stops there. Use it to look before you leap, or any time you retune. |
| `on` | The policy pauses one idle terminal at a time while memory is tight, after a 20 s warning with a Keep button. |

The thresholds (arm at user-slice memory pressure 30 for 15 s, or swap 70% with
under 6 GiB available; release at 10 for 60 s; at most 6 policy pauses an hour;
a brake after three pauses that did not relieve pressure) and presets
(Early, Balanced, Late) are the keys in `[terminal.pause]`; see
[`configuration.md`](configuration.md). The trigger signal is the one the host's
killer itself uses (the user slice's memory pressure), not the host-wide one.

## Resume, Keep, Remove

- **Resume** on a paused or killed row: one tap, same terminal id, same URL. It
  is idempotent (a second tap returns the live terminal). It is never refused
  for memory; when memory is tight the card says another idle session may pause.
  If the working directory is gone you get `resume-cwd-missing` and a
  `Start fresh here` offer. After a restart of the daemon, a send to the resumed
  terminal in its first seconds answers `target-resuming`, not `unknown-target`.
- **Resume all** (hub): sequential, ten seconds apart, offered only while memory
  is calm.
- **Keep running** (the pin): a pinned terminal is never auto-paused. Use the row
  menu, the Keep button in the 20 s warning, or `PUT /api/terms/{id}/keep` (and
  `DELETE` to unpin). Pins die with the row.
- **Pause now** (row menu): a manual pause asks to confirm when the session looks
  busy; it skips the idle checks but keeps the host-side guards.
- **Remove** deletes the record of an ended row. Ended rows are also swept after
  `retention_days` (14).

From the dispatch board, a card whose target is paused offers `Resume and send`.

## Watching it

Everything is surfaced, never scored: no ranking module reads pause data.

- The hub strip: `Memory 71% used`, and when tight `Memory is tight, pausing
  idle sessions`; expand it for `Next to pause if memory gets tight`.
- `GET /api/terms/memory` (the SPA's only read) and `kb-term doctor` (pause mode,
  armed state, last act, user-slice pressure, exit-record count, whether the
  holder cgroup is readable, whether the oomd pre-kill hook is installed).
- The ledger `<state>/term-pauses/ledger.jsonl` (kb-term-pauses/1): one row per
  decision, including dry-run and the vetoes at the moment of arming.
- ndjson log lines with target `term.pause`: term id, harness, mode, trigger,
  pressure, gain, idle seconds, outcome, veto. No paths and no text.
- `scripts/term-pause-report.sh`: the weekly summary (below).

### Metrics and alerts for the host's alerting

There is no new exporter. These are the numbers the weekly report and
`kb-term doctor` give you, and the alerts worth wiring in the host's own
monitoring. Applying them to host config is the host lane's job.

| Metric (report label) | Reading |
|---|---|
| armed episodes | How often memory got tight enough to arm. |
| pauses by trigger | `psi` / `swap` / `manual`. |
| would_pause count | Dry-run decisions; the false-positive review input. |
| vetoes by reason | Why nothing was paused (`busy`, `background`, `pinned`, `immune`, `no-resume`, ...). |
| forced stops | Pauses that needed the control-group kill. |
| pause to resume time | How long a pause lasted before you came back. |
| flap | The same terminal paused twice within 24 h. |
| pressure delta 3 minutes after a pause | Whether pausing actually helped. |
| oomd kills of terminals while mode is on | A miss: the policy was too late or found nothing. |

| Alert | Condition | Action |
|---|---|---|
| `brake` engaged | The strip says pausing is not relieving pressure (three pauses, no relief in 180 s). The strip names the three biggest non-terminal cgroups. | Look at the named cgroups (a build, a browser); this is not a terminal problem. |
| oom_kill with eligible candidates | A terminal was killed while idle sessions were eligible. | The policy is too late: pick a more eager preset. |
| forced-stop rate above 25% | More than a quarter of pauses needed the kill. | A harness is ignoring its exit keys; check its exit steps. |

## The weekly summary

```
scripts/term-pause-report.sh --ledger <state>/term-pauses/ledger.jsonl [--days 7]
kb-term doctor --json | scripts/term-pause-report.sh --ledger ... --doctor -
```

It is read-only and prints rows by kind, pauses by trigger, forced stops (with
the 25% alert), would-pause by harness, veto reasons, pause to resume times,
flaps, oom kills seen, pressure at each pause and the memory freed. A row
without a field is not counted for that line; nothing is guessed.

## The host drill

`scripts/term-pause-drill.sh` proves the whole chain on this host with a real
oom-kill and a real controlled pause. It is operator-run, on a quiet box, with
you in front of the browser. **It is never run in CI** and never touches a
terminal it did not create.

What it does:

1. Preflight: the runner answers, `kb-term doctor` has no FAIL, the user slice's
   memory pressure is readable, the box is quiet (user-slice full avg10 under 5).
2. Real oom-kill: creates a throwaway terminal, caps its unit at 256 MiB with no
   swap (a runtime property of that one unit, nothing on disk), starts a memory
   hog as a window of that terminal's own tmux server so it lives in the unit's
   cgroup, and lets the kernel kill it. Checks the unit's `memory.events`, then
   that the row says `oom_kill`, that the daemon event carries it, that the
   ledger has it (when `--ledger` is given), and asks you to confirm the card
   and the notification.
3. Real pause: creates a second throwaway terminal and pauses it (through
   `kb-term pause` when this build has it, otherwise from the SPA menu, which the
   script waits for). Checks the paused row, no holder left, the event, the
   ledger, the notification and that Resume lands on the same id.
4. A pressure, swap and available-memory trace of the whole run for tuning.

```
scripts/term-pause-drill.sh --ledger <state>/term-pauses/ledger.jsonl
scripts/term-pause-drill.sh --phase preflight          # look only
```

It refuses to run as root, refuses an id it did not mint in this run, refuses a
unit that is not exactly `kb-term@<that id>.service`, clamps the cap to 64 to
2048 MiB and requires the hog to exceed the cap. On exit it asks the runner to
kill its own throwaway terminals.

Steps the script cannot do for you (it prints them as a checklist): an omp
terminal with four subagents running through a turn end must read Waiting with a
count and be vetoed; a harness that ignores its exit keys must produce a row that
says it was stopped, not cleanly; the host's journal must show no oomd kill of a
`kb-term@` unit during the run; and the oomd pre-kill hook, when you have enabled
it, must label an oomd kill with its facts. Record the numbers (time to free on
this host's swap, peak pressure, forced or not) in the spike notes when you have
them.

## Rollout checklist

Code lands with `mode = "off"`. In order:

1. Deploy: fast-forward the checkout, then run the redeploy script; update the
   host runner and CLI from a tagged release archive. The honest ended record
   (oom_kill versus exited) is live as soon as the runner is, with the policy
   still off.
2. Run `scripts/term-pause-drill.sh --phase preflight`, then the full drill in a
   quiet window. Fix any FAIL before turning anything on.
3. Set `mode = "on"` in `[terminal.pause]` (Claude and omp together; the omp
   signal ships in this release). `dry_run` stays available if you want to watch
   first; there is no required waiting period.
4. Watch the first days with the weekly report. The review criterion is zero
   pauses of sessions that were actually working; if there is one, set
   `mode = "dry_run"` and look at the ledger row's veto fields before going on.
5. `reclaim_cache` and `prekill_hook` stay off until you have evidence for them
   (the pre-kill hook needs a root-owned oomd config edit that is yours to make).

## Rollback

Set `mode = "off"`. It is read on every tick: new acts stop within about five
seconds, a pause already in flight finishes, no restart is needed. Ledger rows
stay readable, and Resume keeps working on every existing row even with the mode
off. Nothing else needs undoing: the cap the drill applies is runtime only and a
pause leaves no host state behind.
