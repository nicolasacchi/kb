# Comparing two versions

Two harnesses that measure a base and a head side by side:

- `browser/` runs two built SPA bundles in Chromium against one mock daemon with
  real WebSockets: opening and switching terminals, output, the conversation view
  and its live tail.
- `hooks/` runs the kb-memory shell hooks of two checkouts against a fake `kb`.

Neither talks to a running kb daemon, and neither is part of the end-to-end suite
or of any required check.

## Start it on GitHub

```bash
gh workflow run perf-compare.yml -f base=main -f head=my-branch -f runs=5
```

[`perf-compare.yml`](../../.github/workflows/perf-compare.yml) builds both bundles,
runs everything, writes one table per scenario into the job summary and keeps the
raw JSON for 90 days. Failed rounds leave a screenshot beside the raw JSON.

## Start it by hand

Build each version in its own checkout (`cd web && npm ci && npm run build`), and
install Playwright once (`cd tests/e2e && npm ci && npx playwright install chromium`).
Then, from the repository root:

```bash
node --test bench/perf-compare/browser/selftest.mjs     # the harness's own check, no browser
node bench/perf-compare/browser/run.mjs \
  --base ../kb-base/web/dist --head web/dist --out /path/for/results \
  --only switch --device desktop --history small --rtt 0,40 --runs 3

python3 bench/perf-compare/hooks/run.py \
  --base ../kb-base --head . --out /path/for/hook-results
```

Everything runs when `--only`, `--device`, `--history` and `--rtt` are left out,
which takes hours. Close other programs first: a busy machine measures itself.

## The browser scenarios

| Scenario | What happens |
|---|---|
| First open | A click on a row of the Terminals page |
| Switch to a new one | A click on a terminal this tab has not shown yet |
| Switch back | Back to the first one after ten seconds, in which it printed new lines |
| Ten switches | Round and round between three terminals, each with one new line to show |
| Output | Ten seconds of about 200 KiB a second, conversation closed |
| Conversation | 600 turns under one prompt: opened, scrolled up to the prompt, read down |
| Live tail | 20 polls (one minute) while 200 turns are ahead of the last capture |

The four switch scenarios run with 200 and 20,000 lines of history, on a desktop
and as a phone (touch, small screen, processor slowed down four times), and with 0,
40 and 150 ms per round trip. The other three run once, on a desktop without delay.

**The clock** starts at the click and stops at the first frame that shows the right
screen: a line the harness knows, read from the terminal's own text. In the switch
scenarios that line is the newest one, so a kept but old screen is not the right
one. The table shows both: *A screen of it* is any line of that terminal, *Right
screen* the newest. *Settled* means connected, fitted, with no notice over it, and
nothing moved for a quarter of a second.

**The mock terminal** follows the protocol in [`docs/kb-term.md`](../../docs/kb-term.md):
single-use tickets, the seed, resume by offset, park and unpark. `--tap older` runs
it without park and unpark. It waits for a moment of silence before a full join, as
the real one does. The page must be built with the xterm version the end-to-end
suite's `fake-tap.mjs` announces, or it refuses the terminal.

**The delay** is a TCP forwarder that holds every byte for half a round trip each
way, so a page pays for the round trips it really makes. A new connection costs one
more.

## The hook events

200 quiet tool calls, 50 prompts and 20 turn ends per side. Each checkout's own
`hooks.json` says what runs. The fake `kb` takes a fixed time per call (`--kb-ms`,
`--capture-ms`). Programs are counted in a separate pass, because counting costs
time. `HOME`, the XDG directories and the git configuration are throwaway ones.

## How to read the tables

- A cell is the median of the measured rounds, then the smallest and the largest.
  Base and head take turns, and the first round of each is thrown away.
- **better** or **worse** appears only when no round of one side reaches the range
  of the other, with at least three rounds each. No word means no measurable
  difference, not "the same".
- A round whose right screen never shows is a failure with a reason, never a number.
  The run goes on and ends with exit code 1.
- `raw.json` holds every round, the thrown away ones included, and the API paths
  the mock did not know. Those answer 404 to both sides.

## What not to conclude

- **Not how fast kb is.** The daemon is a mock that answers at once, and the lines
  are synthetic. Only the difference between the two columns means something.
- **Not how smooth output looks.** Without a graphics card the terminal is drawn in
  software. Frame counts and main-thread time then follow the renderer.
- **Not what a phone does.** It is a desktop engine with a small touch screen and a
  slower clock. Safari, memory limits and suspended tabs are not in it.
- **Not one run against another.** Another runner is another machine. Bytes,
  sockets, turns in the page, and programs started are the numbers that carry over.
- **Not what the network bill is.** Bytes are counted before any compression a proxy
  would add.
- **Not that less heap is always better.** A version that keeps terminals open uses
  more memory on purpose. *Buffers* holds the terminal rows, which are not heap.
- **Not what a remote reader waits in total.** TLS and bandwidth are not simulated.
