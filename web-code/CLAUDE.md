# web-code — internals

Sibling of the workspace-root [`/CLAUDE.md`](../CLAUDE.md) and of
[`crates/kb-code-server/CLAUDE.md`](../crates/kb-code-server/CLAUDE.md) (D19 of
the kb-code v7 "The Continuum" design of record). This file holds invariants
that live entirely inside the SPA — above all its keyboard/command dispatch
contract, which is what actually broke, three separate times, during the v7.0
build. Root CLAUDE.md's crate-layout section and
[docs/kb-code.md](../docs/kb-code.md) are the feature-level surface;
`kb-code-server/CLAUDE.md` is the server-side half of every contract
documented here (the two registries this file's commands/themes sections
consume are SOURCED there).

## Orientation

`src/desk/` — the five-region shell (§ Desk below). `src/commands/` — cmd/1's
SPA half: `registry.gen.ts` (generated, do not hand-edit — see
kb-code-server's CLAUDE.md #6), `dispatch.ts` (the pure resolver + chord
machine), `CommandRoot.tsx` (the one window-level keydown host). `src/nav/` —
the Location Contract: `location.ts` (the total `Location` type + pure
`transition()`), `history.ts` (the two router adapters), `ramp.ts` (the
commitment gradient on every result row). kbc-theme/1's SPA half lives in
`ui/src/themes/` (shared with kb): `derive.ts` (pure anchors→roles derivation),
`registry.gen.ts` + `themes.gen.css` (generated). `src/editor/vimKeys.ts` + `vimReader.ts` — the
CM6 buffer's own modal layer, installed at `Prec.highest` inside every
`CodeView`; it is a SEPARATE executor from `CommandRoot`; see § Keyboard
below for exactly how the two interact. `src/routes/Reader.tsx` hosts the Desk
and wires the vim layer's callbacks to the command bus. The shared `ui/` source
directory supplies the Spine, ViewBar, StateCard, Sheet, icons and theme
runtime (§ The One Language chrome below).

## Keyboard and command dispatch (read this before touching ANY binding)

Four separate defects and two root-cause fixes all trace to the SAME
structural gap: one keystroke, two layers that both react to it, and no
agreement about which of them owns it. If you add a bare key (a key with no
`Ctrl`/`Alt`/`Meta` modifier) to `registry.json`, a handler for an existing
row, or a `stopPropagation()` in a panel that takes focus, read this section
in full — it is written to stop a fifth, not to narrate the first four.

**A registry row with no registered handler is silently dead.** A
`dispatch: "central"` row is fired by `CommandRoot`'s window `keydown`
listener; a `dispatch: "surface"` row is owned by whichever route/component
renders the thing (or, for a row carrying `vim_kind`, the CM6 vim layer).
Declaring a row in `commands/registry.json` makes it visible to the palette,
the `?` sheet, the which-key overlay and `kb-code commands doctor` — it does
**not** make it DO anything. `CommandRoot.onKey`'s `"matched"` branch is
explicit about the consequence: `if (!handler) return; // nothing owns it
here — leave the key alone`. Five `pane.*` commands shipped in
`registry.json` with no matching call to `useCommandHandlers` in
`Reader.tsx` (`V70-A5`/found by `V70-H1`): `Ctrl-w h/l/v/q`/the focus cycle
did nothing, and only one browser spec (`split.spec.ts`) happened to exercise
the failing path — `Ctrl-w v`/`q` "worked" by coincidence (they route through
a DIFFERENT code path than `h`/`l`/the cycle). **Whenever you add a row whose
`dispatch` is `"central"`, grep for a `useCommandHandlers({ "<id>": … })`
call that actually registers it before you trust the key does anything.**
`V71-K2` made the weak half of that mechanical:
`commands/deadRows.test.ts` fails when a shipped central row is registered
NOWHERE, against a pinned ledger (`KNOWN_UNREGISTERED`) that is a debt
list, not a config — shrinking it is the fix, and adding to it is a
deliberate act a reviewer sees. `V71-K3` shrank it to EMPTY: the
`Space`-leader desk/preset/drawer/rail family (seventeen rows, mouse-only
since V70-A4/A6) now each dispatch exactly the call its own button already
made — `Reader.tsx`'s `useCommandHandlers` block, the V71-K3-tagged entries
beside `desk.toggle.drawer`. One row's mouse door had no honest keyboard
analogue to copy: `drawer.reopen` (`Space u`) wants "the most recently
closed tab", but `drawerSets.ts` tracks only insertion order, never a
closed-at order, so it takes the documented smallest-honest-version
fallback (re-expand a collapsed drawer) instead of inventing an ordering
the data does not support. `drawer.tab`'s `Space {1-9}` also needed a
dispatcher fix: it is the first `central` row to wildcard a NON-leading
digit, which the chord machine's `count` accumulator (built for a LEADING
vim count) never captured — `dispatch.ts`'s `step()` now also recovers a
`{1-9}`/`{0-9}` digit from the winning key template itself, scoped so a
literal bare-digit row (the review cockpit's `1`…`5` tabs) is untouched.
What is still NOT tested is the strong half — that the handler is
registered in every reachable ROUTE (`app.tsx`'s shell registers many, but
`Reader.tsx` owns the desk verbs and unmounts with the route) — which
needs a route graph this suite does not have.

**Every shipped `dispatch: "surface"` row needs the SAME proof, and until
`V73-K6` nothing gave it one.** `deadRows.test.ts` gates `central` rows
only, so each prior unit that shipped a surface family built its own
bespoke per-surface gate (`diffV2.test.ts`, `reviewDoc.test.ts`,
`boards.test.ts`) and the rest — the pre-existing `board.row-next`/
`board.row-prev`/`board.drill`/`board.pan` and the whole `lens.*`/
`palette.*`/`drawer.*`/`dismiss.*` families — shipped with no proof at all,
found by generalizing the question: `commands/surfaceRows.test.ts` requires
every shipped surface row to be claimed by a `useCommandHandlers`
registration, a `vimKind`, or an `owner` field naming a registered surface
whose source contains the row's id (a real handler map, `searchCommands.ts`'s
pattern, or an inline `kbc-owns` marker for a surface that cannot route
through the shared resolver at all — `Canvas.tsx`'s bare `Alt` press being
the case that can't).

**A bare key can be swallowed by the CM6 buffer guard — the predicate is
precise, and getting it wrong breaks either one key or thirty-five.**
`CommandRoot`'s guard 2 (`shouldWithholdFromBuffer`, exported from
`commands/CommandRoot.tsx`) exists because the vim layer installs at
`Prec.highest` inside a `CodeView` and reacts to bare keys itself — so a
bare key inside the read-only reader buffer must be decided ONCE: does vim
own it, or does it fall through to `CommandRoot`'s dispatcher? **Three**
regressions shipped from getting this wrong in three different ways — two in
the predicate (fixed at the root by `V70-K1`) and one in what the predicate
is ASKED ABOUT (`V71-K2`):

- **`V70-H1`**: the guard read `document.activeElement` correctly for
  "is the buffer focused right now", but the SURROUNDING app state
  (`keyboardRegion`) it used to have been conflated with was stale after a
  click on `<body>` (a `focusin` target the app deliberately leaves
  ambiguous) — so `:` (the command palette's own door) stayed withheld
  forever after such a click. Fixed by making the guard read live DOM focus
  directly and never the app's own scope bookkeeping.
- **`V70-K1`** (the root fix): even reading live focus correctly, the guard
  used to withhold **every** bare key the instant the buffer held focus —
  correct for a key vim actually reacts to, wrong for every bare
  `scope: "global"`/`dispatch: "central"` command that vim has no opinion on
  at all. Because "focus follows the file" lands DOM focus in the buffer the
  moment ANY file opens, that made every such command structurally
  unreachable from then on — not just the two keys this milestone found by
  accident (`:`, `u`), but the entire 35-row `Space`-leader family
  (`nav.home`, `view.theme-cycle`, `desk.preset.*`, `drawer.*`, `rail.*`, …)
  plus six more un-prefixed rows (`U`, `.`, `f`, `F`, `s`, `S`).
- **`V71-K2`**: the predicate was right and was still asked the wrong
  question, because the call site handed it live `document.activeElement`.
  The vim layer is at `Prec.highest` INSIDE the buffer, so it handles the
  key and runs its callback BEFORE the event finishes bubbling to
  `CommandRoot`'s window listener — and those callbacks move focus (`K`'s
  `cb-hover` opens the peek panel, which focuses itself; `u`'s `cb-nav-back`
  navigates, unmounting the CodeView and dropping focus to `<body>`). So
  the guard read "the buffer is not focused" for the one keystroke where it
  most certainly was, let the key through, and the central handler fired
  **too**: `K` opened the hover card AND an inline peek on the tree's
  focused row (Esc then closed only the inline one), and `u` ran `nav.back`
  twice, the second run seeing `history.length === 2` and undoing the first
  with a plain Back. **Guard 2 reads the KEYDOWN's own `e.target`** — fixed
  at dispatch, immune to anything a listener does mid-flight, and the same
  value guard 1 (`isTypingTarget`) already reads. Never reintroduce
  `document.activeElement` here: any state a handler you are deferring to
  can mutate is not a state you may read after it has run.

The corrected predicate (`shouldWithholdFromBuffer(focusTarget, token,
chordPendingLength, ctx)` in `commands/CommandRoot.tsx`) asks the REGISTRY
instead of re-deriving the boundary by hand — it resolves/continues the
token in scope `"reader"` (which already folds in `global` rows via
`resolve()`'s own precedence) and checks `vim_kind`:

- an **exact match** settles it outright: withhold **iff that command
  carries `vim_kind`** (`vimParity.test.ts` proves, bidirectionally, that
  `vim_kind` names EXACTLY the tokens the CM6 reducer reacts to — this is
  what keeps `:`/`u`/`?` routed through their own vim-layer forwarding arm:
  they are `global`+`central` rows that ALSO carry `vim_kind`);
- a **prefix** withholds only when **EVERY** reachable continuation carries
  `vim_kind` — **"every", never "any."** `[`/`]` continue into BOTH
  vim-owned rows (`[c`/`[f`, reader scope) and non-vim rows (`[d`/`]d`,
  `drawer.tab-{prev,next}`, global+central); withholding `[` because ONE
  interpretation is vim's would make the OTHER interpretation unreachable
  too — the identical bug, one keystroke later. Letting a mixed prefix
  through is safe either way it eventually resolves: a vim-owned
  continuation with no central registration is a harmless no-op on the
  central side, and vim's own reducer no-ops on any continuation it does
  not recognise. **If you ever "simplify" this to "any continuation
  carries `vim_kind`," you have reintroduced the Space-leader bug** — write
  a test with a mixed prefix (like `[`/`]`) before touching this function.

**Guard 2 rules on a chord's FIRST token only — the SECOND token is a
DIFFERENT ownership question, and it has its own answer.**
`shouldWithholdFromBuffer` bails the instant `chordPendingLength !== 0`, by
design: once a chord is in flight the keystroke must reach `step()`. What
nobody had said out loud is that the vim keymap has no such bail — the CM6
reducer evaluates every keydown independently, with no memory that a
`Space`-prefixed sequence is under way. So a bare letter that is BOTH some
central chord's final token AND a standalone vim key fired both layers,
every time, and `V71-K3` measured it: `Space u` (`drawer.reopen`) and
`Space R u` (`rail.tab.understand`) also ran vim's `u` (`nav.back`), which
navigated the reader out from under its own spec; `Space R a` also ran
`annotate.line`; `Space P v`/`Space R v`/`Space R h`/`Space R n`/`Space p`
collided too and merely landed harmlessly. `Space g h`/`Space g c`/… were
the same bug one key earlier: vim entered its OWN `g` prefix on the middle
token and then fired `gh`/`gc` beside the central `nav.*`.

`V71-K4` closed it with a second exported predicate beside guard 2 —
`chordConsumesKey(chord, token, scope, ctx, preset, hasHandler)` — reached
through the command bus as `chordWillConsume(e)`. It does NOT re-derive the
boundary (that is how guard 2 went wrong twice). It runs the very same pure
`step()` `CommandRoot.onKey` is about to run, on the same live refs, and
answers one question: **will CommandRoot CONSUME this keystroke?**
`pending`/`cancelled` ⇒ yes (it `preventDefault`s and holds, or collapses,
the chord); `matched` ⇒ yes only if the row is `shipped` AND something is
registered for it; `none` ⇒ no. Any layer that runs BEFORE the window
listener asks it first and stands down on `true`: `vimReader.ts`'s keymap
(returning `false`, so the event finishes bubbling and is handled exactly
once) and `PeekPanel`'s own `onKeyDown`.

- **That `matched` clause is load-bearing — do not simplify it to "the row
  has no `vim_kind`."** `[c`/`]c`/`[f`/`]f` (`commit.prev/next`,
  `workingset.prev/next`) and every `Ctrl-w` chord resolve centrally but are
  `dispatch: "surface"` with no central registration, so CommandRoot takes
  its "nothing owns it here" branch and the vim arm is the ONLY executor.
  Consuming them would have traded K3's double-fire for four dead vim
  chords — `V70-K1`'s "identical bug one keystroke later" refusal, again.
- **When the vim layer stands down it CLEARS its own half-typed sequence**
  (`pendingCount`/`pendingPrefix`, never the mode). `[` sets vim's prefix
  before the second key decides whose chord it is; a stranded prefix would
  silently eat the next keystroke as `[<whatever>`. It does NOT feed the
  reducer "for bookkeeping": `v`/`V` carry the mode in the STATE as well as
  in a command, so `Space P v` would leave the buffer believing it is in
  visual mode with nothing having reshaped the selection.
