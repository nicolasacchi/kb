# Weekly care of the memories

Once a week a small program looks at the memories and the boards and brings you **at
most three proposals**. You answer each with one press. It changes nothing itself, and
when there is nothing it says nothing.

## What it brings

| It found | You see it in | Yes | No |
|---|---|---|---|
| A memory that an agent reported as wrong | Memory, **To check** | Forget it | It is right |
| One that a newer memory contradicts | Memory, **To check** | Forget it, the newer one stays | It is right |
| Two that say the same | Memory, **To check** | Forget the older one | Keep it, or Not now |
| One about files that are gone from this computer | Memory, **To check** | Forget it | Keep it |
| Something worth keeping from a finished session or a board | **Inbox**, Proposals | Approve: it becomes a memory | Reject |

One of each kind comes first, in this order; then a second one of a kind. Each has one
sentence that says why. Forgetting only marks the file; nothing is deleted.

- **Three in all.** What you have not answered yet counts. While three wait, nothing is
  read and nothing new comes. One that waits for 30 days gives its place free.
- **Never twice.** What was brought once does not come again, whatever you answered. "Not
  now" only hides a pair on that device, so it still counts as waiting.
- **Nothing is lost with a yes.** An older memory is proposed for forgetting only when the
  model found nothing in it that the newer one lacks.
- **One message** to your devices, "2 memories wait for your answer", only when something
  new came. A tap opens the Memory page. It needs push messages
  ([docs](../../../docs/kb-term.md#push-messages)) and a kb that knows
  `kb tell --memories`; without them the pages have it all the same.
- A memory that a newer one replaces is not brought: no agent gets it any more.

## Try it

```sh
plugins/kb-memory/care/kb-memory-care --dry-run
```

It reads, asks the model, prints what it would bring, and writes nothing. It needs
Python 3, `kb`, and `claude` or `omp` (`--tool omp`), logged in.

## Turn it on

```sh
cd <your checkout of kb>/plugins/kb-memory/care
mkdir -p ~/.local/bin ~/.config/systemd/user
ln -s "$PWD/kb-memory-care" ~/.local/bin/kb-memory-care
cp kb-memory-care.service kb-memory-care.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now kb-memory-care.timer
```

It runs on Saturday at 10:00 (`OnCalendar=` in the timer). A machine that was off catches
up at its next start, and a run that fails is tried twice more, ten minutes apart; then it
waits for the next Saturday. `loginctl enable-linger` lets it run while nobody is logged in.
Turn it off with `systemctl --user disable --now kb-memory-care.timer`.

| Setting | Default | |
|---|---|---|
| `--tool`, `KB_CARE_TOOL` | `claude` | `claude` or `omp` |
| `--model`, `KB_CARE_MODEL` | `sonnet`; for omp its role `@smol` | `haiku` costs a tenth and finds less |
| `--kb`, `KB_CARE_KB` | `memory` | Where a new memory goes when its project has no corpus `memory-<project>` |
| `KB_DAEMON_URL` | the local daemon | As for every `kb` command |
| `--now` | | Also when the last run was less than 5 days ago |

## What it costs

One question to the model in a run, none when there is nothing to ask: at most 12 pairs,
4 memories about missing files, 4 sessions and 8 posts, 15,000 to 25,000 tokens. A run has a
limit of 0.50 USD, 4 turns and 5 minutes. What the model passed over is not read again
for half a year, so the next run gets further down the list.

## What it may do

The program itself runs `kb`: it reads, and it writes with three commands only, `kb memory
flag`, `kb propose` and `kb tell --memories N`. It never forgets, approves, answers or
posts.

**The model has no permissions at all.** It runs without tools, hooks, plugins, MCP
servers and project files (`claude -p --safe-mode --tools ""`, `omp -p --no-tools
--no-extensions …`), in an empty folder, and its session is not saved. It gets text and
gives back JSON, and can only choose numbers from the list it was given, say one sentence
about each and word one new memory. The program checks that: which of two memories goes is
decided by their dates, links are taken out of every sentence, and what does not fit is
dropped. So a text in a memory or a session that tries to give orders can at most become a
proposal in front of you.

Until you answer, a memory it proposes to forget has an open report, and agents see it
marked as disputed. The text of the candidates goes to the provider of the model you chose.

## Files

`~/.local/state/kb-memory-care/`: `log` (one line for each run: counts and cost, no text
of a memory), `ledger.json` (ids of what was brought and passed over, and the titles of the
new memories it proposed; delete it and old questions come again), `lock`. One run at a time.

`/kb-upkeep` is something else: a pass over the distill queue for who wants all of it.
The two do not queue the same session twice while its candidate waits.
