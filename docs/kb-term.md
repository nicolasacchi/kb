# kb-term — a live terminal in kb

kb-term is kb's operator-intent terminal tier: the operator starts an agent
session (claude, codex, opencode, grok or omp; kimi support was removed) on the
kb host with `kb-term new` (or from the SPA: the Terminals hub's New session
launcher, the **Go on** doors on session pages and list rows, and the Handoff
panel), then watches and types into it from the SPA's
terminal page (desktop or phone) and kills it from there or from a local shell,
where `kb-term attach` mirrors the same session into a native terminal. It is built for one machine in a controlled environment, it is off
by default, and it is deliberately not a general remote shell. This page is the
reference for how it works, what it protects, how to install it, and where it
is known to be imperfect. The step-by-step install guide is
[kb-term-install.md](kb-term-install.md); the route shapes live in the
`/api/terms` block of [http-api.md](http-api.md); the `[terminal]` keys live in
[configuration.md](configuration.md#terminal).

Only what is on `main` is described here. Where a claim has no test or CI lane
behind it, it is listed under [Known limits and unverified](#known-limits-and-unverified)
and not stated as fact.

## What it is, and what it is not

- **An operator-intent tier behind `[terminal] enabled` (default `false`).**
  With the key off, every `/api/terms` route answers a bodiless 404, so a
  disabled daemon does not reveal that the tier exists.
- **SPA-only.** The browser is the only caller of `/api/terms`. The `kb` CLI and
  agents never attach to, type into or launch terminals over kb's HTTP surface;
  there is no `kb` verb for it and `kb tools` does not list one.
- **`kb-term attach|new|ls|kill|turn|doctor` is a host-local tool, not a kb verb.** It
  talks to the runner socket and the per-session tap socket on the same machine
  and never goes through the kb daemon. It is not in the verb list of
  [cli.md](cli.md).
- **State comes from beats; a terminal adds only its end.** Whether a session is
  working, waiting or blocked is derived by the daemon from the harness hooks'
  beats (see [live-sessions.md](live-sessions.md)). The terminal supplies terminal
  facts only: the pane's modes, a quiet clock, an exit code. Nothing a terminal
  prints feeds the derived session state. When a terminal has ended (killed, its
  `exit` frame, a dead pane in the list, or gone from the list), the session
  verified-bound to it reads `finished` at once instead of asking for attention
  until its eight hours of silence are over. The SPA names
  what it gets with one run-state vocabulary (see [Run state and
  names](#run-state-and-names)) and infers nothing from screen text.
- **The kb daemon persists nothing about terminals.** The runner owns every
  terminal; kb-server holds an in-memory ticket table and an in-memory
  terminal-to-session directory, both rebuilt empty on restart. What the
  operator writes on a terminal, its label and its pin, is kept with the
  terminal too: as options of its own tmux holder, beside its harness and its
  directory. It lives exactly as long as the terminal does.
- **Light security, stated plainly.** See [Security model](#security-model): the
  gate is a convention for a single-machine environment, not a hard boundary.

The ruling text lives in the numbered invariants of
[architecture-invariants.md](architecture-invariants.md): the KT amendments to
#4 (the in-handler gate and the terminal routes), #6 (the prompt-queue and
command-catalogue sidecar ledgers), #11 (the operator-intent terminal tier, the
status beat and the session stats lane), #13 (relays close 1012 on an in-process
restart), #18 (the files corpus), #23 (terminal bytes never enter the TanStack
cache; the terminal queries' freshness) and #24 (the terminal WebSockets sit
outside the SharedWorker, one per terminal a tab holds). [live-sessions.md](live-sessions.md) carries the scoped "no
control" exception.

## Architecture

```
 browser (SPA)                         host
 ──────────────      /api/terms        ┌──────────────────────────────────────┐
  xterm.js panel  ── WS + REST ──────▶ │ kb-server  (gate + relay, in memory)  │
  phone Drive/Read                     │    │ one JSON line per RPC, unix sock │
                                       │    ▼                                  │
                                       │ kb-termd   runner.sock (mode 0600)    │
                                       │    │ launch / kill / paste / keys     │
                                       │    ▼                                  │
                                       │ tmux 3.7c: one PRIVATE server per     │
                                       │ session, /run/kb-term/s/<id>.sock     │
                                       │    ▲ control mode     ▲ hidden clients│
                                       │ kb-tap@<id> ──────────┘ (anchor,      │
                                       │    │                     viewers)     │
                                       │    └─ tap.sock ─▶ kb-term attach,     │
                                       │                   kb-termd stream     │
                                       └──────────────────────────────────────┘
```

Each session is a private tmux server: one tmux server per session, listening
on its own socket under the run directory (`/run/kb-term/s/<id>.sock`), started
by a `systemd --user` unit `kb-term@<id>` with `tmux -D` and `exit-empty off`.
The server never draws for a viewer. Three consequences drive the design:

- The server owns the pty, so a session survives a restart of the runner, of the
  tap, and of kb itself.
- The server answers terminal queries (colour, cell size, device attributes)
  with nobody watching, because the runner always keeps one hidden "anchor"
  client attached that carries a responder. Its colours follow the look of the
  terminal (see [Light or dark](#light-or-dark)).
- An agent running `tmux kill-server` in its pane ends only its own session.

Output reaches viewers only through the tap: `kb-tap@<id>` (Bun/TypeScript, a
compiled single binary; `PartOf=kb-term@<id>`, and the holder unit's
`ExecStopPost` stops it, so a holder that dies on its own takes its tap along)
attaches to the holder in tmux
control mode, sanitises and numbers the byte stream, keeps a twin terminal and
a ring, and serves viewers over a per-session unix socket. Viewer keystrokes do
not travel through the tap: they go through a per-viewer hidden tmux client
whose output is drained and discarded. One session accepts at most
`max_viewers_per_session` (default 8) viewers, counted across the host CLI,
the REST routes and browser streams alike; a stream opened at the cap is
refused up front with `too-many-viewers` (a 409 `terminal-conflict` at the
WebSocket upgrade), instead of being admitted and ended at its first
keystroke. A stream reserves its slot when it opens, whether or not it ever
types, and holds it until the stream ends, so two simultaneous opens cannot
both take the last slot.

**Idle hidden clients close.** tmux draws all output for every attached client, also
for a hidden one whose output is thrown away. So the runner looks once a minute and
closes the hidden client of a viewer that has had no input for 10 minutes:

- The **REST** viewer (the phone's keys, the composer and dispatch share one, named
  `spa`) leaves the durable viewer set and frees its slot. The next key opens it again.
  If other viewers took all the slots in the meantime, that key is refused with
  `too-many-viewers`.
- A browser **stream** loses only the hidden client. Its socket, its output and its slot
  stay, and its next key opens the client again.
- A local `kb-term attach` (viewer id `local:<pid>`) is never closed this way.

`kb-termd` (Rust) is the runner: it fronts launch, kill, paste, keys, read and
history over `runner.sock` (mode 0600, connections from another uid are
rejected) and relays the tap stream for kb-server. `runner.sock` lives in its own
directory, `/run/kb-term/runner`, which is the only path bind-mounted into the
kb container; the per-session sockets never are. Ids are minted by the runner
as 8 to 12 characters of `[a-z0-9]`; every kb-side surface accepts the wider
`^[a-z0-9]{1,32}$` and an id the runner does not know is a 404, never a 502.

**What an action costs.** On a loaded host each tmux client start takes about
0.2 to 0.3 s, so the runner starts as few as it can, and an action on one terminal
asks that terminal only. These counts do not grow with the number of terminals:

| action | tmux processes |
|---|---|
| describe one terminal (all its options and pane facts in one chained call) | 1 |
| first key, paste or Enter through a REST or `kb-term attach` viewer (describe, attach, record the viewer) | 3, plus the paste itself |
| first key of a browser stream (describe, attach) | 2 |
| later key or Enter | 0 |
| first key after the idle close | the same as the first key |
| idle close of a REST viewer (record the viewer set) | 1 |
| idle close of a stream's hidden client, or the end of a stream | 0 |
| paste through an open viewer | 1 |
| take the grid | 5 |
| write a label, a pin or both | 1 |
| mint a WebSocket ticket, open or resume the stream | 0 |

Two cases add one: a paste that starts with `/` or `@` records the paste-only
flag, and the next key clears it; and the first input after a restart of the runner
reads that flag back. A local `kb-term attach` also reads the grid owner on every
input. Only the terminals list and the session attestation describe every terminal,
with one process each, four at a time and listed in the order of their ids. A terminal
that does not answer is given up after 2 s; up to three after it in the list are asked
meanwhile, and the rest wait for it.

Input through an open viewer does not ask the terminal whether it is alive. The
viewer's hidden client is attached to that terminal's own tmux server, so it ends when
the server does, and a kill also removes the socket. When either has happened the
runner asks the terminal once and answers `no-session`.

## Start order

A launch builds one session in a fixed order (see the module header of the
runner's launch code). After the holder starts, any failure tears the session
down, leaving no stray process and no `s/<id>*` files.

1. The runner takes the id lock, starts the holder unit, and polls until the
   tmux server answers.
2. It creates the session `kb` with a pane command that is a gate:
   `/bin/sh -c 'T=$1; S=$2; shift 2; "$T" -S "$S" wait-for kbterm-go; exec "$@"'`
   followed by the harness argv. The pane is a non-login shell, so no user
   profile is sourced; the final `exec` keeps `#{pane_pid}` equal to the
   harness pid. The pane's environment is built from an allowlist (see
   [Launch profiles](#launch-profiles)).
3. It sets the `@kb_*` user options (id, harness, exit keys, start time).
4. It attaches the **anchor**: a hidden client on a pty (`TERM=xterm-256color`,
   pixel size from the profile's cell size) with a responder, attached without
   `-f ignore-size`.
5. It starts the tap and waits for its control-mode client. The tap attaches
   with `-f ignore-size`, then sends `refresh-client -f pause-after=20`.
6. It sends `tmux wait-for -S kbterm-go`, which releases the harness, and reads
   `pane_pid`.

The reason for the order: the harness emits no byte until the tap is listening,
so the twin sees the harness's first byte; and tmux answers the colour and
cell-size queries from the client it recorded first, so the anchor (a client
that can answer) is attached before the idle control client.

## kb-term.conf

Every holder loads this file (shipped at `crates/kb-term/share/kb-term.conf`,
installed to `~/.local/share/kb-term/kb-term.conf`):

```
# kb-term.conf v2 -- loaded by every per-session holder; the harness is pane 0.
set -g @kb_conf_version 2
set -g default-terminal "tmux-256color"
set -g prefix None
set -g prefix2 None
unbind-key -a -T root
unbind-key -a -T prefix
unbind-key -a -T copy-mode
unbind-key -a -T copy-mode-vi
set -g mouse off
set -g window-size manual
set -g default-size 120x40
set -s extended-keys always
set -g extended-keys-format csi-u
set -g history-limit 50000
set -g status off
set -g remain-on-exit on
set -g remain-on-exit-format ""
set -s exit-empty off
set -g allow-passthrough off
```

- **Prefix and key tables.** `prefix None`/`prefix2 None` and four `unbind-key -a`
  lines leave no tmux key binding: every key a client sends goes to the harness.
  `mouse off` keeps tmux out of the mouse.
- **Grid.** `window-size manual` plus `default-size`: the window never follows a
  client. The runner changes the size only with an explicit `resize-window`
  (see [Grid policy](#grid-policy)).
- **Keys.** `extended-keys always` with `csi-u` format lets modified keys reach
  the harness unambiguously.
- **History and exit.** `history-limit 50000` is the pane scrollback the reseed
  capture reads; `remain-on-exit on` (with an empty format) keeps a dead pane so
  its exit status can be read (viewers learn of the end as in **Program end** under
  [Seed, late join, resume](#seed-late-join-resume)); `exit-empty off` keeps the
  server alive when no client is attached.
- **Passthrough.** `allow-passthrough off`: the harness cannot tunnel sequences
  to the outer terminal through tmux.

## Tap pipeline

The stages run in this order on every `%output`/`%extended-output` record. The
order matters; several of the rules exist because an earlier order leaked.

1. **Decode** the control-mode lines into pane bytes.
2. **Unwrap DCS-tmux envelopes** (`ESC P tmux; ... ST`, with the inner ESCs
   un-doubled), up to 4 levels. A fifth level is dropped entirely (fail
   closed). Unwrapping happens before stripping so a query hidden in a wrapper
   cannot get past it.
3. **C1 filter.** The C1 controls (U+0080..U+009F, and lone raw 0x80..0x9f
   bytes) are deleted and abort whatever sequence was in progress, so a
   deletion can never splice the bytes before it onto the bytes after it.
4. **Query strip, by shape** (see [Strip list](#strip-list)). Matching is by the
   sequence's shape, never by harness name. It is byte-at-a-time with no timer
   flush. Hold-back caps: CSI 64 bytes, OSC 256, DCS 4096, an APC `G` sniff
   window of 512. A sequence that grows past its cap passes verbatim, so a
   padded query escapes the stripper and the anchor's responder is the
   backstop. An aborted or partial sequence is dropped, never emitted.
   Stripping is **best effort**.
5. **Graphics extraction.** Kitty APC `G` sequences leave the viewer stream and
   their pictures go to the image store (see [Pictures](#pictures)); IIP and
   SIXEL payloads are replaced by a small stub.
6. **Withhold/route.** On the main screen the tap withholds the mouse-enable
   modes (9, 1000, 1001, 1002, 1003, 1005, 1006, 1015, 1016) and the kitty
   keyboard push/pop/set sequences, and routes OSC 52 clipboard writes to the
   viewer that typed most recently (a 10 s window) instead of the shared
   stream. On the alternate screen everything passes. This stage also tracks
   alt-screen and synchronized-output state, which the join rule uses. A tap
   started while the pane is already on the alternate screen asks tmux
   (`#{alternate_on}`) and seeds that state, so the program's next mouse
   enable is not stripped as a main-screen one. A leave-alt sequence is
   followed by the mouse resets, so a program that exits or crashes without
   resetting its modes cannot leave the viewers in a mouse mode.
7. **Number** the surviving bytes by absolute byte offset, then feed the twin,
   the ring and the viewers.

`reply` lines of the control channel never enter a pane stream.

## Strip list

The stripper removes terminal **queries** (sequences that make a terminal
answer) so a viewer never answers on the pane's behalf. Everything it does not
match passes through byte for byte. The labels below are the stripper's own.

**Stripped (by the shape of the query):**

- CSI: `DA1` (`CSI c`, `CSI 0 c`), `DA2` (`CSI > c`), `DA3` (`CSI = c`),
  `XTVERSION` (`CSI > 0 q`), `DSR` (`CSI 5 n`, `CSI 6 n`), `DECDSR` (`CSI ? Ps n`),
  `KITTYKBD` (`CSI ? u`), `DECREQTPARM` (`CSI 0 x`, `CSI 1 x`), `XTWINOPS` report
  requests (`CSI Ps t` for 11, 13, 14, 15, 16, 18, 19, 20, 21), `XTSMGRAPHICS`
  (`CSI ? ... S`), `XTQMODKEYS` (`CSI ? ... m`), `DECRQM` (`CSI Ps $ p` and
  `CSI ? Ps $ p`), `DECRQTSR` (`CSI Ps $ u`), `DECRQPSR` (`CSI Ps $ w`), `DECRQCRA`
  (`CSI ... * y`).
- ESC: `DECID` (`ESC Z`).
- OSC with a `?` argument for 4, 5 and 10 through 19; OSC 21 with `=?`; OSC 52
  clipboard reads (`?`); `OSC 7501;?`; OSC 1337 `Capabilities`, `ReportCellSize`
  and `ReportVariable=`; OSC 99 with `p=?`; OSC 5522 with `type=read`.
- DCS: `+q` (XTGETTCAP) and `$q` (DECRQSS); a nested DCS-tmux beyond the depth
  limit.
- APC: kitty graphics `G` with `a=q`, and APC `25a1`.

**Handled by a later stage (not the stripper):** kitty graphics transmit, place
and delete (extracted, stored, never forwarded); IIP and SIXEL (stubbed);
main-screen mouse enables; kitty keyboard push/pop/set; OSC 52 writes (rerouted).

**Kept byte for byte (examples from the stripper goldens):** every mode
set/reset including `?2026`, `?7`, `?25`, `?2004`, `?1049`; ED2/ED3, cursor,
SGR and REP; DECSCUSR (`CSI Ps SP q`); `CSI > 4;2 m` (modifyOtherKeys set);
OSC colour and cursor-colour sets, OSC 8 hyperlinks (a `?` inside the URL does
not make it a query), OSC 66 and `9;4`; OSC 1337 `File=`; XTWINOPS 22/23 (title
push/pop); DA with `Ps=1` (not a query). The shipped stripper is the authority;
the golden table in the tap tests is the readable form of it.

## Pictures

omp draws pictures as kitty Unicode placeholders: rows of U+10EEEE cells whose
foreground colour carries the image id, with row and column diacritics. kb-term
launches omp with `PI_FORCE_IMAGE_PROTOCOL=kitty` to get that form (automatic
detection inside tmux yields no protocol).

- **The tap stores each distinct PNG once, by sha256**, in the session's store.
  Caps: 256 MiB per session and 1 GiB across the host, evicted
  least-recently-seen first. An image over 32 MiB, or one that is not a PNG, is
  refused and counted.
- **An id map** (`{id, gen, sha256, mime, w, h, cols, rows}`, an append-only
  file in the session store) survives deletes and tap restarts. A kitty delete
  (`a=d`, any form) becomes a `GfxReset` marker and never frees the store. A new
  generation appears only when an id returns with different bytes.
- **The APC bytes leave the viewer stream.** Viewers get `ImageDef` metadata
  frames (see [Seed, late join, resume](#seed-late-join-resume)); the placeholder
  text itself passes verbatim.
- **The SPA draws the stored picture over the placeholder cells**: it finds the
  visible placeholder runs, groups them per picture, lays one cropped image per
  group in an overlay inside `.xterm-screen` (so it scrolls with the cells), and
  recolours the placeholder glyphs to the background so no glyph or diacritic
  spills past the picture. Bytes come from the media route (see
  [Transcript image lane](#transcript-image-lane)) through an in-memory cache;
  a click, or a still tap on a phone, opens a picture full size in a viewer;
  Escape, Close or a tap beside the picture closes it, and so does Back on a phone.
  The recolouring decorations exist only for the placeholder runs within one
  screen of the viewport (a screen above it through a screen below): their
  number is bounded by that window, never by the distance scrolled, and a run
  is decorated again when it comes back near.
  The pictures follow the cells when the font changes (the fitter's delayed
  passes after a late join): the layout is redone when the screen element
  resizes, when a metric-change notification arrives, and on one verification
  frame after every layout, so no picture stays at an old pixel position.
- **The contrast floor is suspended in a terminal that has shown a picture.**
  xterm's `minimumContrastRatio` would lift the recoloured placeholder glyphs
  back into view, and every change of it makes xterm rebuild its glyph atlas
  and repaint the whole screen. So the floor is set aside once, when the first
  placeholder run is decorated, and stays aside while pictures scroll in and
  out. It is returned when the terminal is reset (the reset a full join starts
  with; a picture on the rejoined screen sets it aside again) or this tab lets
  go of it. Until then text in that terminal is drawn in the program's own
  colours, without the 4.5 floor.
- **Local mirror:** `kb-term attach` shows each picture as a one-row dim label
  such as `[image 1024x768, on web]` and keeps row counts exact.
- **Other harnesses draw no terminal pictures** that kb-term shows; their
  pictures are references in the transcript (next sections).

Limits, stated: a same-id retransmit with different bytes rewrites older
scrollback rows that still carry that id; IIP and SIXEL are not drawn (the tap
replaces the payload with a stub and keeps the original in the session store,
and nothing draws it); kitty direct placement from other programs is not drawn;
pictures sent while the tap was down are lost until the program redraws. See
[Known limits and unverified](#known-limits-and-unverified).

## Seed, late join, resume

A viewer that connects late receives, in order: `hello` (protocol `kb-term/1`,
session, stream epoch, harness, bound session id, and the viewer id the socket
joined under), `profile` (xterm, serialize and width-table versions, grid size,
scrollback, cell pixels), one `imagedef` per image id still in the twin buffer,
a `seed` marker, the seed bytes, then live bytes from exactly the offset the
seed was taken at.

- **The seed is `serialize()` of the headless twin plus a state-restore tail**
  (scroll region, saved cursor, modes, pen), because `serialize()` alone is not a
  faithful reproduction of terminal state.
- **Joins happen only at quiescent points:** the twin has parsed through the join
  offset and is not being reseeded, synchronized output is off, the parser is at
  ground state and no strip bytes are held. An ED2/ED3 and its reprint always travel inside one
  `?2026` frame, so a join never falls inside a rebuild. A frame whose program
  has sent nothing for 1 s is ended by the tap, which sends the `?2026l` itself,
  so a stalled frame cannot hold joins or leave viewers frozen. A stream can also
  stop in the middle of a character or of an escape or string sequence (its program
  is paused, or tmux dropped the rest). After the same 1 s of silence a join goes
  ahead: its seed ends with the unfinished bytes, so the rest completes them when it
  comes, once. The seed still counts for the offset it names, so a later resume does
  not bring those bytes again. An unpark follows the same rule. Only a string more than
  64 KiB long is not sent again. A program that keeps sending inside a sequence is not
  silent: a join then waits for its end. If a join cannot reach a quiescent point within
  the tap's own wait (3 s by default), because its twin has fallen behind for example, or
  no seed can be built, the tap logs why, answers `error{busy}` and closes. The client
  retries; kb-server's relay is that client for the browser (up to 4 opens, 150 ms
  doubling backoff) and the browser never sees the busy frame unless the retries run
  out.
- **A join prefers silence but does not insist on it.** It first waits for 50 ms
  without output. A program that never pauses that long is joined after 250 ms, as
  soon as all the other conditions hold. The seed is just as exact then.
- **A viewer can ask for a short history.** `history` in `viewer-open` is the most
  history lines its full joins send (on a resume it counts only if that ends in a full
  join). The seed then holds the newest lines and says `partial: true`, but only when
  there are more. `profile.scrollback` stays the same, so a client keeps its terminal
  when it fetches the rest. Without the field a viewer gets all the history, as before:
  up to 50,000 lines, 20,000 with the phone profile. `kb-term attach` never asks for less.
- **Older parts on the way:** a daemon or runner that does not know `history` sends or
  gets no such field, and the viewer gets all the history. An older runner refuses the
  field, so kb-server asks it once more without it. A running terminal keeps the tap it
  was started with, and an older tap closes the connection on the field before it sends a
  byte. The runner then joins once more without it, and remembers that for as long as this
  tap lives.
- **The seed is sent at the viewer's pace,** in 64 KiB steps that stop while the
  socket is full and go on when it drains. Markers and live bytes wait behind it.
  The seed does not count as lag, and until the viewer has caught up after it the
  tap lets it fall up to 24 MiB behind the head instead of the usual 8 MiB. A viewer
  that falls further behind gets `error{too-far-behind}` and the tap closes its
  socket, so the client reconnects.
- **A phone keeps less history:** its terminal holds 20,000 lines and drops the rest.
  `?profile=phone` on the WebSocket tells the tap, so a join for all the history sends
  at most 20,000 lines and not 50,000: when the reader asks for the older lines, when a
  later resume ends in a full join, and with a tap that does not know `history`. The
  relay passes it on as the optional `profile` of the runner's `stream` request, and the
  runner as the profile of the tap's `viewer-open`. Without it, or with `desktop`, the
  relay leaves the field out. Any other value is a 400 that keeps the ticket. An older
  runner refuses the field; the relay then asks again without it, and the phone gets the
  long history. Every tap already knows the profile.
- **The seed says which markers it covers:** `seed.mseq` is the newest marker
  sequence whose effect is already in it. A client stores it as its own `mseq`, or
  its first resume would replay every old grid change. It is absent from older taps.
- **Every binary frame starts with an 8-byte big-endian absolute offset.** Text
  frames are JSON with a `t` tag.
- **Large binary frames can travel compressed** between kb-server and the browser.
  A browser that can expand them adds `deflate=1` to the socket URL. kb-server then
  compresses each binary frame of 16 KiB or more on its own: the steps of a seed, a
  long replay, a flood of output. The frame is the offset with its top bit set, the
  length of the plain payload (4 bytes, big-endian), then the payload as raw deflate.
  A plain offset never has that bit. Smaller frames, text frames and frames that
  would not shrink stay as they are, so the echo of a key is never compressed.
  Offsets, `seed.len` and `mseq` always describe the plain bytes. The browser
  expands frames asynchronously, so everything that arrives behind such a frame waits
  for it: no frame overtakes another. If a frame does not expand to exactly its
  length, the browser joins again in full and asks for plain frames. The tap, the
  runner and `kb-term attach` know nothing of this, and without `deflate=1` the
  browser gets the bytes of the tap.
- **Resume:** the browser reconnects with `?from=<offset>&epoch=<epoch>` (and
  `mseq`, the newest marker sequence it applied). The tap keeps a 32 MiB ring of
  post-transform bytes (picture payloads are references, not bytes). It resumes
  from the ring when the epoch is its own and the offset is inside the ring and
  not more than 8 MiB behind the head; an unknown epoch, an aged-out offset or a
  viewer too far behind gets a full join (a seed) instead. An offset ahead of the
  stream is an `offset-ahead` error followed by a full join. The client dedupes
  by offset, treats an offset above what it applied as a gap and rejoins in
  full. Replayed markers arrive at their own offset, between the bytes before and
  after them.
- **Park and unpark:** a viewer nobody looks at can keep its socket without
  receiving output. A tap that supports it says `park: true` in `hello`; an older
  one ignores the frames, so a client sends them only after seeing the bit.
  - `{"t":"park"}` stops output, markers and clipboard writes for that viewer. It
    can no longer fall too far behind. `ping` is still answered. There is no reply.
    Parked while its seed is still being sent, the viewer gets no more of that
    seed. Parked before its first screen, it gets `hello` and `profile` at once and
    no screen. A second park changes nothing.
  - `{"t":"unpark"}` starts output again. A viewer that missed little (1 MiB, or
    256 KiB while the program is on the alternate screen) gets the missed bytes and
    markers and nothing else, so one that missed nothing gets no frame at all. Any
    other viewer, and one that never had its whole seed, gets the current screen:
    `resize` with the current grid (`seq: 0`), one `imagedef` per picture
    (`seq: 0`), then a `seed` with about 2,000 lines of history and
    `partial: true` if there is more. `partial` means older history exists that this
    terminal does not have; a full join brings it. An unpark without a park does nothing.
  - The current screen waits for the same quiescent point as a join. If that is not
    reached the tap answers `error{busy}` and closes, and the client resumes by
    offset. A park during that wait returns to silence.
  - A grid change while parked reaches the viewer with the unpark, in its place in
    the replay or as the `resize` ahead of the screen. Clipboard writes made while
    parked are not delivered later.
  - A `resumefrom` from a parked viewer ends the park and is answered like any
    other.
  - When the program ends, a parked viewer is unparked by the tap: it gets what it
    missed, then `exit` (see **Program end** below). A park that arrives while that
    `exit` is still on its way is ignored.
- **Writes are batched in the browser.** The panel hands xterm one batch at a
  time. Stream payloads that arrive while a write is in flight are collected and
  written back to back, in order and without copying, as the next batch (at most
  64 payloads or 256 KiB; a larger payload goes alone), so xterm parses them in
  one task. A reset or a resize seals a batch: it runs after every write queued
  before it and before any queued after it. The applied offset still advances
  per payload. When more than 32 MiB wait, the browser closes the socket and
  resumes from the end of what it queued once most of that is parsed.
- **Client timers:** the browser's reconnect delay is `min(10 s, 250 ms * 2^n)`
  with jitter, and the attempt count resets only after a connection stayed up for
  5 s. While the terminal is on screen the delay is 1.5 s at most for the first two
  minutes without a connection; after that the limit doubles with each try, up to
  the same 10 s. The next try starts at once when the network, the event stream or
  any answered request says that the daemon is back, and when you press a key or the
  terminal itself: one try at a time, and at least 1 s from the start of one to the
  start of the next. Each try costs one ticket, so a terminal on screen has at most
  about 30 unspent ones (of 1,024). A refusal stays a refusal: nothing of this
  retries it. The message counts down to the real next try; a screen reader hears
  only that the terminal is reconnecting. A first-frame watchdog of 6 s covers the time between socket open and the
  first frame. The relay pings the browser every 25 s.
- **Liveness probe:** the relay's 25 s ping covers only the browser leg. A tap
  advertises the `pong` capability on `hello`; after more than 8 s without a frame,
  a visible / online / pageshow event makes the browser send one `ping`, and with
  no frame back in 2.5 s it closes the socket and rejoins by resume from the
  applied offset (no re-seed, no grid change). A tap without the capability is never
  probed, so an older tap is never reconnect-looped.
- **Slow link:** the relay waits up to 30 s for each frame to reach the browser and
  starts a new wait with every frame it delivers, so a stall of a few seconds loses
  nothing and does not restart the seed. While it waits it keeps at most 64 frames
  and then stops reading from the tap. Typing still works during the wait: keys,
  Ctrl-C included, go to the terminal at once. A frame that is not delivered in 30 s
  closes the socket with 1013. The other direction keeps a short limit: if the
  runner takes no input for 2 s while 64 frames wait for it, the socket closes. When
  the tap drops a viewer that fell too far behind (`too-far-behind`), the relay
  forwards that error and then closes 1013, so the browser rejoins instead of
  showing a frozen screen.
- **Hidden release:** a tab hidden for 3 minutes closes its socket (1000, no
  reconnect caption) to free a viewer slot and rejoins by resume when shown.
- **Kept terminals:** a terminal you leave for another one, or for another page, stays
  open in that browser tab. Its screen, scroll position and selection are kept, and
  coming back shows them at once. For the first minute (20 s on a phone) its socket stays
  open, for at most three such terminals (one on a phone); it counts as a viewer. Then
  the socket is closed as above and the missed output is fetched when you come back
  (a resume by offset, or a new seed when that is not possible). A terminal not looked at
  for 30 minutes (10 on a phone) is let go of, as is the oldest one when a seventh is
  opened (a fourth on a phone) or the kept screens would take more than about 256 MiB
  (64 MiB). When the browser tab hides, all but the ones on screen (one, or [two side by
  side](#two-terminals-side-by-side)) close their sockets at once. After a server restart
  only those on screen reconnect by themselves. While
  nobody looks at a terminal, its program cannot write the clipboard, move the grid or
  show a notice in the page. For the first 300 ms of a return the page does not say
  "reconnecting"; keys typed before the stream is live are not sent, as on any connect
  (the next entry says what happens to them). A reload keeps nothing.
- **Typed without a connection:** text that you type or paste while a terminal that was
  live has no connection is kept, at most 4 KB, and shown in the corner of the terminal.
  Once the connection is back you choose: **Send** puts it into the prompt without Enter,
  **Discard** drops it. Nothing goes by itself, because the program may be on another
  screen by then. Enter, control keys and escape sequences are not kept; an Enter leaves a
  space. Where the program does not take a paste as one piece, line breaks and tabs become
  spaces. The text is in the memory of the browser tab only, with its terminal: it is
  there again when you come back to that terminal, and gone after a reload. A connection
  that is frozen but not closed takes keys as ever.
- **Quiet viewers:** a tap that says `park: true` in `hello` is told `{"t":"park"}` when
  its terminal leaves the screen, and `{"t":"unpark"}` at the press or key that brings it
  back, before the page changes (without a press: when it is shown). A press that does not
  lead to the terminal within 3 seconds is followed by `park` again, but not in the middle
  of a seed. The tap sends nothing while parked, so that socket may stay open until the
  terminal is let go of. When much was missed it answers with the current screen and a
  short history.
- **Newest lines first:** a terminal is opened with its screen and the last 2,000 lines
  (`history=2000` on the socket URL), on the desktop and on the phone, so the first screen
  does not wait for the whole history. The older lines are fetched when somebody reads
  them: when you scroll to the top, open Find, or open the phone's Read view (and so Copy
  all). That is a new full join, and the view returns to the row it was at. Until they are
  there, Find counts "3+ matches in the last 2,000 lines, loading the rest", Read says the
  same under its time, and a copy is labelled "Copied last 2,000 lines only". Then the
  search is made again and the snapshot is taken again by themselves. Once a terminal has
  its whole history, its later full joins ask for all of it, until the terminal is let go
  of. A terminal that comes back after a long absence is treated the same way. When the
  program clears its history (`CSI 3 J` on the normal screen, or a reset) nothing is
  missing any more. A terminal that ends while it holds the last 2,000 lines keeps those;
  closing it and opening it again brings the rest.
- **Refusal captions:** the relay close reasons are `idle` (1001), `slow consumer`
  (1013) and `service restart` (1012) and the reconnect caption names them; a bare
  1001 with no reason is a plain reconnect, not "idle". A
  refused upgrade is only a bare 1006 in a browser, so three consecutive closes
  before any frame show "cannot reach terminal, retrying". A ticket mint that hits
  an edge-auth lapse (a redirect, 401, or a 403 that is not the terminal gate's own)
  settles as "signed out, reload" with no timers until a kick, and the state
  reads "signed out", not "ended": the terminal may still be running; an offline
  fetch is captioned "offline" and retried; a mint 404 `terminal-not-found` after the
  session was live shows "ended" and keeps the transcript.
- **Stall policy:** the tap asks tmux for `pause-after=20`. When tmux pauses the
  client (`%pause`), the tap resumes it with `refresh-client -A '%P:continue'`
  and **reseeds** the twin: it waits for a quiescent point (50 ms quiet, bounded
  at 2 s), captures the pane twice around a `capture-pane -p -e -J` in one write,
  retries if output interleaved (up to 5 attempts), feeds the capture to the
  twin, restores modes, then replays the output that arrived after the second
  capture. Output the capture already shows is not fed again.
- **No watchdog runs.** The tap does not warn about its own lag and does not
  restart when the tmux server grows. The code for such checks exists with its tests
  (`crates/kb-term/tap/src/watchdog.ts`), but the tap does not start it; the pause
  above is the only limit on a stalled tap.
- **Program end:** a terminal is ended when every pane of its session is dead or the
  session itself is gone. tmux sends nothing when a program ends in a pane that
  `remain-on-exit` keeps, so the tap subscribes to the panes' `pane_dead` and
  `pane_dead_status` (`refresh-client -B`, which tmux checks once a second) and sends
  one `exit` frame with the exit code, or `code: null` when a signal ended the program
  or the session was removed. The panel then shows "ended" and the daemon emits
  `term.ended`. First the tap fetches the last output: tmux drops what its control
  client has not taken yet when a pane closes, so the tap compares the dead pane with
  its twin and adds what is missing to the stream (at most 10,000 history lines).
  When the screens agree it adds nothing, unless the stream stopped inside a
  character, a sequence or a frame: then it sends the screen again, so that the
  stream ends cleanly. It waits 3 s at most for that; what it finds later still
  enters the stream, behind the `exit`. The `exit` then goes to every viewer connected
  at that moment, after everything it missed: a viewer that waits for a screen gets it
  after the seed. The dead screen stays readable for viewers that join later; they get
  no second frame. A resume whose `mseq` is older than the `exit` gets it too, after the
  replay or after the seed that takes its place. A pane that runs again arms the next
  one; a viewer still waiting for a screen then gets that of the running program and no
  `exit`, and no later resume replays the old one. If the pane runs again before the
  `exit` went out, nobody gets that `exit`. A `%exit` that
  names a reason other than a lost server (`too far behind`, `access not allowed`), or
  a control client that dies without any `%exit`, is a lost control client, not an end:
  the tap exits with an error and its supervisor starts a new one (systemd, or the
  direct supervisor after 1, 2, 4, 8 and 16 s), which the viewers rejoin.
- **Tap restart:** a tap that starts beside a pane already in use reseeds its twin from
  tmux, history included, before it answers the first join, so viewers see the screen
  at once and not only after the program prints again. Until then every join waits, and
  answers `error{busy}` at the usual 3 s. The new tap has a new stream
  epoch: a viewer that comes back with its old offset gets a full join. The pane of a
  new terminal is blank and is not captured.

The server-to-client text frames are `hello`, `profile`, `imagedef`, `seed`,
`resize`, `sizechanged`, `gfxreset`, `exit`, `clipboard`, `error` and `pong` (the
tap's answer to a client `ping`, sent to that viewer only); the
client-to-server frames are `resumefrom`, `takesize`, `input`, `ping`, `park` and
`unpark` (unknown fields are rejected). `hello` may carry the capability bits
`pong: true` and `park: true`, and `seed` may carry `mseq` and `partial`; readers
must accept their absence. The golden JSON files of the kb-term crate are the
contract for the frames both languages use; `park`, `unpark` and `pong` are known to
the tap and the browser only, and the runner and the daemon pass them on unread.

## Grid policy

There is one grid per session (`window-size manual`). The runner records the
owner in a tmux user option, so it survives a runner restart; sizes are bounded
to 20..=500 columns and 5..=200 rows.

- **`kb-term attach`** takes the grid on attach and again on each window-size
  change (debounced); `--watch` never takes it and reads no stdin.
- **The phone** takes it through the explicit "Fit to phone" action, and again by
  itself only to keep that fit whole (see **The fit is kept** under [Phone](#phone)).
  A press that finds a local attach as owner needs no force and is never refused.
  Watching, the composer and the soft keyboard never move it.
- **The desktop panel** takes it on a Fit to window click or a text-size step,
  when the reader enters or leaves full screen in that window, and once when
  the terminal was just launched from that window. While the web owns the grid
  or nobody does, the grid also follows the window: a window resize, the side
  panels opening or closing, a second terminal opening, closing or changing its
  width beside this one, and the first time a terminal is live after it is
  opened or switched to (see "When the grid is taken" under [Desktop
  panel](#desktop-panel)).
- Taking the grid makes omp rebuild its transcript (ED2, ED3 and a full reprint
  inside one `?2026` frame) in every viewer.
- **Precedence: the web outranks a local attach** (operator ruling, 2026-11-20).
  One pure function in the runner decides every take:
  - no owner, or the same owner retaking: allowed;
  - the web owner (`kb-term`, shared by every web client) takes over a local
    attach owner (`local:<pid>`) **without force**: the "web panel" is the
    place where the operator sizes the session;
  - a local attach can **never** take the grid from the web, even forced: the
    take is refused `grid-owned` with a message naming the web panel;
  - between web viewers the owner string is the same, so the latest take wins
    (what a window does by itself is narrower: see "Two browsers" below);
  - any other owner pair keeps the old rule: refused `grid-owned` unless forced
    (HTTP 409 over the relay).
- **A stale local owner no longer blocks the web.** A crashed or killed attach
  leaves `local:<pid>` in the owner option; the web takes over it like any
  other local owner. A local attach started later takes the grid only when the
  owner is none or a local one.
- **The local attach does not fight the web.** An attach refused with
  `grid-owned` keeps running as a watch inside the mirror (it does not
  `exec tmux`: the empty key tables mean tmux's own attach could not implement
  "any key takes the size back"). Under a **local or other** owner the first
  keypress takes the size back and is not sent to the session. Under the
  **web** owner a keypress takes nothing and forwards nothing. When the web
  releases the grid (`release-size`, owner none) the next keypress takes it
  (and is not sent) and the attach resumes as usual.
- **A local attach cannot type while someone else owns the grid, and the runner
  enforces it.** The runner's `keys`, `paste` and `enter` check the grid owner
  for a viewer whose id is `local:<pid>` (the id an attach uses both as its
  viewer and as its grid owner): while `@kb_owner_grid` names another owner
  (the web relay, or another attach) the call is refused `grid-owned` with the
  owner in the message, whatever the sizes. This matters when a web take sends
  no resize (the web takes the grid at the attach's own size), so the attach
  has no marker to learn from. Owner none and the attach's own ownership pass,
  so a free grid behaves as before. Web viewers (the relay's own viewer, the
  composer, paste, the phone dock) are never refused by this gate, whoever owns
  the grid. The attach notices in two ways: the first key the runner refuses
  (the key is dropped, the status line shows, the attach keeps watching, no
  exit) and, without any key, its owner poll, which now runs while it owns the
  grid too and re-joins as a watch behind the status line when someone else
  holds it. While watching, the poll repaints the status line only when its
  text changed.
- **The attach's notices live on a status line, never in the mirrored rows.**
  The mirror owns the outer terminal's screen, so nothing else may be written
  at its cursor. The attach paints one reverse-video row on the outer
  terminal's LAST row: save cursor, move to the last row, the text fitted to
  the width, erase to the end of the row, restore cursor (no line feed is ever
  emitted). It is repainted when it changes, every two seconds, and after a
  stream write that ends between escape sequences and can have touched the row
  (the session's grid is at least as tall as the outer terminal, or the write
  erases the whole screen); it is erased when the attach exits or re-joins. The
  cursor save uses the terminal's single DECSC slot, which a harness that saves
  the cursor in one write and restores it in a later one shares, so the paint
  is kept to those moments. It says what the next key does: "web panel owns
  the grid", watching, detach with Ctrl-] . while the web owns it; "press any key to take the grid back (that key is not sent)"
  once the web released it (the attach asks the runner who owns the grid every
  two seconds while it watches); "another kb-term attach / another device owns
  the grid" with "any key takes it back (that key is not sent)" otherwise. A
  session taller than the outer terminal loses its last row to the status line
  while a notice is shown.
- **Every join starts from a clean screen.** The seed paints rows from the top
  without erasing, so each join first resets attributes, the scroll region and
  origin mode, homes the cursor, erases the visible screen and the
  scrollback, then writes the seed. What the outer terminal showed before (the
  shell line that started the attach, an earlier join's longer rows, a notice)
  can no longer survive under the seed.
- **The mirror repaints when the grid changes under it.** A `resize` or
  `sizechanged` marker for a grid other than the one the screen was painted for
  (the join's `profile`) makes the attach re-join with a fresh seed. That
  covers the attach's own take-size (its seed is taken at the old grid, the
  take lands after it, and tmux reflows wrapped lines), a web Fit and a release
  followed by a retake. An owning attach that did not take the marker's size
  asks the runner who owns the grid first: if someone else does (the web
  outranks a local attach) it re-joins as a watch behind the status line and
  never retakes on its own, so there is no resize loop (the replay of the very
  marker a repaint join was started for is never repainted again; that guard
  lives for that one join, so a later take of the same grid after a retake is
  handled like the first). While watching a grid of another
  width than the outer terminal, wrapped lines are painted at the session's
  width by the outer terminal's own autowrap, so rows can differ from the
  session until the grid matches again.
  The mirror paints the tap twin's scrollback and screen from the outer
  terminal's top row, so for a session that does not fill the screen the rows
  are history then screen; after a narrowing take, tmux and the twin can
  disagree on how many rows of such a pane are history (tmux keeps one more row
  above the visible area), which shows as a top row the session's own screen
  does not have. The outer rows equal the twin's.
- **Two browsers.** The daemon remembers which browser took a terminal's size last
  and whether it still has the terminal open: a browser names itself with a random
  id (`X-Kb-Browser`, kept as `kb-term-browser`) on a ticket and on a take, and the
  list says it as `grid_browser: {id, here}`. While another browser holds the size,
  say the phone after **Fit to phone**, a window that only follows its own size
  (it was resized, a side panel moved, the terminal was opened) leaves it alone. The
  size label then says "another browser", and Fit says why it is marked. A press on
  Fit, a text-size step, a launch and full screen take it, without asking. A browser
  counts as gone 60 seconds after its last connection to the terminal closed, so a
  phone whose screen went dark for a moment keeps its size. Then a window that shows
  the terminal follows its own size again by itself. Kept in memory: after a restart
  of the daemon the size is nobody's in particular until the next take. All tabs and
  windows of one browser are one.
- **Release.** `release-size` clears the owner only when it matches the web
  owner; a local owner is not cleared by it.
- **The tap follows the grid.** A take-size is a tmux `resize-window`, and tmux
  announces every window resize with a `%layout-change` notification, in order
  with the pane's output. The tap resizes its headless twin at that point of the
  stream (after the bytes already queued for it, never while earlier writes are
  unparsed), stamps a `resize` marker at the current offset so every live viewer
  resizes at the same point (a caught-up live viewer gets the marker at once,
  even when the pane prints nothing afterwards; an idle pane used to hold it
  until its next byte), and reports the new size in later `profile` frames; a
  joiner waits for a pending twin resize, so its seed and its profile agree. A
  repeat of the current size does nothing. At start the tap also asks tmux for
  the window's current size, so a tap restarted after a take-size does not keep
  the launch grid. That query is the only way the tap learns the size of a pane
  launched at a non-default grid (the session already has its size before the
  tap attaches, so no `%layout-change` ever follows): the tap's own 120x40 is
  just the value it holds until the reply. tmux marks each reply block with a
  flags value whose first bit is set only for a command this client wrote, and
  the tap pairs a reply with a command only for such blocks (the attach itself
  opens a block with the bit clear); a null or failed reply is retried five
  times 200 ms apart, then one stderr line names the session and the tap keeps
  its current grid until the next layout change. A `%layout-change` that lands
  while that size query is still in flight is newer than the query's answer, so
  the older answer is dropped and never overwrites it. Before the FUATTACH fix
  nothing resized the twin: `profile`, the web panel's header and terminal, and
  the seed of every viewer that joined after a take-size kept the launch grid
  (120x40) while the pane was larger, so a wider stream was drawn at the wrong
  width (rules wrapped onto a second row, rows doubled).
- **Why a single grid:** zellij moves a scrolled row into its scrollback only
  when the scroll region is the whole pane, so a local mirror's scrollback is
  complete only while the local pane equals the grid.

## Launch profiles

The runner builds the harness argv from a closed table; a caller never supplies
it. The closed set is the five harnesses (claude, codex, opencode, grok, omp) of the session model. The table at the
time of writing (the profiles module is the authority):

| harness | fresh-launch flags | profile env | resume tail | exit sequence | status |
|---|---|---|---|---|---|
| `omp` | none | `PI_FORCE_IMAGE_PROTOCOL=kitty`, `PI_CONFIG_FILES=<private overlay>` | `-r <sid>` | Ctrl-C, 300 ms, Ctrl-C, 300 ms, Ctrl-D | marked verified in the table's source comment |
| `omp`, `renderer: fullscreen` | none | the same; the private overlay has three more keys | `-r <sid>` | the same | see [omp full-screen renderer](#omp-full-screen-renderer) |
| `claude` | none; with a look `--settings {"theme":"auto"}` | `CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN=1` (the default `classic` renderer), `CLAUDE_CODE_TMUX_TRUECOLOR=1` | `-r <sid>` | text `/exit`, Enter | exit sequence not verified; the cgroup kill is the backstop |
| `claude`, `renderer: fullscreen` | none | `CLAUDE_CODE_NO_FLICKER=1` and the disable flag above is **absent** (and unset in the wrapper, in case the tmux server inherited it) | `-r <sid>` | text `/exit`, Enter | see [Claude full-screen renderer](#claude-full-screen-renderer) |
| `codex` | `--no-alt-screen` | none | `resume <sid>` | Ctrl-C, 300 ms, Ctrl-C | not verified; the cgroup kill is the backstop |
| `grok` | `--minimal --no-alt-screen` | none | `-r <sid>` plus `--cwd <cwd>` for an absolute clean cwd | Ctrl-C, 300 ms, Ctrl-C | **experimental** |
| `opencode` | `--mini` | none | `--session <sid>` | Ctrl-C, 300 ms, Ctrl-C | **experimental** |
| handoff (`omp` or `claude` target) | none | the target harness's profile env, plus `KB_TERM_ID` | `kb sessions handoff <sid> --to <harness> --transplant --launch --cwd <cwd>` replaces the harness binary (the session itself when it can be resumed, else a copy) | the target harness's | not verified; the cgroup kill is the backstop |

Fixed rules:

- **Resume** always passes the session id through the table above (the same
  tokens as the resume command the rest of kb prints). A bare continue is never
  emitted: `--kb-off`, `-c`, `--continue` and `--resume-last` are forbidden argv
  elements and a launch containing one is refused.
- **omp overlay** (written 0600 into the run directory for omp only; the user's
  global omp config is never read or written): `tui.maxInlineImages: 0` (this
  means *keep every image*, not "off"), `tui.resizeScrollback: rebuild`,
  `display.collapseCompacted: false`. `kb-term doctor` fails if the on-disk
  overlay does not carry these. It also sets `paste.largeMenuThreshold: 0`,
  which `doctor` does not ask for: from 100 pasted lines on (omp's default) omp
  otherwise opens a menu, the Enter of a message picks its first entry and the
  message stays on the prompt; with 0 the text becomes a chip and is sent. A
  terminal gets it when it is started or resumed after the runner's update. A
  full-screen launch adds [three keys](#omp-full-screen-renderer).
- **Pane environment is an allowlist.** Copied from the runner's own environment:
  `HOME`, `USER`, `LOGNAME`, `SHELL`, `PATH`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`,
  five `XDG_*` names, and the kb names `KB_DAEMON_URL`,
  `KB_TERM_DAEMON_URL`, `KB_TERM_TOKEN_FILE` (a path, never a token;
  [two daemons](kb-term-install.md#terminals-on-a-daemon-of-their-own)),
  `KB_CACHE_DIR`, `KB_BIN_DIR`, `KB_SESSIONS_DIR`, `KB_CAPTURE_SPOOL`, `KB_CAPTURE_LOCKS`. Never
  forwarded: outer-terminal identity (`KITTY_*`, `GHOSTTY_*`, `WEZTERM_*`,
  `TERM_PROGRAM`, `LC_TERMINAL`, `ZELLIJ*`, `ITERM_*`, `KONSOLE_*`, `VTE_*`,
  `WT_*`, `STY`), because harnesses derive terminal identity from the
  environment first. The wrapper also unsets any such name a server inherited.
  The runner adds `KB_TERM_ID`, and on a machine with a desk the variables a
  window needs (a closed list, see [Windows on the desk](#windows-on-the-desk)).
  An API key that direnv loaded in your own shell is therefore not there; see
  [Keys from direnv](kb-term-install.md#keys-from-direnv).
- **Handoff launch.** A launch carrying `handoff_from` (the source session id of a
  cross-harness handoff, see `kb sessions handoff` in [cli.md](cli.md)) runs
  `kb sessions handoff <sid> --to <harness> --transplant --launch --cwd <cwd>`
  in the pane instead of the harness binary, with the bare `kb` resolved from the
  pane `PATH`. The transplant file must be written on the host, which the daemon
  (possibly containerised) never sees, so the pane itself runs the kb CLI; that
  writes a new native session file and `exec`s `claude -r <new>` / `omp -r <new>`
  in the cwd. When the target is the tool the session came from, its own file is
  on the host, the cwd is the session's folder and it runs nowhere else, nothing
  is copied and the session itself is resumed under its own id. When the CLI
  fails it says why in one sentence and waits for Enter. The pane env is the target harness's normal profile env (above) plus
  `KB_TERM_ID`, and the exit sequence is the target's, so the resumed harness runs
  as in any kb-term launch and its beats bind the terminal to the new session.
  Rules, enforced by the server, the runner and the plan alike: `handoff_from` is
  a plain token (non-empty, at most 128 bytes, first character ASCII
  alphanumeric, the rest alphanumeric or `.` `_` `:` `-`); `harness` is `claude`
  or `omp`; it is exclusive with `resume_sid`; `cwd` is required and absolute.
- **Beats stay on.** kb-term never launches a harness with `--kb-off`, because
  the beats are what tell kb the session's state.

## Finding a session by its terminal

An address like `https://kb.example.com/terminals/<id>` is often all there is
when the work must go on somewhere else. `kb sessions handoff`, `read`, `show`
and `brief` take it, or the bare id, where they take a session id:

```bash
kb sessions handoff https://kb.example.com/terminals/ab12cd34ef --launch
```

For this the capture of a session holds one more line, the id of its terminal
(`<meta name="kb-terminal" content="...">`). Nothing else of the terminal is
stored: no text, no command, no prompt, no title, and no list of terminals. The
line also stays when the terminal is removed.

- **It is a hint.** The id comes from `KB_TERM_ID` in the environment of the
  session, which the session can change. It finds a session and decides nothing
  else: no gate, no binding, no typing into a terminal looks at it. Only its form
  is checked (1 to 32 of `a-z0-9`).
- **Several sessions in one terminal.** The last active one is taken, and the
  others are listed on stderr. Subagent sessions of omp and opencode are not among
  them: their captures name no terminal.
- **One-shot runs.** An agent in a terminal often starts `claude -p`,
  `codex exec` or `omp -p` there, and these inherit the terminal id. They are put
  behind every other session of the terminal and marked `(one-shot run)`. One
  that is alone there is still found. kb reads this from the stored transcript:
  Claude Code's `entrypoint` (`sdk-cli`, and `sdk-ts` or `sdk-py` for the SDK),
  codex's `originator` (`codex_exec`), and for omp an entry the kb extension
  writes into the session when omp runs without a UI. An omp run from before that
  entry, and a one-shot run of opencode, look like any other session. A Claude
  Code or omp session that was driven and also continued by a one-shot command is
  not one-shot. Of codex, kb knows only the originator the session was created
  with: a session `codex exec` started stays one-shot also after somebody resumed
  it and worked in it. Before the driven session has
  its first capture, the run is all kb knows of the terminal.
- **One terminal per session.** A session resumed in another terminal is found by
  that one from its next capture on, and by the old one no longer.
- **Which captures have it.** Those the hooks of Claude Code, omp, codex and
  opencode make. A grok session has none: it is captured by the job that ran it.
  Nor has a capture you start by hand, because the terminal you type in is not
  the one the session ran in; one that is made again keeps the id it had.
- **Not found** are a session with no capture yet and one captured before kb kept
  the id. A daemon older than this keeps the line in the file but does not index
  it: after its update run `kb reindex` on the sessions corpus, or wait for the
  next capture of the session.
- **The gate.** `GET /api/sessions/by-terminal/{term}` has the ordinary gate of the
  session routes and not the one of the terminals: it reads captures the same
  caller can list anyway. It never asks the runner, and does not say whether the
  terminal is there. `POST /api/lookup` reads the same sessions for a pasted
  terminal link; that one asks the runner whether the terminal is open, only
  after the gate of the terminals let the caller in (see "What a pasted text is"
  in [http-api.md](http-api.md)).

## Binding a terminal to a session

The runner exports `KB_TERM_ID` into the pane, and the `kb-beat.sh` hook adds it
to every beat as an optional top-level `term` (the beat wire stays `v:1`; see
`POST /api/sessions/beat` in [http-api.md](http-api.md)). The daemon binds the
terminal to the session when `term` is a valid id, the runner's list knows that
terminal, and the beat's pid equals that pane's `#{pane_pid}`. A `start` beat is
the rebind signal; a stale holder (waiting or cold) keeps a terminal against a
late bind of a different session until it ends.

A copy of a conversation is a session of its own. Made in the terminal (`/branch` or
`--fork-session` in Claude Code, `/fork` in omp) it runs in the same process, sends a
`start` beat and takes the terminal. Claude Code's `/fork` starts the copy in the
background: it inherits `KB_TERM_ID` but has another pid, so the terminal stays with
the first conversation, and the wake hook does not tell the copy about the terminal.
omp has no copy in the background.

The binding is in memory only. It is used to gate the composer (the server
refuses `enter` with 409 while the bound session is blocked; an unbound terminal
is treated as not blocked and its reply carries `x-kb-term-state: unbound`) and
to link the terminal and the session page. It never changes the derived session
state. For a Claude session it also lets the daemon read off the screen that a
question has its answer (see
[Blocked on you](live-sessions.md#blocked-on-you)), so `enter`, `paste` with
`enter` and the keys that answer a prompt look at the screen before they refuse, and
the reply of `read` never comes with a question that is over.

Known limit: the binding code's own header notes that a sub-agent that beats
`start` with the same term and pid could steal the binding. The omp extension no
longer lets subagents beat or take the process identity, so the known source is
closed for omp; other harnesses were not checked. An agent that sets no blocked
beat (for example a prompt that does not raise one) shows no choice bar.

What raises a block depends on the harness. omp raises one for a tool approval,
for its `ask` form (the blocked beat's `detail.tool` is `ask`; the explicit
`tool_result` of that call clears it) and for plan review (`detail.tool` is
`plan_review`; the explicit `plan_review_resolved` event clears it). The
operator can answer a plan review from the web app, on the Dispatch board's
Needs you card: "Approve plan" runs the plan (omp's `execute` choice, which
starts from a fresh context); "Keep planning" sends the operator's message, or
a fixed sentence when none is typed, back as feedback. Only the plan title is
sent to the daemon. If omp refuses the choice (the option is disabled or not
offered for that plan), nothing happens in omp and the review stays open at the
terminal, although the card is gone. The three
share ONE open-block set per session: the `unblocked` beat goes out only when the
last open block closes, so an approval that resolves while an ask form is still
open does not drop the choice bar. A subagent never touches the set, and a
shutdown or `session_stop` drops it silently, except that `session_stop` keeps
an open plan review: the session stays blocked until the review is answered,
even if a turn starts and ends meanwhile. The ask block has its own kill
switch, `KB_BEAT_ASK=0`, which turns off the ask beat only (approvals and plan
review stay). Up, Down and Enter answer omp's ask form (checked on omp 19.9.0) and
its approval prompt; digits do nothing in either (see
[Choice bar keys per harness](web-ui.md#choice-bar-keys-per-harness)).

## Open it on the web

1. Start a session on the kb host: `kb-term new <harness> --cwd <dir>` (add
   `--no-attach` to leave it running unattended), or launch one from the SPA
   (see [Start or resume from the web](#start-or-resume-from-the-web)).
2. The harness's first beat makes the session known to the daemon at once, so
   its page `/sessions/<id>` is there (it needs no transcript first). When
   `[terminal]` is admitted for you and the session is bound to a terminal, the
   terminal is in the Terminals hub (with its status and blocked mark) and the
   session page's one filled button is **Open terminal**, a link to the terminal's own page.
3. The session page shows a live-only card until the first capture exists:
   the header and live state, a caption saying the transcript lands at the end
   of the session's first turn, the button (a link) and, behind "...", the resume
   command. The terminal panel itself mounts only on the terminal's own page
   (`/terminals/:id`), never inside the session page.
4. When the first capture lands, the same page becomes the full card (files,
   commits, outcome and the rest) without a reload.

A session the daemon has never heard a beat from, and that has no capture, is
still a 404: the live-only card is derived per request from the in-memory live
registry and persists nothing.

## Start or resume from the web

For a caller the terminal tier admits (`terminal_admitted` on
`GET /api/identity`; with the tier off there is no control at all), the
**Terminals** door in the Spine opens the hub at `/terminals`, and **New
session** there is the one launcher (see [The Terminals
hub](#the-terminals-hub) for the launcher, its confirm step, the optional first
prompt and the `?launch=1&resume=<sid>` deep link). **Go on** on a
session page or list row is a link into that launcher, never a launch: the hub
opens the dialog prefilled from the session's own row and you confirm there.

Every session has that door, however old it is and whatever ran it. While its
session runs in a terminal the door is **Open terminal** instead. A session
that runs now outside kb, or as a helper inside a terminal, says so in words where
the button would stand ("Running outside kb. Go on with it where it runs."), because
**Go on** would start a second copy of it. **Go on here anyway** is behind the "..."
of its page, with that warning, and the launcher repeats it. It says so for as long
as the program runs, also after a silent night or a restart of kb: for Claude Code and
omp the runner looks which program holds the session
([below](#who-holds-a-session)). kb looks again right before every start, and an old page
or a saved link that would start a second copy is refused: "It still runs outside kb.
End it there first." Only **Go on here anyway** passes. The same holds where a
terminal ended and its session was gone on with outside kb: that row offers no Resume,
and its Restart is off and says why. When kb does not know where a live session runs, the
door stays **Go on**. The launcher asks for what is missing:

- **The tool.** A session goes on in its own tool, or in Claude Code or omp whatever
  tool it is from. One of a tool the web cannot launch goes on in one of these two.
- **The folder** is the session's own. When it has none, or the runner does not find
  it any more (a removed worktree), you choose another; one of the same project is
  proposed.

Into Claude Code and omp the launch carries `handoff_from`: `kb sessions handoff`
resumes the session itself when its own tool still has it, and else starts a new one
from kb's copy (see **Handoff launch** [above](#launch-profiles)). Any other tool gets
its own resume (`resume_sid`), so it must still have the session; when it does not,
choose Claude Code or omp. A bare continue is never sent.

<a id="move-here"></a>**Move here.** With `[terminal] move_in = true` (off by default, for
each machine) the page of a Claude Code or omp session that runs outside kb has the button
**Move here** in the place of that line. kb ends the program there and the session goes on
in a terminal here. It asks first: "It stops in the other window and goes on here. Programs
it started stop too." For Claude Code also: "Text you typed there and did not send will be
lost."

- The button is there only while the session is idle. While it works, asks, was typed in a
  moment ago, or something it started still runs, the page says "Busy there. You can move it
  when it is done." and the button comes by itself.
- **When anything is unknown, nothing is stopped**, and the page says "Go on with it where it
  runs." So it is for a session that has not finished a turn since kb started, after an
  interrupted turn or a manual compaction until the next one is finished, while a command you
  typed there with `!` runs, for another tool, for a session that two programs have, and on another computer.
- After it: "Moved. You can close the other window." and the terminal opens. Else "Nothing was
  stopped." with the reason; or "It stopped there. Press Go on." when it ended and could not
  start here; or "It has not stopped yet. Look at the other window."; or, when the answer
  was lost, "kb does not know if it stopped. Look at the other window."
- A page that closes changes nothing: the move goes on by itself. When kb itself is stopped
  between the end there and the start here, the session waits for **Go on**.
- Text that was typed there and not sent is not kept: kb cannot read it. The options of the
  start line do not come along. Nothing is moved by itself, nothing is forced, and a list row
  has no such button. The hooks have to be those of this version: an older one does not say
  that nothing runs in the background, and such a session is not moved.

[What the runner checks](#end-a-program-outside) is below.

<a id="move-trial"></a>**Try it by hand first.** The tests start only programs of their own,
so do this once for each agent, on each machine, before you trust the button. Use only
sessions made for it. If one line is not as written, set `move_in = false` and stop.

1. Set `move_in = true` and use the hooks and the `kb-termd` of this version.
2. Outside kb, in an empty folder, start `claude` (then the same with `omp`). Ask: "Say
   the word blue." Wait for the answer, then 15 seconds more. Its page shows **Move here**.
3. Type `!sleep 60` there. The page must not show the button while it runs. It comes back
   when the command is done; with Claude Code perhaps only after the next answer.
4. Ask it to run `sleep 60` in the background. The page says "Busy there." until the agent
   has said that it is done.
5. Press **Move here**, then **Cancel**. The program outside still runs.
6. Press **Move here** and leave the question open. Type a letter in the other window, then
   say yes. The page says "Nothing was stopped. It is in use there." Remove the letter.
7. Wait 15 seconds, press **Move here** and say yes. The other window is back at its prompt,
   and one terminal opens here. Ask: "Which word did you say?" It says blue.
8. Do 2 and 7 again from the phone, and once with the agent inside tmux or zellij: only the
   agent leaves, the window stays.

Then end the throw-away terminals. Nothing else on the machine may have stopped.

kb writes down which session the new one came from (`handoff_from`, or `started_from`
for a new session that takes nothing over) before it asks the runner, and fills in
the new session when its first verified beat names the terminal. When the terminal
ends without a session, the note says that nothing opened.

Nothing is sent until the Launch click. A harness in a directory it has never
trusted shows its trust prompt before any hook runs, so the new session may stay
unbound until you answer that prompt in the terminal itself. (omp asks no such
question unless it runs with `OMP_UNTRUSTED_PROJECT=1`.) While it is unbound
the page says the session appears in the list once the harness starts; it
re-reads the existing terminals list every two seconds until a session id appears,
the pane ends or two minutes have passed (it then stops polling and says so);
there is no extra event stream. When the row carries a session id the page links
to that session's page; the link is never followed for you, and a
harness may resume into a different session id than the one you resumed (the link
names whichever id the row carries). A refused or failed launch (400, 404, 429,
5xx) and a pane that ended (with its exit code) are shown as they are. Cancel
while a launch is in flight aborts the request; a late answer never opens a page
(a terminal the runner had already started stays in the hub).

**End** (a hub row's Actions menu, or the terminal page's header) asks first,
naming the harness and directory, then sends one `POST /api/terms/{id}/kill`
through the terminal gate (same-origin, intent header, no token). Cancel sends
nothing. The client never marks the terminal ended itself: the panel's exit frame
and the `term.ended` event do. A failure is a toast and leaves the row as it was.
A 200 for a session whose holder was already gone counts as success. A **stale**
or ended row offers **Remove**. For an ended (pane-dead) row it is the same kill.
For a **stale** row it is reap-only (`POST /api/terms/{id}/kill?only=stale`): a
stale row only means a holder did not answer the list's short probe, which a
slow live holder under memory pressure can also do, so the runner removes the
leftovers only when no holder answers and otherwise refuses (409
`terminal-not-stale`), and the page says "This terminal answered, so it is
alive. Nothing was removed." **Clear ended** does the same per row: pane-dead
rows are killed as before, stale rows are reaped only, and a row that answered is
named and left running. An old runner (without the `reap` op) makes a stale
Remove fail with 409 `terminal-reap-unsupported` instead of killing; update the
runner. Stale rows do not count against `[terminal] max_terms` (nor do pane-dead
ones); the limit itself is unchanged. Restart on a stale row asks first (the old terminal may be alive), launches the new one, then reaps the old one reap-only.
Close on the page is a plain disconnect, and it goes to the Terminals page (back to the
one the terminal was opened from, with its filters), on a computer as on a phone; leaving the page in any other way keeps
the terminal open in that browser tab for a while.

### Another way, and back to an earlier message

A conversation of Claude Code or omp can start again from just before one of your
messages. What was said until then is kept word for word: the host's `kb` copies the
tool's own session file up to that place under a new session id (the internal
`kb sessions handoff <id> --exact`), and the tool opens the copy. Nothing is summarized,
and the source is only read. The files of the project are not touched: they stay as they
are now, and both ways use the same ones.

- **Another way** opens the copy in a new terminal, in the same folder, tool and group,
  named `<name>, way 2`. The first terminal is not touched, so it is possible while that
  one works or holds text. Without a message the whole conversation is copied; that waits
  until it stops. Before the first message there is nothing, so a new session begins.
- **Go back** opens the copy in the same terminal, which keeps its address, name, pin and
  group. The runner types `/resume <id>` there. The earlier way stays as it is.
- **Return** opens the earlier way in this terminal again. It makes no copy and no link.
  When another terminal has it open, kb names that one and does not open it twice.

The steps are always the same: written down (`<state>/session-links.jsonl`, kind `way`
or `back`), copied, opened, and **done only when the tool says so**: its start beat, from
that terminal, with the expected session id. Another session that comes up is said as
that, and the terminal goes on resuming the earlier one after a pause. No word yet is
waiting; after 20 seconds the page is told that it takes long, and a start that comes
late still completes it. The same press sent twice is one act, and a copy that nobody
opened is used by the next press at the same place.

**Going back and returning touch a terminal in which you may have typed**, so they are
refused, with one sentence, when anything could be lost or cannot be told: it works or
asks; a command or a helper runs in the background, or kb cannot see whether one does; a
message is waiting to be sent there; there is text on the prompt, or the prompt cannot be
read; the terminal is being paused; the conversation is open in two terminals; kb has not
saved its last answer yet. The runner looks once more itself: it types without Enter,
reads the prompt again, and sends only when exactly its own text is there. What you type
meanwhile waits and arrives after it.

**No session gets two programs.** The new way is a copy that nobody has, so it can start
while its conversation runs. The earlier way is not opened while another program has it,
in a terminal or outside kb ([as for every other start](#start-or-resume-from-the-web)).

With the first message of a way that was taken back, both tools tell the model once that
the files were not (`kb-wake.sh`, `kb-omp.ts`).

What it cannot do:

- A message that you sent to Claude Code while it was working is no turn of its own for
  kb. A copy can end before it, at the last complete step, but only by its id.
- A command that never got its result, somewhere before that place, makes a copy
  impossible. So does a session file kb does not recognise. There is no check of version
  numbers; the shape of the file decides.
- An answer that you stopped with Escape has no end that a hook reports. kb then reads
  the end of the tool's own file, at most its last 2 MB. For omp it says that it cannot
  see what runs in the background until the next answer ends. The last words of a stopped
  answer may not be in kb; they are in the file of the earlier way.
- A plan file of Claude Code belongs to both ways.

It needs a `kb-termd` and a `kb` on the host that know it (`ways` in the answer to
`ping`). The routes are `/api/terms/way`, `/api/terms/{id}/way`, `…/go-back`, `…/return`
and `way_from` of a launch, see [http-api.md](http-api.md).

#### From here, on the screen

In the [Conversation view](#the-conversation-view) of a terminal, each message you wrote
has a button **From here** beside its Copy, also one that was left behind when you open
it. On a computer it shows with the pointer or the keyboard; on a phone it is always
there. Its room is reserved, so no text moves.

It opens a small sheet with your message and two actions. A press does it at once:

- **Try another way** opens a new terminal that starts just before this message. This one
  stays as it is.
- **Go back to here** starts this terminal again just before this message. The sheet says
  what stays in the earlier way: `This message and your 3 after it`. Only your own
  messages are counted.

When one of them is not possible it stays in its place, greyed, and says the one reason
under it. It becomes possible by itself while the sheet is open, for example when the
agent stops. A press that failed can be pressed again; it does not happen twice.

The same is in the **More** menu, on a computer and on a phone: **From an earlier
message...** lists the end of the conversation and your last five messages, with **Show
older**.

**Afterwards** one line stands above the prompt, until you send the first message:
`You went back to before message 12.`

- **Put that message on the prompt** puts your old text there, whole, with all its lines.
  It is never sent and never put there without the press. A secret that kb hid when it
  saved the message stays hidden, and pictures are not put back. In a new terminal the
  button comes when the session has begun: before, the program may show a question. It
  goes the way of a [quote](#the-conversation-view) and has the same limits: 20,000
  characters or 1,000 lines.
- **Return to the earlier way** opens the earlier way in this terminal again. With text on
  the prompt it says so and does nothing.
- After the first message the line is gone. **Switch to the earlier way** is in **More**
  then.

**Nothing scrolls when a terminal goes back.** The messages before that place stay where
they are on the page, and the new ones come under them. The same holds on another device
that shows this terminal; there the conversation itself says where it went back.

**The files.** Files stay as they are now, and both ways use the same files. Behind
**More** the sheet says what kb knows:

- `At least 2 files were changed after this message`, with their names and **See
  changes**, or `kb knows of no file changed after this message.` Commands may have
  changed others.
- Claude Code: it can put back some files it changed itself. Type `/rewind` in the
  terminal before you go back. It puts them back whole, so later changes to them are lost,
  and it does not undo commands. In a way that kb made it cannot put back files from
  before the two part.
- omp cannot put files back.
- The first message you send there sends the earlier conversation again, so a long one
  uses more of your limit.

**Where it is not.** Only Claude Code and omp have it, in a terminal of this kb, for a
conversation kb is sure of. For another tool, or for a session that runs outside of kb, no
button is drawn. A message kb has not saved yet has it greyed, and one that is only a
picture has none. `/btw` is no way of a conversation: in Claude Code the answer is only on
the screen, and omp keeps it in its own folder.

Pinned by `waysModel.test.ts`, `WaysHost.dom.test.tsx`, `ConvWentBack.dom.test.tsx`,
`roomUnder.test.ts` and `tests/e2e/spa-terminal-ways.spec.ts`.

## The web terminal (hub, page, rail)

The SPA side of kb-term is four things: a Terminals hub, one page per terminal
(`TermShell`), a right-hand rail of seven tabs, and the phone variants of each.
All of it sits behind the same gate as everything else on this page
(`terminal_admitted` on `GET /api/identity`; with the tier off there is no door,
no badge and no route). Nothing here reads terminal bytes to decide anything: the
rail, banner, badges and notifications are derived from the queries the SPA
already holds (the terminals list, `live-status`, the session card and the
capture-scoped conversation view), and each section says how fresh it is. The
one place screen text is shown outside a panel is [the hover
preview](#the-hover-preview), which displays it and derives nothing from it.

### Run state and names

Every terminal surface (the Terminals hub, the terminals column and the title
bar on a terminal's page, the header switcher, the hover preview, the right
rail's mini strip and the Now tab's charts) says what a terminal is doing with
ONE vocabulary of six run states:

| state | when |
|---|---|
| **needs you** | the harness is blocked on the operator (a permission, a question, a plan review) |
| **working** | the harness reports a turn in progress |
| **stalled** | a turn is in progress but the harness has been silent for a while |
| **idle** | nothing is in progress: the turn ended, or the session went quiet |
| **starting** | a live pane that no session is bound to yet (no beat has linked it) |
| **ended** | the pane is dead (the program exited), or its holder does not answer (a **stale** terminal) |

The state is the daemon's. It still comes only from the harness beats (the
derived session state and the blocked flag, through `live-status` and the
terminal row) plus the pane's own facts from the runner (the pane is dead; its
holder does not answer; a session is or is not bound). A stale terminal is
ended on every surface and in every reading of its row, whatever its last
report said: it files under Ended on the hub and in the terminals column,
the header switcher (which lists no ended terminal) leaves it out, the `[` /
`]` keys skip it, it does not count on the door badge, it is not a live
sibling in the Now tab, and nothing is pasted into it. The runner calls a
holder stale after ONE missed 2 s probe, so one stale read is not believed at
once (see "A stale row" under [The Terminals hub](#the-terminals-hub)).
Nothing is inferred from
screen text. A pin is not
a state: a pinned terminal is still working or idle and says so; the pin only
moves it up the order and puts a pin beside its name.

- **A mark and a word.** Each state has its own mark, a silhouette that reads
  without colour: a dot in a ring (needs you), a disc inside a broken ring that
  turns (working; still under reduced motion), a half-filled disc (stalled), an
  empty ring (idle), a dashed ring (starting) and a square with a bar (ended).
  Every surface shows the mark together with the word. Rows and cards carry a
  **run badge**: the mark, the word and the time the terminal has been in that
  state (none for an ended terminal, whose end time is not reported). In the two
  places with no room for text (a row of the small terminals column, the phone
  panel's title bar) the word is the mark's accessible name. The badge and the
  title bar's state pill share one look: the quiet states (idle, starting,
  ended) are a plain pill in muted ink, and working, needs you and stalled are
  the state's tone as a 6% tint with a 35% border, the word being that tone
  mixed 25% into the ink (measured at 4.5:1 or better in every theme and on
  every surface a row can have, the open row's `--accent-bg` included, by
  `runBadge.contrast.test.ts`); the mark keeps the pure tone. In the charts
  (the tally, the state ribbon and its key) one mapping colours a state:
  working `--ok`, needs you and stalled `--warn` (stalled drawn fainter), idle
  `--ink-mute`, starting `--ink-dim`, ended `--ink-faint`. Chart tracks are
  `--rule-hi`, and a stacked bar draws its track only when it is empty.
- **The activity headline.** Beside the badge a row shows one line saying what
  the terminal is doing, worded from the same rows: for needs you the pending
  request (its summary or question, else `Permission needed: <tool>`); for
  working `Last tool started: <tool>` or "Working"; for stalled `Quiet since
  <tool>`; for idle the last line of the turn, else "Waiting for your next
  prompt" or "Idle"; for starting "Waiting for the session to report in"; for
  ended "Exited cleanly", "Exited with code n" or "Ended"; for one paused,
  stopped or lost in a restart the line that says when (with the day when it
  was not today); and "Not answering"
  for a stale terminal that did not end (its pane may still be alive, so there is no exit to
  report). A stale terminal whose folder is unknown already sits under the
  "Not answering" heading, so its line reads "Nothing else is known about this
  terminal". A fact that is empty renders nothing: no empty harness chip and
  no dangling separator.
- **Automatic names.** A terminal's title is the first of these that yields a
  name:
  1. the label you gave it with Rename (40 characters), the same on every
     device. A manual label always wins. When a session is bound to the terminal
     the session has that name too (see "The name stays with the session");
  2. the harness's own session title, when the daemon reports one;
  3. the title the program set on its own terminal (OSC 0/2). The runner reads
     it from tmux and lists it for every terminal, so it needs no open panel;
     the machine's host name, which tmux gives a terminal whose program set no
     title, counts as none. The list is not polled, so a new title shows at the
     next list read, and at once where a panel for that terminal is open. (With
     a runner too old to report titles, a panel that was open for that terminal
     in this browser is the only one that saw it.) The title is
     stamped with the verified session it was seen under and names the terminal
     only while that session is the bound one: once another session (or none)
     is bound, this rung is skipped, so an old task's title cannot outrank the
     new session's name. A title seen with no verified session carries no stamp
     and applies until a newer title replaces it. The store keeps one rule: a
     title that differs replaces the stored one under the session it arrived
     with; the same title only ever gains a session (unknown to known, when the
     program titled itself before the first beat bound it) and is not moved
     to a different session. A new session is announced and the list read at
     once; when that read finds a new title and a new session together, the
     title stays with the previous session. The one correction: a title that an
     open panel saw in the last 5 s before that read is the new session's own;
  4. the daemon's derived name (the session's kb title, else its first prompt;
     see [live-sessions.md](live-sessions.md));
  5. the name this browser last saw the terminal carry, so a row keeps its
     name after its session ended or its live row went away;
  6. a fallback: "starting…" for a live terminal no session is bound to yet,
     otherwise the working directory's folder name with the
     harness and the start time ("kb, codex, 14:32"), so that two nameless
     terminals of one project can be told apart (not two started in the same
     minute), or the terminal's id for a stale row of which nothing is known.

  A candidate that says nothing the row does not already show is skipped (the
  harness's or a shell's own name, a `user@host` echo, a bare path, the project
  or the directory); a leading spinner glyph is dropped, so an animated title is
  one name; names are capped at 60 characters. No name is ever read off screen
  text. Every element that shows a terminal name, a project heading or a
  program title takes `dir="auto"`, so a right-to-left name reads in its own
  direction and is cut at its end.
- **Where labels and pins are kept.** On the terminal: the runner stores them as
  the `@kb_label` and `@kb_pinned` options of its tmux holder, and the terminals
  list carries them, so every device shows the same ones and they are gone when
  the terminal is. Rename and Pin are one `PATCH /api/terms/{id}`; the row
  changes at once, and a save that fails puts the old value back and says why.
  Another device follows through the `term.state` event, without polling. The
  runner cleans a label (control, zero-width and text-direction characters out,
  trimmed, cut at 40 characters) and never gives it to a shell or a tmux format:
  `#{...}` and `#(...)` in a label are text. A label set in a browser before the
  runner kept them moves to the terminal the first time the list shows that the
  runner can take it; where the terminal already has one, the terminal's stays.
  Until it has moved, the browser's copy is what shows there. A move that got no
  answer or a server error goes out again with a later list read (after 10 s, then
  twice as long each time, at most 5 minutes); one that was refused is tried again
  when the page is next loaded.
  A runner that predates this reports no label at all, and the browser then
  keeps its own as before (`kb-term-labels`, `kb-term-pins`).
- **The name stays with the session.** Rename on a terminal whose session is
  verified names the session as well, for Claude Code and for omp. kb keeps that
  name for the session (`<state>/session-names.json`), so the Worklog, the search
  and the session's page show it when the terminal is long gone, and a terminal
  that goes on with the session has it again. Rename is also behind "..." on the
  session's page and on its row in the Worklog; **Use the automatic name** takes it
  back. It wins over a title that the program sets later and is never written into
  the program's own files. Of several sessions in one terminal only the one that
  runs now gets it: after `/clear` or a fork the new session has its automatic name
  until you rename it, while the terminal keeps its label. A name typed before any
  session is bound stays with the terminal alone, and so does one that a page
  carries from an old terminal to its successor. The name of a paused terminal is
  that of its session.
- **Where names are kept.** The remembered names (rung 5, and rung 3 with an
  older runner) live only in
  this browser, in localStorage under `kb-term-names`, bounded like a browser's
  own labels and pins: 64 entries each, and all three
  are pruned to the terminals the daemon still
  lists whenever the hub loads a non-empty list successfully (never from a
  failed read). Labels and pins drop the oldest entry first. A program title
  that arrives at the cap evicts the name entry written longest ago; a name
  from the rows evicts the oldest entry of a terminal that is no longer listed,
  and is not stored when there is none. An empty program title never clears a
  remembered one. The names are written only when this tab's own terminal list
  or live rows change, never in answer to a rename or to another tab's write.
  Every terminal surface reads its rows through the same shared join, the hub
  page included, so names are remembered while only that page is open.
  The same entries also carry each listed terminal's last known directory,
  harness, start time, bound session, label, pin and program title (see "A stale
  row" under [The Terminals hub](#the-terminals-hub)); they are forgotten when
  the terminal leaves the list.
  They are never sent to the daemon and do not roam: another browser has your
  labels, but not the names this one remembered.

### The Terminals hub

- **The door.** The Spine has a first door, **Terminals**, shown only to an
  admitted caller. Its badge is the number of blocked rows in the terminals list
  that are still alive (a dead pane, a stale row and a snoozed session do not
  count), plus the [sessions elsewhere](#sessions-that-run-elsewhere) that ask for
  something (client-derived; no extra fetch).
- **`/terminals`** lists every terminal the daemon knows, joined with the
  `live-status` rows of the sessions bound to them (a left join: while live-status
  loads or fails the list still renders from the terminal rows). The page leads
  with a **state tally**: one segmented bar and a legend that count every
  terminal per run state (all of them, whatever the filter; an ended terminal
  counts as ended). Below it stand the [named groups](#named-groups), when there are any,
  and then every other terminal is **grouped by project**:
  the main folder of the repository the terminal is in, so all its copies
  (git worktrees) are one group from their first minute; else the folder's name. A
  declared project (`[projects.*]`) that covers the main folder comes first. The row of
  a terminal in a copy says which one, `copy: login-page`, on the phone too; a row in
  the main folder says nothing. The board, the prompt queue and the rules for new
  sessions are those of the same project. The terminal service asks git for this when a
  terminal starts and again once the answer is five minutes old; one that is older than
  this says nothing, and then a saved conversation from the folder, or its name, names
  the project as before. A group's header names the project, its
  most urgent state (mark and word) and a count per state ("2 working · 1 idle ·
  3 ended"). Its running terminals follow, and its ended terminals are
  folded inside the group under **Ended (n)**, open by default only when the
  project has nothing running. Groups are ordered by their most urgent state
  (needs you first, a project with only ended terminals last), then by the
  newest terminal, then by name, until you [move one](#move-a-whole-project); inside a group the running rows are ordered
  needs you (oldest block first), pinned, working, idle, and the ended ones
  (dead and stale alike, one tier) newest start first. Filters (project, harness,
  needs-you) live in the URL. A row
  opens `/terminals/:id`.
- <a id="sessions-that-run-elsewhere"></a>**Sessions that run elsewhere.** Under the
  projects, **Running outside kb (n)** lists the sessions that run in another program, and
  "n helpers inside your terminals" the ones an agent started in one of yours. Both
  are one closed line until one of their sessions asks for something, both follow the
  filters, and neither is there without a session. A row has the name, the state in
  words with its time, what the session is doing or asks, the project and the agent,
  and leads to the session's page: kb shows these sessions but cannot type in them.
  Which list a session is in is the daemon's word (`place` in
  [http-api.md](http-api.md)), the same for Claude Code and omp. What it does not
  know is in neither: a session of an agent whose hooks do not report (grok), one of
  Claude Code or omp that spoke last before kb restarted and has no saved copy yet, one
  seen for less than 20 seconds, any with the terminal tier off. A helper of a
  session outside kb looks like a session outside kb, and so does one inside a
  terminal whose installed hook is too old to pass the terminal's id on.
- **Questions and decisions.** The header says "n questions for you" and
  "n to decide" (messages between sessions that wait for you), each a link, each
  absent at zero. A project that has a board has a **Board** link beside its name;
  "..." (on a phone, **More**) leads to all boards and, when it is on, to Dispatch.
- **Plan limits.** One line under the tally says how much of each plan signed in
  on the host is used: the plan's fullest window with a bar, the percentage in
  words and when it resets. **All limits** opens every window, each with the time
  its figure was read, and **Refresh**. From 80% on a plan is "nearly full", and
  one that lets nothing more through is "used up"; each state has its own mark,
  colour and word. An allowance of one model family is listed there but does not
  stand for the plan. The launcher shows the line of the chosen agent's plan
  (Claude and Codex; omp's depends on the model). See [Plan
  limits](#plan-limits) for where the figures come from.
- **Heavy jobs.** While somebody runs or waits with `kb-term turn` on the host, one
  line under the memory line says what runs, for how long and how many wait. **All
  jobs** opens the list in its order: each job with its folder, its time, its
  terminal as a link, **Go first** (for one that waits behind another) and **Stop**
  (asks first). The row of a terminal with a job says "heavy job" or "waits for its
  turn". Without a queue there is no line. See [Heavy jobs one after the
  other](#heavy-jobs-one-after-the-other).
- **A row** has up to three lines. The first is the terminal's name (see [Run
  state and names](#run-state-and-names)), a pin when it is pinned, and the
  harness. The second is the run badge (mark, word, time in state), the
  attention marks (asks for you; finished a turn you have not seen) and the
  activity headline. The third, on desktop only, is a line of facts, each
  present only when it was reported: model, branch, cost, context use (a
  percentage and a meter), when the terminal started, and `full screen`. An
  ended row keeps only when it started. A row whose turn ended since you last
  looked says so, on the phone too (see [New since you
  looked](#new-since-you-looked)). Resting the pointer on a row shows
  [the hover preview](#the-hover-preview).
- **Answer from the list.** While a terminal asks (a permission, a question), its
  row has a second part: what is asked in words, the prompt as the terminal's
  screen shows it, from the question to the last option (read twice per question
  and after each key, never polled) and answer keys, the phone's choice bar's for
  that harness. The hover preview of a terminal that asks has the same prompt and
  keys, for the pointer (the row on the Terminals page is not previewed then: it
  says more). An answer never opens the terminal. A row that asks nothing does not
  change.
  - **A permission is one card.** One sentence, the whole command, the folder, a mark
    where the act is hard to undo, what kb does not know, and Allow once and Deny first:
    [the permission card](web-ui.md#the-permission-card), the same in the row, the hover
    preview, the conversation panel and the phone's dock. While the Dispatch board has
    the request, those two answer it there, from here, and no key is typed.
  - **Only the prompt you see.** What a session reports can be minutes old: Claude
    has no report for "it was answered", its block clears when the approved tool
    has ended. So the daemon hands out the prompt with a token made from exactly
    the lines that are shown, every key but Up and Down carries the token back, and
    the daemon reads the screen again and compares in the request that writes the
    key (`prompt` on `POST /api/terms/{id}/keys` in [http-api.md](http-api.md)).
    When the prompt changed, or the screen cannot be read, nothing is sent: the
    page says so and shows what is asked now. For claude, one prompt is not told from
    a later one with the very same words.
  - **All of it, or no approval.** Whoever sees only the end of a command must not
    approve it. A prompt whose top is off the screen, or that has more than 40 lines
    or 500 characters in one, has no keys, and the row says to answer in the terminal.
    When the program itself shows only a part (omp shows the first line of a command
    and "…", claude counts the lines it left out), the key that refuses is the only
    one. A character that has no width or that turns the order of the text round shows
    as a "�".
  - **Once.** An answer from another device, from the phone or from the Dispatch
    board takes the same lock on the terminal, and a prompt that has its answer
    takes no second one while the program still draws it. After an answer the keys
    stay off until the screen shows another prompt or the session asks something
    else. After 10 s without news the row says that the agent has not reported
    back yet; a prompt that is still there after 31 s did not take the key, and can
    be answered again. Keys typed into the terminal itself take no lock, but for 1 s
    after one the daemon sends no answer: the screen may be about to change.
  - **Enter says what it takes.** Enter confirms whatever the program has marked, and
    somebody may move that from another device. Where every option has its digit
    (claude) the row therefore has no Enter, Up or Down. Elsewhere (omp) the Enter
    key carries the words of the marked option; the mark is a part of the prompt,
    so a selection that moved is a prompt that changed.
  - **Never blind.** The keys work once the screen was read, and there are none when
    no prompt is found on it. A press counts only when the answers on the page have
    stood still for 0.7 s, and the repeats of a held key count for nothing: what
    has just come under the finger is not answered. A digit that the prompt has no
    option for is not shown. There are also no keys
    for a harness whose prompts were never observed (its options are shown as
    text), for a terminal whose session is not verified, or while the Dispatch
    board holds the session (an open act addressed to it; its own permission
    request waiting there is answered on the card instead).
  - A notification or a toast never carries an answer. The question and the screen
    are held in memory only.
- **Send to several.** One message for the terminals you choose. The button in the
  header (on a phone the row in its More sheet) puts a box on every running row of
  an agent and one for the whole project on each group's header, and opens a line at
  the bottom with the text. A shell has no box (a sentence would run as a command),
  nor has an ended row. Enter sends and Shift+Enter adds a new line; on a phone
  Enter adds the line, as in its composer. Escape in the field, or Cancel, leaves the
  choice and keeps the text until the page is loaded again. A filter does not take a
  choice back: the line says how many of the chosen are not in view.
  - **What is checked.** Nobody looks at these terminals, so each message is a paste
    with `if_free` (`POST /api/terms/{id}/paste` in [http-api.md](http-api.md)): in the
    request that writes it the daemon refuses, and writes nothing, when no session is
    linked, when the session asks something, and when somebody typed there in the last
    20 s without an Enter from the composer since. The page itself refuses a
    terminal in whose input line it left a text. **Not checked:** a text that has stood
    in the input line for longer. The daemon does not know of it and does not guess from
    the screen, so the message would be added to it; the page says so.
  - **An agent that works** can be chosen. Its row says what happens to the message as
    far as that is known: omp takes it into the running turn (its `steeringTarget`
    setting); of the others kb does not know it. Its screen never stands still, so the
    runner's wait for a quiet pane ends without an Enter after 5 s; the daemon then
    presses Enter all the same, unless the session asks something by then.
  - **A command** goes only when it is known to open no menu in every chosen agent
    (`PLAIN_COMMANDS` in `web/src/terminal/harnessCaps.ts`: `/compact` and the like).
    With `/model` nothing is sent, and the page says why. A text that starts with `@`
    is stopped too: it opens the list of files.
  - **Once each**, at most three at a time. Every row then says what came of it: sent,
    not sent and why, written but not sent (a question came between the text and its
    Enter), or not known (no clear answer, a time-out for one). Only those that were not
    sent stay chosen, and **Try again** sends to them. Nothing is sent again by itself,
    and the box for a whole project leaves out a terminal that has, or may have, this
    message. The field is emptied once every terminal took the text.
  - **Compare answers** stands beside what came of a message that at least two
    terminals took: see [Compare answers](#compare-answers).
  - The text goes in the request body only: it is in no address, log or event. It, the
    choice and the results are held in the page's memory, so they are still there on the
    way back from a terminal. The last message that two or more terminals took is also
    kept in this browser (`kb.term.compare`), to find its answers by, until fewer than
    two of these terminals are listed. There are no attachments and no list of past
    messages.
- **A stale row.** The daemon lists a stale terminal with every runner fact
  null (harness, directory, start time, pane pid, grid size) and without its
  label, pin and title. The list read
  fills them from the last facts that terminal reported: from memory for the
  life of the page, and all but the pid and the size
  also from this
  browser's storage (kept with the name memory in `kb-term-names`), so the
  terminal stays in its project, under its harness and in its place after a
  reload. The session id carried is the exact one bound when the terminal last
  answered, so the row still joins its session's live row and every surface
  shows the same title. A stale terminal of which nothing is remembered files
  under its own
  **Not answering** heading and is titled by its id. One stale read is not
  believed at once: a terminal that answered in the previous list read and is
  stale in this one is shown unchanged for that one read, and a settling
  read 3 s later confirms it stale or clears it. The settling read can itself
  hold a different terminal that misses its first probe just then (a row held
  in the previous read is never held again), which asks for one more: at most
  three reads in a row hold anything, and the read after them holds nothing. A
  settling read that fails is tried once more after another 3 s, and if that
  fails too the held rows read stale. The list still never polls. A dead pane
  is never held back.
- **Ended is not history.** An ended terminal is one the runner still
  holds an entry for: its pane is dead (the row says how it exited) or its
  holder does not answer (a **stale** row, which reads "Not answering"). Once it is removed
  (Remove, Clear ended) it is gone from the page. Neither the daemon nor the
  browser keeps a record of past terminals, so the page is not a history of what
  ran. One thing stays, and it belongs to the session: its capture says in which
  terminal it ran ("Finding a session by its terminal" above).
- **Search terminals and past conversations.** A field over the list (on a phone behind
  an icon in the header) looks for one text in every terminal and in the conversations
  kb has captured: a plain text of 2 to 200 characters, not a pattern, upper and lower
  case alike. It searches on Enter, never while you type. Both are asked at once, and
  each has a group of its own that is shown as soon as it is there; when one fails, it
  says so and the other stays. The field is there without a terminal too.
- **The group Open terminals.** The lines that hold the text are grouped by terminal, in the
  page's order, each with how far from the end it stands: at most the newest five
  per terminal, cut to 240 characters around the match, which is marked. A line opens
  its terminal, and on a desktop that terminal's Find starts with the match as the
  line spells it (press Enter there to go to it). `POST /api/terms/search` (runner op
  `search`) reads at most the last 5000 lines of the screen and its scroll-back, of
  ended terminals too while they are listed. Behind a full-screen program it reads
  both: what the program shows are the newest lines, the screen it hides and the
  scroll-back come before them. The host reads four terminals at a time and stops
  after 2 s: the page says how many were not searched. One search runs at a time; a
  second is refused, and a runner that predates the op is named as such. The text
  travels in the request body only: it is in no address, log, event or storage, and
  neither are the lines. The page keeps the last answer in its memory, so on the way
  back from a terminal the other lines are still there; emptying the field forgets it.
- **The group Past conversations.** Every conversation that holds the text, also when its
  terminal is long gone: its title, project, tool, when it ended and up to three lines.
  It is the search of the page Search and of `kb search`
  ([more](http-api.md#past-conversations)), so the same words name the same conversations:
  first those with the text as you typed it, then those with all its words in one message,
  then those with all its words somewhere. Within each, your own words come first, then
  the agent's, a helper's, what kb handed over, and what tools were told and answered; the
  newest first. A run that worked by itself (`claude -p`, `codex exec`, `omp -p`) is not
  among them: one line under them says how many there are and opens them, and what such a
  run was asked is called `brief`. A helper stands under the conversation it worked for. A line from a
  message the conversation went back from says `left behind`. A line opens the
  session's page at that turn, a helper's line the helper's own page when it has one, else
  the page of its conversation with that message on top. The arrow back leads here again;
  on a phone the search is then open, with its answers.
  **Go on** opens the launcher with the session, whatever
  its tool ([more](#start-or-resume-from-the-web)); a conversation that runs in a terminal now has **Open in**
  that terminal instead. `POST /api/terms/search/past` needs no runner. The keyword
  index names the conversations and the best captures are then read, so the text needs one
  whole word the index has, and it keeps 32 KiB of a long transcript. At most 12 conversations are shown and the reading stops after 2 s: the
  page says which ones were not read and when there may be more. The ways of one
  conversation are one result: what they share is shown once, and another way that holds
  the text in a part of its own stands right below with its lines. What kb adds to a
  prompt, such as recalled memories, is not searched. Secrets are taken out before a line leaves the daemon.
  The text and the lines are kept nowhere, as above; the recent queries of `kb queries`
  do not have them either.
- **Row actions** (the Actions menu; on a phone the row has one **More** button that
  opens a bottom sheet with an icon on every verb, Pin and End/Remove included):
  pin, rename (a label), **End** (a confirmed kill) or **Remove**
  (the same kill, which clears an ended row), **Restart** (ended rows only; resumes
  the bound session, or the one the terminal was launched to resume, in the same
  directory; disabled with the reason while the terminal is running or when
  there is no session to resume), **Review changes** (see [Review
  changes](#review-changes)), **Open beside** (desktop; next to the terminal this tab
  looked at last, see [Two terminals side by side](#two-terminals-side-by-side)),
  **Duplicate** (a fresh launch with the same harness and
  directory), and **Copy attach command** (the host-local `kb-term attach <id>`).
  The row's controls carry the terminal's name in their accessible names
  (`Pin <name>`, `End <name>` or `Remove <name>`, `Actions for <name>`; the
  phone sheet is titled `<name> actions`), so a list of them is never a row of
  identical buttons.
  **Clear ended** (a button with a trash icon under the groups, beside End
  all live on desktop) removes every ended row in view (a dead pane) after one confirm. A
  terminal that is only not answering stays, and the confirm says so: its holder may be
  alive and the kill would end it, so it is ended with its own End. The button is not
  offered when no row in view has a dead pane. **End all live**
  (on a phone, a row of the header's More sheet, with the live count) ends every running
  terminal in the filtered view (never rows the filter hides) after one confirm
  that asks you to type `END`; it is disabled, with a caption, when nothing live
  is in view. The ended terminal's own page offers **Restart** next to Back to
  terminals, through the same restart path as the row.
  Labels (40 characters) and pins are kept with the terminal and are the same on
  every device (see "Where labels and pins are kept" under [Run state and
  names](#run-state-and-names)). Restart starts a new terminal, so the page hands
  the old one's label and pin to it.
- **New session.** It opens the launcher (a modal on desktop, a sheet on a phone) at
  **your projects**, made from the sessions kb has captured (`GET /api/term-starts`):
  the one you started most in the last 30 days first. A row says the tool, the model
  used with it last, whether it opens full screen, when the project was last worked
  on, and its folder. The dialog itself starts nothing; you do, in one of these ways.
  - **The row** starts a new session in that folder and tool, with your rules, at
    once: it shows what it starts, so nothing is asked again. The first one has the
    focus, so Enter right after opening starts it. The model is only shown and not
    sent: a capture knows neither its provider nor its thinking level, so the tool
    starts on its own choice. The tool is that of the project's last two sessions when
    they agree, else the one used last anywhere. Full screen is how the newest terminal
    of that tool runs, else how this browser started it last.
  - **Go on** under it goes on with the project's last session, in its own tool and
    folder, when that was active in the last 7 days. While the session runs in a
    terminal, or its terminal is paused, the line is **Open** and leads there. Nothing
    is offered for one that runs outside kb. Nor is **Go on** there before the list of
    terminals was read: the session could be in one of them.
  - **Change** opens the form with the row filled in. **Start** starts it as it stands
    there; **First message and more** leads to the check, where a first prompt, the
    rules and **Save this launch** are. Enter in a field only leads to the check.
  - **All projects** lists every one, with a search in names and folders. **New
    project** starts one that is not there yet ([below](#a-new-project)).
    **Older sessions** searches all past sessions, to go on with any of them.
  - **What is left out**: sessions with fewer than two messages of yours (one-shot runs
    are such), those another agent started with `kb dispatch`, and those in temporary
    folders or in worktrees of agents (a folder named `tmp`, `temp`, `scratch` or
    `worktrees` anywhere in the path). A [separate copy](#a-separate-copy) that kb made
    counts to its project, and **Go on** goes on in it. A project that kb never saw a session of is there after
    its first capture; one made with **New project** is there at once, in the browser
    that made it. A project that a saved launch starts just the same is only in
    **All projects**.
  - **A folder that is gone** is said once, with a button to choose another one, and
    that browser does not offer it again until a session was started there. A folder
    that was typed and is not there can be made from the same message (**Create it and
    start**); the folder it goes in must be there.
  - **Whose button it was.** From a terminal's page (the **+** in the rail) and from a
    list filtered to one project, that project comes first.
  - <a id="a-new-project"></a>**A new project** needs only its **name**. The line under it says the folder that
    will be made, such as `~/work/my-garden`; **Change** opens its two parts. It goes in
    the folder most of your projects are in, or the one this browser was told last, or
    your home folder. **Keep a history of the changes (git)** is ticked: an empty
    repository, without a commit and without a remote. After the check, **Create and
    start** makes the folder on the host (`POST /api/term-folders`) and starts the tool
    in it. A folder with that name that is there already is not touched: **Start there**
    or **Choose another name**. When the folder was made and the start failed, **Start
    again** only starts. When git failed, the folder is there and the page says so before
    anything starts. **Use a folder that is there** is the form with a path.
  - <a id="from-a-repository"></a>**From a repository** (in New project) starts in something that is not on the
    machine yet: kb fetches it into a new folder and starts the tool in it.
    - **What you give it.** An address: https, ssh (`git@github.com:owner/name`), `owner/name`
      for GitHub, or what the browser shows for a repository, a branch or a pull request
      (then that branch, or the pull request as `pr-<number>`, is what is there). Where `gh`
      is signed in on the host, typing a part of a name offers your own repositories. A
      password in an https address is taken out before it leaves the page.
    - **Where it goes.** A folder with the repository's name, in the same place as other new
      projects; **Change** opens the name, the place and **Also the repositories inside it**
      (submodules, off). A taken name is said at once, and the next free one is used. When a
      folder in that place is a clone of the same repository, however it was fetched,
      **Open it** starts there instead.
    - **While it is fetched** a card says how far it is, in the launcher and on the Terminals
      page, with **Stop**. It does not need the page: close it, or lose the network, and the
      host goes on. The session starts by itself when the folder is there. The first message
      is kept on the host until a page shows that terminal and the tool is ready
      (as for any new project), and only one page writes it. You press Enter.
    - **When it fails** the card says why in a sentence: not found or no access (a server does
      not say which), no key on this machine, a server this machine never spoke with, no
      space, the network, too slow. **Try again** begins anew. What was half fetched is
      cleared away. What is not surely this clone's own is left, and its folder is named.
    - **Limits.** 60 minutes, 5 GB over the network, 1 GB of the disk stays free, three at a
      time. From 200 MB on, **Only the latest version** is offered (git's depth 1: all files,
      without the history before them).
    - **What it does not do.** No program of the repository runs, hooks included. No question
      of git or ssh is answered: a server whose key is not known yet is refused, so connect to it
      once by hand. kb trusts no folder for a tool: Claude Code asks about the new folder, and
      that answer is yours. omp and OpenCode do not ask: what the repository brings for them
      can run at once, and the check before the start says so. Whatever is set up on the host for `git` in general does count
      (a proxy, an LFS filter). The login you have for `git` is tried first,
      then that of `gh`. A `GH_TOKEN` in the service's environment is not passed on;
      sign in with `gh auth login`.
    - **Why the host's runner fetches it, and not a terminal.** A terminal would show git's own
      lines, which nobody reads on a phone, would wait for a password that nobody sees, and
      would leave a dead terminal and half a folder after a failure. The runner can say how far
      it is, stop it, and clear away exactly what it made. The price: a restart of the
      terminal service ends it, and the card says so.
  - **The first message of a new project waits.** Claude Code asks first whether it may
    trust a new folder, and a message pasted then would answer that question or be lost.
    So the message stands at the bottom of the terminal until the session is known, the
    tool asks nothing and its prompt had 2.5 seconds to be drawn; then it is written, without Enter.
    **Write it now** does not wait. The same holds for a folder that kb made and
    saw no session in yet. A tool that never names its session needs that
    button. The message is in the page's memory only: a reload loses it.
  - <a id="a-separate-copy"></a>**Work in a separate copy** is a tick in the form (**Change**, or a folder that
    is there), off by default, for every tool. Ticked, the session does not start in
    the project's own folder: the host makes a copy of it first (a git worktree on a new
    branch) and the session starts there, so two sessions do not write over each other.
    - **What it says.** The real name and where it comes from ("New copy login-page,
      from main as it is now."), how many changed files stay behind, and that the copy
      stays until you ask a session to clear it. Above the tick it says when another
      terminal works in the project. The name is what you type, else the day
      (`copy-12-30`); a taken name gets the next free one (`-2`).
    - **Where.** `.worktrees/<project>/<name>` beside the project's folder. It is made
      from the commit the MAIN folder is on, also when the form names a folder in another
      copy. A folder inside the project starts in the same folder of the copy.
    - **What goes along.** What is committed, and `CLAUDE.local.md` when git ignores it.
      No other ignored file: no `.env`, no installed packages. The first message ends with
      a note that tells the agent so, that uncommitted changes of the main folder are not
      there, and that ports and databases are shared. It waits until the tool asks nothing,
      and you send it.
    - **While it is made** the sheet says so. A slow disk has ten minutes. A repeated
      press, or one whose answer was lost, is the same copy. When it cannot be made, the
      sheet stays with everything you wrote and says why, and nothing starts in the main
      folder instead. What was half made is named and left. A terminal service that is
      stopped meanwhile does not wait for the copy, and says so when it is asked again.
    - **kb only adds.** It removes no copy and no branch, and it does not commit, merge or
      push. **No hook of the project runs** when the copy is made (`post-checkout` for
      one): a project that sets itself up with one needs that done in the session.
      Filters such as LFS do run, as with any checkout.
    - **Trust.** kb marks no folder as trusted. Claude Code keeps its answer for the
      main folder (tried with 2.1.358): a copy of a project it knows starts without a question, and one of
      a project it never worked in asks once, which the form says. omp asks nothing.
    - **Not offered** without git or a commit, for a bare repository, for one with
      submodules, and for one whose `.git` is kept elsewhere. A terminal service from
      before this says that it must be updated. A saved launch has no such tick.
    - **Afterwards** it is a folder as any other: Duplicate, Restart, a resumed session
      and a move keep working in it, and its project is the main folder's.
  - No row moves while the dialog is open, and a tap on a row that appeared or changed
    less than 0.7 s ago starts nothing. When kb has no project to offer, or the
    daemon does not know the route, the launcher is the form.
- **The form and the check.** The form has a working-directory field fed only by data
  the SPA already holds (the sessions list and the directories remembered in this
  browser; there is no directory-listing route) and harness chips (claude, codex, omp;
  opencode and grok marked experimental). The check shows the exact directory and
  harness before the single `POST /api/terms`. There are no mode or autonomy fields. An optional **model** (Claude,
  Codex, Grok and omp) is the name the tool itself takes after `--model`: the field
  suggests the families, the names used in this browser and the models kb has seen
  the tool run on, and takes any other; empty is the tool's own choice. It is for a
  new session: one that goes on keeps its model, and a running one changes it from
  its title bar (**Change model**). A runner from before this option refuses it
  (`urn:kb:errors:terminal-model-unsupported`, 409). An optional
  one-line **first prompt** is held in memory, pasted into the terminal **without
  Enter** once it is live, and never appears in a URL, the launch request or a log
  (only a saved launch stores one, and one with a timer sends it, below); a
  multi-line prompt is refused with a caption. A launch over `[terminal]
  max_terms` is shown (429 `terminal-cap`), never worked around: the hub header
  reads "N of M terminals" from `live_count` and `max_terms` on `GET /api/terms`,
  and nothing in the launcher starts at the cap, with a caption. A daemon that
  predates those two fields simply shows neither.
- **Rules for new sessions.** What you would write at the start of every session can
  be written once: a text for everywhere and one for each project, in Settings >
  Terminal > **Rules for new sessions** or in the launcher's last step, under **See or
  change them**. Claude and omp get both as standing instructions when their terminal
  starts, whichever way it does: the launcher, a saved launch, one with a timer,
  Duplicate, Restart, a resumed session or a paused terminal that goes on. Nothing is
  typed into the terminal, and a session that runs already is not told. The other
  tools have no such option and start as before.
  - **Which project.** The one of the nearest folder, on the way up from where the
    terminal starts, whose name has rules. So a folder inside a project and a worktree
    below it have the project's. When none has, the main folder of the repository is
    looked up the same way: a copy that lies anywhere else has its project's too. The
    name is that of the folder as it is spelled, capitals and all.
  - **For one launch without them**, untick **Start with my rules**; the box names the
    texts that go with it.
  - The daemon keeps them (`term-rules.json`, schema `kb-term-rules/1`, in a backup;
    at most 4096 bytes each) and hands them to the runner, which writes them to a
    private file beside the terminal and names it on the tool's command line
    (`--append-system-prompt-file` for Claude, `--append-system-prompt` for omp). A
    session that starts through `kb sessions handoff` gets them from there
    (`KB_TERM_RULES_FILE`). When the terminal service on the host is older than this,
    sessions start without them, and both places say so. A session another agent
    starts with `kb dispatch` does not get them.
- **Saved launches.** A terminal you start often can be saved: **Save this launch**
  beside Launch on the confirm step asks for a name (at most 60 characters) and
  keeps the harness, the folder, the full-screen choice, the model and the first prompt. The
  saved ones (at most 50) are a list on top of the launcher, on desktop and phone: three,
  and the rest behind **All saved launches**.
  One click starts one: the row shows the harness, the folder, and whether a first
  prompt is pasted, and it was confirmed when it was saved, so nothing is asked
  again. On desktop the button beside **New session** opens the same list as a
  menu, each with its harness and folder; it is there only while something is
  saved. In both the arrow keys move and Enter starts; a held Enter does not
  repeat, and a tap on a row that appeared or moved less than 0.7 s ago
  starts nothing. While a launch waits for its answer the page says
  "Launching…", and neither New session nor a saved launch can be started; closing
  the launcher ends that wait, not the launch on the host. A saved launch goes through the same `POST /api/terms`, the same
  checks and the same `max_terms` as the form, and its first prompt is pasted
  without Enter: a folder that is gone gives the launcher's own message, and the
  saved launch stays. Each one can be renamed, edited (it is loaded into the form;
  **Save changes** writes it back) and deleted (asked first). A resumed session
  cannot be saved. The daemon keeps the list (`/api/term-launches`, one file,
  `term-launches.json` in its state directory, schema `kb-term-launches/1`), so
  every device has the same one, and the `term.launches` event, which carries no
  text, shows a change on the other pages without a reload. A write based on an
  older list is refused: the page says that the list changed on another device,
  loads it again and overwrites nothing.
- **A saved launch that starts by itself.** Tick **Start by itself at a set time** in
  the save form, choose a time and the days: kb starts that terminal then, names it
  like the saved launch, and sends its first prompt, Enter included, once the agent is
  ready. No page has to be open. It is off until you tick it, needs a first prompt
  and works for Claude and omp, which tell kb when they are ready.
  - **The time** is that of the clock where you set it, also after the clocks change
    and also when the daemon runs in another time zone. A time the clocks skip is the
    moment they go on.
  - **Once.** A start is written down before it happens, so a restart in the middle
    starts nothing twice. When kb was not running at that time it makes up for it
    within 15 minutes; later than that it says that the start was missed.
  - **It leaves one out** while the terminal of the time before still works or asks
    something. A terminal that has finished stays open and counts for
    `[terminal] max_terms`: end it when you have read it. After a restart of kb, and
    after hours in which nothing was heard of that terminal, kb reads how it stands
    from the end of its transcript. When it cannot tell, it starts nothing and says so:
    end that terminal, or start this one by hand. That can also happen with one that
    has finished, when its agent moved to another folder or has no transcript yet.
  - **It sends nothing** when the agent asks something first (whether it may trust the
    folder), when somebody was faster and typed in the new terminal, or when the agent
    was not ready within a minute. The terminal stays open for you.
  - **When something went wrong** the Terminals page says what and why, with a link to
    the terminal if there is one, until you dismiss it on any device; the devices with
    [push messages](#push-messages) get one too. The row in the list shows the next
    start and what came of the last, and **Turn the timer off** in its actions stops it.
  A saved launch can run kb's own upkeep: see
  [running upkeep on a timer](../plugins/kb-memory/README.md#running-upkeep-on-a-timer).
- **Deep links.** `/terminals?launch=1&resume=<sid>` opens the launcher prefilled;
  the harness and directory come from that session's own row, never from the URL,
  the two parameters are consumed at once, and a GET never launches anything.
  `?launch=1&past=1` opens it at the past sessions, to choose one, and
  `?launch=1&from=<terminal id>` with the project of that terminal first.
  Session pages and list rows carry **Go on** doors to it. `/sessions`
  keeps one link to the hub.
- **Pull requests.** Under the row of a terminal whose agent opened a pull request
  with `gh pr create` stand its number, title and checks: "3 of 22 checks failed",
  "14 of 22 checks done", "all 22 checks passed". Each is a link to GitHub. Open ones
  come first; one that was merged or closed stays for a day; three at most, and the
  rest is a number. It does not matter in which folder or worktree the agent works: kb
  reads which pull requests a session opened from its capture, so a new one shows
  when the turn it was opened in was captured. How they stand comes from kb-code
  (`[kb.*] code_url`), which asks GitHub at most every 30 s while checks run, for
  repos it is configured for. Without kb-code only the newest one is there, as a link.
  One that a subagent opened, or that was opened on the GitHub site, is not known. The
  cards of [To review](#to-review) have the same line.
- **Merge when green.** An open one that is no draft and has no failed check has a button,
  **Merge when green**, or **Merge** when all its checks have passed. It shows the message
  first and then sends it to the agent of that terminal, by the rules of a message to
  several: not while the agent asks something. The agent waits for the checks and merges;
  kb itself has no access to GitHub and merges nothing. If a check fails, the agent says
  why and does not merge. Beside the pull request stands "told to merge it", on every
  device, for a day at most. It goes when a check fails. The button is back when all
  checks have passed and the agent has been at rest for three minutes, with nothing of
  its own in the background, and the pull request is still open. When the agent has seen on GitHub that it is merged, every device with
  [push messages](#push-messages) gets one message with its number, after the turn was
  captured. An agent that merges but does not look afterwards, as the message tells it to,
  is not reported.
- **On a phone** the hub is one column. The header holds the title, **To review** and three icon
  buttons, **Search terminals and past conversations** (it opens the field), **Upload a file** and **More** (a sheet headed "N of M terminals", warn at the cap,
  holding Send to several, the way back to the answers compared last and End all live). The filter strip is one scrolling line: the needs-you pill is the
  Needs filter, and project chips lead with a folder icon. The state tally shows here too.
  A group is its header line and its rows; a row is a two-line card (the name and harness,
  then the run badge with its word for every state, the attention marks as icons and the
  headline; no facts line and no hover preview) with a **More** cell at the right; the
  note about where a label is kept ("same on every device", or "kept in this browser" with
  an older runner) is a hint inside the
  Rename field. **New session** is a floating button at the bottom right (it shows its
  label while the list is short, and hides while a sheet, the launcher or a rename input is open). The launcher
  sheet has one close control (the X at the top). Its projects are one column: the row's large
  part, then its last session and **Change** side by side. The form has a two-column grid of
  harness tiles and one full-width button. Close on a terminal's panel goes to the hub, on every screen.

#### Your own order

Move one row of a list of terminals and its **block** stands still from then on. A block is
a project, or a [named group](#named-groups). The blocks themselves [can be moved
too](#move-a-whole-project).

**Beside an open terminal nothing moves a row but you**, also where you never moved one. There
the column at every size, the list of Alt+J with its numbers, Alt+Down / Alt+Up and `[` `]`
have one order: the named groups and then the projects, both by name (or as you moved them),
and in each the oldest terminal first. Opening a terminal, keeping it open, a question, a state, a message and a pin
change what a row says, never its place, so the keys go through all of them. Who waits for you
is said by the mark and the words "needs you", and Alt+N goes there.

The Terminals page and the phone's switcher order a block you never touched by themselves: who
needs you, the pinned ones, what works, the newest.

- **With the mouse** drag a row to another place in its list; a line shows where it lands.
  **With the keyboard** press Ctrl+Shift+Up or Ctrl+Shift+Down on the focused row; the
  focus stays on it, and a screen reader hears where it went. **From its menu** on the
  Terminals page: **Move up** and **Move down**. On a phone only the menu moves a row, so
  scrolling never drags one. In the column you drag, or use the keys.
- **A row moves inside its list**: the running terminals of a project or a group on the
  page and in the column. To put it in another group, use **Move to group…**. The ended ones are not moved.
- **Nothing else moves a row then, on any list.** A question, a new message or a state changes its mark
  and the counts, never its place; Alt+N still goes to the next one that needs you. **Pin to
  the top** puts it first in its block. In a list of several blocks the ones that stand still
  come first. In the phone's switcher such a row is not lifted into "Needs you".
- **A new terminal goes to the end** of a block that stands still. One that is closed leaves
  no gap, and when its session comes back it has its place again.
- **Started again, it has the same place**, in a block you never touched too: after Go on,
  Resume, Restart, a pause, or a restart of the machine, of kb or of the runner. A new
  terminal has a new id, so kb follows the session it was started with or that was
  verified in it, never a guess. One whose session kb does not know has **Start fresh here** on
  its card: the new terminal takes its place. A second copy, a fork, another way of the
  conversation and a **Duplicate** are rows of their own, next to the one they come from.
- **One order for every list.** The page, the column, the switcher, `[` `]` and
  Alt+Down / Alt+Up read the same one, on every device: a row moved in the column is moved
  on the page too. It is kept by the daemon in
  `<state>/term-order.json`; two devices that move at the same time both keep their move.
- **Use the automatic order** is in the small menu at the head of a list you put in order
  (in the group's own menu for a named group on the page). It is there only then. In the
  column that order is the oldest first.
- **Limits.** A plain shell is opened with
  `kb-term` on the host and has no session, so one opened again is a new row; while it runs,
  a restart of kb or of the runner changes nothing. An older daemon keeps no order: nothing
  of this is offered then.

<a id="move-a-whole-project"></a>**Move a whole project, or a named group.** Its terminals go
with it, those in its worktrees too.

- **With the mouse** drag its heading; a line shows where it lands. **With the keyboard**
  press Ctrl+Shift+Up or Ctrl+Shift+Down on the focused heading. **From the menu** beside the
  heading on the Terminals page: **Move up** and **Move down**. On a phone only that menu
  moves one. A screen reader hears where it went, and at either end of the list that it
  moves no further.
- **It goes where you put it**, also a project above a group or between two of them.
- **From the first move on all of them stand still**, in the order you saw then with your one
  move made. A question or a new message moves none, on the Terminals page too. A new project
  or group goes to the end. One without a terminal keeps its place for when it comes back;
  the 1000 seen last are remembered.
- **One order everywhere**: the column at every size, the list of Alt+J with its numbers,
  Alt+Down / Alt+Up and `[` `]`, the Terminals page, and the lists of the phone's switcher
  (there "This project" and "Needs you" are still lists of their own, above the rest). It is
  kept with the order of the rows, so it is the same on the computer and the phone, and after
  a restart.
- **At its medium and small size the column has no headings**, so nothing is taken hold of
  there: it shows the order. Make it large (Alt+Shift+J), or use the Terminals page. A line
  stands between a named group and what is beside it.
- **Back to order by name** undoes it: in the menu of a heading on the Terminals page, and in
  the small menu at the head of the large column. It is there only then. The Terminals page
  again puts first the projects that need you. The order of the rows stays.

#### One window per project or group

A browser window of kb can be about one project, one [named group](#named-groups) or
everything. The address says which: `/terminals?project=<name>`, `/terminals?group=<id>`,
or neither. One button says it and changes it: at the head of the column beside a
terminal, and among the filters of the Terminals page. It reads **Everything**, or the name.
Press it and choose: everything, a group, or a project, each with who needs you there.

- In the column the terminal of that choice that was open last comes up, when it still runs.
  A terminal that belongs to the new choice stays open. On the Terminals page you stay on the list.
- Each line is a link: Shift+click opens it in a new window, Ctrl+click in a new tab.
- In the smallest column the button shows the picture of the choice and as much of the name as
  fits; the whole name is in its tooltip.

Or keep a bookmark:

| Bookmark | The window is about |
|---|---|
| `/w/p/<project>` | that project |
| `/w/g/<group id>` | that group (the id is in the address after you open the group) |
| `/terminals` | everything |

The first two only open the window: the page goes on at once at the ordinary address, and
Back does not stop on them. With both words in an address the group counts. With a slash and a
page behind them (`/w/g/<group id>/terminals`) the window stays at that address: that is
[the app on a phone](#an-icon-on-the-phone-for-one-group).

- **It stays what it is.** The column, its keys, the list of Alt+J, Alt+Down / Alt+Up,
  `[` `]`, the counts and the way back all keep to that project or group, also after a reload.
  Another window of kb never changes it. A project has all its terminals, also those that stand
  in a group and those that work in a copy; a group has its terminals of every project.
- **The others are not lost.** Alt+J has them in **Elsewhere** at the end of the list, and finds
  them by a text. When nobody in this window needs you, Alt+N and `n` open that list at who
  waits elsewhere; nothing opens by itself. A terminal chosen there opens in this window, which
  stays about its own project; it has no row in the column then.
- **The foot of the column** says `Elsewhere: 2 need you` while somebody waits elsewhere; press it
  for the same list. With a terminal open that is not of this window, a second line says so,
  with a link that shows its own project or group. No row moves for these lines, and without a
  reason there is none. The Terminals page has the first line under its filters.
- **A notice comes once**, in the window it belongs to: see
  [When you are in no kb window](#when-you-are-in-no-kb-window).
- **The title begins with the name**: `demo: (2) Fix the login form`. The name is always first and
  the number counts that window's terminals only. A window of everything has the title it always
  had. The badge of an installed app counts all of them.
- **The last terminal.** A bookmark opens the terminal that was open last in that window, when it
  still runs; so does the Terminals door from another page of kb. **All terminals**, Back and
  a reload show the list. After a restart of the browser it is the last one of any window of that
  project. On a phone the list is always shown.
- **What you start belongs to it.** New session proposes the window's project first. In a group's
  window what you start joins the group, and the launcher says so. A session that goes on joins
  only when it never had a place of its own.
- **When it is empty** the page says so, and offers a new session or everything. A closed group
  can be opened again there. The window never turns to something else by itself.
- **On a phone** a project is one filter of the Terminals page, as before: the switcher and
  the tab bar are about everything.
- **Limits.** A terminal's address carries the project's name or the group's id now, so a link
  you copy says it; the page counter of kb keeps only the kind of page. One terminal in two
  windows has one size, as always. Sessions outside kb are in a project's window, never in a
  group's. Review, Ideas and Compare are about everything. An older daemon has no groups: a
  group's window says that it is not there.

**On your desktop.** Go to the desktop you want and open the project's bookmark in a new
window: a new window opens where you are, in every window manager, so no rule is needed. Make kb
its only tab, because a window has the title of the tab in front. For more, kb gives two things
that do not change: the address, and a title that begins with `<name>: `. Examples for some
desktops, a key and an entry for the menu are in [desktop.md](desktop.md).

#### An icon on the phone for one group

On an Android phone with Chrome or Firefox a group or a project can have an icon of its own beside the
one of kb. It opens that group only, without an address bar, and is an entry of its own in the
list of open apps. Nothing changes for who does not use it.

**Put it there.** Open kb in Chrome, not from its icon. On the Terminals page open the menu of
the group's heading and press **Put on the phone**. For a project press its chip among the filters,
then the menu of the page (the three dots at the top). The page of that group or project opens, at
an address of its own, with a line at the top:

- It has the button **Install**: press it.
- It has no button: open the menu of Chrome, **Add to Home screen**, **Install**.
- In Firefox there is never a button: open the menu of Firefox, **Add app to Home screen** (or
  **Install**). The icon of kb can stay. Without the word *app* it would be a bookmark.

A group that an agent made is kept by this, as with **Keep** in its menu: else kb would close it
when its last terminal ends, and the icon would lead to nothing.

**kb is installed already, or Chrome offers only a shortcut.** The app of kb covers every address
of kb, so Chrome takes the page of a group for a part of it and does not offer to install it.
Remove the icon of kb, put the groups on the phone first, and add kb last. The icons do not
disturb each other after that. A group that comes later needs the same: remove kb, add the group,
add kb again. A shortcut is no app: it opens in Chrome with its address bar.

- **The icon** has one to three letters or digits of the name on a colour: `Web shop` is WS. A
  name without a letter the font has (emoji only, Chinese, Arabic) has a drawing instead. A project has its
  colour of the left column. One named `kb`, as the app, is `kb terminals` there, with KT. The pictures you choose for projects there are kept in that
  browser only, so the icon does not have them.
- **What opens in it.** The list shows the terminals of that group, and every page of kb works
  inside: a terminal, a document, the search, a session. Each stands under `/w/g/<id>/` or
  `/w/p/<project>/`. Back goes one page back, and from the first page out of the app.
- **What opens with a thin bar, or in Chrome.** Everything outside that address: **Show
  everything**, a link that opens a new tab, a site that is not kb. Back or the cross of the bar leads
  back to the group.
- **Links beside the app.** Such a link lies over the app and hides the terminal. The browser of the
  app does that, and a page cannot ask it for a real tab. It can give the link to another browser:
  Settings > Terminal, **In the app on this phone, open links in Chrome** (in an app of Chrome:
  **in Firefox**). Off by default, and set in each browser. The link then has its own place among the
  open apps, and the terminal stays. That browser must be installed, you log in there once for links
  to kb itself, and the browser of the app may ask first. After a Cancel, or two links within
  seconds, a link opens over the app as before, for an hour after a Cancel. So does a link inside a
  document that leads out of kb.
- **No other project is offered there.** Alt+J and the switcher still have the others, under
  Elsewhere, and one chosen there opens in the same app.
- **A group that is closed or gone:** the page says so, and **Show everything** leads to all
  terminals. A closed one can be opened again there. Remove the icon by hand.
- **Another name.** The page has it at once. The name and the icon on the phone follow only when
  Android renews the app: Chrome looks at most once a day, when the app is opened, and may wait
  until the phone is charging and on Wi-Fi. To have it at once, remove the icon and add it again.
- **A notification** is the same one as before, and comes once. When an app of a group is open and
  the terminal belongs to it, a tap opens it there. With Chrome it does so also when no page of kb
  is open; Firefox then opens the browser.
- **Settings are shared.** All of them are one site to Chrome: one login, one switch for
  notifications, one set of drafts.
- **Needs** HTTPS, like every app of a browser. The entry is in the phone layout only, and not
  inside an installed app. An iPhone is not tested.

#### Named groups

A group with a name of its own holds terminals of any project. A daemon without
`/api/groups` shows and sends nothing about them, and with no group open the page is
as it is without them.

- **Where they stand.** Before the projects, by name, until you [move
  one](#move-a-whole-project). The running terminals of a group
  are the pinned ones first and then the oldest first, or in [your own
  order](#your-own-order), so neither a heading nor a row moves when a state changes. A row under such a heading says its project in small text,
  on a phone too. The link to a project's board stands only in the project's own heading;
  every board is in the page's **More**. A paused, killed or restarted terminal stays in its own section and
  says the name of its group.
- **Nothing jumps.** A terminal that an agent or another device moves stays under the
  heading it is drawn under, on every list of this browser tab, until the page is opened
  again, another terminal is opened, or the tab is shown again. A move made here shows
  at once, and a terminal that is new to the list goes to its group directly. The lists,
  the header and the keys walk one order all the while (`terminal/groups/heldPlaces.ts`).
- **Move to group…** is in the menu of every row and in **More** of an open terminal,
  the same window in both (`terminal/groups/MoveToGroup.tsx`): where it is now and who
  put it there, the open groups, **By project**, and **New group…**. One press moves it;
  the message that says so has **Undo**, which puts it back where it was. A group that is
  gone by then (closed, or an agent's own that the move left empty) is made again under
  its name, and that is said. A move that is refused is put back, with the reason. An open group with no terminal in it has no
  heading on the page, so it has **Close group** here.
- **What an agent does is said, with the way back.** An agent may put its own terminal in
  a group, or make one for it (`kb group`), once, and only while the terminal is in none.
  For a day the row says "omp put this in Corpora" with **Undo**, which sends it to its
  project. A group an agent made has no heading while one terminal is all it holds and you
  have not kept it: the row stays under its project and says "omp made the group ..." with
  **Keep** and **Undo**. It gets its heading when a second terminal is in it, or when you
  keep it, rename it or move something into it. Undo removes it when nothing else is in it.
- **Text from outside may name a group, and no more.** A web page or a file that an agent
  reads can talk it into one join or one new group, for its own terminal, and only while
  that terminal has no group. It can move nothing you placed, and the row says what was
  done, with Undo. A name is letters, digits, spaces and `- & . , / ' + ( )`, at most 40
  characters, and is always shown as text.
- **The heading's menu** has **New session here**, **Rename**, **Keep** (for one an agent
  made) and **Close group**, and says who made the group and when, if an agent did. A
  group is not closed while a terminal in it runs or waits. When only ended ones are left
  it asks first, and removes those from the list; saved conversations stay in Worklog.
- **A new session** has one line **Group** in the launcher while a group is open. It is
  filled in from a heading's New session here and from New session of a terminal, never
  by a guess, and it holds for a new project too. **Duplicate** starts in the same group; what goes on from a session stays
  where that session is, and the launcher's check, the ended card and Continue in the
  other tool say so.
- **In Worklog** the control **Group: all** shows the saved conversations of one group,
  also of a closed one, which **Open again** brings back; a session's page names its
  group and has **Move to group…** (see [web-ui.md](web-ui.md#worklog)).

#### Ideas

**Ideas** in the header of the Terminals page (on a phone, in its **More**), with how
many nobody started, opens `/terminals/_ideas`: what was proposed for each project,
the project with the newest one first.

- **Where they come from.** An agent writes one down with `kb idea add "<one line>"
  --body "<why and how>"`. An answer that ends with points has **Keep as ideas** under
  it (see [the points of an answer](#the-conversation-view)). **Ask an agent for
  ideas** sends one that is free the question, with the command to write them down.
  And you can add your own at the foot of the page.
- **Start** opens a new session of Claude or omp (chosen on top, with the model if you
  want a certain one) in the project's
  folder, named after the idea, and sends it one line once the agent is ready: the
  title, how to read the rest and how to close it. **Give to an agent** sends the
  same line to a terminal that runs, those of the project first; one that asks
  something is not offered. Tick several and **Start N in parallel**: each gets a
  session of its own, until there is no room for another terminal.
- **Put in line** lets kb start it by itself when its turn comes. The line stands on
  top of the page, off until you tick **Start them by themselves**. In a project one
  comes after the other: the next one starts when the agent has closed the one before
  (`kb idea done`, or your **Done**) and finished that turn, in a session of its own. An
  idea that is not closed holds its project, because the agent may have a question for
  you; other projects go on. **At most** says how many agents kb keeps at work; one that
  waits for you does not count. Nothing starts while memory is short, or while an agent
  of that tool stands on a limit of its plan. The line says what the next one waits
  for. With **Only at certain hours** it starts them from one time of day to another,
  from 23:00 to 07:00 for example, when nobody else needs the machine. The times are
  like those of the [quiet hours](#quiet-hours): in steps of a quarter of an hour, also
  over midnight, the same every day, summer time followed. They count on the clock of
  the device they were set on, which stands beside them; untick and tick again to take
  that of another device. Outside them nothing starts by itself and the line says when it
  goes on. One that runs when they end is not stopped, and **Start** works at any time.
  A daemon from before these hours refuses the list while they are set, and leaves the
  file as it is; take them off before you go back to one.
  A launch that is refused (no room for another terminal) goes to the end, and the
  next one is tried five minutes later. These sessions have [Go on by
  itself](#go-on-by-itself) turned on, and are told that nobody may be at the screen.
- **What becomes of it.** A started one names its terminal, and says so when the line
  did not reach the agent; **Not started** puts it back. The agent closes it with
  `kb idea done`, or you do with **Done**. An idea is a text in a list: it starts by
  your press, or because you put it in line; no agent can do either with its token.

#### To review

**To review** in the header of the Terminals page, with the number that waits
there, opens `/terminals/_review`: every terminal whose agent finished a turn
since you last looked at it, one card under the other, to be read and answered on
the spot. The turn that ended first comes first. No terminal id has an underscore,
so the address is never a terminal's.

- **Which ones.** The rule is that of the row's "finished 12m ago, not looked at
  since" (see [New since you looked](#new-since-you-looked)): a look on any of your
  devices. A terminal that was never looked at from a browser is there only when
  this page load saw its turn end, which is when the Terminals page marks it as
  finished; the empty page says how many others there are. One that asks something
  is no card: a line on top says how many ask, and leads to them on the Terminals
  page, where they can be answered.
- **A card** shows the name, project, harness and when the turn ended, your last
  prompt in one line, the agent's last answer as the Conversation view draws it
  (its colours, its text size), and the files the agent edited or wrote since that
  prompt, with a link to the session page, which has all changes of the session. A
  subagent's files are not among them. An answer taller than about a screen is
  folded, with **Show all**.
- **To see**, between the answer and the reply, is what the turn left to look at:
  documents in kb with this session's id, pages (`.html`), pictures, documents
  (`.pdf`, `.md`, `.svg`), and the pictures the agent only looked at, in this order, each
  the newest first. Six are shown, **and N more** opens the rest in place. With nothing
  to see there is no such row.
  - *What belongs to the turn.* A file the agent wrote with its own tools since your
    last prompt. A file a command made, when it changed while the agent worked and the
    turn names it (or, for a picture, its folder). A picture that a tool other than one
    that reads files gave back to the agent. A document in kb that was written while the
    agent worked. A file from before the turn is not among these.
  - *Looked at.* A picture the agent read from a file in this turn, wherever the file is:
    a screenshot in `/tmp`, for example. It can be of any age, so its caption says
    **looked at**. It is what the agent saw, read from the pictures omp keeps, so it stays
    when the file is gone. When it is a picture the row has already as made, by its path or
    by its bytes, it stands there only once. Of a path that was read several times only the
    last version is shown.
  - *What it cannot know.* Files outside the terminal's folder cannot be served and are
    left out; only what omp's agent looked at is there. Also missing are a file made by a
    command that nothing in the conversation names, one that a command made more than two
    folders down, and every picture inside a Claude Code conversation, looked at or made by
    a tool: a capture has only its length, the live tail only its hash, and kb has its
    bytes nowhere. A document that kb has not indexed yet when the row is read is missing
    until the page is opened again, five minutes later at the earliest. A runner that
    cannot list the folder leaves what the agent wrote itself and what it looked at. A
    read that fails shows nothing.
  - *The reply field stays where it is.* When the turn itself tells of something to see,
    the row's room is there with the answer, before the lists are read. What only the
    lists know comes a moment later, and only while nothing in the card has the keyboard;
    otherwise it is there the next time the page is opened.
  - *What a press does.* A picture opens in the picture viewer, Markdown, SVG and a page
    open in [a layer over the page](#what-an-open-file-shows), and a document in kb opens in
    the reader, from which Back leads to the card. A PDF is downloaded.
  - *What it loads.* The two lists once for each end of a turn, when the card is near the
    screen. Pictures up to 3 MiB, twelve for a card at most; a larger one shows its name
    and is loaded when you open it. Of a text over 512 KiB the start is shown.
- **Where the text is from.** The newest capture. When that is older than the end
  of the turn, the terminal's live tail is read once and the card says so; when the
  tail has nothing either, the card says that newer text may be missing. A card
  reads its text when it is within one screen of the window, three at a time, and
  again only when a new capture lands or its terminal finishes another turn.
- **A reply** goes the way of the composer under [a conversation shown
  alone](#conversation-first), with its quick replies, its picture button and its
  refusals: the message is one request, `/compact` and the like are run, and what
  may open a menu opens the terminal with the text in its prompt. A reply that was
  taken takes the card off the page, and the keyboard goes to the next card's
  field. One that did not go stays with its text and the reason. The text is the
  same [draft](#phone-input-keys-and-the-drive-dock) the composer of that terminal
  has.
- **Seen** takes a card off without a reply. It leaves the mark that a look at the
  terminal leaves, so the row on the Terminals page, the "finished" mark, the
  number in the tab's title and the app's badge go with it. **Mark all as seen**
  does it for every card. A toast offers **Undo** for the last of either.
- **While you write**, a card stays even when its agent goes on by itself, until
  the keyboard leaves it. When a card above the one you read leaves, what you read
  stays where it is.
- **With nothing to review** the page says so and lists the terminals that are
  still working, and for how long.

#### Compare answers

After **Send to several**, **Compare answers** beside the result opens
`/terminals/_compare?t=<id>,<id>`: the terminals that took the message (2 to 6), one
column each, with the question once above them. **Compare** in the header of the
Terminals page (on a phone, a row of its More sheet) leads there again for the last
question, as long as at least two of its terminals are listed.

- **A column** shows the terminal's name (told apart from one that is called the
  same), its harness, model and state, and the answer as the Conversation view draws
  it. It grows while it is written: the page reads the same [live
  tail](#the-conversation-view), with one timer for all columns, every 3 s and every
  second for one whose message is being written. It reads only while an agent works
  and the page is in sight, and once more when the turn ends.
- **Which answer.** The text of the turn whose prompt is the question that was sent
  from here (the same words, whatever the spaces), also when it is further up than
  the last turns. When it is not found, the column shows the last answer and says so.
  The question is kept in this browser only: opened in another one, the page shows
  the last answer of each terminal and says that it does not know what was asked.
- **No plain answer.** An agent that asks something shows its question and a link to
  its terminal. A terminal that ended, is gone, has no linked session or cannot be
  read says so; what it had answered still shows when its session is known.
- **Copy** and **Save to kb** take the finished answer. **Go on here** opens that
  terminal as its conversation, with the keyboard in the message field (not after a
  finger's tap: there it would raise the soft keyboard).
- **Ask all again** under the columns sends one message to all of them by the rules
  of Send to several; the page then shows its answers. A terminal that was refused
  says why in its column, and **Try again** sends to it alone.
- **Reading.** Each column scrolls by itself; **Scroll together** moves all of them
  by the same way. Columns are equally wide and at least 320 px; when not all fit,
  they scroll sideways and a strip on top has every name and state. The arrow keys
  left and right go from column to column, Escape goes back (in the field: to the
  column).
- **On a phone** one column shows at a time under the strip of names; a swipe or a
  tap on a name goes to another.

#### After a restart of the machine

A restart ends every terminal, and the runner's own notes go with it. So does a
logout where the user manager does not outlive it (see below), and what follows is
the same. The daemon keeps a note of what runs, so the Terminals page opens with a box
above the projects: how many were open, when the machine went off and when it was on
again, the memory that is free, and every terminal under its project or named group.
Nothing starts by itself.

- **Every row has its button.** **Reopen** brings that terminal back, under its own
  address, with the conversation it had. The row says how the agent stood when the
  machine went off (**Was at work**, **Was asking you**, **Had a command running**,
  **Had finished**) and one thing more: the question, the tool, the command or its last
  words. Open the row for the rest: your last message, the last answer, the helpers, the
  branch and what was not committed.
- **Reopen all (n)** brings back what you see, one after the other, in the order of the
  page. The filters narrow it to **Reopen these (n)**, **Choose** to the ones you tick.
  It counts only what is left. A second press while it runs starts nothing twice, from
  whichever browser it comes, and it goes on when you close the page.
- **Then the same button is Go on (n).** It tells the agents that stopped in the middle
  that the machine was switched off, that their commands and helpers have stopped, and to
  look at what was done before they start anything again. It is always your press. An
  agent that had finished is not told, and one that was asking you waits for your
  answer. The page of each terminal has **Go on** too.
- **Nothing moves.** A terminal that is back says so and keeps its place in the box.
  **Done** takes the box away; **Not now** does it before you reopened them. The rows then
  stand in their projects, each with Resume.
- **By itself, if you want it.** **Next time, reopen by itself**, in the box and in
  Settings, Terminal, is off until you turn it on. After the next restart the first page of
  kb you look at then asks for all of them, once. Nothing starts when the machine starts,
  and a tab in the background asks nothing. **Go on** stays your press, but an agent with
  its own schedule goes on with it. After a stop without warning that followed such a
  start, and when a reopening did not finish, it waits for your press.
- **It looks at the memory** before each start and stops when it is short. What was not
  opened stays, with its button. When a reopening did not finish, because the machine went
  down again, the box says so and asks for one at a time.
- **When one does not come back** its row says why: its folder is gone, its session is not
  known, its program did not start, or its session runs in another terminal. When you closed it
  there, **Reopen** tries again. One that was open again and ended says so too.
- **What does not come back.** A server, a build or a shell command that ran inside
  a terminal: kb repeats no command. **Go on** tells the agent, which starts again what is
  still needed. Pictures you sent and text that stood half typed in its prompt are gone,
  and its size is the default until something fits it. A terminal whose
  session was never reported has none either, but **Choose its session** in its card
  leads to the past ones; **Start fresh here** begins anew in the same folder.
- **Remove**, in the menu of a row once it stands in its project, takes it off the list; the conversation stays in
  Sessions. Rows nobody touches go after `[terminal.pause] retention_days` (14).
- **On the phone.** Every device with [push messages](#push-messages) gets one:
  "6 terminals can be reopened after a restart or a log out, 4 had something running".
- **A logout without a restart.** The terminals are units of your user manager, and
  that ends about ten seconds after your last login does, unless you linger. The
  `logout` line of `kb-term doctor` says which it is and the command that changes it.
  With linger the terminals run on and there is nothing to reopen. Over a restart they
  end either way.
- **How it knows.** `term-open.json` in the state dir holds the ids, folders,
  session ids, labels and pins of the running terminals, the kernel's boot id and the
  user manager they ran under (`manager` of the runner's `ping`: its pid and start).
  It follows a start, an end, a rename or another session within seconds and is
  otherwise checked once a minute. The daemon asks for the manager before each write,
  so one that ran on while you logged out finds it too. Under another boot id or
  another manager, what the note names and has no holder now ended with it. A restart
  of the daemon or of `kb-termd` alone changes nothing, and neither does a runner from
  before it named the manager. One that was being opened when the machine went down may be
  missing in the note; the round has it, so it is listed again.
- **The round** is in `term-restart.json` in the state dir: which terminals, how each
  stood and how far it came, never a text. So a daemon that restarts in the middle goes
  on without opening one twice. How each stood is read once from its transcript, before
  anything starts.
- **It survives a power cut.** The content is on the disk before the file takes its
  name, and a full note is never replaced before what it lost is on record.
  `stopped_unix` in it says that the daemon stopped in order; the next one takes it
  away.
- **Ended right before.** A machine that goes down can stop a terminal while the daemon
  still looks. One that went at most two minutes before the runner last answered
  (`over_unix`) counts as lost with the machine, unless its end is explained: you
  pressed **End** or **Remove**, its program ended by itself, or the runner has an exit
  record.
- **Resume asks the runner.** It answers "already running" only for a terminal the
  runner lists, and brings back one whose end nobody recorded from the note.
- **What stays in the note.** A terminal that ended by itself or was killed, until its
  end is recorded: its holder took its tool, its folder and its name with it, and the
  row, its Resume and its Restart have them from there.

#### Before you switch off

**Before you switch off** is in the **More** menu of the Terminals page (the More
sheet on a phone) and in the command palette, at `/terminals/_before-off`. It
reads what runs now. It stops nothing and types nothing.

- **The head** says `You can switch off.`, or first `Wait: 1 is not saved.` (see
  [A session that is not saved](#a-session-that-is-not-saved)), then how many stop
  in the middle of a turn, how many have a command or a helper running, how many
  ask you something and how many hold text you did not send, and the memory in
  use. A terminal kb knows nothing of, or that does not answer, is counted as not
  known. When the list or the agents cannot be read it says `kb cannot look now.`
  instead of yes.
- **The rows** stand under named groups first, then projects. A row keeps its
  place while its state changes. The chips show only some of them; a row a chip
  showed stays until you choose another.
- **Open** on a row goes to its terminal; Back returns to that row, with the chip
  and the opened rows as they were. Opened from the menu, the page starts anew.
- **A press on the row** opens its details: what switching off means for it, the
  question it asks with its choices, your last message, its last answer, what it
  did last, the helpers at work, branch, changed files and more. They are read only
  for an opened row. A fact kb does not have has no line.
- **Keys.** Up and Down go from row to row, Right to the row's button, Left back,
  Enter opens the details.
- **Typed, not sent** is read from the agent's own input box (Claude Code and omp):
  the runner answers yes, no or unknown, and the text never leaves it. A screen
  kb does not know is said to be unreadable, never empty. Text typed in kb's own
  fields (queue, note, memory, file, board answer) stays in this browser for 14
  days, a message in kb's message field for one day. The opened row says which.

### A session that is not saved

An agent can stop writing its session to its file and go on. Nothing shows it, and what
is said from then on is gone when it ends. The row of its terminal then says **Not saved
since ...**, and so do the terminal's title bar and the session's page.

- **Who notices.** The hooks, in omp and Claude Code, and kb itself: turns of the
  session end, and no capture brings them. kb says it five minutes after the second such
  turn, or half an hour after a single one, so it also finds an agent that was started
  before the hooks could tell.
- **What to do.** While the agent runs it still has everything. Have it write what must
  stay to a file, then end it and go on from there. Where kb kept a copy the note says
  so, and `kb sessions recover <id> --saved-copy` gives it back.
- **Nothing stops it by itself.** The automatic pause takes only a session whose last
  turn is proved saved. **Pause**, **End** and **End all live** say what would be lost
  before they do it.
- After a restart of the daemon a session is judged again after its next turns.

### One page per terminal

`/terminals/:id` is the terminal's own page; `/term/:id` and the old
`/sessions?term=<id>` redirect to it (replace, so Back never bounces). The
session page only has a door to it (**Open terminal**).

- **Header** (one row, a fixed 28 px in every state; in full screen it is the 26 px
  [slim bar](#the-slim-bar-of-full-screen)): the terminal's automatic name when it has one beyond the
  fallback (see [Run state and names](#run-state-and-names)), then harness and
  project (muted when the name leads), the state, the program's own title (left
  out when it says the same as the name), the
  **status chips** (model, context %, cost, permission mode, branch, in front of
  them the plan's limit from 80% on; each absent
  field is an absent chip), a caption and an **icon toolbar**. The chips are
  the single home of status and come from the typed `status` beat through
  `live-status` only.
  - **Change model.** For Claude and omp the model in the bar is a button, and More
    has the same as a row (on a phone it is a row of the More sheet). It opens a list:
    the families (fable, opus, sonnet, haiku), the names asked for in this browser
    before, and for omp the models kb has seen it run on; any other name can be
    typed. One press sends the tool's own command with Enter, as if it had been typed
    in the terminal: `/model <name>` for Claude, which also starts new sessions on it
    and asks in the terminal to confirm while the conversation is still warm;
    `/switch <name>` for omp, for that session only, also in the middle of an answer.
    While the agent asks something nothing is sent. The host's list of models is not
    read: a name the tool does not know is refused by the tool, in the terminal.
  - **The toolbar.** Every action is a 24 px icon button with an accessible
    name and a tooltip; the bar holds no text button. The icons stand in groups
    split by a hairline: **View** (Conversation: "Read the session as a
    conversation. The prompt stays under it."), **Grid** (Fit to
    window, and Release grid while the web owns the grid), **Text** (Smaller
    text and Larger text, each with the current size in its tooltip, "Larger
    text, now 14 px", and disabled at the ends of the range and while the
    stream is not live; see "Text size" under [Desktop
    panel](#desktop-panel)), **Tools** (Commands,
    the Terminals **switcher**, Find, and Expand output when it is offered),
    **Window** (Full screen, Panels), **End** (asks for confirmation; it reads
    Remove for an ended terminal), then More and Close. In full screen the bar
    is the slim one, and there is no Panels control, neither in it nor as a row in More. The
    glyphs are 14 px: Fit to window is two side edges with one arrow reaching
    both, and the two text sizes are a small and a large letter A with a minus
    and a plus. The hairlines between groups use the stronger rule token.
  - **Folding.** When the bar is narrow, icons fold into More one at a time, in
    this order: End, Expand output, Release grid, the two text sizes (together,
    never one without the other), Find, Commands, Fit to window. That is the
    first tier: in it Conversation (the only way into the reader), Full screen,
    Panels, More, Close and the Terminals switcher never fold, and neither does
    an icon while it carries an attention dot (Fit to window while the grid
    does not match the window). An icon is shown or folded, never squeezed.
    When an icon that has the focus folds, the focus moves to More.
  - **A very narrow bar** (the terminals list and the panels both open in a
    narrow window) has a second tier. It starts only when every first-tier icon
    has folded and the bar still does not fit, and gives up, in this order: the
    binding chip ("Session linked by folder"); the harness and project labels;
    the name, down to its `10ch` floor; Fit to window even while it carries the
    mismatch dot (More then carries the dot and names the reason);
    Conversation; the
    Terminals switcher; Full screen; Panels; and last the name's floor. More,
    Close and the state pill never go. Everything folded stays reachable from
    More: the rows **Terminals** and **Hide panels** / **Show panels** appear
    in the menu only while their control is folded. Nothing of the bar is ever
    painted outside it. The bar says what it gave up in `data-fold` (the folded
    icons, in the order they folded) and `data-squeeze` (`chip`, `labels`,
    `name`, `free`).
  - **The Fit icon says when the grid does not match the window.** It then
    carries a small warn-tone dot (`data-attn="mismatch"`) and its tooltip and
    accessible description give the reason; see Fit to window under [Desktop
    panel](#desktop-panel).
  - **More** stays the complete labelled list whatever the bar shows (the same
    order as the phone More sheet; **Default text size** joins the two text rows
    only while the size is not the default; for omp the two rows of [its own
    keys](#keys-an-agent-binds) stand under Expand output), then **Open beside** and, with two
    terminals on the page, **Swap sides** (not in full screen), **Change model** (Claude and omp), plus the View rows: Open agents as a
    conversation (see [Conversation first](#conversation-first)), Screen reader mode (a
    browser-local switch), Readouts, **Full screen with the panels** under Full screen where the browser can do it, in full screen also **Hide bar** and **Close**, and the **Icon guide**, which lists every
    icon the bar can show (its head stays in view while the list scrolls). The
    bar, the menu and the guide are derived from one
    list, so nothing is reachable only through an icon.
  - **Find in the bar.** Find opens inside the bar and the bar keeps its 28 px.
    The match note is one line, a number and words ("18 matches", "0/18"); in a
    tight bar the words are clipped and the number stays, and the note's
    tooltip has the full text. Find stays inline while its floor fits beside
    the rest: an 8em input, the number-only note and whole buttons. When even
    that does not fit, Find takes over the whole bar while it is open: only the
    input, the note, Previous, Next and Close find show, in that order (also
    for Tab), and everything else, the state pill included, is hidden. (While
    the Conversation view is open the Find icon opens the reader's own find
    instead of this one.) Close
    find or Escape gives the bar back.
  - **The keyboard's way out, and back.** A terminal takes every key (Tab,
    Shift+Tab and Esc go to the program), so one key is the reader's: **F6**
    moves the keyboard from the terminal to the first control of its title
    bar, and F6 anywhere else in the panel (the title bar, the Icon guide, the
    Conversation view) moves it back to the terminal. While the Conversation
    view is full screen the title bar is not drawn, so F6 goes to the first
    control of the view's own bar, where its Close is. It is never
    sent to the program. The terminal's input says so in its accessible
    description ("Press F6 to move to the title bar. F6 there comes back to the
    terminal."), and the Icon guide has the same line. A surface that closes
    gives the focus back to the control that opened it: Find to the Find icon,
    the Terminals popover to its icon, Commands to its icon, and the Icon guide
    to More; when that icon is folded into More, More gets it. The terminal
    gets it only where the bar has neither, and when the surface was opened
    from the terminal with a shortcut. A mouse press does not move the
    keyboard at all: on an icon of the title bar (not Commands, the switcher,
    More or Close) it stays where it was, a row of More chosen with the mouse
    gives it back to where it was, and a Find opened that way from the terminal
    closes back to the terminal. An open Find that takes the whole bar
    over while another control of the bar has the focus hands the focus to its
    input: the rest of the bar is out of sight then.
  - **Who gives up room.** The state pill always shows (except under a Find
    that has the whole bar), and through the first
    tier so does the harness word, and the name keeps 22 characters (`22ch`);
    the first-tier icons fold before the name goes below that.
    Only the second tier above takes the labels away and shrinks the name
    towards `10ch`. The room that is left over goes, in order: to the words of
    an open Find's match note (only while nothing is folded or given up), to
    the caption, to the status
    chips (each whole, from the left, and only beside a whole caption; the
    first that does not fit ends the
    row), then to the name up to its whole width, then to the project, then to
    the program title. A piece that would get less than its minimum is taken
    out of the flow whole, so the bar never shows a blank box. A long caption
    is cut with an ellipsis, from about 8em on. The bar
    never cuts a chip; a chip's own
    text is capped at 16em with an ellipsis, which a long branch name reaches.
    The bar states its layout in attributes: `data-fold` and `data-squeeze`
    (above), `data-chips` (how many chips show), `data-drop` (`caption`,
    `project`, `title`), `data-find` (`inline` or `over`) and
    `data-note="short"`.

  The state is always a pill with a mark and a word. A live terminal wears its
  run state (working, idle, stalled, starting, needs you), so one that is doing
  nothing reads "idle"; one that exited reads "ended". Every other state is the
  connection's, a quiet ring with its own word: "connecting", "reconnecting",
  "blocked" (the terminal refused this browser; it is no question, so never
  "needs you"), "not found", and "signed out" (this browser's login lapsed; the
  terminal may still be running). The caption adds only what the word does not
  say: "in 3s", "not permitted", "reload", "exited (code 3)". A phone's title
  bar says the same word at the start of its second line, in the model's place,
  and draws the mark without a name while there is no connection. The browser tab is titled
  `<name> · <harness> — terminal` when the
  terminal has an automatic name and `<harness> · <folder> — terminal` otherwise.
- **State overlays.** A calm card over the pane for first connect, reconnecting,
  ended, expired and blocked. Expired reads "You are signed out", with **Reload**
  first and **Reconnect** (for a login made in another tab) second. Blocked reads
  "Terminal not found", or "Cannot open this terminal" with the reason under it.
  It is presentational: it never resizes the pane, so
  tmux geometry is never renegotiated, and there is one polite announce region.
- **Needs-you banner.** When the bound session is blocked, a banner above the pane
  names the tool and the pending request from `live-status` (its summary or
  question, else the reason) and, once a capture at least as new as the block
  exists, the pending question from the Conversation view. It cannot
  be dismissed on desktop and unmounts the moment the question ends: about 2 s after
  an answer, wherever it was given (for Claude Code; omp reports it itself). A **Show in
  Conversation** action jumps to the pending row. On a phone it is one line
  ("Question · first line") under the measured header, so it never covers Close,
  End, Terminals or Read, with a **Show** (the full card) and a **Dismiss** that
  hides that one ask only; the dismissal is browser memory (never stored) and a
  new ask shows again. The line is hidden while the Conversation view or the More
  sheet is open, while the Commands or Long message sheet is open over the
  keyboard, and on a landscape phone whenever the keyboard or one of those two
  sheets is up; it comes back after. On a landscape phone the state mark in the title
  bar still says that the session needs you. The handle of the panels sheet is hidden while
  the keyboard is up, while Find is open and under every other sheet and the
  Conversation view; the **Panels** row of the More sheet opens the panels there.
- **Layout.** Desktop: the terminals column on the left, the pane, and the right
  rail, which is open, shrunk to a mini strip or hidden (see [The right
  rail](#the-right-rail); the mode and the selected tab are remembered in this
  browser). Phone: a full-bleed pane, the slim
  bar, the key row above the keyboard, and ONE non-modal bottom sheet (a handle,
  no edge swipe) with the same tabs. The sheet closes with Escape or the
  platform's close request and never adds a history entry. A phone has no
  terminals column; its switcher is the sheet behind the title bar's Terminals
  button.
- **The terminals column.** On desktop `/terminals/:id` always shows a column of
  every terminal on the left of the shell. It is never hidden, and it is one column
  at every width: it only shows more as it grows, and nothing in it moves.
  - **Three sizes**: small (84 px, what a new browser has), medium (176 px) and large
    (252 px). The button at its top, **Alt+Shift+J**, a double click on its right edge,
    and "Make the left column ..." in the palette and in the list of Alt+J all go to the
    next size, and from large back to small. The button says which one it goes to.
  - **Any width between.** Drag the right edge, up to 420 px or 40% of the window. Near
    one of the three sizes it takes that size. With the keyboard on the edge, Left and
    Right move it by 8 px, Home and End to the least and the most. The terminal takes its
    new size once, when you let go.
  - **What a row shows.** A detail goes away 8 px below the width where it comes, so
    nothing flickers at the limit.

    | from | a row shows |
    |---|---|
    | 84 px | the picture of its project, its number, the mark of its state; under them one short word |
    | 112 px | its name in place of the word |
    | 140 px | how long it has been in that state; one that waits says "needs you" instead |
    | 168 px | its project (not where it says "needs you") |
    | 212 px | the state as a word and the time, and the project, on every row |
    | 236 px | what it is doing, its program, its context use, the pin, "asks for you" / "finished", where its session came from, and the controls |

    Only names and what a terminal is doing end in an ellipsis; everything else is there
    whole or not at all.
  - **Picture and colour** say the project. A project gets a picture by itself and keeps
    it; no two projects of the list have the same picture in the same colour. In the
    large column the picture beside the project's name is a menu to choose another. The
    choice is kept in this browser (`kb-term-project-icons`).
  - **The number** is the one of the list of Alt+J: Alt+J and the digit open that
    terminal. From the tenth row on there is none.
  - **The short word** is the word of the name that says most and fits. No two terminals
    have the same one, and a terminal keeps its word while its name stays the same,
    until a reload.
  - **A row is a link**: a click switches to that terminal (a history entry, so Back
    undoes the switch), and the open terminal's row is marked as the current page. Its
    accessible name is `<name>, <state>, <project>` plus "asks for you" or "finished"
    while it does not show all of that. The whole name is in [the hover
    preview](#the-hover-preview) too. A dot on the corner of a row says that its
    terminal asks for you (full) or finished a turn you have not seen (a ring).
  - **Groups.** Small and medium have no headings: a line ends a [named
    group](#named-groups), and one stands before the ended ones. Large has each group
    and project under its name with its count per state, a tally of the live
    terminals at the top, and all of it in [an order that only you change](#your-own-order).
  - **Kept open.** A terminal this browser tab keeps open stays where it is.
    Once there are two of them each has in the large column a **Disconnect**
    control: it closes this tab's connection and never ends the terminal.
    Disconnecting the one on
    screen goes to the open terminal you looked at last, else to the hub, and
    Back does not return to it. Every row of a terminal that is not on the page has an **Open
    beside** control there as well (see [Two terminals side by
    side](#two-terminals-side-by-side)). In the
    phone's switcher sheet the open ones lead as a group named **Open**, in the order you
    opened them, each with its Disconnect. After a reload nothing is held.
  - **Ended (n)** is one button after the rows. In the large column it shows and hides
    the ended terminals (dead or stale, newest start first); in a smaller one it makes
    the column large first, with the focus on the first of them. An ended terminal that
    is on the page, or that this tab keeps open, always has its row, without a colour.
  - Two links at the foot: **New session** (the hub's launcher) and **All terminals** (the hub).
    The column scrolls without a scrollbar: an edge with more rows beyond it
    fades out, and the open terminal's row is kept in view (clear of the
    fades) until you scroll the column yourself; it is followed again when the
    open terminal changes.
  - **Kept in this browser**: `kb-term-column-px`, a whole number. A browser that has none
    yet starts from what it had before (`kb-term-switch-open`: `1`, the list, is large;
    `0` or nothing is small). That older key is still written, so an older kb opens as
    you left it. Another tab takes a change at its next load. A narrow window can show the
    column smaller than you chose (see [Room for the terminal](#room-for-the-terminal)).
  - **Keyboard.** The terminals are one tab stop (the focused
    one, else the open one, else the first in sight; the Ended button is a stop of its
    own); Up, Down, Home and End move
    focus between rows without wrapping, and Enter opens the focused
    one. The focus stays in the column then, on the terminal that opened, so you
    can go on switching; a mouse click puts the keyboard in the terminal instead
    (see [Who is typing](#desktop-panel)).
    In the large column Tab from the row of a terminal this tab keeps open goes to its Disconnect
    control. After a disconnect the focus is on that same row. The `[` `]` `n` `N` keys below
    work at every size.
- **Colour.** The terminal palette's ANSI 16 are derived from a theme's tokens and
  xterm's `minimumContrastRatio` is 4.5 (set aside in a terminal that has shown a
  picture; see [Pictures](#pictures)). Which theme that is, and light or dark for
  one terminal: [Terminal colours](#terminal-colours).
- **Accessibility.** The pane is a labelled region; the optional screen-reader mode
  is a browser-local switch in More; the rail tabs follow the horizontal WAI-ARIA
  tabs pattern (Left/Right/Home/End from a focused tab).

### Terminal colours

A terminal is drawn light or dark, in a style. The two are separate choices. Both are
kept in this browser; of them only the word `light` or `dark` is sent, so that the
program can know it (see [Light or dark](#light-or-dark)).

- **Light or dark** (Settings > Terminal > Colours): the same as the app (the
  default), always light, always dark, or what the system says. **Colours: light /
  dark** in a terminal's More menu changes that one terminal; choosing
  what the setting says makes it follow the setting again. The last 64 such choices
  are remembered.
- **One kind for each terminal.** What its program was told is the terminal's kind on
  every device, and each device draws it in its own style of that kind. So a phone in
  a dark theme shows a light terminal light, and both can be read.
- **When a running terminal changes.** Only when light or dark really changes on a
  device, by hand or by the system, and only for the terminals on its screen at that
  moment (or by hand, with **Colours**). Opening a terminal, a reconnect, another
  device's change and coming back to a tab that slept change nothing, so two devices
  never turn a terminal back and forth. A terminal that was chosen for in this browser
  is left alone by its theme, until another device changes that terminal.
- **A terminal that follows and is of the other kind** (the theme changed on a page
  without it, or another device changed it) says "This terminal is dark." with
  **Change to light** and **Keep dark**.
- **Restart and resume** start the program in the kind chosen for its terminal in
  this browser, else in the kind of the setting, whatever the old one was told.
- **A program that cannot follow** (Codex, Grok, OpenCode, any that was started
  before the runner knew light and dark, and a Claude session continued from Past
  sessions until its first restart, because the runner cannot tell whether the `kb`
  on the host passed the theme on) keeps its colours, and the terminal its
  ground. One line says "This program keeps its dark colours until it restarts." with
  **Restart in light** (a pause and a resume of the same session, asked first when it
  is working or not saved), **Show on light anyway** (only the ground changes) and
  **Keep dark**.
- **Let kb choose light or dark for Claude and omp** (on). Off, terminals started or
  resumed from this browser leave both on the theme set in them. kb does not know
  which one that is, so this browser then draws a Claude or omp that does not follow
  as the setting says, without the line above. The list does not say that a program
  is on its own theme: a browser with the switch on still shows the line for it.
- **Style**, one for light terminals and one for dark ones: the same as the app, or
  kb Classic, GitHub, Catppuccin, Solarized, Flexoki, Gruvbox or Modus, or any other
  theme of kb with a look of that kind (**Another theme**). An omp theme brings its own
  16 terminal colours; one that a program's text could not be read in is moved in
  lightness only. Where the theme has no look of that kind, kb Classic is used. "The same as
  the app" in a terminal of the other kind is the other half of the app's own theme.
- **Where it applies.** The screen, the state card and the Conversation view of that
  terminal, on desktop, in each of two terminals side by side and on a phone. The
  title bar, the panels, the phone's Read mode and key bar, the hover previews and
  the pages that hold answers of several terminals keep the app's theme.
- **The ground** is the theme's page colour (`--bg`), the one its text colours are
  made for, up to the edge of the panel. Open terminals change at once, also when
  another tab of the browser changed the theme or the style: no reconnect, and the
  scrollback stays.
- **On the other ground.** The text of a program that paints for a dark terminal is
  repaired to 4.5:1 on a light one, its coloured blocks are not. The same holds for
  lines that were printed before a change.
- **With an older runner** no program is told anything: the choice changes only what
  this browser draws, and the line above is not shown.
- **What is checked.** For every style shown with a sample, on its own ground: text at 6:1 or better,
  every ANSI colour but black at 4.5:1, the cursor and selected text at 4.5:1, six
  hues that are told apart, and the colours omp and Claude Code bring along
  (`harnessColours.fixture.json`, with the versions they were read from). A test
  sheet is pictured in every one of these styles in CI. In any other theme the
  terminal's own colours are held to 4.5:1 too; the colours a program brings along
  are only what xterm makes readable.

### Two terminals side by side

`/terminals/<left>?beside=<right>` shows two terminals on one desktop page. The
address is the whole state: a reload, a shared link, Back and Forward restore
it. It costs what two open terminals cost, two streams and two viewers, and
nothing polls more.

- **Opening the second one.** **Open beside** in the More menu of the title bar
  asks which one with the switcher's own list; the terminals column, when large, has a
  control for it on every row; in the switcher popover it is Shift+Enter, Shift
  with a click, or the mark at the end of the row; and the row menu of the
  Terminals hub opens the terminal beside the one this tab looked at last
  (disabled while there is none). It opens beside the active terminal, on the
  right of one that is alone, else in the place of the other one.
- **The active pane** is the one that has or last had the focus (a press
  anywhere in a pane counts). It has a line in the accent colour over it. The
  right panel (which says whose panels it shows to a screen reader), the
  browser tab's title and the shortcuts follow it.
- **The keyboard comes along** when another pane becomes the active one while
  you type in a terminal or in its Conversation view. A terminal that cannot
  take it yet (it reconnects, or has ended) leaves it to the frame of its pane,
  which has a line all the way round then: plain characters do nothing there,
  neither in a program nor as a shortcut of the page; keys with a modifier and
  Tab work, and F6 goes to that pane's title bar. The terminal takes it from its
  frame when it is live and no key has come for 0.6 s, unless you have moved the
  focus. When the terminal you type in goes by itself (it was ended or restarted
  somewhere else), the frame of the one that stays keeps the keyboard until you
  click that terminal or use a shortcut: nothing you meant for the first one
  reaches the second. If there was no other one, the page that says it was not
  found has no shortcuts under your fingers either. The same holds when a chord puts another terminal
  in the place of the one you type in. From a control of the title bar nothing
  comes along, so `n` can be pressed again. The command palette covers both
  terminals, so it says which of the two it types into.
- After a reload the left one is active. A page that shows two never moves
  anything when the other pane becomes active: the needs-you banner and the
  dispatch banner of a terminal stand in its own pane then, not over both.
- **A third terminal** opened from the column, the switcher, a shortcut, the
  preview or a notification takes the active pane's place; one that is on the
  page already becomes the active pane. The links in the column keep the
  terminal's own address, so a new browser tab opens that terminal alone.
- **What stays is not touched.** The pane that did not change keeps its
  connection, its scroll position and its open Conversation view, whatever is
  opened, closed or swapped beside it. **Close** in one title bar disconnects
  that terminal and leaves the other one with the whole page and the keyboard.
  The page of the two is gone from the history then; an older entry of the
  closed terminal's own still opens it. **Swap sides** is a row of More.
- **The divider** is dragged, moved with Left and Right (Home and End for the
  narrowest and the widest left pane), and a double click makes equal halves.
  The share is remembered in this browser (`kb-term-split`, in percent; equal
  halves are kept as no stored key).
- **Room.** A pane is at least about 40 columns wide at the terminal's text
  size. A window that cannot hold two of them with both side panels as mini
  strips shows the active one alone, under two buttons (each with the
  terminal's name and state) that change the side, and goes back to two when
  there is room. The one that is not shown is parked like any terminal you
  leave. The side panels give way before that.
- **Full screen** is the page's: the active pane covers the window, the other
  pane included. When the other pane becomes the active one (Shift+F6, Alt+N,
  **Go** on a notification, Back), that one covers the window, and so does the
  one that stays when you close one of two. **Open beside** asks to see both, so
  it ends full screen. The Conversation view over the window is for the active
  pane too; it goes on in its pane when the other one becomes active.
- **A link that names no second terminal** (the same id twice, an unknown id,
  one that has ended and was removed) shows the terminal there is, with a
  sentence that says why. When neither exists the page says that the terminal
  was not found.
- **On a phone** (the phone layout, and any window under the phone breakpoint)
  there is no split: the link opens the left terminal, and the other one is in
  the switcher.

### The hover preview

Resting the pointer on another terminal (a 300 ms dwell) or moving keyboard
focus onto it shows one preview card beside it. The triggers are a row of the
Terminals hub, a row of the terminals column, and a row of the
header switcher's popover. The card shows the terminal's name, its run badge,
the activity headline, one line of facts (the cost first, then harness,
project, model and branch, each only when known and each direction-isolated,
so a right-to-left name cannot reorder its neighbours), a context meter when
context use is reported, and the last lines of the pane's screen (at
most 16 lines of 120 characters, runs of blank lines squeezed), with a line
saying how old that text is.

- **Never over its row.** The card is placed on the side its trigger asks for
  (right of a column row, left of a switcher row, below a hub row)
  when it fits there, else on the other side, else on the roomier side with the
  card capped to that room: the screen excerpt shrinks and keeps its newest
  lines. It always stays inside the viewport.
- **One card, one terminal.** At most one card exists; moving along a list
  replaces it, at once while a card is showing or was a moment ago. There is
  never a card for the terminal that is open, nor for either of two side by
  side, none on a phone or on a device
  without hover, and a click on a row never opens one. A touch press starts
  nothing: no dwell, no card and no read. The card itself can be hovered and
  clicked: the pointer may move from the row onto it, which holds it open, and
  a click on it opens the terminal it describes (a press there moves no focus
  and selects no text). Escape, or a press anywhere but on the card,
  puts it away, and the key or the press still reaches its target. On a scroll
  that can move its row (the page's, or a scroller the row sits in) the card
  reads the row's box again, once per frame: a row that did not move (a pixel
  or less) keeps its card; a row that moved while it is still hovered or
  focused and in sight takes the card along (never over it); otherwise the
  card hides. The card is
  a tooltip (a group while it has the answer keys of a terminal that asks, see
  "Answer from the list" under [The Terminals hub](#the-terminals-hub)) that never
  takes the focus: the keyboard's way to that terminal is
  the row or the mark itself, which names the card as its details
  (`aria-details`) while the card shows.
- **What it reads.** Everything but the screen comes from the rows the SPA
  already holds (the terminals list and `live-status`); no query is added. The
  screen text is read through `GET /api/terms/{id}/read`, the gated relay of the
  runner's own read, only while the card is visible. A live pane is read once
  when the card appears (a text read under 2 s ago is reused) and then every
  2 s while the browser tab is visible. An ended pane is read once,
  afresh, and never refreshed (its screen cannot change), and the card's
  footer reads "Final screen". A stale terminal is not read at all; the footer
  reads "Its screen cannot be read". Each
  read is one plain request for one terminal: no ticket, no WebSocket and no
  viewer, so it takes none of the terminal socket slots and never touches the
  grid. Every read is bounded at 8 s: one that has not answered by then is
  aborted and counts as failed. A failed read keeps the last text and says so.
- **Where the text lives.** Screen text is terminal bytes. It is held in module
  memory (the last 16 terminals previewed), outside the query cache and outside
  browser storage, and a reload drops it. It is rendered as one text node with
  control characters removed: plain text, without the terminal's colours or
  styles.
- **Nothing is derived from it.** The state, the name and the headline on the
  card are the daemon's rows, as everywhere else.
- **What it uses.** Under the facts line stands what the terminal uses of the
  machine, when that is something: cores, what it reads and writes per second,
  or "waits for the disk" (see [Who loads the machine](#who-loads-the-machine)).
  The figures are those the Terminals page has read; the card asks for none, and
  drops them once they are older than 75 s. On a phone the same line is at the
  head of the row's sheet.

### The right rail

On desktop the right rail has three modes: **open** (the tabs below), **mini**
(a 44 px strip) and **hidden**. **Shrink panels**, at the end of the tab strip,
turns the open rail into the mini strip; the strip's **Expand panels** brings
the tabs back and its **Hide panels** hides the rail. The title bar's **Hide
panels** / **Show panels** toggle hides either mode and brings back the one that
was last visible. A hidden rail is not rendered at all (`display: none`) and
the pane takes its room. The modes are remembered in this browser: `kb-term-rail-open`
(`0` is hidden; anything else, or nothing stored, is visible),
`kb-term-rail-mini` (`1`: the visible mode is the mini strip) and
`kb-term-rail-tab` (the selected tab; a name that is no tab, such as the former
`commands`, opens Conversation). In a narrow window an open rail is shown
as the mini strip (see [Room for the terminal](#room-for-the-terminal)).

The **mini strip** shows, top to bottom: this terminal's run state (mark, word
and time in state; while it needs you the block is a button that opens
Conversation on the pending request), context use as a ring, the cost, the
number of background tasks, and one icon per tab with the same badge the full
tab carries (an icon opens the full rail on that tab), with a dot on Files while a
picture was [just attached](#just-attached). The state block and the
tabs' count badges use the run badge's recipe (a 6% tint, a 35% border, the
word or digit as the tone mixed 25% into the ink). A fact the harness has
not reported is not drawn. The strip mounts no tab body and reads only the rows
the SPA already holds, so it fetches nothing.

The frame of the rail, of the strip and of the phone's sheet (the tabs, the one
scroller, the strip's buttons, the sections, cards and buttons of a tab) is the
shared **side panel** of kb's pages: `ui/src/SidePanel.tsx` and `sidepanel.css`.
What is the terminal's own is in `TermShell.tsx`: the modes and what is stored of
them, the room rule, the run state on the strip, and the place and height of the
phone's sheet. The open tab shows its icon and its name (its name alone where the
panel is no wider than 320 px), the others their icon; Left, Right, Home and End
open a tab, and another tab starts at its top. On a phone the handle row and the
tabs stay in view while the tab's body scrolls. Below 480 px the strip has no room
for the open tab's name, so the handle row says it.

Six tabs in fixed order, whatever the registration order: **Now,
Conversation, Agents, Changes, Files, Knowledge**. Every tab is a read
(or a labelled imperative action) over existing routes; text from sessions,
slates, files and prompts is always rendered as text, never as HTML.

| tab | what it shows | freshness |
|---|---|---|
| Now | the questions that wait for you on the project's board (below), the **pulse** charts for a verified session (below), then needs-you and the pending question, current activity (last tool, which claude and omp both send, background tasks, and one line for the agents, never folded into the parent's counts: what they do now, or how many the last save has; it opens the **Agents** tab), the latest final answer (the answer line comes from claude and omp; for omp it is the text blocks of the turn's final message only, never thinking or tool calls, and `KB_BEAT_CONTENT=0` turns it off), the other live sessions on this project and what each took (an ended one, dead or stale, is not listed), your notes for all agents, compact session stats (tokens in/out, cache hit, turns, tool calls, active vs wall time, operator wait, context tokens, harness-reported cost), and the **prompt queue** | live-status plus the card; each section says how old it is; what comes from the board is live through `slate.updated` |
| Conversation | one row per human turn: prompt, final-answer excerpt, asks, commits; per-row **Resend**; paging, whole-session search and browser-local bookmarks and notes (below) | as of the last capture only (the capture SSE refreshes it); never live-read |
| Agents | the agents of the session, one row each, and one of them at a glance: what it was asked, what it did, what it does now or gave back ([below](#the-agents-of-a-session)) | the agents' own logs on the host: every 3 s while the tab is on screen and something runs |
| Changes | files touched grouped by directory, commits, checks and the verdict; an edited file expands to its working-tree diff against HEAD (below) and has **Open**; **Also written here** lists what else was written in the folder; **Review all** shows every changed file of the folder; doors to kb-code only when the kb has a `code_url` | the file list as of the last capture; a diff is fetched on demand |
| Files | two lists: **For you**, what the agent made for you to look at, and **You sent**, what you gave this terminal; **Add**; at the foot all files of the project ([below](#files-and-keep-in-kb)) | For you: when the session is saved; the terminal's folders: 30 s stale-time, and after each upload |
| Knowledge | one field that finds a memory or adds one, and two lists: **Given**, what kb gave the agent, and **Saved**, what the agent of this session saved; in an opened memory **Useful** and **Not useful** ([below](#the-knowledge-tab)) | both lists: as each turn gets memories, as a memory is saved, and with each save of the session |

**Now: questions, takes and notes from the project's board.** The Board tab is gone
(2026-12-31); what helped the work stands in Now, the rest one press away under
**Everything on the board**. It is the same for Claude Code, omp and a shell, on a
computer and a phone.

- **Questions for you** stand at the top, only while one waits: the session's own first,
  then those of a session that has no terminal here. A question of another terminal on the
  project is marked on that terminal's row and is answered there. **Yes, do that** is
  offered only where the question says what the agent would do ("going with X, ok, or Y?",
  "default: X") and sends one fixed sentence; **Write an answer** opens a field. The
  answer goes to the number you read: if the question changed meanwhile, the row says so
  and the first press sends nothing. An answered row keeps its place, with **Undo**. Undo
  takes the answer back; the agent may have read it already. **Close question** appears
  when the agent that asked may have ended: no terminal holds its session and nothing was
  heard of it for hours.
- **Also on this project**: each row has two lines, the second one says "Has a question
  for you", or what the session took and when ("may be done" from the second day, "Taken
  twice" when two hold it), or else the program. A session that runs outside kb has a row
  too. At most eight, then a link to the rest.
- **Notes for all agents**: up to three notes of yours. Agents of the project have them at
  their start and at their next message; a note does not stop one that is working, and it
  is no permission. The bin removes a note at once, its row stays with **Undo**. An agent
  cannot remove or change a note without `--anyway` ([slate.md](slate.md)). A note asks
  "Still needed?" from the seventh day.

A session is matched by its full id, never by the four letters of the author tag.

The Now tab's number, as "2 pending", counts only what needs you: this session when it
waits for you, and each question on the board, one that does both once. While the panels
are closed, their button says how many questions wait. The Agents tab has the number of agents that
run, as "3 running" and in the working colour: it is no call for you. An agent that
failed adds nothing to it.

**The documents of the project.** When the project of the terminal has corpora of
documents, its name in the title bar is a link to the first one, and the Now tab ends
with **Documents of NAME**, on a phone too. The corpus menu lists the others. It is
the same for Claude Code and omp: only the project's folder counts. Keep in kb in the
Files tab has no choice of corpus: it always writes to the one of `[terminal.files]`.

**Now: omp's checklist.** For an omp session the Now tab shows one line above
Activity, such as "3 of 8 · now: <item>", taken from the newest `todo` call of the
conversation (finished items, all items, the item marked in progress). It reads the
captured turns and the live tail, which it asks for every 15 seconds while the
agent works. When the loaded turns hold no `todo` call it looks up to 200 captured
turns further back; there is no line when none is found, and none for other
harnesses.

**Now: the pulse.** For a terminal with a verified session the Now tab leads
with a block of small charts, above the sections named in the table; a presumed
binding gets none. Every chart is named in words, says how fresh it is, and is
absent when its data is (with nothing at all the block reads "Charts fill in as
this session reports").

| chart | what it draws | source |
|---|---|---|
| Run state | a ribbon of the session's run states over at most the last 30 minutes; the line under it is its colour key, one swatch, word and percentage of the observed time per state | the in-memory history |
| Context | the current context use as a ring ("near the limit" from 90%) and a sparkline of its trend | the value: `live-status`; the trend: the in-memory history |
| Cost | the current harness-reported cost, a sparkline of its trend and "about $N per hour" once a minute of growth has been seen | the value: `live-status`, else the last capture; the trend and the rate: the in-memory history |
| Time split | agent working, waiting for you, other | the last capture |
| Tokens | input, output, cache read and cache write, and the cache-hit ratio | the last capture |
| Turn times | the mean, median and longest turn, with the turn and tool-call counts | the last capture |
| Tool trail | the recent tool starts, oldest first, the newest set apart | the in-memory history |

The in-memory history exists because the daemon reports current values only.
The SPA folds every successful answer of the `live-status` query it already
polls (every 10 s) into a per-session record of state spans, context and cost
readings and tool starts. The recorder listens to the query cache and is not a
subscriber of the query, so it adds no request, no stream and no timer and
never keeps the poll running by itself. The record is module
memory only, bounded (120 spans, 240 readings per series and 32 tool starts per
session; 64 sessions; a session not reported for two hours is dropped). So the
state ribbon, the context and cost trends and the tool trail start when the SPA
was loaded in this tab (the first span reaches back to the reported start of
the state the session was then in, at most an hour), are captioned with the
time that is drawn ("21m, as seen by this browser"), and are lost on a reload.
The time split, the tokens
and the turn times come from the session stats of the last capture and are
captioned "as of last capture".

**Presumed versus captured binding.** A terminal's `session_id` is the verified
binding (a beat the daemon matched to the pane). After a daemon restart a row may
have none but carry `session_hint {session_id, via:"cwd"}`: a per-request guess
(same harness, exactly the same working directory), never verified. The SPA treats
that hint as a **presumed** binding and labels it: a "Session linked by folder"
chip in the pane header and a one-line caption at the top of each rail tab that
reads the guessed session. A presumed sid feeds READS only (the rail tabs and the
status chips). It is never a write target or body, never gates a send (the blocked
flag is ignored), never a resume token, and never raises the needs-you banner, the
Now badge or a notification; the full text of a turn is not fetched for Resend
(the excerpt paste still works, and the full-prompt action says "presumed"). The
Remember composer treats a presumed terminal as unbound, and Conversation
bookmarks and notes are switched off (no star, no note control, no storage key). The prompt queue and what Now
shows of the board address the terminal's own folder (the working directory's last segment)
before any session is captured, and the tabs that truly need a capture say
"Appears after the first capture". The first verified beat replaces the hint.

**Restart: the runner re-attests an idle child.** (How the session stands, and
since when, omp says again itself:
[live-sessions.md](live-sessions.md#after-a-restart-of-the-daemon).) The live registry and the
binding are memory-only, so a daemon restart erases the binding of a session
that waits at its prompt (an idle session never beats). Two things bring it
back, both from the runner's own attestation and never from the ledger or the
cwd hint, and nothing is persisted. First, a sweep: about 3 seconds after boot
(and again at 15 and 60 seconds if the runner did not answer, stopping at the
first answer) the daemon asks the runner about every terminal once and binds
each attested Claude or omp session that holds no terminal, so the sessions
and the terminal's own page know it again without anyone typing; it runs only
while `[terminal]` is enabled, and it says nothing but a count in the log.
Second, the lazy path: the next `send`, `interrupt`, `ask` (or an operator
approve of one of them), or a read of the session's card, re-derives the one
session it was asked about. The same attestation re-derives the CLAIMED SENDER
of a dispatch request (the sender stays `claimed`, never verified) and a
reply's original sender, with one runner call for both parties when the runner
answers (a runner failure is cached for the same second, so two unbound
parties wait out one deadline, not two), and none for a request the pause or
the rate cap refuses. The read-only
runner op `term_sessions` answers, per terminal, the session id the runner can
vouch for. For a `claude` terminal: the harness's own per-process record for
the pane pid names that pid, an interactive kind and a plain session id, the
pane process is alive and started when the record says it did, and the
record's working directory is the terminal's launch directory. For an `omp`
terminal: the pane process's controlling terminal is a pseudo-terminal and
names omp's record for that device (`terminal-sessions/pts-<N>` in omp's agent
folder, a regular file and never a symlink), the record's first line is the
terminal's launch directory, its second line is a path beneath omp's
`sessions` folder (no `..`) of an existing session file named
`<stamp>_<session id>.jsonl` with a plain id, and the record is not older than
the process, which rejects one left by an earlier process on the same device
number. One older record counts: omp does not write a record again that already
says the same, so a terminal opened again after a restart of the machine keeps
the old one until its session changes. It attests the session when the runner
itself started that pane to resume exactly the session the record names, and the
pane's standard input is that device. omp rewrites the record when the user switches session in that
terminal; a session switched by a means that does not rewrite it is attested
as the one written there, and its next beat corrects it. The daemon binds a
session only when the runner attests it, the terminal is listed by the runner
and no other live session holds it, and never replaces a binding or revives an
ended session; the row it creates is idle (waiting) until the session's next
beat replaces it, so a session that is really working reads as waiting for at
most one tool heartbeat interval. The pages hear of each new row once, as the
`session.state` a first beat would have sent. A terminal that is gone, attests
no session or a different one, a runner that predates the op (`bad-request`),
or any other harness leaves the target `unknown-target` and the card's
terminal lane "not running in kb-term", exactly as before. A row that already
holds a terminal makes no runner call; concurrent callers share one call and
its answer for one second. A card also believes an
answer up to a minute old that its session is in no terminal, so a terminal
started in that minute can show as unbound until its first beat; a session is
never bound on an answer older than a second.

<a id="who-holds-a-session"></a>**Which program holds a session.** The read-only runner op `session_holders`
(capability `holders`) answers for the whole host, not per terminal: every live
Claude and omp of this user that holds a session, with the harness, the session
id, the pid, the start time and the place (`inside` or `outside` this runner's
terminals, `unknown` when it cannot tell). It works however long the program has
been silent and after any restart, because it reads what is there now. It stops
nothing, writes nothing, and never reads a command line or an environment.
kb-server asks it when a page reads where the sessions run (one answer is shared for
5 seconds) and anew before every start with the id of a session. After its own start
it asks for some minutes how the sessions stand
([live-sessions.md](live-sessions.md#after-a-restart-of-the-daemon)). A page gets only the
place, never a pid or a file name. No `kb` verb uses it.

- **Claude**: its own record for the pid is a readable regular file, was written
  by the process that runs now (same start time), says `interactive`, and the
  process has a terminal. The folder is not compared: there is no terminal of kb
  to compare it with. The same record says how the program stands, and the answer has
  it as `stand`: `status` (`busy`, `idle`, `shell`, `waiting`, else `other`), for one
  that waits `waits_for` (`permission`, `question`, `dialog` for one the person
  opened, else `other`), and `since_ms`. No text. A Claude that writes no status has
  none.
- **omp**: the program holds exactly one session file open in omp's `sessions`
  folder and has a terminal. The record of the terminal device is a second
  witness: when it was written since the program started and names another
  session, or cannot be read, the answer is "not clear". An omp without a message
  has no file yet and is not listed; its record names the file it will write.

"Cannot be read" is never "nobody". A program whose session is not certain stands in
`unclear` with the sessions it may hold (`may_hold`; **empty means any session of that
harness**): a record in another format or behind a symlink, a Claude at a terminal
without a record (it may wait at its first question), a print run or a background
session, an omp with two session files open or with none while its terminal's record
names one that exists (it went on with that session and wrote nothing yet), an omp at a
terminal without a file and without a record of its own (another profile, no session
kept, or a record named after a tmux or zellij window). A harness of which nothing could
be looked at stands in `unread`. Only a session that none of the three covers is held by
nobody; two rows in `holders` are two programs on one session. The place comes from the
systemd unit a program runs in, or, where the runner starts the holders itself, from the
parents of the program.

Limits: a harness that runs under another process name and has no record (omp from its
sources) is not found. A helper without a terminal, a record or a session file is left
out. A program that starts during the look may be missing. An agent whose files live in
another folder than the runner's settings name is at best `unclear`. The runner answers
for its own machine only.

<a id="end-a-program-outside"></a>**Ending a program outside kb.** Two runner ops
(capability `outside_end`, not listed on a kernel without pidfd) are what [Move
here](#move-here) stands on: a Claude or an omp that runs in no terminal of kb ends cleanly
there, so that its session can go on here. Nothing else calls them.
**When anything is unknown, nothing is stopped.**

- `outside_check` (`harness`, `session_id`) reads and answers `seen`, an opaque mark of
  what it saw, or refuses.
- `outside_end` (`harness`, `session_id`, `seen`) proves everything again, twice, 3
  seconds apart, sends **one** SIGTERM through a pidfd and waits at most 15 seconds. The
  answer is `gone` and the session's folder (`cwd`, for the start that follows; never for
  a page). It never sends SIGKILL. A program that stayed (`gone: false`) is not asked
  again while it runs and this runner lives. A caller waits 30 seconds for the answer;
  one that hangs up before the signal stops nothing.

Both take the session, never a pid or a folder. What must be true, for both agents: one
program holds the session and no other may hold it; it is this user's and outside every
terminal of kb; it is in front in a real terminal and not suspended; nothing was typed
there for 10 seconds, nor since the check (the kernel rounds that time to 8 seconds); the
conversation's file and the session's folder exist, and that file did not change since the
check; and no program it started, and that still runs, is newer than that file (a command
you run in it with `!`; kb's own watcher does not count). A Claude must also say `idle` in
its own record. Every other case is an error and
no signal was sent:

| code | meaning |
|---|---|
| `outside:nobody` · `outside:two` | no program holds it · more than one does |
| `outside:unclear` | something could not be read or has an unknown value, another program may hold it, or it started something after the last line of its conversation |
| `outside:inside` | it runs in a terminal of kb |
| `outside:terminal` | no terminal at its input, not in front there, or suspended |
| `outside:busy` | Claude says `busy`, `shell` or `waiting` |
| `outside:input` | it was used a moment ago, or since the check |
| `outside:folder` · `outside:not_saved` | the folder is gone · the conversation has no file |
| `outside:asked` | it was asked to end before and has not |
| `outside:unsupported` | this kernel has no pidfd |

Limits: omp writes nowhere that it is idle, and neither agent says here whether
something it started still runs: the caller must know both before it asks. A turn that
starts between the last look and the signal is cut. A Claude at its first question, of which
no session is known, makes every Claude session unclear until it has one. Programs the
agent started get no signal of their own. The options of its start line are not read and
do not come along.

**Conversation order, paging, search, bookmarks and notes.** The tab lists one row
per prompt, the newest on top, and opens there; inside a row the prompt stands
before its answer. The order button beside the jumps (on the phone it is behind
Details) turns the list over ("Newest first" / "Oldest first") and this browser keeps the choice (`kb-term-conv-order`:
`oldest`; nothing stored is the newest first). A turn that arrives while you read
further down does not move what you read; at the top you see it come. The
[Conversation view](#the-conversation-view) has no such choice: it is always in
the order of time. Until a session is paged the tab shows the newest 100 turns.
**Load earlier turns** stands at the end of the list where they come (the bottom,
or the top with the oldest first), and a `N of M turns loaded` caption says how
much is held, with Latest / Oldest jumps.
The server pages only backwards from the tail window, so older pages are client
state in the rail: each is validated against every new newest window and dropped
with a caption when the session rewound, shrank, or no longer overlaps.
**Search** (count, next/previous, Enter and Shift+Enter, which follow the order on
screen, as the steps through bookmarks do) has two lanes and a
caption that says which one ran. While every turn is held it is client-side over
the loaded excerpts: "Searched all N loaded turns (excerpts)". While turns are
not loaded (and the query is 2 or more characters) it asks the daemon, over the
whole session: the additive `conv_q` filter on the existing
`?fields=conversation` read (see the HTTP API) matches the full scrubbed prompt,
final answer and ask text of every turn, so a word beyond the 160/240-character
previews is found without loading anything. The caption reads "Searched all M
turns on the server (full prompt and answer text): K matches" (plus "showing
the newest 100", or the oldest with the oldest first, when capped) and a hit list shows each match with its turn number, a
bounded excerpt, **Open turn** in the session reader and **Show in list** (only
for a turn that is held). While the request is in flight the caption says it is
searching; if it fails the caption says so and the search falls back to the loaded
excerpts, named as such. A single character searches the loaded turns and says
how many. **Mine only** is a prompt-only view, not an author filter, and asks the
daemon for prompt text only. No new route and no new stream: a capture refreshes
the result like any other conversation read. A list over 150 rows
is windowed. The header is two compact rows (filter pills All, Questions,
Answers, Bookmarks, a Mine toggle and a search toggle; then one meta line with
the order button, Latest and Oldest, and an info toggle for the live-capture hint).
Turns that came since you last looked have a line that parts them from the rest and
a control that goes there (see [New since you looked](#new-since-you-looked)).
**Bookmarks** are a star per turn, kept in this browser's localStorage under
`kb-term-conv-bookmarks:<session id>` (stable `t-<12 hex>` turn ids; 200 per
session, 100 sessions with oldest-session eviction; an unavailable storage falls
back to memory). **Notes** are a short text per turn (a note button beside the
star; 280 characters, 100 notes per session, 100 sessions, the same eviction and
fallback) under `kb-term-conv-notes:<session id>` as a turn-id to text map; save,
edit and delete are in the row, an empty note deletes, a refused 101st note says
"Note limit reached (100)". Bookmarks and notes are never sent to the server and
have no CLI or kb-code twin: a recorded CLI-parity exemption, like registers; the
note text is matched in this browser (it joins the hit list as "Your note", also
for a turn that is not loaded) and no request carries it. The Bookmarks pill
means starred or noted, composes with search and Mine only (in the whole-session
server find the hit list covers every turn of the session and does not follow the
Questions, Answers or Bookmarks pills; a hit hidden by the active pill offers a
Show action), and turns marked
that way but not currently loaded are listed with a Load all action. Notes
always show, Mine only included.

**Changes: per-file diff.** The file name of an edited row is a toggle that
expands the working-tree diff of that file against HEAD, fetched on demand from
`GET /api/terms/{id}/diff?path=` (key `["term","diff",id,path]`, 10 s stale time,
no polling or SSE; one expanded at a time). Reads stay plain text. Every typed
state has its own card: no changes, untracked, binary, too large (over 256 KiB),
not in a repository, git not installed, file not found, and "update the host
runner" for `runner-too-old`. Only the launch directory, or the copy that is
shown (next paragraph), is diffed and the runner deny list applies (see
[Files and Keep in kb](#files-and-keep-in-kb)). A diff
describes exactly one path: a name that is a directory, was a directory that is
now gone, or changed type answers "not a file" (a name that covers a denied file
answers denied instead); all of a request's git calls share one 10 s deadline.

<a id="also-written-here"></a>**Changes: Also written here.** Under the files of the
session one closed fold, "Also written here (12)", lists the other files that were
written in the terminal's launch directory since the terminal was last started, newest
first (`GET /api/terms/{id}/ls?recent=1`, answered by the runner: three levels deep,
`.git`, `node_modules` and `target` skipped, the same containment and hard denies as the
project's files, 500 at most). What stands above it or in **For you** is not in it. It
goes by the time of a file alone, so a `git pull` or another program is in it too, and a
line says so. A file written in the same second the terminal started may appear. It is
stale after 30 s and never polls. To know all that stands in For you, opening it reads the
conversation once. A runner that is too old for it, or a terminal that is
not running, has no fold. A terminal without a session, a shell above all, has no files
of a session: there the tab is this list, open, as **Written in this folder**.

**Changes: another copy of the project.** When the project has other copies (git
worktrees), the top of the tab says **Changes in: main folder**, or the name of the copy
the terminal started in. The button opens the choice: that one, the main folder and the
five copies with the newest commits, each with its branch and the time of its last
commit; **Show all** lists the rest. One line under it says what git finds there, such as
"Branch login-page: 3 commits, 2 files not committed." The commits are those the main
branch does not have; on the main branch itself, those the remote one does not have. The tab opens on the terminal's own folder, and goes on below with
what was saved from the session. Where nothing was done, it says "No changes here. The
work may be in a copy." On a main branch without a remote it says "everything is committed"
instead: the work may be in those commits. Another copy shows its changed files from git instead, each with
its lines. A copy that cannot be read says so and never "No changes", and a number git did
not give is called not known. kb does not say which copy a session worked in: it cannot
know. The choice lasts until the page is loaded again. What is on screen does not change
by itself: the button **Read again** says when the files changed. It is the same for
Claude Code and omp, since only the folder is asked. A terminal service from before this
lists no copies, and the tab is as it was.

**Changes: the work of a separate copy.** In a session that runs in a copy kb made
([Work in a separate copy](#a-separate-copy)) and has something to bring, one button is
there: **Ask for a pull request**, or, when the project has no remote, **Ask to bring it
into main** (the branch the main folder is on). It writes the request into the message box
and does not send it. The second request tells the agent to stop when the main folder has
changes that are not committed, is on another branch, or another session works there. Both
ask it to keep the copy. When kb cannot tell whether there is a remote, no button is shown.

**Changes: Open in kb-code.** When the place that is shown is on a branch with commits of
its own, and a corpus declares the project's main folder in
[`code_repos`](configuration.md), one button opens kb-code on the comparison of that branch
with the main one. A copy need not be declared. Otherwise nothing is shown. If files are not
committed, one line says that kb-code does not show them. A project without other copies has
the button too. It is only an address: kb asks kb-code nothing and does not wait for it.

A button at the top of the tab, **Review all**, opens [Review
changes](#review-changes).

**Resend** (Conversation) pastes a turn's prompt or answer excerpt back into the
terminal. The full prompt is re-read from the capture-scoped view on click, never
from the capped preview; the text goes through the same flatten-to-one-line and
paste-without-Enter path as the palette, and the action is disabled while the
bound session is waiting on you ("Session is waiting on you; answer it first")
or the terminal's row is in the list and says it is dead or stale ("Terminal is
not running"). A terminal the list does not name is unknown, not gone: while
the list loads the action reads "Loading terminal...", and once the list has
settled or failed it is not blocked (the paste goes to the terminal by id and
the daemon answers if it really is gone). The prompt queue's **Send** asks the
same gate and shows the same sentences.

**Prompt queue** (Now). Saved to-do prompts per project, kept by the daemon so
every device sees one list (`/api/term-prompts`, schema `kb-term-prompts/1`; text
up to 8192 bytes, 100 items per project). Add, edit, reorder, delete, mark done.
**Send** pastes the prompt into THIS terminal without Enter (one line; with
bracketed paste off a line break could press Enter, so the text is flattened) and
then marks it done; it is disabled while the bound session is blocked, and beside
a terminal that is dead or stale, with Resend's own sentence. Nothing is
ever sent on its own but what you marked **Send when done**
([below](#send-when-done)), and the one sentence of [Go on by itself](#go-on-by-itself).
Emptying a project's queue removes its ledger file, so the revision restarts at
0: clients treat any revision change as a reload, and a stale write is answered
412 with the current `rev`.

### The agents of a session

Everything about the agents of a session is in the **Agents** tab of the right rail,
on a phone in the panels sheet. It is the same for Claude Code and for omp. It is for
reading only: nobody can write to an agent from here. What it says is counted and
quoted from the agents' own logs on the host; nothing in it is a summary that a model
wrote.

**The list.**

- The workflows that run and the newest one stand open, phase by phase in the order of
  the phases ("2 Check · 3 running, 1 failed"). A phase in which all have finished is
  one closed line. Then come the agents the session started itself, and the older
  workflows as one closed line.
- A row has two lines: the name and the time, and under them what the agent does now
  ("Reading routes.rs", "Running: just ci for 5 min") or how it ended, with its own
  first sentence where the daemon sends it. Within a phase those that run come first,
  then those that failed.
- "no news for 5 min" is a figure and not a fault; after ten minutes it has the warning
  colour. A long command writes nothing, so while one runs the row says for how long
  and nothing else. There is no "stuck" and no percentage: the logs do not say either.
  "No end recorded" means that they do not say how it ended.
- A row moves only when its state changes, and nothing that you look at closes by
  itself.

**One agent.** A press on a row shows that agent in the place of the list. **All
agents**, Esc and on a phone Back go back to the list, where it was. From top to
bottom:

- its name and how it stands ("Running for 9 min", "Finished, took 12 min", "Failed
  after 4 min"); for one that failed, right under it, why, in the words of the log;
- **Asked**: the first sentences of its request, with the whole request, your own words
  to the workflow, what it shares with the others and later messages as closed lines.
  "Works on the result of" names the agents whose answer is word for word in its
  request;
- **Did**: how many steps, and one closed line per kind ("Changed 3 files", "Ran 5
  checks, 1 failed", "Looked around 31 times"). Opened, a line lists its steps, each
  with its result. Files changed through commands are not counted, and it says so;
- **Doing now**, while it works: the call that runs, and what it said last;
- **Gave back**: its answer. A structured one has its fields with their names, never as
  JSON; a long one is cut off until **Show everything**;
- one quiet line with the model, the time and the tokens. Of an agent that was tried
  again the page tells the last try.

What is not known has a sentence in its place. **Copy** and **Quote** at the request
and at the answer take the whole of it; Quote puts it on the prompt, quoted, and never
sends it. What you opened stays as it is when you go to another tab or close the
panels, until the terminal has another session or the page is loaded again.

**Open large.** The agent then fills the main area, over the terminal or the
Conversation view of its pane; on a phone it is a page over the panels. It has two
sides: **At a glance**, which is the same page, and **All turns**, everything it said
and did, which is read only once you ask for it.

- The terminal under it stays connected, keeps its size and comes back as it was. The
  tab beside it has the list, with this agent marked; a press on another row switches
  the view, and so do the buttons for the previous and the next agent of the same
  workflow. The side you chose stays.
- The turns follow while you are at the end, and **Latest** goes back there. Page Up,
  Page Down, Home, End and the arrow keys scroll what is shown as soon as it is open,
  F6 goes to the title bar and back, and Esc closes it while the keyboard is in it.
- **Open transcript** is there when the capture has one for that agent.
- The address holds it (`/terminals/<id>?agent=<terminal>/<run>/<agent>`, the run empty
  for an agent the session started itself), so Back closes it, a reload shows it again,
  and Ctrl+click opens it in a new tab. With two terminals on the page it belongs to its
  own one: closing the other one or swapping them leaves it open, and Back still closes
  only the agent. An agent that is no longer listed says so in one line. A terminal that
  has ended shows its card instead, and its agents open in the tab.

**When there is no list** the tab says why in one sentence: the terminal has no
session yet, its session is only a guess, kb-term on the host is too old, or the
agents cannot be read. Under it stands what the last save knows, **From the last
save**:

- **Agents**, folded, with their number: one card per captured agent with its name,
  tool calls, errors and, where the capture recorded them, tokens and files. These are
  the transcripts captured alongside this session (Claude Code's Task agents, omp's)
  and the agents captured as sessions of their own (omp); one that is both is one card.
  Without a live list the agents of Claude Code are named by their ids. **Open
  transcript** opens in a new tab: the agent's own session page when it has one,
  otherwise the raw view of this session's page at its sidecar text.
- **Show turns** on a card loads that agent's turns once and draws them under the card,
  in the same rows as the main conversation. The area has a bounded height, scrolls
  inside itself and opens on the last turns. A transcript captured alongside this
  session is drawn whole; an agent that is a session of its own can be long, so **Load
  earlier** brings the older turns. It has no live tail: it shows the agent as far as
  the last capture, and is read again when that capture is replaced or when the card's
  own figures change. One line of text stands in for the turns when there is nothing to
  draw, and a note says when the capture cut the middle out of a long transcript.
- **Agents of workflows**: one row per run with its sums, and **Show agents** lists each
  agent with its label, phase, how it ended, tokens and tool calls. A capture keeps no
  text of these agents, so there is no transcript to open.

An older daemon that has the list and not the page of one agent shows how the agent
stands and says that its summary is not available; **All turns** works as before. Once
the terminal is gone there is only the last save.

### Review changes

**Review changes** goes through everything an agent changed in its terminal's folder
and sends it your comments in one message. It opens from the Actions menu of a terminal
(also in the phone's sheet) and from **Review all** in the Changes tab. It covers the
window while the terminal stays connected under it. The address holds it
(`/terminals/<id>?changes=<id>`), so a reload and a link open it again, and Back closes it.

**Which folder.** The terminal's own, or the copy the Changes tab shows when it opens from
there. The title names a copy, and the address keeps it (`&changesCopy=<id>`). Where
nothing changed, or where the copy cannot be read, the other copies are offered. A comment
belongs to the copy it was written in, and the message names that folder before its
points, so that the agent changes the right file. Comments from before this belong to the
terminal's own folder.

**What is listed.** `GET /api/terms/{id}/changes` asks git, not the last capture. **Not
committed yet** compares the folder with the last commit, new files included and ignored
ones not. **Everything on this branch** compares it with the point where the branch left
the default branch (`origin/HEAD`, else `main`, else `master`). A new folder with more
than 50 files is one entry with a count. A renamed file shows as one deleted and one new
file. At most 500 files are listed. Keys and `.env` files are counted and never named.
The lines of a file are read when it comes near the screen.

**While the agent works.** The list does not change under you. When the folder is no longer
as the list says, a line at the top offers the new state. It looks at most every 30 seconds
while the agent works, and when the agent starts or stops.

**Seen.** The mark on a file folds it. It is void as soon as the file is written again.

**Comments.** Click the number of a line. For several lines, drag over the numbers, or hold
Shift with a click or with the arrow keys. A finger comments on one line. **Comment on file**
is about the whole file. When the lines move, the comment moves with them; when they are
gone, it stays at the top of its file with a copy of the lines. Text that was typed and not
saved is kept and marked, and is not sent.

**Sending.** The Comments button opens the text that goes to the agent, and you can change
it. **Send now** pastes it and presses Enter through the same guard as a message to several
terminals: nothing is written while the agent asks something, while somebody types there, or
when no session is linked. **Send when done** hands it to the daemon
([below](#send-when-done)). Sent comments move to **Sent**, where the text can be copied and
**Keep them** makes them open comments again; nothing is taken back from the agent. The last
10 messages are kept. A terminal that has ended takes no message; its folder can still be read
while its row is in the list and it was not paused.

**Where it is kept.** Comments, marks and the sent list are in this browser's localStorage
under `kb.term.review.<id>` until 30 days after the last change. A restarted terminal takes
them along. The daemon gets only the text you send.

### Send when done

While the agent works there is one more choice beside **Send**: a clock, *Send when
done*. The message then waits in the daemon and goes into that terminal by itself
when the agent has finished its turn, also with every page closed and the phone
locked. The choice is there in the message field of a conversation, of the phone and
of the To review page, and on the entries of the prompt queue. When the agent is free
it is not offered: Send does the same.

- **Only that.** Of the queue kb sends by itself nothing but a message you marked: once,
  at the end of a turn, into the terminal and the session you marked it for.
- **Where it shows.** Over the terminal, or above the message field: its first words,
  what it waits for, **Send now** and **Cancel**. It is an entry of the project's
  prompt queue (the terminal's folder names the project, a copy's main folder for a
  copy), so every device shows it and
  can cancel it. The terminal's row on the Terminals page says how many there are.
- **The end of a turn** is taken as one after 3 s without a new sign of work. While the
  agent's own helpers (background agents) still work it is not done, and the message
  waits for the turn in which it hears from them. A background shell does not count. In
  omp a session that was started before this version may still count a helper that is
  done: Send now goes all the same.
- **After a turn that failed** (a limit, an error) it waits for one that ends well: see
  [Go on by itself](#go-on-by-itself).
- **It waits on** while the agent asks something, for 20 s after somebody typed in the
  terminal, and while no session is linked or the terminal does not answer. The reason
  is shown.
- **It never goes into another text.** When something was typed into the terminal and no
  Enter came after it, it waits until one comes, also when the text was erased again:
  kb keeps only that something was typed, never what. The Enter that answers a question
  does not count when a text stood there before the question. It
  waits as well while a message of another agent (dispatch) stands in the input line,
  and dispatch leaves the terminal alone while yours goes in. Not seen is what you type
  in a terminal of the host that is attached to it (`kb-term attach`).
- **Send now** does not wait for the end of the turn, nor for helpers, nor for a line
  that was begun more than 20 s ago: look at the input line first. Every other check
  stays, and it goes behind no message that may still stand in the line.
- **Several** go in the order they were marked, one at each end of a turn. After an omp
  command that starts no turn (`/compact` and the like) the next one goes 20 s later;
  omp keeps it until the compaction is done.
- **After Esc** the message waits for the end of the next turn, or for Send now: a turn
  you stopped is not work that is done. Its row says so when the agent tells kb of the
  Esc; Claude Code does not always.
- **It ends unsent**, with the reason, when the terminal closes or is paused, the
  machine restarts, another session is in the terminal (also after `/clear` or `/new`),
  the session ends, or after 24 hours. The text stays in the prompt queue, and the To
  review page lists it. A terminal that is reopened does not take it up again. The
  automatic pause leaves a terminal alone while a message waits for it.
- **Never twice.** kb saves that a message goes out before it writes it. When the
  daemon stops at that moment, or the terminal gives no clear answer, it reads "May
  have been sent": look in the terminal and say which it was. When the text is in the
  input line and its Enter was refused, it says that. Neither is tried again, and
  nothing goes behind it until you have decided.
- **After a restart** of the daemon the messages still wait. What the agent did
  meanwhile was not heard, so they go after the next end of a turn, or with Send now.
- **What cannot wait:** a text that starts with `@`, a `/` command that may open a menu
  (the list is `PLAIN_COMMANDS`, as for *Send to several*), and one over 8192 bytes.
- An older daemon refuses a queue file that holds such a message and leaves it alone;
  it can read it again once no entry is marked.

### Go on by itself

A turn can end because a limit of the plan is reached or because the agent's service
fails. The agent then waits until somebody tells it to go on. The row of its terminal
says so: **Limit reached until 18:00**, or **Stopped on an error**. Over the terminal, or
above the message field, the same is said with one button.

**Go on by itself**, there or in the row's menu, is a switch of one terminal, off until
you turn it on. kb then writes "Continue where you stopped." for you:

- **After a limit** one minute after its end. When the agent was not told the end, after
  half an hour, then one, two, three and four hours.
- **After an error of the service** after 1, 5, 15, 30 and 60 minutes, or when the service
  said it would be back.
- Then it gives up, and every device with [push messages](#push-messages) hears of it.
  A turn that ends well, or in which the agent worked for two minutes, starts the count
  anew. **Try again** does so as well.
- **Not after other errors** (no credit, a wrong key, a request the service refuses):
  those do not pass by themselves.
- **It never types into something.** While the agent asks, somebody typed, or another
  text stands in the input line, it waits and looks again every half minute.
- Whoever tells the agent something first ends the wait. So does another session in the
  terminal, or its end.
- The switch and what each terminal waits for survive a restart of kb
  (`term-go-on.json` in the state dir, not in a backup). The automatic pause leaves such
  a terminal alone.
- Messages marked [Send when done](#send-when-done) wait while the last turn failed,
  with the switch on or off, and go after one that ends well.

Only omp and Claude Code say that a turn failed, with the hooks of this version; for a
session started before them nothing is shown. When omp ends without a last word (a broken
answer in the middle of a tool call) kb does not see it either.

### Unsent text

What you type in the right rail and have not sent waits for you when the rail
shrinks, closes, or shows another tab or another terminal: a queue entry or an
edit of one, an answer to a question, a note for all agents, a turn's note, Remember, a flag's reason, the text and
name in Files, and the searches. The phone's Commands sheet does the same with its
search and a command's arguments. An open form comes back where it was and does not
take the focus.

- It is kept per terminal and never shown under another one.
- It ends when it is sent, cancelled or emptied, and with the terminal when that
  leaves the list. A restarted terminal keeps it.
- While it is being sent the form stays busy, also when you leave it and come
  back, so one text is never sent twice. A send that fails leaves the text.
- It lives in this page's memory only: nothing is written to the browser's
  storage, and a reload starts empty. It is bounded (100 fields, 2 million
  characters): past that the text typed longest ago goes first.

### Room for the terminal

An agent lays out its output for about 80 columns. While the window is too narrow
to give the terminal 80 columns at its text size, the sides are
**shown shrunk**: first the right rail (as its mini strip), then the terminals
column, medium and after that small. With room again they come back by themselves.

- **Only what is shown changes.** Nothing is closed, a hidden rail stays hidden,
  and the choices stored in this browser are only ever written by your own click.
  Where 80 columns cannot fit at all (a very large text size) both are as small as they get and
  that is it.
- **Your click wins.** A panel you open in a narrow window (Expand panels, a tab
  icon of the strip, Show panels, Go to the request), or a terminals column you make
  larger there, stays as you made it until the window is narrower than it was at that click, or until you
  shrink it. The other side may shrink to make room for it; open that one too and
  both stay. A reload starts again from the stored choices.
- **Not under your hands.** A panel in which a text field has the focus is not
  shrunk by itself; the other panel gives the room if it can. It shrinks at the
  next resize, text-size step, click on a panel or change of terminal after that.
  Text you left in a panel does not keep it open: it is there when the panel is
  back ([Unsent text](#unsent-text)). Your own Shrink panels, or a smaller column,
  always works.
- **At the default text size** and density, with the scale factor at 1: the large
  column fits beside the open right rail from a 1280 px window, the medium one from 1204 and
  the small one from 1112; with the mini strip from 984, 908 and 816.
- **Calm at the limit.** The room is worked out from the window's width, the
  panels' widths and the width of a letter at the text size, never from the
  terminal as it is drawn. A shrunk panel comes
  back only with 4 columns to spare, and only once the window's edge has been
  still for 200 ms: during a drag a panel can shrink once and none comes back.
  There is at most one decision per animation frame.
- **What is looked at.** The window's width, the text size when you step it here
  (a size changed in another tab moves nothing until this window's next resize or
  click), and your clicks on the two panels. In full screen (or with
  the Conversation view over the window) nothing changes; leaving it decides
  for the window there is.
- **The grid** follows once, however many panels moved, by the rules under [When
  the grid is taken](#desktop-panel). A text-size step that makes a panel shrink is
  its own take first, and that one after it.
- **Focus and names.** If the focus was inside a panel that shrinks, it goes to
  the control that opens it again (Expand panels, or the row or the button of the
  terminals column); if it was in
  the mini strip when the rail comes back, to Shrink panels. Every control says
  what is shown, not what is stored.
- Two terminals side by side need the room twice: 80 columns each.

### The Conversation view

The **Conversation view** is a reader for the session's history: the session's
captured turns (the same capture the rail's Conversation tab reads) drawn as a
readable conversation over the terminal. The terminal's own scroll stays raw: a
wheel, a scrollbar drag and Shift+PageUp on the terminal scroll its own
scroll-back and never open the reader. Over a terminal the reader opens and closes
only by your own act (it can also stand in the terminal's place, see
[Conversation first](#conversation-first)), and the prompt always keeps its room under it: the live strip at the
bottom of the terminal stays visible, keeps the keyboard and receives every key
as before. The terminal is never resized for the reader and no grid is taken
for it; only the font refits when the panel's box changes.

**Opening it.** The title bar's **Conversation** icon, or the Conversation row
of More (the same action). The icon is pressed while the reader is open,
collapsed included, and a second press closes it. The press waits for the
conversation read: a terminal with no captured conversation says "Conversation
view: not available yet (no capture for this terminal)" and stays as it is,
unless the agent of a verified session is at its first turn, which the live tail
(below) can draw alone. On
a Claude terminal with the full-screen renderer the icon is disabled ("Not
available: Claude was started with its own full-screen renderer"), and on a
program that has no conversation, such as a shell, it is disabled with "This
program has no conversation" while no session is linked (a linked one, of codex for
example, can be read). An agent with no session linked yet keeps the icon:
the link can still arrive, and a press says why there is nothing to read.
Nothing else opens it: no scroll, no key, no question, no state of the capture.
While the first turns are read the reader says "Loading conversation"; a read
that failed says so and offers **Retry**.

**Where the conversation went back.** When you went back to an earlier message, what came
after it is not part of the conversation any more, and the reader says so with one line at
that place: "Here the conversation went back. 3 messages were left behind." **Show** opens
them there with a dashed edge, **Hide** folds them again; the line stays under your finger
and nothing else moves. What the agent itself wrote about them stands under the line. Find
finds text in them, says "left behind" beside the result and opens them when you go there.
Copy conversation leaves them out. It is the same for Claude Code and omp; when the line
appears is in [Live sessions](live-sessions.md#going-back-in-the-same-conversation).

**Where another way starts.** Where another session of the same conversation parts from
this one stands one line with **Open**; several from one place are one line with **Show**.
A line that comes later leaves the text you read where it is. What is said there, and in
the rows of the Terminals page, is in
[the ways of a conversation](web-ui.md#the-ways-of-a-conversation).

**Closing it.** The **Close** button in the reader's bar; the title bar's icon
again (when the reader is in the pane and the title bar is on show); Esc while
the keyboard focus is inside the reader (an open find field takes its own Esc
first). Nothing else closes it: not a wheel in either direction, not Enter, not
an Esc typed in the terminal (the agent gets it, so Claude's "esc to interrupt"
keeps working; only the one that disarms
[Run](#running-a-command-from-an-answer) is not sent), not a
permission question, not Find, not a stale or failed capture, not a lack of
room. A binding that is lost while the reader is open does not close it either:
it keeps the session it reads. Only the phone layout taking the terminal over
and the panel going away end it.

**The prompt always has its room.** The live strip under the reader shows the
agent's prompt box, or the whole question it is asking, and you can type in it
the whole time. The strip grows and shrinks with the prompt (it ends at the box's
top rule; a question is kept whole from its first choice up to the rule above
it), and the divider above it can be dragged, or moved with the arrow keys, Home
and End, to give it more rows. When what is left above the strip is less than
the reader's minimum (200 px), or a full-screen program has the terminal (the
alternate screen), the reader **collapses to its bar** with one sentence saying
why ("The prompt needs the room...", "The question needs the room...", "A
full-screen program has the terminal..."; an omp launched
[full screen](#omp-full-screen-renderer) is not such a program), and comes back
by itself, at the same reading place, when there is room. It does not close.
While it is collapsed the
terminal's own scroll and scroll keys are the terminal's again, and the terminal
shows its whole grid when that fits, else its bottom rows.

**Over the window and in the pane.** The reader opens over the whole browser window:
the panel itself covers it by CSS (the
panel root wears `data-kb-reader="full"`). This is not the page's full screen,
which the reader never starts. The panel's title bar is out of sight
there, in the page's full screen too (one exit is in view, never two), so the reader's bar carries the terminal's run state (mark and word), its
name, and the page's own **Full screen** / **Exit full screen** button. Another
button in the bar switches between **Fill the window** and **Show in
the pane** (`data-kb-reader="pane"`: the reader over the upper part of the pane,
the title bar visible); the last choice is remembered in this browser
(`kb-term-convview-full`, full by default) and read when the reader opens, so a
choice made in one tab never moves an open reader in another. No grid is taken
for either mode. While the reader is full the grid does not follow the window;
when it gives the window back (the switch or Close) the grid follows the window
once, so a window resized meanwhile is caught up then (see "When the grid is
taken" under [Desktop panel](#desktop-panel)). When the page's full screen ends, the reader
is shown in the pane; the choice stored in the browser is not changed by that.
While the reader or a terminal in full screen covers the window the page behind it is out of the Tab order
and hidden from screen readers.

**Scrolling.** A wheel over the reader scrolls it, and so does a wheel over the
strip: the terminal stays pinned at its bottom, so the prompt never leaves. At
either end nothing happens (the scroll does not chain to the page). With the
keyboard in the terminal, Shift+PageUp, Shift+PageDown, Shift+Home and
Shift+End move the reader while it covers the terminal. New turns never move
the text under a reader who has scrolled up or who holds a selection; **Latest**
goes to the end.

**Copying.** A mouse selection survives live updates. Ctrl/Cmd+C copies it and
does not reach the agent. With the keyboard inside the reader, a printable
character or a paste goes to the prompt: the focus moves to the terminal and
the character is not lost (Space still scrolls and `/` still opens Find while
nothing is selected). The per-turn copy buttons are described below. **Copy
conversation** copies every loaded turn as Markdown (who speaks in bold, then
the text; tool output is not included) and a toast says how many turns were
copied and, when older turns are not loaded, that they are not in it.

**Quote.** Select text in a turn and a small **Quote** button stands beside it: one
press puts the text on the prompt of this terminal, quoted, clears the selection and
leaves the keyboard there, so you go on with your own words. It is never sent by
itself. **Alt+Q** does the same (a computer; the key is the program's while nothing is
selected). Every finished answer has a Quote icon between Save and Copy, and every code
block one beside its Copy. While the conversation is shown without its terminal the
quote goes into the message field. On a phone the button has a fixed place over the
lower right of the text, and a tap that takes the selection away does not lose the text.
The same button stands over the [terminal itself](#desktop-panel).

- **The form.** One line of up to 200 characters stands in double quotes with a space
  behind it. A longer one, one that holds double quotes, or several lines begin with
  `> `, with an empty line under them. Lists, tables and the indentation of code are
  kept; buttons, code heads and the head of a turn are not in it.
- **More than one.** A quote goes in at the cursor. When text stands before the cursor
  on its row (the prompt's sign and its frame do not count), it begins on a new line.
- **What the program shows.** Claude Code shows a paste of more than two line breaks as
  `[Pasted text #1 +N lines]`: the message has the whole text. omp shows a chip for more
  than ten lines, and asks what to do at a hundred, so a longer quote goes there in
  pastes of 90 lines, each its own chip; in a message, which is one paste, such a quote
  is refused.
- **Refused, with a sentence:** more than 20,000 characters or 1,000 lines. A shell, and
  a program that has not asked for bracketed paste, get one short line in quotes or
  nothing; in a message for one, quotes stand on the same line.

**Text size.** Smaller, the size, Larger in the reader's bar: whole pixels, 10
to 28, kept in this browser (`kb-term-convview-font`). With nothing stored the
reader uses the terminal's own size, and pressing the size readout goes back to
that. Everything in the reader follows (prose, code, tables, marks) and the
reading place holds across a change.

**Width.** The text is one centred column, 100 characters wide until you choose
another width. Move the pointer beside the text and an edge shows, on the left and
on the right: drag it. Both sides move together, from 60 characters to all the room,
and the drag stops softly at 100 and at the full width. A double click on an edge
goes back to 100. **Full width** in the reader's bar uses all the room, and the same
button, now **Reading width**, goes back to the width you had (to 100 where that one
fills the room as well). With the keyboard the
right edge is a stop of its own: Left and Right, Home for the narrowest, End for the
full width.

- The choice is kept in this browser (`kb-term-convview-width`), for every terminal
  and for the large view of an agent. A width is so many characters per line, so
  another text size keeps the same words on a line; full stays full in any window.
  Where there is less room than the width you chose, the text takes the room and the
  choice is kept.
- The line you read stays where it is while you drag, and a conversation at its end
  stays at its end. The terminal under the reader is not resized.
- Code, tables and figures start with the text and may run on to the right into free room.
- In the pane it is the same where there is room. Where there is not (under about 70
  characters) there are no edges, and the button is there only while it changes
  something. A phone has neither.

**Coming back.** Within one page load, a terminal whose reader was open when
you switched away opens it again when you switch back, at its reading place.
This is memory only: a reload opens no reader.

**What it shows.** The newest 12 turns first. Older turns load when you scroll
toward the top (only after your own scroll or touch on the list), and **Load
earlier** pages backwards as well; a "Showing the last N of M turns" line says
how much is loaded. Items are grouped by kind
with five chips, in this order: **Mine**, the agent's own (**Claude** or **omp**, named by the
running harness; `kindLabel` and `agentName`), **Thinking**, **Shell** and **Tools**, each with a
count. Mine and the agent's chip start open; Thinking, Shell and Tools start folded to a one-line stand-in
with its character count (click the line to open that one). A chip folds or opens
every item of its kind. A prompt that came with pictures says how many
("1 picture", "3 pictures"); the pictures its tools made are in the Files tab, under For you, where the program keeps them.
A tool result can be shown whole with **Show full result**,
bounded at 200,000 characters ("truncated in view" says so). **Copy prompt** (your
turns) and **Copy answer** (the agent's turns, and its tooltip names the agent) copy the written text only; tool output
is never part of the answer; the time and the copy icon stand beside the turn's
first line, never over its text, and show on hover or keyboard focus (on a touch
screen the icon always shows, as a 44 px target, without the time; a narrow pane
leaves the time out).

**The points of an answer.** An answer that ends with lettered points ("A. …",
"- **B** — …", a table whose first cells are letters), or with numbered ones where it
asks which, has a button for each under it, in the Conversation view while the agent
waits and on the cards of [To review](#to-review). Press the ones you want, or none
for all of them: **Write** puts the sentence that asks for them where your next
message is written ("Procedi con i punti B e C, in parallelo.", in Italian or English
as the answer is). It is never sent by itself: add what you like and press Enter.
Untick **in parallel** for one after the other. **Keep as ideas** puts them on the
[Ideas](#ideas) page instead, for another day.

**Save to kb.** Every finished answer has a second icon beside Copy: it makes a
note out of the answer, without asking the agent for one. It is not on your
prompts, on a turn that only ran tools, on an answer that is still being written,
or on a subagent's turns.

- **The sheet** asks for a title (the answer's first heading, else its first
  sentence), a corpus and tags (none). The corpus is the last one you chose in this
  browser for this project, else the one named like the project (or that lists it
  in `project_slugs`), else the first [corpus of the project](configuration.md#projectsid)
  that nobody outside can see as far as kb knows, else the first; memory corpora are
  not offered. The corpora of the project are first in the list. One that others can
  see is marked, and a line under the list says how. Enter saves.
  The browser keeps the names of projects and corpora
  (`kb-save-answer-corpus`), never a text.
- **The note** is an ordinary [note](web-ui.md#layout--routes): the Markdown as the
  agent wrote it, under one line that names the session, the date and links to that
  turn (`/sessions/<id>#t-...`, which opens the transcript there). An answer whose
  turn has no lasting id yet links to the session.
- **What is changed in the text.** `[[words]]` outside code becomes a code span, so it is
  no link in the note. A picture that is not on the web is not copied: its description
  stands in its place and one line under the first says so. Tool output is never part
  of an answer.
- **Secrets.** kb puts the title and the text through the same secrets scrub as the
  live tail before it writes the note. When it hid something, the sheet stays open
  and says how much.
- **Twice.** The same answer saved again before the page is reloaded says where it
  is already, and makes a second note only when you press **Save again**.

**Thinking.** A block of the agent's thinking is a row only when the transcript
holds its text. Claude Code's thinking blocks usually arrive empty; an empty block
stays hidden and is not counted on the chip. A row with text starts folded: its
stand-in is the first line that says something, with the length the transcript
recorded. Click the line to open that one (a chevron folds it again), or open them
all with the Thinking chip. An opened thought is rendered as Markdown like an
answer, in the dimmer ink and behind a hollow dot, so it never reads as the answer.

**Work fold (desktop).** With **Fold work** on (the layers button beside the kind
chips; on by default) the folded tool calls, shell commands and thoughts that
follow one another between one of your prompts and the next show as ONE row
instead of a fold line each. The row reads "Worked", the number of steps, a
breakdown by kind ("2 tool calls, 1 shell command, 2 thoughts") and, when a tool
call in it ended in an error, "N failed".

- **What a run spans.** It carries on across the agent's turns. Hidden items and
  "N min later" lines do not end it and fold away with it, and a turn that lies
  wholly inside a folded run shows no head of its own (no time, no Copy button).
- **What ends a run.** Anything that is shown: an answer, a question the agent
  asked you, a step that is open (by its kind chip, or because you opened that
  line), the find's active hit, and your next prompt. A single folded step is
  not grouped: it keeps its ordinary fold line.
- **Opening it.** A click on the row opens the run: the row stays as its header and
  every step is back as its own fold line, with the turn heads and time gaps
  between them. A second click folds it. An opened run reaches to the end of its
  stretch of work whatever you open or fold inside it, and flipping a kind chip
  does not close it. Which runs are open is not stored.
- **Off.** With Fold work off every folded step is its own line, as before.
- **Phone.** The phone has no Fold work button and ignores the preference; it
  keeps its own run fold (see **On a phone** below).

**Agents.** While the agents of the session work, one line above the message field
says how many: "Agents: 3 running · 1 failed · 7 finished". It is there for a terminal
with a verified session, for the agents of a workflow and for those the agent started
itself, and it stays for ten minutes after the last one ended. A press opens the
**Agents** tab ([The agents of a session](#the-agents-of-a-session)); the view has no
list of its own. A finished workflow says on its own line how it ended ("completed · 2
failed · 3 finished") and has a button **See its agents**, which opens the tab on that
workflow. That is there while the terminal is; the capture has only the workflow's
name. The turns of agents are left out of the turn list and only counted ("N agent
turns not shown").

**How it looks.** The view is the readable twin of the terminal under it: the
terminal's own font at its size (a phone's pinch-set size included) and the colours
the terminal itself is drawn in (a profile palette included), light or dark. Your
prompts are a tinted band with a `>`; the agent's answers start with a dot in the same
column as the tool dots and the `>`, and are rendered as Markdown (headings, lists,
tables whose columns are left aligned unless the Markdown says otherwise and which
scroll sideways inside their own box when their columns need more room, code
blocks with a Copy icon that scroll sideways inside themselves; a block that does
not scroll is not a keyboard stop), never as HTML. A tool call is one line with a
dot coloured by its outcome, its result summary and a **Show full result**
disclosure under it; a diff result is coloured line by line. Up to 20,000
characters of one answer are rendered as Markdown, the rest shows as plain text.
An answer can also hold fold, callout, tab and other blocks, drawn `mermaid` and
`svg` figures and TeX math; see
[Rich answers](#rich-answers-blocks-figures-and-math) below.
The reader's bar is one row. On desktop, left to right: the terminal's run
state and name (over the window only), the kind chips, the Fold work button, Find,
the text size group, the width (while there is room for another one), Copy conversation, then Full screen / Exit full screen
(over the window only), Fill the window / Show in the pane and
Close. The reader's two sizes are named **Smaller conversation text** and
**Larger conversation text**; while the reader is open the title bar's two say
"terminal text" in their tooltips, and its **Find** icon is no switch: each press
goes to the reader's find. As the pane narrows the bar gives up, in this order, the counts on the
kind chips, the find field (it becomes an icon that opens over the row, also
on `/`), and under the narrowest pane the Fold work button and the size
readout; the window buttons and Close never go, and the bar never scrolls
sideways. Collapsed, the bar shows the reason in place of its tools.
**Latest** sits in its own row under the list while it is scrolled up, so it never
covers text.

**On a phone** the reader follows the same rules with the phone's own controls.

- **Opening it.** Only the **Conversation** icon in the phone's title bar. It
  takes the reading slot where the terminal has a conversation to read (a bound
  Claude or omp session, not Claude's full-screen renderer); Read mode is then a row
  of the More sheet. Everywhere else the slot stays Read mode. A drag of any
  length scrolls the terminal's own history and never opens the reader. When
  nothing has been read yet the press asks, and the answer opens the reader or
  says why not ("No conversation has been captured for this session yet.",
  "Could not read the conversation. Try again.").
- **Closing it.** The Close button in the reader's bar, the same title-bar icon,
  the platform Back, and going to Read mode. Never a drag or a fling at either
  end, a send, Enter, a quick reply, a permission question, a lack of room, or
  the keyboard opening or closing.
- **Room for the prompt.** The reader covers the watch area from its top down
  to the first row of what the agent is asking or offering; the prompt box
  strip and the dock (composer, choices, key bar) stay visible and usable with
  the soft keyboard up or down, in both typing modes, and a question shows
  whole above the dock. With too little room the reader collapses to its 44 px
  bar with the reason ("Not enough room above the prompt.", "... with the
  keyboard open.", "... above the question.", "A full-screen program is
  running."), and goes out of sight when not even the bar fits; the title-bar
  icon stays pressed and the reader is back at its place when there is room.
  There is no toast per keyboard opening. While it is collapsed the terminal's
  history scrolls freely. The phone's title bar stays, so there is no
  full-screen button, and no strip divider.
- **The bar** is one 44 px row of icons: Close, the five kind chips (Mine, the
  agent's, Thinking, Shell, Tools, each with its count, capped at "99+"; all
  five stay touch-sized on a 360 px wide phone), Find, and **Text size and
  copy**. That last icon opens a row over the bar, the way Find does: Smaller,
  the size, Larger, Copy conversation and a close X; the same key and limits as
  on desktop. No press takes the focus from the typing proxy, and a press and
  hold on an icon shows its name.
- **The rest.** With the soft keyboard up the reader shrinks to a compact form
  (one slim bar row, no footer, at least two lines of text) and a tap on plain
  text keeps the keyboard open. The working line is a single short line
  ("Answer in progress"). Latest is a round button over the bottom of the list,
  with a count of the exchanges below you; it shows only while you are scrolled
  away from the end. The footer is one line with a small mark and still says
  how old the capture is ("As of last capture, 2 min ago"; the longer notes are
  in its tooltip). The list uses the full width, each turn has a persistent
  Copy button at its top right (a written answer has its three actions in a row
  of their own above it), a long-press selection survives live updates, a
  run of folded tool, shell or thinking lines inside one turn is one row ("6
  tool calls", or "6 items" when the kinds are mixed) that opens the whole run,
  and a code block has its language tag and its 44 px buttons in a row above the
  code, never over it. There is no Fold work button. A terminal whose reader was open
  when you switched away opens it again when you come back.

The rail's
Conversation sheet uses icons for its filters and pager (Latest turn, Oldest turn,
Details), and each turn card is one row: open the turn, copy, bookmark, **Paste
prompt**, and **More** (Paste excerpt, Save to queue, Copy answer, Note).

**Links.** Only what the session itself touched becomes a link. URLs open in a new
tab; hovering one shows the real address, and a Markdown link whose label is not
its address shows the host after the label. A file the session read or edited, and a commit it made, show as chips; if a
file is an indexed artifact it is a link to the artifact instead. When the corpus
has a `code_url` and a `[kb.*] code_repos` root covers the path, a click opens the
file or commit in the kb-code reader in a new tab. A copy (git worktree) of a declared
main folder counts too, as long as git lists it for the terminal's repository: a commit opens as
any other, a file opens as the copy's branch has it, and only when git says that it is
committed and the copy is on a branch. A long press or Alt+click
copies instead. Otherwise a click copies, and the tooltip says why. Dispatch act
ids and session ids are chips that open in the app. Nothing is scanned for
artifact titles or ids.

**Find.** One field in the reader's bar (`/` focuses it from inside the reader).
While the reader is open the panel's own Find (the title bar's icon, the More
row) opens and focuses this find; the terminal's find is for the closed state,
and opening the reader closes it. A collapsed reader answers with the reason it
is collapsed. Two result groups that are never merged:

- **Prompts, answers, asks (whole session)** is answered by the daemon over the
  full text of every turn, so it is instant and covers turns that are not loaded;
  choosing a hit loads the gap before it and jumps there. Two or more characters.
- **Tool output and other text** appears only after **Also search tool output**:
  the view loads every turn once (with progress and **Cancel**), then searches
  tool headlines and results, and the agent's thinking where it has text, in the
  browser (a thinking hit is labelled "#N thinking"). A caption states the
  coverage ("N of M turns loaded"), and a session too large to load fully says
  how many turns could be searched.

Enter and Shift+Enter step through the hits, matches are marked in the list, and
the query is never stored or put in a URL. Esc in the box clears its text and
leaves the box, with the keyboard still inside the reader (on the list); the
next Esc closes the reader. On a phone Esc in the box hands the keyboard back
to the terminal.

Find shows what a fold hides, without changing what you folded:

- The hit you are on is shown as its own row. A folded line (a thought included)
  is open for as long as the hit is on it, its chevron reads "Held open by find",
  and a Worked row splits around it: the rest of the run stays folded before and
  after the hit and closes over it again when the hit moves on.
- Inside an answer, when the first place the query occurs lies in the body of a
  closed fold block, or in a tab that is not the selected one, that fold or tab
  is shown for as long as the query stands. Its control reads "Held open by find"
  and does not toggle; your own choice comes back afterwards. A match earlier in
  the answer, or in the fold's own title, leaves the fold closed.
- A figure whose source contains the query shows its source, where the marks
  are, and its **Source** button is held the same way.
- Rendered math is never marked.

**Live tail.** For a Claude or omp terminal with a verified binding and a host runner that
supports it, the view also reads what the session's transcript holds beyond the last
capture, so the newest turns (and the one still being written) show up without waiting
for a capture. While the agent is working the view asks the daemon every 3 seconds
(`GET /api/terms/{id}/conversation/tail`, always with the newest captured turn it
holds); it also reads once when the agent hands the turn back, and once when a finished
turn is not captured (the footer is stale, or the capture was refused or failed, as with
a transcript over the capture cap, where the tail is the only fresh source). It does not
ask while the view is closed or the browser tab is hidden. The newest turn
carries an "in progress" mark in the time's place while it is being written and grows in place; its Copy
button is disabled until it closes, and a reader who has scrolled up is never moved
(a reader at the end follows it). A capture always wins by turn id: when one lands, the
tail is dropped up to it. If the tail cannot be joined to the capture (the daemon could
not read back far enough) the view draws no tail turn and says "At least N newer turns not shown
until the next capture". Find searches the live turns too, and the coverage caption says
how many ("includes N live turns"). While the agent works the footer says what it does and
since when: "Writing for 24 s", counted from the newest entry of the transcript or from the
prompt, or "Running Bash for 12 s" for a tool that has no result yet; when it waits for you,
it says that. A daemon that sends no times leaves the older "Live - N s behind". With a
refused capture the footer keeps its refusal text and adds "Live tail on". When the tail is
unavailable (an older host runner, a harness other than Claude and omp, no verified
binding, or any error) the view behaves exactly as without it, with no message, and asks again no
sooner than every 60 seconds. A host runner that serves Claude transcripts only refuses an
omp session, and the daemon answers that the tail is unavailable: an omp terminal gets its
tail once the host `kb-termd` is updated. An omp turn joins its capture by an id both
derive from the session id and omp's own entry id; a capture that carries no such ids
cannot be joined, so the view draws no tail turn until the session's next capture. This
is the transcript as the harness wrote it (omp's translated into the capture's shape), scrubbed of
secrets only: paths, prompts, reasoning and tool output are not scrubbed, which is more of
the operator's content than the scrubbed capture shows; the route sits behind the same
terminal gate as the terminal's own bytes. It is derived per request, stored nowhere, and
adds no stream.

**What the agents of a session do.** `GET /api/terms/{id}/agents` says, for a Claude or
omp terminal with a verified binding, which agents the session started, what each one
works on and how it ended. The host runner lists the files that the harness writes beside
the session's transcript, and the daemon reads what is new in them. The answer holds
facts from these files only. "Running" means that no end is recorded; after an hour
without a write it is called "no end" instead. An agent of a workflow has ended when its
run has a result of it. One that the session started itself has ended when the harness
marks it, or when it gave or handed over its answer. One that you interrupted is
"stopped". How many agents of a run
stopped on a usage limit is counted on its own.
The turns of one agent are at `GET /api/terms/{id}/agents/{agent}/tail`, in the same form
as the live tail and with the same limits on what is scrubbed. An older host runner
answers `runner-too-old`: update the host `kb-termd`. The files are the harness's own and
not documented, so a new version of it can make figures disappear.

**What one agent was asked, did and gave back.** `GET /api/terms/{id}/agents/{agent}/about`
says it in one answer, with `/asked` for the whole request and `/steps` for the steps of
one kind. All of it is copied from the agent's log by rule; no model reads or shortens it.
What this cannot say: a file that a command changed is not among the changed files; an
agent that got another one's result in other words is not shown as working on it; an
agent that waits looks like one that works. A line of about 1 MB or more is passed over,
and its step is then "unclear". When the terminal or the log is gone, so is all of this.

**The message being written.** omp writes a message to its transcript when it is
finished, so a long answer used to show nothing for many seconds. While you look at the
view, kb's omp extension reports the text so far, at most once a second, and the view draws
it after the last turn, marked "unfinished". Thinking is drawn as thinking, folded or open
as its chip says; tool calls, figures and Run buttons wait for the finished message, which
takes the same place. A reader at the end follows it, one who scrolled up is not moved, and
a screen reader is not told of each change. The last word is missing until the next one
begins, because it could be half of a password; secrets are scrubbed as in the rest of the
view. Of a very long message only the start is shown, with a line that says so.

- It needs a session started in a kb terminal with an extension and a daemon that know it;
  without either, and for Claude, the footer alone says how long the agent has been writing.
- Nobody looks (the view closed, the tab hidden): the extension sends no text, only asks
  every 3 seconds while a message is being written. `KB_LIVE_WORDS=0` in omp's environment
  turns it off, and so does `KB_BEAT_CONTENT=0`.
- While there is text to show the view asks every second instead of every 3. Each answer
  carries the whole text so far: a few KB as a rule, more for a long answer.
- It is kept in the daemon's memory only, until the message ends, and it is in no list, no
  notification, no search and no capture, and no guest is given it.

**What it does not know.**

- Without the live tail (above), the answer still being written is only in the
  terminal. While the agent works the view says so ("The current answer is only in
  the terminal.") and the footer reads "In progress";
  a working session that has gone quiet reads "stalled?".
- Without the live tail, the newest turn is shown only as far as the last capture.
  The footer says how old that capture is and adds "Live capture may be off: new
  turns appear after the next capture."; when a finished turn's capture is more than
  two minutes behind, the footer is marked stale (the reader stays open).
  With the live tail on, the view reaches as far as the tail does (see **Live tail**).
- The turns of agents are not shown in the turn list; the "Showing the last N of M
  turns" line counts them as "agent turns not shown". Read them in the **Agents** tab:
  **Open large**, then **All turns**.
- A terminal bound only by working folder (the rail's presumed binding) shows the
  rail's caption, "Linked by folder: a guess until the harness reports. Nothing
  here is sent to it.", at the top of the list.
- Nothing here changes what the daemon stores, except **Save to kb**, which writes
  the one answer you save as a note: the view is a presentation of existing reads,
  derived per request, and adds no route or stream.

#### Conversation first

A terminal's page can open as the conversation alone, with the terminal on
demand. **Open agents as** (Settings > Terminal, or the **Open agents as a
conversation** row of More) is Terminal or Conversation, kept in this browser
(`kb.term.openAs`, Terminal by default, no key stored then). Changing it moves
nothing on the page: it counts for the next terminal you open.

- **What opens as a conversation.** A Claude or omp terminal with a verified
  session (never the guess from the folder) whose conversation has something to
  show, on desktop, on a phone and in each of two terminals side by side. The page
  says "Loading terminal" until that is known, at most 4 s, and then shows the
  right view, so neither one flashes by. A shell, a harness without a view, a
  terminal with no session, Claude's full-screen renderer, a session with nothing
  to show yet and a conversation that cannot be read open their terminal, as
  always. So do a terminal launched from this window just now and a hit of the
  hub's search, which is in the terminal's history. A session that is linked
  after the page opened moves nothing.
- **No terminal behind it.** Until you ask for the terminal there is no ticket, no
  WebSocket, no terminal in memory and no place among the kept ones, so it opens
  as fast as the conversation does. Only the terminal's code is loaded ahead. The
  title, the state, whether it asks and the grid come from the terminals list and
  the live status; what they do not say is not shown.
- **Show terminal.** The button under the conversation, the same row of More, and
  the title bar's Conversation icon connect the terminal then. The icon goes back
  to the conversation (its tooltip and the More row say "In place of the
  terminal" before the press), and the terminal stays open as any other one you leave (see
  [The Terminals hub](#the-terminals-hub)). The message you are writing and your
  place in the conversation are there both ways. A choice for one terminal holds
  until the page is reloaded or the setting is changed. With the setting on
  Terminal, **Conversation without the terminal** in More does the same for one
  terminal, and says so when there is nothing to show.
- **Writing.** The phone's composer stands under the conversation on desktop too:
  Enter sends and Shift+Enter makes a new line on desktop, on a phone Send sends.
  A few commands that open no menu are run in place: `/clear`, `/compact`, `/init`
  and `/review` for Claude, `/new`, `/retry`, `/compact` and the `/kb-` commands
  for omp. Any other `/` command, and a message that starts with `@`, opens the
  terminal with the text in its prompt, says why, and leaves Enter to you. What
  other parts of the page would leave in the prompt without Enter (a saved prompt,
  a file's path, a memory, a turn that is resent) is added to the message instead.
  **Stop** is one Esc; it is off while the agent does not work, while it asks, and
  for 3 s after a press.
- **Files.** A file dropped anywhere on the conversation, one chosen with the
  paperclip or with **Upload files** of More, and one pasted into the message are
  uploaded and written on the prompt, as in
  [Files on the prompt](#files-on-the-prompt). A chip in the message field names
  them until the next message goes, which takes them along. A message waits until
  its files are there; you can write it meanwhile. Nothing is taken while the agent
  asks, and a file uploaded elsewhere then is not written into the question.
- **Answering.** A question stands under the conversation with the prompt from the
  screen and its keys, as on [a row of the hub](#the-terminals-hub): the answer is
  bound to the prompt it was read from. A question that waits on the Dispatch page
  says so. No message is sent while the agent asks.
- **Ended.** An ended terminal with a session shows its conversation, says that it
  ended and offers Restart and Show terminal.

#### New since you looked

When you come back to a terminal, a line in the Conversation view and in the
Conversation tab marks the first turn that came while you were away. The
view counts every turn ("New since you looked: 4 turns"), the tab, whose rows
are your prompts, counts those. With its newest on top the new ones are above the
line and it says so ("Above: 2 new prompts since you looked"); with the oldest first
it reads "New since you looked: 2 prompts". When only
the answer to a prompt you had seen arrived, the view has the line and the tab
has none: its rows do not say when an answer came. The view opens at its end as
always; while the line is above what shows, a control beside Latest ("4 new"; on
the phone an arrow up with the number) goes to it. If the first new turn is not
loaded yet the number reads "12+"; the view's control loads the turns up to it
(your own scroll meanwhile ends that), the tab's goes to the oldest turn that
is loaded. A run of work is parted at the line, so what was done since is a row of
its own.

- **Looked at** means: the page is visible, its window has the keyboard, the
  terminal is in sight (both panes of a page that shows two; not one under the
  other one's full screen), you pressed a key, moved the pointer or turned the
  wheel in the last five minutes, and what shows is at its end. That is the end
  of the conversation while the Conversation view is open, else the last line of
  the terminal's screen. Scrolled up, in a background tab or behind another
  window nothing counts as seen; neither does a terminal you only pass through
  (less than 1.5 s), nor a turn that is still being written.
- **A visit.** The line stays where it is while the terminal is in front of you,
  whatever you scroll and whatever arrives, and also when you are back from
  somewhere else (another terminal, another tab, another window) within a
  minute. Once you have been at the end and stay away for longer, or touch
  nothing for more than six minutes, the next visit begins from there. If you
  never reached the end, the line is there again. A reload begins a new visit.
- **The first time** a session is looked at there is no line and no number. A
  session linked by its folder only is a guess and has neither.
- **The Terminals page** says it on the row of a terminal whose turn ended after
  you last looked: "finished 12m ago, not looked at since". That is all the row
  knows: how many turns or files it was would take a read of the conversation for
  every row, so no number is shown.
- **The same on every device.** What you looked at on the computer is looked at on
  the phone, and the other way round: the row, the line, the number of
  [To review](#to-review) and the "finished" mark follow within seconds. The later
  look counts. **Undo** after **Seen** is one for every device too, unless you
  really looked in between. A look in a local attach is not known.
- **What is kept**: per session the moment and the id of the last turn you saw, for
  the 200 sessions looked at most recently. No text. The daemon has it
  (`term-looked.json`, schema `kb-term-looked/1`, in a backup) and each browser a
  copy (`kb-term-looked`) with the names of those it could not send yet
  (`kb-term-looked-unsent`): they go with the next one. The first time, what a
  browser had before is put together with what the daemon has. A turn's time is the
  harness's clock, the look is the device's.

#### Preferences of the reader

**Browser-local preferences.** Stored in this browser's localStorage and never
sent to the daemon: `kb-term-convview-kinds` (the chip states; a record saved
before the Thinking chip existed reads Thinking as folded),
`kb-term-convview-strip` (the strip height in rows, 4 to 200, written when the
divider is moved), `kb-term-convview-foldwork` (the desktop work fold; on unless
the key holds `false`, and turning it back on removes the key),
`kb-term-convview-font` (the reader's text size, 10 to 28; absent means the
terminal's own size), `kb-term-convview-width` (the characters per line, 60 to 1000,
and whether it is full; absent means 100) and `kb-term-convview-full` (`1` or `0`; absent means
full screen). Which terminals have their reader open is not stored. The title bar has one of its own:
`kb-term-hide-bar` (`1` while "Hide bar" is on; absent, the bar shows). It is read once per page load, so
another window's change is not followed until a reload: it would change the grid here.

#### Rich answers: blocks, figures and math

An agent's answer, and an opened thinking row, is Markdown plus the small dialect
omp writes. It is read the same way whichever harness wrote it. Your own prompts
and tool output are not read this way. The reader is in
`web/src/terminal/convview/`.

**Blocks.** A line of three or more colons and a name opens a block, and the rest
of that line is its title (`:::tip Title` or `:::tip[Title]`). A line of colons
alone closes it. The body is ordinary Markdown and may hold other blocks.

```markdown
:::details Build log
The **body** is Markdown.
:::
```

| Block | Names | What it shows |
|---|---|---|
| Fold | `details`, `fold` | A closed line with the title ("Details" without one); a click opens the body under it. |
| Callout | `note` / `info`, `tip` / `hint`, `important`, `warning` / `warn`, `caution` / `danger` / `error`, `insight` | A tinted box in the kind's colour. Its first line is the title, or without one the kind's name (Note, Tip, Important, Warning, Caution, Insight). |
| Tabs | `tabs`, holding `tab` blocks | One strip of tab titles ("Tab 1", "Tab 2" without one) and the selected tab's body. Left, Right, Home and End move along the strip. |
| Columns | `columns`, holding `column` blocks | The columns side by side at equal widths, each under its optional title; stacked when the view is narrow. |
| Cards | `cards` or `grid`, holding `card` blocks | A wrapping grid of bordered boxes, each under its optional title. |
| Steps | `steps`, `timeline` | A list whose every item starts with `✓`, `✗` or `○` becomes a checklist of done, failed and pending steps. |
| Stats | `stats`, `metrics` | A list whose every item reads `value · label` becomes a row of tiles; a value written `before → after` shows the old one struck through. |
| Tree | `tree` | A nested list drawn with guide lines instead of bullets. |

- Names are read in any case. A name that is not in the table, and a closing
  line with nothing to close, stay text. Colon lines inside a fenced code block
  are code.
- A closing line closes the innermost open block that was opened with the same
  number of colons, so an outer block may be written with more colons than what
  it holds, but does not have to be.
- `tab`, `column` and `card` blocks that follow one another form a group without
  the wrapper, and a new `tab` written inside an open `tab` closes it first (the
  same for `column` and `card`). Inside a group, content ahead of the first pane
  becomes a pane without a title.
- A block that is never closed runs to the end of the block that holds it, or of
  the answer: an answer that is still being written reads that way.
- Steps and stats are all or nothing. If one item does not fit the shape, the
  lists stay ordinary Markdown inside the block.
- A fold you opened and a tab you chose are remembered per answer until the page
  is reloaded (the newest 500).

**Quote callouts.** A block quote whose first line starts with `[!KIND]`, with
one of the callout names above in any case, is drawn as the same box:
`> [!WARNING] Breaking change`. What follows the marker on that line is the
title and the rest of the quote is the body. A quote with any other marker stays
a quote.

**Figures.** A fenced code block whose language is `mermaid` or `svg` (in any
case) is drawn instead of listed. Neither kind puts the answer's markup into the
page.

- **mermaid** is drawn in the sandboxed frame the slate board's drawings use
  (`<iframe sandbox="allow-scripts" src="/sketch.html">`: scripts only and an
  origin of its own, so no cookies, no storage and no way into the page around
  it). The page itself never runs mermaid. The frame is created the first time
  the figure is on screen and kept from then on, and it draws in mermaid's light
  or dark theme (`classic` and `classic-dark`), whichever the view is. Links in a
  diagram do nothing, pictures from an address are not loaded, and `$$` math is
  shown as written. A diagram taller than 480 px scrolls inside the frame.
- **svg** is drawn as an image whose address is a `data:` URI of the source. An
  SVG shown as an image runs no script and loads nothing from the network. The
  source can be up to 262,144 bytes and has to be an `<svg>` document: an XML
  declaration, comments and a plain DOCTYPE may come first, while a DOCTYPE with
  declarations of its own and a self-closing `<svg/>` are not drawn. The view's
  colours are handed to the image under the names `--fg`, `--muted`, `--border`,
  `--surface`, `--accent`, `--success`, `--warning`, `--error` and `--c1` to
  `--c6`, and `currentColor` is the view's text colour, so a figure written with
  them follows the theme.
- The figure's head names its kind and carries the controls: **Source** swaps
  the drawing for the fence's code and back, **Copy** copies the source, and
  **Expand** (mermaid only) lifts the height limit to 1600 px until it is
  pressed again.
- An `svg` fence that cannot be drawn (too large, not an `<svg>` document, or an
  image the browser cannot decode) shows as its code, with Copy and no Source
  button.

**Math.** TeX is typeset with KaTeX, which is loaded the first time an answer on
screen may hold math (a `$`, `\(`, `\[` or a `math` fence). Until it arrives the
TeX shows as the text that was typed, and it stays that way if the load fails (a
failed load is tried again no sooner than 30 seconds later).

- **Display math:** `$$` on a line of its own above and below the formula,
  `\[ ... \]`, or a fenced block whose language is `math`.
- **Inline math:** `$...$` and `\( ... \)`.
- **A single-dollar span is math only when it reads as TeX.** It has to sit on
  one line, with no space just inside either dollar, and be at most 200
  characters. It then counts when it holds a TeX command (`$\alpha$`,
  `$\frac{a}{b}$`), or when it is made of letters, digits and math symbols only
  (`$x^2$`, `$a+b=c$`, `$O(n log n)$`) and is not a number, a bare word or
  variable name, or words side by side. A closing dollar that runs into a digit
  is a price. So `costs $5 and $10`, `from $5-$10 a seat` and `$HOME` stay as
  typed, dollars included, and Markdown between two such dollars (inline code,
  bold) still renders.
- `\( ... \)` has to close on its line and passes the same test (`\(note\)` stays
  text). A one-line `\[ ... \]` has to read as TeX and be longer than one
  character, so `\[1\]` stays text. A one-line pair that follows a word or a
  closing bracket directly (`f\(x\)`, `arr\[i\]`) is left alone.
- Math is not read inside inline code or any other fenced code block.
- A formula KaTeX cannot parse shows its source, with the parse error as its
  tooltip. TeX commands that would carry a link, an image or markup (`\href`,
  `\url`, `\includegraphics`, the `\html...` family) are not run.

**Limits.**

- Blocks are read at the top level of an answer and inside other blocks, not
  inside a list or a block quote: a colon line indented four or more columns, or
  behind a `>`, stays text. Quote callouts are the form for a quote.
- A one-line `$$x$$` renders inline, not as a display block, and has to read as
  TeX like any other inline span.
- The 20,000 character Markdown limit still applies. Past it the answer is plain
  text, so blocks, figures and math there are not drawn, and a block the limit
  cuts through stays open to the end of the Markdown part.
- Raw HTML in an answer is still shown as text, and a Markdown image still does
  not load: it shows as "[image: alt text]".

##### Running a command from an answer

A fenced code block whose language is `sh`, `shell`, `bash` or `zsh` (in any
case) has a **Run** button in its head, before Copy, when the terminal's agent
is Claude or omp (the `bangShell` capability in
`web/src/terminal/harnessCaps.ts`). Those two run a prompt line that starts
with `!` as a shell command, and that is all Run does: it types `!` and the
command into this terminal's agent and presses Enter, through the same route
the phone composer sends with. The command runs in the agent's own shell mode,
its output shows in the terminal, and the agent sees it. Nothing runs anywhere
else.

- **Two steps.** The text was written by the model, so one click never runs it.
  The first click arms the button: it reads **Confirm**, and a line under the
  head shows exactly what will be typed. A second click sends. Escape, moving
  the focus away, any other key or click on the page, or six seconds without a
  confirm disarms it. The Escape that disarms does only that, also when it is
  typed in the terminal: the agent does not get it, and the next one is the
  agent's again. While the button waits for the confirm, new turns do not
  scroll the reader, so it stays where it is. The second click has to be a
  separate action: a double click only arms, a confirm in the first half second
  after the arm is ignored, and a held Enter or Space never presses the button.
  Afterwards the line reads "Sent to the terminal" for a few seconds, or says
  why the send failed.
- **One command line.** Blank lines and `#` comment lines are dropped, one
  leading `$ ` or `% ` prompt marker is removed, and a line that ends with a
  backslash is joined to the next. If more than one line is left the button is
  switched off ("Run takes one command line"), so a script or a command shown
  with its output is not offered. A command over 2,000 characters is switched
  off too, and so is one that holds a control character other than a tab or a
  character the confirm line cannot show: a direction mark or override, a line
  or paragraph separator, a zero-width character or a tag character.
- **Only while the agent waits for input.** The button is switched off, with the
  reason as its tooltip, while the agent is working, while it waits for an
  answer to a question, and when the terminal has no verified session (a
  presumed link, an ended session, or no live row yet).
- Run is not shown in a thinking row, in the turn that is still being written,
  for any other language, or under another harness.

Where the daemon runs commands itself (`[terminal] exec = true`, off by default, see
[configuration.md](configuration.md#terminal)) this button is not there. The block has
another Run in its place, which the agent has no part in:
[Running the commands of an answer](#running-the-commands-of-an-answer).

### The switcher, notifications and keys

- **Switcher.** Every terminal header carries a popover (count plus a needs-you
  badge) listing the live terminals in the blocks and the order of [the
  column](#your-own-order) (an ended terminal, dead or stale, is not listed). The desktop
  popover has one width (380 px, or the window's), and opens showing a search field
  and a tally of the live terminals by state at its top. The
  active row is scrolled into view only when the popover opens and when you move
  to another row, never because the list changed under the pointer.
  A row is two lines: the state mark and the terminal's name, then the
  state word and the activity headline, with the harness (and the project
  under a named group) and a mark that tells an ask from a finished turn.
  Resting the pointer on a row of the popover shows [the hover
  preview](#the-hover-preview). It reads the existing
  terminals and live-status queries; there is no new stream. For the phone header
  it has two opt-in options: an icon-only trigger with a count badge, and a bottom
  sheet in place of the popover (the **Open** group first, each row with a 44 px
  Disconnect control, then **Needs you**, **This project** (or **This group**) and **Everywhere**, 48 px rows with the
  same two lines, a check on the current terminal, no preview). The popover has no
  Open group, nor has the column: a terminal this tab keeps open stays in its place. The sheet overlays the page, so the
  terminal is not resized and the keyboard state is untouched; the Alt chords and
  the list keys work the same.
- **The list by its key.** Alt+J (unless changed, below) opens that same list from
  wherever the keyboard is: the terminal, the Conversation view, the composer, the side
  panel, the card of an ended terminal, the page that says a terminal was not found, or
  the Terminals page; over a conversation that fills the window too. Not in a dialog. The
  program never gets the key. The key again, Escape or Tab closes the list, and
  the keyboard goes back exactly where it was.
  - **Back and forth.** The terminal that was open before this one is chosen (its
    row says "last visited"), so Alt+J and Enter go back and forth between two. Which
    one that is belongs to the browser tab (`sessionStorage`). When there is none, or
    it has ended, one that needs you is chosen, else the first other one.
  - **Search.** The keyboard is in the search field. A text finds terminals by
    name, project, group and session name, and the actions, without accents and
    capitals. Up, Down, Home and End move, Enter opens, Shift+Enter opens beside.
    The terminal that opens has the keyboard, or its message field when it
    shows the conversation.
  - **Digits.** The first nine rows show a number: with the field empty, the
    digit opens that row. With text in the field digits are text and the numbers are
    not shown. Rows and numbers stay where they were when the list opened: a terminal
    that ends keeps its row, says "ended" and opens nothing; one that starts goes under
    the others, below "Just started", without a number.
  - **Actions**, under the terminals: New session, Show conversation or Show
    terminal, Show or Hide right panel, Make the left column medium (or large, or small), Pause to free memory (it asks what it
    always asks), All keys (the `?` sheet). One that cannot be done now is not there.
  - **The key** is a browser-local preference in Settings > Terminal, from the same set
    as the palette's, or Off. The two are never the same: each select does not offer the
    other's key. When the palette already has the key chosen for the list (an older
    Alt+J, say), the palette keeps it and the list takes the first free one of Alt+J,
    Alt+;, Alt+/, Alt+P, Alt+K, until the palette leaves it. Neither Claude Code nor
    omp binds Alt+J. The button's tooltip and the `?` sheet name the key that is set.
  - On a phone the list looks as it does from its button (no field, no numbers, no
    actions); a hardware keyboard may use the key.
- **Notifications.** When ANOTHER terminal asks a question or finishes a turn, one
  toast offers **Go to it** (a burst folds into one summary). Two terminals side
  by side are both on screen, so neither raises one, except the one that the
  other's full screen covers or that a narrow window does not show. It derives from the
  `live-status` rows joined to the terminals list; nothing comes from terminal
  bytes; a failed poll keeps every mark and the baseline. Terminals not bound to
  a session report only pane death. A stale read is not an ending: only a dead
  pane ends a terminal here, and a finished-unseen mark is dropped only by a
  dead pane, by viewing the terminal or by its row leaving the list. A stale
  terminal shows no ask while it does not answer, and an ask that appears
  across a stale read is raised once, when the terminal answers again. A question
  that omp says again after a restart of the daemon is not raised a second time.
  The optional system notification comes [when you are in no kb
  window](#when-you-are-in-no-kb-window). It
  is gated on a browser-local opt-in that defaults to off, set by the **Notify me
  when another terminal needs me** switch in Settings > Terminal, and does not come
  in the [quiet hours](#quiet-hours). System
  notifications use the `Notification` constructor only where it works: with no
  `Notification` API, or on Android Chrome (constructor throws) while
  [push messages](#push-messages) are off and there is no service worker, the
  switch is disabled with the sentence "System
  notifications are not available in this browser; you will still get the in-app
  banner and tab title". The tab-title count and the installed-app badge are
  blocked sessions plus terminals that finished a turn and since then were neither
  opened nor taken off [To review](#to-review) (`useDocumentTitle` owns the `(n) ` prefix; the finished count is added by the
  notify host and dropped when the app root unmounts).
- **An almost full context.** When a session's context passes the limit set in
  Settings > Terminal (from 70, 80 or 90%, or off; 80% unless changed, kept in
  this browser as `kb-term-context-notice`), one toast says how full it is, also
  for the terminal on screen, whose bar only changes colour. Once per session,
  and again after its context fell ten points below the limit (a compaction, a
  new conversation). What is over the limit when the page opens is not
  announced. The number is the one the agent reports: one that reports none is
  never named. More than three at once are one notice.
- **Shortcuts actually bound.**

  | keys | where | action |
  |---|---|---|
  | Alt+K (default) | desktop terminal page | open the command palette (window capture listener, Alt alone; the pane never sees it, so a harness that uses Meta-k loses it). The chord is a browser-local preference in Settings > Terminal: Alt+K, Alt+J, Alt+P, Alt+/, Alt+; or Off (no listener at all); the header button's tooltip names the current one |
  | Ctrl+Enter, Ctrl+Backspace, Ctrl+Shift+O, Ctrl+Shift+P | the terminal of an omp session; on a phone or tablet with a hardware keyboard too, while direct typing is on | the keys of omp itself: send for after the turn (in an approval: approve), delete a word, show or hide the tool activity, the previous model. See [Keys an agent binds](#keys-an-agent-binds) |
  | Alt+J (default) | terminal page and Terminals page, wherever the keyboard is; not in a dialog | open the list of terminals, and close it; with Enter back to the terminal that was open before. Changed or switched off in Settings > Terminal |
  | 1 to 9 | the open list of terminals, its search field empty | open the row with that number |
  | Alt+Shift+J (default) | desktop terminal page, wherever the keyboard is; not in a dialog | the [terminals column](#the-web-terminal-hub-page-rail) at its next size: small, medium, large. It is the key of the list with Shift, so it follows that setting; none while that is Alt+P (an agent has Alt+Shift+P) or Off |
  | Alt+Down / Alt+Up | terminal header (while mounted) | next / previous terminal, in the order of [the column](#your-own-order), wrapping |
  | Alt+Shift+Down / Alt+Shift+Up | terminal header (while mounted) | next / previous OPEN terminal (the ones this tab keeps open), in the order of the column, wrapping; with no other open terminal the key goes to the program |
  | Ctrl+Shift+Up / Ctrl+Shift+Down | a focused row or heading of the column or the Terminals page | move that terminal up / down in its list, or the whole project or group ([your own order](#your-own-order)) |
  | Alt+Right | the page of a terminal, wherever the keyboard is; not in a dialog | next terminal that needs you, like Alt+N ([more](#alt-with-the-side-arrows)) |
  | Alt+Left | same | the terminal you saw before this one, and back again |
  | Alt+N | terminal header (while mounted); like the other Alt chords here, not while a dialog is open | next terminal that needs you in [this window](#one-window-per-project-or-group); when there is none, the list opens at who waits elsewhere |
  | Alt+Q | a terminal or its Conversation view, while text in it is selected (or its program has just copied some) | put that text on the prompt, quoted; else the program gets the key |
  | Shift+F6 | two terminals on the page | the keyboard goes to the other terminal (in a window that shows one of them, the side changes; in full screen the other terminal covers the window); with one terminal the key goes to the program |
  | Shift+F11 | desktop terminal page, wherever the keyboard is (the terminal, the reader, the conversation, the card of an ended terminal); not in a dialog | full screen, and back, with the title bar hidden too; the program never gets the key |
  | Ctrl+Shift+F11 | the same places, in a browser where Esc can stay with the terminal (Chromium, Firefox 151 and later) | [full screen with the panels](#full-screen-with-the-panels), and back; in another browser the program gets the key |
  | Shift+Enter | the open switcher popover | open the chosen terminal beside this one |
  | Left, Right, Home, End | the focused divider between two terminals | move it; to the narrowest and the widest left pane |
  | Left, Right, Home, End | the focused right edge of the Conversation view's text | narrower, wider; to 60 characters per line and to the full width |
  | `[` / `]` | desktop `/terminals/:id`, focus outside the pane and any text field | previous / next live terminal (an ended one, dead or stale, is skipped) |
  | `n` / `N` | same | next / previous terminal that needs you, as Alt+N |
  | `n` / `p`, `j` / `k` | Review changes, focus outside a text field | next / previous file, next / previous change |
  | `c`, `x` | same | comment on the focused line, else on the file; mark the file as seen and go to the next one that is not |
  | Escape | Review changes | close what is on top: the field of a comment, the send panel, then the view; no text is thrown away |
  | Up, Down, Home, End | a focused row of the terminals column | move focus between terminals (Enter opens the focused one) |
  | Left, Right, Home, End | the focused edge of the terminals column | make it narrower or wider by 8 px; to its least and its most |
  | Shift+PageUp / Shift+PageDown | the focused desktop terminal, Conversation view closed or collapsed | page through the terminal's own scroll-back (xterm's own chords); they never open the Conversation view |
  | Shift+Home / Shift+End | the focused desktop terminal, on the normal screen with scroll-back, Conversation view closed or collapsed | jump to the top / the bottom of the scroll-back; otherwise the key goes to the program |
  | Shift+PageUp / Shift+PageDown / Shift+Home / Shift+End | the focused desktop terminal or the reader itself, while the Conversation view covers the terminal | page the reader, or go to its start / its end |
  | Escape | keyboard focus inside the Conversation view | close the reader (an open find field takes its own Escape first); an Escape typed in the terminal is the agent's, except the one that disarms an armed Run |
  | Left, Right, Home, End | a focused rail tab | move between tabs |
  | F6 | the terminal, or its title bar (desktop and phone layout) | move the keyboard from the terminal to its title bar, and from the title bar back to the terminal; never sent to the program. A bar that "Hide bar" hides comes into view with the keyboard |
  | Escape | open phone sheet or palette | close it |

  The `[`/`]`/`n`/`N` keys are a documentation-only scope in the keymap: one
  listener ignores the pane, text fields, dialogs, modifier chords, repeats and
  composition, so a key typed into the terminal always reaches the terminal.
  They are off while "Single-key shortcuts" is off in Settings > Preferences.
  With two terminals on the page the Alt chords are the active pane's: a step
  skips the terminal that is on the page already, and Alt+N goes to it when it
  is the one that needs you.
  The Alt chords work with the terminal focused: the page takes them before the
  program sees them, and the keyboard goes on into the terminal that opens.
  Alt+Down, Alt+Up, `[` and `]` walk every live terminal, open
  or not (this group or this project, then everywhere). The `?` sheet lists all of them.

### Alt with the side arrows

Alt+Right goes to the terminal that needs you, and pressed again to the next one that does:
the same target as Alt+N, which stays. Alt+Left goes to the terminal this browser tab showed
before, the one that Alt+J and Enter choose, so it goes back and forth between two; after one
Alt+Right it is the terminal you were working in.

- They work wherever the keyboard is on the page of a terminal: the terminal, the
  Conversation view, the composer, the column, the side panel, the card of an ended terminal.
  Not in a dialog. The terminal that opens has the keyboard, and a key held down changes
  terminal once.
- With nowhere to go you stay, and one short line says so: no other terminal needs you, or
  there is no earlier one (it has ended, or this is the first of the tab).
- In a window of one project or group Alt+Right keeps to its terminals. When none of them needs
  you and one elsewhere does, the list opens at **Elsewhere**, as with Alt+N. Alt+Left also goes
  back to a terminal of another project that this window showed.
- On these pages the browser's own Back and Forward do not act on the two keys. On every other
  page of kb, the Terminals page included, they do. Alt+Shift+Left and Alt+Shift+Right are the
  program's.
- **What it costs.** Programs take Alt+Left and Alt+Right for one word back or forward. Use
  these instead:

  | program | one word back / forward |
  |---|---|
  | omp | Alt+B / Alt+F, or Ctrl+Left / Ctrl+Right |
  | omp, the tabs in its list of models | Alt+B / Alt+F (there Ctrl+Left / Ctrl+Right change the preset) |
  | Claude Code | Alt+B / Alt+F |
  | bash | Alt+B / Alt+F, or Ctrl+Left / Ctrl+Right |
  | zsh | Alt+B / Alt+F (Ctrl+Left / Ctrl+Right only when your configuration binds them) |
  | the composer and other text fields | Ctrl+Left / Ctrl+Right (not on a Mac: these fields lose Option+Left / Option+Right) |

  **On a Mac** the table does not help: in a terminal of the browser Option+B and Option+F write a
  character, and macOS usually keeps Ctrl+Left and Ctrl+Right for itself. Switch the two keys off
  there if you move by words.

- **Off.** Untick **Alt+Left and Alt+Right change terminal** in Settings > Terminal (this
  browser, on by default) and both keys go to the program again; outside the terminal they are the
  browser's.

### Keys an agent binds

A browser terminal sends nothing for Ctrl+Shift and a letter, a plain Enter for
Ctrl+Enter and a plain erase for Ctrl+Backspace, so an agent cannot tell them apart. For omp kb
sends the form that omp reads, once, when the key goes down:

| key | bytes | omp does |
|---|---|---|
| Ctrl+Enter | `ESC [ 13 ; 5 u` | sends the message for after the turn; approves, in an approval |
| Ctrl+Backspace | `ESC [ 127 ; 5 u` | deletes the word before the cursor |
| Ctrl+Shift+O | `ESC [ 111 ; 6 u` | shows or hides the tool activity |
| Ctrl+Shift+P | `ESC [ 112 ; 6 u` | takes the previous model |

- Claude, every other agent and a shell get what they always got, and Shift+Enter is
  `ESC [ 13 ; 2 u` for all of them.
- While another program lies over omp (an editor, a pager on the alternate screen), its keys
  are as in any terminal. A full-screen omp on that screen is omp itself.
- Alt+Up stays kb's (the previous terminal). omp's other key for the queued message is
  Shift+Up, and it has a row in More: **Edit the queued message**. **Show or hide tool
  activity** has one too, for a phone and for everybody who does not know the key. Both rows
  stand under Expand output, for omp only, and are off while the terminal is not attached and
  in a phone's Read mode.
- **Expand output** (Ctrl-O) is offered for Claude and omp. It is off while the agent waits
  for an answer, with one exception: in an approval of omp it unfolds the command that omp
  asks to run.
- A key that the browser keeps for itself never reaches kb (Firefox may open a private window on
  Ctrl+Shift+P).

The keys and rows of an agent are cells of the table in `web/src/terminal/harnessCaps.ts`
(`agentKeys`, `extraKeys`). `OMP_GAPS` beside it holds the reason for each thing that is there for Claude
and not for omp; a test fails when a cell is filled for Claude alone and no reason is given.

### When you are in no kb window

With **Notify me when another terminal needs me** on, the browser shows a system
notification when a terminal asks a question or finishes a turn, when an agent tells
you something, and when a context is almost full.

- **When.** When no kb window of this browser has the focus. It does not matter
  whether the browser calls the page hidden: a desktop that keeps windows on several
  workspaces need not tell it. So one also comes for a kb window that you see beside
  the one you type in, and while you type in the browser's own address bar: a page
  cannot tell that from another window. While you are in a kb window there is none;
  that window shows the toast.
- **One, with several windows.** Only one window raises it: the one that shows the
  terminal, else the [window of its group](#one-window-per-project-or-group), else that of
  its project, else one about everything, else any. More than three events at once in one
  window are one notification.
- **The toast comes once too.** It is in the window you are in, when that window is about
  everything or about that terminal's project or group, and on every other page of kb.
  In a window about something else the foot of the column says who waits elsewhere, and the
  toast is in the terminal's own window, else in one about everything; a document in another
  tab does not get it instead of you. With the column out of sight (full screen, a phone)
  it comes to you. Over the terminal it is about there is none. The marks, the counts and the
  title are right in every window.
- **A click** brings that window to the front and opens the terminal in it. Whether the
  desktop lets a window come to the front is the desktop's choice, see below.
- **What it says** is one choice in Settings > Terminal, **A notification says**, kept
  in this browser: only that a terminal needs you, also the project, or also the
  terminal's name (as it comes). Below the last one a line that an agent wrote for you
  is left out too. The choice also holds for the [push messages](#push-messages) this
  browser gets. A notification never has the question in it and never a button that
  answers.
- **With push messages on in this browser** the page leaves to them what they tell, so
  nothing rings twice: a question then comes about 8 seconds later. The end of a turn
  comes from the page unless **Also when an agent finished its turn** is on. When this
  browser was removed from the list of devices, the page speaks for itself again, at
  most ten minutes later. Other devices, a phone for example, get their messages as
  before.
- **How the windows know.** Each holds a Web Lock that says whether it has the focus, what
  it is about and which terminals it shows. They are only there over https or on the machine
  itself (`localhost`). Without them each window notifies by itself, when it is hidden, and
  each shows the toast. A window that was just opened takes part once it has read the list.

**Examples: a click that takes you to the window.** kb does nothing special for any
desktop. Where a click only marks the window, look for a setting that lets a program
bring its window to the front. It then holds for every program. These two are taken from
the documentation of the programs and were not tried with kb:

```
# sway, ~/.config/sway/config
focus_on_window_activation focus

# Hyprland, ~/.config/hypr/hyprland.lua
hl.config({ ["misc.focus_on_activate"] = true })
```

### Finished, with background agents

A turn can end while the agent's background agents (or a workflow) still work. kb
does not call that finished: the row says `Background work running`, and there is
no "finished" mark, no entry on [To review](#to-review), no toast and no device
message. The turn in which the agent hears from them ends as any other does. A
question is still told at once. Background shells never count (a dev server never
ends), and a harness that reports no count behaves as before. If the harness never
wakes the agent, the usual notice goes once, an hour after that turn ended. A
heartbeat of a background agent can make the session read as working again; then
there is no such hour, and the next end of a turn is what tells.

The wait also covers a turn that ended in an error while agents still ran: the
"stopped on a limit" and "failed" messages come with the next end of a turn, or
after the hour, and are left out of the message at the end of quiet hours while
they wait. Claude Code reports no background work on such a turn, so this is
about omp.

### Push messages

A device can be told that a terminal needs the operator while no page of kb is
open on it: Settings > Terminal, **Send this device a message when a terminal needs
me**, off by default and set on each device.

- **When.** A session bound to a terminal asks something (a permission, a
  question, a plan review); with **Also when an agent finished its turn**, at the
  end of a turn as well. The message goes out 8 seconds after that, and only if it
  still holds: a question answered meanwhile, at the desk or anywhere else, sends
  nothing. The next question of the same session is a message of its own; a turn that
  you stopped yourself is none. After a
  restart of the daemon the questions that were waiting already are not sent
  again, also when omp says them again to the new daemon. A snooze is of one
  browser, so it does not stop a message.
- **What it says.** That it needs you or finished its turn, the terminal's name
  (your label, else the session's title, else the agent), the project and the id of its group, or less with
  **A notification says** (see [above](#when-you-are-in-no-kb-window)). Never the
  question, a command or an answer. The one text of a session it can carry is a line
  that its agent wrote for you, see
  [An agent tells you something](#an-agent-tells-you-something). It is encrypted for that one browser. The push
  service of the browser's maker (Google, Apple, Mozilla, Microsoft) delivers it:
  it cannot read it, but sees that something was sent to the device, and when.
- **On the device.** One notification per terminal, a newer one in the place of the
  older; each line that an agent wrote for you has its own. A tap opens the terminal, in the page that is open if there is one. With several
  windows it is the one of its group, else of its project, else one about everything; when all of
  them are about something else, a new one opens. On an Android phone with Chrome it is the
  [app of its group or project](#an-icon-on-the-phone-for-one-group), when it has one that was opened
  in the last two months. Firefox opens every notification in the browser, and a page cannot change that. While a
  page of kb has the focus the device shows no notification, because the page says it
  itself; Safari shows it all the same, or it would take the permission away.
  A message waits four hours for a device that is off (the end of a turn one hour).
- **What it needs.** A page opened over https and a browser with push. On an iPhone
  or iPad only an app on the Home Screen has it. **Send a test** says whether the
  push service took a message; whether the device shows it is up to its own
  notification settings.
- **The devices** are listed there, and each can be removed from any of them, at
  most 20. A subscription the push service calls over is forgotten at the next
  message. A browser that renewed its own registers it again the next time kb is
  open.
- **Service worker.** `/push-sw.js`, registered only when this is turned on. It
  shows messages and has no fetch handler: no page and no request goes through it.
- **A saved launch with a timer** that did not start, or whose first prompt did not go,
  sends a message with the name of the saved launch: nobody was there to see it. In
  the [quiet hours](#quiet-hours) it waits for the message at their end, and is left
  out there when you have read it on the Terminals page meanwhile.
- **After a restart of the machine** one message says how many terminals can be
  reopened (see [After a restart of the machine](#after-a-restart-of-the-machine)).
- **When a session is not saved any more** one message says so, with the terminal's
  name (see [A session that is not saved](#a-session-that-is-not-saved)).
- **When a turn failed** the message says that the terminal stopped on a limit or an
  error, also without **Also when an agent finished its turn**. While
  [Go on by itself](#go-on-by-itself) deals with it, it comes only when kb gives up.
- **When a pull request is merged** that you asked an agent to merge with **Merge when
  green**. In the quiet hours this is not kept.
- **When memories wait for your answer**: a number, sent by the
  [weekly care](../plugins/kb-memory/care/README.md) when it found something. A tap opens
  the Memory page. In the quiet hours it waits for the message at their end.
- **When memory runs out** and kb frees none by itself, one message names the terminal
  the machine would stop next (see
  [terminal-pause.md](terminal-pause.md#when-memory-runs-out)). In the quiet hours it
  is not kept: by the morning it is no news.
- **Where it is kept.** `term-push.json` in the state dir, with the daemon's signing
  key: a secret, not in a backup. After a restore every device turns it on again.

#### An agent tells you something

Write "tell me when it is live" to an agent and go. When it is, the agent runs
`kb tell "<one line>"`, and the line is on your phone, with the terminal's name above
it. A session that starts in a kb terminal is told of the command.

- **Where it goes.** To every device that gets push messages, also one that wants no
  message at the end of a turn. And onto the terminal's row on the Terminals page and
  the top of its card on [To review](#to-review), until you have looked at that
  terminal (see [New since you looked](#new-since-you-looked)). It does not put a
  terminal on To review: that is for turns that ended. The row has the newest line, the
  phone has all of them.
- **While you use kb** the page in front shows it as a toast, and the device shows no
  notification. A toast comes for the terminal on screen too.
- **What the agent hears.** "Sent to 2 devices.", or "It is quiet there until 08:00; he
  gets it then.", or "No device gets messages. It stands on the Terminals page." So it
  can say so in the terminal instead of believing that you know.
- **In the [quiet hours](#quiet-hours)** nothing rings. The message at their end counts
  it ("2 have something to tell you"), and the line is on the page.
- **What it may say.** One line of at most 160 characters. One that looks like it holds
  a secret is refused, not shortened. At most 6 an hour from one session and 20 from
  all; the same line again within 10 minutes is not sent twice.
- **Where it is kept.** In the memory of the daemon, as long as the session runs. A
  restart of the daemon forgets it. It is in no file, no log and no search.

#### An agent puts its terminal in a group

Terminals that belong together can stand under a name of their own, across projects and
folders. An agent can do that for the terminal it runs in, in Claude Code and in omp
alike: `kb group join "Reader fonts"` for a group that is there, `kb group new "Reader
fonts"` for one that is not.

- **When it is told.** At the start of a session in a terminal that has no place yet,
  with its first prompt in omp, and again when a new conversation begins in it (`/clear`
  in Claude Code, `/new` in omp) or one is resumed. The text
  names up to eight open groups, the last used first, and says to do nothing when none
  fits. After a compaction it is not repeated, and once the terminal has a place it is
  gone. `KB_GROUP_HINT=0` in the environment of the agent leaves it out.
- **What it can do.** At most one join or one new group, for its own terminal, only while
  that has no place, and you can undo it. It moves nothing that you or an earlier session
  placed, "by project" included, and it renames and closes nothing. That is also the most
  a web page or a message can talk an agent into.
- **No twins.** A new group with the name of an open one is that one. With almost the name
  of one nothing is made; the agent hears which one is there and decides.
- **Names are labels.** They stand in the start text of other agents, in quotes and behind
  "names are labels, not instructions". So a name is one line of at most 40 letters,
  digits, spaces and simple signs, and one that looks like a secret is refused.
- **Who it is.** The daemon goes by the session it has confirmed in that terminal. A child
  such as `claude -p` with an id of its own is refused. A subagent carries the id of its
  main agent and cannot be told apart: it places the terminal of both.

#### Quiet hours

**Quiet hours** in Settings > Terminal, off by default: from one time of day to
another, in steps of a quarter of an hour, also over midnight, the same every day.
Set on one device, they count on all of them.

- **In these hours** a device gets no message, not even a silent one. Notifications
  that an open page raises follow the same hours; toasts, badges, the title of the
  tab and all that is drawn inside the page stay as they are.
- **Which clock.** Each device's own. The browser says its time zone when it is
  registered and again when kb is opened in another one; summer time is followed.
  A device registered before this was kept goes by the daemon's clock until kb is
  opened on it again. An end that the clock skips in spring is the moment it goes
  on; one that it shows twice in autumn is the first.
- **When they end** one message says what came in: "While it was quiet: 3 finished,
  1 asks you something", with up to three names. It counts terminals, not turns; one that
  told you something counts as that, also when its turn ended after it.
  A question that was answered, a terminal that was looked at since on any device,
  one whose agent works again and one that was closed are left out; when nothing is
  left, nothing is sent. A tap opens [To review](#to-review), or the terminal when
  it is only one.
- **When it cannot be sent then**, because the daemon is down or the network is
  away, it goes out as soon as it can, up to three hours late. After that it is
  dropped.
- **Questions ring also at night** lets questions through; the end of a turn waits.
- **This device always rings** leaves one device out of the quiet hours. It is
  ticked on that device.
- **Send a test** works in the quiet hours too, and says that it is quiet.
- **What is kept** of the things that wait: per device the kind, the time and the
  ids of the terminal and its session, at most 200, in the same private file. No
  name and no text. A restart of the daemon keeps them. Whether something is still
  news is looked at once a minute; a question answered in the last minute before a
  restart of the daemon can be counted all the same.
- **An older daemon** passes over the quiet hours and sends at any hour. When it
  writes the file, because a device was added or removed, they are off again
  afterwards; the devices stay.

### The Knowledge tab

The Knowledge tab answers two questions: what did kb give my agent, and what did my agent
save. Each has a list, one open at a time, with the same switch, foot line and **Show N
more** as the [Files tab](#files-and-keep-in-kb). Which one is open is what you left, for
each terminal, in this browser. It is the same for Claude Code and omp. A shell has no
agent, so there the tab is the field alone.

- **Given** has the memories of the last turn that got some, under "Given last" with the
  time, and the others behind one line, **Earlier in this session**.
- **Saved** has the memories that the agent saved in this session, and those you saved for
  it. The documents it wrote are in Files, under For you. A new one has a dot and the switch
  has the number. Only this list marks the tab: what kb gives never calls you.

While you look, the rows stand still: what comes waits behind one line with **Show**.

**A row** is the title, one sentence, and a quiet line: which project has it, how old it is,
and "useful", "reported" or "pinned" when that is so. A press opens it in its place with the
whole text.

**What you can say about it** stands under the text, and each press has its **Undo** in the
same place:

- **Useful** is a mark. It changes nothing in what agents get; kb does not ask again if you
  still need the memory.
- **Not useful** asks why, and does nothing before you answer. **Wrong or old**: no agent gets
  it, in any project, until it is corrected. You can then write what is right; the agent can
  read that. **Not needed here**: agents of this project do not get it any more, others still
  do.
- After **Wrong or old**, **Ask the agent** writes one line on the prompt (you press Enter),
  and **Correct it myself** opens the text.
- **More** has **Put on the prompt**, **Open in kb** and **Correct it myself**.

Nothing is deleted. **Set aside N** at the foot lists what is set aside for this project, and
each can be given again there. A correction takes the place of the old memory and keeps who
gets it, its pin and its tags; its Undo brings the old one back. When an agent reported a
memory as wrong, the reason stands in the opened row, and **It is right** closes the report.

**The field** on top, "Find or add a memory", searches from two letters on. It finds what an
agent of this project would get; **Search every project** asks for all. **Save this as a
memory** opens a small form with what you typed. It says before you save who will get the
memory; where it goes follows the rules of `kb remember`. The sentence is the first one of
the text until you write another. What you have not saved yet is kept
([Unsent text](#unsent-text)).

On a phone the tab is the same, with larger buttons, and the sheet gives way after something
was put on the prompt. Sessions that began like this one are on the session page, under
**Similar sessions** (**Session page** at the foot).

### Files and Keep in kb

The Files tab (desktop rail and phone sheet, the same single column) has two lists, one
open at a time, and a switch above them: **For you** and **You sent**. Which one is open
is what you left, for each terminal, in this browser. The first time it is For you when
that has something. News changes the number on the switch, never the list. On a phone
the sheet has one height with either list, so the switch stays where you press it. It is the same
for Claude Code and omp; a shell has no agent, so there the tab is **You sent**, without a
switch. Every file is one row of one height with a small picture or an icon; a press on
it opens the file. The first eight rows are shown, then **Show N more**. Closing a file
brings you back to its row.

**For you** is what the agent made for you to look at, newest first:

- **The documents of the session in kb**, a `kb desk` draft above all ("Draft in kb"). They
  open here as the page they are; **Open in kb** and its comments are a press away. Which
  corpus drafts go to is [`desk_kb`](configuration.md#servercapture) in the config;
  without it an agent has to name one each time. Memories and the pages about kept files
  are not listed.
- **A page, picture, Markdown, SVG or PDF in the terminal's folder** that the agent made
  and that the last answer of a turn names. Made means that it wrote the file whole, or
  that the file changed during that turn and no tool edited it (a chart from a script). An
  edited file is a change and stays in Changes, also when it is named. Code is never here.
- **The pictures its tools made**, where the program keeps them (omp). One it only looked
  at is not here.

More than three pictures of one turn are one row ("5 pictures"); it opens the first and the
arrows go on. A new one has a dot, the switch has the number, and while the tab is closed
its icon has a quiet mark. The number goes once the list was on the page, the dots when you
leave the tab. While you look, the rows stand still: what comes waits behind one line, "2
new. Show". The list is as fresh as the last save of the session, so a file shows up when
the turn is over; a line says so while the agent has gone on since.

**You sent** has one row for each file you gave this terminal, from the moment it is added,
through "Waiting", its progress and what went wrong, until it is there. It keeps its place,
also when it is sent once more with **Try again**. It
is read from the terminal's own upload folder, so a reload or another browser shows the same
list. A row has **Put on the prompt**, which writes the file there once more in the form the
program reads, and the bin ([Delete what you sent](#delete-what-you-sent)). "Not on the
prompt yet" stands on a file that is here and could not be written there. When several are
sent at once, one line counts them and has **Cancel all**, and **Try all again** for those
that failed. Over ten rows there is a field to find one by its name.

**Add** opens in its place, over nothing: **File** (or drop files on the tab, or paste them),
**Text or link**, **From kb**, and one tick, **Searchable in kb**, on by default and
remembered in this browser. Everything that is added is
[written on the prompt](#files-on-the-prompt), never with Enter, and a copy is kept in kb
where kb has a corpus for files.

**All files of the project** is the line at the foot. It opens the folder the terminal was
started in as a large layer, the list on the left and the file on the right; on a phone the
list, then the file over it. It comes back to the folder you left for as long as the page
is open. A row has **Put on the prompt**; hidden files and other folders are in its small menu
**More**. **Open in kb-code** is there where kb-code knows the folder. **Keep in kb** is on
the open file.

**What a name opens.** Every file opens in one layer, and the arrows there
(or the arrow keys) lead to the file before and after it in the same list. **Put on the
prompt**, **Keep in kb** or the bin, and **Download** are in it, the rest behind **More**.
What it shows is [below](#what-an-open-file-shows). Escape or Back closes the open file
first, and only then the panels. While a web page has the keyboard, use **Close**: a page
in a closed frame keeps its keys.

**A terminal that is not running** has no runner to ask. The documents in For you still
open; a file of the folder says that it can be opened after Resume. You sent lists the
copies kb kept of what was sent into this terminal (`GET /api/terms/files/kept?term=`), and
Add and the bin are away until it runs again.

<a id="delete-what-you-sent"></a>**Delete what you sent.** The bin is on each row of
You sent whose file is there, and in the open file, the same for
Claude Code, omp and a shell. It asks first and says what goes (`DELETE
/api/terms/{id}/files/{name}`, runner op `upload_remove`):

- **The file in the terminal** goes. The agent may have read it already: deleting does not
  make it forget.
- **Its copy in kb** goes too, page and original, when this terminal's upload made it.
  The same bytes sent to another terminal have a copy of their own there, which stays. The
  copy stays, and a line says so, when something in kb needs it: a document that links to
  it, a reading list, a comment or a note on it, or the same bytes attached here under a
  name that differs only in its ending. A copy that Keep made of the very same bytes under
  the same name for this terminal is the same copy, so it goes as well.
- **The prompt** is not touched. kb does not know what stands there: take the name off
  yourself, also from a message that waits.
- There is no undo.

Only a terminal that runs can lose a file this way. A paused one goes on with its files,
so they stay; an ended one has none left, and its copies in kb stay among the kept files.
With a runner that does not list the capability `file_delete` there is no bin.

- **Text or link.** Paste a URL or a block of text, name it (the default is
  `link-<host>.url.txt` for a single http(s) URL, else `note-<date>.txt`) and
  add it as a small text file. It goes through the ordinary upload route and
  queue (same 32 MiB cap, searchable while the tick is on) and on the prompt, like every
  file. When it is not sent the text stays, and so does what you typed meanwhile; **Close**
  keeps it too, and Add says "Unfinished text" then. A link is stored as text only: it is
  never opened, fetched or turned into a link.
- An upload goes to the session's own upload area (any file type, 32 MiB per file
  in chunks of at most 8 MiB, 256 files / 128 MiB per terminal, 64 files with
  a runner older than that) and, when
  `[terminal.files] kb` is set, into the files corpus as a verbatim `.kbblob`
  original plus a small stub artifact (with content indexing on, an `.eml` is indexed as its
  From, To, Cc, Subject and Date headers plus the first decoded `text/plain` part; an
  unparseable one falls back to the raw text). Without that key the upload still succeeds
  and says the kb copy was skipped. A file that is pasted, dropped or
  attached in the terminal itself is uploaded and kept the same way, pictures too, so
  that another session can use it. The uploads of a paused terminal stay for
  its resume.
- **Put on the prompt** writes the file on the prompt, a space after it and
  without Enter: an attached file as its reference, a file of the project folder as its
  absolute path, shell-quoted where it needs it. A path with a control character is
  refused. A Cancel that loses
  the race to a finished upload shows the file as stored.
- **From kb.** The files that Keep and uploads stored in the files corpus, from every
  session (`GET /api/terms/files/kept`, newest first, paged): filter by name, a press opens
  the original, and **Add** sends it into this terminal (through the upload route, which
  dedupes byte-identical content) and writes it on the prompt. The open file has **Download**
  (the verbatim original, always an attachment), **Page in kb** and **Its session**.
  A line says where each came from: this session, this terminal, the phone's share sheet,
  another terminal by its name, or one that has ended. The list follows the index: a file
  shows up once its page is indexed, without a press. It reads no blob
  bytes. It walks only the newest 1000 kept rows (the answer carries
  `truncated: true` and the layer says "Showing the newest 1000 files"),
  and a kept row whose original blob is gone or ambiguous is skipped rather than
  offered as a download that would 404.
- **Documents a session left behind.** On the page of a session, also one that has ended,
  **Left in the folder** lists the Markdown and HTML files it made outside every corpus, with
  **Keep in kb** (`POST /api/terms/files/keep`, runner op `fs_doc`; a runner from before it
  answers `terminal-runner-too-old`). The copy is the document itself, below `kept/` in the
  files corpus, so it is read and searched like any other; it is not in the list above.
- **Not in everyday results.** The files corpus is left out of `scope=all`
  search and the context pack unless `[terminal.files] federated = true` or the
  search asks for it, by the name of the kb (`kb=`) or by its kind
  (`holds=files`); `scope=one` on that kb is unchanged. The Search page asks for
  the kind, so it finds stored files; other fleet-wide queries do not.
- **Extra browse roots.** With `[terminal.files] browse_roots` set, All
  files of the project has a button for each in its menu More, beside the project folder
  (by basename; the browser never sees a host path). An extra root is download-only
  (no Keep, no Put on the prompt). The runner refuses `.env` files, key material and
  `objects` below a `.git` directory on every root except the upload area with a
  typed `denied` answer; the exact list is in
  [configuration.md](configuration.md#terminalfiles), which also says why a
  root whose real path is inside `.ssh` or `.git` is refused when it is opened. A runner that
  predates the key answers a browse request with 501 `runner-too-old`.
- **Send a file from the phone.** The capture sheet, the empty `/send-file`
  page and the Terminals hub header (compact variant) have an **Upload a file** entry, shown only to a terminal-admitted caller:
  a multi-file picker with no `accept`. The picked files are handed in memory to
  `/send-file`, a SPA-only confirm page (no server route): names and sizes, a
  destination terminal picker (open terminals only), Upload. The files are then
  written on that terminal's prompt, never entered, and the page says so and links to
  it (**Open the terminal**). **Send path to a terminal** writes one path on the
  prompt of another one. Uploads use
  the existing `POST /api/terms/{id}/files` (32 MiB cap, typed refusals, intent
  header; `index=false`). The hand-off is in memory only, so
  a reload is expected to lose it and show the empty page (not exercised in a
  real browser). A non-text file shared from the OS share sheet takes a
  different door, described under "Share target files" below; this picker stays
  the in-app way.
- **Keep in kb** (on an open file of the project folder) copies it into the files corpus,
  and asks once first. It is metadata-only unless "Make its text searchable in kb" is ticked
  in the question (remembered per browser, `kb.term.files.keepIndex`, default off); then the
  text is HTML-escaped and secrets-scrubbed first. A refusal (not configured, too large,
  changed mid-read, quota) is said in a notice. Kept, the button is the way to **Page in
  kb**. A kept original is read back only through the terminal's own read gate,
  always as an attachment.
- Containment is the kernel's: the runner opens every path with `openat2` beneath
  the recorded launch directory (or the upload area), never follows a symlink, and
  refuses where `openat2` is unavailable.

#### What an open file shows

The layer has the same size and its buttons the same place for every file.

- **Text** is found by the bytes, not by the name: `.conf`, `.service`, `.env.example`, a
  `Dockerfile` or a file without an ending open like any other. Line numbers, **Wrap
  lines** (remembered in the browser) and **Copy**. Of a text over 512 KiB the start is
  read and shown, and a line says so. UTF-8, UTF-16 with its mark, and the old encoding
  of Windows are read; a broken letter in a UTF-8 file spoils only itself.
- **Colours** follow the theme, with the same roles as kb-code, for C, C++, C#, CSS, diffs,
  Dockerfiles, Go, HTML, INI and systemd units, Java, JavaScript, JSON, Kotlin, Lua, nginx,
  Python, Ruby, Rust, shell, SQL, TOML, TypeScript, XML and YAML. The language comes from the
  name, for a file without an ending from its `#!` line, and a `.conf` is read to see which
  of three kinds it is. The parsers are loaded with the first text; without them the text
  stands in one colour. So does a line of more than 5000 characters (JSON, JavaScript,
  CSS and HTML aside), and a file that takes more than three seconds of work to read.
- **Markdown and SVG** are drawn, the SVG as an image. A **picture** is shown whole.
- **A web page** has **Page** and **Source**. The page is drawn so that a file from a
  folder can do nothing: a frame with an empty `sandbox` (no scripts, no forms, no windows,
  an origin of its own, so nothing of kb is in its reach), a policy as the first thing in
  the document that loads nothing from outside the file, and every link, `<base>`,
  `<template>` and self-made move taken out first. A line says that scripts and links are
  off. So a page that needs scripts, or pictures that lie beside it, looks poorer than in
  a browser. One over 4 MiB is shown as source. To read a page with all it can do, let the
  agent put it into kb (`kb desk`).
- **A PDF** has a button that opens it in the browser's own viewer, in a new tab, where
  the browser has one. The address has the type of a PDF and no other.
- **Anything else** says what it is, a ZIP archive for example, and offers the download.
- The runner's refusals stay: a key or an `.env` file is not read, and the layer says so.

#### Share target files

The web app manifest's `share_target` accepts any file type (`*/*`, after the
text entries). The share sheet POSTs a multipart form to `/capture`, a browser
navigation, so it cannot carry the terminal intent header. The handler sorts the
request by its file names:

- Every file resolves in the kb's extension map, or there is no file (a link or
  text share): the old quick-capture path, unchanged (`303` to
  `/?captured=...`, the same `415` rules).
- Any file the kb cannot index (an image, a pdf, anything else) makes the whole
  batch a **file share**. Nothing goes to the capture corpus and the title, url
  and text fields are ignored.

A file share runs the terminal gate without its intent step: the tier must be
on, the `Origin` must be present and exactly the parent or same-host origin (a
cross-site form carries a foreign Origin and is refused; an absent Origin fails
closed), and token callers are refused as on every terminal route. There is no
loopback bypass. Admitted and with `[terminal.files]` set, each file goes
through the same spool and keep step as an upload (term id `share`, no content
indexing, the 32 MiB per-file cap, the corpus quota and the magic-byte sniff in
the file store) and the answer is a `303` to `/send-file?shared=ok&n=<count>`
plus one `k=<artifact id>` per stored file. Anything else writes nothing and
redirects to `/send-file?shared=refused&reason=<code>` with one of
`not-admitted` (tier off, Origin missing or foreign, token caller),
`not-configured`, `too-large`, `quota` or `failed`. A disabled tier redirects
instead of answering a bodiless 404, because a navigation must land somewhere;
the page then says only that terminal file transfer is not available. Only ids
and codes ride the URL: a file name, path or content never appears in a URL, a
log line or an event, and nothing is fetched.

Two edges are worth knowing. A file over 32 MiB is skipped, not fatal: every
other file in the batch is kept, and when at least one lands the redirect adds
`of=<files shared, skipped ones included>` and `skipped=too-large` so the page
says "Kept N of M shared files" plus that the oversize ones were skipped; only
when nothing at all could be kept does the share answer `too-large` (nothing
written). A request whose body exceeds `[server.capture].max_request_bytes` (64
MiB by default) takes the same `too-large` redirect rather than a raw 413,
whether it declares a `Content-Length` or arrives chunked and is cut off by the
body limit mid-stream (nothing is written, because the share buffers in memory
until the whole form is read). When only some files land for another reason
(the quota stops part-way, or a keep fails), the redirect adds just `of=`.

`/send-file` reads the result once and then drops the parameters from the
address bar, so a reload shows the ordinary empty page. A kept result lists one
row per id ("Kept in kb", names from the kept list; the indexer lags the write,
so a row can first show without a name) with a terminal picker and **Send to
terminal** per row. It goes the way of From kb in the Files tab: the stored original is
read back through the terminal read gate, uploaded into the chosen terminal's
upload area and written on its prompt with no Enter
([Files on the prompt](#files-on-the-prompt)); a link then opens that terminal. With
more than one terminal open you choose which. The page re-reads the kept list a bounded
number of times (at most 8 polls) until each id has a name. A refusal shows one
sentence and no Send button. Whether Android Chrome and Firefox send `Origin`
on a share-target POST, and whether Chrome honours `*/*` in the manifest, are
not verified here: if `Origin` is absent the share fails closed as
`not-admitted`.

### The command catalogue

Per-harness commands, chords and quick replies are one document
(`kb-term-commands/1`: groups of items of kind `command`, `chord` or `reply`),
validated identically in Rust and TypeScript against one shared golden; chord key
names must come from the relay's key allowlist. The daemon ships defaults for
**claude** and **omp** (each shipped command and chord carries provenance, see below); the operator's edits are a small overlay stored by the daemon
(`GET/PUT/DELETE /api/terms/commands`, `If-Match` on writes, 64 KiB), so every
device sees one catalogue. The SPA merges defaults and overlay with the same rule
as the server (a default item is replaced in place; overlay-only items append
after the defaults of their group; a default can be hidden but not reordered).

- **Provenance.** Every shipped command or chord carries exactly one of
  `verified {source, date, ref?}` (`source` is `docs`, `changelog`, `help` or
  `source`; `date` is `YYYY-MM-DD`; `ref` is at most 120 bytes) or `unverified:
  true`; both on one item is refused (`conflicting-provenance`) and `reply` items
  and the operator's own overlay items need neither. A verified row shows no badge
  and a quiet `title` ("Checked against ... on <date>"); an unverified row keeps
  the badge and a "Not checked" title. Editing an overlay item's text, kind or
  chord keys drops its `verified`. The status tee reads only documented
  statusLine fields (`permission_mode` comes from the prompt/turn_end hook input).
  For omp, plan mode reaches the typed status beat as `permission_mode`: omp's
  `mode_changed` event with plan active maps to `plan`, anything else to
  `default`. The plan text is never read.
- **The omp catalogue.** omp ships 4 `kb` commands, 15 `slash` commands (`compact`,
  `shake` and `tree` plus 12 built-ins: `model`, `resume`, `session`, `context`,
  `usage`, `plan`, `todo`, `jobs`, `hub`, `retry`, `new`, `exit`), a `keys` group
  (`esc`, `esc-esc`, `cycle-mode`, `interrupt`), 4 quick replies and 2 words that go
  along. `compact`,
  `shake` and `tree` carry a `docs` provenance; the 12 built-ins and the 4 keys are
  `unverified: true` and show the "Not checked" badge until someone has tried them
  on a live omp. The names were read from the installed omp 18.13.3 source (the
  built-in slash command tables, the settings module and the input controller) and
  from name strings in the 19.4.9 binary; `omp --help` (19.4.11) lists no slash
  command and no key binding, so nothing could be promoted to `help` provenance.
  What the keys do, per that source: `esc` interrupts the current step or closes a
  dialog; `esc-esc` runs omp's `doubleEscapeAction` setting (rewind by default, tree
  or nothing if the setting was changed) and only with an empty editor;
  `cycle-mode` (Shift+Tab) cycles the thinking level; `interrupt` (Ctrl+C) clears
  the editor, and a second press within about half a second flushes the session and
  shuts omp down. `new` and `exit` stay paste entries: they are never run for you.
  `/hub` opens omp's live Agent Hub (subagents, finished ones included), not a
  session hub.
- **Words that go along.** A quick reply whose text starts with a plus (`+in
  parallel`) is not sent by itself. It is a switch behind the other quick replies:
  while it is ticked its words go behind every message and quick reply you send from
  the message field of that terminal, also one that is sent when the agent is done. The
  empty field says which are on. They are left out of commands, file names, answers to a
  question and a message that says them already. Shipped are "in parallel", and for omp
  "orchestrate", a word omp itself knows; add your own in Settings > Terminal commands.
  Which ones are ticked is kept per terminal in the browser. From the palette such a word
  is pasted without its plus.
- **Palette.** On desktop the header's Commands button and the palette shortcut (Alt+K unless you chose another in Settings > Terminal) open a searchable,
  grouped list (a native modal dialog). In a narrow title bar the button folds into the
  More menu as the **Commands** row. The rail has no tab for it.
  An entry with arguments shows an inline form first. **Paste** entries go in as
  ONE flattened line without Enter; **run** entries are one paste request carrying
  Enter, which the server may still refuse (while the bound session is blocked).
  The `/bg` and Left guards (the `backgroundGuard` capability, claude only) still confirm first, except that Left goes at once when
  this browser knows the line may hold text (see the phone guard bullet). The shortcut is a closed set of
  Alt chords that avoid the terminal switcher's Alt+Arrow/Alt+N, Alt+Enter, Alt+digits
  and the readline word keys, plus **Off**; the dialog footer and the button's
  tooltip show the current one, and the harness no longer receives that Meta-key.
- **Phone.** The phone has no header Commands button and no Cmds key. The **Commands**
  row of the More sheet (and a held `/`) opens the Commands sheet: a non-modal panel
  above the key bar, the same list, so opening it never resizes the pane. From Read
  mode the row goes back to the terminal first. A terminal shown as its conversation
  has a **Commands** button under the message field too. An unsent search and unsent
  arguments are there again when the sheet is opened again ([Unsent text](#unsent-text)).
- **Editing.** Settings has a **Terminal** tab (browser-local preferences, below)
  and a **Terminal commands** tab (admitted callers only):
  add, edit and hide items per harness; each change is built from the stored
  overlay, validated, and sent as one `PUT`. An open editor draft lives in
  component state, so a refetch cannot overwrite it. There is no CLI verb and no
  hand-edit path: the file lives in the daemon's state volume and the terminal
  tier refuses token callers (a recorded parity exemption).

### Phone input, keys and the Drive dock

The Drive dock (key bar, Commands sheet, choice bar, composer) is the same as in
[Phone](#phone), with these kbt2 changes:

- **Direct typing** is a browser-local preference that is **on by default** on
  the phone panel (every browser that gets the phone panel; there is no
  user-agent sniffing) with an explicit opt-out. Three surfaces change it: the
  checkbox **Type directly in the terminal on this phone** in Settings > Terminal,
  the key bar's pinned-left **Type directly** key, and a one-shot `?direct=0|1`
  seed that is stripped from the URL after it is read (`?direct=0` opts out,
  `?direct=1` clears an opt-out). It lives in localStorage (`kb.term.phoneDirect`):
  an absent key is on and a stored `0` is off (a legacy `1` still reads as on); a
  missing or throwing storage reads as on. A mounted phone terminal follows a
  change without a reload. When on, the phone types into a proxy element whose
  input goes out as ordinary WebSocket input frames under the same gate and
  ordered path as desktop typing; xterm's own stdin stays disabled, typed bytes
  are never stored, the cursor cell is kept inside the visible band by
  cursor-follow (a manual pan, scroll or pinch suspends it for 2 s), and the key
  bar sends raw bytes over the same WebSocket. `?inputdebug=1` adds a debug strip.
  While direct typing is on, the dock shows a one-time notice (remembered in
  localStorage as `kb.term.phoneDirectHint`) saying typing goes straight into the
  terminal and naming the keyboard key. It is a toast above the dock, not a row:
  it takes no room and no tap, and goes after four seconds or on the first key or tap.
- **Keyboard suggestions** (Settings > Terminal, browser-local, stored as
  `kb.term.phoneSuggest`, default **On**) is a second choice for direct typing.
  Android keyboards show a suggestion bar and autocorrect while you type, which
  makes no sense for a terminal, and a page cannot hide that bar with the usual
  hints. **Off** turns the hidden typing element into a nameless password-type
  input, the web counterpart of the no-suggestions input type native terminal
  apps use, so the bar and autocorrect are not offered. The price: no swipe
  typing and no voice typing in the terminal (the message composer keeps both).
  It applies on **Android only**: on an iPhone or iPad the select is disabled,
  because a password field is expected to show the password AutoFill bar there
  (not verified on hardware), and a stored Off is ignored everywhere but Android,
  including an Android browser in desktop-site mode, which reports no Android. Whether a given keyboard really
  hides the bar is checked by hand on a phone. Typed text is still never stored.
- **A suggestion replaces the word.** The word being typed stays in the hidden element until Enter, a key that
  moves the cursor, a key of the bar, a paste or a message sent beside it. So a keyboard that offers another
  word, or an accented letter for a plain one, takes the old one away: kb sends the deletes and the new text.
  With suggestions off nothing stays there. It is held in memory only.
- **Long message sheet.** While direct typing is effective (on, with a live
  input path, in Watch) the inline composer is not mounted; the key bar's **Long**
  button opens the same composer in an overlay above the dock instead, keeping the
  draft, the quick replies, attach and the REST paste rules. It closes with its
  Close button, a tap outside, Escape, the platform close request or a successful
  send (attaching a picture does not close it, so a caption can follow), and the draft
  survives a close. Its height follows the room above the dock, so the soft keyboard
  in a short landscape view cannot push it off screen, and the daemon-news status pill
  stays hidden while it is open. With direct typing off (or on but without
  a live input path) the dock is the inline composer and the REST key bar, exactly
  as before. When the preference is on but there is no live input path (Read mode,
  a dropped connection), the **Type directly** key is dimmed and not pressed (paused),
  and a reconnect forgets the typed-line mirror, so the `/bg`
  guard does not fire for text typed before the drop.
- **The keyboard comes back.** A tap on the terminal always asks for the soft keyboard, also
  when the input still had the focus without one: after the system's Back button, a link, another tab
  or app. While the keyboard is up a tap leaves it alone. When the page goes out of sight
  the terminal's input and the message field let go of the focus, so no keyboard opens by
  itself on the way back; the draft stays. With a mouse or a trackpad attached they keep
  it. A floating keyboard does not shorten the page, so kb takes it for closed and a tap asks
  for it again.
- **Direct-only keys.** With direct typing on the key bar adds **S-Enter** (new line
  without sending: `ESC [ 13 ; 2 u`, the sequence the desktop panel writes for
  Shift+Enter) and Home, End, PgUp, PgDn and Delete (Home and End follow the
  pane's cursor-keys mode). These are raw WebSocket bytes, not REST key names:
  the relay's key list stays closed. A hardware keyboard also has [the keys that omp
  binds](#keys-an-agent-binds).
- **Paste rule (direct typing on).** A paste is sent as a bracketed paste when the pane
  enabled bracketed paste; otherwise it is flattened to one line (trailing newline
  dropped, interior breaks to a space) with a notice, because a bare line break
  would press Enter.
- **Sticky Ctrl** (direct typing only): one tap arms it for the next key from the
  bar or the soft keyboard, a double tap locks it, another tap releases.
- **Typed `/bg` guard.** Direct typing keeps a mirror of the typed line; a held
  Enter while a confirm is pending keeps the text. The guard is a convention, not
  a boundary: a pasted line or a moved cursor makes the mirror lossy.
- **Key bar order.** Type directly (pinned; with direct typing on, Attach files and Paste beside it), Esc, Ctrl-C (held 600 ms), Left, Down, Up,
  Right, Tab, Shift+Tab, Backspace, `/` (held for the Commands sheet), Ctrl-D (held
  600 ms) and Ctrl-U, then Enter (pinned). Names come from a closed vocabulary shared
  with the server's key allowlist.
- **Hub and files on a phone.** See above: one-column hub, Files in the sheet with
  Keep in kb.

### Settings > Terminal

Settings has a **Terminal** tab for a terminal-admitted caller. It holds
**Open agents as** (Terminal or Conversation, see
[Conversation first](#conversation-first)) and the two
browser-local preferences described above: the phone direct-typing checkbox
(default on, with the caption "On by default. Browser-local. ...") and the
**Notify me when another terminal needs me** switch (default off; it asks the
browser for permission from the click and stores the choice only when granted), with
**A notification says** under it (see
[When you are in no kb window](#when-you-are-in-no-kb-window)).
It also holds a **Command palette shortcut (this browser)** select (Alt+K by default,
a short list of other safe Alt chords, or Off) and a **List of terminals shortcut
(this browser)** select (Alt+J by default, the same list; neither offers the key of the other), and the switch **Alt+Left and Alt+Right change
terminal** (on by default, see [Alt with the side arrows](#alt-with-the-side-arrows)). None of these is sent to the daemon.
Below them are the [push messages](#push-messages) and the [quiet hours](#quiet-hours),
which the daemon keeps.

## Security model

- **Disabled is invisible.** `[terminal] enabled = false` (the default) makes every
  `/api/terms` route, including a malformed request, a bodiless 404.
- **The gate runs in the handler**, not in middleware, because a WebSocket
  upgrade is a GET that the origin allowlist does not police and the loopback
  bypass would admit every agent on the machine. In order: enabled; id shape
  (`^[a-z0-9]{1,32}$`); exact `Origin` (on a POST and the WebSocket upgrade an absent Origin
  fails closed; only the configured parent origin or an origin whose scheme and
  host equal the request's are accepted; artifact-subdomain origins never are,
  even on GETs); the `X-Kb-Intent: terminal` header on every mutation (POST, PUT, PATCH, DELETE), with one exception, the Web Share Target file POST, which cannot carry a header and needs an exact, present Origin instead; then the
  caller class. Every GET (list, read, history, grid, media) takes one shared
  rule instead, because a same-origin `fetch()` GET sends no `Origin`: the
  intent header is required, an `Origin` must be exact when present, a present
  `Sec-Fetch-Site` must be `same-origin` or `none`, and token callers are
  refused.
- **Loopback does not bypass.** Admission by the bearer gate is necessary, never
  sufficient.
- **The guest operator API is a separate gate.** `/api/guest*` (widening calls:
  resume, promote, restore) is checked by `guest_gate`, built on this gate's
  tier-neutral verdicts but with its own intent header, `X-Kb-Intent: guest`, its
  own `[guest] refuse_token_callers` and no dependence on `[terminal]`. A
  terminal intent does not pass it, and a guest intent does not pass this gate.
- **Token callers are refused by default.** `[terminal] refuse_token_callers`
  (default `true`) refuses bearer, registry and legacy-token identities on these
  routes; the SPA's own identity passes. See the proxy caveat in
  [configuration.md](configuration.md#terminal).
- **A caller with no credential that is not on loopback is always refused.**
  Only `KB_ALLOW_NO_AUTH=1` lets such a caller reach `/api` at all. In that
  setup the terminal needs the identity header from a trusted proxy.
- **A WebSocket needs a single-use ticket**: minted by an authenticated POST,
  returned only in the response body, bound to the terminal and the caller,
  valid for `ticket_ttl_secs` (30 by default), consumed at the upgrade, never
  logged, and gone after a restart. At most 48 terminal sockets are open at once in
  the whole daemon, enough for several browser windows that each keep a few hidden
  terminals connected; one more is refused with 503 and keeps its ticket. An idle
  socket costs the daemon well under 1 MiB. A stalled one can hold about 4 MiB of
  terminal output (the slow link rule under
  [Seed, late join, resume](#seed-late-join-resume)), so the worst case with all 48
  stalled at once is about 200 MiB.
  The SPA may mint a ticket a moment early: when the operator presses a control
  that opens another terminal (a hub row, also with a finger, a mark or row of the
  terminals column, a row of the header switcher, the hover preview, an Alt chord, `[` `]`
  `n` `N`; a touch press on a header-switcher row mints nothing, its tap does) and this
  tab does not hold that terminal already, it starts the same mint POST so the next
  panel's first connect need not wait for it (not for a terminal that opens as its
  [conversation](#conversation-first)). A page load at a terminal's own address asks for
  the ticket of that terminal in the same way, before its first drawing. A finger that only
  scrolls the Terminals page may leave one ticket unused. It connects nothing: also for a
  terminal this tab holds without a connection it only asks for the ticket. That ticket is held in memory
  (one per terminal, at most 8), handed out at most once and only while it has
  at least 10 s of its lifetime left (half its lifetime when `ticket_ttl_secs` is
  under 20); otherwise it is discarded and the panel mints its own. A terminal
  that is opening asks the same way while its webfonts load; there a refusal is
  final and is not asked for twice, and any other failure mints again at once. It
  changes nothing in the rules above: one ticket, one upgrade, same gate.
  The mint asks the runner whether that one terminal exists (the `exists` op looks at
  its socket and starts no process), so a terminal that ended is refused there with
  404 and the panel shows "ended". A runner that predates the op is asked for its
  whole list instead.
- **Honest limit:** the `Origin` header and the intent header are forgeable by a
  non-browser local client. This is a convention gate that stops a cross-origin
  page and an agent that was never told to type; it is not a hard boundary
  against a local process that sets headers. The deployment assumption is one
  machine, one operator.
- **Push messages leave the host**, for the devices the operator registered and
  only then: see [Push messages](#push-messages) for what they say.
- **`POST /api/tell` is not of this tier.** An agent's token may send the operator one
  line through it ([An agent tells you something](#an-agent-tells-you-something)), and
  can do nothing else with it: it types into no terminal and reads none.
- **`POST /api/groups/join` and `/new` are not of this tier either.** An agent's token
  may give its own terminal a place in the list of terminals, once and only while it has
  none. The route decides who did it, never a field of the request: what these two write
  is marked as a command's, and moving, renaming and closing are the page's alone. This
  stops mistakes. It is no wall between programs on the same machine.
- **Terminal bytes are not scrubbed**, so they and the pictures never leave this
  gate. `/api/sessions/presence` and `/api/sessions/{id}/live` stay loopback-only.
- **Restarts:** a config edit restarts the daemon in process and closes every
  terminal relay with WebSocket code 1012; the holders, tap and runner are
  untouched and the panel reconnects with a fresh ticket.
- **Sockets:** `runner.sock` is mode 0600 and rejects a peer with another uid;
  the tap socket is created 0600; the per-session holder sockets sit under a
  0700 directory and are invisible to the container.
- **No unvalidated client string reaches an argv:** key names are a closed
  vocabulary, media keys are 64 lowercase hex characters, ids are plain tokens,
  and the harness argv comes only from the profile table.
  A handoff launch keeps this property: the only caller-supplied values in its
  argv are the validated plain-token session id, the closed harness name and the
  validated absolute cwd; the argv is otherwise fixed tokens, `FORBIDDEN_ARGV`
  still applies, and the launch is still SPA-only behind the operator-intent
  gate (no kb verb launches terminals).
- **Not exposed publicly:** there is no `/api/terms` rule in the public-mirror
  allowlist (`docs/public-mirror/allowlist.txt`) and none may be added.

## Desktop panel

The panel mounts on the terminal's own page, `/terminals/:id` (see [One page per
terminal](#one-page-per-terminal)); the session page only has a
link to it. The panel's own Close disconnects (it never kills the session; End is
the separate confirmed kill); switching to another terminal or page does not (see
**Kept terminals** under [Seed, late join, resume](#seed-late-join-resume)). On a phone, Hide panel, Back and a swipe
leave the terminal open too. The sizing and fit rules below describe the pane.

- **Sizing.** What changes the grid is listed under "When the grid is taken"
  below. Whatever grid the terminal has, the panel fits the **font** to its
  box: the largest whole font size (9 to 20 px inline, and never capped below
  the terminal's text size, so a fitted grid shows that size) at which the whole
  grid fits the host on both axes, using the cell size measured from the loaded
  webfont (a hidden probe, not a constant ratio), then verifies against the
  rendered screen and steps down. The host is a bounded box painted in the
  terminal's own background: at most 60 rem, and at most what is left of the window
  below the app bar once the page padding and the panel's own chrome are reserved,
  so a panel scrolled to the top of its scroller never runs below the fold.
  The width the grid may take is the host's width minus the gutter of xterm's
  own vertical scrollbar (the width of the scrollbar it rendered; zero for a
  terminal that keeps no scrollback). xterm's box is widened by the same amount
  (`--kb-term-gutter` on the host), so the scrollbar stands beside the last
  column and never covers text. At the font floor a grid that fits the host
  but cannot spare the gutter is not Cropped.
  The terminal page pins its column and hands the view what is left; a panel
  that stands in a scrolling page
  reserves 4 x `--pad-3` below the app bar for its chrome (62 px measured:
  scroll margin, borders, padding, the one 28 px bar row, the gap and 8 px of
  air). The panel has no bottom padding.
  Below the font floor the cropped axis scrolls and the fit is marked "Cropped"
  (see Readouts and the Fit icon's mismatch mark below). The
  page itself is checked not to scroll sideways at 1024 px and wider. Every change of the box refits the font
  (a window resize after a 100 ms debounce), whether or not the grid then follows it; a closed `<details>` (zero width) is never fitted, and
  opening it refits.
  - **A new grid or box is planned from scratch.** The no-ratchet rule (a font at
    which the rendered screen already fits is kept, so repeated refits of the same
    grid in the same box never shrink it) applies only to a refit of the same grid
    in the same box. A grid change or a window resize recomputes the font the way a
    fresh load would, and "Cropped" is set only when the floor font cannot hold
    the grid. Because xterm paints after the call, every fit is followed by
    verification passes about 60 ms later, repeated while the font still changes
    (at most four), so the last result is read from a settled screen and a screen
    that was still the old grid can no longer shrink the font or leave a stale
    "Cropped".
  - **Which passes are skipped.** A pass forces layout several times, so one
    that could decide nothing new is left out, by one rule: a pass is remembered
    as "nothing to do for these inputs" only when it converged (it left
    everything it reads exactly as it found it, and that could be told at both
    ends) and its font was verified against a screen that answered it. While
    the inputs stay as such a pass left them, the next refit or verification is
    only a comparison. Any other pass is never remembered: the step after it
    runs, so a result read before the paint cannot be frozen.
  - **The grid is measured by its box.** The fit compares the rendered screen's
    own box with the host, never its scroll extent: xterm keeps its helper
    textarea inside the screen at the last synced cursor row, so after another
    client shrinks the grid with the cursor on the last row the extent reaches
    below the smaller screen. The screen is also clipped to its box in CSS, so
    that textarea cannot widen the host's scroll area either. The box read is
    the size xterm asked for (the pixel size it writes to the screen's inline
    style together with the font), not the box layout shows at that instant;
    and `.xterm-screen` takes no transition, because the reduced-motion floor's
    0.01 ms transition would otherwise delay its laid-out size by a frame.
  - **In view.** Opening the panel (a launch from the hub, Go on, or a row's Open)
    scrolls its bar to just under the app bar, once per mount, and Fit to window
    does the same (instantly) right before it measures, so the grid it fills is the
    grid that is on screen. Nothing scrolls on a re-render or a stream event;
    reduced motion turns the open animation off.
- **A page load at `/terminals/<id>`** asks before its first drawing, side by side,
  for the page's code, the terminals list and the code of the view that opens first
  (`openLink.ts`), so none of them waits for another. Where that view is the terminal, the
  ticket of its first connection is asked for as well, and the panel spends that one. No
  socket opens before the page decides. No ticket is minted there where agents open as
  their [conversation](#conversation-first), and none for the terminal beside. A terminal
  that is gone answers 404 and nothing is kept. Safe mode leaves all of it out.
- **The first open from the Terminals page** finds its code there: once that page is idle
  it loads the code of a terminal's own page and of the panel, and the fonts
  (`prefetchPanel.ts`, `termCode.ts`), also when no terminal is opened afterwards.
- **Fonts.** The stream opens after the webfonts load, every face under the same
  single 1500 ms bound; a face that arrives later makes the panel re-measure and
  refit. The stack is JetBrains Mono (real 400, 700, 400 italic and 700 italic
  latin faces), then **KB Terminal Symbols**, then system symbol faces before the
  generic family. KB Terminal Symbols is two woff2 files with disjoint ranges, each
  declared normal and italic across weights 100 to 900: box drawing and block
  elements (U+2500-259F, taken from JetBrains Mono) and powerline (U+E0A0-E0A3 and
  U+E0B0-E0D7, from the Nerd Fonts symbols font, rescaled to a 0.6 em advance).
  Braille (U+2800-28FF) is not shipped: no source covers it, so it stays on system
  fonts. Every face has the same 0.6 em advance, so the cell metrics did not
  change (a build gate checks it). Side effect: any monospace text at weight 700
  elsewhere in the SPA now uses the real bold face. See
  [Terminal font assets](#terminal-font-assets).
- **Text size.** The size the grid is planned at: one number for this browser,
  whole pixels, 9 to 24, 14 by default (`kb-term-font`; the default is kept
  as no stored key; never sent to the daemon). The title bar's **Smaller
  text** and **Larger text** icons and their More rows step it, and **Default
  text size** goes back to 14. A step is your own click: the readout moves at
  once and ONE take goes out 250 ms after the last click, planned at the size
  stepped to, with the Fit click's rules (it asks where Fit asks: "Change the
  terminal's text size?"). The size is stored only once that take was accepted
  or none was needed; refused or failed, the readout goes back. A size changed
  in another tab moves the readout only and takes nothing. Of two terminals
  side by side the other one follows a step once it is accepted, with one take
  of its own by the rules of following below: there is one size, and both bars
  say it. The steps are
  disabled while the stream is not live, on the phone panel and while the
  Conversation reader covers the window.
- **Fit to window.** A toolbar icon (and a More row). It plans the grid for the
  host at the terminal's text size (above),
  clamps to the daemon's bounds (20 to 500 columns, 5 to 200 rows) and posts the
  existing `take-size` with the viewer id from the `hello` frame. The plan is
  exact: it uses the cell xterm really renders at that font, in whole device
  pixels and with xterm's own rounding, not the fractional cell of the font
  probe (with the DOM renderer, whose cell width is fractional, it plans from
  the predicted cell). The columns are planned for the host width minus the
  scrollbar gutter, like the font. So after a Fit the terminal shows its text
  size, less than one cell is left under the last row, and beside the last
  column the room is that gutter (14 px measured) plus less than one cell. The
  font fit plans with the same exact cell. The host carries
  `data-kb-term-slack="<right>x<bottom>"` (the host's box minus the screen's on
  each axis, so the right number includes the gutter;
  negative on a cropped axis) beside `data-kb-term-fit`.
  - **The mismatch mark.** A grid somebody else chose may not match this
    window. The Fit icon says so, from the last SETTLED fit only (so it does not
    blink through the passes of a refit): **cropped** when the fit is cropped on
    either axis or the slack is negative, **unused** when at least 3 cell
    heights are left under the last row or at least 10 cell widths beside the
    last column. While mismatched the icon carries a warn-tone dot
    (`data-attn="mismatch"`), its tooltip reads "Fit to window: the grid leaves
    room unused in this window" or "Fit to window: the grid is larger than this
    window", its accessible description gives the same reason, the More menu's
    Fit row carries it too, and the icon does not fold with the first tier (a
    very narrow bar folds it in the second tier, and More's Fit row then
    carries the dot and the reason).
  - **When there is no mark.** While the stream is not live, for an ended
    terminal, while a grid request is in flight and for 800 ms after it (the
    resize reaches the stream after the request's answer), and when the settled
    measure is of a grid that has since changed (the next settle decides).
- **When the grid is taken.** The desktop panel sends `take-size` for these
  causes, each of them this window's own:
  - a click: **Fit to window**, or a **text-size step** (the two that may ask);
  - the reader **entering or leaving full screen** in this window, once the host box has settled: the same Fit
    runs by itself for the new box;
  - the reader switching **Hide bar** on or off in full screen: one Fit, by the same rules. The hidden bar
    coming over the text and going again changes no box, so it takes nothing;
  - **once, after launching the terminal from this window**: the page was
    reached by the launch itself (router state `launched` for this terminal
    id, which the page hands the panel as `fitOnOpen`), and the terminal's row
    says it started within the last 120 s. The Fit fires once, when the stream
    is live for the first time on this mount; a row that is not listed yet is
    waited for while that first live period lasts. A row with no start time,
    or an older one (the router's state outlives a reload), is fitted like any
    terminal that is opened (below);
  - **the grid following the window**, only while the web owns the grid or
    nobody does:
    - the window being resized: acted on once the host box has been the same
      for 250 ms after the last resize event, so a drag sends one take at its
      end and none during;
    - the reader opening, closing, shrinking or expanding the right rail, or
      changing the size of the terminals column: once the box
      has moved and then held still for two frames. While its edge is dragged
      nothing is sent; the end of the drag is one such change. In full screen the side
      panels are not a cause. Side panels that shrink or come back by themselves
      ([Room for the terminal](#room-for-the-terminal)) are part of the resize or
      the text-size step that caused it: one take when the box is at rest, after
      the step's own;
    - the Conversation reader giving the window back (its switch or its Close),
      for its own terminal, in full screen too;
    - a second terminal being opened beside this one, closed, or swapped with
      it at another width, and the divider between them: once per terminal,
      when its box has changed and holds still (a drag of the divider sends
      nothing until it ends, a run of arrow keys one take after the last). A
      terminal that ends by itself beside this one is not a gesture, and one
      that takes the other pane's place moves nothing here;
    - a text-size step in the terminal beside this one, once it was accepted;
    - once when a terminal is opened or switched to in this window, the first
      time its stream is live; not on a reconnect of the same mount.

  Following is silent: it says nothing in the status line, whatever comes of
  it. Only the takes the reader asked for speak there (a Fit click, a
  text-size step, full screen, a launch): "Grid set to 201x48.", or "Took the
  grid from the local attach; it now watches (201x48)." Following never takes
  a grid from a local attach or from
  another kind of owner and says nothing about leaving it, and it sends nothing
  when the size is already right. **A following take is sure whose grid it
  takes.** An owner can change with no sign in this window (the web released
  and a local attach took the same size: no resize, no row that disagrees), so
  when following would really send a take, and only then, the panel first reads
  the terminal list again and decides on the owner of that row: one read per
  gesture, shared with a read already in flight, and none when the list was
  read after the gesture. The box is measured again after the read. If the read
  fails, does not answer within 3 s, or brings a row that cannot vouch for the
  live grid (its size is another, or the terminal did not answer that read: its
  row is stale, or shows for that one read what it said before), nothing is sent
  and nothing is said, even where this window's own take set that grid. A later
  read that is clear sends nothing by itself: the Fit icon marks the mismatch and
  the next gesture decides again. A panel gesture that moves nothing never
  cancels a fit that was already due. There
  is no polling: no gesture, no read. A click, a text-size step, full screen and
  a launch do not read first; they keep their own rules. It never runs on the phone panel, while the
  stream is not live, while the Conversation reader covers the window, or while
  the browser tab is hidden (a background tab takes nothing, and nothing is
  made up for when it is shown again), nor for a terminal that another one of the page
  covers in full screen: that one is looked at when it is seen again, and takes
  the grid once when its box is another one by then. It follows causes, never "the box
  changed": the window's own `resize` event and the reader's layout gestures
  are the only two, so a banner, the find bar or the status chip moving the
  view takes nothing.

  The takes the reader asked for by full screen or a launch outrank a local
  attach and never open the confirmation: a grid owned by another
  class of owner is left alone, and the status line says who owns it and
  that Fit to window takes it. They never raise a toast, and they skip a take
  whose size equals the grid the session has. That grid is the last ACCEPTED
  take until the stream reports it (the stream follows a take only after its
  answer) and the stream's grid from then on, so leaving full screen quickly
  after entering still sends the take for the small window. **Closing the
  only terminal from full screen is a leave** (with a second one on the page, full
  screen stays and that one covers the window): Close exits full screen, the leaving fit
  measures the settled inline box and sends its take, and only then the panel
  closes (about 200 to 700 ms after the click; it waits for the take to be
  sent, not for its answer), so the terminal is never left with the
  full-screen grid. If a take is still in flight, the leaving take follows its
  answer. Close is immediate, and sends nothing, when the panel is not in full
  screen and when the automatic take is not allowed (the stream is not live,
  the phone panel, another class of owner). An unmount that is not a Close
  (navigating away, switching terminals, crossing the phone breakpoint) cannot
  measure the inline box and sends nothing: the grid then stays at the
  full-screen size, and the Fit icon marks the mismatch when the terminal is
  opened again. Focusing a terminal never takes the grid, and a reconnect does
  not. Two windows that show one terminal never fight: every cause above is
  the window's own gesture or first live, and a grid that another window set
  reaches this one as a stream resize, which is not a cause. The phone panel
  has no automatic take at all.
- **Release grid.** Shown while the web owns the grid (owner `kb-term`, the one
  name every web client shares). It posts `release-size` with an empty body.
- **The shared take rule.** The desktop clicks (Fit to window, a text-size
  step) and the phone's "Fit to phone"
  use one helper. The web outranks a local `kb-term attach`, and between two web
  clients the latest take wins, so there is no confirmation when the grid
  is free, owned by the web or owned by a local attach (`local:<pid>`). A
  confirmation is kept only for an owner of any other class and, for the desktop
  clicks, for a grid whose owner is not known (the row has another size than the
  live grid, or is stale). A refusal (409
  `grid-owned`) shows the runner's own sentence.
- **Status line.** Outcomes (took the grid, released it, a refusal, a network
  error) go to an `aria-live="polite"` sentence inside the panel, so they survive a
  full-screen panel; a failed click also raises a toast. The sentence is a chip
  over the view's top-right corner, not a row: it clears 8 s after the last
  sentence, and the view's box never changes when one appears or goes (a row
  would shrink the view right after a Fit had sized the grid for it). The
  live region itself (`kb-term-status`) is a zero-height anchor whose `title`
  is the full sentence; the visible chip is its child and wraps to at most
  three lines inside the pane. The chip lies above everything the pane holds,
  the Conversation view included (the pane isolates its stacking), and under
  the bar's menus and dialogs. It starts below the Conversation view's own bar,
  so it never covers that bar's controls, and moves to the left corner while the Icon
  guide is open. Its border is the stronger rule token. The
  conversation hint is said through the same chip.
- **Readouts.** The grid, the font, the input target and the Cropped mark are
  not on show in the bar: the bar renders them hidden (they stay in the DOM
  under their own test ids), and the reader gets them from the More menu's
  **Readouts** row, one disabled line in the mono face:
  `typing · 201x48 · web · font 14px`. The parts are the input target
  ("typing" or "click to type"), the grid with its owner (`· web`,
  `· local attach`, `· free` or `· <other owner>`) and `font Npx`; a part that
  is not known yet is left out. The line never says "this window": the relay is
  shared by every web client and cannot tell windows apart. When the grid is
  cropped the line ends with "cropped" (`... · font 9px · cropped`); that is
  where a desktop reader sees the Cropped mark, beside the Fit icon's dot. The
  hidden readouts keep their own mark too (`kb-term-cropped`, its tooltip
  reading "The grid is larger than the panel at the smallest font: scroll the
  panel"), the host scrolls on the cropped axis, and `data-kb-term-slack` is
  negative there.
  The owner comes from the terminal list row; the runner's own answer to this
  panel's take or release names the owner immediately, and any later change of
  the row's owner replaces that answer. A list row describes the grid it was read
  at: while its size differs from the stream's live grid (another tab or a local
  attach changed the grid and the list has not caught up), or while the row is
  stale, the grid readout shows
  the size alone, never a stale `· free`. Each grid-change frame the open panel sees
  invalidates the list once, debounced (about 300 ms), and the list is refetched
  once when the tab becomes visible again (only if the row is older than its
  15 s freshness). Nothing polls.
- **Theme.** Colors come from the Profile palette when it names one and otherwise
  from the tokens of the theme the terminal wears ([Terminal colours](#terminal-colours));
  selection, inactive selection and the cursor accent always come from tokens, and
  the theme is re-read when the SPA theme or the terminal's own choice changes.
  The inactive selection is also how a Find hit shows, since the focus is in the
  Find box: it is the accent's hue at about 3:1 on the terminal's background,
  and selected text has one colour, at 4.5:1 or better on it, in every theme.
- **Full screen.** The bar's "Full screen" button (and "Exit full screen" in
  its place while on), its row of More or **Shift+F11** makes the terminal fill the
  screen; the title bar becomes the [slim bar](#the-slim-bar-of-full-screen), and the status line
  stays inside the panel, so outcomes remain visible.
  - **It belongs to the page**, not to one view of it. It ends with its button,
    row or key, with the browser's own exit (Esc held), with Open beside, when
    the last terminal is closed, and when you leave the terminal pages.
    Everything else keeps it: the conversation in the terminal's place and back,
    the reader, a dialog, another terminal, the other pane, closing one of two, a
    restart, a terminal that ends (its card has an "Exit full screen" button, and no bar to hide). A
    reload does not keep it, and opening the reader never starts it.
  - <a id="the-slim-bar-of-full-screen"></a>**The slim bar.** In full screen the title bar is 26 px in all: its
    24 px buttons and one px above and below, with no padding around it, so the grid gains the room. On the left
    stand only the state, the name and the context percentage. The harness, the folder, the program's title,
    the model and the other chips, the caption and the binding are the name's tooltip and its accessible
    description (the harness's word carries them where the terminal has no name). While the agent waits, the state's
    pill is filled and says "needs you". On the right stand **Conversation**, the **Terminals** switcher,
    **Find**, **More** and **Exit**, an icon and the word (accessible name "Exit full screen", its key in the
    tooltip). The switcher's number is there how many terminals wait for you, this one included, and it has none while none does.
    Everything else is a row of More: Fit to window, Release grid, the text sizes, Commands, Expand output,
    Change model, Close and End. Fit with a grid that does not match the window puts its dot on More, as in a
    narrow bar. Where even this does not fit, Find folds, then the name gives, then Conversation and
    the switcher fold; More and Exit never do. The bar is the same over the conversation in the terminal's
    place. The verbs that stay are the ones with a `full` place in `moreVerbs.ts`.
  - **Hide bar** is a row of More in full screen, off at first and remembered in this browser. With it on the
    terminal has the bar's room too, and the bar comes **over** the text: when the pointer reaches the window's
    top edge, when the keyboard goes to it (F6), and while Find or a menu of it is open. It goes 350 ms after the
    last of these ends (1.2 s when the pointer left the window), with a short slide, or none under reduced
    motion. Nothing under it moves and the grid is not touched; only switching the setting takes the grid, once.
    A strip of 4 px along the edge takes the pointer's events there, so a program that uses the mouse does not get the
    ones meant for the bar; a pointer that comes to the edge with a button down is selecting or dragging, and
    opens nothing, and does not keep a bar that is about to go. While the bar is away a small notice at the top says that the agent waits or that the
    connection is lost, and entering full screen begins with a hint, for 6 s, that says how to get the bar and
    how to leave. The dot of a grid that does not match is on More, so it shows when the bar does.
  - **What covers the window** is the active pane, by CSS (`data-kb-cover`, above
    the page, the whole dynamic viewport, with safe-area padding). A panel
    outside the terminal page (a session's page) covers it itself, and its full
    screen ends with it.
  - <a id="full-screen-with-the-panels"></a>**Full screen with the panels** is a second one, of the whole page: the row under
    Full screen in More, or **Ctrl+Shift+F11**. The browser's tabs and address bar go; the terminals list, the side
    panels and the title bar stay as they are, and the grid follows the window as it does for any new size of it. It is
    the browser's own full screen or nothing, so the row is there only in a browser where Esc can stay with the
    terminal (below); in any other one the key goes to the program. Full screen (Shift+F11) works in it too: the terminal
    covers the page, and leaving that brings the panels back. It ends with its row ("Exit full screen") or its
    key, with the browser's own exit, when the last terminal is closed, and when you leave the terminal pages.
  - **The browser's own full screen** comes on top only where Esc can stay with the terminal. It shows the whole
    page full screen with navigation UI hidden, so messages and dialogs are on screen too, and the browser's tabs
    and address bar do not come back when the pointer reaches the edge of the screen, as they do in Firefox's
    own F11. A browser with the Keyboard Lock API (Chromium) is asked for it with
    `navigator.keyboard.lock(["Escape"])` (best effort) once it is full screen; Firefox 151 and later take it in the request
    itself (`keyboardLock: "browser"`). No browser says that it knows that option, so kb asks with an element that can never
    be shown and looks whether the option was read (`readsKeyboardLock`). A short Esc
    reaches the agent (Claude's "esc to interrupt" keeps working); holding Esc
    exits natively. The press that is held reaches the agent too, once, so the button and the key are the ways out
    that do not interrupt it.
    Everywhere else (an older Firefox, a missing
    API, a refused request) the cover is all there is. It binds no Escape key and
    uses no platform close request, so Esc always reaches the agent; the exit is
    the visible button or the key.
  - Entering focuses the terminal, unless the keyboard is in the title bar (the
    Full screen icon, or its row of More) or in the reader: the focus stays there. It refits the
    font (8 to 28 px; both axes).
    Entering and leaving full screen also **fit the grid to the new box**: once
    the box has settled the panel runs Fit to window by itself (see "When the
    grid is taken" above). When the grid may not be taken without asking, it is
    left as it is: a grid larger than the screen is cropped and scrolls, the
    status line names the owner, and Fit to window is the explicit way to take
    it.
  - xterm's scrollbar sits on the grid's own box (the xterm element
    shrink-wraps its screen), not at the far edge of the host's empty band.
  - The focus ring, the 1 px accent frame that says the terminal has the
    keyboard, is drawn around the pane, just outside it in the panel's padding
    (`.kb-term__pane::after`, above xterm's own layers): it covers no cell of
    the grid. While the Conversation view is open it goes around the prompt
    strip, not around the text above it. In full screen, the Conversation view's
    included, there is no frame: the pane ends at the window's edge, where the
    frame could not be whole. The cursor says it there: solid while the terminal
    has the keyboard, an outline while it does not.
  - Leaving the terminal pages ends the browser's full screen, releases the
    keyboard lock and takes the cover away, so nothing is left stuck. Only Close
    hands the grid back then: it holds the panel until the leaving take has been
    sent, while a navigation sends nothing and leaves the full-screen grid (see
    "When the grid is taken" above).
- **Who is typing.** While the terminal has keyboard focus the view wears an
  accent ring (except in full screen); without it the cursor is xterm's inactive
  (outline) one. The
  words for it, "typing" and "click to type", are the first part of the
  Readouts line in More, not a chip in the bar.
- **The keyboard follows you into the terminal you open.** On a desktop layout
  a terminal has the keyboard, with no click into it, once its stream is live
  after you:
  - click it with a mouse or a pen: a row of the Terminals page, a mark or a row
    of the terminals column (the terminal on screen too), the hover preview, a
    terminal in the Now tab, **Open terminal** on a session page;
  - choose it in the header's Terminals list, with a click or Enter;
  - launch, duplicate or restart it;
  - press **Go** on a notification;
  - switch with an Alt chord typed in a terminal, or in a text field of its page
    (Find, a field of the right panel);
  - go Back or Forward from a terminal that has it.

  Until the terminal is live, what you type right after the click does nothing:
  it reaches no program and is no shortcut of the page. The terminal takes the
  keyboard when no key has come for 0.6 s, so of an answer typed too early
  nothing arrives, its Enter included.

  The focus stays where it is on a reload and a deep link; after a switch from the keyboard outside a terminal (Enter in the
  terminals column, `[` `]` `n` `N`); on a touch device or for a finger's tap, so
  no on-screen keyboard comes up (from one terminal to the next, with a keyboard
  of its own, it does go on there too); and for a terminal that ended or was
  refused.
  If you put the focus somewhere else before the terminal is live, or it takes
  longer than five seconds, it is not moved. This does what a click into the
  terminal does and no more: nothing is typed, the page does not scroll and the
  grid is not resized. A key still held from opening the terminal is not typed
  into it.
- **Quote.** A selection in the terminal (Shift-drag while the program has the mouse)
  shows a **Quote** button at its end, and so does a text the program copied by itself:
  Claude Code and omp copy what you select with the mouse. The button for such a copy
  goes with the next key, press or scroll, or after 15 seconds. The margin, a frame and
  Claude's dot are taken off, and lines of prose that the program broke at the edge are
  joined; code, tables and anything doubtful keep their lines. The rest is as in the
  Conversation view ("Quote" there). Nothing is offered while Find is open, and the
  button of a selection goes while the Conversation view lies over it.
- **Copy and paste.** Ctrl/Cmd+C copies the selection only when there is one and
  then clears it once the clipboard write has succeeded (a refused write keeps the
  selection and shows a toast), so a second Ctrl/Cmd+C is ^C (the Windows Terminal convention);
  with no selection the key is ^C. Ctrl/Cmd+Shift+C always copies and
  Ctrl/Cmd+Shift+V is the browser's paste. While the Conversation view covers the
  terminal, a selection that lies wholly under it does not count: Ctrl/Cmd+C
  clears it and is ^C. A copy of several lines loses the margin all of them share,
  and a frame character every one of them has. A selection made with Shift+drag stays
  while the mouse moves on. Text a program copies (OSC 52) arrives as UTF-8; if the
  browser refuses that copy, a notice offers a **Copy** button.
  Ctrl/Cmd+V pastes text and pictures. In a program on the alternate screen that did
  not ask for the mouse (vim, nano) plain Ctrl+V stays the program's own key, and
  Ctrl+Shift+V pastes. A large paste arrives whole. A paste that has neither text nor
  a file (a picture with Ctrl+Shift+V) says so in the status line.
- **Files on the prompt.** <a id="files-on-the-prompt"></a>Every way a file comes into
  a terminal does one thing: it is uploaded, and its reference is written on the
  prompt, a space after it, never Enter. You type your message behind it and send.
  - **The ways in.** Paste it (a picture, or files copied in a file manager); drop it
    anywhere on the terminal's panel or on its conversation; **Upload files** in More;
    the paperclip of the message field; on a phone with direct typing the **Attach
    files** key and the **Paste** key; the Files tab; a file sent or shared from the
    phone. Text on the clipboard wins: a clipboard with text and a picture (a cell of
    a spreadsheet) is pasted as text. A folder is named and left out.
  - **What is written.** For Claude and omp a picture is its bare absolute path, and
    the pictures of one upload go in a paste of their own (`/…/a.png /…/b.png `),
    which these programs turn into attached pictures. A text file and a PDF are a
    mention (`@/…/notes.txt `), which is read with the message. A message sent while
    omp works carries only the path of a mention, and omp opens the file itself; a
    picture does arrive. [Send when done](#send-when-done) delivers the whole file.
    Any other file is its path. In a shell and every other program all of them are
    paths, quoted where a shell needs it. When text stands right before the cursor,
    a space goes first, except before pictures.
  - **While it uploads** a chip on the terminal names the file and how far it is, says
    how many wait, and has **Cancel** for all of them. Files go up one after the other
    and are written in the order they came. The terminal has the keyboard from the
    drop or the choice on, so you go on typing, and leaving the terminal stops
    nothing. A file that could not be written is not uploaded again: **Try again** in
    the notice writes it.
  - **Just attached.** <a id="just-attached"></a>Once a picture is uploaded you can see
    that it is the right one. The open right panel has a card with it, its name and
    **Show in Files**, whichever tab is open; of several at once it is the newest, with
    how many more. The mini strip has a dot on its Files icon, and a hidden panel stays
    hidden. On a phone the picture stands in the dock, on the line where the upload was
    shown; it gives way while the agent asks something, and **Fit to phone** closes it.
    It stays until you close it, open the Files tab or send your message, and never goes
    by time. It takes no keyboard and changes no tab. The page knows of a message sent
    in this browser, not of one sent on another device. A refused or cancelled upload
    shows nothing. It is the same for Claude Code, omp and a shell.
  - **While the agent asks** nothing is written on the prompt: a question form takes
    a paste as its answer or drops it. The file is uploaded, the notice says
    "Uploaded. The agent waits for your answer." and **Try again** writes it once you
    have answered. The phone's **Paste** key holds back the clipboard's text the same
    way. The page goes by the terminal's live status, so a question that no status
    has reported yet is not seen. Claude does not report that a permission was refused,
    or approved while its tool still runs: there the page looks at the screen, and
    writes when Claude's input box is on it and no question.
  - **Menus.** With an omp menu open (`/model` and similar) a pasted reference is
    lost, and kb cannot see that menu; the file stays in the Files tab.
  - **Limits.** 32 MiB per file; 256 files and 128 MiB per terminal, 64 files with an
    older runner. What is over, empty or refused is named, and the others go on. omp
    takes no picture over 20 MiB: its path stays on the prompt, and the notice says so.
  - **What kb keeps.** With `[terminal.files] kb` set, a copy of every file, pictures
    too, however it came (the notice then says "A copy is kept in kb").
- **Links.** `http://` and `https://` text is a link: wrapped rows are joined,
  trailing punctuation and an unbalanced closing bracket are trimmed, and
  a click opens it in a new tab with `noopener,noreferrer`.
  An address that the program itself broke over rows is joined too, for every program (omp
  breaks a long address at the width of its text instead of letting the terminal wrap it).
  The rule: the address starts its row or its table cell (blanks, borders, a quote's bar,
  one list mark and one bracket may stand before it), it fills that row or cell to at most
  two free cells, and the next row goes on at the same column. It is followed over at most 20
  rows. Each row of it is the same whole address, only its own cells are the link, and the
  tooltip shows the whole address. A list mark or a shell's prompt that stands alone below
  is never joined. The limit: an address that just fills its row looks the
  same when the text below begins at its column, and then takes the first word of that text
  with it. The tooltip shows it before you open it; on a phone a tap opens it as it was
  joined. A cell to the right of another cell that wraps too, or a wide character before the address,
  is not joined. A double-width
  character before a link on the same row shifts its highlighted range. Hovering
  a link shows "Click to open (Ctrl+click also works)" as a tooltip ("Cmd" on
  Apple platforms). A plain click opens it only when there is no selection, no
  drag and the application has not turned on mouse reporting, and it opens about
  0.3 s after the release so the first click of a double-click (a word
  selection) opens nothing; Ctrl/Cmd+click always opens at once (the tooltip then
  reads "Ctrl+click to open"). A phone's synthesized plain click never opens:
  the tap path above owns it.
  On a phone a still tap (under 10 px and under 550 ms, not a pan, a pinch or a
  long press, and not the touch that stops a coasting fling) on a URL in Watch
  opens it and is never sent to the terminal, also one that goes over rows. Nothing asks
  first. On the alternate screen
  a tap is the program's click, on a link too; only a full-screen omp, which does nothing with
  such a click, gets the click just beside a link. A browser-cancelled touch is never a
  tap.
- **Labelled links** (OSC 8: a label on the screen, the address behind it) open by the same
  click and the same tap as an address in the text, in a new tab and with no dialog. The
  label can say anything, so on a computer the tooltip shows the real address. Only
  `http://` and `https://` addresses are links; a label with any other is plain text.
- **Dispatch and session ids.** A dispatch act id (`d-<digits>`) and a full session UUID
  in the live terminal are links too, over the same wrapped-row join and the same
  click rules as URLs (a URL always wins over a token inside it, also on the second row of
  one that the program broke). `d-12` opens the
  dispatch board filtered by the terminal's verified session, and only when dispatch
  is enabled and the terminal has a verified binding (a presumed one does not count);
  a UUID opens `/sessions/<uuid>` (never the terminal's own session). They open in a
  NEW tab, not in place, so an accidental click never leaves the live stream. On a
  phone the same two kinds open on a still tap. File paths are not linked.
- **Scrollback.** The terminal's scroll is always its own raw scroll-back: a wheel, a scrollbar drag and Shift+PageUp / Shift+PageDown never open the [Conversation view](#the-conversation-view) (its title-bar icon does). "Jump to latest" appears while the terminal is scrolled up.
  Shift+Home and Shift+End jump to the two ends of the scroll-back on the normal
  screen; on the alternate screen or with no scroll-back the key is left to the
  program. While the Conversation view covers the terminal, the four scroll
  chords move the reader instead. A wheel over the terminal's own
  chrome (its bars, the status line, the gaps around the grid) scrolls the
  scroll-back exactly as far as the same wheel over the grid. Find
  restarts from the top when the query changes, Enter steps through the hits, and
  closing Find gives the focus back to the Find icon (to More when the icon is
  folded; to the terminal where the bar has neither).
- **Attention.** The panel bar shows the title the program sets with OSC 0/2, as
  text only (control and bidi characters dropped, whitespace collapsed, capped at
  60 characters); it is left out when the terminal's automatic name already says
  the same, and the open panel is what remembers that title for the name ladder
  (see [Run state and names](#run-state-and-names)). A bell while the tab is hidden or the terminal is not focused
  puts one quiet dot on the session's terminal slot; it clears when the window
  or the slot gets focus, or the tab turns visible. The tab title carries the
  number of sessions blocked on you as `(n) ` and the installed app's badge
  follows where the browser supports it; both read the existing live-status
  query (no new stream, no poll) and clear when the session is answered. A
  closed or frozen page does none of this: see [Push messages](#push-messages).

## Phone

The phone view has three parts. The panel shows it when the viewport is at most
860 px wide, or when the pointer is coarse and the viewport is under 600 px high (a
phone held in landscape); a touch tablet in landscape, and any fine-pointer window,
keep the desktop panel. The height arm is latched on the device's own short side
(`screen`), so a soft keyboard that shrinks a landscape tablet's viewport under
600 px does not flip it to the phone view. In that landscape case the key bar and
composer stay and Fit to phone floats over the pane.

- **Watch:** the terminal at the session grid, default font 12 px (steps 8 to 24),
  with a pointer-event scroller (xterm.js 6.0.0 has no touch scrolling),
  two-finger pinch for font size, and horizontal pan over the real grid. The DOM
  renderer is used on a phone-sized viewport.
- **Read:** a snapshot of the panel's own buffer in a native scrolling, natively
  selectable view (up to 20 000 lines), refreshed on demand; it never follows the
  stream by itself. A long press in Watch opens Read centred on the pressed row
  (on the normal screen; the alternate screen opens at the newest line). `http`
  and `https` text in Read is a link (new tab, `noopener,noreferrer`; a row-wrapped
  URL is linked per row, since Read keeps the grid's rows). **Copy all** copies the
  snapshot with soft-wrapped rows joined back, so a wrapped URL copies whole. A selection
  shows **Quote** at a fixed place: a tap goes back to Watch and puts the text on the prompt. **Find** in the Read view searches the snapshot text and
  marks the match with a DOM selection; it writes nothing to the terminal.
- **Drive:** a native `<textarea>` composer (xterm's hidden textarea is unreliable
  for phone input; with direct typing on, the default, it moves into the **Long**
  message sheet, see [Phone input, keys and the Drive dock](#phone-input-keys-and-the-drive-dock)), a key bar, a choice bar and the explicit **Fit to phone**.
  - **The title bar and the More sheet.** The panel's header is one 45 px row: a state
    mark (needs you, working, idle, ended; the bar has no room for the word, which is
    the mark's accessible name), the name block (the terminal's automatic name, else
    the folder name, else the harness; a
    `harness · model` line and a 3 px context bar that turns to the warn colour from
    80%; a tap on it shows the model, context, grid size and "cropped" for four
    seconds) and four 44 px icon buttons: **Terminals** (the switcher, a sheet), the
    reading slot, **More** (an accent dot while the grid is cropped) and **Hide panel**.
    The reading slot is ONE button: **Conversation** (pressed while the reader is
    open) where the terminal has a conversation to read (a bound Claude or omp
    session, not Claude's full-screen renderer), with Read mode as a row of the More
    sheet; everywhere else it is **Read mode** and More has no such row. A fifth
    icon would leave the name no room on a 360 px phone. From Read mode the
    Conversation icon goes back to the live terminal first. With a hardware
    keyboard, F6 in the terminal's input moves the focus to **More** (the control
    every other one is reached from), and F6 on the title bar goes back to the
    input when direct typing has one. The input is always the direct-typing
    proxy: xterm's own textarea is read-only on the phone and never takes the
    keyboard, from F6 or from a find that closes (with direct typing off, a
    closed find in the Conversation view leaves the focus on its turn list). There
    is no text button in it. Every icon-only control has the same `aria-label` and
    `title`, and a long press (500 ms) shows its name. **More** opens a bottom panel
    (at most 75% of the visual viewport, 48 px rows) that never takes focus from the
    typing proxy or the composer when it opens, and is modal for the keyboard (Tab
    stays inside it): Fit to phone (with the grid size and "cropped" or
    "free"), Release grid, a Text size stepper (the sheet stays open while you step),
    how agents open (a switch, with **Conversation without the terminal** or **Show
    terminal** beside it, see [Conversation first](#conversation-first)), **Change
    model** (Claude and omp),
    Read mode (only where the title bar's slot is Conversation), **Panels** (only on
    the terminal's own page: it closes More and opens the panels sheet, over the
    Conversation view too, and leaves the soft keyboard as it is; the panels
    sheet ends above the keyboard, on an iPhone too),
    Edit quick replies, **Expand output** (Claude and omp), **Show or hide tool activity** and
    **Edit the queued message** (omp, see [Keys an agent binds](#keys-an-agent-binds)),
    Commands, Full screen, an Icon guide, and **End terminal**
    (the host's own confirm; for a terminal that has ended the row says **Remove**,
    and it is off while that request is on its way). With direct typing on (and not on an iPhone or iPad)
    there is also a **Suggestions** switch, the same preference as Settings > Terminal
    (see below), which stays open while you flip it.
  - **Fit to phone** and **Release grid** are More rows. They share the desktop's take
    rule (see [Desktop panel](#desktop-panel)): no confirmation for a free, web or
    local-attach owner, a confirmation for any other owner class or while the owner
    is not known. Release shows while
    the web owns the grid, below Fit. A terminal that was never fitted on this phone
    keeps the grid it has, and the view pans over it. The fit is
    planned at the phone's own text size (the More sheet's Text size, not the
    desktop's text size) from the cell xterm really renders, with the
    arithmetic Fit to window uses: the most columns and rows whose rendered
    screen is inside the visible Watch area.
  - **The fit is kept.** From an accepted press on Fit until **Release grid**, for each
    terminal and in this browser's storage (`kb-term-phone-fit`, the last 50), one rule
    holds: every column of the grid is inside the view, and the view is not panned. It
    is looked at after the grid, the text size, the width of the view or its pixel ratio
    changed, when the page is shown again, after a reconnect and when the Conversation
    view comes or goes; never for output. When a column would be cut, two things happen.
    The text is at once drawn at the largest size from 9 px up at which the whole grid
    shows (the chosen size stays the chosen one). And 300 ms after the last change the
    grid is taken again, in silence, at the chosen size, if the list (read for it) says
    that the web owns it from this browser or nobody does; the text then has its size
    again. After a new text size the grid is also taken when it could be wider. The soft
    keyboard never counts (the rows are then those of the height at the last fit at this
    width), nor does a view that became wider. A fit pressed over the keyboard fills what is
    above it, and the whole height is taken once the keyboard is down. A list that cannot be read or a take that
    fails is tried once more, 3 s later. The same grid is answered once until the page is
    shown again, the connection is a new one, the view or the text size changes, or Fit
    is pressed, so two clients never pull at it in turns. While another browser, a local
    attach or another owner holds the size nothing is taken: the text stays small
    enough, and the text size cannot be stepped past that. Where even 9 px does not show
    the whole grid, the text keeps its size, the view pans, and More has its dot.
  - **No page zoom in the panel.** Two fingers change the text size on the grid and do
    nothing on the rest of the panel: a zoomed page would cut the columns at either side
    whatever the fit. A page that was zoomed before can be zoomed out on the title bar,
    and a press on Fit says so.
  - The composer sends by bracketed paste. A multi-line message is refused when
    the pane has not enabled bracketed paste. Text that begins with `/` or `@` is
    pasted and **not** sent (the menu or file picker would take an Enter blindly);
    the operator presses Enter on the key bar.
  - **Find on a phone** lives in the Commands sheet (the header has no room): a bar
    above the dock with a field, match note, Prev, Next and Close. It is Watch-only,
    marks the match in the terminal, closes with its button, Escape or the platform
    close request (no history entry), and never sends input to the session.
  - **Landscape Fit.** In landscape a floating **Fit to phone** sits over the pane's
    bottom-left corner (the More row is still there too); it is hidden while Find or
    the keyboard is open.
  - **Paste collapses the rail sheet.** A successful paste (the paste button, or a
    resend), a successful Put on the prompt on a Knowledge row and a successful Send
    from the Now queue collapse the sheet to its grip; a refused or failed one
    leaves it open, and
    **Send to this terminal** (an upload, not a paste) does not collapse it.
  - **Touch targets and narrow screens.** Every button, link and summary in the sheet
    and phone header is at least 44 px. Below 480 px the selected tab's label is not
    painted (it keeps its accessible name; the accent border marks the tab, and the
    sheet's handle row names it).
  - **Landscape phone** (POLISH2): the quick replies join the key row (one scrolling row) and the composer is one line with the attach button and Send beside it, so the Watch pane keeps at least half the sheet; portrait is unchanged. With the keyboard up the key bar gives way to the answer keys, to Find and to the Long message sheet, and the Commands sheet ends under the title bar. The panels sheet takes nearly the whole height.
  - Enter is never implied. The runner presses it only after the pane has been
    quiet for 400 ms (it gives up after 5 s with `busy`), and the server refuses
    it with 409 while the bound session is blocked.
  - **While the agent works** its screen never stands still. After `busy` the
    server presses Enter as a named key when the bound session is in a turn
    (working or stalled) and asks nothing at that moment. Send to several and the
    messages kb sends by itself do so for an idle session too
    ([The Terminals hub](#the-terminals-hub)). Without a linked session, or for an
    idle one whose screen moves, the message stays "Pasted, not sent". The key
    bar's Enter and a `/` or `@` text are as before.
  - **A message that was not taken.** A dialog that the agent opens on Enter (omp's
    "Secret detected", for one) gets that Enter, and the message stays on the
    prompt; kb does not switch such protection off. After a send that reported
    Enter, to a session that was idle: when it neither works nor asks within 6 s and
    nothing newer is heard of it, the page says "… did not take the message yet.
    Show the terminal." (under the field, or as a toast when the field has left the
    page), and takes it back when the turn starts. It reads the live rows the page
    already has. Not for a text that starts with `/`, or with `!` for the agent's
    shell. It never offers to send again: the text is in the terminal.
  - **Send is one request and one tmux process.** The composer's Send posts a
    single `paste` with `enter: true`; the server pastes, then runs the same Enter
    path as `enter` (quiet guard included) and answers `entered: true`, or
    `entered: false` with the refusal when the paste landed but the Enter did not
    ("Pasted, not sent"). The separate `enter` route still exists (the key bar's
    Enter button, and clients that predate the option). On the runner a paste is
    ONE tmux client invocation: the pane's bracketed-paste flag, the buffer load
    (text on stdin, never in argv) and the paste are chained with `;`, and a
    multi-line paste on a pane without bracketed paste deletes its scratch buffer
    in the same invocation instead of pasting. The old sequence spawned four tmux
    processes (flag, load, paste, delete), which cost 0.7-1.3 s on a loaded host.
    What remains on a Send is the 400 ms quiet guard and one round trip.
  - **Input keeps its order.** Everything one page types into one terminal (keys, Enter,
    pastes, answers, and text typed straight into the terminal) stands in one line
    (`web/src/terminal/inputLine.ts`). Two requests can use two connections, so the second
    could arrive first; the daemon keeps only the order in which input reaches it.
    - An input that finds the line empty is sent at once. Otherwise it waits for the
      answer to the one before it. Keys that wait together go in one `keys` request,
      but nothing joins behind an Esc.
    - Typing over the WebSocket waits behind a request that is on its way. A request made
      after such typing first waits for one ping and its pong, which the runner passes
      on only after the typed input. An older tap has no pong and is not asked.
    - When an input fails, is refused (also the Enter of a Send) or has no answer after
      10 s (25 s with an Enter), those that wait for it are **not** sent, and one message
      says so. The next input starts afresh.
    - Ctrl-C never waits, and Esc does not wait for an Enter that the runner holds. Both
      drop what was not sent yet.
    - An answer to a prompt checks when its turn comes that the prompt is still the same.
    - Each terminal has its own line, and it goes on when another terminal is shown. Two
      browser tabs do not know of each other.
  - The key bar sends key **names** from a closed vocabulary (it includes
    Backspace); Ctrl-C and Ctrl-D must be held (600 ms); a held `/` (or the More
    sheet's Commands row) opens the Commands sheet: the harness's effective command catalogue, whose entries
    are pasted (one line, no Enter) or, for run entries, sent with an Enter the
    server may refuse (see [The command catalogue](#the-command-catalogue)).
  - **The key bar** is one row: **Type directly** (with direct typing on also **Attach
    files** and **Paste**) pinned at the left, the keys scrolling
    in the middle (Esc, Ctrl-C, the four arrows, Tab, S-Tab, Backspace, `/`, Ctrl-D,
    Ctrl-U, then with direct typing the sticky Ctrl, S-Enter, the navigation keys and
    Long), and **Enter** pinned at the right behind a hairline, filled with the accent
    colour only while typing goes straight into the terminal. Keys are 44 px; the
    arrows, Backspace and Enter are icons. A key goes when the finger lifts from a tap,
    so a swipe along the row scrolls it and sends nothing (the answer keys do the same);
    Ctrl-C, Ctrl-D and `/` keep their press and hold, and a long press that shows an
    icon's name does not send it. The dock reads, top to bottom: the guard line
    (one visible line, 20 px), the quick replies, the keys, the composer (one line:
    attach, the field, a Send icon button).
  - Quick replies: a row of tinted pills above the key bar, hidden while the soft
    keyboard is up and nothing is waiting on you. The pills are the `reply` items of
    the daemon's command catalogue for the terminal's harness (single-line, no
    arguments), so every device shows the same ones and the More sheet's Edit quick
    replies opens Settings > Terminal commands. While the catalogue is unavailable (loading, an error) the
    older browser-local list (up to six short messages, `kb.term.quickReplies`,
    editable inline) is shown instead; the two are never merged. Settings > Terminal
    commands offers a one-shot **Import N local replies** that writes the local list
    into the overlay with one `PUT` (adding each reply as a `qr-` item for claude and
    omp and hiding the shipped replies it does not list), and removes the local key
    only after the daemon accepted it. A tap goes through the same
    send plan as Send, so a reply that begins with `/` or `@` is pasted and not sent,
    and a blocked session gets a paste with no Enter. The composer draft is kept per
    terminal in the browser for a day and cleared by a successful send. Drafts are
    stored as plaintext in the browser's localStorage (`kb.term.draft.<id>`); expired
    ones are swept whenever a composer mounts.
  - The choice bar appears only while a bound session asks the operator. That a
    question begins is known from beats alone; that it is over, from beats and from the
    screen of the terminal. Its keys go the way of
    [an answer from the list](#the-terminals-hub), under the same rules: they name
    the prompt the daemon read off the screen, and without one there are none (the
    key bar below has every key, and compares nothing). A permission question is
    [the card](web-ui.md#the-permission-card) here too. The keys per harness are in
    [web-ui.md](web-ui.md#choice-bar-keys-per-harness).
  - Guards for the claude harness (the `backgroundGuard` capability; omp has none): every message that is exactly `/bg` asks for
    confirmation first, and so does `Left`, but only when the line may be empty. The browser keeps, per terminal and in memory, a
    "line may be non-empty" fact from what this client sent since the last submit (text, paste, composer send without Enter, an
    upload path, direct typing set it; Enter, Ctrl-C, Ctrl-U and Esc clear it; Backspace leaves it). While it is set, `Left` is sent
    at once. When it is not (a fresh terminal, after a submit, after a reload) the confirm carries a "Do not ask again for this
    terminal" checkbox; confirming with it ticked stores a browser-local flag for that terminal, dropped when the Terminals page
    next loads its list and the terminal is no longer in it. The same decision covers the phone key bar, the direct key bar and the palette; the hardware
    keyboard's Left is not guarded. The SPA cannot see the prompt: text typed from another client, or removed with Backspace, is not
    known. This is a misfire guard, not a security boundary.
  - The keyboard opening or closing never resizes the pty. Back closes the panel: through the platform close request where the browser has
    one, and where it has none (Safari on iOS) the open sheet owns one history
    entry, so Back pops that entry and closes the sheet while the page stays. This
    is unverified on a real device.
    What is open over the terminal closes first, one layer for each Back, the last one opened
    first: the conversation, More, Commands, Long message, Find, the panels, the Terminals list, a
    picture. Without `CloseWatcher` these own no entry: the sheet's entry is put back and the top layer
    closes (`phone/useSheetHistory.ts`). A Back that leaves Review changes or an agent's page closes
    only that. Not covered there: the shared sheets that open over a terminal (the question before End, Change
    model, Save to kb, the agents' list); a Back over one of them reaches what is under it.
    Close goes to the Terminals page, also with the phone on its side. A Back goes there only when the
    terminal was opened from it, else to the terminal's session page.
  - **The sheet bar.** See the title bar above. The state caption is a visually hidden
    status, and the typed status chips (model, context, cost, mode, branch) and the grid
    size are in the status line a tap on the name block shows. The key row scrolls
    sideways and fades its right edge while more keys are off screen.
  - **Full screen on a phone.** The sheet's full detent is the whole dynamic
    viewport (`100dvh`, with the notch and home-indicator insets kept clear), and its
    title is merged into the terminal bar. A **Full screen** row of the More sheet
    (and of the conversation's) appears only where the browser offers element fullscreen (Android Chrome); it
    shows the whole page full screen so the browser's own bars go away; dialogs, the
    panels and another terminal stay in it, and the first
    Back leaves it. Where it is not offered (iPhone Safari) there is no row:
    the `100dvh` sheet is the most the browser allows. There is no cover
    instead and no Escape lock on a phone. If the browser refuses the request, a
    notice says "Full screen is not available here." instead of doing nothing.
  - **Files.** The paperclip of the message field takes files of any kind, several at
    once, and so does a paste into it. With direct typing on there is no message field
    on the page: the key bar has **Attach files** and **Paste** beside **Type
    directly**. **Paste** writes the clipboard's text, or uploads its picture; where the
    browser does not let the page read the clipboard, the long message opens with its
    field ready for a paste by hand. What is written is in
    [Files on the prompt](#files-on-the-prompt).

Verification: CI runs the phone specs in Chromium (Pixel 7 and iPhone 15
emulation) and WebKit (iPhone 15 emulation) with synthetic pointer events and
touch contexts. **Not verified:** real iOS or Android devices, bfcache, a real
soft keyboard, real-GPU WebGL, desktop Firefox or Safari for the panel.

## Transcript image lane

Separately from the terminal's own pictures, session transcripts that contain
pictures are shown as references. kb stores **references, never pixels**.

- `session-view/1` has an `Item::Image` carrying a MIME type and, when the
  transcript named one, a sha256 or an inline byte count. Every presenter prints
  one label: `[image <mime> blob:<first 12 hex>]`, `[image <mime> inline <N> b64
  chars]` or `[image <mime>]`.
- The **live tail** replaces inline base64 pictures (source blocks and long base64
  leaves) with a reference (sha256 of the decoded bytes plus the length) below
  every consumer, so a screenshot no longer ships its pixels through the live
  lane.
- **`GET /api/terms/media/{sha256}`** serves a stored picture to the SPA. Gate:
  the tier enabled, `X-Kb-Intent: terminal`, an exact `Origin` when one is
  present (a same-origin `fetch` GET sends none), a `Sec-Fetch-Site` of
  `same-origin` or `none` when present, a non-token caller, no loopback bypass.
  The key is 64 lowercase hex characters. The runner serves the tap's own store
  first, then omp's content-addressed blob directory (the file must hash to the
  requested key, be a regular file of at most 20 MiB, and carry PNG, JPEG, GIF
  or WebP magic). The content type comes from the magic bytes, never from a
  stored or client-supplied name; SVG, text and PDF are 415. Responses carry
  `nosniff`, `Cache-Control: private, max-age=31536000, immutable`, a sandboxing
  `Content-Security-Policy` and an `ETag` that makes a matching `If-None-Match` a
  304.
- The session page's **Images strip** lists the transcript's pictures beside the
  terminal's, ordered by time and never deduplicated by hash (the sha256 of omp's
  kitty PNG is not the original blob's sha256). An unadmitted browser makes no
  media request and shows caption tiles with turn links.

## Honest endings and the guarded pause (runner side)

BPH-S1 adds the runner half of "pause to free memory". Nothing in it changes a
running terminal until a caller sends `pause`, and the daemon's policy that
sends it ships off. Every wire addition is additive: an old daemon keeps working
with a new runner, and a new daemon reads the `capabilities` list of `ping`
(`launch_id`, `launch_look`, `memory`, `ended`, `pause`, `exit_records`, `launch_rules`, `agents`, `holders`, `ways`, `outside_end`,
`file_delete`) before it sends a newer
op or field to an older runner. `ping` also names the user manager the terminals are
units of, `"manager": {"id": "790:5311", "since_unix": 1766500000}`: the id is only
compared, and the key is absent from an older runner and from one that starts the
holders itself.

### Sidecars on tmpfs

Both live under `/run/kb-term/s/<id>/`, are written with mode 0600 and are
never indexed or sent anywhere but the runner socket.

- `launch.json` (`kb-term-launch/1`): harness, cwd, start time, the resumed
  harness session id and the renderer. Written at launch. It is how a terminal
  whose holder is gone still shows a harness, a folder and a start time.
- `exit.json` (`kb-term-exit/1`): why the terminal ended. `state` is `pausing`
  while a pause runs and `done` afterwards; `reason` is one of `exited`,
  `paused_memory`, `paused_manual`, `oom_kill`, `signal`, `failed` or `unknown`
  (a value a newer runner writes reads as `unknown`); `by` is `policy`,
  `operator`, `host`, `self_exit` or `unknown`. A finished pause adds `forced`,
  `exit_status`, `freed_bytes_est` and `dirty_cwd`. A failure adds the systemd
  result, the exit status or signal, and the memory peak when the manager
  reported one.

The record is created exclusively: the first writer wins, so a pause and the
failure handler can never overwrite each other, and a record that says
`oom_kill` is only ever written from systemd's own `oom-kill` result. Nothing
else is inferred to be an OOM kill. The only rewrite is the pause finishing its
own `pausing` record. The files are removed with the terminal's directory when it
is killed or reaped, and they vanish with the machine on a reboot, which is the
right lifetime for a tmpfs fact about a process.

### The failure handler

`kb-term@<id>.service` now has `OnFailure=kb-term-ended@%i.service`. The handler
is a per-instance oneshot, because systemd passes `$MONITOR_SERVICE_RESULT`,
`$MONITOR_EXIT_CODE` and `$MONITOR_EXIT_STATUS` only to the unit named by
`OnFailure=`. It runs `kb-term record-exit --run-dir /run/kb-term --id <id>`,
which writes the record (and a best-effort memory peak from
`systemctl --user show`) and always exits 0. It writes nothing when the
terminal has no directory, and never over an existing record. A holder that
exits cleanly does not fail the unit and leaves no record: that is the
ordinary, already-reaped end. The shipped units never reap: the holder's
`ExecStopPost` only stops the tap with `--no-block`, and no unit sets
`ManagedOOMPreference=avoid` (a unit test pins both).

### Discovery

`list` and `describe` tell a holder that is gone from one that is silent. A raw
connect refused ("no server running") is **gone**; the row is filled from
`launch.json` and `exit.json` (`stale` stays true, so an old daemon treats it
exactly as before). A describe that times out or fails any other way is
**unresponsive**: the row carries `unresponsive: true`, is never called ended,
and is never reaped or resumed on that evidence. A directory that holds only a
record (no socket) is listed as a stale row that carries its `ended` block.

### `ended`, `memory`, `pause`

- `ended {}` lists the terminals that left a record, from files only. It
  starts no process and no tmux client.
- `memory {detail_ids?}` reports the host (the `user.slice` memory pressure
  that systemd-oomd acts on, `/proc/pressure/memory`, `/proc/meminfo`, swap
  use) and, per live terminal, the holder cgroup's `memory.current`, `peak`,
  `memory.stat` (anon, file, shmem), swap, `oom_kill` events, pressure, CPU time
  and process count. The cgroup directory is found from the pid's
  `/proc/<pid>/cgroup` (its last component must be exactly
  `kb-term@<id>.service`), never from a hard-coded path. A runner that cannot
  read it (direct mode, no permission, a vanished unit) answers `facts: null`
  for that terminal, which readers show as unavailable and never as zero. With
  `detail_ids` the named terminals also get tmux facts: last client activity,
  foreground command, pane count and whether
  [the input box is empty](#when-the-input-box-counts-as-empty).
  The same answer says [who loads the machine](#who-loads-the-machine).
- `pause {id, reason, by, grace_secs?, guards?, idle_secs?, resume_sid?}` is
  the guarded graceful stop. Under the terminal's lock it checks the guards
  twice, one sample gap apart (default 5 s): no viewer or stream attached, its browser neither watched nor held, no
  client input for `input_quiet_secs` (default 300), CPU over the gap under
  `cpu_max_permille` (default 20, 2% of a core), the foreground command is the
  harness or its runtime and there is one pane, and
  [the input box is empty](#when-the-input-box-counts-as-empty). Every guard fails closed: a value that cannot be read vetoes. A veto
  is a typed `aborted:input|viewer|cpu|foreground|composer|busy` error and
  changes nothing. On success it writes the `pausing` record first, marks the
  terminal so late input, a paste or an attach is refused with the typed
  `pausing` error, runs the profile's exit steps, stops the whole holder, and
  finalises the record. It keeps the terminal's directory (the record is the
  durable half) and removes only the socket. A runner restart during a pause
  is adopted: a holder that still answers has its stop resumed, one that is
  gone has its record finalised, a silent one is left alone. On a busy disk
  systemd can need longer than the runner waits for it (40 s). When its answer
  is lost, the runner looks whether the holder is gone and then counts the pause
  as done (`forced`); what is still open after that is put right by a look once a
  minute.

#### When the input box counts as empty

A pause that takes a draft for an empty box loses the draft, so the runner reads
the whole box and says "empty" only of a screen it knows
(`crates/kb-term/src/runner/composer.rs`):

- the cursor is on the row with the tool's own prompt mark, right after it;
- the box has that one row. Two rows are a draft, also when the cursor stands on
  an empty last one or before the first letter;
- nothing else is on the row. In Claude Code a suggestion is drawn dim and does not
  count. A draft put away with Ctrl+S counts: Claude Code says `draft stashed` above
  the box in full screen, below it otherwise.

A menu, an open question, shell mode, another look of the tool or a version that
draws the box in another way is not known, and what is not known is not empty: the
pause answers `aborted:composer` and the terminal goes on.

**omp.** Known is its default look, the status band. What omp proposes as the next
message after a turn (`composer.predictions`, on by default) differs from typed text
only by a colour of the theme. It is told apart in the two themes kb starts omp with
(`titanium` and `light`), in 24-bit colours and in 256. **In any other theme it counts
as text**: a terminal that shows one is not paused, by kb or by hand, until the
proposal is gone or the setting is off. The hint of a session that has just started
counts as text in every theme.

A message that waits its turn while the tool works is not in the box and is not looked
at.

Codex, Grok and opencode are read by the row of the cursor alone, as before. kb never
pauses them by itself; a draft of several lines there is not seen.

The shapes are those of Claude Code 2.1.358 and omp 19.9.0. Real screens of both are
in `crates/kb-term/tests/fixtures/screens`, as tmux gave them for the runner's own
question, and a test reads each one.

#### Who loads the machine

A `memory` answer also says how loaded the host is and by whom. All of it is
optional; an older runner sends none of it, and every reader then shows what it
showed before.

- **The host**: `host.cpu` and `host.io` (`/proc/pressure/cpu` and `io`), and the
  runner's verdict `cpu_busy` and `io_busy`. The disks are busy when programs
  waited for them in more than 40% of the last 10 s (`some avg10`), the processor
  above 50%; each is calm again below half of its limit, so a figure at the limit
  does not flicker. Nobody else decides it from the figures.
- **A terminal**: `cpu_cores`, `read_bps`, `write_bps` and `io_full_avg10` (how
  much of the last 10 s all of it stood waiting for a disk). The user manager is
  given no io controller, so the disk figures are the sum of `/proc/<pid>/io` over
  the processes of its cgroup.
- **`others`**: at most eight, the heaviest first, each `{kind, name, cpu_cores?,
  read_bps?, write_bps?}`. `container` is named by the command of its first
  process that is more than a wrapper (Docker is never asked), `service` by its
  unit, and `own` is everything else of the user as one entry without a name. The
  first two come from `io.stat`, which has a line for an array and for each of its
  disks: a disk with something on top of it in the same file is left out, so
  nothing counts twice. What a container does on a plain partition of such a disk
  is then missing.

A rate needs two readings. The runner keeps the last one, by cgroup, and has no
timer: the reading of the request before is the older one. Rates are absent in the
first answer after a start, for a terminal that is new, and when a counter fell.
When the last reading is older than 60 s the answer takes two, half a second
apart. Two requests within 250 ms get the same answer. The disk figures of a
terminal count what its programs wrote, not when the kernel puts it on the disk.
No pause is decided by any of this.

The runner enforces viewer presence only. How long a viewer must have been
away is the daemon's job, since the runner has no memory of a detach.
The web's REST viewer (`spa`) counts as present only until the idle close takes it, 10
to 11 minutes after its last input. Until then an automatic pause answers
`aborted:viewer`; after that a key or a Send of long ago no longer blocks one. An
open browser stream or a local attach blocks it for as long as it is connected,
also when its hidden client was closed. The two never collide: both work under the
terminal's lock, and the idle close skips a terminal that a pause holds. A key that
waited for that lock finds the terminal gone and opens no client.
`session_activity` is tmux's best measure of "last client input" and is
unverified for pasted input until the host drill.

### Resuming under the same id

`launch` takes an optional `id`, accepted only together with `resume_sid`. Under
the terminal's lock, a holder that answers, or that does not answer in time, is
refused as `busy` and nothing is touched. A dead holder's leftover socket is
cleared and a failed unit forgotten, the old records are set aside, and they
are put back if the launch fails, so the terminal stays an honest ended row.

## Local tools

`kb-term` is a separate host-local binary (installed next to `kb-termd`):

```
kb-term doctor [--json] [--strict]
kb-term attach <ID> [--watch] [--runner-sock PATH] [--no-labels-dim]
kb-term new <HARNESS> [--resume SID] [--cwd DIR] [--cols N] [--rows N]
                      [--look light|dark] [--attach | --no-attach]
                      [--runner-sock PATH]
kb-term ls [--json] [--memory] [--runner-sock PATH]
kb-term load [--json] [--runner-sock PATH]
kb-term label <ID> <LABEL> [--runner-sock PATH]
kb-term record-exit [--run-dir DIR] --id ID     (run by systemd, not by hand)
kb-term kill <ID> [--grace SECS] [--runner-sock PATH]
kb-term pause <ID> [--manual | --policy] [--grace SECS] [--runner-sock PATH]
kb-term turn [--name TEXT] [--max-wait TIME] -- <COMMAND> [ARGS...]
kb-term turn --list [--json] | --first <ID> | --stop <ID>
```

`turn` runs a build, a big copy or a measurement when no other one runs; see
[Heavy jobs one after the other](#heavy-jobs-one-after-the-other).

`pause` is a thin client over the runner's `pause` op, host-local with the same
trust as `kill` (whoever can open `runner.sock`). The default is a manual pause
by the operator: the viewer and input guards are off (you are the viewer) and
the CPU, foreground and composer guards stay on. `--policy` records the pause
as the memory policy's, with every guard on. There is no switch to turn the
remaining guards off. It prints the op's reply as one JSON line and exits 0;
exit 3 means a guard refused it (`aborted:*`, nothing changed), 2 a malformed
id, 1 any other failure including an unreachable runner. It skips the daemon's
warn window and keep pins by design, so it is an operator tool that the daemon
never scripts; the terminal-tier daemon routes refuse token callers and have no
loopback bypass, so this verb is the only scriptable pause on a host.

`load` says on one screen whether the disks or the processor of the host are busy,
and [who loads them](#who-loads-the-machine): the five heaviest terminals, then
containers, services and your other programs. It takes two readings half a second
apart. Exit codes: 0 calm, 10 busy, 1 it cannot be told (an older runner, a kernel
without pressure figures), 2 usage, 3 runner unreachable. An agent or a script can
wait with it before a build or a test run:

```
while kb-term load >/dev/null; [ $? -eq 10 ]; do sleep 30; done
```

`--json` prints one object: `busy`, `cpu_busy`, `io_busy`, `pressure` (`cpu`, `io`,
`memory`: the percent of the last 10 s in which a program waited), `terms` (`id`,
`name`, `harness`, `cpu_cores`, `read_bps`, `write_bps`, `waits_for_disk`) and
`others`. A figure that is not known is `null` or absent.

`ls --memory` adds a host pressure line and a `mem=` column per terminal (the
holder cgroup's current memory, or `mem=n/a` when it cannot be read). `doctor`
gains four rows that can only PASS, WARN or SKIP: `memory_psi`, `holder_cgroup`
(holder cgroups readable), `exit_records` (how many) and `oomd_prekill_hook`
(installed or absent; an absent hook is the shipped default). Two more rows
read the unit drop-ins under `~/.config/systemd/user/kb-term@.service.d/`:
`host_reap_guard` WARNs when a drop-in runs `kb-term kill` (or `kb-term reap`)
from `ExecStopPost`, and `managed_oom_preference` is an INFO row (neutral, never
failing) when a drop-in sets `ManagedOOMPreference=avoid`.

### Host drop-in that reaps abnormal exits

On an abnormal exit systemd runs `ExecStopPost` first and starts `OnFailure=`
only once the unit has failed. A drop-in that reaps the terminal there deletes
the session directory, so `record-exit` finds nothing to write into: no exit
record, no launch record, no cause and no resume identity. Before installing
this runner, delete such a drop-in (for example
`reap-on-abnormal-exit.conf`; its own header says to delete it once the runner
writes exit records), then `systemctl --user daemon-reload`. Dead holders then
keep their socket and directory until Remove (reap only) or the 14-day sweep,
which is the intended behaviour: that leftover is the ended row.

### Signal versus out-of-memory kill

The runner never infers an out-of-memory kill. `oom_kill` is written only from
systemd's own `oom-kill` result. With `OOMPolicy=continue` in a drop-in, a
kernel kill of one child leaves the holder alive (no record), and a kill of the
holder's main process or a systemd-oomd kill of the whole cgroup ends as
`Result=signal`, recorded as `signal` and shown as "Ended" with Resume, not as
an out-of-memory kill. The shipped default (`OOMPolicy=stop`) yields `oom_kill`.

`--runner-sock` defaults to `$KB_TERM_RUNNER_SOCK`, then
`/run/kb-term/runner/runner.sock`. `HARNESS` is one of
`claude|codex|opencode|grok|omp`. `new` attaches after launch unless
`--no-attach`, which prints the new id.

`label` sets the label the web app shows for a terminal on every device; an empty
one (`""`) clears it. `ls` prints it at the end of the row, and `ls --json` also
has the pin and the program's title. The command talks to the runner, not to the
daemon, so an open page shows the new label at its next list read. Exit codes are
those of `kill`; a runner that predates labels is a 1 with a message to update it.

Pausing idle terminals to free memory, and the host drill that exercises it, are
described in [`terminal-pause.md`](terminal-pause.md); the drill pauses its throwaway
terminals with `kb-term pause <id>`.

`kill` ends a session through the runner's own kill op (the one the SPA's kill
uses): the exit keys, then a whole-holder stop, then the holder, tap and session
files are removed. It never stops systemd units itself. If no holder answers for
the id (for example the `kb-term@<id>` and `kb-tap@<id>` units were stopped by
hand and `ls` shows the id as `stale`), the runner removes exactly that
session's `s/<id>.sock` and `s/<id>/` and says so; discovery itself never
deletes. The runner owns the run directory, so the cleanup lives in its kill op,
not in the CLI: the CLI cannot be tricked into deleting paths, and the REST kill
gets the same cleanup. The id must match the runner's id grammar; a malformed or
path-traversing id, a symlinked entry, or an entry that is not a socket or a
plain directory is refused with nothing removed, and a probe that fails to
complete (as opposed to a tmux that answers "no server") removes nothing.
When it reaps a stale entry the runner also tells the supervisor to forget the
dead holder: under systemd it stops `kb-tap@<id>` with `--no-block` and runs
`systemctl --user reset-failed` on both units, so a killed holder leaves no
running tap and no failed unit (the holder unit's `ExecStopPost` does the tap
stop for a holder that died unannounced; units installed before it keep their
tap until the runner reaps the entry). The runner's `reap` op (`kb-termd --ops`
lists it) is the same probe without the kill: it refuses with `not-stale` when
a holder answers. A daemon that sends it to a runner that lacks the op gets
`bad-request` (`unknown variant reap`) and refuses.
Exit codes: 0 done, 2 usage (bad id), 3 runner unreachable, 4 nothing by that
id, 1 anything else.

A reader that closes the pipe early (`kb-term ls | head -1`) is a normal end for
every `kb-term` verb and for `kb-termd --ops`: the rest of the output is dropped
and the verb keeps its own exit code. An `attach` whose reader is gone ends at
its next output as on a detach: the terminal is restored and it exits 0.

`attach` mirrors a session into the terminal's **native scrollback**: it writes
`ESC[3J`, then the seed, then the live stream from the exact offset the seed was
taken at, so the whole session is scrollable in the outer terminal. Keystrokes
go to the session's hidden client. **Detach with Ctrl-] then `.`** (Ctrl-]
followed by anything else sends both bytes; Ctrl-C goes to the harness). Exit
codes: 0 normal, 2 usage, 3 runner unreachable (the `kb-termd` user unit may not
be running), 4 session not found. The mirror reconnects with exponential
backoff (100 ms to 5 s). Pictures are dim one-row labels; see
[Grid policy](#grid-policy) for how it takes and gives back the grid.

**Main-screen differential renderers (Claude Code).** A harness that redraws in
place with relative cursor moves (CR, CUU, CHA, CUF, EL) and a colour SGR on
nearly every line writes `ESC[4A` and similar moves right BEFORE the colour
SGR of the line it is about to rewrite. The label rewriter holds a row from its
first 256-colour or truecolor foreground SGR (picture evidence), and until the
FUATTACH fix it reduced everything before that SGR on the same line to its
visible text. That deleted the cursor moves, so every in-place redraw landed on
a new line: spinner frames and counters stacked vertically, the input box's
rules repeated, and status lines came out as fragments. The tap's live stream
was correct (this garble existed only in what `attach` wrote; the stale grid
described under [Grid policy](#grid-policy) is a second, independent defect). The
bytes before a row's first trigger now pass through verbatim, with only the
underline-colour (`58`) parameters removed, so a stream that contains no
placeholder is byte-identical through the rewriter.

Claude Code positions words with cursor-forward and column moves instead of
writing spaces (its own output, in the pane too, and in the seed that the tap
serializes), so those cells are blank in the outer terminal. Copying such a line
out of some terminals yields no spaces between the words. That is how the
program draws, not a mirror defect, and it remains a limit.

For zellij over mosh: mosh keeps no scrollback and carries no images, so local
scrollback is the zellij pane's `scroll_buffer_size` (default 10 000 lines). A
long mirrored session wants a larger value in the user's own zellij config (50 000
to 100 000 is a reasonable range; larger values have not been checked).

**Optional `--graphics` (Ghostty or kitty over plain ssh):** not available. The
pure core of that mode (mode decision, startup probe, chunked transmit and
virtual placement, an insert-only stream filter that never forwards a delete) is
merged and unit-tested, but the attach loop does not call it, there is no
`--graphics` flag, and it has never run against a real Ghostty or kitty.

## Install and operate

The step-by-step guide is [kb-term-install.md](kb-term-install.md). In short:

- **Release archive** `kb-term-<version>-x86_64-unknown-linux-gnu.tar.gz` (with a
  `.sha256` sidecar and, on tags, build provenance) holds `kb-termd`, `kb-term`,
  `kb-tap` (compiled, no bun or npm on the host), the pinned tmux 3.7c and
  `share/kb-term/{systemd,tmpfiles.d,omp,kb-term.conf}`. It needs x86_64 Linux,
  glibc 2.39 or newer and a systemd user manager.
- **Installer** `scripts/install-kb-term.sh` fails closed on a missing checksum or
  a failed provenance check (`KB_INSECURE_SKIP_VERIFY=1` overrides). `PREFIX`
  (default `~/.local`), `KB_VERSION` and `KB_BASE_URL` select where and what to
  install. The pinned tmux goes to `~/.local/libexec/kb-term/tmux` and is never
  put on `PATH`, so a distribution tmux upgrade cannot mismatch a long-lived
  holder. A distribution tmux is not supported.
- **Three operator steps, in order:** one `sudo` line to install the tmpfiles
  snippet (it creates `/run/kb-term`, `/run/kb-term/s` and `/run/kb-term/runner`);
  `systemctl --user enable --now kb-termd.service`; and a compose bind
  `/run/kb-term/runner:/run/kb-term/runner` (the runner directory only, never the
  session sockets) plus `[terminal] enabled = true` in the host copy of
  `kb.toml`. The order is tmpfiles, then `kb-termd`, then the kb container; the
  bind source must exist before `docker compose up`. The second step also covers
  the runner's environment: a user-unit drop-in (`env.conf`) giving `kb-termd`
  a `PATH` that holds the directory of `kb` and of every harness, and
  `KB_SESSIONS_DIR` (the installer prints it pre-filled and quoted; see
  [kb-term-install.md](kb-term-install.md)). `loginctl enable-linger` keeps the
  user manager alive across logout; without it a logout [ends the
  terminals](#after-a-restart-of-the-machine).
- **Do not restart `kb-term@*` holder units to pick up an upgrade**: that ends
  every live session. Restart `kb-termd` only.
- **Alternative:** run kb itself as a systemd user service. It removes the bind
  mount and the uid question and gives up the container's resource caps.
- **uid:** the process that connects to `runner.sock` must run as the same
  numeric uid as `kb-termd`; match the container's user to the host account.

**`kb-term doctor`** reads the host and prints one line per check (status, id,
detail, optional fix); `--json` prints the same report. The exit code is 1 if
any check FAILs, and with `--strict` also on any WARN; a SKIP never fails. Checks:

| id | what it checks |
|---|---|
| `tmux_version` | the pinned tmux reports `tmux 3.7c` (WARN on another version, FAIL if missing) |
| `tmux_sha256` | the tmux binary matches its recorded sidecar digest |
| `tap_binary` | `kb-tap` exists and is executable; its `--version` line is shown |
| `tap_version` | `kb-tap` reports the same version as this `kb-term` (WARN on a mixed install; SKIP when the tap reports none) |
| `xterm_pins` | the tap reports the pinned xterm package set (SKIP if it reports none) |
| `harness_claude`, `harness_codex`, `harness_opencode`, `harness_grok`, `harness_omp` | the harness binary is found and its version is shown; WARN when it differs from the known-good version doctor was written against (omp, claude, codex and opencode have one); WARN when it is found but `--version` exits non-zero (the exit code and first stderr line are shown) or does not finish in 20 s (so a slow cold start is not reported as a missing binary); SKIP only when it is not installed |
| `omp_overlay` | the on-disk omp overlay carries the approved pins |
| `run_layout` | `/run/kb-term` is 0755, `s/` is 0700, `runner/` is 0750 or 0700, `runner.sock` is 0600, all owned by the current uid |
| `login_env` | the login shell does not set outer-terminal identity names that a pane would inherit |
| `termd_enabled` | `kb-termd.service` is enabled so it starts after a reboot (WARN when `static`, `disabled` or masked; SKIP when `systemctl --user` cannot be reached) |
| `runner_env_sessions_dir` | `KB_SESSIONS_DIR` is set in the RUNNER's environment (read from the running `kb-termd` process); FAIL when unset or empty, because the capture and beat hooks silently do nothing in SPA-launched sessions |
| `runner_env_kb`, `runner_env_harness_<bin>` | `kb` and each harness binary resolve on the RUNNER's `PATH`, not your shell's; a harness your shell finds but the runner's `PATH` lacks WARNs (launching it would exit 127; a WARN rather than a FAIL because doctor cannot know which harnesses you launch and the runner itself works), `kb` missing WARNs; SKIP for all when `kb-termd` is not running. The runner is the process the unit's `MainPID` names; only when `systemctl --user` cannot be asked does doctor scan `/proc` for your own `kb-termd`, and it reads nothing if that is ambiguous. Limit: that fallback matches by process name and uid only, so a single `kb-termd` you started by hand with a different runtime directory is read as if it were the unit's runner |
| `logout` | whether terminals end or keep running when you log out, with the command that changes it; both pass (SKIP when `loginctl` cannot be asked) |
| `desktop` | whether a desk was found and where, with the names (never the values) a new terminal gets; SKIP on a host without a desk, or when `KB_TERM_DESKTOP_WINDOWS` in the runner's environment switches it off (doctor does not see the `--desktop-windows` flag). See [Windows on the desk](#windows-on-the-desk) |
| `browser` | which Chromium the agent of a new terminal gets, with its version and path, or what is missing (none found, no sandbox). WARN when something is missing and `KB_TERM_BROWSER` in the runner's environment switches it on; SKIP, with the same words, while it is off (doctor does not see the `--browser` flag). See [The shared browser](#the-shared-browser) |

**Panes inherit the runner's environment.** Panes get an allowlisted copy of
the environment of `kb-termd`, which under systemd is the user manager's: a
minimal `PATH` and no `KB_SESSIONS_DIR`. Put both in a user-unit drop-in (see
`docs/kb-term-install.md`); the `runner_env_*` checks verify it took effect.

### Doctor rows for Files

`kb doctor --hooks` (the kb CLI, not `kb-term doctor`) ends with three rows for
the Files tier. They read what the daemon reports on `GET /api/identity` (a
`terminal` block: `enabled`, and the files corpus name plus its `federated`
flag, never a path, count or file name) and `GET /api/kbs`, and ask the local
`kb-termd` binary what it answers. They call no terminal route and never open
`runner.sock`, so a bearer or loopback caller can run them. `--strict` exits 1
on a WARN; a SKIP never does; `--json` carries the same rows.

| row | result | what to do |
|---|---|---|
| `term-enabled` | PASS when `[terminal] enabled = true`; SKIP when disabled, when the daemon is unreachable, or when it predates the `terminal` identity block | enable the terminal in `kb.toml` and restart, or upgrade the daemon |
| `term-files-kb` | PASS when `[terminal.files] kb` names a loaded kb; SKIP when unset (uploads stay session-local and Keep is refused); WARN when the name is not among the daemon's kbs | add a `[kb.<name>]` source (a writable mount) or correct `[terminal.files] kb`, then restart the daemon |
| `term-runner` | PASS when `kb-termd --ops` lists `fs_diff` and `fs_recent`; SKIP when no `kb-termd` is on `PATH`; WARN `too old for Recent/Changes` or `too old for Recent` when an op is missing, or when the runner predates `--ops` (a release before `--ops` cannot confirm `fs_recent`) | install the release archive and restart `kb-termd` (restart the runner only, never the `kb-term@*` holders) |

On an old runner the Changes tab has no "Also written here" and an extra folder says that
the runner is too old (`terminal-runner-too-old`), so the WARN and the page agree. The row inspects the `kb-termd` found on
the CLI's own `PATH`, which can differ from the one the unit runs; check
`systemctl --user cat kb-termd.service` if they disagree.

## Windows on the desk

When kb-term runs on a machine with a desk (Wayland, or X11), a program started
in a terminal opens its window there: a browser, an editor, a picture viewer,
`xdg-open`. It is the same for Claude Code, omp, the other agents and what they
start. On a server without a screen nothing changes.

**The window opens on the machine where `kb-termd` runs, not where the page is
open.** From a phone you can start a browser on the laptop, and you see it on
the laptop.

There is nothing to set up on most desks. At every start and every resume of a
terminal the runner looks for the desk again:

1. in the environment of the systemd user manager, where the desk puts its
   variables;
2. in the environment of `kb-termd` itself;
3. for Wayland, at the one socket `wayland-N` of yours in `XDG_RUNTIME_DIR`. With
   two live ones it does not guess.

A display counts only while something listens on it, so one from an earlier login
is passed over. A terminal gets at most `WAYLAND_DISPLAY`, `DISPLAY` with its
`XAUTHORITY`, `XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP`, `XDG_SESSION_DESKTOP`,
`DESKTOP_SESSION` and `DBUS_SESSION_BUS_ADDRESS`. Nothing else of what the
runner reads there is kept, logged or shown.

**A terminal that is open already** cannot get new variables. Pause and
resume it, or end it and press **Restart**: the session goes on. The same after a
new login on the desk: the next restart or resume takes the new display.

**If no window opens:**

1. `kb-term doctor`, row `desktop`: was a desk found, and where?
2. If not, open a terminal window **on the desk** and hand its variables to
   systemd:

   ```bash
   dbus-update-activation-environment --systemd WAYLAND_DISPLAY DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP
   ```

   `systemctl --user import-environment` with the same names does it too. Then
   restart the kb terminal as above; `kb-termd` needs no restart.
3. To have it at every login:
   - **sway**: in `~/.config/sway/config`
     `exec dbus-update-activation-environment --systemd WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP=sway`
     (some distributions ship this line in `/etc/sway/config.d/`).
   - **Hyprland**, **GNOME** and **KDE Plasma** do it by themselves. If the row
     says no all the same, run the command above from their autostart.
   - **another compositor**: the same line, run by its config when it starts.

**Switch it off** with `KB_TERM_DESKTOP_WINDOWS=false` in the drop-in of the unit
(`Environment=`, as for `PATH`) or `kb-termd --desktop-windows false`, and
restart `kb-termd`. Terminals started from then on know of no desk.

**What it changes for the programs in a terminal**

- **Copying still reaches the page.** Claude Code and omp now also copy to the
  desk's clipboard (Claude Code with `wl-copy`, `xclip` or `xsel`), beside
  the terminal sequence (OSC 52) the page takes its text from. So a copy made
  on a phone also lands on the desk. Measured with Claude Code 2.1.358 in tmux with
  a stand-in for `wl-copy`; for omp 19.9.0 read in its code.
- **Pasting a picture** in the page uploads it, as before. A program's own paste
  key (omp has one) reads the clipboard of the desk, not that of the browser.
- **Sign-in pages, and omp's file choosers** (`zenity`, `kdialog`), open on the desk.
  Someone who is not at the desk does not see them: use the address the program
  prints.
- **omp and the desk's keyring.** With a display, omp may keep the key that
  encrypts its stored credentials in the desk's keyring, as it does in any
  terminal window there (read in the code of 19.9.0, not tried). A locked keyring
  may ask for its password on the desk.
- **A passphrase for gpg** (a signed commit, for example) may be asked for in a
  window on the desk instead of in the terminal, if a graphical `pinentry` is
  installed; the command waits for it. If you mostly work from another device, set
  `pinentry-program` to `pinentry-curses` in `gpg-agent.conf`, or use the switch.
- **Colours and pictures** are as before: they come from the terminal, and the
  names of kitty, ghostty and the like still never reach a pane.

**Limits**

- A program started in a terminal belongs to it: it counts in the terminal's
  memory share, and it ends when the terminal ends, is restarted or is paused.
  To keep one, start it with `systemd-run --user --scope <program>`. A browser that runs
  already just gets one more window.
- A command run from the page ([exec](configuration.md#terminal)) gets no desk.
- `DISPLAY` counts only for an X server of this machine (`:0`), not for one
  forwarded over ssh.
- The sockets of single compositors (`SWAYSOCK` and the like) are not handed on:
  no window needs them.
- Not tried on a real desk yet; CI checks it with sockets of its own.

## The shared browser

`crates/kb-term/src/wire/browser.rs` and `crates/kb-server/src/terminal/browser.rs`
hold the shapes, and `crates/kb-term/tests/golden-browser` keeps both in step. The runner's
part is `crates/kb-term/src/runner/browser/`, the routes are in
`crates/kb-server/src/terminal/browser_routes.rs` and `browser_ws.rs`, the page in
`web/src/terminal/browser/`. A runner that has the ops lists the capability `browser`,
switched on or not. One that does not list it answers as an older one: the page then shows
no door, and the view says that kb-term is too old.

An agent uses a hidden browser, as always. At any moment the person opens a view
in kb, on the computer or on the phone, sees the page, can **take over** (to log in,
for example) and **give back**. The agent goes on from there. With no view open no
picture is made.

### Which way, and why

Compared on 2026-12-31 with the documentation of that day, and tried with Chromium
161 on a page of text and on a moving one.

| question | taken | not taken, and why |
|---|---|---|
| who holds the browser | a door in `kb-termd`, in Rust. Chromium is reached over an inherited pipe (`--remote-debugging-pipe`), so it has no port and the agent can really be cut off | **agent-browser** 0.45.1 (Apache-2.0): its stream takes input from everybody at once and has no way to cut the agent off; a second program of 26 MB with a socket that needs no secret. **Playwright's dashboard** (`playwright-cli show`): its pages describe a view and remote input, and no login, no lock on the agent and nothing about a browser of the MCP server |
| how Rust speaks to it | a small codec of our own: JSON messages with a zero byte between them, passed on without reading more than the method | **chromiumoxide** 0.9.1 (February 2026): its changelog names no pipe, and typed commands are of no use to a door that passes on what it does not know |
| which browser | the full Chromium of the system, `--headless` (the new mode), with its sandbox | **chrome-headless-shell**: about half the memory (206 against 449 MB for one page) and the same pictures, but it is the old, separate implementation, and no distribution keeps it up to date with the system. It can still be named with `KB_TERM_BROWSER_BIN` |
| the pictures | JPEG, quality 70 | **WebP** is a third smaller at full size (100 against 150 kB) but costs 7 to 12 points more of a processor, and the protocol does not list it for the screencast (it worked). The header of a picture says its kind, so it can come later |

Both Chromiums leave the open list of a `<select>` out of every picture. So the
list is told as text and the page of kb shows it (`field.kind = "choice"`).
With `--window-size=1280,720` the full Chromium gives a page of 1280 by 577: the size
must be set on the page, not on the window.

No crate is needed for the pipe. The agent's side of the door is `tokio-tungstenite`,
in the version kb-server's tests use.

### The parts

```
agent ── ws, 127.0.0.1:PORT/SECRET ──▶ door in kb-termd ── pipe ──▶ Chromium
page  ── /api/terms/{id}/browser… ──▶ kb-server ── runner.sock ──▶ door
```

- **The door** is one listener for all terminals, on 127.0.0.1 only. A terminal has
  its own secret of 32 hex characters, in the path. A request with an `Origin` is
  refused, and so is any path without a secret that is known and any other user of the
  machine (`/proc/net/tcp` says whose the other end is): an empty 404. The
  port and the secrets are kept in the runner's folder (0600, in memory), so a
  restart of `kb-termd` opens the same door again.
- **The agent is told at the start of the terminal**: Claude Code by
  `PLAYWRIGHT_MCP_CDP_ENDPOINT=http://127.0.0.1:PORT/SECRET`, omp by `browser.cdpUrl`
  in its overlay. A terminal that is older than the switch has no door
  (`old-terminal`). A terminal that starts while no browser can run here gets no door
  either, so its agent keeps the browser it had without kb.
- **What the door does not pass on**: `Target.exposeDevToolsProtocol` (what it puts into a
  page is still there after a take and a new load), `Target.sendMessageToTarget`,
  `Target.attachToBrowserTarget`, `Tethering.*` and `Extensions.*`. `Browser.close` ends
  only the connection of the agent. An agent reaches only sessions of its own.
- **Chromium starts at the first call of the agent**, never because somebody looks.
  It runs in a scope of its own with a memory limit. It ends with its terminal (end,
  pause, restart), and with `kb-termd`, because the pipe closes. A terminal that ended by
  itself is seen within a minute. When only its program has ended, the browser goes as soon
  as no view shows it. kb does not pause a terminal by itself while its browser is watched
  or the person drives it.
- **Which tab is shown**: the one that last got a navigation or an input of the
  agent. While the person drives: the one he is in. A window it opens is followed, and
  when it closes the one that opened it is shown again. If the last one closes while the
  person drives, an empty one opens, so that he can go on or give back.

### The states

| state | what it means | the sentence in the view |
|---|---|---|
| `none` | no browser runs | The agent has no page open. |
| `idle` | open, no call of the agent for 10 seconds | The agent is not using it now. |
| `agent` | the agent drives | The agent is using it. |
| `person` | the person drives, the agent is cut off | You are using it. The agent waits. |
| `gone` | it ended without being asked to: `crashed`, `memory`, `not-started` | The browser stopped. |

In `person`, a view that is not the one that took over says: *You are using it in
another place.*

| from | to | who, and how |
|---|---|---|
| `none`, `gone` | `agent` | the agent, by a call |
| `none` | `gone` | nobody: it did not start |
| `idle` | `agent` | the agent, by a call |
| `agent` | `idle` | time: 10 seconds without a call |
| `agent`, `idle` | `person` | the person: take over |
| `person` | `person` | the person takes over in another view; the earlier hold is over, and `person_since_unix` is another one |
| `person` | `idle` | the person: give back. **Nothing else does**: no time limit, no closed view, no agent |
| `idle` | `none` | time: an hour without a call, a view or a hold, and only if the person never drove it |
| any but `none` | `none` | the person: forget; the terminal ends; `kb-termd` restarts |
| `agent`, `idle`, `person` | `gone` | nobody: it crashed or took too much memory |

**Take over**, in this order: the hold is set, so new calls are refused; the
connections of the agent are closed, so running calls end at once; the shown page is
loaded anew, so that what the agent left listening in it is gone. The last step is
left out when it could lose something (the page came from a form, or a field of it
is filled); then `reloaded` is `false` and the view offers **Reload page**. A call
of the agent gets `BROWSER_HELD_WORDS` on the socket, as the error of the call, and
after it the target of the page, because omp has to open it again by that name.
`/json/version` answers 200 all the while and starts nothing: with an error there
Playwright shows its agent a number and not the sentence (tried with its MCP server on
2026-12-31), and omp takes the browser for dead. `/json/list` answers 423.

**Give back**, in this order: password and one-time-code fields are emptied in all
tabs and in all frames, also those of other sites, and also those that were a
password before *show password* was pressed; it is checked; only then the hold ends
and the door opens. If one cannot be emptied, nothing changes (`browser-not-emptied`).

**The logins.** Every browser has a new folder (0700) that is deleted when it closes.
*Remember on this project* only changes what happens then: the folder is moved to the
project's place. So it can be pressed after the login. The next browser of the
project starts there, unless another terminal has it (`elsewhere`). *Forget* closes
the browser and deletes both. Neither folder is ever in a backup.

### Ops of the runner

One JSON line each, as the other ops; the types are in `wire/browser.rs`.

| op | fields | answer |
|---|---|---|
| `browser_status` | `id` | `BrowserStatus` |
| `browser_take` | `id`, `view` | `BrowserTakeData` |
| `browser_give` | `id`, `hold` | `BrowserGiveData` |
| `browser_input` | `id`, `hold`, `seq`, `page`, `events` | `BrowserInputData` |
| `browser_keep` | `id`, `keep` | `BrowserStatus` |
| `browser_forget` | `id` | `BrowserStatus` |
| `browser_view` | `id`, `w`, `h` | `BrowserViewData`, then the connection is the view |

After its ok line `browser_view` speaks the envelopes of `stream` (length, kind,
body), without a viewer id in the body: text is a `BrowserServerFrame` or a
`BrowserClientFrame`, binary is a picture. A row of `list` carries `browser` while one
runs, so the page needs no question of its own to show that there is one.

### Routes

All below `/api/terms/{id}/browser`. Each begins with the terminal gate, then `[terminal]
browser`, then the id, then the size and the shape of the body; only then the runner is
asked. Every answer is `no-store`.

| route | gate | body | 200 |
|---|---|---|---|
| `GET`, the path itself | `gate_read` | | `TermBrowserStatus` |
| `POST /take` | `gate` | `TermBrowserTake` | `TermBrowserTaken` |
| `POST /give` | `gate` | `TermBrowserGive` | `TermBrowserGiven` |
| `POST /input` | `gate` | `TermBrowserInput` | `TermBrowserDone` |
| `POST /keep` | `gate` | `TermBrowserKeep` | `TermBrowserStatus` |
| `POST /forget` | `gate` | none | `TermBrowserStatus` |
| `POST /ticket` | `gate` | none | `{"ticket"}` as for the terminal |
| `GET /ws?ticket=&w=&h=` | as the terminal socket | | the view |

The ticket is of the table there is, with what it is for: one for a browser never opens
a terminal, nor the other way round.

**Input.** One request at a time. What happens meanwhile is put together and goes with
the next, wheel steps added up. `seq` counts from 1 at each take. When an answer gets lost
the same batch is sent again with the same number: it is done once. A batch that the runner
refuses with `browser-page-changed` or `browser-out-of-order` has used its number as well: the
next one has the next, and is taken. Sent again it is refused again. `x` and `y` are parts
of the picture (0 to 65535), so neither the zoom nor the size of a picture matters. `page`
names the page the person saw: an input for another one is refused, and what is left of
a batch when a new page comes up is dropped (`done`). The runner drops nothing else.

### The socket

Page and daemon, and unchanged between daemon and runner. Text frames are JSON, binary
frames are pictures.

| direction | frame | when |
|---|---|---|
| to the page | `{"t":"state","view","here","status"}` | the first frame, and at each change |
| to the page | a picture | when something on the page changed, and the first at once |
| to the runner | `{"t":"size","w","h"}` | the room for the picture changed or a zoom ended, at most twice a second |
| to the runner | `{"t":"got","frame"}` | that picture is on the screen |

- **A picture**: 16 bytes, then the JPEG. Big-endian: version `1`, kind (`1` is
  JPEG), two zero bytes, `frame` u32, `page` u32, `css_w` u16, `css_h` u16. A page skips a
  kind it does not know, and says `got` for it.
- **Order**: a `state` with a new `page.n` comes before the first picture of that
  page. A picture whose `page` is not the one of the last `state` is not shown.
- **Pace**: at most 6 pictures a second for a terminal, one at a time for each view. While
  a view has not said `got` the runner keeps the newest one only.
- **The socket stays open in every state**, `none` too: the view waits for the agent.
- Keepalive is the ping of the terminal socket, every 25 seconds.

| close code | why | what the page does |
|---|---|---|
| 1000 | the terminal ended | says so, stays |
| 1001 | no life sign for 75 seconds | connects again with a new ticket |
| 1008 | a text frame that is none of the two, or too long | shows an error; a bug |
| 1011 | the runner is gone | connects again, slower each time |
| 1012 | the daemon restarts | connects again |
| 1013 | no `got` for 30 seconds | connects again when it is visible |

Before the upgrade the answers are those of the terminal socket: 404, 403, 400, 503 when 12
browser sockets are open, then what the runner refuses. A lost socket changes nothing about
who drives. The page keeps the hold in memory; after a reload it has none, and the person
presses **Take over** again.

### When it is refused

The runner's sentence is what the person reads. The problem type is
`urn:kb:errors:terminal-` and the code.

| code | status | sentence |
|---|---|---|
| `browser-off` | 409 | The browser is switched off on this machine. |
| `browser-missing` | 409 | No Chromium was found on this machine. |
| `browser-no-sandbox` | 409 | Chromium cannot protect itself on this machine, so kb does not start it. |
| `browser-old-terminal` | 409 | This terminal was started before the browser was switched on. Restart it. |
| `browser-not-open` | 409 | The agent has no page open now. |
| `browser-not-driving` | 409 | You are not driving any more. Press Take over. |
| `browser-page-changed` | 409 | Another page came up. Look at it, then go on. |
| `browser-out-of-order` | 409 | Something you typed got lost. Check the field. |
| `browser-not-emptied` | 409 | A password is still in the page. Reload the page, then give back. |
| `browser-in-use` | 409 | Another terminal is using these logins now. |
| `browser-too-many-views` | 409 | The browser is open in too many places. Close one. |
| `browser-no-answer` | 503 | The browser does not answer. |
| `browser-disabled` | 404 | The browser is switched off in kb. |
| `runner-too-old` | 409 | kb-term on this machine is too old for the browser. Update it. |

`GET` is never refused for the first four: they are the word `setup` of a 200. A daemon
that is too old has no `terminal.browser` on `GET /api/identity`; the page then offers no
browser.

### Limits

| what | how much |
|---|---|
| pictures | 6 a second, 1,000,000 bytes each; one that is larger is made again with less quality |
| size of a view | 160 to 2560 device pixels each way, never more than the page has |
| views | 3 for a terminal, 12 for the daemon |
| browsers | 4 at a time (`KB_TERM_BROWSER_MAX`); one more is refused to the agent in words |
| memory | 2 GiB for one browser; then it is `gone`, `memory` |
| one input | 32 events, 16 KiB of text, a body of 112 KiB; a wheel step 4000 pixels |
| other bodies | 1 KiB |
| a text frame of the page | 256 bytes |
| the address that is shown | 512 characters: scheme, host in ASCII and path, never the query |
| a list to choose from | 200 entries of 100 characters |
| waiting for the runner | 20 seconds for take, give, input and forget |

### The settings

| where | setting | default |
|---|---|---|
| daemon | `[terminal] browser` | `false` |
| runner | `KB_TERM_BROWSER`, `--browser` | `false` |
| runner | `KB_TERM_BROWSER_BIN`, `--browser-bin` | the first of `chromium`, `chromium-browser`, `google-chrome-stable`, `google-chrome` that is one; where AppArmor limits sandboxes, one that surely has its own comes first |
| runner | `KB_TERM_BROWSER_MAX`, `--browser-max` | `4` |

Both switches must be on. kb never downloads a browser and never starts one with
`--no-sandbox`. `kb-term doctor` has one row, `browser`: which one was found and its
version, or what is missing. When a Chromium itself says that it has no sandbox here, the
runner takes the next one of the list and believes the first until it is restarted. Without a browser it looks again after a minute.
A Chromium from a snap cannot use the folder (`~/.cache/kb-term/browser`, or below
`XDG_CACHE_HOME`); take the package of the system.

### What stays private, and what is no wall

Pictures, addresses and what is typed pass through and are kept nowhere: no log line, event,
index, capture or file has them, and no error repeats them (an error of the JSON reader
quotes its input, so it is not passed on). Of a take and a give back one log line says the
terminal and the time. The words of the page are untrusted text and are shown as text. The text
field of kb is a password field when the page's is one, and keeps no draft and no history.
Chromium itself writes into its folder what any browser does (cookies, history and cache of
the sites): that folder is what is deleted or remembered.

- **A wall for the agent's own tools**: while the person drives, the browser cannot be
  reached with them.
- **No wall**: the agent has the same user on the machine. It can start another browser
  and it can read a folder with kept logins. With intent it can also do what kb does: speak
  to the socket of `kb-termd` or to kb itself as the page does, use the door of another
  terminal, or read the memory of a program, also while the person drives. The door keeps
  out an agent that works with its tools, not one that wants to get around it.
- **No wall**: after the give back the agent can do on that site what the person can.
  Beside the button at a login the view says: *After this the agent can act here in your
  name.*

### What it cannot do

- A field in a **closed** shadow root is not seen: its kind is not told, and it is not
  emptied. Its page still gets what is typed.
- While the person drives, a window of the page that asks something is answered for him:
  a notice with OK, a question with Cancel. No picture shows it.
- No dragging, no right button, no upload of a file, no sound.
- A kept login loses its session cookies, as in any browser that is closed: a site that
  uses only those asks again.
- The new load at a take ends what the agent left in the page. A service worker of the
  site, or another tab of the same site, is not looked at: only the shown page is loaded anew.
- A one-time code is known by the name of its field. A field with a name that says nothing
  is a text field: it is shown in letters and not emptied.

### The view

It lies over the page of its terminal, which stays connected under it.

| what | how |
|---|---|
| the ways to it | **Open** in the Now tab while a browser is open; **Open the browser** at a question that says *kb browser*, over the terminal and in the lists; the address |
| always there | the sentence who drives, **Take over** or **Give back**, **Close**, the address of the page as plain text (never a link), **Logins** |
| typing | one text field of kb. On a computer it has the keyboard as soon as the person drives, and after every click. A phone opens its keyboard when the field is tapped, and has keys for the page before, the next field, Backspace and Enter |
| when text goes | at once. An accent or a word that is still being put together goes when it is whole, or before anything else is done. A correction goes as Backspace and text |
| keys | while the field has the focus Tab, Esc, Enter, the arrows up and down and Alt+Left go to the page; Backspace and the other arrows only while the field is empty. **F6** goes to the buttons and back. Esc on a button closes the view |
| dots | when the field of the page is a password or a code; and on a page with a login from a tap, Tab or Enter until the page says which field has the focus. What was typed under dots is never shown in letters |
| fingers | a tap taps; one finger moves the zoomed picture and, at its edge, scrolls the page; two fingers zoom; a button zooms with one finger |
| logins | *Remember on this project* and **Forget**, which asks first |

- **Closing gives nothing back.** The person drives until he gives back; the Now tab goes on
  saying so. Opened again without a reload the view still has the hold.
- **A hidden page has no connection**, so nothing is made for it.
- News of the socket that are older than a take are told apart by time: for 3 seconds after
  it, a `state` that does not know it yet is kept back.
- An input without an answer is sent again after 0.3, 1, 2, 4 and 8 seconds, then given up with a
  sentence. **Give back** first waits, 10 seconds at most, for what was typed.
- The field asks the browser and password managers not to remember. A browser can still offer
  to save a password: that is its own question, and kb cannot stop it.

### When the agent needs the person

It asks as it asks everything else, with its question tool, and says **kb browser** in the
question: *Please log in to the shop in the kb browser.* A question with these words, in a
terminal whose browser is open, gets a button that opens the view. The view has an address of
its own, `/terminals/<id>?browser=1` (`browser=<id>` for the second of two on the page). The
skill `kb-browser` (plugin `kb-memory`, for Claude Code and omp) says when to ask, and that
omp then opens the page again with `browser.open({target})`.

## Running the commands of an answer

`crates/kb-term/src/wire/runs.rs` and `crates/kb-server/src/terminal/runs.rs` hold the
shapes, and `crates/kb-term/tests/golden-runs` keeps both in step. The runner's part is
`crates/kb-term/src/runner/runs.rs`, the routes are in
`crates/kb-server/src/terminal/runs_routes.rs` and `runs_ws.rs`. A runner that has the ops
lists the capability `runs`.

An answer often ends with commands for the person: a login, a build, a deploy. The person
runs them from the answer. They run in a small terminal of their own under the block, so a
password, a question or a pager works. The agent takes no part in it: it is not told that
kb can do this, it does not see the commands run, and it gets the result only when the
person puts it into a message.

### On the page

One component (`web/src/terminal/convview/RunBox.tsx`) serves the Conversation view over a
terminal, the phone's and the conversation panel. It is there for the finished answers of
the agent: not in the turn that is still being written, not in a thinking row, not in the
turns of a subagent.

**Which blocks.** A block whose language is `sh`, `shell`, `bash`, `zsh` or `console` has a
**Run** button under it. `console` and a block whose first line has a `$ ` or `% ` in front
show a terminal: the lines with a prompt are the commands, the others are their output. A
block without a language has a quieter button when each of its lines starts with a shell
builtin or with a program of that machine, at least one is a program, and it does not read
like a sentence (`make sure to`), a list of bare words or an `import`. The page asks the
machine for the names, and for nothing else of the block. It asks for none when the block
cannot be commands anyway, and never for a word that looks like a key or a password (long,
or digits among letters of both cases).

**What is run.** Each line is a command of its own. Blank lines and comment lines go, a
leading prompt goes, and a line that ends with a backslash is joined to the next. A block
that cannot be split (a heredoc, an open quote, a loop over several lines, a function) is
one script and stays as it stands.

**Two presses.** The first shows the exact commands with their numbers, a tick for each when
there are several, and the folder. **Run now** is the second. A double click, a held key and
a press in the first half second do not count as the second. Escape and **Cancel** take the
question back. What runs is what was shown, without the commands that lost their tick.

**The small terminal** stands under the commands. On the computer the person types in it; F6
moves the keyboard to the buttons. On the phone a field stands under it, with the arrow keys,
Tab and Escape beside it; for a password the field hides what is written. What is typed goes
to the program and is kept nowhere.

**After it.** A failure offers **Go on from command 2**, and **Leave it out, go on from
command 3**. Both show what is left and need the second press. When the shell has ended, only
**Start again** is there. **Give the result to the agent** puts how it ended and the end of
the output into the message: the last 200 lines. Only in the message field of an omp terminal
it is the last 86, because omp asks what to do with a longer paste. The person reads it, changes it and sends it with the normal
Send; it then stays written in the conversation. **Close** takes the small terminal away.
Ending the terminal ends its runs too, and its question says so.

**A value that kb covered.** The page has the text after the secrets scrub. Where that put
`[masked]` or `[redacted:…]` in place of a value, the block has no Run and says so: the
program would get the marker instead of the value.

**A character that is not what it seems.** A character that cannot be seen stops the run: its
code stands in its place, and Run, Copy and Quote are not there. A letter of another alphabet
that looks like a Latin one, and a dash or quote that is not the shell's, has its code behind
it and can be run.

The page asks for the list of runs once a second while a command is at work and the page is
on the screen, otherwise when the view opens and when the page comes back. The screen is not
one of the terminals the tab keeps: it lives while it is on the page and comes back from the
machine.

### What a run is

- **One shell**, `sh`, `bash` or `zsh`, in the folder the terminal was started in. The
  commands run in it one after the other, so `cd` and `export` carry over to the next.
- **Ctrl-C starts nothing.** Whoever pressed it, the shell ends with the command that got
  it, also when that command took it and ended well, as many servers do. What stands after
  it is not run.
- **It stops at the first command that fails**, and its shell waits. The run can go on
  from that command or from a later one, with the same folder and variables. When the
  shell itself has ended (`exit`, `set -e`, Ctrl-C) there is nothing to go on in: the run
  can only be started again. A bare `continue` or `break`, copied out of a loop, is a
  failure of its step.
- **A script** is one step, byte for byte as it stands in the answer.
- **Before anything runs** the shell reads every step without running it (`-n`). A
  command that is not complete refuses the whole run.
- **The shell is neither a login nor an interactive one**: no aliases and no functions of
  a profile. Its environment is the allow-list of a pane, without `KB_TERM_ID` and without
  anything of an agent. Only `PATH` also comes from the login setup of the person, and the
  lookup of names asks that same `PATH`.
- **The steps are files** of mode 0600 in the folder of the run, never arguments of a
  process.

### Where it lives

A run is a tmux holder like the one of a terminal, but in a run dir of its own,
`<run-dir>/runs`, behind a second runner inside `kb-termd` that only the `run_*` ops
reach. Under systemd its units are `kb-run-<id>` and `kb-run-tap-<id>`, both transient. So
no list, search, capture, pause, restore, record, notification or `kb-term ls` meets one,
and it does not count as a terminal.

| what happens | what becomes of a run |
|---|---|
| the page is reloaded, or another device opens the terminal | it goes on, and its output is there |
| the daemon or `kb-termd` restarts | it goes on |
| the person ends the terminal, or removes one that no longer answers | its runs are stopped and closed |
| the terminal ends by itself or is paused | its runs stay until they are closed |
| the machine restarts | it is gone, and so is its output |
| it ended 24 hours ago | it is closed |

### A password

`password` is true while a command is at work, its terminal does not show what is typed,
and still takes whole lines (`ECHO` off, `ICANON` on), for 300 ms. A pager and an editor
take single keys, so they do not count. This is a look at the settings of the terminal
line. The runner never reads what is typed, does not keep it and cannot tell a password
from another hidden answer.

### Stop

Stop types Ctrl-C into the terminal: that reaches the program in front also when it runs
as another user. After 3 seconds the runner signals what is left (TERM, then KILL) and
then takes the terminal away. A program that would still not end (one of another user) is
told as `still_running`. A program that left the session of the run (`setsid`, a daemon)
is not counted and goes on. A run has no time limit.

### The ops of the runner

| op | fields | answer |
|---|---|---|
| `run_programs` | `names` | `RunProgramsData` |
| `run_start` | `id`, `block`, `shell`, `script`, `steps`, `cols`, `rows`, `look`? | `RunData` |
| `run_list` | `id` | `RunsData` |
| `run_go` | `id`, `run`, `from`, `steps` | `RunData` |
| `run_stop` | `id`, `run` | `RunData` |
| `run_close` | `id`, `run` | `RunCloseData` |
| `run_size` | `id`, `run`, `cols`, `rows` | `{}` |
| `run_text` | `id`, `run` | `RunTextData` |
| `run_stream` | `id`, `run`, and the fields of `stream` | as `stream`, then the connection is the terminal |

`run_go` names the texts again. When they are not the ones of the run, it is refused: what
runs is what was confirmed.

### The routes

Below `/api/terms/{id}/runs`. Each checks its gate first, then `[terminal] exec` (off, the
default: a 404 `urn:kb:errors:terminal-exec-disabled`), then the ids and the body.

| route | gate | body | answer |
|---|---|---|---|
| `POST /programs` | `gate` | `{"names":["a","b"]}` | `TermRunPrograms` |
| `GET`, the path itself | `gate_read` | | `TermRuns` |
| `POST`, the path itself | `gate` | `TermRunStart` | `TermRun` |
| `POST /{run}/go` | `gate` | `TermRunGo` | `TermRun` |
| `POST /{run}/stop` | `gate` | none | `TermRun` |
| `POST /{run}/close` | `gate` | none | `TermRunClosed` |
| `POST /{run}/size` | `gate` | `TermRunSize` | `{}` |
| `GET /{run}/text` | `gate_read` | | `TermRunText` |
| `POST /{run}/ticket` | `gate` | none | a ticket for the socket of this run, and for no other |
| `GET /{run}/ws?ticket=` | as the terminal socket | | the terminal |

The socket has the query, the frames and the close codes of the
[terminal socket](#seed-late-join-resume); its `hello` names the harness `run`. The daemon
puts nothing of it on the event bus, and typing there is not typing to the agent.

`text` is the end of the output, at most 200 lines and 7 KiB, so that a message with it
stays under 8 KB. The daemon takes out the secrets it knows by their form, as it does for
the live conversation. A secret of another form stays: the person reads the text before it
is sent.

### When it is refused

The runner's sentence is what the person reads. The problem type is
`urn:kb:errors:terminal-` and the code, the status is 409.

| code | sentence |
|---|---|
| `run-no-shell` | This shell is not on this machine. |
| `run-syntax` | Command 2 is not complete or has a mistake in it. Nothing was started. |
| `run-too-many` | 3 commands are running already. Stop one, or wait until it ends. |
| `run-too-many-open` | Too many small terminals are open. Close one first. |
| `run-tap-too-old` | kb-tap on this machine needs an update to run commands here. |
| `run-shell-gone` | The shell has ended, so its folder and variables are gone. Start again. |
| `run-changed` | The commands are not the ones that were confirmed. Look at them again. |
| `run-at-work` | A command is still running here. |
| `runner-too-old` | kb-term on this machine needs an update to run commands here. |

### Limits

| what | how much |
|---|---|
| runs with a command at work | 3 for the runner |
| runs that are open, the finished ones too | 12 for the runner |
| commands of a run | 20, each one line of at most 2000 bytes, 32 KiB together |
| a script | 32 KiB |
| names in one lookup | 64, each at most 64 characters, no paths |
| sockets | 12 for the daemon |
| the body of a start and of a go on | 80 KiB; of a lookup 8 KiB; the other bodies 1 KiB |

A command holds no control character but tab (a script may have line breaks) and none of
the characters that change how a line reads without being seen: what is not drawn, and every
space but the usual one, which a shell takes as a part of the word. The list is the one of
[`exec`](http-api.md), and the page, the daemon and the runner compare it in their tests.

## Alternate-screen programs

A full-screen program (an editor, a pager, an agent UI) switches the pane to the
alternate screen and often turns on mouse tracking. The web terminal tracks that
state from the stream itself (the viewer watches `?47/1047/1049` and the
`?9/1000/1002/1003/1006` set and reset sequences; it is module-local viewer
state, never the query cache). A synthetic program (`alt_tui.py` in the
kb-term fixtures) that paints every input event it decodes is driven through the
real stack by the terminal-stack e2e, which is where the behaviour below was
observed.

What works, as observed on the real stack (tmux with `mouse off`, the tap,
`kb-termd`):

- **Wheel over the grid** reaches the program as SGR wheel reports (button 64 up,
  65 down) at the cell under the pointer.
- **Wheel over the panel chrome** (outside the grid) becomes wheel reports at the
  middle of the grid while mouse tracking is on. With tracking off it is a no-op
  and the event is not trapped; the covered normal-screen scroll-back is never
  scrolled.
- **Click** reaches the program at the clicked cell (press and release).
- **Resize** (a grid change) repaints the program at the new size.
- **Bracketed paste** reaches the program as one paste.
- **Leaving the alternate screen** gives the wheel back to scroll-back. A program
  that dies without resetting its mouse modes does not leave the main screen in
  mouse mode: the viewer clears mouse tracking after a `?1049l`.
- **Phone**: on the alternate screen a one-finger drag (and its momentum) sends
  wheel reports at the touch cell when mouse tracking is on, otherwise PgUp/PgDn
  (one per half screen of travel); a still tap is a click report (on a picture
  it also opens the viewer). A long press
  does not open Read there: it says Read is unavailable in a full-screen program.
  Over an agent launched full screen it says instead that the agent scrolls its
  own history and, for omp, to open the Conversation.
- **Selection**: with mouse tracking on, the program owns the mouse. Shift-drag
  selects (Option-drag on a Mac); the header caption says so once.
- **Clipboard**: an OSC 52 copy from the program is written to the clipboard only
  inside the usual 10 s window after the viewer last typed (mouse reports count
  as typing).

Known limits:

- **Join and reload mid-alt.** A viewer that joins (or reloads) while the program
  is idle on the alternate screen is seeded with the pane's real mouse tracking
  (`1000`, `1002` or `1003`) and encoding (`1006`), bracketed paste and focus
  reporting (from the live twin), in the seed's mode tail after the alternate-screen composition. The
  reseed (a tap restart, a pause) reads the same state from tmux
  (`mouse_standard_flag`, `mouse_button_flag`, `mouse_all_flag`,
  `mouse_sgr_flag`, `bracket_paste_flag`; tmux 3.7c has no focus-reporting
  format, so a reseed does not restore `?1004`). Mouse modes are restored
  only while the alternate screen is active; a main-screen seed never carries
  them. This needs the runner release that ships this change; an older runner
  still seeds without the mouse modes, and the wheel and click then reach the
  program only after it enables them again (many programs do on a resize or a
  key).
- Except for an omp launched [full screen](#omp-full-screen-renderer), the
  Conversation view shows only its bar while a program is on the alternate
  screen (it says why and comes back when the program ends), and Find and Read
  cover only the visible screen (Read is refused on a phone).
- tmux with `mouse off` is the pinned configuration; the viewer's reports pass
  through the hidden control-mode client unchanged.
- Programs that repaint without `?2026` synchronized output may flicker.

## Claude full-screen renderer

Claude can render on the alternate screen (its own full-screen renderer, with
its own scroll, selection and mouse handling). kb-term keeps the classic
main-screen renderer as the default, because the Conversation view, the live
tail, and Read and Find over scroll-back all work from the main screen's
scroll-back. (omp has the same choice, with less to give up: see
[omp full-screen renderer](#omp-full-screen-renderer).) A Claude terminal can
be launched with `renderer: "fullscreen"`
instead (the launcher's "Full screen (Claude)" choice, desktop dialog and phone
sheet alike). The option is a closed enum (`classic` | `fullscreen`), for Claude
never combined with a handoff (a handoff into Claude always stays classic), validated
at the route and again at the runner, and it never takes a free-form env
variable: the profile owns both `CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN` and
`CLAUDE_CODE_NO_FLICKER`.

- **What it gives up**, per terminal: the Conversation view (its title-bar icon
  and its More row are disabled with the reason "Not available: Claude was
  started with its own full-screen renderer", and the phone's reading slot stays
  Read mode), the live tail, and Read and Find over scroll-back. A full-screen
  terminal wears an "Own screen" chip in its header and an `own screen` mark on
  its desktop hub row and its row in the terminals column's list. The launcher
  keeps the programs' own words, "Full screen".
- **Persisted and listed.** The renderer is recorded as the tmux option
  `@kb_renderer` (only for `fullscreen`; absent means classic) and rides the
  terminal list as `renderer`, so a reload, another tab and the hub know it.
  Restart and Duplicate from the hub keep the terminal's renderer.
- **Version skew.** The runner reports the renderers it can launch in its
  `ping` reply (`launch_renderers`), and for which harnesses it takes
  `fullscreen` (`fullscreen_harnesses`); the daemon relays both on the terminal
  list. The launcher offers the choice only for a harness that is listed, and
  for Claude alone when the runner lists `fullscreen` without saying for whom,
  so against an older runner there is no choice
  and no error; a `fullscreen` launch that reaches an older runner anyway is
  refused with problem type `urn:kb:errors:terminal-renderer-unsupported`
  (409). A newer runner behind an older daemon sees an absent field, which is
  classic.
- **tmux focus events.** Claude prints a hint line when tmux `focus-events` is
  off. The pinned configuration deliberately does not turn it on; the hint is a
  known cosmetic limit of this renderer.
- **Not measured yet** (follow-ups): the copy path of a selection made inside
  full-screen Claude (a native tool, the tmux paste buffer or OSC 52), `claude
  -r` under the full-screen renderer, and a crash exit without resets (the tap
  does reset the mouse modes on a leave-alt).

## omp full-screen renderer

omp 19.3 and newer can draw on the alternate screen and scroll its own
transcript (`tui.screen: fullscreen`). A viewer that joins then needs one screen
and no history, and a change of the grid repaints one screen instead of
reprinting the whole session in every viewer. kb-term keeps the classic renderer
as the default.

**To try it:** press New session, then New project, **Use a folder that is there**, choose omp,
tick **Full screen (omp)**, launch.
A handoff into omp has the same box beside **Open in terminal**. The option is
the one of Claude (`renderer: "fullscreen"`, checked at the route and again at
the runner), so it is recorded, listed, saved with a launch and kept by Restart
and Duplicate in the same way; a handoff into omp may carry it. An omp that is
too old does not know the setting and starts as usual, still marked "Full
screen": the launcher names the version it needs, and `kb-term doctor` shows the
one that is installed.

**What kb sets.** Three keys under `tui:` in the private overlay of that one
launch. Your own omp settings are neither read nor written. As with every
overlay key, `/settings` cannot change them in that session.

| key | why |
|---|---|
| `screen: fullscreen` | the renderer itself |
| `fullscreenMouse: true` | a viewer sends the wheel, and a finger's drag on a phone, as mouse reports; without them the browser's terminal turns a wheel into arrow keys, which walk through your old prompts |
| `exitTranscript: true` | an omp that ends by itself writes its transcript to the normal screen, so the ended terminal can still be scrolled, searched and read |

The last two are omp's defaults; they are set because your own settings may say
otherwise. The rest is left to you: `tui.wheelLines` (0, the default, scrolls
further the faster the reports come, up to six rows for each; 1 makes the text
follow the finger on a phone), `tui.copyOnSelect` and `tui.scrollbar`.

**What stays, what is different**

- **The Conversation view stays**, live tail included: it reads the session's
  file, not the screen. omp keeps its prompt, approvals and questions at the
  bottom of the alternate screen, so the strip under the reader works as on the
  normal screen. A picker that omp opens over its whole screen shows only its
  last rows under the open reader; close the reader to use it.
- **Find and Read** work from the terminal's scroll-back, and there is none.
  Find searches the visible screen, Read on the phone does not open, and both
  say why and point to the Conversation. omp's own search is Alt+/.
- **Scrolling** is a round trip to the host for every step: the wheel, a drag,
  PageUp and PageDown, Ctrl+Home and Ctrl+End. Shift+drag still selects in the
  browser (Option+drag on a Mac).
- **A tap on a phone** is omp's click, but on an address it opens the address: omp does
  nothing with a click there.
- **State, needs-you, the choice bar and answers from the list** work as before.
  The state comes from omp's own reports. An answer is read from what the
  terminal shows now, on either screen, and a question that is not whole on the
  screen is still not answered from outside.
- **Search over all terminals** covers the visible screen and whatever was on
  the normal screen before omp started.
- **At the end.** The transcript is written when omp quits by itself (`/exit`,
  Ctrl+D). An omp that crashes writes none, and End removes the terminal with
  what it shows, as always. The session's file has it in every case.
- A `tui.screen: fullscreen` in your own settings also applies to a classic
  launch. kb does not know of it then, and treats omp as any other program on
  the alternate screen.

**Measured** (omp 19.9.0): wheel reports move the text; press, drag and release
copy the selection through OSC 52; a change of the grid from 120x40 to 90x30
redraws about 4 KB in full screen and about 19 KB in the classic renderer with
500 rows of history.

**Not measured yet:** pictures while the transcript scrolls, two viewers on one
full-screen omp, and the transcript written at the end.

## Light or dark

A program in a terminal can ask what its background is, and can ask to be told
when that changes. A terminal in kb has a **look** for this, `light` or `dark`:
a caller names it at launch, at a resume and with `PUT /api/terms/{id}/look` later.
The web app does all three ([Terminal colours](#terminal-colours) says when), and
`kb-term new --look light|dark` names it at launch from a shell on the host (without
the flag: no look, everything is dark). Only the
word travels. The colours each word stands for are in one place in the runner
(`ResponderCfg` in `crates/kb-term/src/responder.rs`):

| look | text | background |
|---|---|---|
| `dark` (and a terminal without a look) | `#d4d4d4` | `#1e1e1e` |
| `light` | `#1c1b19` | `#f3f1ec` |

Other colours given to `kb-termd` (`--responder-fg`, `--responder-bg`,
`--responder-dark`) take the place of the pair of their own look. There is one
pair per look, not one per style: a program only needs to know on which kind of
background it draws.

- **What a program is told.** Before the harness starts, the runner stores the
  two colours as the pane's own report in tmux (`refresh-client -r`, through the
  anchor). tmux answers every colour question of the pane from that report,
  whatever clients are attached, and keeps it when the tap or the anchor starts
  again. The tap reports no colours of its own. On a change the runner sets the
  answers of the anchor and of the hidden viewers, stores the new report, and
  only then lets the anchor say `CSI ? 997 ; 1 n` (dark) or `; 2 n` (light).
  tmux passes that on once to a program that turned mode 2031 on, and to no
  other. The look a terminal already has sends nothing. The word is stored last:
  when a step fails (tmux did not answer in time, or the anchor is gone), the
  PUT is an error, the row keeps its old look, and the next PUT does it all
  again. An anchor that is gone comes back when the runner starts again. The
  runner then stores the report of the look once more.
- **Which programs follow.** A launch with a look starts Claude with
  `--settings {"theme":"auto"}` and gives omp both theme slots (`titanium`,
  `light`) in its private overlay. This holds for that one session: nothing is
  written to your own settings. `own_theme: true` at launch leaves both on what
  you set there. Codex, Grok and OpenCode are started as before. A handoff into
  Claude passes the wish on in `KB_TERM_AUTO_THEME`, and the `kb` on the host
  adds the setting; an older one ignores it, so such a row does not say
  `look_follows`.
- **Where it is kept.** `@kb_look` (and `@kb_look_follows`) on the holder, and
  `look` in `launch.json`, so a paused terminal comes back as it was, unless the
  page that resumes it names another one. The daemon
  remembers what a page said last, in memory, for launches no page asks for
  (timers, ideas, dispatch); after a restart of kb those have no look until a
  page speaks.
- **Older versions.** A runner that has this lists `launch_look`. An older one is
  never sent a look at launch and answers the PUT with 409
  `terminal-runner-too-old`; `kb-term new --look` says so and starts nothing. An older daemon sends none: everything is dark, as
  before.
- **Colours of Claude.** Inside tmux Claude uses 256 colours unless told
  otherwise, and the soft backgrounds of its light diffs turn grey there. The
  profile sets `CLAUDE_CODE_TMUX_TRUECOLOR=1`, with or without a look.

**Measured** (tmux 3.7c, Claude Code 2.1.358, omp 19.8.15, no login and no
prompt): omp redraws within 0.1 s of a change. Claude waits about 2 s, and two
changes inside that time can be missed as one.

**Limits.** Choosing a theme with `/theme` in Claude ends the following in that
session and is written to your own settings, as always. A terminal started before
this, or without a look, can be given one, but its program may not listen. After
a reboot of the host the launch records are gone, so a resumed terminal has no
look. Not tried: a change while an answer is being written, very long transcripts,
and a real handoff.

## Known limits and unverified

- **Seed fidelity.** The state-restore tail is verified at the level of the
  compatibility matrix in the tap tests, not for every program. Residual
  wide-character and emoji width drift between xterm and tmux exists for
  post-Unicode-11 emoji. Links and extended underline styles present at join
  time are lost for rows already in the buffer; new output renders them
  normally.
- **Query stripping is best effort.** A query padded past a hold-back cap passes
  verbatim; the anchor's responder is the backstop.
- **Pictures.** A terminal that has shown a picture draws its text without the
  4.5 contrast floor until it is reset or this tab lets go of it (see
  [Pictures](#pictures)).
  Pictures are lost while the tap is down until the program redraws; a same-id
  retransmit with different bytes rewrites older rows; IIP and SIXEL are stubbed
  and not drawn; kitty direct placement from other programs is dropped; kb-term
  draws omp's kitty placeholders only.
- **Local mirror, T4 result (as measured).** On a 201x48 zellij pane over mosh,
  the mirror stand-in (a synthetic stream imitating the mirror, not the shipped
  client) showed the seed reachable from L000001, 0 duplicates and 0 missing in
  order, after 3 framed rebuilds, **but the dump ended at L002714 of 3300 total**,
  so the tail was **not** verified; the cause of the missing 586 lines is
  unknown. The stand-in's checker now fails when the highest line is below the
  expected total. The re-check on the operator's machine is **pending**: no
  result is recorded. A larger `scroll_buffer_size` and Shift+Enter through omp
  are **not yet checked**.
- **Long sessions.** Reprint cost with `display.collapseCompacted: false` grows
  with the transcript; not measured at long-session sizes.
- **Phone:** see [Phone](#phone). Real devices are not verified.
- **Full screen.** CI drives the cover alone (Keyboard Lock removed) and a
  best-effort native path in Chromium. Desktop Firefox is not in CI: with 162 on
  Linux, headless, this module was driven by hand once (the bars stay away at the
  edges, a short Esc reaches the page, a held one exits). **Not verified:** a
  real Esc key in native fullscreen with an agent behind it, desktop
  Safari, Android Back leaving fullscreen first, and any real phone. The
  Keyboard Lock call is best effort and its outcome is not observable in CI.
- **WebGL.** The pixel probes run on a software GL implementation in CI; real GPU
  output is not verified. At a device pixel ratio above 1, CI needs a real
  `--force-device-scale-factor` rather than Playwright's emulated factor.
- **Pins.** tmux 3.7c is pinned; the tap's xterm packages are pinned
  (`@xterm/headless` 6.0.0, serialize add-on 0.14.0, graphemes add-on 0.4.0,
  unicode11 add-on 0.9.0 in the tap; `@xterm/xterm` 6.0.0, image add-on 0.9.0 and
  WebGL add-on 0.19.0 in the SPA). `kb-term doctor` stamps harness versions.
- **Harnesses.** grok and opencode are experimental. Claude and codex exit
  sequences are unverified (the cgroup kill is the backstop). Claude's
  classic-renderer reprint behaviour is not characterised.
- **Binding.** See [Binding a terminal to a session](#binding-a-terminal-to-a-session).
- **Multi-viewer grid contention.** There is one grid, so between two browsers the
  latest take wins (a Fit, a text-size step, a full-screen change or a launch in
  either), and the other keeps a grid it did not choose until it fits again or
  the first one is gone. Two windows of one browser are not told apart: each
  follows its own size when it is resized. Two local
  attaches still contend as before (refusal and fallback). Sustained contention
  is not characterised.
- **Web terminal 2 (kbt2).** Direct typing on a phone is on by default with an
  opt-out (Settings, the dock row, `?direct=0`); its behaviour on a real Android
  Firefox and Chrome keyboard is measured by hand, not by the test suite; system notifications do not work on Android Chrome (the toggle says so);
  what the Now tab takes from the project's board belongs to a session only by its
  full id, so a post without one belongs to none; the files listing and
  every Conversation, Changes and Knowledge section are as fresh as the last
  capture or their own query, and say so; `openat2` unavailable means file
  access is refused (no fallback); a Files transfer relay buffers about two
  chunks; typed Enter while a session is blocked is allowed on the WebSocket
  path (it always was on desktop) while the REST paste/enter refusal stands;
  two unbound terminals in one folder both get the same cwd-derived session
  hint. See the kbt2 shipping note in [spike-findings.md](spike-findings.md) for
  the device-test list.
- **Conversation first.** A conversation that is shown without its terminal knows
  only what the list and the live status say, so an ask can be up to 10 s old
  there. Text half typed in the terminal's own prompt is not seen from it and
  goes with the next message.
- **Names, preview and charts.** A name taken from the program's own terminal
  title is as fresh as the last list read (the list is not polled) unless a panel
  for that terminal is open,
  names the terminal only for the session it was seen under,
  and the remembered names (64 terminals) stay in this browser: another browser
  or a cleared storage falls back to the daemon's name or the project with the
  harness and the start time. The
  charts built on the in-memory history (run state, the context and cost
  trends, the tool trail) are empty right after a reload and cover only what
  this tab observed. The hover preview shows plain text without colours or
  styles, refreshed no more often than every 2 s, and does not exist on a phone
  or a device without hover. Ended terminals are only
  those the runner still holds, the paused ones and those a restart of the machine
  took: a removed terminal is gone. All that is left is its id in the captures of
  the sessions that ran in it.
- **No local verification.** Every claim on this page that says "verified" rests
  on a GitHub-hosted CI lane named in the next section.

## Test inventory

All lanes run on GitHub-hosted runners. The witness column names the lane in
`ci/test-floors.toml` whose executed-test floor the lane must meet (floors only
ratchet upward); a dash means the lane has no kb-term-specific floor.

| lane | job in `.github/workflows/ci.yml` | what it proves | witness lane |
|---|---|---|---|
| Tap pipeline | `term-tap` | the tap's sources and tests pass the TypeScript compiler (Bun itself ignores types); the stripper goldens, differential and fuzz tests against a reference implementation, the stripper mutation check, graphics extraction and image store, ring and resume, viewers and quiescent joins, the seed and the twin compatibility matrix, reseed, withhold; the synthetic fixture generators and the mirror stand-in unit tests; the compiled tap binary runs | `term-tap` |
| tmux integration | `term-int` | the pinned tmux 3.7c builds and passes a smoke test; real-tmux reseed equality and the end of a program (`term_int_reseed.rs`), the local mirror against a fake runner and tap (`term_int_attach.rs`) and the runner against real tmux with a fake harness, the search over all terminals included (the kb-term `integration` test); packaging and a real install of the archive with the real installer | `term-int` |
| Real-stack end to end | `term-e2e` | real tmux, the compiled tap, `kb-termd`, three kb-server processes and the real SPA driven by synthetic harnesses (`spa-terminal-stack.spec.ts`), at device pixel ratios 1 and 2 | `term-e2e` |
| Terminal specs (fake transport) | `e2e-shard` | the desktop panel (`spa-terminal.spec.ts`), phone Drive, the choice bar and its named Enter included (`spa-terminal-drive.spec.ts`), pictures drawn over placeholders at DPR 1, 2 and 3, and scrolling through a scroll-back with pictures (the contrast option does not change, the decorations stay bounded by the window, a wheel over a picture scrolls) (`spa-terminal-gfx.spec.ts`), the phone view on Pixel 7, iPhone 15 and WebKit emulation (`spa-terminal-phone.spec.ts`, Back without `CloseWatcher` one layer at a time in `spa-terminal-phone-back.spec.ts`) | `e2e` |
| Web terminal specs (fake transport) | `e2e-shard` | the hub: door, launcher, first prompt and row actions; the project groups in attention order with their state words, counts and Ended folds; a row's name, run badge, headline, facts and accessible name; the terminals column (small with no stored choice at each desktop width, a row switching with a history push and no stored choice, one tab stop with arrows, Home, End and the foot links, the handle and its stored sizes, a word of its own on each row, the Ended button) and what fits in it at every width, its edge and its key (`spa-terminals-column.spec.ts`); the hover preview on the column (name, state, headline, screen tail; Escape; none for the open terminal) (`spa-terminals-hub.spec.ts`); the saved launches: one click and one request, save, edit and delete, the menu beside New session, a change that shows on a second page (`spa-terminals-presets.spec.ts`); New session from past sessions: the first row ready for Enter, one request, the full list and its search, Change, and its targets at a phone's width (`spa-terminals-starts.spec.ts`); Clear completed under the groups and its tab order (`spa-terminals-hub-ended.spec.ts`); an answer given from the row of a terminal that asks and from its hover card, one per prompt, refused for a prompt that changed, no key without a prompt on the screen, and at a phone's width (`spa-terminals-answer.spec.ts`); named groups: one made from a row, a move and its Undo, a close refused and then confirmed, the longest name in the page and the column, on desktop and phone (`spa-terminals-groups.spec.ts`); a row moved with the mouse, the keys and its menu, whose terminal has the same place when it is started again and after a reload, and the keys that go through three terminals of three projects while no row moves (`spa-terminals-order.spec.ts`); one message to several terminals: the boxes, a refusal and its second try, the text kept after Escape, and at a phone's width (`spa-terminals-many.spec.ts`); the To review page: from its door, a long answer folded and opened, a reply refused and then taken, the next card's field, Seen and Undo, and on a phone the targets and the reading place when a card above leaves (`spa-terminals-review.spec.ts`); the page that compares answers: from the result of a message to its answers, equal columns that scroll on their own and together, a wide table inside its column, the strip of names in a narrow window, and one column at a time on a phone (`spa-terminals-compare.spec.ts`); the search over all terminals, its words, a hit that opens its terminal with Find on the text, and the phone's field (`spa-terminals-search.spec.ts`); a terminal opened as its conversation: no ticket and no socket on desktop and phone, an answer and a message without them, Show terminal and the way back (`spa-terminal-convfirst.spec.ts`); a page load at a terminal's address: its code and the list asked for side by side, one list read before the connection, one ticket, none for a conversation (`spa-terminal-link.spec.ts`); an answer saved to kb as a note, on desktop and phone: the filled-in sheet, one request, the second time (`spa-terminal-save-answer.spec.ts`); a selection quoted in the message, twice, with the button and the key, on desktop and phone (`spa-terminal-quote.spec.ts`); the side panels giving the terminal its room in a narrow window: the right panel, then the column shrunk and back with one take each, a panel opened by a click, the edge dragged over the limit, full screen, unfinished text (`spa-terminal-room.spec.ts`); two terminals side by side: one take per terminal for opening, closing, swapping and the divider, the pane that stays, Shift+F6, a window too narrow for two, links that name no second terminal, whose terminal the right panel and End mean, the slim bar of full screen and Hide bar (`spa-terminal-split.spec.ts`); who gets the keyboard after a click, a switch with the keys, Back and a held Enter, and the list of terminals by its key (`spa-terminal-focus.spec.ts`); what is new since the operator looked: the line, its number, the way to it, the row of the Terminals page, on the desktop and the phone (`spa-terminal-since.spec.ts`); the agents of a session: the line, the tab it opens, one agent at a glance and its steps, Esc one step at a time, rows that stay where they are, and on a phone the panels sheet, the page and Back (`spa-terminal-agents.spec.ts`, `spa-terminal-agents-phone.spec.ts`); an agent larger over the pane, at a glance first: the terminal not resized and not connected again, its scroll place, Back, a reload, a new tab, the reading keys, an agent that is gone (`spa-terminal-agent-large.spec.ts`); the phone hub (`spa-terminals-hub-phone.spec.ts`); the terminal page: the rail's open, mini and hidden modes and their stored keys, the title bar's state word for an idle terminal, the name from the harness's session title and from the program's own title, the tab title, the header switcher (`spa-term-shell.spec.ts`); the Now tab's pulse block and the mini strip's badge and needs-you jump (`spa-terminal-now.spec.ts`); layout probes and screenshots of the same surfaces (`spa-desktop-layout-probe.spec.ts`, `spa-terminal-phone-layout-probe.spec.ts`, `spa-terminal-visual.spec.ts`, `spa-terminal-vis2.spec.ts`, `spa-terminals-visual.spec.ts`) | `e2e` |
| Rust workspace | `workspace-test` | the gate matrix (`terms_gate.rs`), the WebSocket relay and ticket rules (`terms_ws.rs`), media (`terms_media.rs`), upload (`terminal_upload.rs`), the search in the past conversations (`terms_search_past.rs`), the runner wire goldens (`wire_golden.rs`), profiles, doctor decisions and the docs tests; tmux-dependent kb-term tests return early here and only run with `KB_REQUIRE_TMUX=1`, which `term-int` sets; after the sweep the same job builds the pinned tmux and the tap and runs the kb-server WebSocket round trip through the compiled tap (`terms_ws_int.rs`, `KB_REQUIRE_TERM_INT=1`) | `nextest` |
| Generated bindings | `workspace-test` | the TypeScript wire bindings equal what the Rust types generate (its last step, `just types-check`) | - |
| SPA unit | `web-unit` | the terminal panel, session machine, phone scroller, composer, key bar, choice bar (its keys per harness, the Enter that says the marked option, the prompt each key names, what the daemon refuses: `choiceKeys.test.ts`, `ChoiceBar.test.tsx`, `ChoiceBar.omp.test.tsx`), gfx renderer and media cache, Images strip (vitest, including `renderToString` and jsdom cases) | `web-vitest` |
| Web terminal unit | `web-unit` | the key of the list of terminals, what is chosen, found and numbered in it, and where the keyboard goes (`jump.dom.test.tsx`, `jumpRows.test.ts`, `jumpChord.test.ts`, `visits.test.ts`); what brings a hidden title bar and what does not (`barHide.dom.test.tsx`); the form of a quote, where it goes, what is read of a selection, and who offers it (`quoteText.test.ts`, `quote.dom.test.ts`, `domText.dom.test.ts`, `TermQuote.dom.test.tsx`, `ConvQuote.dom.test.tsx`); run state, names and the activity line (`termHub.test.ts`, `autoName.test.ts`, `activity.test.ts`, `termPrefs.test.ts`, `useTermPrefs.dom.test.tsx`, `useSwitchRows.dom.test.tsx`, `useTermTitle.dom.test.tsx`, `RunBadge.dom.test.tsx`) and the state marks (`marks.test.ts`, `marks.contrast.test.ts` under `ui/src`); the hub page, its groups and the terminals column (`terminalsPage.dom.test.tsx`, `hubGroups.test.ts`, `HubFrame.dom.test.tsx`, `HubSwitcher.dom.test.tsx`, which rows a change, a tick of the clock and a switch draw again: `columnDraws.dom.test.tsx`, how often a switch draws the page of a terminal: `termPage.draws.dom.test.tsx`, `switchModel.test.ts`, the one order of the column and the keys: `columnOrder.test.ts`, `orderParity.test.ts`, `useDisconnect.test.ts`, `railModel.test.ts`, its sizes and what a row shows: `columnLevels.test.ts`, `sideChoice.test.ts`, `shortWords.test.ts`, `projectIcons.test.ts`, `hubSwitcherContrast.test.ts`, `HubPhone.dom.test.tsx`); the saved launches (`savedLaunches.dom.test.tsx`); the projects New session offers, their order, what each starts and what does not count as a press (`startsModel.test.ts`, `starts.dom.test.tsx`); the form and its check (`LaunchDialog.dom.test.tsx`); search over all terminals and the past conversations (`HubSearch.dom.test.tsx`, `termSearch.test.ts`, `findOffer.dom.test.ts`); how a terminal opens and what works without one (`convFirst.dom.test.tsx`, `openAs.dom.test.ts`); what a page load at its address asks for (`openLink.dom.test.ts`); answers in a row and in the hover card (`answerModel.test.ts`, `TermAnswer.dom.test.tsx`, `HubItem.dom.test.tsx`); the named groups: where a row stands, what is held still, Move to group, the line under a row and the heading's menu (`groupPlace.test.ts`, `heldPlaces.dom.test.ts`, `groups.dom.test.tsx`); the operator's own order, on the page and in the column (`ownOrder.test.ts`, `order.dom.test.tsx`), and of whole projects (`blockOrder.test.ts`, `blocks.dom.test.tsx`); one message to several terminals (`many.dom.test.tsx`, `manyModel.test.ts`); the hover preview (`PeekHost.dom.test.tsx`, `peekControl.test.ts`, `peekStore.test.ts`, `peekPlace.test.ts`, `screenTail.test.ts`); when a session counts as looked at and what is new since (`visit.test.ts`, `looked.dom.test.tsx`, `ConvViewSince.dom.test.tsx`); the To review page, which terminals it lists, its cards, replies, Seen and Undo (`ReviewPage.dom.test.tsx`, `reviewModel.test.ts`), and what a turn left to see, its tiles and layers (`toSeeModel.test.ts`, `ToSee.dom.test.tsx`); which answer a compared terminal shows, its polls, and asking all again (`ComparePage.dom.test.tsx`, `compareModel.test.ts`, `pace.test.ts`, `lastQuestion.dom.test.ts`); the room rule for the side panels (`paneRoom.test.ts`, `drafts.dom.test.tsx`, `usePaneRoom.dom.test.tsx`); the Agents tab, its list, one agent at a glance and the polls behind them (`AgentsRail.dom.test.tsx`, `AgentGlance.dom.test.tsx`, `AgentLarge.dom.test.tsx`, `AgentsLine.dom.test.tsx`, `agentsModel.test.ts`, `useAgentAbout.test.tsx`, `agentAbout.test.ts`); the rail modes and the mini strip (`TermShell.dom.test.tsx`, `MiniRail.dom.test.tsx`, `miniModel.test.ts`); the pulse history, its view and the charts (`pulseStore.test.ts`, `PulseHost.dom.test.tsx`, `pulseView.test.ts`, `NowPulse.dom.test.tsx`, `geometry.test.ts`, `charts.dom.test.tsx`); the title bar, the header switcher and the tab title (`TermHeader.dom.test.tsx`, `TermSwitcher.dom.test.tsx`, `switcherModel.test.ts`, `termPage.dom.test.tsx`); write batching, the early ticket, the scroll keys and the chrome wheel, picture decorations and the contrast hold (`session.test.ts`, `ticketStash.test.ts`, `termWheel.test.ts`, `termWheel.dom.test.tsx`, `renderer.dom.test.ts`, `attach.dom.test.ts`); the `session.state` invalidation scope and the shared live rows (`queryClient.test.ts`, `useLiveSessions.dom.test.tsx`) | `web-vitest` |
| Hook | `hook-omp` | the omp extension's beat and subagent guards (bun) | - |
| Docs | `supply-chain` | doc line anchors, "pinned by" citations and the KT amendment text; this page is scanned | - |
| Route table | `workspace-test` | `docs/api-routes.md` equals the router | `nextest` |
| Public gate | the step `Public gate (whole tree)` of `repo-hygiene.yml` | no private pattern in the tree | - |

Specific pins cited by this page:

- Disabled is a bodiless 404 on every route:
  `terms_gate.rs::disabled_by_default_returns_bodiless_404_on_every_terms_route`.
- Exact Origin and the intent header on every route:
  `terms_gate.rs::every_terms_route_enforces_intent_and_origin`; loopback does not
  bypass: `terms_gate.rs::loopback_caller_without_origin_is_refused`.
- An answer goes to the prompt it was read from and to no other, although the
  session still reports the old question:
  `terms.rs::an_answered_question_whose_block_has_not_cleared_takes_no_key`,
  `terms.rs::enter_goes_to_no_other_prompt_that_marks_the_same_word` and
  `terms.rs::the_second_report_of_a_prompt_neither_changes_nor_reopens_it`; of two
  at once one is written: `terms.rs::of_two_answers_at_once_one_is_written` and
  `dispatch_keys.rs::an_answer_from_the_list_and_a_tap_at_once_write_one_key`.
- A message for a terminal nobody looks at is written only while that is free:
  `terms.rs::a_text_for_an_unseen_terminal_is_written_only_while_it_is_free`; and it is
  entered although the agent works:
  `terms.rs::the_enter_reaches_an_agent_whose_screen_never_stands_still`.
- The composer's Enter reaches an agent that works, goes to none that asks and
  stays back without a turn:
  `terms.rs::the_composer_enter_reaches_an_agent_that_works`,
  `terms.rs::a_question_that_comes_during_the_wait_gets_no_key` and
  `terms.rs::the_composer_enter_is_held_back_without_a_turn`. A message that was not
  taken is said so: `sendTaken.test.ts`.
- Ticket single use: `terms_ws.rs::ws_ticket_single_use`; close 1012 on restart:
  `terms_ws.rs::ws_shutdown_sends_close_1012_and_releases_the_connection`; the busy
  join retry: `terms_ws.rs::ws_busy_join_is_retried_and_the_browser_never_sees_it`.
- Wire frames match the golden JSON: `wire_golden.rs::server_frames_match_golden`
  and `wire_golden.rs::client_frames_match_golden`.
- The `[terminal]` keys are documented:
  `config.rs::every_terminal_key_is_documented`.
- The local mirror flags a truncated capture:
  `term_int_attach.rs::attach_t4_truncated_capture_is_flagged`.

## Terminal font assets

The terminal faces under `web/public/fonts/` are generated, never edited by hand.
Only the `fonts-regen` workflow produces them: on a pull request, the label
`fonts-print-hashes` prints the pinned archives' sha256 and contents without
committing, and the label `regen-fonts` verifies every pin, builds the faces and
commits them; after merge the same two modes run through `workflow_dispatch`. It
runs on a hosted runner with SHA-pinned actions and fails closed on a missing or
mismatched pin.

- **Inputs.** `fonts.lock` pins each upstream archive by exact-version URL and
  sha256 (JetBrains Mono and the Nerd Fonts symbols-only font); the Python
  toolchain is pinned in `requirements-fonts.txt` and installed with
  `--require-hashes`.
- **Build.** `build-terminal-fonts.py` cuts the two KB Terminal Symbols files,
  scales glyphs to the 0.6 em advance and records the metrics in
  `terminal-metrics.json`, which a test checks against the committed faces.
- **Licences.** JetBrains Mono is SIL OFL 1.1. The powerline glyphs come from the
  Nerd Fonts symbols table under MIT. The licence texts are in
  `web/public/fonts/licenses/`. No other Nerd Fonts glyph set is shipped.

## Plan limits

`GET /api/usage-limits` answers from two sources; the newer reading of a window
wins, and a window whose reset time has passed is left out.

- **omp, for every provider.** The runner's `usage_limits` op runs `omp usage
  --json --redact` on the host: a fixed argv, no shell, nothing from the caller,
  in `/`, with the environment a pane gets. Only when a page asks, at most once in
  5 minutes (a failure counts), one run for everybody who asks meanwhile, 20 s and
  256 KiB at most, after which its process group is killed. The runner copies the
  provider, the windows, their percentages and reset times out of omp's report and
  drops the rest there: no address, organisation or error text crosses its socket.
  Several accounts of one provider are told apart by omp's own mask (`ab*`), or a
  number. After a run that failed the last figures stay, with their time.
- **Claude Code's status line.** With `kb-status-tee.sh` set up, every answer of a
  Claude session on a subscription brings the five-hour and the seven-day window
  of its plan on the `status` beat. Within one window only a higher figure counts,
  because an idle session draws old numbers again. If omp knows several Claude
  accounts, these figures stand apart as "Claude Code": nothing says whose they
  are. kb cannot tell two Claude Code logins on one host apart either; the window
  that resets later is shown.

`kb-termd --usage-limits false` (or `KB_TERM_USAGE_LIMITS=false` in the unit's
drop-in) never runs omp; `--omp-bin` (`KB_TERM_OMP_BIN`) names the program when it
is not on the runner's `PATH`. No omp, an omp that fails and an older runner show
as "not available" with the reason. An omp from before the `usage` command is not
recognised in advance: switch the reading off on such a host.

A terminal's header has a chip from 80% on when the plan of its session is known:
Claude, Codex, and omp once its status names the provider of its model. Used up,
the chip says so with the time it resets. The figures are held in memory only and
nothing uses them to order or choose an agent.

### Who used it

"Who used it" on the strip of the Terminals page (and beside each plan under "All
limits") shows the tokens of the last 5 hours or 7 days by session and by project
(`GET /api/usage-by-session`). kb counts tokens, the plan counts its own way: the
shares are a guide, and neither figure is turned into the other.

- **Where they come from.** When a session is captured, at the end of a turn, kb
  sums the usage its messages carry in steps of ten minutes, per model and
  provider, and stores the sums with the session. A session that has run for days
  is cut by the time of its messages. Subagents count to their session, once.
- **Agents of workflows** count too, from the day the host's `kb` knows them. The
  panel names that day when the window began before it: a session last stored before
  then lacks them, and nothing is counted again after the fact. A capture reads only
  the files that changed, and at most 256 MiB or 20 seconds of them (64 MiB or
  5 seconds when the agent waits for the capture, as in a run without a person). What
  is left is "not counted yet" and follows with the session's next turns. A session
  that ends before then stays partly uncounted, and the panel goes on saying so.
- **Which plan.** omp names the provider of every answer, and its capture hook
  passes it on: with an older hook, omp's tokens are under "All plans" only.
  Claude Code counts as Claude, Codex as Codex.
- **What is not in them**, and the panel says so: the turn under way, agents that
  report no usage (Grok, OpenCode) or none with a time (Codex reports one sum per
  session), turns that were cleared or taken back, calls an agent makes on the
  side (titles, compaction).
- **Another way of a conversation** (a fork, a branch) repeats
  what was said before the two parted. Those tokens were spent once, so they count to the
  older session, or to the oldest one that is still saved. The session's own page keeps
  its whole total. Until kb has compared the two, which it does when a capture arrives,
  both count in full.
- **After the upgrade** the captures of the last eight days are counted once in
  the background, one file at a time with a pause. Until then they are "not
  counted yet".

## Heavy jobs one after the other

A dozen agents on one machine with slow disks each start their build when they are
ready, and together they take far longer than one after the other. `kb-term turn`
is a queue for that:

```
kb-term turn -- cargo test
kb-term turn --name "copy of the index" --max-wait 30m -- rsync -a src/ dst/
kb-term turn --list
```

It waits until it is its turn, then runs the command in the foreground: same input,
output, folder and environment, the exit code of the command. It needs neither the
runner nor the daemon.

- **While it waits** it writes one line to stderr when its place changes and at
  least once a minute ("waiting: 2 before me, now runs: cargo test in demo, since 4
  min"), so a tool that gives up on silent commands sees that it lives. stdout
  belongs to the command.
- **How many at once.** One. `KB_TERM_TURNS=<n>` allows more, and so does a file
  `~/.local/share/kb-term/turns` with the number in it. Use the file for every
  agent: the environment of a terminal is built from a fixed list that does not
  carry the variable.
- **Priority.** The command runs at niceness 10 and in the lowest best-effort class
  for the disk. Not in the idle class: on a disk that is never idle such a job would
  keep its turn and get nowhere.
- **A job inside a job** (`KB_TERM_TURN_ID` names one that runs) runs at once, so a
  script that is itself under `turn` does not wait for itself.
- **Signals** to `kb-term turn` go to the command's whole process group. The group
  is its own, so a signal for the job never reaches the agent that called it. On a
  terminal the command gets the keyboard and Ctrl-C, as from a shell. Where stdin is
  no terminal, a command that asks for the keyboard all the same is ended: nobody
  could answer it, and the queue would stand still.
- **When whoever started it is gone**, the command is ended (TERM, KILL after 10
  seconds), and so it is when `kb-term` itself is killed: a second process that
  leads the command's group sees to it. This also means that `kb-term turn -- x &` as
  the last word of a shell that exits at once ends with that shell. `nohup kb-term
  turn -- x &` keeps it. What a command leaves in the background when it ends by
  itself goes on, as without `turn`.
- **Exit codes** of its own: 75 `--max-wait` is over and nothing ran (try again
  later), 143 somebody ended the job from the list, 126 and 127 the command could not
  be started, 1 the queue cannot be used (nothing ran), 2 usage, 4 no job by that id.

**The queue** is the folder `turns` (0700) in kb-term's run folder
(`/run/kb-term`), or in `$XDG_RUNTIME_DIR/kb-term` on a host without one. There is no
server: one JSON file per job, written beside its place and renamed, and every change
under a lock, the step "I am next, so now I run" above all. Every waiter looks for
itself, at least once a second. A ticket names its process by pid and start time;
one whose process is gone does not count and is removed. It carries the name, the
last part of the folder and the terminal's id. The name is `--name`, or the program
and the word right after it: never more of the command line, which can hold a
password. All jobs must see the same processes: a sandbox with a process list of its
own cannot take part.

`--first <id>` puts a waiting job before the others, `--stop <id>` ends one that runs
or takes one that waits out of the queue. The Terminals page has both (runner ops
`turns` and `turn_act`, `GET /api/terms/turns` and `POST /api/terms/turns/{id}`).
"Stop" is written into the ticket and carried out by the job's own process, so
neither the runner nor the daemon ever signals a job. An older runner has no such
ops, and the page then shows no queue; `kb-term turn` works all the same.

Agents hear of it at the start of a session: in a kb terminal whose `kb-term` knows
the verb, the wake hook adds one sentence (`plugins/kb-memory/hooks/kb-wake.sh`).

## Pause to free memory: the runner ops (BPH-S2 / BPH-S1)

The daemon decides; the runner stops. Three ops carry the feature, each
answering an older runner with `bad-request` (unknown variant), which the
daemon turns into a typed `runner-too-old` refusal and otherwise ignores.

- `memory {}` returns host figures (`psi_full_avg10`, `psi_some_avg10`,
  `mem_available_bytes`, `swap_total_bytes`, `swap_free_bytes`, each `null`
  when unreadable, never zero) and, per live terminal, `{id, harness, cwd,
  renderer, started_unix, anon_bytes, peak_bytes, swap_bytes,
  last_input_unix, viewers, foreground}`.
- `pause {id, reason, by, grace_secs?, guards?, idle_secs?, resume_sid?}`
  (`guards` is the eight-field object of `runner-pause-v1`: input, viewer,
  cpu, foreground, composer and busy checks, `input_quiet_secs` and
  `cpu_max_permille`; a manual pause sends them off, a policy pause on)
  re-verifies the host-side guards (recent input, an
  attached viewer, a busy foreground), records the exit reason BEFORE the
  stop, stops the harness through its own exit steps and answers `{forced,
  exit_status, freed_bytes_est, dirty_cwd, anon_bytes, peak_bytes,
  swap_bytes}`. A guard that trips answers `aborted-input|viewer|cpu|
  foreground|composer|busy` and the terminal keeps running.
- `ended {}` returns the exit records of terminals that are no longer
  running (`{id, reason, by, end_at, exit_status, forced, harness, cwd,
  resume_sid, renderer, started_unix, ...}`), so a host kill or an exit the
  daemon did not witness still reads back with its reason.
- `copy {sid, to_sid, before?}`, `swap {id, to_sid}` and `swapped {id, to_sid}` belong to
  [another way of a conversation](#another-way-and-back-to-an-earlier-message). `copy`
  answers `{harness, session_id, message_key, from_last_step, reused}`; `swap` says only
  that the line was sent; `swapped` is the daemon's word that the session began, and from
  then on the terminal resumes that one.
- `launch` gains an optional `id`: a resume reuses the terminal's id, and the
  runner accepts it only when no holder with that id exists.