- **A focused panel may stop only the keys it HANDLES.** `PeekPanel` used to
  call `stopPropagation()` unconditionally and focuses itself on mount, so
  from the moment a peek opened no global command and no chord could reach
  the window listener at all — including `drawer.keep` (`Space K`), the one
  command whose entire purpose is to act on the peek that is open. Its key
  set is now the pure, unit-pinned `peekPanelHandlesKey` (its list cursor,
  Escape, and `nav/ramp.ts`'s own rung table). If you add a keydown handler
  to anything that takes focus, filter it the same way.

**V76-R4d.4 — the stand-down runs BOTH ways: CommandRoot's `matched` branch honours `e.defaultPrevented` and stands down.**
The vim layer consumes a key with `preventDefault()` but never `stopPropagation()`, so a vim-consumed continuation (the `c` of `gc`) still bubbled to the window listener and fired `reader.compare` too — one keystroke, two owners (`hierarchy.spec.ts`).
Safe for `[d`/`]d` because vim's `chordWillConsume` stand-down deliberately leaves a central chord's continuation UN-prevented — which is also why a blanket `stopPropagation()` in the vim layer stays rejected (it would strand central's half of the shared `[`/`]` prefix).

A bare key that must fire from INSIDE the buffer needs its own vim-layer
forwarding arm — a registry row alone is not enough, structurally, because
`vimReader.ts` (`Prec.highest`) sees the keystroke first. The pattern (see
`nav.back`'s `cb-nav-back` case in `vimReader.ts` and its wiring in
`Reader.tsx`: `onNavBack: () => commandBus.run("nav.back")`) is: give the
`VimCommand` its own kind, forward to `useCommands().run(id)` by COMMAND ID —
never re-implement the decision the central handler already makes. Do not
add a second copy of that logic in the vim arm.

**Playwright serves the BUILT bundle, not live `src/`.**
`web-code/e2e/global-setup.ts` passes `web-code/dist` to the daemon as
`KB_CODE_SPA_DIST`; `npx vitest run` compiles straight from `src/` and will
stay green while the browser suite silently exercises a stale bundle — this
cost roughly an hour of meaningless runs during `V70-H1`. **Run `npm run
build` after any `src/` edit before trusting a Playwright result**; if a fix
"isn't showing up" in e2e, check `dist/index.html`'s mtime against your
newest source edit before you start doubting the fix itself.

For orientation, `CommandRoot`'s window `keydown` handler applies three
guards in order, and only the middle one is the subtle one described above:
(1) `isTypingTarget` — never steal a key out of a composer or the CM6
suggestion editor; (2) the read-only-buffer guard above; (3) a modifier bail
— a pending chord plus a browser chord (e.g. `Ctrl-t`) belongs to the
browser, not this app.

## The Location Contract (`V70-A6`, design §P7)

`nav/location.ts` defines ONE total, serialisable `Location` (repo, frame,
path/sym/ent, anchor, center mode, panes, rail tab, drawer tab) with a total
`decode`/`encode` pair and a pure `transition(from, to) → "push" | "replace"
| "none"`, golden-pinned by `location.test.ts`'s transition table. It is a
thin layer OVER `lib/codeUrl.ts` (root CLAUDE.md #35 — the URL builder,
golden-pinned in lock-step with the server) — `codeUrl.ts` stays THE answer
to "what is the URL for this file at this line"; `location.ts` only adds "is
moving between two locations a push or a replace," which needs a PAIR of
places plus state several different builders own. Every URL it emits comes
out of `codeUrl.ts`'s own functions; it never re-implements a path/param
grammar. `decode` is total BY CONSTRUCTION: an unmodelled route decodes to
`{mode: "other", raw}`, whose `encode` is `raw` verbatim — a round-trip is
the identity for every same-origin path, which is what lets `navigate()` be
the single door without first modelling the whole app. Pane focus
(`panes.focused`) is carried on the value but deliberately NEVER encoded
(root CLAUDE.md #30's recon R10 — pane location stays URL-derived via
`?pane2=`, but which pane has keyboard focus does not belong in the URL).

## `@ref` (V76-R3c)

Every reader address may carry `?ref=` (absent = the working tree). The
builder already emits `ref` **before** `line`/`pane2` (`lib/codeUrl.ts`);
do not append it last — that would break the goldens. Changing the ref
re-reads the same path at the same `?line=` (scroll/folds/inspector stay
with the CodeView instance keyed on that address).

**Banners are table-generated.** `lib/frameBanner.ts`'s `frameBanner(lane,
row, atRef)` is the only renderer; it takes a `kbc-frames/1` row from
`GET /api/frames` and produces the caption (or `null` on the working tree).
Do not hand-write "file at ref: ODB" in a component — the golden
(`frameBanner.test.ts`) walks the table × lanes.

The TopBar chip (`data-kbc-ref-chip`) and `Space @` (`reader.ref-typeahead`)
open the same `RefTypeahead` overlay over `GET /api/refs/typeahead`. Ctrl-r
is a hard-reserved browser chord and must not be claimed. Bare `c`
(`reader.compare`) toggles pane 2 onto the same path at the other ref;
it is ratified against `diff.compose-new`.

## Time scrubber (V76-R3d, `scrub/1`)

File-scoped: stops are the commits that touched the open file (`GET
/api/file/stops`). The pick is always nearest-prior (`exact` only on a
same-second hit). An instant older than the oldest stop is a miss naming
the floor — never a silent degrade to the oldest. Pure pick/label/step
live in `lib/scrub.ts` (golden-pinned); the strip is
`components/scrub/ScrubberStrip.tsx`.

**It re-reads through `@ref`.** Stepping to a stop calls the same
`applyRef(sha)` `Space @` uses, so `?line=` / scroll / the CodeView
instance hold. The TopBar chip shows the scrubbed ref because the URL
carries `?ref=`. A miss does not change the URL (the buffer stays on the
oldest stop); the strip's label says `before the floor (<oldest>)`.

**The strip is not a landmark.** It is a `div` inside `<main>` (absolute
footer of `.kbc-reader__main`). Do not promote it to `<nav>`/`<footer>`
— `e2e/regions.spec.ts` pins the reader-file landmark shell.

**Keys.** `Space t` is `view.theme-cycle` (vim/helix), so `Space t s` is a
shadowed prefix — the class `commands doctor` cannot see. The toggle is
`Space H` (`reader.scrub-toggle`, global, `when: center == reader`).
Bare `[`/`]` would shadow the mixed-prefix family (`[ d`, `[ c`, …);
lowercase `h` is `move.left`, so step is `[ H` / `] H` (same letter as
the toggle, not a vim motion), gated on `reader.scrub` so the prefix is
inert while the strip is closed. No `vim_kind` (mixed-prefix precedent).
**Esc never
navigates (D2)** — the strip's "working tree" button runs
`reader.ref-clear`. `commands/scrub.test.ts` is the prefix scan.

**Drag** is the range slider (or a tick click). Density is one tick per
stop; above 48 stops a slider replaces the ticks.

`nav/history.ts` provides the two router adapters (Navigation API where
present — Chrome/Edge 102+, Firefox 145+ — falling back to the History API)
behind one interface: **in-app Back IS the browser's Back.** There is no
second stack that could disagree with it (mobile sheets and drawers answer
the platform close request through `useCloseRequest` and add no history entry,
so `nav.back` and the jumplist are untouched); `nav.back` (`u`), the pane arrows,
mouse buttons 4/5 and the browser chrome all end up calling the same
`adapter.back()`. The adapter NEVER intercepts a push or a replace (only
traversals) — intercepting a push would make React Router's own
`BrowserRouter` blind to a same-document navigation it thinks is
cross-document. Do not put durable per-hop metadata in `navigate(...,
{info})`: `info` does not survive a back/forward round trip; the `via` edge
that needs to survive one lives in the URL (`?via=`) and in `lib/trail.ts`.

**Router (V76-R4d):** the SPA is on **react-router 7** (`BrowserRouter` +
declarative `<Routes>` in `src/main.tsx`/`src/app.tsx`; no data router).
v7 ships ONE package: import everything from `"react-router"` — there is no
`react-router-dom` dependency anymore (the old `…/server` deep import for
`StaticRouter` is also just `"react-router"` now).
The `v7_*` future flags are v7's DEFAULTS (the `future` prop is gone); the
four data-router flags were never applicable — no loaders/actions/fetchers.

**v7 wraps every navigation in `React.startTransition` — URL-bound
controls need optimistic state (V76-R4d round 2).** A controlled checkbox
bound DIRECTLY to `useSearchParams()` (onChange → `setSearchParams`/
`navigate`) no longer flips on the same tick as the change event: React's
`restoreControlledState` snaps the DOM node back to the last committed
render until the transition commits, and Playwright's `check()` reads
exactly that window. The rule: a controlled form element bound to a search
param keeps LOCAL OPTIMISTIC state that flips synchronously and reconciles
with the URL in an effect (`routes/Stacks.tsx`'s `all` toggle is the
reference shape; `flushSync` around `navigate` does NOT work — the router's
own setState stays transition-wrapped inside it). Symmetrically, a LOCAL
state update (panel open/close) dispatched while a navigation transition
is pending is entangled and deferred; where a spec asserts the flip
synchronously, wrap the local dispatch in `flushSync`
(`Reader.tsx`'s `handleHierClose`). Both defects live only in the DOM
commit path, so their unit pins
(`routes/Stacks.allToggle.test.ts`,
`components/hierarchy/HierarchyPanel.close.test.ts`) opt into jsdom with a
per-file `// @vitest-environment jsdom` pragma — the recorded exception to
the suite's node-only default; the pins assert the DOM state IMMEDIATELY
after a native event, never behind `waitFor`.

**V76-R4d.2 closed the remaining URL-bound controls the round-2 audit had
flagged latent** — the SAME optimistic pattern, one jsdom DOM-commit pin
each: `Compare.tsx`'s `dots` checkbox (`Compare.dotsToggle.test.ts`),
`BoardDetail.tsx`'s `live`/`ctx` checkboxes (`BoardDetail.flagsToggle.test.ts`),
`TourDetail.tsx`'s `ctx` checkbox (`TourDetail.ctxToggle.test.ts`), and the
`Tours.tsx`/`Boards.tsx` `status` <select>s (`Tours.statusSelect.test.ts`,
`Boards.statusSelect.test.ts`). `handleHierClose` got
the flushSync same-tick close. The
rest of the audit stays deliberately UNCHANGED: params seeded into
`useState` at mount, buttons, read-only display params, local-state and
server-viewed-state checkboxes, and the review-diff params asserted behind
polling were all classified SAFE and were not touched.

## Themes (`kbc-theme/1`, `V70-A7`)

**The role list IS the theme contract.** `SYNTAX_ROLES` in
`ui/src/themes/derive.ts` is not a convenience list — it is one of THREE literals
that must stay byte-identical to `highlight::HighlightClass`'s wire names
(`crates/kb-code-server/src/highlight.rs`, exported there as
`highlight::ROLES`): the others are `api/types.ts`'s `HighlightClass` union
and `styles/tokens.css`'s `--syn-*` block, with `styles/reader.css`'s
`.kbc-hl-*` rules downstream of both. `lib/decorations.ts`'s `cssClassFor`
does no translation (`kbc-hl-${cls}`), which is exactly why a role added on
the server with no entry here renders as an unstyled span rather than
failing. V72-H2b (D16) widened the set from fifteen to EIGHTEEN
(`string-special`, `constant-builtin`, `punctuation-special`) — adding a
nineteenth means editing all four files, bumping
`highlight::ROLE_TABLE_VERSION` AND every `highlight_salt` (that crate's
CLAUDE.md invariant 11), and pricing the re-paint with `kb-code reextract
--bill` first. The wire is kebab-case, so a multi-word role's CSS class and
custom property are `kbc-hl-string-special` / `--syn-string-special` with
no mapping step in between. The built-in palette in `tokens.css` carries
seven chrome hues where a registry theme's anchors carry eleven, so each
widened role defaults there to its PARENT role's token (byte-identical
rendering) and gets its own hue only through `SYNTAX_SOURCE` — inventing a
hue `tokens.css` does not have would have meant shipping an unmeasured
contrast pair.

`ui/src/themes/derive.ts` is a pure, one-way, side-effect-free derivation
(OL F2: the engine, the generated `registry.gen.ts`/`themes.gen.css`, `apply.ts`
and the shared `ThemePicker` moved to `ui/` so kb uses them too; web-code imports
`@kb/ui/themes/*`; `lib/prefs.ts` keeps kb-code's storage and passes
`builtinFamily: "kbc"` so the built-in family still sets no `data-kbc-theme`):
authored ANCHORS (26 OKLCH values per theme, sourced from
`kb-code-server/themes/registry.json` — see that crate's CLAUDE.md #7) →
~80 ROLES (CSS custom properties) → SURFACES (chrome vars, the 18
`.kbc-hl-*` syntax classes, diff/age/provenance/trust lanes). The direction
never reverses and never becomes circular — a surface never feeds back into
a role, and a role never feeds back into an anchor. The one exception is the
AA REPAIR pass: when a role's contrast against a background the Lane Budget
says it can actually sit on falls under its floor, ONLY the OKLCH lightness
is nudged (hue and chroma preserved), and every repair is emitted as a
comment in the generated CSS — a repaired vendor value must never be
presented as an authored one. `derive.ts` is deliberately a single
self-contained file with no relative imports (the dev-time node scripts
`ui/scripts/gen-themes.mjs`/`theme-lint.mjs` import it directly by its `.ts`
specifier, relying on node's built-in type stripping, which has no
`.js`→`.ts` resolution rewrite) — do not split it without checking both
scripts still resolve it. `npm run lint:themes` (WCAG AA + APCA + Oklab
state-separation, CVD-simulated) is a CI gate in `ci-code-spa`; it must stay
that way — a palette regression should fail on its own named step with the
offending pairs listed, not surface as an unexplained vitest assertion three
files away.

A look with `pack` in the registry is NOT in `themes.gen.css`: `ui/src/themes/looks.ts`
loads it when chosen and keeps it in `localStorage`. So eager code imports
`themes/index.gen.ts`, never `registry.gen.ts` (`src/lib/themesEager.test.ts`).

**Every `var(--name)` must resolve (V80-C1).** Three independent v8.0 review
passes (R0 on `tours.css`, R4 on `--fg`/`--fg-dim` — ~65 references across
five files, R5 on `branches.css` + a named list of six more) each found the
same bug: a `var(--name)` referencing a `--name` nothing declares. CSS hides
this — an invalid `var()` doesn't error, it makes the declaration invalid at
computed-value time, which silently falls back to the inherited value
(`color`, `font-family`, …) or the property's initial value (`background`,
`border`, `box-shadow`, …: transparent / none / 0) — a plausible-looking
render that is simply wrong, and worse under a theme nobody's screen was on.
`npm run lint:css-vars` (`../ui/scripts/css-undefined-vars.mjs`, wired into
`ci-code-spa`) statically scans every `var(--…)` under `src/**/*.css` (and
`.ts`/`.tsx` string literals) and fails on any reference that has no
fallback, or whose name no `--name:` declaration (or TS/TSX assignment, e.g.
an inline `style={{ "--x": … }}`) defines. Since LINT1 a fallback does NOT
rescue an undeclared name: `var(--space-1, 4px)` is a hit, because a literal
only hides a made-up token. A declared-but-sometimes-unset name keeps its
fallback; the nested `var(--a, var(--b))` is checked at every level.

## The Desk (`V70-A4`, design §P1)

`desk/deskState.ts` is the reducer that owns the shell's geometry — five
regions (left dock, main with one or two panes, right rail, bottom drawer,
two icon stripes). **`react-resizable-panels` is the resize MECHANISM
only, never the source of truth**: sizes flow OUT of this reducer into the
library (`defaultLayout` at mount, imperative `setLayout` afterwards) and
back IN only through `onLayoutChanged`'s `isUserInteraction` branch — never
`autoSaveId` (an opaque per-group localStorage blob that a preset, the
keyboard resize submode, `?desk=` or a future CLI could none of them
address). `deskState.ts` reads/writes NO ambient (`Date`, `window`,
`localStorage`) directly — `loadDeskState`/`saveDeskState` take an explicit
`StorageLike` so the unit suite (which runs `environment: "node"`) can
exercise every branch, including corrupt-blob recovery, without a DOM. A
preset (`desk/presets.ts`, `Read`/`Review`/`Explore`/`Present`) is a WHOLE
`DeskState`, never a patch — reading one preset's table tells you its
ENTIRE geometry with nothing inherited from whatever the desk happened to
be before, which is what makes a double-click reset exactly reproducible. A
human drag marks the desk dirty; a preset never silently overrides a dirty
desk.

**A narrow window shows one side at a time, and saves none of it**
(`desk/room.ts`). Below 1180 px the rail gives way to the code, below 960 px
the dock does too; opening one puts the other away. That is a view of the
desk, not a change to it: `DeskState` keeps what was saved, and a wide window
brings it back. So never read `regions.dock.collapsed` or
`regions.rail.collapsed` to learn what is on screen; ask
`desk.isCollapsed(region)`, and open or close with `showRegion` /
`hideRegion`. A side dragged to nothing is hidden and keeps its width. The
rail keeps its room while a file loads and gives it back only once there is
nothing to inspect (`railUnavailable`). The desk's own controls (save the
workspace, the layout menu) stand in the drawer's strip, never over it.

Two e2e goldens gate any shell change (`e2e/desk-landmarks.spec.ts`,
`e2e/desk-viewport.spec.ts`): the **landmark golden** (region identity,
order and `data-region` addressing are identical across every center mode —
a mode may collapse a region, never move or rename one) and the **viewport
golden** (at 1280×720 with the default desk, the code region is ≥80 columns
× 28 lines, computed from CodeMirror's REAL character advance and line
height — never an assumed ratio; the drawer opens as an overlay rather than
violating that floor). Mobile (≤860px) is ONE column: the rail is the
single bottom sheet with its own tab strip, and the drawer lives INSIDE
that sheet — never a second sheet (the same "one mobile entry point" rule
root CLAUDE.md #30 states for the pre-Desk inspector rail).

## Workspaces v0 (`V70-A10`, D26)

A workspace is a server-side `reading_sets` row with `kind: "workspace"` —
see `kb-code-server/CLAUDE.md`'s invariant 9 for the storage side; this SPA
never treats it as a new client-side entity either. `lib/workspaceDirty.ts`'s
`isWorkingSetDirty` is a narrow, deliberate comparison: it is dirty **iff the
ordered list of open file PATHS differs** (length, membership or order)
from the workspace's saved entries. A line-number drift, a re-anchored
ref, or a new workspace note on an otherwise-unchanged file set is
deliberately **not** dirty — none of those is something "Save workspace"
itself would silently re-capture (the composer re-reads live cursor
positions at save time regardless of the dirty flag). Do not widen this
comparison to cover content drift without re-reading D26's own stated
grammar first — "dirty" here answers one question only: has the FILE SET
changed.

## The current review (`V80-M3`)

"Which review am I working" is a per-repo BROWSER marker
(`lib/currentReview.ts`), not a server fact — the daemon has no route, no
table and no wire type for it, the same CLI-parity exemption
`lib/reviewDrafts.ts` already carries. It lives in `sessionStorage` under
`kbc:current-review:<repo>` (never `localStorage` — a marker that outlived
the tab would resurface weeks later pointing at a closed or deleted
review), and a plain `useSyncExternalStore` pub-sub (the `lib/
publishMarks.ts` idiom) is what lets the TopBar chip, the reader and the
search results chip — three separate React subtrees with no shared owner —
agree within one tab, since `sessionStorage` fires no `storage` event for a
same-tab write.

**The URL mirror is reader-only.** `?review=<id>` rides `lib/codeUrl.ts`'s
`appendReviewParam`/`parseReviewIdParam` (the `pane2`/`sym`/`ent`/`trail`
precedent: a scalar appended LAST to an already-built URL, never a second
grammar) and `nav/location.ts`'s Location Contract (`Location.review` on
`mode: "reader"` only — `ReviewLoc` reused with just `id` populated).
`transition()` needed no new clause: a review-only change falls through to
the existing generic `encode(...) !== encode(...)` catch-all in rule 5 and
comes out a `replace`, same as a rail-tab or trail-only change already
does — never a `push`, never a `none`.

**Precedence, and why it can't loop.** A `?review=` present on load SETS
the session marker (a shared link wins over stale session state — see
`Reader.tsx`'s sync effect). Once the marker is set, landing on ANY reader
URL for that repo with no `?review=` re-appends it via one `replace`
("navigation inside the reader keeps appending it while the state is
set") — the effect's dependency list includes every URL-affecting param
this route reads, not just `review` itself, because most of `Reader.tsx`'s
own internal `navigate(codeUrl({...}))` calls build a URL from scratch and
drop `review` even when the path is unchanged; the check itself is
idempotent (a landing that already matches session state is a no-op), so
re-running it on every navigation converges in at most one extra
`replace`. Clearing the TopBar chip's `×` clears the session marker AND
strips `?review=` from the current URL in the same action (`lib/
mergeCurrentSearch` — a no-op strip on any page that never carried the
param).

**Set/show.** Entering a Room (`ReviewDetail.tsx`) or the review diff
(`ReviewDiff.tsx`) auto-sets the marker (no click); the Room's own "Work
this review" button re-affirms it explicitly. `Reader.tsx` flips
`InspectorRail`'s `hasReviewContext` to `!!currentReview`, making the rail's
Review tab selectable. Search results (`components/search/
SearchSection.tsx`'s `reviewFilePaths`/`reviewFileRepo` props, wired from
ONE `useReviewFiles` fetch in `routes/Search.tsx`/`components/Omnibox.tsx`,
never a per-row fetch) mark a hit whose path is in the current review's
changed files with a LINE-style `in review diff` chip — never hue-only.

**Binding a comment to a review, from the plain reader (`V80-M2`, riding
M0's `PUT`/`DELETE /api/annotations/{id}/review`).** The composer
`AnnotationsPanel`/`DiffLineComposer` share (`components/annotations/
ReviewBindSelector.tsx`) lists the repo's OPEN reviews and preselects the
current review (a one-time seed on mount, not a standing sync — see that
component's own doc for why re-clobbering a deliberate mid-session choice
every time the ambient marker changes elsewhere would be the wrong
trade-off); submitting with a review chosen passes `review_id` (`ps`
omitted → the review's latest, `side: "new"` — this composer only ever
anchors to CURRENT working-tree/blob content, never a historical diff
side). The selector's own hint line reads `useReviewFileBindHint`
(`hooks/useReviewComments.ts`): "will appear in the Room of &lt;title&gt;"
by default, or "not in this review's diff — anchors to ps N's tip" once
that hook POSITIVELY knows the file isn't one the target patchset's diff
touches (comments-wire `in_diff` when a thread already exists there, else
the review's files-at-latest-ps list — never a guess while still
loading). Every Notes-panel card for a top-level (non-reply — a reply has
no scope of its own) annotation carries its binding as a chip ("in review
&lt;title&gt;", linking to the Room) plus bind/rebind (opens the same
selector inline)/unbind actions (`useBindAnnotationReview`/
`useUnbindAnnotationReview`, `hooks/useAnnotations.ts`) — belt-and-braces
invalidating `["reviews", repo, "comments"]` themselves alongside the
`annotation.changed` SSE bridge's own prefix invalidation on either event
a bind/rebind emits. What that bridge does NOT reach (v0.44, A9.f6):
`annotation.changed{review_id}` prefix-invalidates every `["reviews", repo,
…]` key (comments, findings, impact …) but NOT the repo-less unified-inbox
query (`["inbox","unified"]`, `useUnifiedInbox`), so a bind/unbind's effect
on an inbox row's `human_open` lands on that query's 30 s `staleTime`, not
instantly. A bind/rebind moves the WHOLE thread (replies included) and a
finding-backed annotation refuses both with 409 (the finding owns its
scope). The rail's Review tab (`components/reviews/
ReviewFileThreadsPanel.tsx`) replaces M3's "arrives with M2" stub: the
current review's threads for the FOCUSED file (`useReviewComments`, the
SAME query the Room's own cards share), a header caption from the SAME
`in_diff` hint the composer's selector reads, and a "Comment here" door
that seeds the composer at the focused pane's own caret line and opens
the Notes tab (the composer then preselects this same review with no
further plumbing).

## Search grammar and match rendering (kbcq/1, `V71-D1`)

`lib/kbcq.ts` is a MIRROR of the daemon's `search/grammar.rs`, not a
derivation of it — neither generates the other, and the only thing keeping
them from drifting is ONE shared fixture,
`crates/kb-code-server/grammar/kbcq.golden.json`, which BOTH sides' golden
tests walk (`lib/kbcq.golden.test.ts` here, `golden_corpus_matches_the_rust_parser`
there). Touch the grammar on one side and the other side's test fails,
naming the case. Reading across the crate boundary is fine in a TEST (vitest
runs from the repo, exactly as `commands/registry.gen.test.ts` does); the
BUNDLE may never do it, and `kbcq.ts` imports nothing outside `src/`.

ONE divergence is documented rather than hidden: for a bare `/…` text query,
"is this a regex?" is decided by trying to compile it, and the two sides use
different engines (Rust's `regex` crate vs ECMAScript `RegExp`). Where they
disagree the DAEMON's answer is the real one — this side's `text_mode` is a
display hint, never something the SPA sends.

**Ranking is not a client concern.** kbcq/1's rule is one matcher, nucleo,
server-side; the daemon returns its match positions as UTF-16 ranges on
`FileHit`/`SymbolHit`, and `lib/matchRanges.ts` (`fromWire` → `sliceRanges`
→ `highlightSegments`) turns them into `<mark>`-able segments.
`lib/speedSearch.ts` keeps its ~19 list-filter call sites but is DEPRECATED
as a matcher and re-exports the rendering helpers from `matchRanges.ts`; do
not add ranking logic to it (V71-F1's tree filter is what finishes its
retirement). A symbol's ranges index the `Container::name` HAYSTACK, not
`path` and not `name` — re-base them with `sliceRanges` rather than
re-deriving a match client-side.

## The results page (`V71-D2`)

`routes/Search.tsx` is a LENS over the same `GET /api/search` the Omnibox
calls and the same `SearchSection` renderer — not a second search app. Four
rules, each with a home:

**Every control WRITES the query.** `lib/kbcqEdit.ts` is the one builder
(`appendClause`/`removeClause`/`toggleClause`/`setLane`/`setGroup`/
`setFacets`); the facet rail, the scope chip and the grouping control all go
through it, and NOTHING on the page holds filter state of its own. A filter
you cannot see in the box is not in force. Every function VERIFIES its edit
by re-parsing with `kbcq.parse` rather than trusting a substring — a
`lang:ruby` inside a quoted phrase is a TERM, and only the parser knows
that. Do not add a second writer; `kbcqEdit.test.ts` walks `FILTER_SPECS`
and fails on a key this module cannot round-trip.

**Refinement is not a matcher.** `lib/refine.ts` narrows the page the
daemon already returned — orderless, literal, smartcase, `!needle`
excludes — and only ever REMOVES rows: it assigns no score, preserves the
server's order, never re-queries, and the page reads "N of M shown". If a
`score` field ever appears in that file, kbcq/1's one-matcher rule has been
broken client-side. Grouping is the SERVER's (`section.groups`);
`lib/searchPage.ts` slices `results` by the group's own `indices` and never
re-derives a key — which is what makes the page and `kb-code search --json
--group dir` agree by construction. Grouping runs BEFORE refinement,
because the indices address the unfiltered array; a refined section drops
`groups` rather than remapping them.

**The page's keys are registry rows, dispatched by the page.** They are
`scope: "search"` (a scope coactive with `global` and `palette` ONLY — the
results page is not coactive with the reader or the tree, which is what
lets it bind `Down`/`Up`/`Tab`/`Enter` with no conflict) and
`dispatch: "surface"`, because the query box holds focus and `CommandRoot`'s
guard 1 (`isTypingTarget`) stops the window host before it ever sees them —
the palette's own pattern. Consequently **no bare printable key may be
bound here**: it would be typed into the query box instead of firing, which
is the same "structurally unreachable" shape V70-K1 fixed for the buffer.
`routes/searchCommands.ts` declares the owned ids as a union, `SearchHandlers`
is a TOTAL `Record` over it (so a declared id with no handler does not
compile), and `searchCommands.test.ts` walks the generated registry BOTH
ways — closing, for this one surface, the gap the keyboard section above
names ("there is no test today that a shipped central row has a registered
handler in every reachable route").

**History and saved searches never leave the browser.** `lib/searchHistory.ts`
is pure over an injected `StorageLike` (`desk/deskState.ts`'s shape) and the
recorded cut is in its header: there is no `saved_searches` table and no
`kb-code search saved` verb, so CLI parity for a saved search is the copied
`kb-code search '<kbcq>'` line. The preview is peek-first (it never takes
focus, never navigates) and DEBOUNCED, because `GET /api/file` bumps the
store generation on every read (recon R1) and previewing per keystroke would
rebuild the daemon's files/symbols snapshots between arrow presses.

## Usages and actions (V71-E2)

`lib/usages2.ts` is the dock's whole numeric half, and it exists so
`components/usages/UsagesDock.tsx` renders without counting. **The server's
totals are never re-derived**: `Usages2Out.totals`/`kind_totals` are the
TRUE counts BEFORE the per-class cap and `capped[]` names any class that
hid rows, so `censusOf` reports them verbatim. The ONE number this module
computes itself is how many of the RETURNED rows the chips currently hide,
and it is emitted as a `CensusReason` line — which is what makes "a count
never changes without an on-screen reason" a testable property rather than
a habit. Chips filter the PAGE, not the query (`/api/usages/2` takes no
filter params — V71-E1 cut them because a param no caller sends is dead
surface), so a filtered view of a CAPPED page shows both facts at once.
The grep lane (`/api/xrefs`) survives as an explicit "mentions" chip with
its own field and its own count, NEVER folded into `totals` — the recon
found kb-code already shipping three disagreeing "usages" numbers, and one
number for two questions is how that happened. `session`/`author`/`age`
grouping is deliberately absent: it needs a blame join this wire does not
carry, and an axis whose every row reads "unknown" is the dead surface this
milestone is about.

`]u`/`[u` (`usages.next`/`usages.prev`) carry **no `vim_kind`, on purpose**,
following the `] d`/`[ d` precedent exactly. Re-read the keyboard section
above before "fixing" that: `[`/`]` is a MIXED prefix (`[c`/`[f` are vim's,
`[d`/`]d` are not), so `shouldWithholdFromBuffer` lets the prefix through,
the SECOND key is never withheld (`chordPendingLength !== 0` short-circuits
the guard), and the vim reducer no-ops on a continuation it does not
recognise. Adding a vim arm here would fire the step TWICE. Bare `.`
(`action.panel`) needs no arm either, for the other reason the guard gives:
it resolves EXACTLY and carries no `vim_kind`, so the buffer never claims
it (the same path `U`/`f`/`s` take after V70-K1).

`lib/actionOps.ts` is the menu's pure half. Two rules: `resolveOp`'s
`default` branch assigns to `never`, so a new `ActionOp` variant on the wire
fails the BUILD instead of silently doing nothing; and every navigation goes
through `lib/codeUrl.ts`/`nav/location.ts` — the server hands over an
ADDRESS and this side never assembles a second URL grammar (root CLAUDE.md
#35, enforced by `nav/rawUrls.test.ts`). The `contextmenu` override is ONE
delegated document listener scoped to `.kbc-codeview`, never a
per-component handler (two menus fighting over one nested event is the
documented failure), Shift+right-click passes through, and the mobile path
uses its own 500 ms pointer timer rather than `contextmenu` (unreliable on
iOS since 13.1) opening the SINGLE bottom sheet.

## The file tree (kbc-tree/1, `V71-F1`)

`FileTree.tsx` renders rows it did NOT compute. The projection, the
decoration aggregates, the trust class on an inferred grouping and the
match ranges all arrive from `GET /api/tree/2`; this component's job is to
say which groups are OPEN (`expand=`) and to render honestly. **Do not
re-derive a count, an aggregate or a rank here** — that is how a second
implementation starts, and the server-side module doc names it as the
tree's own top risk.

Three consequences worth stating separately:

- **`lib/treeQuery.ts` contains no grammar.** kbcq/1 pays for a
  golden-pinned TS mirror (`lib/kbcq.ts`, § above) because the search box
  renders its own diagnostics before a round trip; the tree box does not,
  so `routeFilterBox` is a SHAPE rule — structured-looking text
  (`role:spec`, `$generated`, `a && !b`) goes to `?scope=`, anything else
  to `?filter=`. When it guesses wrong the daemon answers
  `scope_applied: false` with a note and the UNSCOPED tree, so a wrong
  guess costs one caption and never a wrong answer. Adding a third parser
  here would be the lock-step cost with none of the benefit.
- **The honesty strip is not decoration.** `notes`, `diagnostics`,
  `truncated`, `scope_applied: false` and `unplaced_total` are rendered
  VERBATIM, each in its own `[data-kbc-tree-note]`. Summarising them, or
  showing the tree without them, re-creates exactly the "a projection
  that hides work" failure the wire exists to prevent.
- **kbc-tree/1 is INDEX-only.** While a non-default ref is being browsed
  the dock keeps the pre-existing per-directory `GET /api/tree` listing,
  adapted into the same row shape by `lib/tree.ts`'s
  `legacyRowsToTreeRows` (no facts, no trust, no ranges — absent, never
  zeroed) and captioned. Only the DATA SOURCE branches: the render, the
  keyboard model and the `FileTreeHandle` are one. Tree-as-of-a-ref
  proper is deferred.

The eleven new registry rows are `scope: "tree"` except `tree.reveal`,
and the keyboard audit behind that is worth not repeating: **`gr` was NOT
claimed** even though the evidence report asked for it. `g r` is
`reader.find-references`, and every other `g`-prefixed row in reader scope
carries a `vim_kind` — so `g` is currently a PURE vim prefix that
`shouldWithholdFromBuffer` withholds outright. Adding any GLOBAL
`g`-prefixed row would make `g` a MIXED prefix inside the CodeView and
change what the buffer guard does with every `g` chord (§ Keyboard's
"every, never any" rule, from the other direction). `Space g f` is the
leader family that V70-K1 already made reachable from inside the buffer.
`]c`/`[c` in tree scope (depth 10) are a designed SHADOW of the reader's
`commit.next`/`commit.prev` (depth 20), not a conflict — `commands
doctor`'s conflict pass only gates two coactive scopes at the SAME depth.

## The dossier center mode (`entity/1`, `V72-G1.2`)

`?ent=<fqn>` puts the reader shell into its `dossier` CENTER MODE. Four
rules, each with a home.

**It is a MODE, not a route.** `routes/Reader.tsx` derives
`centerMode={dossierMode ? "dossier" : "reader"}` from the URL and renders
`components/entity/DossierView.tsx` in place of the panes; nothing else
about the shell changes. That is D1's rule ("any new surface lands in an
existing REGION") and it is CI-checked rather than promised:
`desk-landmarks.spec.ts` now loops both entries of
`desk/centerModes.ts`'s `SHIPPED_CENTER_MODES` and asserts a byte-identical
region set for each. Each mode in that loop declares its OWN "the center
has painted" selector — the spec used to wait on `.kbc-codeview` for every
mode, which would have failed the dossier for the sin of not being a code
buffer. A future third mode adds one line to `SHIPPED_CENTER_MODES`, one to
that `MODES` table, and no new region.

**One read, two renderers.** `hooks/useDossier.ts` owns the single
`GET /api/entity/dossier` query; the center and the rail's Members
section, inside the Understand home (`components/entity/DossierRail.tsx`), both render the `DossierOut` it
returns. Neither fetches. This is kbc-tree/1's "one projection, two
renderers" rule (see `kb-code-server/CLAUDE.md` invariant 17a, whose own
stated top risk is exactly this pair drifting) applied to a second wire —
and it is why the member ordering lives in `lib/dossier.ts` rather than in
either component.

**Every count comes off the wire; `rows.length` is never the headline.**
`entity/1` sends each list's TRUE `total` beside an explicit `truncated`
precisely because the rows in hand are a CUT of it. So `lib/dossier.ts`'s
`usageGroupCensus` reports `group.total` verbatim and states "N of M shown"
as a separate fact, "show more" RE-FETCHES with a higher `usages_per_kind`
(the rows a smaller cut did not return were never in the browser to
reveal), and the `inherited` toggle is a re-fetch for the same reason — it
changes what the SERVER sends, not what this side hides. `honesty.state`'s
`partial`/`empty` render as a header caption naming the budget and every
lane it dropped, in the server's own `budget.order`; `honesty.notes` are
rendered one per note, verbatim, exactly as the tree's honesty strip is.
Trust renders through the shared `TrustBadge` (LINE STYLE, kbc-theme/1's
Lane Budget) and never through a hue this feature picks.

**`lib/dossier.ts`'s string comparator is `cmpStr`, not `localeCompare` —
do not "modernise" it.** `dossier.rs` sorts members with `a.name.cmp(&b.name)`
(code-point order, so `TAX_RATE` precedes `total`); `localeCompare`
collates case-insensitively and reverses that pair. Since the default
`visibility` sort must be a NO-OP over the order the response already
arrived in, a different comparator silently REORDERS the wire —
`dossier.test.ts`'s golden walk caught exactly that and is what keeps it
caught.

**The tree scoping is the EXISTING scope mechanism.** Dossier mode passes
`FileTree` a `derivedScope` of `ns:<fqn>` — kbc-scope/1's own `ns` atom
over the V71-G0 entity index — so there is one tree, one wire and one
honesty strip. A typed scope `&&`-joins with it (the grammar's own
composition) and a typed fuzzy filter rides alongside as `?filter=`;
neither silently replaces the shell's scope, and the "scoped to <fqn>"
chip is the positive counterpart to the strip's `scope_applied: false`
refusal.

**Keys.** `Space e d` (open, ungated), and `i` / `M` / `] s` / `[ s` gated
`when: center == dossier` via the new `center` context key. Bare `i` and
`M` are safe from inside a focused CodeView for a reason worth keeping
written down: the vim reducer reacts to them ONLY under the `g` prefix
(`gi` = impact, `gM` = mnemonics), so neither carries a `vim_kind`, guard 2
resolves them exactly and lets them through, and nothing fires twice.
`] s`/`[ s` carry no `vim_kind` either, following the `] u`/`] d`
precedent exactly (§ Usages and actions above) — `[`/`]` is a MIXED
prefix, so a vim arm here would fire the step TWICE. The dossier rail's
`j`/`k`/`Enter` are deliberately NOT registry rows: `rail` scope declares
exactly one row today, so there is no convention to join, and the list
obeys the focused-panel rule instead — it stops only the keys it handles
(`railListHandlesKey`), leaving every chord and global command to reach
`CommandRoot`.

## Comments/1 in the SPA (`V72-J2`, D8, Track J)

comments/1 (server: `crates/kb-code-server/src/comments/`) is a repo-wide
scanner over eight comment kinds (doc/annotation/directive/section/licence/
generated/commented_code/prose), each carrying a per-request, never-
persisted `state` (fresh/drifted/unknown/aged/unreasoned/none). This unit
gives it four SPA surfaces, each with a home already named by an existing
convention — nothing here invents a new one.

**The gutter is slot FOUR, not a rail row.** kbc-theme/1's Lane Budget
(`themes/LANE-BUDGET.md`) says the intent/comment column is "gutter slot
four or a rail row, never a fifth slot." `CodeView.tsx` had exactly THREE
`editor/lineGutter.ts` gutters before this unit (blame, the existing
annotations/review gutter, diagnostics — PRR-U9's own comment already
numbers itself "a THIRD `createLineGutter` call"), so comments/1 is the
fourth: `commentGutterHandle`, its own `StateField`/`StateEffect` pair
(the factory's own "each call needs its own identity" contract), the
`.kbc-comment-dot--<kind>` fill + `.kbc-comment-dot--state-<state>` BORDER
STYLE (never hue-only — the Lane Budget's "trust is a line style" rule,
applied here to comments/1's own state vocabulary). `lib/comments.ts`'s
`commentGutterMarkers` marks every line in a block's `[line_start,
line_end]` range, mirroring `lib/diagnostics.ts`'s own region-spanning
convention.

**Three modes, one client-side filter, zero server calls.** `all` (every
kind) → `quiet` (only `annotation`/`directive` rows that carry a non-`none`
STATE — a `doc` row is hidden in quiet even when fresh, since quiet's whole
point is "just the actionable directives/annotations") → `doc-only` (doc
rows only, any state) → back to `all`. `Space C c` cycles it
(`comments.gutter-mode-cycle`); persisted in `kbc:prefs` under
`commentGutterMode` (`lib/prefs.ts`'s `load`/`saveCommentGutterMode`), same
browser-local posture every other reading toggle here takes. A mode NEVER
hides a comment class silently — the toolbar's mode chip
(`[data-kbc-comment-gutter-mode]`) always names which of the three is
active.

**The rail's Comments section is UNCONDITIONAL.** Unlike Review/Dossier (gated
on "does this file have one"), every file the scanner covers has an
honest, possibly-empty, comments/1 list — so Comments is always offered. It
was a tab (`RAIL_TABS`, then seven) until v9.0, when the rail became five homes
plus All (see "The One Language chrome" below); it is now a section of the
Facts home, still reached by `Space R c`. `components/comments/CommentsPanel.tsx` renders the WHOLE
file's comments/1 rows regardless of the gutter's own display mode (the
gutter mode is a reading filter over the margin, never a second index).

**Doc hover is additive-only, keyed off the SAME already-fetched data.**
`editor/hoverTooltip.ts`'s existing `renderHoverDom` (the CM6 identifier
tooltip) gained one optional parameter, `docComment` — the comments/1
`doc` row for the hovered symbol (`lib/comments.ts`'s
`findDocCommentForSymbol`, matched by `symbol.name` within the CURRENT
file's own `useCommentsFile` result; no second fetch). Absent/`null`
renders byte-identical to before this unit. When present it appends, right
after the existing `sym.doc` paragraph: the freshness caption
(`freshnessCaption` — "fresh" / "drifted N days (code moved at `<sha>`,
doc last touched at `<sha>`)" / "unknown: `<reason>`" / …, NEVER a verdict
about whether the comment is wrong, per `comments::drift`'s own rule), and
— only when the doc is YARD-shaped (`@param`/`@return`) AND the hovered
symbol's `signature` string has parameters to compare against — a "YARD ≠
signature" chip (`yardSignatureDisagreement`, pure/client-side/golden-
pinned) naming which names are undocumented or over-documented, never
which side is right. This surface is a deliberately narrow append: V72-I2
(landing around the same time) also touches this tooltip/peek pipeline —
expect an append-only rebase here, keep both additions.

**The claim → annotation bridge adds ONE value, not a table.**
`annotations::INTENT_CLAIM = "claim"` (`crates/kb-code-server/src/
annotations.rs`) is the one genuine server change this unit makes: `intent`
validation there is route-boundary string matching with no SQL `CHECK`
behind it (that fn's own doc), so widening the seven-value vocabulary by
one is the whole change — no migration, no new table, no new column. The
bridge (`lib/comments.ts`'s `deriveBridgeRows`) NEVER mints its own id or
back-reference: a bridgeable comment (an `annotation`-kind row whose
keyword is in `GET /api/comments/keywords`'s `todo_family`, never
hardcoded) and an `intent: "claim"` annotation are joined by CURRENT LINE
— both sides are independently re-resolved against the same live blob per
request (comments/1's scan; `annotations::resolve`'s own content-hash
carry-forward), so "same live line" is the honest, already-existing
matching mechanism; there is no fifth identity to invent. Four states,
derived per render, never stored: `open` (comment, no claim) / `tracked`
(open claim, comment present) / `resolved` (claim resolved, regardless of
whether the comment remains — "resolved but the TODO text remains" is
still `resolved`) / `gone` (open claim, comment no longer at that line —
an orphan, surfaced via the SAME carry-forward ladder the annotation's own
`stale`/`line` fields already ride, never hidden). `Space C t`
(`comments.track-as-annotation`) creates the annotation through the
EXISTING `POST /api/annotations` path (`lib/annotations.ts`'s
`buildCreatePayload` shape, called directly with `intent: "claim"`); it
never edits source — a "fix via suggestion" door stays the existing
suggestion composer's job, not this bridge's.

**`~comments` is a NEW dashboard; `~todos` is untouched, not redirected.**
`routes/Comments.tsx` (`Space g m`, `nav.comments`) defaults to the
ACTIONABLE slice — three parallel `GET /api/comments?state=<lane>` calls,
one per `lib/comments.ts`'s `ACTIONABLE_STATES` (a small mirror of the
server's `comments::drift::ACTIONABLE_STATES`, since no wire response
carries that list), the exact shape `kb-code comments audit` prints —
each its own server-paged section with a TRUE total, never a client
slice. Facet chips (kind, keyword, path prefix, off `GET
/api/comments/summary`'s exact counts) narrow every lane's query at once;
"show everything" swaps to one unfiltered, still server-paged list.
`routes/Todos.tsx` (`~todos`, `Space g t`) is DELIBERATELY unchanged byte-
for-byte (its own wire, its own specs, its own `PageId` all keep working)
— it gained one discoverability LINK to `~comments`, not a redirect,
because folding it in cleanly would mean re-deriving its exact TODO-family
row set as a `~comments` preset and this unit chose not to grow the query
grammar for that; a future unit may still retire the standalone page once
that preset exists.

**Registry rows (`crates/kb-code-server/commands/registry.json`, group
`Comments` + one `Go`/`Rail` row each):** `nav.comments` (`Space g m`,
`m` because `c` is `nav.canvas`), `rail.tab.comments` (`Space R c`),
`comments.gutter-mode-cycle` (`Space C c` — a NEW `Space C` leader prefix;
`Space c`/`Space m` are already `diff.context-cycle`/`diff.map-toggle`,
which the shadowing lint (`kb-code commands doctor` check 6) forbids a new
`scope: global` row from reusing), `comments.next`/`comments.prev` (`]
m`/`[ m` — `]c`/`[c` are `commit.next`/`commit.prev`; deliberately NO
`vim_kind`, following the `]u`/`[u`/`]d`/`[d`/`]s`/`[s`/`]p`/`[p`
precedent: `[`/`]` is a MIXED prefix, so `CommandRoot`'s guard 2 lets it
through and the vim reducer no-ops on a continuation ('m') it does not
recognise), `comments.track-as-annotation` (`Space C t`),
`comments.open-card` (`Space C o`). None of the six carry a `vim_kind` —
every one is a `Space`-leader chord or a `[`/`]`-prefixed mixed chord, and
D2's "Space is only the leader" plus the mixed-prefix precedent both mean
none of them needs a vim-layer forwarding arm.

## Facts / aug-lane/1 (`V76-R3a`, H4b)

Facts is a **rail tab + hover + variants on existing gutters**. kbc-theme/1's
Lane Budget assigns the intent/facts column "gutter slot four or a rail
row, never a fifth slot"; V72-J2 took slot four for comments/1, so Facts
MUST NOT add a fifth `createLineGutter` call (`lib/lanes.test.ts` counts
the four in `CodeView.tsx`).

- **Rail home** `facts` (`Space R f`) — UNCONDITIONAL like comments/trail.
  `components/lanes/FactsPanel.tsx` groups `GET /api/lanes/facts` by lane
  (enabled / disabled-with-reason / empty-with-reason). Trust is LINE STYLE
  (`kbc-trust-*` / orphan dotted + glyph). `age_secs` folds into a
  display-only "aging"/"stale" caption (`freshnessCaption` — never rewrites
  the wire class). A "lanes" chip links to `~lanes`.
- **Diagnostics gutter (slot 3)** — rubocop/SARIF facts ride as a variant
  (`source=lane`, square marker `.kbc-diag-dot--src-lane`). The inspector
  Diagnostics card says `lane:<id>`.
- **Blame gutter (slot 1)** — coverage is a band variant (covered /
  uncovered / no-data), toggled from the Facts tab / `Space R g`, **off by
  default**. `git.behavior` stays rail-only.
- **Hover** — `FactsPeek` in PeekPanel's `cardExtra` (the V72-I2 slot).
- **Dock** — `~lanes` (`Space g l`), `GET /api/lanes`. Unmodelled in
  `PageId`, same footing as `~rails`.

## Review diff v2 (`V73-K2a`, design §D9, Track K)

`routes/ReviewDiff.tsx` is the full-page review reader. Diff v2 added a
file-map COLUMN, per-HUNK state, a patchset SWITCHER, a context DIAL, noise
LABELS and a DRAFTS tray. Five rules, each with a home.

**The URL is the only state.** `?ps=` · `?ctx=` · `?noise=` · `?map=` ·
`?file=` · `?hunk=` join `lib/codeUrl.ts`'s `ReviewDiffHrefOpts`, appended
LAST so every pre-V73 golden row is byte-identical, each omitted at its
default, each with a TOTAL parser (`parseDiffPs`/`parseDiffCtx`/
`parseNoiseMode`/`parseDiffMap`) that degrades junk to the documented
default rather than throwing. There is no parallel store: a reload
reproduces the view, and `routes/ReviewDiff.tsx` writes every one of them
through ONE `setParam` helper with `replace: true` (a view knob is not a
navigation step — the pre-existing `view`/`overlay`/`tour` writers already
had that posture). `?ps=a..b` is the interdiff range; `parseDiffPs`
REFUSES an inverted range rather than swapping it, because guessing which
end the operator meant is the quiet repair this codebase does not do
elsewhere.

**A hunk has a content-addressed NAME.** `lib/diffHunks.ts`'s `hunkId`
(`kbc-hunkid/1`) hashes the path plus the hunk's own `+`/`-` lines and
deliberately NOT its line numbers or its `-U3` context, so the id survives
a rebase — which is what lets `review_hunk_viewed` (migration V0030) store
a viewed mark that follows the CHANGE rather than a position. The daemon
stores these ids opaquely; the addressing scheme lives here. The stated
price is that two identical changes in one file collide onto one id, which
is why the hunk id is never used as a comment/finding anchor — those keep
the server's carry-forward ladder. Bumping the recipe means bumping the
schema string: an old id then simply stops matching, so a viewed hunk
reads UNVIEWED, never the reverse.

**Noise is a LABEL, never a filter.** `lib/diffNoise.ts` owns the five
classes (`generated` · `whitespace-only` · `moved` · `rename-only` ·
`large`), each with its RULE as a sentence that the chip's `title` shows
verbatim plus a `detail` naming this subject's own evidence.
`?noise=collapsed` COLLAPSES a labelled hunk — visibly, still counted in
the census, one click from open — and `noiseCollapses` is the single
function that decides it, so "a label is not a filter" is one assertion
rather than a habit spread over three components. Two honesty carve-outs
are load-bearing: hand-authored `migrations/` are NOT `generated` (they are
the change, not a rendering of it — only schema DUMPS are), and the `moved`
rule searches only the file diffs the page has actually loaded, so a
`moved` label that appears always names its counterpart file while its
ABSENCE claims nothing. `buildMovedIndex`'s own `scanned`/`capped` census
is what keeps that partiality on screen.

**Widened context is fetched, never synthesised.** `GET /api/diff` is
hardcoded to `git diff -U3` and this unit did not add a context param to
it; `?ctx=10|full` and the per-hunk "expand 10 more" splice REAL rows out
of `GET /api/file?ref=<patchset tip>` (`lib/diffContext.ts`). When that
fetch has not landed — or the file is binary, or the ref is gone — the hunk
renders at its wire width under a caption naming why. The line arithmetic
lives in that module and is unit-pinned because it has a trap: a context
row ABOVE a hunk and one BELOW it use DIFFERENT old-side deltas whenever
the hunk is not size-neutral, and using one for both silently mislabels
every gutter number under it.

**Drafts are browser state; publish is one transaction.**
`lib/reviewDrafts.ts` keeps composed comments/questions in
`sessionStorage` per `(repo, review)` — a recorded CLI-parity exemption of
the same kind `lib/searchHistory.ts` carries, and `sessionStorage` rather
than `localStorage` so a draft cannot resurface against a patchset that no
longer exists. `Publish` sends ONE `POST /api/annotations/batch` (one
store transaction, at most one SSE); the tray is cleared only after the
server accepts, so a refusal leaves the review whole in the browser.
**FINDINGS are deliberately NOT drafted**: the batch route is ordinary
bearer while `POST /reviews/{id}/findings` rides
`review_gate::review_mutations_gate`, so an `add_finding` batch op would
graduate finding creation off its own gate as a side effect of a UI
feature. The composer's finding tab keeps its own gated route. Folding
findings into the atomic publish is real work (a gated batch op) and is
named as open, not smuggled in.

**Keys.** Diff-v2 `scope: "diff"`, `dispatch: "surface"` rows, all
registered in `ReviewDiff.tsx` and re-checked by
`commands/diffV2.test.ts` (the family `deadRows.test.ts` structurally
cannot reach, since that suite gates `central` rows only). `Space h`
(hunk viewed) is under the leader for the SAME reason V70-A5 moved
`diff.toggle-viewed` there: bare `v` is the reader's visual mode and
`diff`/`reader` are coactive at depth 20. `Space v` still toggles FILE
viewed. `z c`/`z o`/`z a` are safe
because `z` is a PURE-vim prefix in READER scope — diff-scope rows are
invisible to `shouldWithholdFromBuffer`, which resolves in `"reader"`, so
`z` is still withheld inside a CodeView exactly as before. `] p`/`[ p`
carry no `vim_kind`, following the `] u`/`] d`/`] s` precedent: `[`/`]` is
a MIXED prefix and a vim arm would fire the step twice. V76-R2c adds
`z v` (collapse/expand section), `z V` (collapse all viewed), `z O`
(expand all) on the same `z` prefix; uppercase `O`/`V` so they are not
`z o`/`z v`.

**Only a moved cursor scrolls, and a landing holds.** File bodies load as
they near the view, so the page grows for seconds and every effect that
depends on the parsed hunks runs once per file. `lib/diffLanding.ts` is the
rule for who may scroll: `showCursor` lets the hunk cursor scroll when it
moved, or once more when its hunk replaces the file head it stood on and the
reader has not acted; `holdInPlace` keeps a linked thread, line or file at
its place while the content around it settles, and ends at the reader's
first wheel, touch, press or key. A link that names a place
(`?finding=`/`?thread=`/`?line=`) wins over `?hunk=` and over the first-hunk
scroll; one whose file the diff does not list opens that file on its own.
A body that has not loaded keeps the room its counts predict
(`lib/diffRoom.ts`). Do not add a bare `scrollIntoView` to an effect here:
it will run again when the next file loads.

**A thread with no row is drawn above the file.** A thread about a whole
file, or on a line the shown hunks leave out, has no diff row to hang on.
`threadsOffRows` (`lib/reviewComments.ts`) collects them and `DiffFile`
renders them above the hunks, so nothing the page counts is invisible.

**Collapse-on-tick (V76-R2c).** Ticking a hunk viewed (the K2a checkbox /
`Space h`) collapses that hunk to its one-line strip (range · ± · thread
count · "viewed"); ticking a FILE viewed collapses the whole file. Un-ticking
expands. The two existing per-file controls (chevron / `x`, and the viewed
checkbox) stay where they are — the operator declined consolidation. A
viewed section the operator re-opens without un-ticking is the URL
(`?expanded=` file paths, `?hexpanded=` hunk ids, appended LAST on
`reviewDiffHref`). Collapse animation runs only under
`prefers-reduced-motion: no-preference`. The "N of M viewed" chip and the
R2b tree still count server viewed state, not the layout.

**Suggestion renderer is the token diff (V76-R2c).** Finding and comment
suggestion blocks (and the apply-confirm card) render `lib/tokenDiff.ts`:
LCS over identifiers / punctuation / whitespace runs, unchanged lines
dimmed, changed TOKENS emphasised with background + underline (never
hue-only). Captions read `changes N lines · M tokens · +a −b`. Suggestions
over 200 lines fall back to line-level and say so. The CM6 suggestion
EDITOR is untouched. `hooks/useHighlight.ts` (V76-C1) is absent on this
base — paint stays as this renderer until C1 lands.

**One file tree for Files + map; one resizer.** V76-R2b: the cockpit
Files tab and the review-diff map column render the SAME
`ReviewFileTree` (status sections of folder trees — added / modified /
renamed / deleted — because a 38-file review already clustered into
three status groups; mixing them into one folder walk would hide
"deleted 15"). Kind icons are real icons (`@kb/ui/icons` via
`lib/reviewFileTree.ts`'s `fileIconKind`, V80-F1 — a closed `lang` →
`"doc"|"shell"|"config"|"generic"` mapping over the cached `GET
/api/syntax` registry's `lang`, never a 2-letter mark). Paths are
middle-truncated, never a leading ellipsis. A folder that holds only one
folder is one row with it (`compactFolders`: `app/models`), and THAT label
gives way at its start, because its last folder is the one that matters.
The tree is one tab stop; `j`/`k`, the arrows and Enter work inside it, and
a file row holds a button (the name) beside its checkbox and badge rather
than being one. On the MAP column (this
page's own tree), click/Enter writes `?file=` and opens that file's diff
in the center on its first hunk, staying on this page; `]f`/`[f` stay in
sync with the tree cursor. The map pane is resized with the Desk's
`react-resizable-panels` mechanism (no second drag implementation, no
`autoSaveId`); `g =` / a separator double-click resets the width. Tree
keys: `g f` focus, `z f` toggle folder, `z m` collapse all. V80-F1 gave
`ReviewFileTree` a third `rowAttr="drawer"` shape
(`data-kbc-rdiff-drawer-file`) so this page's own MOBILE files drawer
(`routes/reviewDiff/ReviewDiffRail.tsx`, ≤860px, replacing a flat list)
is a THIRD home for the same tree, sharing `OutsideDiffChapter` (factored
out of `ReviewMapColumn.tsx`, still rendered by the map column too) for
the "outside the diff" group — a tap on an already-`ordered` row still
just scrolls+closes (no navigation, `mobile.review.spec.ts`'s own contract), a tap
on an All-files-only or outside-the-diff row falls through to the SAME
single-file-focus navigate the map column's own click uses, since there
is no rendered section to scroll to. **`?files=all`'s own toggle is
`FilesModeToggle` (same file, same export)** — V80-R4 (landed after this
paragraph was first drafted, this unit rebased onto it) moved the
DESKTOP copy out of the map column entirely, into `ReviewDiffToolbar`'s
View cluster (reachable with the map closed — it also widens the jump
palette and the outside-the-diff group); `FilesModeToggle` now has
exactly one caller, the mobile drawer, since the toolbar's copy is
unreachable while the drawer is open (`.kbc-drawer-scrim` covers the
full viewport and closes the drawer on any outside click, so the
toolbar sits behind it, not beside it).

**The cockpit Files tab's OWN click NAVIGATES (V80-F1) — it does not
share the map column's in-page `?file=` behavior above.** Click/Enter on
a `FilesPanel` row now calls `reviewDiffHref(repo, reviewId, path, {ps})`
and leaves the Room entirely, landing on this page at that file's first
hunk — the retired alternative was an inline diff expanded UNDER the
picked row (`ReviewAwareDiff`, `components/reviews/ReviewFileItem.tsx`),
kept ONLY for the findings rail's per-file-group "open file" quick action
(`ReviewThreadsCard`'s path buttons, via `ReviewDetail.tsx`'s pre-existing
`expanded`/`openFile` state — decoupled from `FilesPanel`'s own `onPick`,
which now builds its navigate locally) — "keep whatever other surface
still uses it" is that one surface, not a hedge nobody exercises. Two
real, load-bearing consequences of landing on the real page rather than
the old bare preview: a compose here DRAFTS (the section above's own
rule) rather than posting straight to the server, and diff-LINE syntax
highlighting — which `FileDiffBody` never wired up (`useDiffHighlights`
was called by the now-retired `ReviewAwareDiff` only) — had to be added
here too (same hook, additive `highlights` prop `DiffFile` already
declared but nothing populated), or a Files-tab click would have quietly
lost a feature the old surface had.

**A file outside the diff renders whole at the tip (V80-M1).** A zero-
textual-hunk file used to bail with a bare "No textual difference" and
nothing else — no gutter, no thread, no composer, which is what made a
comment on such a file (the server already accepts one — path need only
exist at the pinned sha) undiscoverable through its own deep link. Rule:
whenever `parsed.hunks.length === 0` and the file isn't a known deletion,
`FileDiffBody` (`routes/reviewDiff/DiffSections.tsx`) fetches
`GET /api/file?ref=<patchset tip>` — the SAME call `?ctx=full` already
makes (`lib/diffContext.ts`) — and splices it into ONE synthetic
`wholeFileHunk`: pure `context` rows, `oldLine === newLine` throughout.
That hunk rides through `UnifiedHunks`/`SplitHunks` exactly like a real
one (same gutter, same comment buttons, same fold/viewed), because
`DiffFile` only ever looks at `hunkViews`/`parsed.hunks` — never at
whether the change is real. `hunkId` (`lib/diffHunks.ts`) hashes the path
plus each `+`/`-` line; with none of either it collapses to
`fnv1a64(path)`, stable and per-file-unique, so "mark this whole file
viewed" persists exactly like a real hunk's mark. `lib/diffContext.ts`'s
`emptyDiffView` is the ONE decision table for the caption: a known
`files_changed` row with no textual hunks keeps the old "No textual
difference" text (a mode/rename change) WITH the body below it; a path
outside the diff gets "Not changed in this patchset — showing the whole
file at ps N (<short sha>)"; a known deletion, a binary blob, or a file
absent at the tip get their own honest caption and NO body — never a
guessed line. `?files=all` (`ReviewFileTree`'s `mode` prop,
`lib/reviewFileTree.ts`'s `buildAllFilesTree`/`walkAllFiles`, `z A`
toggles it) widens the map/tree to the tip sha's whole tree (client-side,
recursive over `GET /api/tree` — the reader's per-directory read, capped
honestly at `ALL_FILES_CAP`); changed files keep their status chip,
everything else renders `kbc-ftree__row--plain`. A thread/finding anchored
outside the diff surfaces in the map column's own "outside the diff" group
REGARDLESS of `filesMode` — a thread is never hidden because its file has
no hunks.

**Diff-line syntax paint, and the ONE working-tree tip rule (V80-H1).**
`hooks/useDiffHighlights.ts` is the whole diff-painting contract: two
`useFile`-shaped queries that share `useFile`'s EXACT
`["file", repo, path, ref ?? null]` key, bucketed by `lib/diffHighlight.ts`
into per-line UTF-16 column maps that `UnifiedHunks`/`SplitHunks` paint
behind the per-LINE integrity guard (`lib/diffHighlight.ts:5`) — a line
whose text does not byte-equal the file's line at that number stays plain
rather than being mis-coloured. `cssClassFor` (`lib/decorations.ts`) remains
the ONE 18-role → `.kbc-hl-*` table, so a diff row and a fence cannot
disagree. What a surface must supply is only the two refs and, optionally,
`parsed` (the hook reconstructs a side from it when `GET /api/file` spans
are missing — new files, unindexed blobs, pseudo-files).

The tip side used to be gated on `!!newSha`, and that gate was wrong about
the common case. A diff rendered with no `to` does not have no new side:
`GET /api/diff`'s own contract says so (`crates/kb-code-server/src/
routes.rs:2087-2090` — "Omitted = diff `from` against the CURRENT WORKING
TREE", mirroring `GET /api/file`'s own "no `ref` = working tree" default),
and the two readers that render it mostly pass no `to` — the compare
strip's `to={gitRef ? pane2Loc?.ref : undefined}`
(`routes/Reader.tsx:4528`) and the `~diff` route's optional `?to=`
(`routes/Reader.tsx:501`, `searchParams.get("to") ?? undefined`). So the
tip query runs at `ref: undefined` — the very `["file", …, null]` entry
`useFile` already keeps for the reader's own read, so a diff opened on a
file the reader has open costs no new request shape, only the one that was
being suppressed. **Do not re-gate the tip on `!!newSha`**: that one
expression is what put every ADDED line of a no-`to` diff back to plain,
and it read as a correct "no ref, nothing to fetch" because the fetch was
optional in the first place.

Two gates, and only two, survive on the tip, and both are named exports so
they are pinned by their own tests: `tipSideEnabled` sits beside its
untouched twin `baseSideEnabled`, so the two rules read side by side rather
than one being an inline condition inside the hook. `hasAdds` is the MIRROR
of the base side's `hasRemoves` and closes the tip only for the UNPINNED
read, where the blob may not exist at all — a DELETED file has no
working-tree blob, so the read would be a guaranteed 404 whose only effect
is a wasted request (`shouldFallbackToSnippet` refuses on a failed read, so
nothing would have painted anyway). A PINNED tip is never gated on
`hasAdds`: that blob exists whatever the line mix says, which is the
pre-existing behaviour, unchanged. `DiffView.tsx:25-37` derives both flags
from the parsed diff by the same `hunks.some(…)` shape, so a new
`DiffFile` caller that forgets `hasAdds` is merely over-fetching — omit it
and you are assumed to have adds, and only a deletion needs to say
otherwise.

**An oversize side is DROPPED, never sent — one bad item must not strip
the other side's paint (V80-H1).** `useHighlight` sends every side in ONE
`POST /api/highlight/batch`, and the server refuses the WHOLE batch when
any single item exceeds `MAX_SNIPPET_BYTES` (256 KiB,
`crates/kb-code-server/src/highlight.rs:424`, enforced :752-759). The
hook's own `DIFF_HIGHLIGHT_MAX_BYTES` (1.5 MiB) only bounds what is worth
READING and is six times the server's per-item cap, so a big side could
400 the shared request and take the OTHER side's legitimate paint down with
it — a failure that presents as "highlighting stopped working" on a diff
whose base side was fine. Both sides are now clamped to
`HIGHLIGHT_SNIPPET_MAX_BYTES` before they are enqueued, measured in UTF-8
BYTES via `lib/decorations.ts`'s `utf8LengthOf`, never `.length` — a
function rather than `new TextEncoder().encode(text).length` so a 1.5 MiB
side is not copied into a throwaway byte array just to learn its length,
which early-outs on `.length > cap` (sound: a UTF-8 byte length is never
fewer than the UTF-16 code-unit count). The server measures
`item.text.len()`, so a non-ASCII side under-counts on a UTF-16 length and
would slip past the clamp. The affected side degrades to PLAIN TEXT, which
is the honest outcome; this is a drop, never a truncate, because a
truncated snippet would paint spans against the wrong bytes. Clamping each
side also makes the batch TOTAL cap of 1 MiB (`highlight.rs:428`, enforced
:761-765) unreachable — two in-cap sides are at most 512 KiB — so the hook
never has to reason about the aggregate.

**Four raw diff surfaces paint now, and two that deliberately do not
(V80-H1).** `components/reviews/InterdiffPanel.tsx` passes the panel's real
`from_tip`/`to_tip` shas, so both interdiff sides paint from blobs a reader
of that review may already have open. `components/provenance/
OriginatingChange.tsx` passes the blame commit as the tip and its
`BlameRegion.previous_sha` — or `<sha>^` — as the base, and hands the hook
the SLICE it renders (`slicedAsParsed(slice)`) rather than the full parse,
so the base read is gated on a remove line that actually survives the
slice's own row cap (`lib/hunkSlice.ts`'s `maxLines`).
`components/diff/SuggestionEditor.tsx` reads BOTH sides from
the one blob the editor already has open (`useFile(repo, path, sha)`, the
same key), so its preview costs no extra request. The composer's DRAFT
rows stay plain by design, and this is the rule to not undo: the draft is
not the blob's text, so the shipped per-line integrity guard refuses it.
Plain, never wrong — a guessed colour on a line the reader is about to
replace is a worse failure than no colour. For the same reason the
UNCOMMITTED originating change passes neither ref and stays unpainted
(`UNCOMMITTED_SHA` names no commit, so there is no blob to read and
inventing a revspec would be a claim). `components/diff/SuggestionDiff.tsx`'s
`ApplySuggestionPreview` is the fourth: it paints through
`lib/diffHighlight.ts`'s `paintLine` and the same `data-kbc-hl` span
contract every other surface emits, out of the `GET /api/file` body it
ALREADY holds — no second request for bytes already in memory.

**Both `POST /api/highlight` handlers parse OFF the async worker (V80-H1).**
`highlight_snippet` reaches `lang::parse`, which builds a FRESH
`tree_sitter::Parser` and runs a full parse per call; the batch form does
that up to `MAX_BATCH_ITEMS` (64) times. Run inline on an async runtime
worker, one paint is a stall sized by the SUM of every item's parse, paid
by every unrelated handler sharing that thread. `highlight_route` and
`highlight_batch_route` now wrap their work in
`tokio::task::spawn_blocking`
(`crates/kb-code-server/src/highlight.rs:798-835`) — the same discipline
`routes::diff_route` (`crates/kb-code-server/src/routes.rs:2339`) already used for its
`git diff` subprocess: there blocking I/O, here CPU. The caps are checked
INSIDE the hop, not in front of it, so every oversize, duplicate-id and
over-total refusal is still the same 400 out of `highlight_batch` with the
same body, and both responses keep their `no-store`. A panicked task is
the one genuinely new outcome, and it is a 500 naming the panic
(`"highlight task panicked"`), never a hang.

## The review document (`kbc-review/1`, `V73-K2b`, design §D9/D9-a)

`?tab=doc` is the Review Room's sixth cockpit tab. Four rules, each with a
home, and each about the same thing: this tab renders a document it did not
write, about a repository it does not resolve.

**A ref becomes a card only if the daemon minted one.** `GET …/doc?resolve=
true` sends `cards[]` keyed by the ref body EXACTLY as the author wrote it,
and that key is the join — `lib/reviewDoc.ts`'s `refSpanFor` looks it up and
nothing else. The four outcomes are disjoint and all four RENDER: a card, a
`malformed` chip carrying the daemon's own reason, an `unresolved` chip
naming which of the two causes applies (the read asked for no cards, or the
daemon's scanner did not treat that span as prose), and a bare `[[X]]` left
as literal text because root invariant #29 owns that syntax. There is no
fifth branch in which a span quietly disappears. **Never widen this into
"parse it here and show a card anyway"**: kb-code is the only thing that can
say whether a citation still points at the bytes it claims, and a card this
browser invented would be exactly the wrong-`exact` failure the crate's
oracle bar calls a release blocker.

**An orphan is a VISIBLE card that says "no honest match", and it carries no
link.** `review_doc::cards` deliberately reports no position for one, so
there is nothing to link to and nothing to guess. The same is true of an
`inert` `gh:`/`kb:` card, for a different reason: kb-code never calls GitHub
and does not own the kb corpus, and a bare `gh:comment/12` names no host it
could resolve — `cardHref` returns `null` for both, and that null is
asserted. Worth knowing when reading the e2e spec: an orphan is
**unreachable through `compose`** (`ref_orphan` is a lint ERROR and a
document read is pinned to the patchset it was composed against), so
`review-doc.spec.ts` asserts the two honest failures that ARE reachable —
`malformed` (a `warn`) and `inert` — and the orphan's own rendering is pinned
in `lib/reviewDoc.test.ts`.

**Highlighting, trust, captions and counts are all the server's.** A card's
snippet is painted with `lib/paintSpans.ts` (`paintSpans` — the ONE painter)
over spans the daemon already minted; `cssClassFor` in `lib/decorations.ts`
is the ONE 18-role → `.kbc-hl-*` class table (kbc-theme/1). LiveRefCard
converts file-style byte spans through `byteSpansToHighlightSpans` onto
that painter so a card and a fence cannot disagree. A client-side
highlighter would be a second, disagreeing source of truth, so an unindexed
blob (or `highlight/1` `tier: none`) renders unpainted, with a "no grammar"
caption on snippet surfaces — never a spinner forever. The suggestion
EDITOR stays CM6; every other read-only surface (diff hunks when file
spans are missing, suggestion previews, markdown fences, board code nodes)
POSTs `highlight/1`. Trust rides the shared `TrustBadge` (LINE STYLE, the
Lane Budget) and is omitted entirely when the daemon minted no tier, because
`trustTierFrom` classifies a missing class DOWN to `candidate` — which would
be a claim. `revisions`, `omitted[]` and the reading order's `source`/
`caption` are rendered verbatim. The ONE thing this side derives is the
act/blocking FACETING of the findings the wire already sent
(`findingFacets`), and it is a second VIEW of one list, never a second count.

**The Markdown path is `lib/markdownLite.ts` — extended, not replaced.**
V73-K2b added two block kinds, `heading` and `code` (fences), both behind
`MarkdownLiteOptions` and both OFF by default, so `ReportPanel`'s summary
stream is byte-identical to before. A review document opts into both, and the
fence support is load-bearing rather than cosmetic: `review_doc::refs`'s
scanner skips fenced blocks, so without a fence block kind this side would
find a ref the daemon never saw and render a card for it. `lib/kbcRefs.ts` is
the TS MIRROR of that scanner + the ref grammar, golden-pinned against the
SAME `crates/kb-code-server/grammar/kbcrefs.golden.json` the Rust parser
walks — the kbcq/1 discipline (§ Search grammar), applied to a second
grammar. Touch the grammar on one side and the other side's test fails,
naming the case.

**`ProseBlock` is the only prose renderer (V76-B3, `kbc-prose/1`).** Every
surface that shows finding/report/claim/comment/timeline/document prose
goes through `components/prose/ProseBlock.tsx`. It renders via
`markdownLite`, then overlays the wire's `refs` (UTF-16 spans the daemon
already minted). The SPA does **not** parse the closed grammar — there is
no TS mirror of `grammar/prose_refs.golden.json` (unlike kbcq/1 and
kbc-refs/1). Path refs use the Location Contract (`codeUrl`); symbol/entity
refs use `symbolUrl`/`entityUrl` with trust as LINE STYLE (solid only for
`exact`); `f-<slug>` focuses `[data-kbc-finding]`; an orphan is a dotted
underline with a caption, never a dead `<a>`; a ref inside `[text](dest)`
is never double-linked. Fences stay a plain `<pre>` until V76-C1 lands
(`.kbc-hl-*`, never a second `.tok-*` highlighter).

**Keys.** Six new rows, all `scope: "review"` / `dispatch: "surface"` /
no `vim_kind`: `6` (`review.tab.doc`), `Space r` (`doc.cards-fold`),
`] r`/`[ r` (`doc.card-next`/`prev`), `Space o` (`doc.card-open`), `Space y`
(`doc.compose-copy`). `ReviewDetail.tsx` is the FIRST surface to publish
`scope: "review"` at all — which is why the same unit also registered the
five `review.tab.*` rows that had shipped in v7.0 and dispatched nowhere:
a live `6` beside a dead `1` is the silently-dead-row failure § Keyboard is
written to prevent. `] r`/`[ r` carry no vim arm, following the `] p`/`] u`/
`] d`/`] s` precedent exactly (`[`/`]` is a MIXED prefix; an arm would fire
the step twice), and none of the others needs one because this route mounts
no `CodeView` — `shouldWithholdFromBuffer` resolves in `"reader"` scope and
never sees a review-scope row. `commands/reviewDoc.test.ts` is the
per-surface gate `deadRows.test.ts` structurally cannot be (that suite gates
`central` rows only), in the shape `diffV2.test.ts` established. The rail's
ref list installs NO keydown handler: bare `j`/`k` in `review` scope already
belong to the inbox's own declared rows, and two homes for one keystroke is
what the registry exists to prevent.

**Authoring is not here.** Composing is loopback-only (D22, unchanged), so
the header offers the exact `kb-code review compose` line to COPY and the
lint panel is read-only. That is the same recorded CLI-parity posture
`lib/searchHistory.ts` carries for a saved search.

## `ReviewDiff`'s shape (`V73-K2b`)

`routes/ReviewDiff.tsx` is the SHELL: the queries, the page-wide derivations
(the moved-block index, the noise census, the map row states, the drafts),
the command handlers and the `live` ref bag the window keydown listener
reads. Everything else moved into `routes/reviewDiff/` — `helpers.ts` (the
`?param=` readers and `splatPath`/`orderedRows`), `useReviewDiffState.ts`
(every URL read and every URL writer, so "the URL is the only state" is
checkable by reading ONE file), `DiffSections.tsx` (`FileDiffBody`,
`LazyDiffSection`), and three props-only region components
(`ReviewDiffToolbar`, `ReviewDiffCenter`, `ReviewDiffRail`). That is the
shape `Reader.tsx` got in V70: a shell that owns state, with regions that own
none. The `live` bag stayed in the shell deliberately — it closes over two
dozen shell values, and threading them into a hook and back would add surface
without removing coupling.

## Boards (`kbc-canvas/1`, `V74-L2`, design §D10)

`routes/Boards.tsx` (`~boards`) and `routes/BoardDetail.tsx`
(`~boards/{slug}`) render a board of REFERENCES the daemon re-resolves on
every read. Five rules, each with a home.

**Geometry comes from the engine, and only from the engine.**
`lib/boardLayout.ts` is an ADAPTER over `lib/egoGraph.ts`'s
`layoutLayeredDag` — D10's "layout stays in TypeScript, ONE engine" — and it
computes no topology of its own: no layering, no cycle break, no
within-layer ordering. It adds exactly two things the engine has no notion
of: card-sized pitch (`CANVAS_CARD_W/H` + the engine's own gaps, so a JSON
Canvas export and this surface land on one grid), and PINS. Row order inside
a layer is expressed AS the engine's sort key (`rankKey`) rather than
re-sorted afterwards, so there is no second ordering that could disagree
with it. If you find yourself adding a traversal to `boardLayout.ts`, widen
the engine and its golden instead. `BoardCanvas.tsx` renders positions and
computes none.

**A coordinate reaches the daemon through the PIN ACTION, and nowhere else.**
A board is stored coordinate-free plus a `pins` map, so dragging the surface
pans the CAMERA and never writes a position (there is no freehand drawing
either — D21's refusal list). `lib/boardDoc.ts`'s `coordinateKeysOutsidePins`
is a local mirror of `boards::lint`'s `coordinates` rule and every
composition is checked against it BEFORE the request, so a bug here is a
refusal in the browser naming the offending path rather than a 400 the user
reads as "the server is broken". The daemon's lint is still the gate.

**A `code` node is rendered by the review document's card.** `LiveRefCard`
(split out of `components/reviews/RefCard.tsx` for this unit, with two
optional props that both default to the review's own behaviour) paints the
snippet with the SERVER's spans, shows the state badge and owns the fold —
so this SPA has ONE live code card, not two that could disagree about what
`carried` looks like. Board code nodes carry NO trust class, deliberately:
the daemon mints none, and `trustTierFrom` classifies a missing class DOWN
to `candidate`, which would be a claim nobody made. Every other kind gets an
address card; a node with no honest destination (an orphan, or an
`annotation`/`turn`/`bookmark` this SPA has no route for) shows its address
UNLINKED rather than being given a guessed one — `cardHref`'s own ruling.

**An identifier in a card resolves exactly as in the reader, and that is a
GOLDEN.** `lib/identResolve.ts` owns the two steps between "the human
pointed at a character" and "the daemon is asked a question"
(`identAtColumn` + `resolveQueryFor`), and `editor/vimReader.ts`'s
`wordAtCursor` calls the same function — so the buffer and a card cannot
drift into asking subtly different questions. `identResolve.test.ts` drives
both paths through their own arithmetic (CM6's real `EditorState` on one
side, a card's `snippet_start + lineIndex` on the other) and compares the
requests; the case it exists for is the same name appearing on two lines of
one window, which a dropped snippet offset would collapse onto the first.
One rung is structurally unavailable and is named rather than faked: `gd`'s
single-candidate INLINE peek is a CM6 block widget, and a card is not an
editor, so `hooks/useIdentPeek.ts` opens the peek PANEL for one candidate
too.

**Keys: the board scope is shared, so every row is `when`-gated.** `board`
scope (depth 20) already covered `~canvas`, `~browser`, `~lens` and the tour
player; this unit adds the fifth `board` context value, `boards`, and gates
all nineteen surface rows on `board == boards`. They then split into a
READING half (`!walkthrough`) and a WALKING half (`walkthrough`, a new
context key), which is what lets `k` mean "previous card" and "previous
step" without either shadowing the other — `whenDisjoint` proves it, so
neither pair needs a ratification. What DOES need one is every same-depth
coactive collision (`j`/`k`/`Enter`/`p`/`n`/`+`/`-`/`z c`/`z o`/`z a` against
`reader`/`diff`/`review`/`branches` rows), and all twenty-two pairs are
mutually ratified in `registry.json` — the `board.row-next` precedent,
followed exactly. `z` stays a PURE-vim prefix inside a `CodeView` because
`shouldWithholdFromBuffer` resolves in `"reader"` scope and never sees a
board row, exactly as diff v2's own `z` folds left it. `Escape` leaves the
walkthrough through the EXISTING `dismiss.mode` rung (order 7,
`when: mode.active`) — a second Escape row would be a second home for one
keystroke, and `commands doctor`'s check 7 would refuse the duplicate
`dismiss_order` anyway. `commands/boards.test.ts` is the per-surface gate
`deadRows.test.ts` structurally cannot be, in the shape `diffV2.test.ts`
established.

**Add-to-board is one server-rendered ROW, not a per-surface button.**
`collect.board` (actions/1, all five target kinds) arrives on the `.` panel,
the right-click menu and the drag-select pill from the SAME list, and
`Reader.tsx`'s `runAction` routes its `collect` sink to the picker;
`Space b a` asks the same `/api/actions` and takes the DEFAULT target, so the
leader and the menu can never disagree about what "this" is. The picker
composes the WHOLE next document (there is no partial-patch route) and says
BEFORE the click when the apply will reset an accepted board to `pending`
(D21 — a human accepted a specific board, not a slug).

**What to offer for a loopback-only mutation is the DAEMON's verdict.**
`GET /api/repos` answers `{ repos, loopback }`, computed by the same
`is_loopback_origin` the gate itself applies; `lib/loopback.ts` reads it and
`hooks/useLoopback.ts` rides the `["repos"]` query every route already
holds. Do not re-derive this from `window.location.hostname` — that is a
second, quietly different answer to a question the server answers exactly.
Absent (an older daemon), failed or in-flight all read `false`, the safe
direction, and a refusal is still surfaced with the daemon's own message.

**The `[review] remote_mutations` family has its OWN probe, because
`useLoopback()` alone can't answer for it.** `review_mutations_gate`
admits a non-loopback caller when `[review] remote_mutations = true`, so
"is this caller loopback" is the wrong question for verdict PUT/DELETE,
finding disposition PUT/DELETE, manual finding create, and publish
recording. `GET /api/identity`'s additive `review_mutations_admitted`
(V80-F2) answers the RIGHT one — computed per request from the exact
peer classification the gate itself runs — and
`hooks/useReviewMutationsAdmitted.ts` is the one place that reads it,
paired with one shared caption (`REVIEW_MUTATIONS_ADMITTED_HINT`, naming
both remedies: run kb-code on the box, or set the config flag). Every
consumer (`VerdictBar`, `DiffLineComposerV2`'s finding-mode submit,
`DispositionMenu` and `DiffThread`'s inline disposition chips) disables
the control and shows that caption BEFORE a submit rather than only after
one 404s — the fix for a standing v0.37 deferral. Same "never hidden"
rule as the loopback-only pattern above: a disabled control still shows
what it would do, with the reason attached, never a control that
silently vanishes.
**An ABSENT probe never pre-empts a write the daemon might admit**
(V80-F2b — a real compatibility bug caught post-merge, `review-room.spec.ts`
failing against a server binary that predates this field). The hook
returns `{ admitted, unknown }`, and `admitted` is `true` unless the
daemon's identity response said `review_mutations_admitted: false`
EXPLICITLY — an older daemon (rolling deploy, mixed fleet), a failed
identity fetch, and an in-flight one all read `admitted: true`
(`unknown: true`), never `false`. Every consumer disables ONLY on the
explicit `false`; the pre-existing post-submit 404 latch (`VerdictBar`'s
`refused`, `DispositionMenu`/`DiffThread`'s `dispositionLoopbackLatched`)
is what discovers an unknown-but-actually-refused write, exactly as it
did before this probe existed — the probe narrows the window that latch
has to cover, it does not replace it, and it must never be stricter than
"no answer yet" would have been.

## `~rails` and the Rails reader surfaces (`rails/1`, `V72-I2`)

`routes/Rails.tsx` is a repo-scoped sentinel page mounted in `app.tsx`
beside `~todos`/`~workspaces`/`~hotspots` — **not** a Desk center mode.
It is deliberately NOT in `desk/centerModes.ts`'s `SHIPPED_CENTER_MODES`
(`["reader", "dossier"]` since V72-G1.2): the landmark golden loops that
list and asserts the five Desk regions for each entry, and `~rails` mounts
no Desk at all — claiming `dashboard` there would make the golden green
over nothing. A center mode is what the shell's MAIN region shows; this is
a page beside the shell, which is the shape every other sentinel takes.
§D1's "any new surface lands in an existing REGION" is satisfied the way
every other sentinel satisfies it — one route, the app chrome above it.
`~rails` is also deliberately **absent from the Location Contract's
`PageId` set** (the `~browser?symbol=`/`~workspaces` precedent): it carries
its own `?noun=` param and round-trips verbatim through `mode: "other"`,
and nothing needs a push/replace ruling about moving between two of its
sections beyond the default.

**Every number on these surfaces is the daemon's.** `lib/railsCards.ts` is
the whole pure half — card projection, facet chips, the honesty line, the
page caption, the orphan index — and the components render it. The
`kbc-tree/1` rule applies verbatim: *do not re-derive a count, an aggregate
or a rank here*. Three consequences:

- **One section is open at a time, and that is a COST decision.** `rails/1`
  has no table: each noun list rebuilds the WHOLE per-request join, so
  opening all eight on load would be ten full index builds per page view.
  A closed section still shows its TRUE total (the passport carries every
  count), and `RailsSection` fetches only when opened.
- **Paging and filtering are server-side.** A section fetches
  `/api/rails/<noun>?q=&limit=&offset=` and captions the page from that
  response's own `offset`/`returned`/`total`/`truncated`. A client-side
  `.filter()` or `.slice()` would make "12 of 300" a lie — `total` is on
  the wire precisely so it cannot be.
- **A Rails row is never drawn solid.** `trustClassOf` emits
  `kbc-trust-likely` (dashed) or `kbc-trust-candidate` (dotted) and has no
  `exact` branch; an unrecognised tier degrades DOWN. `styles/rails.css`
  contains no `--exact` rule at all, so a solid Rails border cannot be
  authored by accident. `rails::noun_trust`'s return type already makes
  `exact` unrepresentable server-side — this is the display half of the
  same guarantee.
- **The orphan report is a triage queue.** Its `caption` and every lane's
  `why` render VERBATIM, like `kbc-tree/1`'s honesty strip. Summarising
  them turns "a row can be wrong because the lens does not read a template
  language this app uses" into a verdict, which is the one thing
  `orphans.rs` is written not to be.

Two reader surfaces share the same language and live in the READER's
chunk, which is why `styles/rails.css` is imported from `main.tsx` rather
than from the lazy route:

- **The Schema card** (`components/rails/SchemaCard.tsx`, a FOURTH
  always-visible `InspectorRail` passport slot beside
  `citedBy`/`frameworkCard`/`diagnosticsCard` — give it its own
  `key={`schema:${path}`}` prefix, the cross-slot remount collision that
  block documents is real). It parses the annotaterb `# == Schema
  Information` banner out of the text `GET /api/file` already returned:
  no second request, nothing persisted, recomputed per render, and
  CAPTIONED as a client read rather than a daemon fact. `GET
  /api/comments/file` (`comments/1`, V72-J1) did not exist on this unit's
  base and landed on main while it was in flight; `lib/annotaterb.ts`
  carries the precise follow-up — the block RANGE should come from that
  route's `generated` comment, the column-table parse stays client-side
  (the daemon classifies comment RUNS, it does not read annotaterb's column
  grammar), and the caption must change with it, because a daemon
  classification and a client guess are different facts.
- **The Rails atom table** (`components/rails/RailsAtomCard.tsx`), rendered
  through `PeekPanel`'s `cardExtra` slot under the hover card. It reuses
  the ONE per-file `useFrameworkEdges` query `FrameworkCard` already makes
  and picks the edges whose own `src_line` is the hovered line — addressing,
  never resolving. Its action rows are `menuOrder(out.groups)` whole, in the
  daemon's order; there is deliberately **no second executor** here, because
  `.` (`action.panel`) at the target's address is the one home for running
  an action. A route helper (`orders_path`) produces a SEARCH atom, not a
  target: `frameworks::EdgeKind` has no route-helper variant, and inventing
  a resolution the lens never minted is exactly what the trust ladder
  exists to prevent.

**D5 on both surfaces: nothing auto-navigates.** `rails-lens/1` has no
`exact` tier by construction, so every target is an offered link.
`rails.atom.open` (`Space l`) is not a counter-example — an explicit
keystroke is the only thing allowed to move the reader onto a
likely/candidate target, and with several atoms on the line it takes the
first addressable one and says so rather than guessing.

The five registry rows are `nav.rails` (`Space g R` — `Space g r` is
Reviews; the dispatcher folds Shift into a printable character, so the
shifted letter is one unambiguous token), `rails.section-next`/`prev`
(`)`/`(`, the board scope's existing GROUP-step idiom under a disjoint
`when: board == rails`), `rails.atom.open` (`Space l`, "link" — it first
claimed `Space o`, which V73-K2b then took for `doc.card-open` in `review`
scope; **`commands doctor`'s conflict pass cannot see a global/global
collision at all**, since it skips any pair where either scope is `global`,
so a leader letter must be checked against the whole registry by hand before
it is claimed) and `rails.schema-fold`
(`Space z` — **not** a bare `z`, which is a pure vim fold prefix inside the
buffer; a global bare `z` would flip it to a MIXED prefix and change what
the buffer guard does with every `z` chord).

## Timeline v2, the claim register, hunk↔turn chips and pseudo-files (`V73-K2c`, design §D18/D9/D25)

Four surfaces from `review-timeline/2`'s wire (`docs/kb-code.md`'s own
section), each with a home. Three rules, each stated once here rather than
re-derived at each call site.

**The claim register is visually distinct from a fact, on purpose.**
`components/reviews/ClaimRegister.tsx` is ONE component, mounted THREE
places (the Document tab, beside the Report tab's findings, and the
reader's inspector rail via `components/lens/ClaimsCard.tsx`) — the "one
projection, two renderers" rule kbc-tree/1 states, applied a third time.
Its CSS (`styles/reader.css`, loaded globally via `main.tsx` so all three
mount points have it) never rides `.kbc-trust`'s LINE-STYLE channel
(`kbc-trust-{exact,likely,candidate}`) or that channel's hue — a claim's
ladder state (`pinned`/`drifted`/`unanchored`, computed per request by
`claims.rs`, never a stored trust column) gets its OWN small badge
(`.kbc-claim__ladder--*`), and the body renders in italic inside a dashed-
border card, composed from EXISTING generic roles rather than a new theme
hue. `confidence` renders as AGENT-DECLARED TEXT (`lib/claims.ts`'s
`confidenceText`, "agent-declared 0.7" / "agent-declared — not stated"),
never a bar or a percentage meter. `ClaimRegister` renders `claims[]` in
WIRE order through `lib/claims.ts`'s `claimsRenderOrder` — an identity
function that exists so "never sorted by confidence" is a named, testable
seam (`claims.test.ts`'s referential-equality pin) rather than an unstated
property of "the component doesn't call `.sort()`". Evidence refs render as
small cards (`evidenceRefView`) that link only the schemes this register can
honestly resolve (`code:`/`sym:`/`ent:`/`finding:`) — `gh:`/`kb:`/`hunk:`
are named, never linked, the same "no host it could resolve" posture
`RefCard.tsx` already takes for an inert doc-tab card.

**Turn chips are on-demand and LOOPBACK-ONLY — never auto-fetched per
hunk.** `HunkStrip.tsx`'s "turns" button toggles whether
`components/reviews/HunkTurnsPanel.tsx` is even MOUNTED; mounting it IS the
fetch trigger (`useHunkTurns`'s own doc). State lives in
`routes/ReviewDiff.tsx`'s `DiffV2Api` bag (`turnsOpenId`/`onToggleTurns`,
alongside `folded`/`expand` — the same per-hunk-state precedent), at most
ONE hunk's panel open at a time globally (a `kbc-hunkid/1` id already
encodes its own path, so this is never ambiguous). The badge is
`components/reviews/TurnTierBadge.tsx` — deliberately NOT `TrustBadge`: the
join's own vocabulary is `exact`/`likely` with NO candidate tier
(`docs/kb-code.md`'s own wording — a wrong `exact` is this crate's release
blocker, and a candidate-shaped fallback is exactly where an uncertain
match would hide), so forcing it through the three-tier fact badge would
silently offer a reading this join structurally cannot produce. The route
has no dedicated bearer-visible refusal shape (LOOPBACK is a router-level
gate ahead of the handler), so `HunkTurnsPanel` renders any non-2xx
`ApiError.message` verbatim as the refusal — never a blank panel, never a
guessed reason.

**Pseudo-files are addressed like any other diffed path, with one
structural difference: no revision chain.** `lib/pseudoFiles.ts` is the
ONE place that knows the `~review/` prefix and the four reserved names;
every consumer (the map column's chapter zero, the diff center's
single-file branch, `lib/reviewTimeline.ts`'s `pr_body`/`doc_revision`
link-outs) goes through it rather than a second `.startsWith()` check.
Opening one ALWAYS navigates to the path-segment route
(`reviewDiffHref(repo, id, pseudoPath(name))`, which is what puts the page
in single-file focus — `pseudoPath` names are never reachable through
`?file=` alone) — `routes/reviewDiff/ReviewDiffCenter.tsx` checks
`pseudoNameFromPath(focusPath)` BEFORE the normal `ordered`/`single`
branches and renders `components/reviews/PseudoFileView.tsx` instead of a
diff. Comments attach through the EXISTING `useReviewDiffComments` hook
with `side: "new"` (a pseudo file has no "old" side) — the server's ladder
already resolves anchors against pseudo bytes, so this is the SAME thread
system a real file's diff uses, never a second one. There is no fold/
expand/context-dial affordance here (those are diff-v2 concepts over a
`ParsedDiff` this view never has) and no carry-forward rung for a stale
comment — `docs/kb-code.md`'s own wording: "the same line, moved" is not a
thing that can happen to a pseudo-file, so the header states the blob hash
and the "regenerated whole on every read" caption rather than implying a
history that doesn't exist.

**Every timeline lane always renders its own status.** `TimelinePanel.tsx`
owns its OWN `useReviewTimeline` fetch now (`ReviewDetail.tsx` keeps a
separate, cheap, UNFILTERED call purely for the tab-availability gate +
404→redirect toast — two fetches, deliberately, rather than threading
filter state through a route that has nothing else to do with it). All
eleven lanes (`lib/timelineLanes.ts`'s `TIMELINE_LANES`) render in the lane
bar with their wire `sources[].state` — `ok`/`skipped`/`refused`/
`degraded` — ALWAYS, even when hidden by the reader's own client-side
visibility toggle (`toggleLane`/`cycleLaneStep`, a PURE client filter over
the already-fetched page; the wire has no `?lane=`). Hiding the STATUS
chip would be exactly the "quietly lying about what was skipped" failure
`review-timeline/2`'s own per-lane reporting exists to prevent — a hidden
lane's row disappears from the feed, its CHIP never does. `kind`/`author`/
`since`/`until`/`github` round-trip to the server as real query params;
paging (`limit`/`offset`) reports `data.returned`/`data.total` verbatim,
never a client-side count. The v1 client-side GitHub-thread interleave
(`lib/githubThreads.ts`'s `githubTimelineRows`/`mergeTimelineRows`) is
RETIRED from this panel: `review-timeline/2`'s own `github` lane natively
carries `github_comment` events now (the same live `list_pull_comments`
call), and merging both would double the rows.

**A genuine server-side wire bug, found and fixed in this unit:**
`review_timeline.rs`'s `comment`/`wt_comment` builders used to ALSO call
`.with("author", serde_json::json!(a.author))` — a flat STRING under the
exact same `"author"` JSON key the struct's own typed `author: EventAuthor`
field (declared earlier in the struct, from `author_for(Some(&a.author))`)
already serializes to. Because `detail` is `#[serde(flatten)]` and declared
AFTER `author`, `TimelineEvent::to_value()` silently let the later-inserted
flat string win, clobbering the v2 envelope for exactly these two of
seventeen kinds (confirmed with a standalone serde repro before touching
the fix; both regression tests in `review_timeline.rs` assert
`event["author"]["kind"]`/`["name"]` post-fix). The duplicate lines were
deleted, not renamed — the raw name was already redundant with
`author.name`. `lib/reviewTimeline.ts`'s `authorNameOf` still tolerates a
bare string too (an unfixed/older daemon, or a hand-built fixture), but the
envelope object is what a fixed daemon actually sends.

**A leader letter must be checked against the WHOLE registry by hand,
never just `commands doctor`.** As the `~rails` section above states:
the doctor's conflict pass skips any pair where either scope is `global`,
so a global/global collision is invisible to it. `review.claims-toggle`
and `review.timeline.lane-cycle` originally claimed `Space z`/`Space l` —
both already taken globally by `rails.schema-fold`/`rails.atom.open` — and
moved to `Space q`/`Space j` only because a manual full-registry scan
caught it during a rebase, not because any automated gate did.

## The recipe home (`kbc-recipe/1`, `V74-L3c`, design §D11)

`routes/Recipes.tsx` (`~recipes`) is now the recipe HOME: intent-group
sections over `GET /api/recipe`'s catalog (`components/recipes/RecipeHome.tsx`),
an auto-form generated from a recipe's typed `params` spec
(`RecipeAutoForm.tsx`), four result views per step (`RecipeResultViews.tsx`),
a per-step census (`CensusPanel.tsx`), and `~recipes/runs/{id}` for a
materialised replay — all on the SAME route component (`Recipes.tsx`
branches on the presence of a `:id` param), sharing one lazy chunk.

**Coexistence with `recipes/1` (the old six): a plain, always-mounted page
section, not a hidden fallback.** The pre-existing catalog+run panel
(`LegacyRecipesBody`, ported near-verbatim, same `data-kbc-recipes-*`
attributes `e2e/recipes.spec.ts` already asserts on) renders BELOW the new
home, unconditionally — never behind a `<details>` disclosure, because that
would hide it from a bare `~recipes` visit and break the existing "catalog
is visible with no query params" test. The six `recipes/1` slugs also run on
the new engine now (adopted as `home: "builtin"` native adapters in the
`kbc-recipe/1` catalog), so a user who wants the richer runner picks the
same recipe from an intent-group card instead; nothing routes between the
two UIs automatically. `lib/recipesUrl.ts` (`?recipe=&since=&limit=`) and
`lib/recipeUrl.ts` (`?slug=&p.<name>=&ctx.<field>=&scope=&limit=&view=`) are
two disjoint query-key grammars on one route, deliberately, so a bookmark in
either survives the other's presence.

**Every result cell is an address, or a scalar derived from one — never a
free-floating string.** `lib/recipeAddr.ts`'s `addrHref` is the ONE
`KbcAddr → URL` mapping, an exhaustive switch over the nine `KbcAddrKind`
values (a `never` default — an unhandled future kind is a compile error
here, not a silently unlinked cell, `lib/actionOps.ts`'s `resolveOp`
precedent). `AddressCell.tsx` is the one component every view renders a row
through; a `null` href (the row carries no addressable target) renders
plain unlinked text, never a fabricated link. In `TableView`, only the FIRST
column links (a row is fundamentally one address); every other column is
the view's own pre-rendered scalar for that same row, `field: "trust"`
excepted (renders `TrustBadge`). The `KbcStepRun.rows[i]` ↔ `KbcViewRun.rows[i]`
correlation (same index, same order, no per-view filter) is what makes this
safe — never parse a view's pre-rendered cell string back into a path/line;
resolve the address from the correlated step row instead.

**An empty step ALWAYS renders its census reason — never a blank table.**
`CensusPanel.tsx` renders `censusExplain()`'s one-line sentence
unconditionally whenever `StepCensus.empty_reason` is set (`lib/recipeAddr.ts`'s
`censusExplain`, a client-side mirror of the server's own
`StepCensus::explain()`, kept in lock-step deliberately rather than
inventing new copy); `inputs`/`filters_applied`/`notes` sit behind a
disclosure toggle (`recipe.census-open`, Alt-c) for the SAME reason the
one-liner is never optional — additional detail is a nice-to-have, the
reason itself is not.

**Trust is a recipe-file property, not a per-cell tier — don't conflate the
two vocabularies.** A recipe's own `trusted|untrusted|changed` (whether its
BYTES are accepted; `RecipeTrustBadge.tsx`) is a closed 3-value enum about
the FILE, rendered with its own `.kbc-recipe-trust-*` line-style classes.
A per-cell `KbcAddr.trust` (`exact|likely|candidate|…`) rides the EXISTING
`TrustBadge`/`trustTierFrom` vocabulary instead. Feeding one through the
other's classifier would silently misclassify every value — keep them
apart. `untrusted`/`changed` BLOCKS the run entirely (no auto-fire, no 403
flash) rather than surfacing a raw server refusal: `RecipeRunPage` checks
`useRecipeShow`'s `recipe.trust` before ever calling `useRecipeRunV2`, and
renders the trust gate (diff, when `changed`; the copyable `kb-code recipe
trust <slug> --repo <repo>` line always) in its place.

**Every loopback-only affordance is ABSENT for a non-loopback caller, never
disabled.** `Trust`, `Materialise`, and (as a consequence, since `--save-as-set`
rides the ordinary `POST /api/sets`, NOT loopback-gated) `Save as set` follow
`hooks/useLoopback.ts`'s existing rule (`GET /api/repos`'s own `loopback`
verdict, never `window.location.hostname`) — `doMaterialise`/`doTrust` are
only reachable when `useLoopback()` is true, and their buttons render
conditionally rather than rendering-disabled. `Save as set` renders for
every caller (`createSet` is an ordinary bearer route); a row with no
`path` (an `entity`/`commit`/bare `finding`/`node`) is REPORTED as skipped
(`lib/recipeAddr.ts`'s `addrsToSetSpans`), never silently dropped.

**A recipe's DRAFT form state and its COMMITTED run are two different
things, on purpose.** Typing in the auto-form updates local React state
only (`draftParams`/`draftScope`/`draftCtx` in `RecipeRunPage`) and the
copyable CLI line (`lib/recipeUrl.ts`'s `recipeCliLine`) recomposes from it
on every keystroke — a pure string build, no network call. Only an explicit
`recipe.run` (Alt-Enter, or the Run button) commits the draft into the URL
(`lib/recipeUrl.ts`'s `recipeRunUrl`), which is what `useRecipeRunV2` is
keyed on — the same draft/committed split the pre-existing `recipes/1` panel
already used (`sinceDraft`/`limitDraft`), so a real (budgeted, server-side)
run never fires from typing. A reload reproduces the run because the URL
alone drives the fetch.

**The graph view never fabricates edges.** `KbcRunOut` carries only flat
`rows: Addr[]` per step — no from/to structure rides the wire. `GraphView`
in `RecipeResultViews.tsx` lays out every row as an ISOLATED node (reusing
`lib/egoGraph.ts`'s `layoutLayeredDag` purely for deterministic positioning,
an empty `edges` array) and captions the honest reason plainly. Inventing
edges from guessed column names would misrepresent what the recipe actually
returned — if a future recipe's op set gains real edge data, widen the wire
(`KbcStepRun`/`KbcViewRun`) and this view together, don't heuristic it. The
tree view similarly does NOT reuse `components/FileTree.tsx` (that
component drives its OWN live `GET /api/tree/2` fetch, scoped/filtered
server-side — a recipe step's rows are already a bounded, server-picked set
with no server-side "this exact set, as a tree" to re-fetch); `lib/recipeTree.ts`'s
`buildRecipeTree` is a pure, local path-segment grouping over the rows
already in hand, with a row that has no `path` at all reported in an
honest "ungrouped" tail rather than dropped.

**Row-nav (`Down`/`Up`/`Enter`) works for `list`/`table`, not `tree`/`graph`.**
A directory tree and a laid-out graph have no single "next" direction that
survives the view's own layout the way a linear list row does; every
address in all four views is still an ordinary clickable link (mouse
always works), row-nav is a keyboard ENHANCEMENT for the two linear views
only — see `RecipeResultViews.tsx`'s module doc.

**Keys: a NEW `recipe` scope (depth 20), modeled on `search`'s, not
`board`'s.** `~recipes` is a plain standalone route (like `~sets`/`~todos`),
not a Desk center mode and not one of the non-text "board" surfaces — so it
gets its own scope, `coactive_with: ["global", "palette"]` only (mirroring
`search`'s minimal, correct definition, added symmetrically to `global` and
`palette`'s own lists per `commands doctor`'s check 3). That non-coactivity
with `reader`/`diff`/`review`/`branches`/`board`/`search` is what lets
`recipe.*` reuse `Alt-y`/`Alt-s`/`Space r`-adjacent idioms other scopes
already use (`Alt-y` = copy-cli mirrors `search.copy-cli` exactly; `commands
conflicts`'s algorithm only flags a collision between COACTIVE, SAME-DEPTH
scopes — see `crates/kb-code-cli/src/commands.rs`'s `conflicts()`). **Opening
the home reuses the EXISTING `nav.recipes` row (`Space g e`)** — `Space g r`
(the brief's first guess) is already `nav.reviews`; no new "go to page" row
was needed or added. Every `recipe.*` row is `dispatch: "surface"`,
`mutation: "none"` (loopback-gating is a component-level `useLoopback()`
check, not a registry field — the schema has no such field, see
`commands.rs`'s `Command` struct), and none binds a bare single typeable
character (`routes/recipeCommands.test.ts`'s own guard, mirroring
`searchCommands.test.ts`'s "would be swallowed by [the query box / a form
field]" check) — the auto-form's text/number/enum inputs would otherwise
eat it.
## Tours and trails (`kbc-tour/1` + `kbc-trail/1`, `V74-L3b`, design §D12/§D17)

**A tour reuses the board's machinery, and that is the rule, not a
shortcut.** On the daemon a tour IS a board whose nodes are its steps
(server invariant 26(a)), so on this side: a step's card is `BoardCard`
(which is in turn the review document's `LiveRefCard` for a `code` node),
its census comes off the same `honesty` block, and its walkthrough is the
board's — the SAME `walkthrough.next`/`prev`/`play` registry rows, the same
`walkthrough` context key, the same `dismiss.mode` rung for Escape, and a
`?step=` whose 1-based↔0-based conversion lives in exactly one module.
`lib/toursUrl.ts` MIRRORS `lib/boardsUrl.ts` rather than generalising it (a
shared parser would have to be parameterised by a param name that is the
same string on both surfaces, which buys nothing and makes each grammar
unreadable alone) — and `toursUrl.test.ts` pins that the two `parseStep`
functions agree on every input, including the shared `Number()` looseness
that makes `?step=1e0` step one on both. If you find yourself writing a
second card, a second census or a second step parser, that is the thing D10
forbids.

**`~tours` is not `~sets/:id/~tour`.** Phase E4's tour mode walks ONE reading
set's ordered spans and keeps its route, its `routes/Tour.tsx`, its
`lib/tourPlayer.ts` and its `lib/tourUrlSync.ts` untouched. The kbc-tour/1
pair is `routes/Tours.tsx` + `routes/TourDetail.tsx`. Two surfaces share a
word and nothing else; neither reads the other's data. The one behavioural
difference from `~boards` is deliberate: a tour is ALWAYS being walked, so an
absent `?step=` means step one rather than "not walking" — a board is a map
you may simply look at, a tour is not.

**Record-a-tour is a WINDOW over the ring, not new recording.**
`lib/trail.ts` (`kbc-trail/0`, V70-A6) has been appending typed hops per tab
since the Ramp shipped. `Space k r` writes ONE integer into `sessionStorage`
— the ring's current end — and `Space k s` hands `hopsToDraft` the slice
since. Nothing new is observed and nothing is written until a human applies
the composer, because a recorded path is raw material and a tour is prose
about it. Two rules inside `lib/tourDoc.ts` are load-bearing: a step's ref
NEVER carries an `@sha` (the recording did not observe one; the daemon
captures the witness at apply time under its own exact rule, and a sha
guessed here would manufacture a `pinned` that was never true), and a hop
that landed on a file with no line becomes a PROSE step with a stated note
rather than a `code` step with an invented range. The composer checks itself
against the daemon's own coordinate rule (`coordinateKeysOutsidePins`,
reused from `lib/boardDoc.ts`) before sending, so a violation is a refusal
here naming the path, never a 400 that reads as "the server is broken".

**The trail indicator is MANDATORY and it may not lie.** D17 permits a
server-side attention ledger only behind "an explicit opt-in that is off on
first boot with a visible indicator", so `components/trail/TrailIndicator.tsx`
lives in the ONE chrome bar every route shares. Three rules: it renders
whenever the daemon PERMITS the feature (off is a state, shown, not an
absence) and nothing at all when `[trails] enabled` is false; its mode goes
through `normalizeTrailMode`, which fails CLOSED to `off` exactly as
`trails::mode_static` does server-side, because an indicator saying
"recording" for a mode this build cannot interpret is the one lie the surface
exists to prevent; and the mode control is ABSENT — not disabled — for a
caller the daemon reports as not `mutable`. `Space k p` and the chip are ONE
thing: the key toggles the mode and the chip changes, which is what D17's
"pausable with a visible indicator" means as a pair.

**The trail rail is the operator's own read, and its empty state is
honest.** The two human trail reads are loopback-only on the daemon, so
`useTrails` folds a 404/403 into `TRAILS_NOT_LOOPBACK` — an empty list with
the REASON — rather than an error toast: your movement record not leaving
your box is the design, not a fault. Every state on a step is the daemon's,
computed on that read, and a `carried` step is NOT re-anchored to a guessed
line. Purge goes through the ONE confirm host (invariant #32's posture), and
the fork chip is absent rather than disabled off loopback.

**The linked-tab chip rides ONE grammar.** A tab opened from a tour or trail
step carries `?trail=<id>&step=<n>&src=tour|trail` — the SAME linkage
`TrailOriginChip` has used since V70-A6, with a `src` DISCRIMINATOR rather
than a second `?tour=&tstep=` pair. `src` is omitted at its default, so every
pre-L3b URL is byte-identical; `parseTrailLink` degrades an unknown value to
the default rather than fabricating one; and `stripTrail` drops it with the
rest, so two locations differing only in linkage are still one place.
`useTrailLink` SKIPS local resolution for a server source (broadcasting a
`trail.request` for a `trl_`-shaped id would ask every other tab a question
none can answer) and `components/trail/LinkedStepChip.tsx` resolves those
through the daemon instead — rendering NOTHING when it cannot, because a chip
that cannot go back is worse than no chip. Following a tour chip lands on
that tour at THAT step; a trail chip fires one `kbc:trail.focus` CustomEvent
(the `kbc:omnibox.open` precedent) that `Reader.tsx` turns into "open the
Trail rail on this step".

**Keys: `Space t` is the theme, so the family lives under `Space k`.**
`view.theme-cycle` binds `Space t` in the vim and helix presets, so a
`Space t r` chord would be shadowed in two of three presets — the exact
class of collision `commands doctor` cannot see (it checks conflicts between
coactive rows at a modal depth, not leader PREFIXES) and that V72-I2 and
V73-K2c both shipped. The five rows are therefore `Space g T` (`nav.tours` —
capital because `Space g t` is `nav.todos`, following `Space g R`'s
precedent), `Space k r`/`Space k s` (`tour.record`/`tour.record-stop`),
`Space k p` (`trail.pause`) and `Space R t` (`rail.tab.trail`, which since v9.0
selects the Notes home, where the Trail section lives). All five are `scope: global`, `dispatch: central`, so
`deadRows.test.ts` is their gate; `commands/tours.test.ts` is the
per-surface gate that suite structurally cannot be, and its collision case
runs the WHOLE-registry prefix scan by hand in all three presets. **Run that
scan by hand whenever you add a leader chord** — it is three lines and it is
the only thing that catches a chord shadowed by a complete binding.

## `~branches` as views (`branch-facts/1`, `V75-M3`, design §D15/§D18)

The page is now three surfaces stacked: the V4.L2 hero (unchanged), the
**views** surface, and — inside one `<details>` — the V4.L2 ranked list and
full table. Those two are SUPERSEDED, not deleted: `branches/1` is a
separate, unchanged endpoint, `time.spec.ts` and `branches-landing.spec.ts`
select their cells, and deleting a working surface in the same unit that
adds its replacement leaves nothing to compare against. The `<details>`
defaults open at `rows.length <= 5`, matching `BrowseAllBranches`'s own
pre-existing rule so the e2e fixture's visibility is byte-unchanged. When
the views surface has soaked, removing those two zones is a one-file
deletion plus two spec edits — do that, rather than growing a third list.

**Five rules, and each is a way to make the page lie.**

**(a) A view is a URL, and the vocabulary is the SERVER'S.** `?view=` is the
whole selection (`lib/branchViews.ts`'s `branchesSearch`/
`parseBranchesSearch`, omit-at-default, root CLAUDE.md #35's discipline for
this page), and `BRANCH_VIEWS` is a MIRROR of `facts::View::ALL`.
`branchViews.test.ts` reads `crates/kb-code-server/src/history/facts.rs`
and compares name-for-name IN ORDER — the `kbcq.golden.test.ts` shape, with
no intermediate JSON, because `View::ALL` is already pinned Rust-side and a
third copy is one more place for the three to disagree. `parseBranchView` is
TOTAL: an unknown `?view=` reads as `all` client-side, while the ROUTE 400s
it. Those are deliberately different answers — a stale bookmark must not
blank the page, and an API that silently accepted a typo would be worse.

**(b) The page DERIVES no membership, no count and no reason.** The eight
counts come off `view_counts`; each row's chips are `reasons[]`'s own
`{code, text}` pairs rendered VERBATIM (the CLI prints the same strings);
`merged`'s hover sentence is built from the witness the server sent. The one
number the page must not invent is `view_counts.merged`, which is
ancestry-only unless the patch-id probe ran — `rules.view_counts_note` says
so and the footer prints it, rather than the selector quietly disagreeing
with the merged view's own total. If you find yourself writing a filter
predicate over `rows` here, you are rebuilding the daemon's answer.

**(c) The provenance rail is the FIRST consumer of `--prov-hue-*`, and it
means identity only.** D16's Lane Budget gives provenance one channel — a
2 px session-hue rail in gutter A — and `themes/derive.ts` has emitted
eight contrast-repaired, maximally-spread hues since V70-A7 with nothing
reading them (`tokens.css`'s own note). `lib/provHue.ts` is that reader:
FNV-1a over the session id (or the ref, when only an email said `likely`),
modulo `PROV_HUES` **imported, never a literal `8`**. The hue says "these
rows came from one run" and NOTHING else — trust is line STYLE in one hue on
a different channel, and mixing them makes a decorative axis read as a
verdict. `.kbc-bfact` reserves the 2 px gutter even when transparent, so a
mixed list does not jitter.

**(d) The mutation affordances are ABSENT, not disabled, off loopback.**
"Compare with common base" POSTs to a loopback-only route, so the CTA is
rendered only when `useLoopback()` is true — `kbc-actions/1`'s rule that a
disabled row is a map of the mutation surface. The radar's two refusals (the
typed `503` for an unwritable scratch dir, the `400` for `touches:`) are
RENDERED with the daemon's own message, and the 503 adds one sentence
saying the directory is the daemon's, not the repo's, because that is the
wrong place people will otherwise look.

**(e) Bare keys, and the guard that makes them safe.** All ten
`scope: branches` rows are bare (`j`/`k`/`Enter`/`r` were ratified in V4.L1
and merely SHIP here; `L`/`H`/`P`/`R`/`Z`/`D` are new and are unique across
the ENTIRE registry in every preset). The page owns a text filter, so
`BranchViews.onKeyDown` bails on `isTypingTarget(e.target)` FIRST —
`CommandRoot`'s own guard 1, this surface's copy. Remove that bail and every
bare row becomes a key you cannot type into the filter.
`branchesCommands.test.ts` asserts the bail is still there for exactly that
reason. `commands/branches.test.ts` runs the whole-registry prefix scan
(`tours.test.ts`'s permanent form) on the six NEW keys — exact uniqueness,
nothing is a prefix of them, they are a prefix of nothing; that scan is what
ruled out `z` (a prefix of `z z`/`z t`/…) and `g` (a prefix of `g d`/`g r`/…)
— and for the four RATIFIED ones it asserts the opposite question, that every
coactive same-depth collision is ratified from both sides, because sharing
`j` with every other list surface IS the design. **This unit adds no leader
chord at all**, which is why the `Space g` letter space is untouched.

## The Review Room's layout (`V76-R2a`, design §D9 continued)

`routes/ReviewDetail.tsx` (`~reviews/:id`) fills the viewport like the
reader — the centred ~1100px column remains only on the `~reviews` LIST.
Five rules, each with a home.

**One resizer, and it is the Desk's.** The findings rail is a resizable
dock: `react-resizable-panels` `Group`/`Panel`/`Separator` (the Desk's own
library, its own three rules — mechanism never truth, no `autoSaveId`,
`defaultSize` is the DEFAULT so double-click and `Space I` agree). The
truth is `lib/reviewRail.ts`'s pure reducer (percent width + `collapsed`,
`StorageLike` persistence under `kbc:review-rail`, corrupt-blob-total like
`deskState.ts`). Keyboard resize on the focused separator goes THROUGH
`desk/resizeSubmode.ts`'s `resizeSubmodeKey(key, {focus: "rail"})` via
`railKeyResize` — the Room adds NO second resizer keymap, and the separator
stops only the keys the submode claims (the focused-panel rule). ≤860px
keeps the pre-existing single-sheet behaviour untouched (the dock,
separator and stripe are not rendered at all).

**Chips carry an icon + ONE token.** Severity/act/category mappings live in
`lib/reviewRoom.ts` (`SEVERITY_CHIPS`/`ACT_CHIPS`/`SECTION_DECORS`/
`CATEGORY_CHIPS`), golden-pinned by `reviewRoom.test.ts`; components render
what the mapping returns and never pick a hue themselves. Every chip sets
`--kbc-room-chip-color` from its one token (`AgentVerdictCard`'s trick), so
wash, border and glyph cannot disagree. An UNKNOWN act/category degrades
neutrally (never another kind's colour, never a verdict-red for a
category); the category fallback is deterministic (FNV-1a, the
`lib/provHue.ts` precedent).

**The hero's numbers are the wire's.** `ReportHero.tsx` derives counts via
`liveFindingCounts` (whose home moved to `lib/reviewRoom.ts`;
`ReportPanel` re-exports it) and the viewed meter via `filesViewedOf`
(`viewed && !viewed_stale` — K2a's predicate). The agent block is ABSENT
when neither report nor review names an agent/session (`heroAgentOf`
returns `null`) — never an "UNSET" box. `base_source` is read as an
optional structural field: no review wire carries it today, so it renders
only if a future wire does. A hero count chip filters the rail — the
severity filter is LIFTED to `ReviewDetail.tsx` (controlled props on
`ReviewThreadsCard`), so the hero and the rail share one state.

**Prose scale.** *V80-R0:* the Room's body text rides the GLOBAL type ramp
(`--fs-body`/`--fs-sm`/`--fs-title`/`--fs-hero`, `tokens.css`) — the
private `--room-fs-*` set (body 15 / small 13 / title 17 / hero 26,
declared once in `review-room.css`) is retired, and with it the Room's own
density store: `?density=`/the toggle now read and write the app-wide
`density` preference (`lib/prefs.ts`'s `loadDensity`/`setThemePrefs`),
which also drives `[data-density="compact"]` on `<html>` — one preference,
not two. `lib/reviewRoom.ts`'s `RoomDensity`/`parseRoomDensity` (still
total)/`nextRoomDensity` are unchanged; `ROOM_DENSITY_STORAGE_KEY` now
names a LEGACY key only, migrated into the global pref once
(read-then-remove) on a Room mount that still finds it. `?density=` is
still the share-link mirror, but on load it now WRITES THROUGH to the
global pref (so a shared compact link makes the whole app compact, not
just the Room's render) rather than only overriding one page's render.
Finding titles are real `h3`s; section dividers are `RoomChips.tsx`'s
`SectionDecor` (icon + token per `RoomSectionKind`) with a
`data-kbc-room-section` anchor the `review.jump.*` rows scroll to.

**Keys.** Seven new `scope: "review"` / `dispatch: "surface"` rows, no
`vim_kind` (this route mounts no CodeView): `Space i` rail toggle (`Space r`
was NOT free — it is `doc.cards-fold` in this very scope), `Space I` rail
reset, `Space M` density, `Space S`/`Space F`/`Space A`/`Space J` jump to
summary/findings/praise/verdict (`Space V` is `diff.viewed-advance` in the
coactive diff scope). `commands/reviewRoom.test.ts` runs the whole-registry
prefix scan (`tours.test.ts`'s permanent form) on all seven in all three
presets — the check `commands doctor` structurally cannot make for leader
chords.



## The One Language chrome (v9.0, OL)

kb-code v9.0 and kb v0.50 share `ui/` (Spine, ViewBar, StateCard, Sheet, icons,
which-key, kbc-theme/1 generator and themes). The load-bearing sections above
(keyboard dispatch, Location Contract, Lane Budget, Desk goldens) are untouched;
this section records what the chrome now is, because several passages elsewhere
described the pre-OL shape.

- **Top bar = `@kb/ui/Spine`** (`components/TopBar.tsx`, 44px). Switcher slot:
  repo pill, ref chip and four labelled doors (Code, Search, Review, Collections;
  `lib/navItems.ts` `NAV_ITEMS`, `matchActiveNavItem` maps every route to a
  door, pinned by a table test over every `app.tsx` route). Search slot: the
  omnibox button. Right slot: current-review chip, `SpaceHint` (two key chips,
  the sentence is the tooltip), trail indicator, Inbox icon link, Settings gear
  (`[data-kbc-topbar-settings]`), theme. The Explore menu (`NavMenu`) no longer
  exists; its destinations are the **Collections** page
  (`/r/:repo/~collections`, `COLLECTION_ITEMS`) and the five review-family pages
  share a `ReviewTabs` sub-nav. The mobile nav is `NavSheet` on `@kb/ui/Sheet`.
  `data-region="topbar"` is on a wrapper div; the Spine is raised to
  `--z-popover` inside `.kbc-topbar` so repo/ref/theme popovers are not painted
  under sticky `--z-bar` headers. The doors render on every page: the target repo
  comes from `resolveDoorRepo` (explicit repo, else the stored `lastRepo` if the
  daemon still lists it, else the first repo; pinned by `navItems.test.ts`), and
  `lastRepo` is written only from an explicit repo. `/search` mounts no search
  slot in the Spine. The trail indicator is a visible chip ("Trail off" /
  "Recording" / "Trail paused") on desktop when `[trails] enabled` (it returns
  null while the read is pending or trails are disabled, and TopBar mounts it
  only when `!isMobile`); its styles live in `topbar.css`, not the lazy
  `tours.css` chunk.
- **Breadcrumbs portal into the Spine's scope slot** (`components/ScopeSlot.tsx`,
  `ScopePortal`); the `nav.kbc-breadcrumbs[aria-label=Breadcrumb]` markup, the
  URL and the Location Contract are unchanged. The scope slot hides at <=860px.
- **The reader toolbar is a `@kb/ui/ViewBar`** of verbs, not a bespoke strip.
  Clusters Gutter / Text / Lines, `ariaLabel="Reader view"`, `maxVisible` 3
  (Provenance, Comments, Text size); Wrap lines, Parameter hints, Code lenses
  and Sticky scope are in More. It lives in pane 1's header row
  (`[<- ->] filename ... toolbar`; the filename never truncates); diff, story and
  sentinel views have no pane header, so the toolbar stays in the header there.
  Every `data-kbc-*` hook is kept via `attrs`/`renderControl`. No registry rows
  or handlers were added for the ViewBar; only Comments shows a key.
- **Rail = five homes plus All.** `RailTab` is `all | understand | history | notes
  | facts | review` (`desk/deskState.ts` `RAIL_TABS`; Review is conditional).
  `dossier`, `comments` and `trail` stopped being tabs and render as sections:
  Members in Understand, Comments in Facts (after the lanes), Trail in Notes.
  `RETIRED_RAIL_TABS` and `normalizeInspectorTab` map the retired ids (persisted
  desk state migrates on load; `openTab("comments")` lands on the home and scrolls
  to the section). The `rail.tab.dossier/comments/trail` registry rows keep their
  ids and now select Understand/Facts/Notes (handler change only). The desk's
  collapsed stripe lost its Dossier button. On desktop the Desk's right Stripe is
  the one rail switcher (`.kbc-desk:not([data-desk-mobile]) .kbc-inspector__icons`
  hides the panel's own strip; the mobile sheet keeps it, and `data-kbc-itab` /
  `aria-selected` stay in the DOM). The Stripe has a Facts button and gates Review
  on a review context or an already-selected Review (`railStripeMeta`, pinned by
  `desk/railSwitcher.test.ts`); e2e clicks `[data-desk-stripe-btn]`. "Cited by" stays in the
  always-visible card slot above the tabs.
- **ReaderLegacy is gone.** `ReaderRoute` always mounts the Desk reader;
  `?shell=legacy` / `?desk=legacy` redirect (`<Navigate replace>`) to the same URL
  minus the dead param, and `parseDeskParam` no longer returns `"legacy"`.
- **`PageHeader` renders a `<div>`, not a banner.** The top bar is the page's one
  `banner`; the hand-maintained regions `.aria.yml` goldens list one banner per
  page. A second `<header>` per page re-breaks every golden. Pinned by
  `PageHeader.test.ts`.
- **A page's root is `<main id="main">`**, in its loading and failed states too:
  the skip link and a screen reader land there. Landmarks inside it (Canvas's and
  Recipes' `complementary`, Home's named region) nest under `main` in the golden;
  a `<footer>` inside it is no landmark at all.
- **New repo-less / repo routes:** `/r/:repo/~collections` and `/~settings`
  (`settingsUrl()`, golden in `codeUrl.test.ts`, in the location round-trip
  table). Both have hand-authored ARIA goldens (`regions-routes.ts`; these are not
  managed by `--update-snapshots`).
- **Review diff toolbar** is one ViewBar, `maxVisible` 9 (Patchset / Navigate /
  View / Unsent; Lanes and Show map in More). **Search** is a ViewBar with
  `maxVisible` 5. **Home** is Continue / Needs you / Repos.
- **Review diff layout.** Above 860px the review title is its own row above the
  toolbar (`--rdiff-toolbar-h` is three lines). `kbc-rdiff--drafts-open` pads the
  diff body by `min(60vh, 620px)` while the drafts tray is open.
- **Loading and failure have one look each.** A list or page that loads draws
  `LoadingRows` (`@kb/ui/LoadingRows`) at its own row height, so nothing jumps when
  the answer comes. A failed read is `components/LoadFailed`: what, why, "Try
  again", and with `stale` one line above the rows that loaded before. Everything
  else goes through `StateCard` (`size="inline"` in panels); no ad-hoc strings.
- **Blocks that load apart are drawn from the top down.** A block that lands late
  may not push one that is already being read: hold its place, or hold the blocks
  under it (`settledPrefix` in `lib/comments.ts`).
- **A long list is one tab stop** (`hooks/useRowKeys`): arrows, Home and End walk
  it. It takes only those keys, unmodified and from a focused row, so every other
  key still reaches `CommandRoot`.
- **The search preview never opens a file by itself.** `GET /api/file` counts as
  "opened", so previewing the first hit unasked would fill the recent files.
- **The visual spec is opt-in, but the golden dispatch renders it.**
  `e2e/visual.spec.ts` is skipped unless `KBC_VISUAL=1` and is not part of the
  normal CI run. `ci.yml`'s `update_snapshots` dispatch sets `KBC_VISUAL=1` and
  `--update-snapshots=all`, and uploads `web-code/e2e/visual` as the
  `code-e2e-snapshots` artifact. ARIA goldens (`__snapshots__`) are the ones that
  gate every PR. Before the OL milestone the visual spec had never run on CI.
- **Budgets are ratcheted.** `ui/scripts/ratchet.mjs web-code` (two-way literal
  ratchet, `web-code/ratchet.json`), `lint:css-vars` (every `var()` must resolve,
  `ui/` included), `ui/nav-budget.json` (kb-code: 4 doors) and
  `ui/chrome-budget.json` (the Playwright `chrome-budget.spec.ts`).

## The blocked line (OL IDEA1)

Home's "Needs you" section leads with a line for sessions kb reports as blocked
on the operator (`HomeNeedsYou`'s `blockedLane`, fed by `GET /api/kb/blocked`,
a read relay of kb's `live-status?blocked=1`). It is a #23-style polling
exception: kb has no event that reaches this daemon, so there is no SSE tie to
bridge, and `useKbBlocked` carries a finite `staleTime` and a `refetchInterval`
of 15 s (`KB_BLOCKED_POLL_MS`). TanStack's default
`refetchIntervalInBackground: false` means a hidden tab does not poll, and
only `HomeNeedsYou` mounts the hook, so it polls only while Home is open. An
unavailable or empty relay renders nothing extra. The row links to kb's own
`/sessions#running-elsewhere` (an `<a target="_blank">`, like the Inbox page's kb
links) and only when a public url is configured. No key binding was added.

## Presence in the tree (OL PRES3)

A file row glows the instant `kbc:mirror.updated` names it (the SSE bridge
re-dispatches that frame; `lib/presenceStore.ts` keeps a per-tab, in-memory
ring of touches and the seen-set). `GET /api/kb/presence` (kbc-presence/1,
PRES2) never lights anything: it only ATTRIBUTES a touch, in this app's own
trust vocabulary, and `lib/presence.ts` does it with `performance.now()` times
(a beat's time is `fetchedPerf - age_secs`, so a skewed client clock cannot
move a touch in or out of the window):

- **exact**: a main-checkout beat on the same path within 15 s of the touch.
  Solid 2 px rail in the session hue.
- **candidate**: no such beat, exactly one `working` session in the repo's
  main checkout. Dotted rail, "Probably ... session 3f2a".
- **neutral**: neither. Plain rail, no hue, no session named ("Changed 20 s ago").

Hue is identity only (`provHueIndex(session_id)`; eight hues collide, which is
why the rail STYLE carries the claim). The rail is the provenance lane's
channel and never the row background, which the attention overlay owns; both
can be on. Brightness comes from `--kbc-presence-opacity-1..3` by fade level
(<60 s, <180 s, <600 s; `stalled` caps at 2; waiting/cold/finished/
presumed_ended cap at 1). There is no 600 s cut-off: an unopened touch dims to
level 1 and stays ("changed 25 min ago, not opened since") until the one-hour
ring expires; opening the file (`markOpened`) clears it, and only a LATER touch
lights it again. This trail matters because session-diff is loopback-only and
live capture is off by default in prod. A collapsed directory shows the
freshest descendant's rail plus a distinct-file count; an expanded one shows
nothing extra. A worktree touch is a muted count and caption, never a mark on
the main checkout's file. Attribution is a claim about the
moment of the change: each touch is attributed once, at the first snapshot
fetched 3 s or more after it, and then frozen (`freezeTouches`), so a later
session can never relabel it. A touch on the file already open is seen as it
lands. A single frame naming more than 20 paths is a checkout, rebase or mass
rewrite: it is never marked per path, and the tree shows one muted line for two
minutes (an ordinary touch replaces it sooner). The lane's lines stand under the
tree's list, so they never push its rows. The `repo.head_moved` banner is
separate and appears only if HEAD actually moved. Row text for assistive tech is
a visually hidden span (`PresenceGlyph`): a `treeitem` is named by its text.

Polling exception (#23-style): kb has no event that reaches this daemon, so
`usePresence` carries a finite `staleTime`, a 10 s `refetchInterval`, no
background refetch, and is enabled only while the pref is on AND the document is
visible. Its key `["presence", repo]` rides the generic per-repo bridge, so a
mirror event refetches it at once. Home's RepoCard line, the Spine chip and the
tree read that one key (one poll per repo). The 5 s re-render tick runs only
while a mark, the burst line or the pulse is showing; under
`prefers-reduced-motion` it slows to 30 s (labels only). The pref
`presenceOverlay` defaults ON. No key binding was added.

## The phone contract

The phone is `useIsMobile()` (max-width 860 px); everything below is the
standing guarantee, not per-feature detail.

- Chrome: the Spine (`@kb/ui/Spine`) plus a slim NavSheet (`#kbc-navsheet`:
  the doors, then Inbox / Settings / Theme cells). No other persistent bar.
- Targets: every interactive control is at least `var(--touch-min)` tall and
  wide on touch; never write a literal `44px` for a target.
- Where rules live: `styles/phone/*.css` hold phone-only rules, written
  `:root:root .x` (specificity 0,3,0, so a lazily loaded route stylesheet
  cannot win on load order) and imported last in `main.tsx`. `mobile.css`
  keeps only the shared base (drawer, sheet, scroll-strip recipe) and the
  `pointer: coarse` target rules. A new phone rule goes in its unit's own
  phone file, never as a bare `.x` in a shared file.
- Desktop DOM is byte-identical: `phone2-desktop-dom.spec.ts` hashes it.
- Probes that pin the phone: `phone2-probe-*.spec.ts` against
  `phone2-caps.json` (caps only go down), `mobile-touch-targets.*.spec.ts`,
  `mobile.*.spec.ts`, and `styles/phone/shell.scope.test.ts`;
  `styles/mobile.sweep.test.ts` pins that `mobile.css` carries no literal
  44 px target and no rule for the classes the sweep removed.

## v0.44 notes

The review-store wire types are generated (`web-code/src/api/generated`), and
CI's `code-test` job asserts them, including `ClaimOut`; when it fails, apply
the printed diff byte-for-byte rather than hand-editing a type. The
reviewer-facing gate table lives in docs/kb-code.md, not here.

## Wire types (V76-R4a)

`web-code/src/api/generated/` is produced by `just gen-ts-code` from
kb-code-server's `#[derive(TS)] #[ts(export)]` structs (ts-rs, feature
`ts-export`). Those files are committed; the `code-test` CI job
regenerates them and fails on diff. **Never hand-write a type the
generator already emits** — delete the copy in `src/api/types.ts` and
re-export the generated name from there so import paths do not churn.
Optionality comes from serde: a `#[serde(skip_serializing_if)]` field is
`field?: T` (absent on the wire), never `field: T | null`. Readers of a
skipped `Vec` guard with `?? []`. `#[serde(default)]` without skip is
not the same thing. The rest of `types.ts` stays hand-written until a
later unit switches it, one module at a time, only where the shapes
match.

Add an invariant here when it lives entirely inside the SPA (`web-code/`)
and a contributor could break it without touching kb-code-server or kb
proper. The keyboard section above is the one every future bare-key or
central-dispatch row must be checked against — if you are adding a row and
are unsure whether it needs a vim-layer arm, the test is: "does this key
need to fire while a `CodeView` genuinely has focus?" If yes, it needs one.
Anything that is really about the SERVER'S shape of a registry, a wire
contract, or a migration belongs in
[kb-code-server/CLAUDE.md](../crates/kb-code-server/CLAUDE.md) instead —
cross-link rather than duplicate. Root [`/CLAUDE.md`](../CLAUDE.md) only
needs a one-line pointer update on a layout change; its own 35-slot
invariant index does not apply to this file.
