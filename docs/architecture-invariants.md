# kb architecture invariants & code map

The deep "developing" reference for the kb workspace. The root
[`../CLAUDE.md`](../CLAUDE.md) carries a one-line **index** of every invariant
below (so the "you'll break this" signal stays in the always-loaded guide); every
amendment is written HERE, and the index line changes only when the rule itself
does. This file holds the full text plus the file-by-file code map and the Rust/build
pitfalls. Read the matching entry here before changing a load-bearing subsystem.

Invariants that live **entirely inside `kb-core`** (lance schema, storage actor,
atlas determinism, embedding dim per-kb, enrichment-hook registry) are NOT
repeated here — they live in
[`../crates/kb-core/CLAUDE.md`](../crates/kb-core/CLAUDE.md). Surface specifics
(authoring, comments, config, deploy, web) live in the rest of `docs/`; the
HTTP API canon lives in [`http-api.md`](http-api.md).

## Architecture invariants

These constraints are load-bearing — breaking them surfaces as subtle runtime
failures, not compile errors.

> **Invariant budget (2026-07-02): 35 is the cap.** This list is capped at 35
> numbered slots. Adding a new invariant requires **retiring or merging an
> existing one** — a genuinely new load-bearing constraint means one of the
> current 35 has become obsolete (or subsumes / is subsumed by the newcomer).
> Retirement OPENS a slot the newcomer fills; retired slots keep their number so
> cross-references (`#N`) never shift. **Slot #2 was filled by kb-users/1
> (v0.34)** — it had been open since kb-tui's retirement (v0.24) — and, in the
> DCB milestone (2026-08), #2's identity-is-attribution text was merged into #4
> (`auth_bearer` is the ONE admission + attribution gate) to make room for the
> doc↔code bridge, which now fills slot #2. No slot is currently open, so the
> next invariant must retire or merge one. Keep this file and the
> [`../CLAUDE.md`](../CLAUDE.md) index at the same 35 slots so the
> always-loaded "you'll break this" signal stays legible.

### 1. Arrow version pinning

lance + arrow MUST share one version — V76-R4c pinned set: lancedb `=0.38.0`
⇒ lance `=11.0.0` + arrow `=58.4.0` + datafusion 54.x (transitive).
`cargo metadata` showing two arrow versions = the dep graph won't unify
RecordBatch types. The check is `cargo tree -d -i arrow-array` (and
`-i arrow-schema`): both must show a single version. See
`Cargo.toml [workspace.dependencies]`. `lance` is declared with
`default-features = false` (v0.45 N7): kb only opens local paths, and lance's
default features compiled the whole cloud object-store stack in.
`scripts/ci/no-cloud-stack.sh` (supply-chain job) pins both the single-version
rule and the absence of that stack in `Cargo.lock`.

### 2. The doc↔code bridge: kb extracts hints, kb-code mints classes, nothing is cached (DCB v1)

kb and kb-code both know about a doc's references to source code, and the split
between them is structural, not stylistic.

**kb's half is pure, corpus-local extraction.** `kb_core::coderefs` reads ONE
artifact's parsed body (`EnrichCtx::html` — so a Markdown note and an HTML
report go through the same grammar, and the `<template id="kb-prompt">` /
`<script>` / `<style>` / `<noscript>` subtrees are skipped exactly as
`parser.rs`'s `TEXT_SKIP_TAGS` skips them, invariant #5) and emits a closed set
of refs against a **closed grammar**: whitelisted-extension paths (± `:line`,
`:a-b`, `:a,b,c`), `Namespace::Class` (the `::` is REQUIRED — a bare CapWord is
never a symbol), `Class#method`, `path#member`, gem/vendor paths as `external`,
and GitHub issues from `<a href>` only. No LLM, no I/O, no clock, no network —
deterministic given the bytes, golden-pinned in `crates/kb-core/tests/coderef_goldens.rs`.
Refs ride their own `code_refs` / `code_refs_docs` tables, NOT `edges`: the
edges PK is artifact↔artifact and `backlinks_of` / the graph BFS / the atlas
link layer / the orphan-delete cascade all assume `get_by_id` resolves the
destination, which a repo path never will. Recording them never bumps the index
generation (#15): they change no gallery row, like `UpsertChunks`.

**Every kb-side field is a HINT and is named like one** — `path_hint`,
`line_start`, `symbol_container`, `context_tokens`. kb has no working tree and
no symbol index, so it is *structurally* unable to say whether a path exists,
whether a basename is ambiguous, whether a cited line still holds, or how
precisely a symbol resolved. It must never learn: adding a resolved column here
would create a second, stale answer to a question kb-code answers correctly.

**kb-code's half is classification, computed per request and NEVER persisted.**
`codelens/1` owns the compound honesty vocabulary (`path_state`, `line_state`,
`symbol_state`) and its own trust words — it never borrows `resolve.rs`'s
`CLASS_*`, because those mean SCIP-grade *symbol* precision and a doc-derived
name match earns strictly less. No cached verdict may outlive the tree it was
computed against; the W3 reverse index stores CLAIMS only (doc X cites path Y)
plus the resolving sha, and re-validates on read. A claim exists only under a
live pin (W3.A.R): unpin and boot-prune both drop the doc's `doc_refs` rows
outright, so a `repos.id` reused for a different tree can never resurrect a
stale claim under it.

**One live call direction: kb-code → kb.** kb knows kb-code solely as an inert
config URL (`[kb.*] code_url`); it never opens an HTTP client to it. The
browser calls kb-code directly, gated by kb-code's own doc-lens-scoped CORS.

**`kb-sibling/1` — how the two binaries recognise each other.** Two
independently deployed daemons need a contract, and both halves of this one are
HARD (rust-analyzer's advisory-only handshake is the counter-example: advisory
IS the documented failure mode). *The Hello*: both daemons carry
`sibling_protocol` (`"kb-sibling/1"`, compared EXACTLY — a different string is a
different contract, not a newer one), `sibling_major` (`1`), `schema_epoch`
(this binary's highest EMBEDDED migration version) and `build_sha` additively on
`GET /api/identity`; `/healthz` stays PURE liveness on both and learns none of
it, so an orchestrator's restart loop can never be driven by a contract
mismatch. *The boot guard*: `kb_core::sibling::refuse_if_volume_ahead` compares
each sqlite volume's own epoch (`MAX(version)` in refinery's
`refinery_schema_history`) against the binary's BEFORE migrations run — kb from
`Db::open`, per kb as it opens; kb-code from `Store::open` — and REFUSES TO
BOOT when the volume is ahead, naming both epochs, the path and the
remediation. Refinery only ever migrates forward, so without it an old binary on
a forward-migrated volume boots green and fails per-request on columns it
doesn't know (the 13.5 h kbc outage, 2026-08: a deploy rollback). *The client
handshake*: `KbClient` probes kb's identity once per process (lazy, cached — the
answer is a property of the two BINARIES, so only a restart refreshes it) and
fails CLOSED on a mismatch with its own `kb_sibling_mismatch` reason, distinct
from "unreachable" because the peer is up and answering. Two outcomes
deliberately are NOT refusals: an ABSENT Hello is a legacy peer (grandfather
rule — a rolling deploy will reach the not-yet-upgraded kb, and refusing there
turns an ordering detail into an outage), and an unreachable/non-2xx probe
reached no conclusion at all, so nothing is cached and one blip can never latch
federation off.

**`code_refs` is registered in ALL THREE artifact-id lifecycle registries** —
`CASCADE_STEPS`, `SWEEP_TABLES`, and the literal per-table list inside
`cascade_relocate_doc`. None of them fires on an OMISSION (the goldens only
fire when you ADD an entry), and relocate deliberately preserves the embedding
without re-indexing (#27/F3), so a table missing from the rekey tx would leave
refs stranded under a dead id with nothing to regenerate them —
`kb refs <new-id>` empty forever, rendered as doc-rot.

**So is `reading_places`** (one row per person and document: place, furthest
point, mark). It is user data, so `CascadeMode::KeepUserData` keeps it with
`history` and `reading_sections`; a full delete and the orphan sweep remove it.
Relocate rekeys it with `UPDATE OR REPLACE`, because its key is `(artifact_id,
user)` and a row left at the new path by an earlier file must give way. Pins:
`a_moved_document_keeps_its_place`, `cascade_cleanup_tables_are_pinned`.

**So is `memory_commits` (V0038, CT-F1)** — the same three registries, keyed on
its `artifact_id` column (the CAPTURE that recorded the claim), for the same
reason: nothing fires on an omission and relocate never re-indexes, so a missed
registration strands the memory→commit join under a dead id forever. Its
`memory_id` column is deliberately absent from all three — it names a memory
that usually lives in a DIFFERENT kb, so this kb's `keep` set says nothing
about it (sweeping on it would wipe the table on the first reconcile) and a
same-kb rekey would be a guess, since ids collide across corpora (#7 v2/#28
v2). Same accepted limitation as `memory_recalls.memory_id`.

**`slo_snapshots` (V0039, CT-F5) is the counter-example, and the reason to
state the rule as "artifact-id-keyed"** — it is deliberately absent from all
three registries, and that absence is the CORRECT registration, not the
oversight it superficially resembles. The table carries no `artifact_id` and no
artifact-derived key: a row is a WHOLE-CORPUS reading at a wall-clock instant
(the kb is implied by which per-kb sqlite file it lives in). Deleting, moving
or reindexing a document must NOT rewrite or reclaim a past reading — that
would falsify the history the append-only log exists to keep. CT-F5's other
write, the CT-A3 recall parse census, went the opposite way for the same
reason: it IS per-capture, so it rode into `sessions` (three nullable columns)
rather than into a sibling table that would owe its own three registrations —
`sessions` already has them.

Pins: `kb_core::coderefs` grammar goldens · `code_refs_rekey_on_relocate_cascade`
· `memory_commits_rekey_on_relocate_cascade` ·
`cascade_delete_removes_memory_commits` · `sweep_removes_orphan_memory_commits`
· `cascade_cleanup_tables_are_pinned` · `record_code_refs_never_bumps_generation`
· kb-sibling/1: `kb_core::sibling` unit tests ·
`open_refuses_a_volume_whose_schema_epoch_is_ahead_of_this_binary` (kb-core,
kb-code-server) · `per_kb_index_db_refuses_to_open_when_the_volume_epoch_is_ahead`
(kb-server) · kb-code's `sibling_handshake_*` (ok / mismatch / absent-fields /
unreachable)
· kb-code's `doclens_never_emits_a_resolve_trust_class` (reconciled: R7 — this
spec's earlier draft named it `doclens_never_emits_class_exact`; `12-w1c` §15
is the owning spec for that test and R7 rules its name; this reference is
updated to match so `check-invariants.sh`'s grep target and the shipped test
agree, m24).

**Canary (v0.44 F1):** `ci/canaries/03-sweep-memory-recalls.sh` drops `memory_recalls` from `SWEEP_TABLES`; `cascade_cleanup_tables_are_pinned` and `sweep_reclaims_orphan_capture_recalls_but_spares_live_serves` must then FAIL (the registry-completeness test accepts either registry and does not see it).

*SIBL1 (v0.50):* `group_key` is the SECTION anchor kb-code exposes as a claim's `group_anchor` and `doc_section_href` (`?sec=<anchor>`); it stays a stored claim re-validated on read, never a new trust class, column or table.

### 3. `ConnectInfo<SocketAddr>` read from request extensions

Not as an extractor (`req.extensions().get::<ConnectInfo<SocketAddr>>()`). A
missing `ConnectInfo` fails CLOSED — `request_is_loopback` returns `false` (→
enforce auth/rate-limit); treating it as loopback would fail-OPEN the security
layer if the router were ever served bare. Every `serve_*` entrypoint wires
`into_make_service_with_connect_info`, so it's never `None` at runtime.
Middleware tests pass an explicit `ConnectInfo` (the `req_with` helper).

**Canary (v0.44 F1):** `ci/canaries/02-connectinfo-loopback.sh` makes a missing `ConnectInfo` read as loopback and `request_is_loopback_no_connect_info_fails_closed` must then FAIL.

### 4. `auth_bearer` is the ONE admission + attribution gate (except terminal tier, KT)

`auth_bearer`, `rate_limit`, `outbound_scrub` skip only when the *genuine* client
is loopback.

- **Loopback means this machine, and only the socket can say so**
  (`middleware::is_loopback_origin`). The immediate TCP peer must ITSELF be
  loopback (an IPv4-mapped `::ffff:127.0.0.1` counts; addresses are
  canonicalised once), and every `X-Forwarded-For` entry must be a readable
  loopback address. A `[server] trusted_proxies` entry on another address
  never grants the bypass, whatever chain it forwards: the `127.0.0.1` it
  forwards is its own loopback. It needs a token like any other peer.
- The forwarded chain **fails closed** (`middleware::xff_real_client`). Every
  `X-Forwarded-For` line is read, the last line first and each line
  right-to-left, so a forged leftmost `127.0.0.1` can't fake a loopback origin
  (a real proxy appends the true client on the right, possibly on a line of its
  own). A line that is not text, an empty line, or an entry that is not an
  address (`unknown`, garbage) makes the client UNKNOWN, never "nobody": the
  request is not loopback, and the budgets key on the peer. `ip:port` and
  `[v6]:port` entries are read with the port dropped.
- `trusted_proxies` is empty by default. A listed proxy is trusted for two
  things only: naming the client address (rate-limit keys, the scrub origin) and
  naming the user (the identity header, below). A same-host proxy connects from
  loopback and works without being listed, as long as it forwards a chain the
  daemon can read.
- **An artifact page is never an accepted `Origin` for a state-changing
  request** (`origin_allowlist`). An Origin under `artifact_host_suffix` is
  refused before any allow rule is read, `Origin == Host` and
  `KB_DEV_ORIGIN_ANY` included. Artifact pages are untrusted content and a
  "simple" cross-origin POST needs no preflight, so this check is what keeps a
  script in an artifact from writing to `/api` as the operator. The injected
  runtime talks to the parent through `postMessage` only.
- **Fail-closed on a token-less public bind.** When NO token is configured the
  bypass is the *only* thing standing between the network and `DELETE /api/kb`,
  so `serve_with_paths` refuses to start on a non-loopback `local_addr` (incl.
  `0.0.0.0`) unless `KB_ALLOW_NO_AUTH=1` is set (the "an upstream proxy is the
  gate" opt-out). `auth_bearer` enforces the same rule at request time:
  no-token + non-loopback genuine client → `401`, not a silent bypass. The
  decision lives in two pure helpers next to the rule —
  `middleware::refuse_public_bind_without_auth` (startup) and
  `middleware::allow_no_auth` (the env knob) — so both sites agree. Loopback
  binds and any configured-token deployment are unaffected.

#### Identity resolution (v0.34, kb-users/1)

*(Slot history: #2 held kb-tui's "dirty snapshot excludes animation counters"
until v0.24 removed that crate with its only test pins; the slot stayed open
until v0.34 filled it. Do not renumber.)*

kb resolves **who** a request is, never **whether** it may enter. Authentication
stays at the edge (Authelia forward-auth) or in possession of a bearer token;
kb owns no passwords, sessions, roles, or ACLs. Design:
[research/kb-users-identity-design-2026-08.html](research/kb-users-identity-design-2026-08.html).

**One resolution point.** `auth_bearer` (`kb-server/src/middleware.rs`) decides
admission, then computes an `Identity { user, source }` and inserts it into
request extensions. Handlers take `Extension<Identity>`; **no route may read an
identity header itself** — one home for the rule, so the trusted-hop gate can
never be bypassed by a handler that "just needs the username".

**The ladder** (first match wins; TOKEN BEATS HEADER — explicit beats ambient):

1. **Registry token** — a `<config>/tokens` entry matched, presented either as
   the `Authorization` bearer or as `X-Kb-Token`. The second carrier exists
   because the production edge (traefik `kb-inject-bearer`) OVERWRITES
   `Authorization` with the shared daemon token, so an edge-lane agent has
   nowhere else to put its own credential. Entries are `<user>:sha256:<hex>`
   (preferred) or `<user>:<plaintext>`; parsing is
   `kb_core::identity::parse_tokens_file` — the CLI (`kb token issue|revoke`)
   uses the SAME parser so its notion of a live line can't drift from the
   daemon's.
2. **Trusted identity header** — the configured header (default `Remote-User`)
   is read ONLY when the immediate peer passes the same trusted-hop gate as XFF
   (`peer.is_loopback() || trusted_proxies.contains(peer)`, #4). An untrusted
   peer's header is never read — fail-closed. Belt-and-braces at the edge:
   traefik's forwardAuth DELETES the client's value of every
   `authResponseHeaders`-listed header before copying Authelia's, so the
   configured header MUST be listed there (`docs/self-host.md`).
3. **Legacy shared token** → the configured `[identity].operator`.
4. **No credentials** → operator, with the source telling the two cases apart:
   `Loopback` for a genuine loopback client, `Unauthenticated` for a client on
   another address that only `KB_ALLOW_NO_AUTH=1` admitted. Admission to `/api`
   is the same for both (the override's documented posture). The terminal tier
   and the dispatch operator actions always refuse `Unauthenticated`, whatever
   `refuse_token_callers` says: nobody vouched for that caller, and a browser
   that came through the proxy carries the identity header.

Every resolved username passes `normalize_username` (trim + lowercase-fold +
validate `^[a-z0-9._@-]{1,64}$`); config `operator`/`users[].name` must already
be lowercase (hard config issue otherwise). History is append-only, so a case
fork would be a permanent ledger split.

**Attribution never gates.** The admission/401 surface is byte-identical to
pre-v0.34 for every case that existed before, and identity resolution runs on
EVERY admitted request — including loopback ones, which must still inspect the
token/header or a loopback agent with its own token would silently attribute as
the operator. A non-empty token registry counts as auth for the fail-closed
public-bind guard but must NEVER tighten `KB_ALLOW_NO_AUTH=1`: adding a registry
to an Authelia-gated deploy must not 401 browser users who carry only
`Remote-User` (unit-pinned).

**The identity-gated verbs.** Comment/reply **body edit + delete** and the
comment **meta** verbs (tags, private flag) are owner-only — 403
`urn:kb:errors:not-owner` on every path (the PATCH `…/meta` route answers the
same URN the batch `set_meta` does; one test pins both), with a row whose
`user` is absent (pre-v0.34 file) owned by the configured operator. Enforced on
the direct routes AND inside the batch `apply` path (gating each owner-gated op
before `apply_ops`, preserving its all-or-nothing semantics) through ONE
exhaustive match, `batch_gate_target` — no wildcard arm, so a new `BatchOp`
variant does not compile until its policy is declared — and held to its
single-route twin by the matrix test
`batch_and_single_route_twins_agree_across_the_privacy_matrix`; the SPA mirrors it via
the pure `canEditComment(comment, me, operator)`, which takes the operator name
from `/api/identity` rather than hardcoding a default. Resolve, reply, attach,
and reanchor stay open to every user (except on a private note, where every
single-row mutation needs the operator's explicit intent, #6) — that is the collaboration surface, and
the agent triage loop resolves the human's comments by design.

**Storage keys the username string.** No users table, no numeric ids: Authelia
is the identity store and kb is an attribution ledger across ~20 per-kb sqlite
DBs. V0034 adds `history.user` (default `''`), rebuilds
`idx_history_artifact_open` per-user, and adds `list_entry_user_state`
(per-user list read overrides; `list_entries.read_override` is FROZEN — never
written again, and the reading rollup's override overlay reads the new table).
`''` rows are rewritten to the operator by `identity_backfill`, gated by an
`identity_backfill_done` marker so an override the user has since CLEARED is
never resurrected on the next boot. Accepted tradeoff: a rename shows old rows
under the old name until a future `kb users rename` backfill; never data loss.

**Out of scope, recorded:** kb-code-server (it reuses `auth_bearer`, so an
`Identity` rides along, but no kbc route consumes it), and everything listed as
shared-forever in the non-goal — memory, sessions, pins, saved queries, purge,
config, `DELETE /api/kb`. Every identity is a full co-operator.

**Canary (v0.44 F1):** `ci/canaries/01-host-guard-capture.sh` deletes the `/capture` `host_guard` `route_layer` and `rebound_host_refused_on_capture_through_real_router` must then FAIL (see docs/invariant-test-map.md "Canaries").

*KT amendment (2026-11): terminal routes and the in-handler gate.* The
loopback bypass does NOT apply to `/api/terms/*`, because agents run on
loopback. The gate lives IN THE HANDLER, not in middleware:
`origin_allowlist` (middleware.rs, `is_state_changing`) only polices
POST/PUT/PATCH/DELETE and passes an absent Origin, and a WebSocket
upgrade is a GET, so it gets no Origin check from middleware. The
terminal routes therefore (a) 404 bodiless when `[terminal] enabled` is
false, (b) require an `Origin` equal to the configured parent origin,
or an http(s) origin whose scheme and Host are exactly equal to the
request Host (a same-host Origin), and on every mutation (POST) and the
WebSocket upgrade an absent Origin FAILS CLOSED; an artifact origin (refused by the shared Origin check too) and the
KB_DEV_ORIGIN_ANY bypass are deliberately NOT accepted on this tier:
an Origin on an artifact subdomain fails unless the request Host is
that same subdomain (the Host-equality is the only admission, exactly
as the parent-Origin equality is); (c) require an SPA-only intent header on
every POST and every REST GET (list, read, history, grid, media; the WS upgrade, also a GET, uses Origin plus the ticket instead) (precedent: the `X-Kb-Visibility` marker in
routes/comments.rs, an intent marker, not an authorization; header name
`X-Kb-Intent: terminal`, fixed in T11), (d) mint a single-use ticket of
about 30 s for the WS upgrade (binding details fixed in T11) and
re-check Origin there. This is a convention gate for a single-machine,
light-security setup: the headers are forgeable by a non-browser local
client; the ruling is that agents and the CLI never call these routes,
and no kb-cli verb exists. The ONE exception to
fail-closed-on-absent-Origin is the GET gate (`gate_read`, shared by the
list, read, history, grid and media GETs): a same-origin `fetch()` GET
carries no `Origin`, so a GET is admitted on `X-Kb-Intent: terminal`
(required), an Origin that is exact when present, a `Sec-Fetch-Site` of
`same-origin` or `none` when present, and a non-token caller. It loosens
nothing: a cross-site page cannot set the intent header without a CORS
preflight (the CORS layer allows no request headers and only GET), a
present Origin is still exact, and the browser sets `Sec-Fetch-Site`
(scripts cannot); mutations and the WS upgrade keep the strict rule.
Bearer/registry-token callers are refused
by default, as decided in T11: `refuse_token_callers` (default `true`)
refuses Token/Legacy identities with a token-refused problem body, so
a script or agent holding a registry secret never reaches the
terminal tier; setting it to `false` is the operator escape hatch for
a deployed reverse proxy that injects the shared token into every
request. Everything else about #4 (identity ladder, fail-closed
public bind) is unchanged.

*BPH-B2 amendment (2026-12): the client error beacon is NOT a tier.*
`POST`/`GET /api/client-errors` is an ordinary `auth_bearer` /api route
(loopback bypass, token ladder, byte-identical 401s to its neighbours; a twin
test compares it with `/api/identity`), the POST in its own rate-limited
sub-router with a 4 KiB body cap. The ring (200 posts) lives in daemon state
and is memory-only (#13: rebuilt empty on restart, never indexed, one tracing
line per post). Free text is scrubbed through the sessions secrets floor, and
the `spa.error` event carries `{fingerprint, kind, label, build_sha, count}`
only, on a new fingerprint or a count step (#24), never message or stack.

*KBT2 amendment (2026-11): the terminal tier grew routes, not a posture.* Every
kbt2 route is a terminal-tier route like the rest: gate in the handler, no
loopback bypass, token callers refused, no CLI verb (a recorded parity
exemption), absent from the public-mirror allowlist. GETs use `gate_read`
(`/ls`, `/file`, `/kept/{artifact_id}`, `GET /api/terms/commands`,
`GET /api/term-prompts`, `GET /api/term-prompts/{project}`, `GET /api/term-launches`,
`GET /api/term-push`, `GET /api/term-rules`, `GET /api/term-starts`); mutations use
`gate` (`/files`, `/files/keep`, `DELETE /api/terms/{id}/files/{name}`, `PUT`/`DELETE /api/terms/commands`,
`PUT`/`DELETE /api/terms/{id}/go-on`, `PUT /api/terms/{id}/look`, the POST,
PATCH and DELETE of the prompt queue and of the saved launches, `POST
/api/term-pulls/merge`, the POSTs and the
DELETE of the push devices, the PUT of their quiet hours, the PUT of the rules for
new sessions, `POST /api/term-folders`). The static path
`/terms/commands` cannot be read as a terminal id: the router prefers a static
path, and the one bare `/terms/{id}` route is the label and pin PATCH below.
Files: an upload is a raw body
(`Content-Length` required, 32 MiB, relayed to the runner in chunks of at most
8 MiB), Keep takes a 4 KiB JSON body; downloads of session-directory files stay
behind `gate_read`, are never persisted by the daemon, and are always
`application/octet-stream` + `attachment` + `nosniff` + `no-store`; the sender's
mime is never a served `Content-Type`. The runner enforces containment in the
kernel (`openat2` beneath the recorded launch directory or the session `up/`
area, no symlink ever followed) and refuses where `openat2` is unavailable.
Keep-from-cwd copies a file into the files corpus (#18) only on the operator's
explicit action. Launch is additionally bounded by `[terminal] max_terms`,
enforced under ONE daemon-side launch lock (429 `urn:kb:errors:terminal-cap`,
a runner error on the pre-count fails closed), with one audit line per attempt
that never carries prompt text or the full cwd. **No start makes a second copy of a
session that runs (SAFE-GOON, 2026-12):** every start with the id of a session, be it
`POST /api/terms`, the resume of a terminal that ended or a dispatch `resume`, first
passes `terminal::holders::second_copy`, which asks the runner anew. One that is held is
409 `urn:kb:errors:session-running` (`already_open` on the resume route, `target-live` in
dispatch) and nothing is launched. Only `second_copy: true` in the body of `POST
/api/terms` passes it, which a page sends for the operator's own "Go on here anyway" (or
his yes to Restart a terminal that does not answer), and it widens nothing else: gate, cap
and lock stay. A start with `way_from` opens a copy that kb makes for it, so it is never
asked whether its conversation runs: it takes no copy that a program outside has
(`held_outside`), and of two starts of one copy the second is refused (`just_started`).
`return` opens a session that was there before and is refused while another program has
it (`held_by_another`). The check stops no program. The list of holders goes from the runner to
the server and no further: a page gets the place, never a pid or a file name, and
neither a log nor an event names a holder. A launch's `renderer` is a
closed enum (`classic`|`fullscreen`) validated at the route AND again at the
runner (Claude and omp only, never with a handoff into Claude), never a free-form
env or setting: the profile owns `CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN`,
`CLAUDE_CODE_NO_FLICKER` and the omp overlay. The look (`light`|`dark`) is the same
kind of closed enum, and what it adds to a launch (a theme setting for that one
session) comes from the profile. One text goes with a launch: the
operator's own standing rules (2026-12, `terminal::rules`), which the daemon takes
from its store, never from the launch request. The runner writes them to a file
that only its user can read and names that file to the tool's option for its system
prompt (Claude and omp only): the text is no part of a command line, an
environment, a log line or an event. Prompt text and catalogue text
are never logged, evented or indexed; `term.prompts` (`{project, rev}`) and
`term.commands` (`{rev}`) carry no text. The server never sends a queued prompt
to a terminal, with one exception, *Send when done* (2026-12, and the first prompt
of a timed launch, below): a message the
operator wrote AND marked for it goes once, at the end of a turn, into the same
terminal and the same verified session it was marked for. Nothing else is ever
sent by itself: no text the daemon made, no unmarked item, no second try, nothing
while the session asks something or somebody just typed, and nothing into a line
that may hold another text. For the last the relay sorts each browser `input`
frame into "nothing that prints, one character, more, an Enter" and drops it: the
daemon keeps one word per terminal, in memory (`terminal::operator_input`), never
the keys. Dispatch and this sender never write into one terminal at the same time:
each says that it is on its way before it looks for the other
(`TargetFacts::operator_sending`, `DeliveryService::has_text_in`). The mark is set only
through the gated routes of the queue, so no token caller, hook or agent can
set it (`terminal::when_done`).

*Timed launches (2026-12).* The daemon starts a terminal by itself in one case: a
saved launch to which the operator gave a timer, through the gated routes of that
list. It is the launch of `POST /api/terms` (`routes::terms::launch_by_timer`: its
checks, `max_terms`, the launch lock and one audit line, whose identity is `timer`),
and the only thing typed into the new terminal is the first prompt he saved with it,
once, under the rules above: a verified session, nothing while it asks something or
somebody typed. The due time is on disk as taken before anything starts, so no
restart starts it twice, and a time long past is reported, not made up for
(`terminal::timers`). No token caller, hook or agent can set a timer.

*Go on by itself (2026-12).* The one text the daemon types that the operator did not
write is the constant `terminal::go_on::TEXT` ("Continue where you stopped."), into a
terminal where he turned that on (`PUT /api/terms/{id}/go-on`, `gate`) and only after a
`turn_end` beat whose `detail.failed` names a limit or a failure of the service. The rules
above hold: the same terminal and the same verified session, nothing while it asks
something, nothing into a line that may hold another text (`terminal::say`, shared with
the timed launches). It is on disk as said before the first byte goes, the tries are
counted and end, and any beat that begins a turn ends the wait. A hook can say that a turn
failed; it can neither turn the switch on nor choose the text.

*KEEPPLANS addendum (2026-12-30): keep without a terminal.* `POST /api/terms/files/keep`
(`terminal/keep_left.rs`, `gate`) names a session, which may have ended, and one path. The
path must be on the list read again from that session's capture (`routes/session_left.rs`)
and the folder is the capture's: neither comes from the caller, and a path that is not
listed never dials the runner. The runner op `fs_doc` resolves the folder as a browse root
and opens beneath it (containment and hard denies as `fs_get`), one Markdown or HTML file,
whole. The secrets scrub REFUSES here instead of redacting (422, nothing written), because
the document is stored as itself. Nothing is read before a press.

*KBT2 addendum (2026-11-30): later routes, same gate.* `GET /api/terms/files/kept`
(the kept-files list) and `GET /api/terms/{id}/diff?path=` (a per-file diff of the
launch directory against HEAD, runner op `fs_diff`) are `gate_read` routes like
`/ls` and `/file`, with `Cache-Control: no-store` and nothing persisted. Terminal
file listing and download accept an operator allow-list of extra roots
(`[terminal.files] browse_roots`, empty by default, at most 8, validated
lexically at load, `realpath`ed by the runner; Keep and the diff stay on the
launch directory), and listing, download, Keep-from-cwd and the diff apply a
fixed runner-side hard deny list (any basename starting or ending `.env`, any
`.env` path component, `*.pem`, `*.key`, `id_*` private keys under a `.ssh`
component, an `objects` component anywhere below a `.git` component) on every
root except the upload area, as a typed `denied` 403 before the file is opened
or git is run; the browser sees an extra root only as an index and a basename
label. The denies are judged on the path below the root, so the runner refuses
at open (typed `denied`) a browse root whose real path, after `realpath`, has a
`.ssh` or `.git` component. Runner and daemon deploy separately: an old runner
answers a browse request 501 `runner-too-old` and the diff op as a 200
`runner-too-old` state. A browse request is mapped only when it sent extra roots
and the runner's `bad-request` is one of the old runner's two messages (the
unknown field `browse_roots`, or the pre-browse-root "root must be `cwd` or `up`"
wording); the diff op is mapped only on the unknown-variant message for
`fs_diff` and, for a request that named a `base`, on the unknown-field message for
`base`; every other `bad-request` stays 400. The diff runs git from a fixed
argv with a cleared environment, one 10 s deadline for the whole request and a
256 KiB cap; a `filter.<name>.clean` command in the repository's own
`.git/config` still runs, which git cannot disable. `GET /api/terms/{id}/changes`
(runner op `fs_changes`) lists the changed files of the launch directory under the
same gate, git rules, deadline and deny list, and names no denied file: it only counts
them. The `base` of both is one of two words (`head`, `branch`), never a revision from
the request.

*Amendment (2026-12-31): Changes can read another copy.* Both routes read the launch
directory, or a copy (linked `git worktree`) of the same repository, the main folder
included. The request carries the copy's id (`&copy=`), never a path. The runner
(`kb-term` `runner/copies.rs`) resolves it at each request in git's own list for the
launch directory, and then asks the folder itself: its shared git folder must be the
same one, so a list that was written to opens no other repository. The deny list, the
fixed argv, the cleared environment and the deadline are those of the launch directory
(finding the copy has a deadline of its own, within the relay's 30 s).
`GET /api/terms/{id}/copies` (op `fs_copies`) lists them behind `gate_read`, ordered by
last commit; the folders are in the answer, as `place.root` is on a list row, and in no
log line. Read only: nothing here makes, moves or removes a copy. No surface says which
copy a session worked in, and a check that fails reads as not known, never as nothing. An
older runner is answered 200 `runner-too-old`. The guest Host has none of it.

*KBT2 addendum (2027-01-01): what the browser asks for by itself.* The manifest and the
icons of a group or project as an app (`GET /api/windows/{kind}/{key}/{file}`,
`terminal/window_app.rs`) are fetched by the browser, not by the page, so they cannot carry
`X-Kb-Intent`. Their gate is `gate_browser_read` (pure core `browser_read_verdict`): `gate_read`
without the intent, and with `Sec-Fetch-Site` REQUIRED (`same-origin` or `none`) in its place.
It is for these files only. They say the name of a group or project and nothing else of the
tier, and ask no runner. The shell of `/w/{g|p}/{key}/…` links that manifest as a pure function
of its path: no lookup, so the first HTML never says whether a group is there.

*KBT2 addendum (2026-12-04): one navigation gate, one more read.* The Web Share
Target POST for files the kb cannot index (`POST /capture`, handed to
`terminal::share_file`) is the ONE terminal-tier mutation that does not need
`X-Kb-Intent`, because a form navigation cannot carry a custom header. Its gate
is `gate_navigation` (pure core `navigation_verdict`): the tier enabled, then an
exact PRESENT `Origin` (`check_origin`, the same rule as `gate`: no
artifact origin, no `KB_DEV_ORIGIN_ANY`, an absent `Origin` fails closed),
then the caller class (token and legacy callers refused per
`[terminal] refuse_token_callers`). The loopback bypass does not apply. What keeps
a cross-site form out is the `Origin` step: a browser sends `Origin` on every
cross-site form POST. Every outcome of a request that reaches the file handler,
refusal included (a malformed or over-cap body is still answered as problem+json
before it, and a text-only share keeps its own redirect), is a `303` to the SPA's
`/send-file` page (a navigation has to land somewhere, so a disabled tier
redirects instead of answering a bodiless 404); a refusal carries one closed
reason code, `not-admitted` covering a disabled tier, a missing or foreign
`Origin` and a token caller alike, so the redirect never names the tier, and it
writes nothing; only artifact ids and codes ever ride the URL.
`GET /api/terms/{id}/ls?recent=1` (runner op `fs_recent`: the files written in
the launch directory since the terminal started) is one more `gate_read` read
with `Cache-Control: no-store`, nothing persisted and no CLI verb; it takes no
`path` and no root other than `cwd`, and a runner that predates the op answers
501 `runner-too-old`.

*TAILCORE addendum (2026-12-11): one more `gate_read` read.* `GET
/api/terms/{id}/conversation/tail` (the Conversation view's live tail, runner op
`fs_tail`) is one more `gate_read` route: the handler's first statement, tier
enabled, intent header, exact-if-present `Origin`, `Sec-Fetch-Site`, token
callers refused, no loopback bypass, no CLI verb, `Cache-Control: no-store`, and
a refused or malformed request never dials the runner. Its session comes only
from the live registry's verified binding (#11), never from the client. The
posture it carries, and exactly in what sense, is written in #11.

*AGENTS addendum (2026-12-29): two more `gate_read` reads.* `GET
/api/terms/{id}/agents` (what each agent of the bound session does; runner op
`fs_agents`) and `GET /api/terms/{id}/agents/{agent}/tail` (the turns of one of
them; `fs_tail` with a `side`) have the same first statement, no CLI verb and
`Cache-Control: no-store`, and a refused or malformed request never dials the
runner. The second is the one read near the tail that takes a name from the
client. The pair of run and agent must be in the runner's own listing for this
terminal's verified session, at most 2 s old: any other pair is 404 and no file is
read for it. `conv_tail::bound_tail`, which the guest tier shares, takes no such name
and must never get one: agents are not part of what a guest may read. The rest of
the posture is in #11.

*AGENTDATA addendum (2026-12-30): three more `gate_read` reads that take an agent's
name.* `GET /api/terms/{id}/agents/{agent}/about`, `/asked` and `/steps`
(`terminal::agents_about`) have the same first statement, and the way from the name to a
file is the tail's own, one function for all four: `agents_read::named_agent` (the ids, the
verified binding, the pair in the listing). A new route for one agent goes through it and
checks nothing by itself. No CLI verb, `Cache-Control: no-store`, and neither the guest
nor the reader Host has a way to them.

*PERMCARD addendum (2026-12-30): two act reads say more to the operator.* A waiting
permission request on `GET /api/dispatch` and `GET /api/dispatch/{id}` carries the
session's `cwd`, the whole scrubbed argument (`shown_text`) and `shown_cut` only when the
read passes `gate_read`, the rule the `cwd` of a waiting `start` has. The daemon holds the
text in memory, never in the ledger, a log, an event or a push; every other caller gets
the capped line it got before. Who may answer is unchanged, and an answer still names the
tool and the hash of what was shown.

*OPENIT addendum (2026-12-30): one ordinary read with a gated part.* `POST
/api/lookup` says what a pasted text is and rides `auth_bearer` like the other
searches, but whether a terminal is open only the runner knows. So for a terminal
link the handler asks `gate_read` before it dials the runner or reads what the
terminal tier remembers. A refusal refuses that part only: the caller gets the
captured conversations, which it can list anyway, and `not_asked:
["terminals"]`, the same whether the tier is off or closed to it.

*Plan limits addendum (2026-12-25): one more `gate_read` read.* `GET
/api/usage-limits` (how much of each plan signed in on the host is used; runner op
`usage_limits`) is one more `gate_read` route with the same first statement, no
CLI verb and `Cache-Control: no-store`. The runner runs one fixed command (`omp
usage --json --redact`, no shell, no argument from the request, at most once in 5
minutes, bounded in time and output) and passes on figures only: account names
(but for a mask where a provider has several), organisations and provider error
texts are dropped before its socket. The second source, the two windows of Claude
Code's plan on the `status` beat, arrives through the beat's own posture and is
answered here alone, never on `live-status`. Both are in memory only, never
logged or evented, and SURFACED, NEVER SCORED: nothing ranks or picks an agent by
them. Every expected failure, an older runner included, is a 200 with a closed
`reason`. `GET /api/usage-by-session` (whose tokens the last hours were) is one more
`gate_read` route beside it; it dials no runner, and what it reads is written in #11.

*EXEC addendum (2026-12-22): one more mutation, and the first free-form input.*
`POST /api/terms/{id}/exec` (runner op `exec`) runs ONE command line on the
terminal's host, in the terminal's launch working directory, outside the
harness, and returns its output. It is the same tier as every terminal
mutation: the gate is the handler's first statement (operator intent, exact
`Origin`, token callers refused, no loopback bypass), there is no CLI verb, the
answer is `Cache-Control: no-store`, and a refused or malformed request never
dials the runner. What is new is the input: every other runner request carries
a closed enum or a contained path, this one carries a command. So it has its
own switch, `[terminal] exec` (default off): off answers a typed 404 after the
gate, and `GET /api/identity` reports `terminal.exec: false`. The switch is
only worth what protects it, so `PUT /api/config` refuses any change to the
`[terminal]` section (403 `terminal-config-locked`, nothing persisted) from a
caller the tier's own caller rule would refuse, judged against the LIVE
config: a token caller can flip neither `exec` nor `refuse_token_callers`.
The shell is a closed enum (`sh`, `bash`, `zsh`) and the command one line of
at most 2000 bytes with no control, direction or invisible character but tab
(one list, kept identical at the route, at the runner and in the web app, so
the confirm line shows exactly what runs). The runner adds limits, not
authorization: an environment rebuilt from the pane allow-list (zsh starts
with `-f`; it still reads the system-wide `/etc/zshenv`), a deadline (30 s by
default, 120 s at most), a 256 KiB output cap, two commands at once, and a
kill of the whole process group at the deadline or when the request goes
away. A process the runner's user cannot signal is out of that kill's reach
and keeps its slot until it exits. In the web app one gesture never arms and
confirms: key repeat is ignored and a confirm sooner than 500 ms after the arm
does nothing. The command text and its output are operator content of the
same tier as PTY bytes: never logged, never on an event, never persisted,
never indexed. A runner that predates the op is a 200 `runner-too-old`.

*RUNS amendment (2026-12-31): the commands of an answer in a small terminal.* The same
switch, `[terminal] exec`, opens the routes below `/api/terms/{id}/runs` (runner ops
`run_*`, contract in [kb-term.md](kb-term.md#running-the-commands-of-an-answer)). They
replace `exec` for the page; that route and op stay on the wire until no page asks for
them. The rules are those of EXEC: `gate` first on every mutation and on the
lookup of names (words of an answer, so in a body and never in an address), `gate_read` on the
list and the text, exact `Origin`, token callers refused, no loopback
bypass, `no-store`, no CLI verb, and a refused request never dials the runner. What
changes: a run has a terminal, so the person can answer it, and no time limit. What was
confirmed is what runs: the daemon passes the texts on as they came, a go on names them
again, and the runner refuses others. The run lives behind a second runner in a run dir of
its own, so no list, search, capture, pause, restore or index of terminals can meet it; a
new surface over runs must go through `run_*` and never through the first runner. The
agent is told nothing and nothing is put into its environment. A command, its output and
what is typed reach no log, event, index or error (`Hidden`; canary:
`crates/kb-server/tests/terms_runs.rs`); whether a password is asked is read from the
settings of the terminal line, never from the text. The one way to the agent is the
person's own message, with a text the daemon has scrubbed.

*BROWSER addendum (2026-12-31): the browser of an agent, watched and taken over.* The
contract is in [kb-term.md](kb-term.md#the-shared-browser), the runner's part in
`crates/kb-term/src/runner/browser/`, the routes in
`crates/kb-server/src/terminal/browser_routes.rs` and `browser_ws.rs`. The agent's door is a
loopback port with a secret for each terminal in the path; a request with an `Origin`, of
another user or without a known secret gets an empty 404, and nothing of the agent reaches
the browser through it while the person drives (`tests/runner_browser.rs`).
Its rules: `gate` is the first statement of take, give, input, keep, forget and the
ticket, `gate_read` of the status, and the pictures ride a WebSocket with a one-use
ticket that opens nothing else; loopback does not bypass, token callers are refused, every
answer is `no-store`, the socket closes 1012 on a restart, and a refused request never
dials the runner. It has two switches, both off by default (`[terminal] browser`, and the
runner's own). Only the person ends his hold: no time limit, closed view or agent does.
Pictures, addresses and typed text reach no log, event, index, capture or error; the types
that carry them format as `Hidden` (canaries: `crates/kb-term/tests/runner_browser_canary.rs`,
`crates/kb-server/tests/terms_browser.rs`). The page keeps the hold in memory only, and
closing its view gives nothing back. A policy pause passes over a terminal whose browser is
watched or held.

*ROAM addendum (2026-12-23): a terminal's label and pin.* `PATCH
/api/terms/{id}` (runner op `set_meta`) writes the label and the pin of one
terminal. It is a terminal mutation like the others: `gate` is the handler's
first statement, no loopback bypass, token callers and guests refused, and a
refused or malformed request never dials the runner. The daemon still persists
nothing about terminals: both values are user options of the terminal's own
tmux holder (`@kb_label`, `@kb_pinned`), beside the harness and the directory
the runner already records there, and they end with it. The label is free text
and is treated as such: cleaned and cut at 40 characters by the runner, passed
to tmux as one argument, read back as the value of a variable that tmux does
not expand, never logged and never on an event. The write is announced with the
existing `term.state` event, and so is another session being bound to a
terminal (a verified binding only, never per beat), because a row names its
session and a program title belongs to one. The terminals list carries `label`, `pinned` and
`title` (the program's own terminal title, cleaned the same way, at most 120
characters); the three keys are ABSENT when they are not known (an older
runner, a stale row), and `null` or `false` when they are known and unset. A
runner that predates the op is a 409 `terminal-runner-too-old`. The host verb is
`kb-term label <id> <text>`; the `kb` CLI has none (the tier's recorded parity
exemption).

*SEARCH addendum (2026-12-23): one text in every terminal.* `POST
/api/terms/search` (runner op `search`) is a read of terminal text sent as a POST,
because the text is content: it is in the body only. `gate` is the handler's first
statement (the Origin must be present, which the GETs do not ask), there is no
loopback bypass, token callers and guests are refused, and a refused or malformed
request never dials the runner. The text and the lines found are operator content of
the same tier as PTY bytes: never logged, never on an event, never persisted, and a
refusal never repeats them. One search runs per daemon at a time (a second is a 409
`terminal-conflict`); the runner bounds the work (four tmux processes at a time, 2 s
in all, 5000 lines and five hits per terminal), changes nothing in a pane and says how
many terminals it did not search. A runner that predates the op is a 409
`terminal-runner-too-old`. The path is static, so `search` is no terminal id, and the
`kb` CLI has no verb for it (the tier's recorded parity exemption).

*SEARCH addendum (2026-12-26): the same text in the past conversations.* `POST
/api/terms/search/past` is asked with the same body under the same `gate`, as the
handler's first statement, and dials no runner. It reads captures, not terminals, and is
in this tier because of what it is asked from and what it answers: transcript text, on the
operator's own page. The text is content here too: never logged (an index error is logged
without its words, which can repeat the query), never on an event, never in the queries
ring. So the handler never calls `routes::search`. It adds no index: the keyword lane over
the captures (#11) names the conversations, each once by its newest capture and a chain as
one, and the captures are then read through the one interpreter (the ways of one
conversation as one result, grouped after that order, #11), scrubbed first with the
secrets floor. The reading has one deadline of 2 s; what was not read by then is named
and the answer is `partial`. Nothing of it is cached or persisted.

*TALKFIND amendment (2026-12-30): one search, two doors.* The search itself is
`routes::past_text`, shared with `POST /api/sessions/find` (the page Search, `kb search`),
which has the posture of the other session reads: `auth_bearer`, token callers included,
no terminal in its answer. The terminal door keeps its gate and is an adapter over the
same engine; neither may grow a matching rule or an order of its own. Both keep the rule
for the text: the recollect composer, which `sessions/find` asks for its second list
(`about`), is called with `quiet`, so its errors are logged without their words. A
helper's lines are `helper`, never the operator's, and a helper stands under its root.
Its words are not in the file of query vectors either (see LEAKS below).
This is a list on request: the default search and recall stay without transcripts (#11 R0).

*LEAKS amendment (2026-12-31): a message is not written to the disk to save an embed.*
Recall (`routes::memory`), the context pack (`routes::context`) and the search in past
sessions (`recollect_compose`) get whole messages as their query, and a message can hold a
password. They embed through `embed_cache::embed_query_in_memory`: the vector is remembered
until the daemon stops, and the text is never in `<state>/query-embed-cache.json`. Only
`embed_query`, for words typed into a search, may be saved. A new caller that can get a
message uses the first one. The file is version 2; a file of another version is deleted at
the start, because version 1 could hold messages. Pinned by `messages_not_saved.rs` and
`a_file_that_can_hold_messages_is_deleted_once`. The secrets scrub also knows passwords as
people write them (`la password è …`, `the password is …`, `--password …`,
`curl -u user:…`, `?key=…`). It takes only a value that looks like one, so
`the password is wrong` stays, and a password that is a plain word is an accepted miss.

*TELL addendum (2026-12-27): one line from an agent to the operator.* `POST /api/tell`
(`{term, text}`, `terminal::tell`, CLI `kb tell`) is about a terminal and is NOT of the
terminal tier: it rides `auth_bearer` like `POST /api/sessions/beat`, because its caller
is the CLI with the daemon's token, which that tier refuses. It can do one thing: put
one line on the live row of a terminal that has a live session, and send it to the
operator's own registered push devices through `terminal::push::say`. It types nothing,
starts nothing, and answers counts and a time, never a device's name or address. The
text is one line of 1 to 160 characters without control or hidden characters, and one
in which the secrets scrub would change anything is refused whole (422), never sent
redacted. Six an hour for a session and twenty in all (429), the same line of a session
within ten minutes is sent once; the book of that is times and hashes, in memory only.
The text is in no log, no event and no file, and no refusal repeats it. When the
registry does not know the terminal, because the daemon has just started, the runner's
attestation is asked once (`rebind`), as for a dispatch.

*TELL addendum (2027-01-01): memories that wait.* The same route takes `{memories: N}`
(1 to 3, `kb tell --memories N`) from a timed run, which is in no terminal. It carries a
number and no word (`Kind::Tocheck`), goes through `terminal::push::say` like all others,
once an hour, and stands in no row: the Memory page is where the questions are.

*GROUPS addendum (2026-12-30): an agent gives its own terminal a place.*
`/api/groups` (`terminal::groups`) has two lanes, and the ROUTE says who did it, never a
field of a body. `GET /api/groups`, `POST /api/groups/join` and `POST /api/groups/new`
ride `auth_bearer` like `POST /api/tell`: their caller is the CLI with the daemon's
token. They write `by: command` and can do one thing: fill the EMPTY place of the
caller's own terminal. The caller is the session the daemon has verified in the terminal
that was named; a sent session id that is another one, or that nothing confirms, is
refused, and only a verified session makes a group, one in its life. They start, type
and read nothing in a terminal, and the list never asks the runner. `POST /api/groups`,
`POST /api/groups/place` and `PATCH /api/groups/{id}` are terminal-tier routes with
`gate` as their first statement and write `by: you`; so is `group` of `POST /api/terms`.
A place somebody chose, "by project" among them, is changed by the operator alone. A
name is data that later stands in the start text and in the commands of other agents:
letters, digits, spaces and `- & . , / ' + ( )`, one line of at most 40, no leading dash,
nothing the secrets scrub would change. This stops mistakes. It is no wall between
programs on the same machine: a subagent carries the session id of its main agent, and
`Origin` can be sent by any local process. The groups are those of the daemon that has
the terminals.

*ORDER addendum (2026-12-31): the operator's own order.* `POST /api/terms/order` and
`POST /api/terms/order/automatic` (`terminal::order`) are terminal-tier routes with `gate`
as their first statement. They start, type and read nothing in a terminal and ask the
runner nothing. A block of a move is a folder's name or a group's id: a path is refused,
and neither is in a log, an event or a refusal.

*RESTOREBACK addendum (2026-12-31): after a restart a press opens them, never the daemon.*
`GET /api/terms/restart` and `/{id}` are `gate_read`; `POST …/reopen`, `…/go-on` and
`…/done` (`terminal::restart_api`) are `gate`, first statement, no loopback bypass, no CLI
verb. The daemon starts nothing at a boot or a login. One press, whoever sends it, is worked
through in the daemon, one terminal at a time: `opening` is on the disk before the start, so
one that takes the machine down is not started again by itself, and what is in line or open
is passed over. "Go on" is a press of its own (`restart::TEXT`): sent only into an empty
input line, through the same door as every line kb writes, marked as sent before the first
byte, never to one that had finished or was asking. No text and no folder is in a log line
or an event. *The switch:* `PUT …/auto` (`gate`) is off at first and is for the next
restart, never for the round that stands. With it on a page that is visible AND has the
focus asks once (`auto: true`, `restart/ReopenAlone.tsx`); the daemon holds "once"
(`auto_done`), and a round after a start that did not end well waits for a press. "Go on"
has no such way.

*TURNS addendum (2026-12-26): the queue of heavy jobs.* `GET /api/terms/turns` (runner
op `turns`) shows who runs and who waits in the host's queue of `kb-term turn`, and
`POST /api/terms/turns/{id}` (op `turn_act`, body `{"act": "first" | "stop"}`) lets a
waiting job go first or ends one. Same tier, same first statements (`gate_read` for
the list, `gate` for the act), no loopback bypass, token callers and guests refused,
`Cache-Control: no-store`, and a refused or malformed request never dials the runner.
`{id}` is the id of a job, never of a terminal, and the act is one of two words. The
runner kills nothing: it writes the wish into the job's ticket, and the process that
owns the job ends its own command. A row carries a name, the last part of a folder and
a terminal's id, never a command line. The daemon keeps nothing of it, logs no name
and emits no event. A runner that predates the ops is a 409 `terminal-runner-too-old`.
The host verb is `kb-term turn`; the `kb` CLI has none (the tier's recorded parity
exemption).

*FILEDELETE addendum (2026-12-31): what was sent can be deleted.* `DELETE
/api/terms/{id}/files/{name}` (`terminal/file_delete.rs`), first statement `gate`, no CLI
verb. It widens the tier by one act on the host: one file of the terminal's OWN upload
folder is unlinked (runner op `upload_remove`). `{name}` is a stored name the runner gives,
never a path; it is opened beneath the session's directory with the containment of the
reads, must be a regular file, and is unlinked relative to that same folder descriptor.
No other file on the host can be named. Only a running terminal: the files of a paused one
belong to its resume. The runner goes first, then the copy in the files corpus (#18), under
these rules: only below this terminal's id; not while another file of the terminal shares
it, a document of any corpus links to it, a reading list holds it, or it has a comment
file, whose existence is asked and never its contents or count (#6), under the `review_lock`; and what
cannot be looked up is never read as "not needed". Both steps finish when the client goes away. Which of these it was is not answered. No
name in a log line, no event. Pinned by `crates/kb-term/tests/runner_upload.rs`,
`crates/kb-server/tests/terms_gate.rs` and `crates/kb-server/tests/terminal_files.rs`.

*MOVE addendum (2026-12-31): "Move here" ends a program kb did not start.* `GET` and `POST
/api/terms/move/{sid}` (`routes::terms_move`, `terminal::move_in`), the same tier: first
statement `gate_read` or `gate`, no loopback bypass, token callers and guests refused, no
CLI verb, no agent verb. Behind the gate stands `[terminal] move_in`, off by default and
locked for refused caller classes (#13): off is a typed 404
`urn:kb:errors:terminal-move-disabled` and the runner is never asked. It widens the tier by
one act: a program that no terminal of kb holds is asked to end, once, and never killed.
**When anything is unknown, nothing is stopped**: a runner that is down, too old or gives a
code nobody knows is a no. The order is fixed: the live row again (#11), room under
`max_terms`, the stop, and only after `gone: true` the start, through the one launch path
with its own second-copy check and cap. One move per session at a time, and a second press is
the same move. It runs in a task of its own, so a page that closes changes nothing. The body
is the `seen` mark of the look the question was built on; there is no force and nothing moves
by itself. The folder the runner answers goes into the start and nowhere else. One log line
(`kb_server::terminal::move_audit`) has the session, the agent, the user and a closed result
word, and the start writes its own launch line without the folder. Pinned by
`crates/kb-server/tests/terms_move.rs`, both agents.

*READER amendment (2026-12): a second, narrow trust boundary.* With `[reader]
enabled` the daemon also answers `GET /r/{token}/...` on ONE extra Host
(`[reader] hostname`) for a bearer capability that names corpora. This is not
an identity tier and not an ACL: no header is read for identity, there is no
`/api`, and the reader Host answers 403 on `/api`, `/capture` and `/metrics`
(`middleware::host_guard`); every other path on it is the uniform empty 404. It
is read-only except for TWO grants, both off by default, each behind one
predicate:

- **Comments** (`comments_granted`: the token's record, `[reader]
  comment_corpora`, and the corpus in the token's own list). The link reads
  public comments, adds one on the document or on a section, replies to any
  public one, and resolves or reopens its own. "Own" (`reader_comments::Me`) is
  written through this link or by the user it reads as; a row by
  `Author::Claude` is never own. It edits and deletes nothing. The gate runs in
  order grant, `Origin`/`Sec-Fetch-Site`, form content type, the document
  resolving as for a GET, a 64 KiB body, then validation, the caps and one
  per-token hourly budget for comments and replies; the first four refuse with
  the uniform 404. A write is one change to the same review sidecar `kb
  comments` uses, under the same per-kb review lock (#6), with the same events,
  attributed to `<label>.<token-id>@reader`; a comment is also tagged
  `reader-link`. Private notes never reach a reader. Every agent-facing view
  names a link comment AND a link reply as not the operator's and quotes its
  text (`Comment::link_user`, `Reply::link_user`): a reply printed as plain
  `you` would pass for the operator's decision.
- **Reading state** (`reader_tokens::reading_granted`: the user in `[reader]
  reading_users`, that user in the token's `reads_as`, and the corpus's
  `reading_progress`). The link shows and changes ONE user's reading state (#19)
  in the corpora it names. That user is a KEY into the reading state, not an
  identity: nothing is authorised by it, no `Extension<Identity>` is made, and
  the name is on no page. Without the grant nothing about reading is shown or
  recorded, and Next is a plain link. A GET never moves the place, the
  percentage or the mark; only the forms do. A HEAD records nothing.
- **Kept copies** (`GET /r/{token}/keep` and `.../d/{id}/keep`, for a device that
  also works without a network) are no grant: the same gate, budget and
  refusals, and the same text as the pages (`page_html` renders both). They
  record NOTHING, whatever the link may do: no visit, no "seen", nothing in the
  per-link page time. Nothing withheld goes into `rev`, `v` or any other field:
  both names are hashes of the redacted pages, never of the file, or they would
  confirm a guess at what a rule hides. A copy outlives a revocation; the link
  and what the device still wants to send do not.

`Cookie` is read for
a display preference (text size, article view) only. The gate is
`routes::reader::serve` (constant-time
compare over every record, expiry/revocation, per-token and per-IP limits,
uniform empty 404), mounted as the router fallback so any other Host behaves
exactly as before. Memory-scope corpora, session/capture targets (unless
acknowledged) and terminal files are refused at config validation and again per
request. Documents pass `kb_core::reader_html` (kb-prompt strip, redaction,
sanitise) before they leave, and `kb_core::reader_pages::paginate` cuts the
result into pages. A page is a copied piece of that sanitised body: the only
markup added is a list's `start`, heading ids (`r-s<n>`, `r-h<n>`), the
`<thead>` around a repeated header row, and `?p=` / `?h=` links; the route adds
its own comment lines between blocks. Pages, forms and URLs name a section by
number. `Section::live_id` and `live_path` can hold a value the `[outbound]`
rules withhold, so they serve lookups and storage and never go into a page.
Canaries 04 to 10 and 13 cover the boundary and the comments, 15 the operator's
half of the reading grant, 16 the token's, 17 "resolves only its own".
No page can frame the reader unless `[reader]
frame_ancestors` (exact origins, at most 4, empty by default) is set; then only
the listed origins can, in a browser that reads `frame-ancestors`.
`ReaderRuntime::finish` is the one place that applies it, to every answer of the
surface, refusals and `/healthz` included, so the uniform 404 stays uniform:
the policy names the origins and `X-Frame-Options` is dropped. The gate is
unchanged: the token is still the credential, and a framing page holds it (it is
in the frame's address), so the operator lists only a page they control. Off by
default.

*GUEST amendment (2026-12): a third, narrow trust boundary.* With `[guest]
enabled` and a valid `hostname` (`GuestSection`, `validate_guest` in
`kb-core`'s `config.rs`) the daemon reserves ONE Host for agents that are not the
operator's. `[guest]` is not an identity tier and not an ACL. It is off by default,
and a disabled `[guest]` mounts and creates nothing.

- **Divert before routing.** `OriginConfig::boundary_of` is the one place a
  request Host is compared with the reader or guest name. It uses
  `normalize_host_label`: lower-case, port and one trailing dot dropped;
  anything else, an absent Host included, is the operator tier. On a collision
  the reader keeps its Host. `middleware::guest_boundary` is the OUTERMOST
  wrapper in `router::build_router`; a layer inside the router would leak an
  `Allow` header on a 405, so the divert is the sole fallback of an outer
  router. A request on the guest Host goes to `routes::guest::serve` and never
  reaches `next`. The surface is a layer, never a `.route(`. Boot uses
  `OriginConfig::with_guest_config`: a name with a hard `/guest/hostname`
  validation issue (loopback, in `[server] hostnames`, the `parent_origin`
  host) is NOT diverted, so a bad edit cannot lock the operator out of their
  own Host. `host_guard` is a second line of defence: the guest Host gets the
  uniform 404, not the reader's 403, so a guest Host never learns what else the
  daemon serves.
- **Pre-auth answers.** Outside `/g/v1`, `guest_runtime::not_found` answers
  the uniform empty 404. Under `/g/v1`, before a token validates,
  `routes::guest::unauthorized` answers the one 401 (`WWW-Authenticate:
  Bearer`, `no-store`, empty body), byte-identical for a missing, malformed,
  unknown, expired or revoked credential and for an unreadable store. Only a
  well-shaped token that matches nothing live spends the per-client failure
  budget, then `throttled` (429 + `Retry-After`). A third way to build either
  answer is a defect. An operator credential on this Host is remembered once
  (`note_edge_credential`) and answers 401. Only `Authorization` is read for
  the credential; the client address comes from `boundary::client_ip` (the #4
  trusted-hop rule). No identity is minted. `...@guest` and `...@reader` are
  never assignable operator usernames (`identity::username_is_assignable`).
- **After a token validates.** Every refusal is `problem+json`
  (`render::Problem`). Every answer is written to the access log BEFORE it is
  sent; if the row cannot be written the answer is `unavailable` and carries no
  document byte. A call runs to its end in its own task (a hang-up cannot skip
  the row). The floors are the reader's own, called and not copied:
  `boundary::{grant,visible,confine,snapshot,match_token}`,
  `reader::{kb_name_ok,doc_id_ok,resolve_links}`,
  `reader_html::{render_body,redact_text}`. Search uses
  `boundary_search::judge`: a hit is returned only if every term is in the
  analysed text after the corpus `[outbound]` rules, which hides redacted
  values and kb-prompt-only terms.
- **Tokens and ceiling.** Tokens are `kbg_` records of schema
  `kb-guest-token/1`, at most 90 days, `created` not in the future, no comments
  grant, an optional `drop` grant. The store directory (`[guest] tokens_dir`,
  default `<state>/guest-tokens`) must differ from `[reader] tokens_dir`. The
  corpus ceiling is `[guest] corpora` minus `KbConfig::guest_refusal`: the
  reader's floor (memory-scope, `memory*`/`sessions*` names, a `memory*`
  default category, the `[terminal.files]` corpus, the capture destination)
  with NO waiver. A key `unsafe_allow_personal_corpora` under `[guest]` is
  ignored; `[guest] acknowledge_capture_corpora` is its own list. The desk
  corpus (`[server.capture] desk_kb`) is no refusal: `KbConfig::desk_warnings`
  warns at start, in validation and in `kb doctor --hooks` when a reader or
  guest link opens it, and the key is never derived.
  `render::ABSENT` names what the surface does not serve: memory, sessions,
  slate, dispatch, terminal, mcp (a key that may follow sessions is not told
  `sessions` and `terminal`). Validation refuses a hostname that is
  loopback or a wildcard, listed in `[server] hostnames`, equal to the
  `parent_origin` host or the `[reader]` hostname, or under
  `artifact_host_suffix`.
- **Sessions in progress** (GSESS, operator ruling 2026-12-24;
  `routes/guest_sessions.rs`). A key with the `sessions` grant may read the
  conversation of a session while ALL hold, decided again on every call: the
  live registry holds it (never a row built from a landed capture, which cannot
  tell a waiting session from one that just ended) as working, stalled, waiting
  or cold; its `cwd` equals a `[guest] session_roots` entry or lies under it,
  compared by path components on the unredacted row; and the main `cwd` of its
  newest capture, when there is one, lies under a root too, so a `cd` does not
  open another project's session. A store that does not answer hides them all.
  Empty roots (the default) = the two verbs do not exist.
  Anything else, a finished session included, is the one `not-found`. It is
  read only: no terminal byte is written, nothing is approved or started, and
  no terminal id leaves. There is no second path to the data: the rows are
  `sessions::live_rows` (then ALWAYS `redact_for_non_loopback`), the text is
  `sessions::captured_view` plus `conv_tail::bound_tail` (the registry's
  VERIFIED binding only), walked by one more presenter,
  `kb_core::guest::session_text`, that adds no interpretation. Each finished
  block passes the secrets, paths AND entropy scrub before it is cut to size.
  The memory floor holds for what kb put into a session: `MemoryInjection`,
  `SystemReminder` and thinking are never shown, a call to a kb tool (by name,
  whatever its case: omp prints `Kb_recall`) shows neither input nor output,
  and the result of any other call that asked kb, or whose input is not whole
  in the interpreted transcript, is replaced by a fixed line (a best effort on
  the call's name and text, and said so). No text of a session can start a line
  the way a block header does. Whatever else a session printed is operator
  content that leaves the machine.
- **Operator side** (`routes/guest_api.rs`: `/api/guest`, `/log`, `/pause`,
  `/resume`, `/drops*`). These ride `auth_bearer` and `host_guard` and are
  unreachable on the guest or reader Host. PAUSE and REJECT narrow and need only
  `narrowing_origin`: no `Origin` (the CLI), or one that passes `check_origin`.
  RESUME, PROMOTE and RESTORE widen and go through `guest_gate`
  (`routes/guest_gate.rs`): `[guest]` mounted, exact `Origin`, `X-Kb-Intent:
  guest`, then a caller class that is not a registry or legacy token while
  `[guest] refuse_token_callers` (default true) is set. It is built on
  `terminal::gate`'s tier-neutral verdicts with its own URNs, works with
  `[terminal]` off, and loopback does NOT bypass it. Guest-authored text (the
  access row's `q`, a drop's title, note, tags and body) is returned only when
  `guest_reads_text` passes; otherwise the row carries `q_len` or ids and sizes.
  `GET /api/identity` reports `guest {enabled, admitted}`.
- **Honest scope.** The gate stops cross-site requests and accidents; it does
  not stop a local process that forges both headers. Whatever a guest read has
  left the machine: pause and revoke stop new calls and recall nothing.
- **Canaries:** 11 (the guest Host reaches nothing), 12 (a guest cannot reach
  memory), 14 (guest search answers only from readable text), 15 (a guest
  cannot read a session outside the roots). Tests:
  `tests/guest_boundary.rs`, `tests/guest_surface.rs`, `tests/guest_api.rs`,
  `tests/guest_sessions.rs`, each
  carrying `// invariant:4` markers.

**PAUSE amendment (BPH-S2, 2026-12).** *PAUSE (2026-12):* an operator-configured `[terminal.pause] mode = on` is STANDING operator intent for ONE daemon-initiated terminal mutation, the graceful pause of an idle, resume-verified terminal under host memory pressure, issued through the runner's `pause` op and nowhere else. The mode is set only through the operator config route (#13); it is off by default; a token caller, hook, agent or transcript content can neither set nor trigger it, and no decision reads prompt or tool text (enums and counts only). Every act writes a ledger row, a log line, an event and a notification and is reversible by Resume, which never refuses. The manual routes (`pause`, `resume`, `keep`, `memory`) are ordinary KT-tier routes: gate/gate_read, token callers refused, no loopback bypass, no CLI verb. A paused or ended row never counts toward `max_terms`.

**TWOD amendment (2026-12): the terminals can have a daemon of their own.** A
client-side choice: `KB_TERM_DAEMON_URL` sends the calls of the terminal lane
(asks, permission requests, words in progress, `kb dispatch|tell|idea`, and a
second copy of each beat) to a private loopback daemon, so the shared one keeps
`[terminal]` off. No route is added or relaxed on either. The clients keep three
rules, in `hook_term_daemon_init` (kb-hook-lib.sh), `termLane` (kb-omp.ts) and
`crates/kb-cli/src/term_lane.rs`: loopback only, with no stored-URL exception;
no fallback to the other daemon; the token of one daemon never goes to the other
(`KB_TERM_TOKEN_FILE` is its own file, and the shared value in it is withheld).
Lanes and setup: `docs/kb-term-install.md`.

*Addendum (2026-12-30): the folder of a new project.* `POST /api/term-folders` lets the
runner make ONE folder for the operator (`kb-term` `runner/folder.rs`): one level, in a
folder that is there and is no link, a plain name, the user's own permissions. What is
there is never written in, emptied or replaced: `created: false` is an answer, so a
repeat is harmless. Git is a fixed argv without a shell, with a time limit, and its
failure leaves the folder. It is a mutation behind `gate` like the launch, needs
launching to be on, and neither the name nor the path is logged or on an event.

*Addendum (2026-12-31): a separate copy for a new session.* `POST /api/term-copies` lets
the runner make a git worktree on a new branch (`kb-term` `runner/own_copy.rs`), `GET`
says what it would be. The first is a mutation behind `gate` and needs launching to be on,
the second is behind `gate_read`; no CLI verb, no agent. **It only adds**: nothing is
removed, reset, committed, merged or pushed, a taken name gets the next free one, and what
is half made is told and left. The caller's `key` stands for one copy, written down before
the work starts, so a repeat or a restarted runner makes no second one. Git has a fixed
argv, a cleared environment and a limit of ten minutes; a name becomes `[a-z0-9-]` before
it is a folder or a branch, and a link where the copies go is refused. **Hooks of the
repository do not run** (`core.hooksPath` and the configured ones are off for the calls
that write); a filter that the user's or the repository's configuration names does, as in
any checkout. Of the ignored files only a plain `CLAUDE.local.md` goes along, never a
`.env`. The daemon never starts in the main folder when the copy fails, trusts no folder
for a tool, and logs no path, name or branch. The requests for a pull request or a merge are text in the
message box: the operator sends them.

*Addendum (2026-12-31): a new project from a repository.* `/api/term-clones*` lets the
runner clone a repository the operator names into a folder that is not there yet
(`kb-term` `runner/from_repo.rs`), and the daemon start the session he asked for with the
same press (`terminal/clones.rs`). Every route has its gate as the FIRST statement: `gate`
for the POSTs, also the one that only looks (an address is no part of a URL), `gate_read`
for the GETs; beginning, trying again and starting need launching to be on; no CLI verb,
no agent. **A repository is not trusted.** The address git gets is put together from parts
that were checked one by one (`runner/repo_address.rs`): https and ssh only, for the
repositories inside it too, no option, no `ext::` or `file:`, no control character, and one
with a password is refused before it is stored. Fixed argv, no shell, no terminal, no
prompt, no hook, submodules only when ticked, a cleared environment with only what a login
needs (`LOGIN`); `gh` is asked by git itself, and its token never comes by kb: only when the
person's own way got nothing, and then without the other credential helpers, for git tells
each of them a login that worked and one may write it down. **What is
cleared away** is only a folder this clone made with `mkdir` and that is the same still
(device and inode): the one git wrote in, and the one with the name only while empty; after
a restart of the runner nothing with files in it. **One press is one clone** (the caller's
key, written down first), and the runner hands the launch out once, so a daemon that stops
halfway starts nothing twice. That launch goes through the checks, the cap and the audit
line of `POST /api/terms`, under the name `clone`. The daemon types nothing: the first
message is given to the one page that takes it (`POST /api/terms/{id}/first-message`). kb
trusts no folder for a tool, and that question stays the operator's; of a tool that asks
none (omp, OpenCode) the check before the start says what that means. No address, name, path
or message is logged or on an event.

*Addendum (2026-12-31): where a folder stands in git.* The runner answers the main
folder, the copy and the branch of a terminal's folder (`kb-term` `runner/place.rs`: the
`place` of every `list` row, and the read-only op `place {cwd}` for a folder where a
launch is about to happen). Git is asked with the fixed argv, the cleared environment
and the deadline of the diff (`runner/diff.rs`); the folder is where it runs, never an
argument. A list asks nothing twice in five minutes and waits at most a second, for a
folder nobody asked about yet. The daemon relays the answer on `GET /api/terms` and as
`main` of `GET /api/term-rules?cwd=`, both behind `gate_read`, keeps it in memory
(`terminal/places.rs`), and never logs a folder. A runner from before it answers
"unknown", never an error. **The guest Host shows none of it**: a guest's project comes
from its own roots, and a session without a name is called by its own folder there
(`redact_for_guest`), because the main folder may lie outside what the key sees.

*Addendum (2026-12-30): another way of a conversation.* `way_from` of a launch,
`go-back` and `return` are mutations behind `gate`, the plan and the state reads behind
`gate_read`; no CLI verb, no agent and no transcript reaches them. Going back and
returning type one fixed line (`/resume <id>`, an id kb made or knows to be a way of the
same conversation) into a terminal at the operator's press, and only when nothing in it
can be lost: `way.rs::why_not_here` refuses what works, asks, waits, holds text, may run
something in the background, is open twice or is not saved, and **what cannot be told is
a refusal**. The runner reads the prompt again before AND after it types, holds the keys
of all viewers meanwhile, and sends Enter only when exactly its own text is there. Success
is the VERIFIED start of the expected id in that terminal and nothing else; the runner's
stored resume id changes only then (`swapped`). No text of a prompt, a message or a
command is in a log, an event or the ledger.

*Addendum (2026-12-31): before the machine is switched off.* `GET /api/terms/typed`
is behind `gate_read` as its first statement. It asks the runner's `memory` op for the
tmux facts of the named ids and answers yes, no or unknown for each input box: **no
character of a screen leaves the runner**, and nothing is logged or stored. Unknown is
never read as empty.

### 5. `<template id="kb-prompt">` convention

The per-artifact prompt bundle. `kb_core::parser::extract` reads it; the outbound
scrub CAN strip it on non-loopback (opt-in per kb via
`[outbound] strip_kb_prompt = true`; default `false`). Don't repurpose the id.

*Reader/guest amendment (2026-12): the strip is unconditional on a trust
boundary.* `[outbound] strip_kb_prompt` governs only the operator-tier outbound
scrub. `reader_html::strip_kb_prompt` drops `template[id="kb-prompt"]`
regardless of that flag, and a failed strip is a refusal, not a pass-through
(`RenderError::Strip`). The reader's pages are cut from `render_document`, which
strips it before anything else. The guest read runs it on the page, then `render_body`
runs it again. `kb_core::guest::text::to_text` accepts only `render_body`
output. `boundary_search` searches only `title` and `body`, so a term that
exists only in a kb-prompt cannot be confirmed through `/g/v1/search` or the
reader search. On the way in, a guest drop whose parsed text carries raw HTML
(`<template id="kb-prompt">` included, even inside a callout) is refused as
`DropRefusal::Html` (`guest/drops.rs`).

### 6. Daemon-owned sidecar ledgers — kb-comments/1 review files at `<state>/<kb>/.review/<id>.json`, and the kb-slate/1 ledger at `<state>/slates/<slug>/ledger.jsonl`

- **id is the artifact's path-based id** (`ArtifactId::from_path` — SHA-256
  prefix of the source-relative path), NOT the content hash: editing HTML keeps
  the id and the review stays attached; only renaming/moving changes it.
- Written via `review::save_atomic` (tmpfile + rename + parent fsync). ETag =
  `sha256(mtime_ns ‖ len ‖ body)` (`review::etag_for`).
- **All comment mutations go through fine-grained `routes::comments` endpoints**
  (add / reply / resolve / unresolve / edit / reanchor / delete + resolve-all),
  each load → typed-mutation → save under the **per-kb `review_lock`**
  (`KbHandles::review_lock_for(&kb)`). Sharded per kb (not daemon-wide, not
  per-(kb,id)): different kbs run concurrently; same-kb mutations — and the
  stale-anchor sidecar prune in `set_anchor`/`delete_comment`, run INSIDE the
  guard — stay serialised so they can't lost-update the sidecar or race a
  load→remove→save. The stale-anchor sidecar has writers outside this lock (the
  indexer), so every change to it also goes through `anchors::update`, which
  holds a process-wide lock for its load → change → save; nobody keeps the set in
  memory. A move takes the rows along with the review file, a delete drops them,
  and `anchors::reconcile` cleans up rows without an open comment at startup.
  No client `If-Match`; `GET` emits the `ETag` for cheap revalidation.
- **`reanchor`** (`PATCH …/comments/{cid}/anchor` →
  `ReviewFile::set_comment_anchor`) is the ONLY mutation that rewrites a comment's
  `anchor`; the indexer's fuzzy resolver stays detection-only.
- **Two resolvers for a `Selection`, for two kinds of text.** On a PAGE
  (`review::fuzzy_resolve_anchor` and its `_with`/`_in` forms: the indexer's
  comment pass, `enrich.rs`'s list entries, `kb memory expand`) the selected
  words are looked for inside the blocks, because a selection is mostly a part
  of a paragraph; a block that holds them is the answer, and what no reader
  sees (`review::NOT_SHOWN`: `<template>`, scripts, …) never counts. On SOURCE
  CODE (`review::resolve_line`, called only by kb-code-server's
  `annotations::resolve` for annotations, review comments, findings,
  suggestions, boards, lanes and ref cards) a snippet is a whole line and is
  compared with whole lines, because a line that merely contains it is another
  line and `locate_line` needs the text of the line to find its number. Never
  send code through the page rule: the annotation would stay on its old line
  and claim to be fresh.
- **W6 amendment (2026-07-29) — a second RESOLUTION rule, not a second
  rewrite path.** `reanchor` is still the only mutation; but for a
  `memory-session` capture, "detection" no longer means "parse the raw
  on-disk bytes" — `sessions::view::resolve_capture_anchor` resolves
  `Section`/`Selection` anchors against the DECODED, INTERPRETED transcript
  (the `session-view/1` engine's `SessionView`: turn ids + prose text) since
  the raw bytes contain neither a rendered id nor readable prose (see
  invariant #11's W6 amendment for the full mechanism). `File`/`Chapter`
  anchors on a capture still resolve via the ordinary byte-level path.
- **SLATE amendment (2026-09) — #6 names the daemon-owned sidecar-ledger
  family, not one file shape.** Design:
  docs/research/kb-slate-design-2026-09.html. An amendment to #6, not a new
  slot; the budget is capped at 35 and full. The family is
  `.review/<id>.json` (kb-comments/1), `.attachments/` (#18),
  `.proposals/<id>.json` (kb-proposal/1) and
  `<state>/slates/<slug>/ledger.jsonl` (kb-slate/1): schema-string
  discriminated, each under its OWN lock (per-kb for the first three,
  per-slate `KbHandles::slate_lock_for` for the ledger, which is
  daemon-wide rather than per-kb because a slate keys on a project),
  mutated ONLY through routes and CLI, never hand-edited, never indexed as
  truth, registered in backup/reset (v0.44: backup means the ONE
  `KbPaths::state_members` registry, which the tarball writer, the scheduled
  skip probe and `kb restore` all iterate; a completeness test fails on any
  entry under `<state>/` it does not classify). `.review` keeps its reanchor rule. The
  slate ledger is append-only with tombstones; its `seq` is minted under
  the lock and is the revision token; take-lease and age state are derived
  at read time from timestamps plus the #11 live registry, never written by
  a clock (the desk refusal), and `slate.updated` fires once per append,
  never per read (#24). *SLATE2 (2026-11):* the same rule covers the hygiene
  round: an aged `found`/`idea` (14 days, `FOUND_FOLD_AGE_SECS`, chain-root
  age; pinned or marked never) folds into a count line at read time and
  `--all` shows it (*2026-12:* so do a `now` of 48 hours by its own post time,
  except the newest, an `ask` of 7 days whose asker is not live, except one to
  the operator, and an unacknowledged `hand` of 14 days; never a `warn` or a
  pinned post. One switch, `ProjectOpts::fold_aged`, which deltas and
  `displaced` keep off; a folded post still takes an answer, a done or an
  accept by number, and fills no cap), a `drop` tombstones the whole edit chain (every version
  stays in the ledger and in `history`), and the tidy kinds (`drop`, `done`,
  `mark`) are exempt from the per-session post rate window. The one thing that does
  age out of `meta.json` is the read marker (`cursors`, D27): one not advanced
  for 30 days is dropped when a marker is WRITTEN, under the slate's lock (a
  read never writes); a rotation keeps the others. No post is touched.
  *NEVERFULL (2026-12):* **a full slate refuses nobody.** The post that would
  pass a ledger cap rotates the slate first, under the same lock and in the same
  request (`routes/slates/rotation.rs`), after every other check, so a refused
  post rotates nothing. A rotation, automatic or by the verb, starts the new
  ledger with what is still in play (`kb_core::slate::carry_over`): copies under
  the same `seq`, `id`, `at` and author, each marked with the optional `carried`
  field. The archive keeps every original line, so a reader of more than one
  generation MUST skip carried lines. The field is additive: an older binary
  reads a carried line as an ordinary post, hence no `/2` stamp. Never carry a
  hidden post, never a predecessor of an edited one. At most half of each cap is
  carried, the rest is counted (`carry_left_out`), so one rotation always makes
  room. File order: new ledger staged and synced, archive as a second name of the
  old ledger, rename, then meta. An archive named after the CURRENT generation is
  a rotation cut off: `settle` finishes or undoes it at start and before every
  write. *NOTESHELD (2026-12-31):* a `now` or `warn` written on
  the page (`origin: human`, no session) is held from every agent without `anyway`, for a
  drop, an edit and a closing `done`, live or not, and has 3 places beside the 5 of the
  warns (`check_drop_or_edit`, `Prov::is_operator_page`). It is friction like the rest,
  no permission check: `origin` is declared by the client. Which question waits for the
  operator has one definition, `Projected.waits_for_you`; no reader counts answers itself.
  *BOARDFIND (2026-12):* the search on boards (`kb_core::slate::find`,
  `POST /api/slates-search`) and the words of a search (`POST /api/search/words`,
  through the same `read_board`) are the routes that read archives. They read the
  ledger first and its archives after, so that a rotation in between hides
  nothing, take secrets out BEFORE they compare a word, so that they cannot confirm
  one, and are reads: no marker, no event, no index. *A displaced `now` stays displaced* when the post that displaced it is
  dropped or closed (`now` only); `edit` brings its text back.
- **KBT2 amendment (2026-11) — two more members of the sidecar family, both
  operator-only and terminal-tier.** `<state>/term-prompts/<slug>.json`
  (`kb-term-prompts/1`, the operator's per-project saved-prompt queue; the
  daemon-wide `prompts_lock`) and `<state>/term-commands.json`
  (`kb-term-commands/1`, the command-catalogue overlay merged over built-in
  defaults). Same family rules: schema-string discriminated, ONE daemon-wide lock
  held across load-modify-write-emit (file IO on the blocking pool), tmp + fsync
  + rename, a counter `rev` that is the ETag (never repeats), `If-Match` required
  on a prompt PATCH and a catalogue PUT (428 without, 412 with the current `rev`
  when stale), a no-op write neither bumps nor writes nor emits, mutated ONLY
  through the terminal-tier routes (no CLI verb: the tier refuses token callers
  and the state volume is not host-reachable, so there is no hand-edit path
  either), never indexed, registered in `KbPaths::state_members` (backup, restore
  and reset). A project whose last prompt is removed has its file deleted (the
  64-project cap recovers; `rev` restarts at 0, so clients treat any `rev` change
  as a reload). A file with an unknown schema or corrupt JSON is refused with a
  typed 500 and left untouched. Caps: 8192 bytes per prompt, 100 items per
  project, 64 projects, 16 KiB prompt bodies; 64 KiB catalogue bodies.
  *Addendum (2026-12-25): send when done.* An item of the queue may carry a
  `when_done` mark (terminal, session, time, state, reason). A file without a mark
  is written byte for byte as before; one with a mark is stamped
  `kb-term-prompts/2`, derived from the content at save time, and is a `/1` again
  when the last mark goes. An additive field alone would not do, for the reason
  the notes had: an older daemon would read the file and write it back without the
  marks, and so lose the record that a message may already have been sent. It
  refuses the `/2` file instead and leaves it untouched. The item is saved as
  `sending` BEFORE the first byte goes to the terminal and moved on after the
  Enter; a daemon that finds one `sending` without sending it itself makes it
  `unsure` and never sends it again. The terminal and session ids are stored only
  to compare them with the live binding: they never bind anything.
  *Addendum (2026-12-23): the saved launches.* `<state>/term-launches.json`
  (`kb-term-launches/1`, one daemon-wide list of name, harness, folder, renderer
  and first prompt) follows the prompt queue's rules and shares its file and HTTP
  helpers: `launches_lock`, `If-Match` required on a PATCH, `term.launches`
  `{rev}`, at most 50 items. It is one file, so an emptied list keeps it and
  `rev` never goes back. Storing one launches nothing: the page starts it through
  `POST /api/terms` with that route's checks, or `terminal::timers` does at the time
  of an item that has a `timer`. For as long as one has, the file is stamped
  `kb-term-launches/2` (`/3` while an item names a `model`), derived from the content at save time: an older daemon would
  write the list back without the timers and without the record of what already ran.
  It refuses the file instead.
  *Addendum (2026-12-25): what was looked at.* `<state>/term-looked.json`
  (`kb-term-looked/1`, the newest look per session, at most 200: a session id, a
  turn id, a time) follows the same file and lock rules (`looked_lock`,
  `term.looked` `{rev}`). Looks commute, so a write needs no `If-Match`. The daemon
  decides one thing with it: what the message at the end of the quiet hours leaves
  out. No ranking and no registry state reads it.
  *Addendum (2026-12-27): the ideas for a project.* `<state>/ideas.json`
  (`kb-ideas/1`: title, text, folder, who wrote it down, which terminal it was given
  to) follows the same file and lock rules (`ideas_lock`, `ideas.changed` `{rev}`).
  Its list is read and written by every caller the daemon lets in, as a slate is;
  `POST /api/ideas/{id}/start` is a terminal-tier route with its gate in the handler,
  so no token starts a session with it. What the agent gets is one line that kb
  composes: the title, and the two commands that read and close the idea. It goes by
  itself into a session this very press started, or once into the terminal the
  operator named.
  *Addendum (2026-12-27): the ideas in line.* `kb-ideas/2` adds `queue`: which ideas
  the operator lined up, whether kb works through them, how many agents at once, the
  tool and the model. `PUT /api/ideas/queue` and `PUT|DELETE /api/ideas/{id}/line` are
  terminal-tier routes with their gate in the handler: lining an idea up is a start in
  advance, so no token does it. The task (`terminal/idea_queue.rs`) starts one as
  `POST /api/terms` does, under the audit name `idea-queue`, one per project until it is
  closed, and nothing while memory is short or an agent of that tool stands on a limit.
  An idea is saved as taken before its terminal starts, so none starts twice. A token
  can close an idea, and the next one then has its turn: it was the operator who lined
  that one up.
  *Addendum (2026-12-30, NAMESTAYS): the names a person gives to sessions.*
  `<state>/session-names.json` (`kb-session-names/1`: by the id of the whole
  conversation, the name, when, and which user gave it) follows the same file and lock
  rules (`session_names::SessionNames`, `session.named` `{session_id}` on a change,
  never the name). It is the one place of a given name: no transcript, capture or file
  of a harness is written, so a re-index cannot lose it and a later title cannot win.
  Every reader puts it on the row with `GivenNames` before `display_name_of` or the
  live ladder looks at a title; a new reader of session rows builds them with
  `SessionOut::named`. Nothing copies it to another session: a fork, a
  go-back that starts a session of its own, a continuation and a helper have none until
  a person gives one. Who may write it (#4):
  whoever may use `/api`, tokens included, because a name is metadata like a document's
  tags, starts nothing and types nothing; the user is written beside it as attribution.
  Only the label of the session's terminal needs `gate`. The guest tier strips the rung
  (`redact_for_guest`), and the CLI has no verb for it. A name is found, never ranked:
  the search puts those that are called so first and does not touch the order of the rest.
  *Addendum (2026-12-30): the named groups of terminals.* `<state>/groups.json`
  (`kb-groups/1`: the groups, and which session or terminal stands in which, who chose
  that and when) follows the same file and lock rules (`terminal::groups::GroupsBook`,
  `groups.changed` `{rev}`, never a name). The session's own entry is the truth; the one
  of its terminal covers the time before a session is known, plain shells, `/clear` and
  what is over. A place is empty only while there is no entry: `group: null` is a choice.
  Everything but the operator fills an empty place only, each check and its write under
  the one lock. A session that is resumed takes its own place along. Inheritance is a
  copy made once (`inherited`, `from`): at a launch that takes over from a session, at
  the start of an act whose sender is verified and needed no consent, and when another
  session is bound to a terminal that has a place. EVERY path that binds one
  calls `groups::follow` or `bound`. Ideas, timers and senders that only claim an id give
  nothing. A place is written before `term.created`; when that fails the terminal starts
  and stands under its project. A group with something in it that runs, is paused, is
  silent or waits after a restart is not closed, nor when the runner cannot say; a
  resumed session opens its group again. kb closes by itself only what an agent made and
  the operator never kept. A terminal that is moved out of such a group takes the sessions
  it had before `/clear` along. An unreadable or newer file is left as it is: every row is by
  project and every write is refused.
  *Addendum (2026-12-31): the operator's own order of the terminals.*
  `<state>/term-order.json` (`kb-term-order/1`) follows the same file and lock rules
  (`terminal::order::OrderBook`, `term.order` `{rev}`, never a name). A place belongs to a
  CHAIN, the terminals that go on from one another, never to a terminal id: a new terminal
  is put into one only by the session it was started to go on with, the session verified in
  it, or the one it had before. A chain has one running terminal; a second copy, a fork or
  another way gets its own, next to its origin. `order::started` writes before
  `term.created`; every path that binds a session calls `groups::bound`, which calls
  `order::bound`. All blocks share ONE sequence and every list is a part of it, so no
  surface has an order of its own (`terminal/order/ownOrder.ts`, `orderParity.test.ts`). A
  move names the neighbour, never a whole order. In a block that stands still nothing but
  the operator moves a row. An unreadable or newer file is left as it is, and the pages
  order the rows by themselves.
  *Amended (2026-12-31, COLUMN): beside an open terminal every block stands still.* The
  column, the desktop list with its numbers, Alt+Up/Down and `[` `]` read ONE
  pure `terminal/hub/columnOrder.ts`: groups, then projects, by name; in a block nobody
  touched, by the start of the chain, oldest first. It must never read which terminal is
  open or held, nor a state, a question or a pin: a step changes those, and an order that
  depends on them sends the keys back and forth between two of three
  (`columnOrder.test.ts`, `orderParity.test.ts`). The Terminals page and the phone's sheet
  keep the order above in a block nobody touched. The column is ONE tree at every width:
  what a row shows is `data-level` on its frame and the style sheet
  (`terminal/hub/columnLevels.ts`), never another component, so a drag of its edge draws no
  row, moves no focus and tells the terminal once, at its end. The stored width is written
  only by the operator's own act; the room rule (`paneRoom.ts`) only changes what is shown.
  *Amended (2026-12-31, MOVEPROJ): the blocks have an order too.* It is in the same file,
  behind the same lock, routes and event: `Doc::blocks`, empty while nobody moved one, and
  then the place of EVERY block, a project and a group alike. A move names the neighbour, a
  new block goes to the end at the tick (`meet_blocks`) and is listed there before it, and
  a block without a terminal keeps its place. The rows say it (`order_block`). Every list
  takes the order of its blocks from `terminal/order/blockOrder.ts` before its own rule,
  also the Terminals page and the phone's sheet (`blockOrder.test.ts`), and no state or
  question moves a block then. *Amended (2027-01-01):* a heading that is still drawn for a
  row that has left it stands where it stood (`placeAt`, `groups/heldPlaces.ts`), not at the
  place of the block the row is in now.
  *Addendum (2026-12-30): which session came from which.* `<state>/session-links.jsonl`
  (`kb-session-link/1`, `session_links.rs`) is append-only under one lock: a row BEFORE
  the act, one with its terminal, one when the first verified session in that terminal
  is known. Every path that binds one ends in `groups::bound`, and that is the one place
  that completes an act; a terminal that ends without a session is a failed act. Rows
  are folded by `request`, so the same act twice is one link. A torn last line spoils
  only itself; a file of a newer schema is not written, and the act goes on. The ROUTE
  says who: a launch behind `gate` is `you`; `POST /api/sessions/links` rides the
  ordinary login, only ever writes `agent`, and only for the verified session of the
  terminal it names (#4). It starts, types and reads nothing. `session.link` `{rev}`
  fires on a change only. An act that NAMES its new session (another way, going back:
  `plan_named`) is completed by that session alone; another one in the terminal fails it,
  and the right one that comes late still opens it. Its `request` is the operator's
  press, and unlike the other acts it does not happen when it cannot be written down.
  *Addendum (2026-12-28): the hours of the line.* `queue.hours` (`from`, `to`, `zone`)
  says when the task may start one; they are set by the same terminal-tier route and
  read by the one clock of the quiet hours (`terminal/hours.rs`). The file is
  `kb-ideas/3` while they are set, derived from the content at save time: an older
  daemon would start ideas in the daytime, so it refuses the file instead. Without
  them it stays `/2`, byte-identical.
  *Addendum (2026-12-27): the rules for new sessions.* `<state>/term-rules.json`
  (`kb-term-rules/1`: one text for every session and one per project, a project by
  the name of its folder) follows the same file and lock rules (`rules_lock`,
  `If-Match` required). It has no event: a page reads it when it shows it. Every
  launch the operator makes or has saved reads it (`rules::for_launch`), so does the
  resume of a paused terminal; a launch by `dispatch` does not. A file that cannot
  be read, or a runner that does not list `launch_rules`, never refuses a launch:
  the session starts without them. (2026-12-31) Where the folder's own path has no
  rules the main folder of its repository is looked up, by its name as it is spelled:
  the keys were not changed, and the runner is asked only then.
  *Addendum (2026-12-24): the push devices.* `<state>/term-push.json`
  (`kb-term-push/1`) holds the daemon's signing key and one subscription per
  device, at most 20. It has the same file helper and its own lock (`push_lock`),
  no `rev` and no event for the devices. It is a SECRET, so it is registered as regenerable: never
  packed into a backup, and a device's address and keys are never served or logged.
  It is the second thing the daemon dials out for (the first is `[webhooks]`), and
  only once a device was registered: `terminal::push::send` resolves under the
  webhook address policy, refuses this host as well, binds the connection to the
  addresses that passed and follows no redirect. A message carries a kind, the
  terminal's id, its name, its project and the id of its group, encrypted for the browser (RFC 8291);
  no text of the session may be added to it. The ONE exception is the line an agent
  addressed to the operator with `kb tell` (`Kind::Told`, the TELL addendum above): it
  was written for him, it passed the secrets scrub, and the push service cannot read
  it. After a restart of the machine, or a logout that took the terminals, one
  message says how many can be reopened, and names none.
  *Addendum (2026-12-25): the quiet hours.* The same file holds the operator's quiet
  hours (one `rev`, `If-Match` required, `term.quiet` `{rev}`) and per device its
  time zone, whether it is left out, and what it was not told: kind, terminal id,
  session id and time, at most 200, never a name or a text. Every message but the
  test goes through `terminal::push::say`, which is where the hours are kept; a
  second way to a device would ring at night. The fields are additive under
  `kb-term-push/1`: an older daemon reads the file and drops them at its next write,
  where a new schema would make it refuse the key and the devices too.
  *Addendum (2026-12-25): the note of what runs.* `<state>/term-open.json`
  (`kb-term-open/1`) is replaced whole by the pause tick alone, when the set of
  running terminals changed: ids, harness, folder, session id, label, pin and the
  kernel's boot id, no text of a session. It is read once per daemon start. Under
  another boot id its terminals become `ended_seen` rows (`host_restart`) of the
  pause ledger; it launches nothing. It is of this machine, so it is registered as
  regenerable and never packed into a backup. A listed terminal that is over stays in
  it, marked `over`, until the ledger has its end: that row and the list take from it
  the tool, folder and session the runner cannot say any more. An `over` one is never
  reported as lost with the machine.
  *Amended (2026-12-31): a logout, and what the note is worth.* Another user manager
  (`manager` of the runner's `ping`) under the same boot id ends the terminals as another
  boot does, with the same `host_restart` rows. So the daemon asks for it before every
  write, and what is listed without a holder is not running. `at` is the last time the
  runner answered. An `over` one counts as lost only when it went without a reason
  (`over_unix`, written by the tick; End, Remove, a program that ended in its holder and
  an exit record are reasons) at most 120 s before `at`. One a person ended is left
  out also when the note could not say so yet, and a clock that went back holds nothing up. The file is synced before it
  takes its name, is not replaced before what it lost is on record, and gets
  `stopped_unix` at an orderly stop. Only the runner's list may say that a terminal runs:
  the note and the ledger never do. All new fields are optional under `/1`.
  *Addendum (2026-12-26): who goes on by himself.* `<state>/term-go-on.json`
  (`kb-term-go-on/1`) holds per terminal the switch and the turn that failed last: the
  session's id, a closed word (`limit|server|other`), times and a count, never a text of
  the error. Written whole by `terminal::go_on` alone, under its own lock. It is of this
  machine, so it is regenerable and never packed into a backup. A file it cannot read is
  written anew: what is lost is a switch.
  *Addendum (2026-12-31): what the last restart closed.* `<state>/term-restart.json`
  (`kb-term-restart/1`) holds one round: per terminal its id, its session as the note had
  it, closed words for how it stood and how far it came back, times and sizes, never a text
  of the session. Written whole by `terminal::restart` alone, under its own lock, `rev`
  minted there. It is of this machine, so it is regenerable and never packed into a backup.
  A file it cannot read is written anew: what is lost is how far they came, and each can
  still be resumed. One that was being opened when the machine went down may not be in
  `term-open.json` yet while the ledger says that it runs: the round has it, and its end is
  put on record from there (`restart::cut_short`), or it would be in no list.
  *Addendum (2026-12-26): the merges somebody waits for.* `<state>/term-merges.json`
  (`kb-term-merges/1`, at most 100: session id, `owner/name`, number, time, each for a day)
  is the same kind of file, written by `terminal::pulls` alone. "Merge when green" is a
  message the page sends to an agent as any other. kb gets no access to a forge for it and
  asks kb-code nothing: that one is merged is read from a capture, where GitHub's own
  answer to the agent says so (`sessions::checks::merged_pull`).
- **DISPATCH amendment (2026-12) — the dispatch ledger joins the sidecar family.**
  `<state>/dispatch/ledger.jsonl` (`kb-dispatch/1`, with rotated
  `ledger.<gen>.jsonl` archives beside it) has its own daemon-wide lock; `seq`
  is minted under that lock and is the revision token (dense from 1, continuing
  across generations); the state of an act (`pending-operator`, `queued`,
  `delivered`, `seen`, `replied`, `refused:<reason>`, `expired`, `cancelled`,
  `ended`) is derived at read time from the rows that point at it, never stored
  and never read from a clock (expiry exists only as an `outcome` row). It is
  mutated only through the `/api/dispatch` routes and `kb dispatch`.
  It is never indexed and is registered in `KbPaths::state_members`
  (daemon-wide, persistent), so backup and restore carry it; `kb reset` removes
  per-kb targets only and leaves it alone. Text is stored scrubbed with the
  secrets floor and capped at 32 KiB (the write API takes raw text and keeps
  only the scrubbed form, its sha256 and its length; an over-cap body is refused,
  never truncated), and raw queued text is never written to disk. A failed write
  mints nothing visible, so a caller that writes before it acts delivers
  nothing on failure. Its rows are surfaced, never scored: no ranking module
  (memory, fusion, resurface, triage, query, session projects) reads the
  dispatch module.
  *Hardening (2026-12-22):* readers see the current generation only, so a
  rotation CARRIES every row that still has effect into the new file, with its
  original id, `seq` and time: the active pause, hands-off rows, live rules with
  their revokes, the chains of stopped sessions, and every act still waiting
  for the operator or queued. The archive is written first and the new file
  replaces the old one atomically, so the ledger is never without its policy.
  An act that is refused (pause, rate cap, pending cap) stores no text. Consent
  is never a claimed session id: an agent's `start`, `send`, `reply` or
  `resume` is free only from a session that holds a terminal the runner
  verified, and a caller with a token from another address waits for the
  operator unless `[dispatch] token_agents_free` is set. Every dispatch write
  and poll refuses a present `Origin` that is not the app's own. The board
  approves only what it shows: when the secrets scrub changed a text, `allow`
  and an unedited approve answer 409 `text-redacted`, on the card and on the
  keys fallback alike.

- **GUEST amendment (2026-12): the guest ledgers join the family.**
  - **Acts ledger.** `<state>/guest/acts.jsonl` (`kb_core::guest::acts`, schema
    `kb-guest-acts/1`, rotated into `acts.<gen>.jsonl` at 8 MiB). One lock per
    `ActsLedger`, with a process-wide registry so one directory has ONE live
    instance (two would mint duplicate seqs). `seq` is minted dense under that
    lock; an append is `O_APPEND` plus `sync_all`. The route units use
    `append_if(head)` plus a transition table as a compare-and-append.
  - **Fail closed.** `open` and `read_all` return `Err` on an unlistable
    directory, a complete-looking undecodable line, a missing archive
    generation or a duplicate seq. Only a torn tail fragment is skipped. A row
    of an unknown kind (a newer binary) reads as a global pause until a `*`
    resume. A caller that cannot derive pause state treats everything as
    paused.
  - **Derived state.** Drop state and pause state are DERIVED (`drop_states`,
    `pause_state`), never stored and never read from a clock. No row holds a
    guest-authored string, and `guest.updated` fires once per append
    (`routes::guest::on_act`), never per read (#24).
  - **Drop store.** `<state>/guest/drops/<id>.json` (immutable meta,
    `kb-guest-drop/1`) plus `<id>.md`, body written first, directories 0700 and
    files 0600 at create time. Inert: never indexed, never read by search,
    recall, context, slate or dispatch. Rejected and withdrawn bodies are kept
    30 days, then swept by the store ticker; a promoted drop's body is deleted
    at promote.
  - **Access log.** `<state>/guest-access/access.jsonl` (`kb-guest-access/1`)
    is deliberately a TOP-LEVEL entry, not under `guest/`: the state registry
    and the backup skip probe work per top-level entry. It is `Regenerable`,
    never packed and never makes a backup run. It is written with `write(2)`,
    fsynced on a 1 s timer, rotated at 8 MiB (never deleting a row younger than
    24 h, 16 generations), and a crash can lose about a second of rows.
  - **Registration.** `KbPaths::state_members` registers `guest` as a
    daemon-wide persistent member. The token directory
    (`<state>/guest-tokens/` or `[guest] tokens_dir`) is not a member, like the
    reader's. `kb reset` removes per-kb targets only and leaves the guest
    ledgers alone. The family is mutated only through `/g/v1`, `/api/guest*` and
    `kb guest`.
  - **Locks** (order in the `routes/guest.rs` module doc): the grant's async
    lock, then the daemon-wide `drops_lock`, then leaf std mutexes, never the
    reverse.
  - Text is not scrubbed at rest: a drop body is guest content, shown only
    through the operator drop routes, on a gated read.

- **NOTES amendment (v0.40 TN1/TN2) — a `private` comment is a NOTE: a comment
  no agent may ever see. The hide rule is STRUCTURAL, not a flag; the tags axis
  rides the same document.** An amendment to #6, not a new slot (same reason
  as SLATE: the budget is capped at 35 and full). `Comment` gains two fields,
  `tags: Vec<String>` and `private: bool`, both appended LAST and both
  `skip_serializing_if` (empty vec / false). That pairing — additive at the end
  of the struct, absent when it has nothing to say — is what ships them with NO
  schema bump FOR A FILE WITHOUT NOTES: a pre-notes `kb-comments/1` sidecar
  re-saves BYTE-IDENTICALLY, and absence on disk is indistinguishable from
  `false`/`[]`. A file that carries at least one private comment is a
  different matter (v0.44 P2, A15-5): a pre-notes binary parses it, ignores the
  keys it has never heard of and re-serialises WITHOUT them, so a rollback
  would publish every note and erase the flag for good. `save_atomic` therefore
  stamps `kb-comments/2` (`wire_schema_for`, derived from content at save
  time, never tracked in memory) on any sidecar holding a note; the old
  binary's `load()` refuses it ("schema not supported") — it fails CLOSED —
  while this binary reads both stamps (`schema_supported`) and a file whose
  last note is made public goes back to `/1`. `tags` is
  slug-normalised, deduped and sorted by the ONE `normalize_comment_tags` at
  the write edge (reusing `kb_core::parser::slugify_tag`, never a second
  slugifier), so the same tag SET always serialises to the same bytes and a
  no-op re-tag cannot churn the `ETag`. Comment tags are a DIFFERENT namespace
  from an artifact's `kb-tags` and are NEVER mirrored onto it — sharing it
  would let a comment tag re-key the artifact. `private` is a visibility AXIS,
  not a status: a note may be open or resolved, and `is_private` is never
  folded into `is_open`, so "public and open" stays expressible. Replies
  inherit the root's visibility and the thread model is flat, which is why
  un-privating a note reveals its whole thread.
  - **FAIL CLOSED, and the asymmetry IS the rule.** Every surface that
    renders, lists, indexes or COUNTS comments selects through
    `ReviewFile::visible` / `Visibility::includes` / `Comment::is_private` and
    takes NO opt-in parameter — there is no flag a caller could pass, and no
    `open_count_public()` sibling, so a call site nobody updates UNDERCOUNTS.
    That is deliberate: an undercount is a cosmetic lie, whereas one opt-in
    parameter makes the entire class opt-in and puts a leak one
    future-signature-change away. A COUNT is a leak too, so `open_count` means
    public-only (signature unchanged since v0.2, meaning changed in place), and
    `set_all_status` skips notes in the flip AND in the count: `flipped` is
    answered in the same JSON object as the public-only `open_count`, so
    counting a note yields `flipped: 1, open_count: 0` — an existence
    disclosure needing no arithmetic at all. Never widen one of these
    renderers/counters with a parameter to fix a single surface; fix the
    surface. Only TWO read routes may opt in, both through
    `?visibility=public|all` where **absent = public**, never "everything" (an
    unparseable value 400s rather than guessing):
    `GET /api/kb/{kb}/review/{id}` and `GET /api/kb/{kb}/reviews`, the latter
    also the operator's SPA + CLI path. The operator's exact figure comes from
    the review file itself, not from a count. `GET /api/review-notes` carries
    NO `visibility` parameter and there must never be one — it lists private
    notes ONLY, and a `?visibility=public` mode would be a second `/reviews`
    with a different sort, i.e. one more default to get the hide rule wrong.
    `?bodies=false` is a per-row PROJECTION (identical row set, `body` dropped)
    for id resolution, never a visibility switch. Also excluded because they
    are counts, not merely because they are renderers: the `comments.updated`
    payload, `/api/inbox` (via the ONE canonical collector `collect_open`),
    `kb desk`, `/api/notes`, the daycard, the memory recall `flagged` marks, the
    session lanes. `keep` and `keep_memory` answer 409 BEFORE writing any file
    — a kb-proposal/1 (and a memory artifact, recalled on every future prompt)
    is agent-readable work by construction, so there is no note-shaped output
    to write.
  - **MUTATING A NOTE NEEDS EXPLICIT OPERATOR INTENT (v0.44 P2).** A note id
    is not a secret (`/api/anchors/stale` answers it fleet-wide; the indexer
    walks every open comment), so an agent can name one without ever having
    read it. `ReviewFile::reject_private_note` — the ONE guard — is therefore
    called by EVERY single-row mutation (status, anchor, reply, comment and
    reply body edit, comment and reply delete, comment and reply attachment
    adopt/detach) and `set_comment_meta` refuses to make a note public with it
    too; the batch ops and the routes reach it through those methods. It is
    deliberately not an owner check (on loopback every caller resolves to the
    operator, so that would be waved through by the very agent it is meant to
    stop). The escape hatch mirrors the read side: the request header
    `X-Kb-Visibility: all` (`routes::comments::OPERATOR_INTENT_HEADER`) sets a
    transient, never-serialised `operator_intent` flag on the loaded document.
    The SPA sends it on every review mutation; the CLI and every agent surface
    never do, so the operator can resolve, reply to, edit and delete their own
    notes and an agent holding a note id cannot. It is an INTENT marker, not
    an authorization — kb still has one trust tier and a loopback caller can
    set any header; the 409 text says what is missing and never tells the
    caller how to disclose the note. Attachment blobs follow the same split:
    `GET …/attachments/{aid}` 404s a note's blob unless the read carries
    `?visibility=all` (an `<img src>` cannot send a header) and is served
    `Cache-Control: private, no-cache` — never `public`/`immutable`, because
    visibility is mutable.
  - **A NOTE-ONLY WRITE IS QUIET (v0.44 P2).** `comments.updated` is emitted
    only when the PUBLIC representation moved (`public_fingerprint` taken
    after the load vs after the mutation); `kb push` prints each frame to an
    agent, so a frame — even with filtered counts — dates the note and proves
    it exists. `comment.anchor_stale` / `comment.anchor_resolved` skip private
    comments for the same reason (the stale-anchor SIDECAR stays an
    operator-readable non-filter). The operator's own tabs refresh through the
    SPA's mutation-local announcement (`api/reviewIntent.ts`: direct listener +
    BroadcastChannel) feeding the same handler the daemon event does. The
    public reads follow the same rule: a sidecar with no public comment and no
    verdict renders as byte-for-byte the skeleton an absent sidecar gets
    (`ReviewFile::into_public_view` — empty title, epoch `generatedAt`, no
    ETag), on `GET /review` and the unauthenticated `?cm=on` payload alike, so
    the first note is not observable by polling.
  - **A NOTE WRITES NO `history` LEDGER ROW, AND A PUBLIC→PRIVATE FLIP DELETES
    THE ROW IT WROTE.** The ledger carries no visibility bit, and FOUR surfaces
    read it UNFILTERED: `daycard`'s `pivot_activity` comments lane, the history
    calendar's per-day count, the `kind='comment'` list, and the timeline. A row
    written for a note would render its existence — and later its title, via
    `session_comments`' title rows — to every agent, and one overcounted
    agent-facing number is the whole leak. Skipping the write is therefore the
    single decision that keeps those four surfaces consistent FOR FREE;
    post-filtering them instead would cost a second `.review/` walk per surface
    AND still leave counts disagreeing with the id list. The flip is handled at
    the write edge for the same reason: `history_forget_comment` deletes exactly
    that one row (the only per-row delete in `sqlite.rs`; delete-class in
    `StorageKind`, not the history lane its inverse insert sits in), with the
    predicate read off the file BEFORE the mutation so it is a real transition
    rather than "is it private now". Stated consequence: the ledger is an event
    log, never a derived index, so un-privating a note does NOT restore the row
    (it writes none).
  - **EXACTLY TWO SANCTIONED NON-FILTERS, and both are about MOVING operator
    data, not about showing it to a reader.** (1) The LOSSLESS transports:
    `review::embed_into_html` / `extract_from_html` and `POST …/import` carry
    notes verbatim, and `kb backup` copies `.review/` verbatim — a move, an
    export/reimport or a restore must not destroy the operator's own text.
    `kb comments export --embed -o FILE` reads with `?visibility=all` so the
    file really is lossless (v0.44 P2, A2-4 — it was public-only while the docs
    promised otherwise); to STDOUT it stays public-only and says so on stderr,
    because stdout is where an agent's transcript captures output. `import`
    only ever ADDS or overwrites rows: it never removes a note, even with
    `--force` (force replaces public comments); the route that deletes a note
    is `DELETE …/comments/{cid}` with operator intent.
    (2) The anchor-stale sidecar (`.anchors-stale.json`,
    `kb_core::anchors::StaleAnchor`): artifact id + comment id +
    `anchor_kind` + `fuzzy_score`, and NOTHING ELSE — no body, no tags — so it
    is a re-resolution tracker, not a comment surface, and filtering it would
    corrupt the tracker without protecting a secret. Everything else is a
    filter, including the two that look like opt-ins but are not: the
    UNAUTHENTICATED `?cm=on` in-iframe annotator payload (the artifact-subdomain
    serve path is world-readable, so `build_comments_payload` strips — and
    `annotate.ts`, a hand-written strict subset, learns no `tags` field and
    declares `private` ONLY so `paintAll` can refuse a note that arrives anyway), and the WORLD-READABLE `kb share` static bundle
    (`inject_comments` drops notes AND their attachment blobs before
    `render_comments_section`, which itself renders every comment it is handed
    and applies no visibility filter of its own).

- **Contract registry (v0.45).** The sidecar family's version strings and
  shapes are registered as JSON Schemas under `schemas/` (see
  [`protocols.md`](protocols.md)); `kb validate <file>` checks a sidecar against
  them offline and never edits it. The schemas are structural lints of the serde
  types - serde stays the authority, and `crates/kb-cli/tests/schema_registry.rs`
  is the drift gate.

**PAUSE amendment (BPH-S2, 2026-12).** *PAUSE amendment (2026-12):* `<state>/term-pauses/ledger.jsonl` (kb-term-pauses/1) joins the family: append-only, own daemon-wide lock, `seq` = revision, fsync per append, rotated with a folded header, in `state_members`/backup/restore, never indexed, scrubbed, identity and resume facts only (never prompt or transcript text). The current paused set, pins and act states are derived by folding at read time. `would_pause` rows are capped. The runner's tmpfs `launch.json`/`exit.json` (kb-term-launch/1, kb-term-exit/1) are runtime facts, reboot-volatile, outside the family.

### 7. `artifact_host_suffix` is runtime config, not a const

`[server] artifact_host_suffix` (default `.artifacts.localhost`), threaded
explicitly through `parse_artifact_id(host, suffix)`,
`parser::extract_links(html, suffix)`, `indexer::run(..., suffix)` from
`KbHandles.origin` / `OriginConfig`; same for `parent_origin`. Never hardcode a
suffix — prod switches it to `.artifacts.<domain>`. Tests use
`kb_core::iframe::DEFAULT_HOST_SUFFIX`.

**Host-grammar v2 amendment (CT, 2026-08-21) — a `{kb_enc}--{id}` QUALIFIED
label disambiguates artifacts that collide on id across kbs.**
`ArtifactId::from_path` hashes only the source-relative path (invariant
#27), so two kbs whose source trees both carry the same rel path — a
shared root `index.html` template is the common case — hash to the SAME
12-hex id. Pre-v2, the bare-id walk over `state.kbs` (`BTreeMap`,
alphabetical) always picked the alphabetically-first owner for a
colliding id: on a 7-corpus deployment where every corpus ships its own
root `index.html`, the alphabetically-first kb (nicknamed "hermes" in
that fleet) silently won EVERY collision, serving its own root page to
every visitor of every other colliding kb (the "hermes-wins" bug). The
fix is a second, opt-in label shape both server and client parse
identically (both golden-pinned — `iframe.rs`'s `host_id_*` tests and
`artifactLinks.test.ts`), added to `kb_core::iframe`:

- **`ArtifactHostId::Qualified { kb_enc, id }`** — `{kb_enc}--{id}`, a
  SINGLE DNS label (never a dot inside — the existing `*.artifacts.
  <domain>` wildcard cert covers it with no routing change). `kb_enc` =
  the owning kb's name with every `_` folded to `-`
  (`encode_kb_name`/`encodeKbForHost`, deliberately lossy — `foo_bar` and
  `foo-bar` encode to the same label, which is fine because resolution
  re-derives `kb_enc` from each CANDIDATE kb's own name rather than
  inverting the encoding); `id` is exactly 12 lowercase hex. The parser
  (`parse_artifact_host_id`) splits at the RIGHTMOST `--` so a `kb_enc`
  that itself contains `--` (e.g. `foo__bar` encodes to `foo--bar`) still
  recovers the id deterministically — it always occupies the last 12-hex
  segment.
- **`ArtifactHostId::Bare(label)`** — everything else (today's 12-hex id
  or a legacy file-stem): byte-identical to pre-v2 behaviour, including
  the alphabetically-first walk (`resolve_bare`, ex-`resolve_artifact_kb`).

**Server resolution** (`routes/artifact.rs::resolve_artifact_kb`): on
`Qualified`, walk `state.kbs` (`BTreeMap` order) for the FIRST kb whose
`encode_kb_name` matches `kb_enc` AND whose storage resolves `id` — both
conditions on the SAME kb; a name match alone never short-circuits the
walk. A total miss (no kb encodes to `kb_enc`, or none of the name-matched
kbs own the id) falls back to treating the FULL reconstructed label
(`{kb_enc}--{id}`) as a Bare id through the legacy walk — honest: this
will normally 404, but it preserves the pathological legacy case where a
filename-stem id happens to contain `--`. `routes/dispatch.rs`'s
subdomain-vs-SPA-shell fork and `kb_core::share::classify_cross_link` both
accept either shape (share drops `kb_enc` on a match — a `ShareCtx` is
already single-kb scoped, so only the id matters there).

**Deploy coupling**: the server accepts BOTH grammars; the SPA
(`artifactOrigin`/`isOriginOfArtifact` in `web/src/lib/artifactHost.ts`,
`kb` now a REQUIRED argument, not optional) emits ONLY qualified origins.
Because two same-id artifacts from different kbs are otherwise
indistinguishable by bare origin — exactly the case `isOriginOfArtifact`
exists to guard, the cross-origin `postMessage` trust boundary (#4/#20/
this invariant) — the daemon should ship WITH OR BEFORE an SPA build that
emits qualified links; they already ship in one image, so this is a
sequencing note, not a code coupling. The practical effect: colliding ids
across kbs now resolve to DISTINCT browser origins
(`{kb_enc_a}--{id}.artifacts.<suffix>` vs
`{kb_enc_b}--{id}.artifacts.<suffix>`), so `postMessage` targeting and the
`kb:link-open`/`kb:link-hover` relay (#20) can never cross-wire two
different kbs' same-id artifacts.

*Guest/reader Host amendment (2026-12).* A boundary Host is a runtime-config
name, never hardcoded and never a default (an empty `hostname` mounts nothing).
`OriginConfig::boundary_of` is THE place a request Host is compared with the
reader or guest label, normalised exactly like the stored label. The guest Host
must not sit under `artifact_host_suffix`, so the artifact-origin walk (#7 v2)
can never also classify it. Code and docs use `guest.example.com`.

### 8. `history` table is append-only EXCEPT for `scroll_y`/`scroll_max`/`updated_at` on the latest open row per artifact

New visits INSERT; bumps within the 30-min gap UPDATE `updated_at` on the same
row (idempotent for tab reloads); scroll updates UPDATE the latest open row's
scroll fields. The `history.recorded` SSE fires ONLY on INSERTs (not bumps or
scroll) so SPA subscribers don't refetch on every reload — the `is_new_visit`
flag in `OpenResult` gates the emit; don't push that decision into the route
handler. A page turn that a device reports late is still an INSERT or a bump, but
of the visit of its own time: the row is dated when the page was turned, and a
row that went on since keeps its position and its `updated_at`. A late comment is
the opposite: the comment carries the date it was written, its row here says when
it arrived, so that whatever asks for news finds it.
One exception: a mark by hand on either surface and a page turn on the
reader surface also send it, without an `id` (`history::tell_read`), because
other open lists would otherwise not learn that the state moved. `history_list`
sorts `(started_at DESC, id DESC)` for deterministic
same-second order (tests rely on it).

*Reading places:* a visit can have `source = 'reader'` (a reader link that reads
as the user, #4). Its scroll columns count WORDS, a web row's count pixels, so
neither ever resumes the other. `mark = 'unread'`, or a move of the place on the
reader surface, ends the web visit begun before it: the next web open is a new
row at offset 0 (`OpenResult.place_moved`), or the old visit's scroll offset and
cumulative counters would come back and undo it. A late beacon of that old visit
moves the place only past the furthest point.

*IDEA2 (OL):* a WEB open (`source` omitted or `web`) resumes only a web-class row while a `cli` open still resumes the newest row of any source (without extending a person's visit), so `kb read` (cli row, then the browser) can no longer hide the operator's real visit inside a cli-labelled row that since-visit measures from.

*Guest (2026-12):* unlike a reader link that reads as a user, a guest read,
search or drop writes ONLY the access log
(`kb-guest-access/1`); it never touches `history`, reading progress (#19) or
any `read=` signal.

### 9. `kb share` engine lives in kb-core + takes explicit inputs

- The static-export engine (`kb_core::share`) runs INSIDE the daemon (CLI and SPA
  both POST `/api/kb/{kb}/share`), so it can't reach kb-server state:
  `run_share`/`stage_files` take a `ShareCtx { handle, source_path, suffix,
  live_origin, outbound }` the route assembles from `KbContext`.
- **Filesystem walk from `source_path`** (folder subtree, or single file + its
  relative-asset closure via `share::assets`), NOT index-driven — lance holds no
  CSS/JS/image assets, so an index-only copy ships unstyled.
- **In-share cross-artifact links are relativized on export** — `stage_files`
  rewrites every `/a/<kb>/<path>` permalink and `<id>.artifacts.<suffix>`
  subdomain URL whose target is ALSO in the share to a relative deploy path
  (`share::relativize_links`; ids/paths derived from `doc_rel_path` exactly as
  the indexer does, so NO storage round-trip and it resolves even before
  indexing), so a shared folder is self-contained. `--links warn|absolute`
  governs ONLY out-of-share danglers; the relativize pass runs before
  `prefix_permalinks` so `absolute` only ever bounces danglers.
- **`--local` / `POST /api/kb/{kb}/share/export`** returns the staged bundle
  (scrubbed + relativized) as an in-memory `.zip` — no host backend, no registry
  row, no tokens. The CLI writes the zip (`PATH.zip`) or extracts it into a
  directory; the bytes land on the CLI host, not the daemon (right for a remote
  daemon). Entry page + danglers ride out on `X-Kb-Share-Entry` /
  `X-Kb-Share-Danglers` response headers.
- **Export scrub ALWAYS strips `<template id="kb-prompt">`**
  (`scrub::scrub_export`), regardless of `[outbound]` — a static share is more
  exposed than the daemon.
- **CF/GitHub API tokens come from the daemon's environment** (`[share.*]
  *_token_env`, default `KB_CF_API_TOKEN` / `KB_GH_TOKEN`), never the request/CLI
  (`config::read_secret_env`; kb has no `pass://`).
- **Pages asset hash is `blake3(base64(bytes) ‖ ext_without_dot).hex()[..32]`** —
  follow the code, not Doc 24's prose (which omits the base64 step).
- `ShareBackend` is an enum (Cloudflare / GitHub + `#[cfg(test)] Fake`), NOT a
  `dyn` trait. Live deploy/gate/revoke wire shapes are pinned by an `#[ignore]`
  spike with real creds, not CI.

*Share-a-list amendment (S1, 2026-07-30):* the selection model is now **path
walk OR an explicit ORDERED file set** — `share::stage_file_set(ctx, opts,
paths, index)` takes caller-ordered source-relative paths (a reading list's
enriched entries) and reuses the byte-same pipeline via the shared
`stage_from_file_list` (per-artifact asset closure, scrub — kb-prompt still
ALWAYS stripped — relativization maps, dangler policy, deploy-path collision
stays an explicit error). Order is expressed ONLY by a generated
`index.html` TOC (list title/description/notes, `Section` anchors as
`#fragment`s; `Chapter`/`Selection` link plainly), which is always the
`entry_path`; an artifact claiming `index.html` errors; the TOC is generated
HTML (fully escaped, no scripts, no kb-prompt) and never enters scrub. The
daemon surface is `POST /api/kb/{kb}/lists/{id}/share/export` (tombstoned/
unresolvable entries SKIPPED and reported via `x-kb-share-skipped` entry
ids — never silently; empty resolvable set → 400, never an empty zip); CLI
`kb share --list <id-or-title> --local <path>` (publish flags documented-
ignored, like `--local`); SPA "Share (.zip)" on the list page. Tokens/
scrub/dangler semantics are UNCHANGED — the file-set mode adds selection +
the index page, nothing else.

### 10. Agent-memory recall ranks on rank-position × salience × decay

kb doubles as Claude Code's memory. A memory is an ordinary HTML artifact in a
corpus whose `kb.toml` sets `memory_scope = "global"|"project"`, carrying
`kb-salience` (f32 0..1), `kb-decay` (`slow|fast`), `kb-supersedes` (artifact
id). kb stays **LLM-free** — the agent calls `kb remember`; recall is
deterministic. Lance projects no per-hit `_score`, so `memory::rerank` uses each
hit's position in its corpus list (`1/(60+rank)`) × salience × `exp(−k·age_days)`.
**Decay basis (RA3): the write-time `<meta name="kb-created">`** — stamped by the
ingest route, parsed into the existing `created_unix` column (the `kb-created`
meta wins over filesystem btime in the indexer; non-memory artifacts keep btime),
read by recall as `created_unix.or(mtime_unix)`. Because the timestamp lives in
the source it survives reindex, so a rewrite no longer resets a memory's age (the
old `mtime_unix` basis did); pre-RA3 memories fall back to `mtime_unix` until
rewritten. The recall route's inline decay floor reads `kb_core::memory::
DEFAULT_SALIENCE` (RA1), and `kb recall --no-floor` (`?no_floor=true`, RA-recall)
bypasses that floor for dedup callers without touching `rerank`. **Supersede/forget drop happens
at recall time** inside the pure `rerank`, fed by a corpus-wide `kb_supersedes`
scan — so an old memory drops even when its superseder isn't in the hit window.
**Ingest is write-only** (route writes; watcher indexes once — `Created` bypasses
the dedup gate) with a collision-resistant slug (`<slug>-<unix>[-n].html`).
Memory corpora are discovered at daemon (re)start, not hot-added.
The `/memory` list (`?sort=` / `?cursor=` on the recall route) orders by salience ×
decay alone and never changes what agents get.

**MI-W2 amendment (2026-08) — `scoring_v2`: two additional deterministic
factors, gated off by default; `forget` is now itself a soft-forget
tombstone.** `kb forget` no longer hard-deletes by default: MI-W2.3 makes
forgetting a SOFT tombstone — `kb-status: forgotten` + `kb-forgotten-at`
spliced into the artifact's own source via the existing generic
`meta_edit`/`markdown` splices (the same byte-preserving primitives #12
governs; the memory-specific caller decides which two metas to write, the
generic splice stays general-purpose), then reindexed. A forgotten memory
now stays on disk, still searchable, still census-visible — rather than the
old traceless hard delete. `?purge=true` / `kb forget --purge` still
hard-deletes for the rare case nothing may survive anywhere.

**MI-W5.R amendment (2026-08-08 operator ruling, on W5.1 bench evidence) —
`scoring_v2` split into two independent flags.** The single `[memory]
scoring_v2` flag gated two factors the W5.1 live-corpus bench measured
UNEQUALLY: **relevance** (25 queries, 14 better / 11 wash / 0 worse, 23/25
returning a different id set, +3% mean latency) is strongly evidenced;
**stability** (the FSRS term) was NOT exercised at all — every hit had
`recall_count == 0` because the `memory_recalls` ledger lives in the
sessions corpus, which the probe never loaded, so it remained
fixture-tested only. Shipping one flag that gates both would enable the
unmeasured factor the moment an operator flips the measured one on. `[memory]
scoring_v2_relevance` (`kb.toml`, daemon-wide, **default `true`** — measured,
wins) and `[memory] scoring_v2_stability` (**default `false`** — unmeasured,
pending a bench that loads the sessions corpus) now gate their factors
independently inside `kb_core::memory::rerank_with_policy_scored`, which
takes both as separate bools; `rerank_with_policy` delegates with BOTH
hardcoded `false`, so that entry point's base formula stays byte-for-byte
identical to pre-W2 kb regardless of either flag's default. All four
`(relevance, stability)` combinations are valid and unit-tested. The old
`scoring_v2` key is accepted as a DEPRECATED alias (`Option<bool>` on
`MemorySection`) — if present, it overrides BOTH new flags to its own value
(reproducing the pre-split "one flag gates both" behavior bit-for-bit) and
logs a one-line `tracing::warn!` at parse time, so an existing `kb.toml`
doesn't silently change meaning now that the two replacement flags have
different defaults.

`scoring_v2_relevance = true` (or the deprecated alias) gates a per-corpus
min-max normalized **relevance** factor over the search engine's own raw
score (hybrid `_relevance_score`, BM25 `_score`, or vector `1/(1+distance)`
— whichever the route's query arm produced), computed over the POST-FILTER
survivor set: forgotten/tombstoned/floor-dropped siblings can never skew a
survivor's normalization. This is an MI-W2.R review fix — the first ship
computed the min/max over the raw, unfiltered hit list, so a memory about to
be dropped by the tombstone/`forgotten`/salience-floor chain still
contributed its raw engine score to its corpus's spread, skewing every
survivor's factor. The underlying search queries did not exclude
forgotten/tombstoned docs then (recall's do since RECALLFIT, below), and since soft-forget (MI-W2.3) now
KEEPS those rows in the index rather than hard-deleting them, a forgotten
sibling sitting in the hit list is the NORMAL case, not a rare edge — so the
bug was live on every recall against a corpus with any forgotten/tombstoned
memories, not a theoretical concern. Degrades to a neutral `1.0` when a
corpus can't support a meaningful spread (fewer than two scored hits, a tie,
or no score at all on the empty-query/list_docs timeline path) — never a
divide-by-zero or an arbitrary tie-break. This factor is now ON by default.

`scoring_v2_stability = true` gates an FSRS-inspired **stability**
multiplier applied to the decay factor, derived in closed form from the
memory's own W1 `memory_recalls` ledger (`recall_count`/`last_recalled_at`)
plus salience/decay-bucket/created (Bjork desirable-difficulty weighted: a
recall landing close to the decay/salience floor counts for more).
Monotonic non-decreasing in `recall_count`, and capped so a memory can never
become immortal — a finite multiplier can slow an exponential decay curve
but never halt it in the limit. This factor stays OFF by default (unmeasured
on the live corpus).

Both factors, when their own flag is on, are SURFACED on the
`Scored`/`RecallHit` decomposition independently (never silently absorbed
into `score` alone) — `relevance_factor` is `Some` iff `scoring_v2_relevance`
is on, `stability` is `Some` iff `scoring_v2_stability` is on — so `kb recall
--explain` renders the full arithmetic of whichever factors are active.

`recall --as-of` remains unbuilt — a separate, still-standing ruling, and
MI-W2.3 resolves only ONE of its three original blockers. Forget is no
longer an undetectably-traceless hard delete, but the other two blockers
stand: pin state, salience, and decay-policy are still read as CURRENT
values only (no time-versioned ledger for any of them), so an as-of ranking
would chimera historical content against present-day metadata.

The MI-W2.4c EPOCH HONESTY marker (`KbPaths::tombstone_era_file`,
daemon-boot-persisted, `GET /api/memory/tombstone-era`) backs `kb memory
log`'s supersede-chain walk and `kb diff --between`'s date-resolved diff,
both printing a caveat — in human AND `--json` output — when their window
predates it.

**CT amendment (v0.38, 2026-08-21) — the provenance/verification lane is
SURFACED-NEVER-SCORED, and U3 provenance is now READ BACK.** The
connective-tissue milestone added a family of display-only signals around
recall; every one of them obeys the same law the `Scored` decomposition
established: it may ride the WIRE structs (`RecallResult`,
`MemoryCensusRow`, `MemoryRecalledByRow`, `SessionRecallHit` — all
kb-server display types), but it must be structurally unable to reach
`kb_core::memory`'s scoring types (`RecallHit`/`Scored`) or
`rerank_with_policy*`'s arithmetic. Each is computed strictly POST-rank
over only the returned page, and each has a unit test pinning that a hit
with and without the signal at identical score/rank stays byte-identical:

- **U3 parse-back (CT-A1)**: the five write-time provenance metas
  (`kb-author`/`kb-source-kb`/`kb-source-artifact`/`kb-source-anchor` +
  `kb-session`) are parsed back into four nullable lance columns
  (`ensure_u3_provenance_columns`, lazy `add_columns`, backfilled by one
  reindex) and surfaced on census/recall; the REVERSE read
  (`list_docs_with_kb_source_artifact`, filtered on the (kb,id) PAIR) powers
  `GET …/docs/{id}/memories-from` — "which memories were lifted from this
  artifact". `kb memory expand` (CT-B4) walks the other direction: the
  stored `kb-source-anchor` re-resolves through kb-comments/1's EXISTING
  `fuzzy_resolve_anchor` ladder (never a second heuristic) against the
  origin's CURRENT source; an unresolvable anchor renders an honest line,
  never a guessed passage.
- **`flagged` (CT-C1)**: an OPEN `[kb-flag] <reason>` comment (an ordinary
  kb-comments/1 comment, invariant #6 — no new storage) marks the hit
  `⚠ disputed` on recall and jumps it to the TOP of the triage queue
  (`FLAGGED_URGENCY = 2.0`, deliberately above the 0..1 heuristic scale).
  Resolving the comment clears both surfaces; both read only OPEN flags.
- **`used` (CT-C5, V0037)**: a second deterministic pass in
  `derive_memory_recalls` marks a ledger row used iff a turn STRICTLY AFTER
  the injection explicitly names the memory (12-hex id, or its title at
  ≥ 12 chars — `MIN_TITLE_LEN_FOR_REFERENCE_MATCH`) in authored text only
  (Prose/Thinking/Decision — never tool output, so a grep echo can't credit
  it). EXPLICIT-REFERENCE-ONLY by design: acting on a fact without naming
  it reads as unused; every rendering labels it a lower bound. The
  `scoring_v2_stability` fetch reads `recall_count`/`last_recalled_at` from
  the same table and structurally cannot see `used`.
- **`pos` (MR1, V0041 — SL6, 2026-09)**: the RANK a hit held in the pack
  that injected it (1 = top), an additive nullable `memory_recalls` column
  written from the `kb-recall/1` marker's own `pos=` pair and from nothing
  else. It joins this lane under the same law and for a sharper reason than
  the others: a ledger column recording where the ranker put a memory, if
  it were ever readable by `rerank_with_policy*`, would close a feedback
  loop in which today's ranking is evidence for tomorrow's. It rides
  `MemoryRecalledByRow`/`SessionRecallHit` and `kb memory recalled-by`'s
  `[#N]` marker for DISPLAY only. NULL is a first-class value — a pre-MR1
  capture, a fallback-only parse, or a `pos` outside `1..=99` all read as
  "rank unknown", and nothing infers one from the hit's position in the
  transcript (layout `v2-last` prints the pack reversed, so position is not
  rank and no capture records which layout produced it).
- **`recalled-by` (CT-B2)**: the memory-side reverse of the ledger —
  `GET …/memories/{id}/recalled-by` fans out per invariant #28 (the ledger
  lives with the RECALLING session's kb, not the memory's), each per-kb
  read scoped through the CORRELATED `newest_capture_pred` (#11's
  multi-capture collapse; the correlation target must be the qualified
  `mr.session_id` — an unqualified name silently self-correlates against
  the subquery's own range var). Rows carry `used` since CT-C5.
- **`warns` (CT-C3)**: a memory written with `kb remember --failed` carries
  `<meta name="kb-outcome" content="failed">` (the durable declaration —
  absent means ok, there is never an "outcome: ok" noise meta) PAIRED with
  the `outcome:failed` tag (the INDEXED carrier, slugified to
  `outcome-failed`; gallery-filterable via the existing `?tags=` grammar
  for free). `warns` needs no per-hit lookup at all — `tags_csv` already
  rides both recall projections, so the set is collected during the
  existing fan-out and only APPLIED post-rank.
- **`code_hints` / `drift_open` (CT-C4)**: the memory→code scent, computed
  with NO kb-code call anywhere on the path (the red-team killed a blocking
  cross-daemon call inside the `UserPromptSubmit` hot path). `code_hints`
  is ≤5 distinct path-shaped hints from the kb-LOCAL `code_refs` table
  (issue/external kinds excluded) with `code_hints_total` keeping
  truncation explicit; `drift_open` counts OPEN `[kb-drift]` comments filed
  by the `/kb-verify` sweep (CT-C2) — read in the SAME single
  `.review/<id>.json` load per hit as `flagged` (`fetch_review_marks`, one
  read, both marks). Drift is therefore at most one sweep stale by design:
  sweep-then-flag, never live verification.
- **`?sort=unverified` (CT-E4)**: the agent-hot-human-cold drift meter on
  `GET /api/memory/census` — bucket `(recall_count > 0 AND never opened by
  this user)` first, then `recall_count` DESC, `id` ASC ties. Never-opened
  reads the SAME `reading_latest_for_ids` source the SPA's `read_pct`
  keys off, so the server bucket and the SPA badge agree row-for-row; the
  extra full-id-set fan-out runs ONLY on this branch (the default path's
  IO and ordering stay byte-identical).

`kb why-memory` (CT-B1) is pure CLIENT composition of three existing
endpoints — zero new server surface — and its footer says exactly what its
labels mean ("commit still in history", never "fact still true"). The SPA's
Memory Dossier (CT-B6, `ProvenanceThread`) is the integrator over all of the
above — origin class · currency · attention — and its code-citation
freshness lane (shared with the reader's own staleness line, CT-E3) keeps
four DISTINCT honest states: verified counts, "no checkout pinned", a
server-authored refusal rendered verbatim, and "kb-code unreachable"
degrading to the kb-side-only wording. An unreachable sibling never renders
as "fresh".

**MS amendment (2026-08-30) — recall's DEFAULT scope narrows to the caller's
project; `visible_to` is a new per-id link FILTER, not a score term.** Prior
to MS, `kb recall`'s default was `--scope all`: every turn's recall fanned
out across the whole memory fleet regardless of which project the agent was
actually working in. MS makes the CLI default `--scope auto`, which resolves
to `scope=all` PLUS `project=memory-<slug>` and
`visible_to=<slug>,memory-<slug>`, where `slug` is the basename of the git
MAIN-checkout root — derived via `--git-common-dir` so a linked worktree
resolves to the SAME slug as its main tree (the same worktree-safety
`kb remember`'s existing slug ladder already had, and which MS extends the
ladder to reuse rather than re-deriving). Outside a repo, `auto` degrades to
today's fleet-wide behaviour (plain `scope=all`, no `visible_to`) — a
deliberate compatibility floor, not a narrowing bug. A new `--cwd` flag lets
a caller (the `kb-recall.sh` hook, whose process cwd is not reliably the
project directory) supply the directory the slug is derived from explicitly.
Explicit `--scope all|global|project` is completely unchanged and always
wins over `auto`'s derivation.

Two things are load-bearing about where this narrowing lives. First, **the
narrowing is CLI-side, not route-side**: `GET /api/memory/recall`'s own
default stays `scope=all` with no `visible_to` — every existing direct
caller of the route (the SPA, `kb-code`, any script hitting the HTTP surface
without going through the new CLI default) is byte-identical to pre-MS.
`auto` is a CLI-computed set of explicit query params, not a new server-side
mode. Second, **`visible_to` is a FILTER, applied at the same L7 stage
`for_kb` already occupies, and is structurally unable to touch score** — it
sits on the exact same footing as the forget/supersede drops (#10 body) and
the CT provenance signals above: SURFACED-NEVER-SCORED, computed strictly
post-rank-eligibility, never folded into `rerank`'s arithmetic.

`visible_to`'s pass/fail rule is the deliberate INVERSE of `for_kb`'s, and
the two must not be conflated. `for_kb=X` is a strict allowlist: a memory
with NO link rows at all is treated as INVISIBLE (the existing L7 comment's
"race window" reasoning) — it answers "what is visible to kb X's own
`/memory` page", where an unlinked memory hasn't opted into being shown
anywhere in particular. `visible_to=X,Y` is an opt-out: an UNLINKED memory,
or one linked `*` (global), always PASSES; only a memory linked to a
specific, non-matching kb set is dropped. It answers a different question —
"what should leak into project X's session" — where the default posture for
an ordinary, unlinked memory is that it's everybody's context until someone
scopes it away. Same link data, same L7 stage, opposite default because the
two callers are asking opposite questions; implementing `visible_to` as
`for_kb`'s allowlist inverted-and-negated would silently hide the entire
existing unlinked-memory corpus from every project-scoped recall the day it
shipped.

`GET /api/context` (invariant CT-D1 above) threads the same pair through as
`memory_project=` and `memory_visible_to=`, into the memories lane that was
previously hardcoded `scope=all` — both params absent is byte-identical to
pre-MS context packs; nothing else in the context pack's composition
changes. As with every prior corpus-shaped addition here, a NEW memory
corpus (a new project's `memory-<slug>`) is config-only: a `kb.toml` stanza
+ bind mount + daemon restart, discovered at boot per the `10` body above —
`auto`'s slug derivation never creates a corpus, it only ever narrows or
misses one that a human already declared.

**RECALLFIT amendment (2026-12-30): recall returns usable, matching memories
only.** Four rules decide what may be a candidate; the arithmetic of the score
is as it was.

1. *Filter before the cut.* A corpus gives at most `per_corpus` candidates.
   Transcripts, forgotten memories, the corpus's own superseded ones and those
   the request's link filter hides are left out by the query itself
   (`Storage::recall_rows`, a lance prefilter on both searches and on the
   timeline), so they take no place among them. The later drops stay: they
   cover a memory superseded from another corpus and a row that changed in the
   meantime. A failed read of the links or of the supersede targets excludes
   nothing. `rank` counts the admitted rows.
2. *The sessions corpora are no memory corpora* (`recall_corpora`): every
   corpus with `default_search_category = "memory-session"`, or the one named
   `sessions` when none has it, takes no part in recall, `/api/turn` or the
   pack's memories lane, whatever it holds. Its `memory_scope` stays set: the
   books, the reader and guest grants and the pack's artifact search read it.
3. *A project without a corpus reads the global memories only.* The derived
   scope is sent (or, by `/api/turn`, kept) although no corpus has the name, so
   only `global` corpora answer, and `visible_to` hides memories linked to other
   projects only. This replaces the fail-open of `--scope auto`, except where
   no corpus is `global` (a sessions corpus does not count): recall is
   unscoped there, as before. `--scope all` and an explicit `--project` are
   unchanged.
4. *A match floor, off by default.* `[memory] min_similarity` drops a memory
   that the text search did not find and whose cosine similarity to the query
   is lower. It runs before the relevance factor is normalised, nothing takes
   the place of what it drops, and zero hits is a valid answer. Pinned memories
   obey it: a pin protects against decay, not against being off topic.
   `no_floor` skips it, and a corpus answered from keywords or a request
   without a query never meets it.

The two signals the floor reads are on the wire as `vector_distance` and
`text_match`. They are SURFACED, NEVER SCORED: they join the page after ranking
and `kb_core::memory`'s types have no field for them. The distance is lance's
default, squared Euclidean; kb's vectors have unit length, so the cosine is
`1 - distance / 2` (`cosine_similarity`). An index built with product
quantisation (20,000 rows and more) makes it an approximation.

**MEMCHECK amendment (2026-12-30): what the Memory page reads is a listing.**
`GET /api/memory/triage` answers a pair of double memories as ONE item
(`routes/memory/pairs.rs`): the copy to give up, the copy that stays, and who
would lose the memory. Who gets a memory (`Reach`) follows `visible_to`, not
`for_kb`: no link, or `*`, is everybody, and a project's own corpus is read by
that project only. The links carried over to the copy that stays never narrow
it. `GET /api/memory/groups` puts the rows of the list by the same rule. None of
it reaches recall's scoring, and nothing is forgotten, linked or merged without
a person's answer.

**WRONGMEM amendment (2026-12-31): a shared memory has to be about something
the session is about.** "Unlinked = visible everywhere" let every fact of a
project without a corpus of its own into every other project's turns, and rank
and relevance are per corpus, so the best of the shared corpus always competed
with the best of the project's. On 43 real prompts, 163 of 215 memories shown
were about something else. `kb_core::memory::Asked` now decides for a memory
that is in a global corpus and linked to no project, when the request carries
`visible_to` and a query. It is taken when it is pinned, when its FIRST tag is
one of the closed list `EVERYWHERE_TAGS`, when a tag or a word of the title is
the project's name, or when a word of its tags is in the query (equal, or one
stem with a short ending). A memory without tags of its own is known by the
long words of its title; tags derived from folder names do not count. A new
label for "every project" goes into that list, never into a second rule.

It is a FILTER, on the footing of the forget and link drops: it runs before
scoring, ranks keep their numbers, no factor changes meaning, and no provenance
is read. It is stated, never silent: `left_out` on `/api/memory/recall` and
`/api/turn`, a last line of `kb recall`, and the session-start protocol. It runs
after the cut of `per_corpus`, on purpose: fewer memories, or none, is the right
answer when little fits. `--scope all`, `no_floor`, an empty query and the
listing (`sort=`) never meet it, and a corpus whose pins or links could not be
read is not filtered. `kb remember` and the terminal's Remember box add the
project's name as a tag when the project has neither a corpus nor a kb, or its
own fact would be left out for it. The counts of `[kb-flag]` comments on `/api/memory/triage`
(`flags`) are for a person to read and reach no score either.

**KNOW2 amendment (2026-12-31): the owner may set a memory aside.** A verdict
(`memory_verdicts`, V0056) is an explicit, visible act of the owner that he can take back,
written by the two routes of `routes/memory/verdicts.rs` and by nothing else. `wrong` and
`not_here` are FILTERS on the footing of forget and of links: they act in the `exclude`
list of the query and beside `admits`, before scoring, and beat a pin. `useful` is a mark:
no filter and no score reads it. No signal ever writes a verdict: a flag, a comment, a
count of recalls or an age does not, and a private note never makes or changes one (#6; the
`note` of a verdict is public by design). Verdicts are never counted into salience or rank.
`no_floor` and `with_set_aside` return such rows marked, a search and a look-up find them
marked, and when the table cannot be read nothing is filtered and `degraded` says so.
`not_here` is compared with the project that ASKS (`here`, else the first name of
`visible_to`), never with a corpus: with a `project_slugs` alias two projects share one.
Both sides are written as the slug an agent asks with (`asking_name`: `My_App` is `my-app`),
or a press would be kept under a name nobody asks with. Every surface that can still show
such a row to an agent (`kb recall --no-floor`, `kb context --no-floor`, `kb search`,
`kb show`) says "set aside by the owner" before its title.

A correction (`supersedes`) takes over what its writer did not name: reach, tags,
salience, decay, pin; never the verdicts, and from the web neither the pin nor "every
project" (`routes/memory/correction.rs`). Its Undo is one write of the NEW file: forgotten,
and `kb-supersedes` gone. A plain forget keeps that link, so it still brings nothing back.

**KNOW2-C (2026-12-31).** Only the owner has a verb for it: `kb memory verdict` writes
nothing in the session of an agent (`session_identity::run_by_agent`; the session markers
are not asked, they are in his own shell too) and names `kb memory flag`. A guard against
mistakes, not security. Triage does not ask what he has judged: a set-aside memory is in no
item and no pair, and `useful` drops the dormant and the never-used question alone.

**KNOW2 amendment (2027-01-01): where he says it.** The Knowledge tab of a terminal
(`web/src/terminal/rail/knowledge/`) writes a verdict on a press in an opened row and on
nothing else: "Not useful" alone writes none, it asks which of the two he means, and the
second press of a double click is dropped. Its search never names the session, or kb would
take it for something it gave to the agent. A guessed session is never written into a memory that he saves there.

**KNOW2 amendment (2027-01-01): a judged copy is not lost.** The census gives the verdicts of
each row (absent: unreadable). `kb memory dupes --exact` keeps a copy whose verdict, or words
of his, no other kept copy has, asks `GET …/verdict` once more right before it forgets one,
and stops when a daemon with verdicts cannot give them. It writes no verdict and ranks nothing.

**CARE amendment (2027-01-01): the weekly care proposes, it never acts.**
`plugins/kb-memory/care/kb-memory-care` is an agent-layer program for a timer. It writes with
three commands only: `kb memory flag`, `kb propose`, `kb tell --memories`. At most three of its
questions wait at a time, and one that was brought never comes again. The model it asks has no
tools, hooks or session: it gets text and returns choices among what it was offered, which the
program checks (the older of two goes, by date; nobody may lose the memory; nothing that only
the old one says may be lost), so a hostile text ends as a proposal at most. It calls `kb`
without the session markers of the cache: reading as the session that ran last would mark
memories and posts as served to it. What it files is surfaced like any other flag or proposal and
reaches no score.

### 11. Sessions: `<meta name="kb-session">` is the canonical session id

A "session" is one memory-session artifact (`kb-category=memory-session`) in a
`memory_scope` corpus — typically the verbatim Stop-hook transcript from
`plugins/kb-memory/hooks/kb-capture.sh`. **Canonical-id derivation order
(`parse_session_html_full`): the transcript's own JSONL `sessionId` (ground
truth) → `<meta name="kb-session">` → the `session-<ts>-<sid>.html` filename
regex → stem.** The JSONL wins because a capture-hook bug (`cut -c1-24`) once
truncated the meta + filename to 24 chars (half a UUID), which broke `claude -r`
and desynced the transcript id from the full id `kb remember` stamps — so the
parser recovers the authoritative id from the transcript itself (existing
sessions repair on reindex). `kb remember` stamps the full id on every memory in
a session (read from `~/.cache/kb/current-session`, written un-truncated by
`kb-wake.sh`). One **additive lance column `kb_session`
(Utf8 nullable)**, on every bm25/vector/hybrid + `list_docs` projection so a
memory hit carries its origin session id. The **per-kb `sessions` sqlite
enrichment table** holds the parse-expensive metadata (`session_id`,
`started_at`, `ended_at`, `message_count`, `first_user_prompt`,
`source_relative`), populated by the indexer after each memory-session upsert.
**Cross-kb fan-out at the HTTP layer** iterates `state.kbs` in BTreeMap order
(like `/api/anchors`, `/api/memory/recall`); `memory_count` sums one lance count
per corpus that holds documents, transcripts excluded, kept in memory per index
generation. **Touches scan**
(`extract_touched_ids` — substring scan matching 12-hex ids + source-relative
paths) is cached in the daemon-wide `TouchesCache` LRU keyed `(kb, artifact_id,
mtime_unix)` so the SPA atlas overlay can poll every render without rescanning.

**One file-name key, one writer (v0.45 N4 amendment).** A capture's file name
carries the session key `sanitize_sid` (Rust) = `hook_sid_key` (shell): a plain
id (ASCII alphanumerics and `-`, at most 80 bytes - every UUID) is its own key,
any other id is `{prefix<=48}-{16 hex of sha256(raw id)}`, so distinct ids never
share a file (the old `tr -c ... | cut -c1-80` form mapped `a_b`/`a-b`, or ids
sharing an 80-char prefix, to one file and one overwrote the other). A golden
table is pinned on both sides. `find_existing_capture` reuses a clean-named file
unless its embedded `sessionId` names another session, and reuses a pre-v0.45
lossy-named file ONLY when its embedded id equals the raw id - in place, never
renamed (the filename ts is `started_at`). Every harness capture goes through
`kb sessions capture` (`--stamp` names a NEW file with the session's true start
time); the five adapters no longer write HTML and spool the translated,
unscrubbed JSONL privately on failure (`hook_adapter_land`), the harness riding
the `adapter-meta` record (ladder rung 1).

**Multi-capture: read the NEWEST capture, never the union.** A long session is
captured at *every* Stop, so one `session_id` accrues many `sessions` rows (one
per capture, each a distinct `artifact_id`; on a busy day a single session can
have 20+). The newest capture is a SUPERSET — each capture re-parses the full
transcript-so-far. The write side is per-capture (`*_replace` keys on
`artifact_id_session`); every READ that aggregates by `session_id` MUST collapse
to the newest capture or it double-counts. Concretely:
`sessions_get`/`sessions_get_many` take the newest row
(`ORDER BY started_at DESC, artifact_id ASC LIMIT 1`); `sessions_list` and all
four `*_for_session` detail queries (files/decisions/commits/research) filter
`artifact_id_session = (that newest-capture subquery)`; the funnel + research
rollup scope their `COUNT(*)` the same way (a bare join inflated the per-query /
per-stage event totals N×, while `COUNT(DISTINCT session_id)` was always fine).
A read joined on the bare `session_id` is the bug — it re-lists every file /
decision / search once per capture (the "repeated edited/created (N)" inflation).

*PF-R1 amendment (V0040, 2026-09-03):* the newest-capture pick is now
MATERIALIZED as `sessions.is_newest` — same contract, precomputed at write
time instead of re-derived per read. `newest_capture_pred` still exists and is
still the one sanctioned cross-table answer, but it now emits a flag lookup
(`s2.is_newest = 1`) instead of re-sorting the capture group; self-referential
sites read the column bare. The tie-break is unchanged and lives in exactly
two places (`recompute_is_newest` + the V0040 backfill):
`ORDER BY started_at DESC, artifact_id ASC LIMIT 1`. Maintenance is
TRANSACTIONAL, in the same tx as any mutation that can change which capture
is newest — `sessions_upsert` (including the prior-group re-derive when a
reindex repairs a truncated session_id), `sessions_delete`, and the
`sessions` step of `cascade_delete_doc` (delete of the newest promotes the
next); `cascade_relocate_doc` needs nothing (it rekeys `artifact_id` only —
test-pinned). Never maintain the flag from a background job, and never write
`is_newest` directly outside `recompute_is_newest`: the UNIQUE partial index
(`sessions(session_id) WHERE is_newest = 1`) is a live assertion that
double-flagging fails the offending write instead of silently reintroducing
the double-count this whole section exists to prevent. This also structurally
retires the MI-W1.A self-correlation bug class — a bare flag has no
correlation target to get wrong.

*Segmented-capture amendment (v0.46):* the unit every read aggregates stays the `session_id`. (CAPSEG, 2026-12: Claude Code transcripts use this same chain - see the end of this paragraph.) A harness session whose translation outgrows the segment target is captured as an ORDERED CHAIN of ordinary sessions: part 1 under the bare raw id, part k>=2 under `<raw id>-p<NN>`. Each part has its own canonical id, capture(s), `is_newest` group and `*_for_session` rows. The chain is two additive nullable columns (`segment_of`, `segment_idx`, V0045) that are SURFACED, never scored, and never joined on by a per-session read. count/prev/next are derived at read time. Frozen parts are captured once and not recaptured, so the multi-capture newest-superset rule still holds WITHIN a part. ACROSS parts the slices are DISJOINT: event totals sum, and only a count of logical sessions groups by `COALESCE(segment_of, session_id)`. Cuts are planned over the harness leaf chain at a legal user boundary (a user message the adapter's translation emits; a tool call never straddles one because omp records no user message between a call and its result, and a call still unanswered at a user message was abandoned), deterministically and LLM-free, on raw bytes (16 MiB target). `landed` is recorded only on rc 0. CAPTURE_MAX_TRANSCRIPT_BYTES and the refuse-never-truncate rule are UNCHANGED: segmentation is how an adapter produces a bounded translation, not a size-based skip. *CAPSEG (2026-12):* Claude Code joins the chain with NO new schema: `kb sessions segment-plan --harness claude` plans BYTE-CONTIGUOUS slices of the transcript (so the parts concatenate back to the source exactly), cut only before a human prompt on the live `parentUuid` chain - never mid-record, never between a `tool_use` and its `tool_result`, no hard cut - and `kb-capture.sh` lands them under the existing per-transcript capture lock: part 1 keeps the bare id and carries no header, part k>=2 is `<id>-pNN` behind one `adapter-meta` header (`segmentOf`/`segmentIdx`) that `kb sessions recover --chain` drops, so the chain reproduces the original JSONL byte for byte; a closed part is landed once (keyed first uuid, last uuid, line count) and only the open tail is re-landed; an existing whole capture converts by re-landing part 1 first. A frozen part is kept while the cut behind it is legal, also after the cut rules change (the planner pins the checkpoint's parts); a part that cannot be kept is dropped BEFORE any part is landed, so parts never overlap, not even in an interrupted pass. The reads that name one conversation (`GET /api/sessions/{id}/view` with its `turns` windows, conversation and Find projections, and the card's stats lane) join the contiguous parts 1..k of ANY member id and hand ONE document to the one interpreter (`session_view`), so turn ids, ordinals and totals are the unsegmented transcript's; omp chains get the same read. Counts and event totals are unchanged (parts stay disjoint). The over-cap refusal (CAPFIX) therefore fires only when segmentation is impossible; the cap itself is not raised and `--allow-oversized` is never passed.

The read-side shape of that amendment (SEG-A, V0045; nothing emits parts yet —
the adapter and the planner verb are later PRs, so a corpus with no
`segment_of` is byte-identical on every wire): *counts that mean "sessions"*
group logically (`COUNT(DISTINCT COALESCE(segment_of, session_id))` in the
folder facet, projects stats + harness mix, research-rollup `sessions`, the
funnel's `*_sessions`, the funnel `commented` input, the ledger's
`totals.sessions`, recall-coverage's session count and live-registry
exclusion), while every event sum (tokens, edits, commits, tool calls) stays a
plain sum over newest captures. Recall coverage (route, SLO indicator and the
`kb doctor --hooks` census) is over MAIN sessions: a subagent capture
(`root_session_id` set) is counted apart and enters no ratio. Capture-grain counters (the recall census,
`kb doctor --hooks`) deliberately stay per part. `GET /api/sessions` shows
every part (additive `segment_of`/`segment_idx`/`segment_count`, all absent for
an ordinary session); `?collapse=logical` is opt-in and a pure SQL WHERE term
so the keyset cursor stays coherent. Reads keyed on the RAW id widen at READ
time only — `memories`/`memory_ids`/`recalls` and `memories-from` (head
artifact only) cover the chain, a part asked by its own id reads just itself,
and the widening is surfaced-never-scored (it changes which rows a read
lists, never a ranking input). A live serve is stamped with the RAW id while
later turns are captured under part ids, so `served_uncovered_pred`, the
write-time retire in `memory_recalls_replace`, and the last-capture serve
reclaim all look across the chain. `by-commit` names `segment_of` on each match
and accepts `?session=` (a trailer's raw id) to find the part that holds the
commit. The live-status Tier-0 rebuild groups parts into one row under the raw
id. `session_id` stays the only key a per-session child read joins on.
The ledger's `totals.sessions` is a logical count while its per-day `sessions` arrays stay per part (and context-pack, daycard, timeline and echoes likewise count parts), so summing the day arrays exceeds the total by design.
Segment keys are untrusted transcript content: `segmentOf`/`segmentIdx` are honoured only when `segmentOf` differs from the record's own `sessionId`, that `sessionId` is `<segmentOf>-p<NN>`, and `segmentIdx` (>= 2) equals `NN`; otherwise both are ignored (debug-logged) and the session reads as unsegmented.
*Rollback:* V0045 bumps the refinery epoch, so an older binary REFUSES a
migrated volume (`refuse_if_volume_ahead`, the same guard that made the
13.5 h kbc outage loud) — see docs/self-host.md "Rolling back across V0045".

*Evidence amendment (OL IDEA3, 2026-10-30):* `sessions.evidence_json` (V0046) holds the closed-grammar checks a capture ran: which test/lint/build commands the MAIN transcript's Bash calls made (`kb_core::sessions::checks`, no in-daemon LLM; a CLOSED runner table, wrapper strip and shell splitter, an unmatched command is simply not a check), in what order relative to its counted edits (Edit/Write/MultiEdit/NotebookEdit tool calls; edits to agent bookkeeping or scratch paths are counted as ignored, edits made through Bash or by subagents are not seen), and how they ended. An outcome is `pass`/`fail` only when the exit status speaks for the check (a pipe, `||`, `;` or `&` hides it), a harness exit tier exists (claude and codex; the other four fall to the output grammar), a background run was settled by its `<task-notification>`, or a per-runner output marker decides; everything else is `unknown` with a stated `why`, never `passed`. The verdict (`verified`/`failing`/`unconfirmed`/`stale`/`unchecked`/`no_edits`, plus `not_extracted` for a NULL or unreadable column) and its one sentence are DERIVED at read time by `checks::summarize` and are SURFACED, NEVER SCORED: never the R1 digest, the `code` lane, a sort key, a filter, or a recall/recollect/inbox term (pinned by `checks::tests::no_ranking_module_reads_session_evidence`, `sessions_list_order_ignores_evidence` and `digest_ignores_check_tracking`). The column rides the `sessions` row, so the artifact-id lifecycle registries already move and delete it and the newest-capture rule needs no extra scoping. A gh-checks run counts as after the last edit only if a push came between (CI checks the pushed head). *Rollback:* V0046 bumps the refinery epoch — see docs/self-host.md "Rolling back across V0046".

*SESSION CARD (A3):* `GET /api/sessions/{session_id}/card` serves one
derived read model (`kb-session-card/1`) over the existing per-lane
readers, scoped to the NEWEST capture via `sessions.is_newest` (PF-R1) —
never a persistence, never a new reader. Every lane degrades on its own
with `available: false` + a `reason` and a `tracing::warn!`, never a 500
(drop-on-error, #28); the card is SURFACED, NEVER SCORED — no ranking
module reads it and the V0047 lineage columns it carries
(`parent_session_id`/`root_session_id`/`project_slug`) are shown, and
`project_slug` also says which project a session counts to (the amendment
below), but none is a rank, sort or filter term of any ranking module (pinned by
`checks::no_ranking_module_reads_session_evidence`'s `card::` /
`SessionCard` needles, `lineage::no_ranking_module_reads_session_lineage`'s
`child_count` needle, and the FXA3 checks.rs `child_count` needle). No
transcript BODY or raw turns ride the card
(stored, capped, derived fields only; reading stays in `session-view/1`
anchors). Lineage turns `collapse` into shape: `GET /api/sessions`
gains a closed `tree=collapsed|flat` param (collapsed is the default;
an empty value aliases it) — the omp subagent flood hides behind its
roots) and a per-row
`child_count` that uses the ONE card predicate (a root counts its whole
flood, any depth; a non-root counts its direct children), so list and
card agree on the number for every row including mid-tree nodes (a child's own
counts are never summed into its parent); omp
resume commands target the tree ROOT (`root_session_id`, else the
segment head, else the row's own id) on every surface (`GET /api/sessions`,
the detail route, the card's `summary.resume`, and live-status registry
rows resolved through `sessions_root_of`). *BACKLINE (2026-12):* the card's
`summary.resume_in_folder` is that command with the folder of the SAME session
(`cd '<folder>' && claude -r <id>`), Claude only, sent only when
`terminal.admitted`; `resume` itself never gains a folder (it is held equal to
what kb-term starts), and neither the live-only card nor the live-status scrub
floor carries one. The CLI prints the daemon's
`text` verbatim and never renders a lane (`kb sessions card`; the
slate-digest precedent). The `terminal` lane is
registry-derived (`terminal_lane`: `{available: false, reason: "terminal disabled"}`
with the tier off, `"not running in kb-term"` with no bound terminal, else the
bound term id, harness, state and `admitted`, with `via: "root"` for a child
resolved to its tree root); the card gives agents and the
CLI no attach or type surface. *FUWEBOPEN (2026-11):* a sid with no capture row
but a live-registry row answers a LIVE-ONLY card (`capture_pending: true`,
skip-serialised when false so capture-backed cards stay byte-identical;
registry-derived summary/live/terminal under live-status's forced scrub floor,
every capture-backed lane `available: false` / `no capture yet`, nothing
persisted); a sid neither knows still 404s. Pinned by
`kb-server/tests/http_extra/session_card.rs` (newest-capture scoping,
byte-identical repeat reads, per-lane degradation, no transcript body,
parent/child non-summing, 120-child paging, single-slate reads, tree
default/cursor/child_count over HTTP) and `kb-cli/tests/cli_http/
session_card.rs` (verbatim-text CLI contract). The kb-session-work/1
work grouping is a surfaced-never-scored read over the same lineage
columns, slate structure and job rows.

*Which session came from which (V0054, 2026-12-30).* One record, `kb-session-link/1`,
and one reader, `kb_core::sessions::links::resolve`: the ledger of the acts (#6) says
what, who and when; the files say where the two part (`origin_*` on the `sessions` row,
because Claude Code and omp delete their files). A session has at most ONE origin. A
link is a pointer the tool itself wrote, or messages the two really share (same key AND
same time, so one equal short omp id is none); the same first words, the same folder or
the same minute are never one. What is not known is absent, never guessed. A later
capture that lacks the fact erases nothing. `/clear` and a `/resume` into a session that
exists are no links. `origin` and `ways` are on the list, the detail, the card, the brief
and the terminal rows, and `continued_from`/`continued_in` are filled from the same
record. Never in `parent_session_id`/`root_session_id` (those mean a helper, and a
parent alone who started a run), and
SURFACED, NEVER SCORED (`links::no_ranking_module_names_the_links`). The start beat's
`came_from` (omp) fills the gap before the first capture. *Shown (2026-12-30):* the words
are one module (`web/src/lib/sessionWays.ts`) and the parts one pair (`components/sessions/
WaysLine.tsx`, `WaysBlock.tsx`): a new place takes them, it writes no sentence of its own.
Where two part inside a conversation is `ways_at` of `/view` (`routes/session_ways_at.rs`),
derived per read, a point that is not known left out. One row or result for a conversation
is put together after the order is made.

*Shared history counts once (V0055, 2026-12-30).* Another way of a conversation is a
COPY of it, so whatever puts sessions together has the common part twice unless it asks
`kb_core::sessions::shared`. The rule: a session's own stored figures never change; a
read that SUMS or ATTRIBUTES (folders, projects, ledger, work, changes, usage by session,
the author of a document, by-commit) gives the common part to the older session, and to
the oldest one still saved when that is gone, so nothing is ever counted zero times.
Equal message keys decide (`shared_json` on the `sessions` row: figures and paths, no
message text), never a time or a guess; what was not compared counts in full. A search
puts the ways of one conversation together AFTER ranking: no score changes, the order
between conversations stays, and a way that is not shown as a row is named by the one
that is. The sessions list folds nothing. A new read over several sessions asks
`Shares` before it adds.

**Episodic-memory retrieval (R0–R5).** Sessions are an *episodic* memory the
agent PULLS on demand — distinct from the curated *semantic* memory (`kb
remember`/`recall`), which it pushes every turn. Load-bearing constraints:

- **Transcripts never appear in default search or recall (R0).** A
  `memory-session` row is internal episodic data: `routes/search.rs`
  `Filters::keep` drops it (unless `?category=memory-session` opts in) and runs
  unconditionally on BOTH search paths (the federated path no longer gates
  `keep` on `has_filter`); the recall fold (`routes/memory.rs`) skips it before
  scoring, on the query AND empty-query (`list_docs`) paths. Done in the route
  layer (proven post-filter), not lance — `memory_scope` is untouched and
  `SessionCaptureHook` is category-driven, independent of it. Shared const
  `kb_core::sessions::MEMORY_SESSION_CATEGORY`.
- **The RANKING surface is a deterministic DIGEST; the EVIDENCE lane is
  BOUNDED full text (R1, split 2026-07-21, capped 2026-07-22).** For a
  memory-session row, the indexer's `prepare_doc` replaces `fields.body` +
  `fields.body_text_excerpt` with
  `sessions::session_digest(&parse_session_html_full(...))` — title + first
  prompt + decisions + research queries + commit subjects + touched basenames +
  cwd/branch — so everything that EMBEDS, chunks (SQ5), or excerpts stays
  digest-led (retrieval on meaning, not transcript scaffolding). But
  `fields.code` (the `pre code, pre` parser field — an FTS column that appears
  in NO read projection) is NO LONGER cleared: it carries the verbatim
  main-transcript text plus the sidecar-text block, so BM25 — `/api/search`
  keyword mode, the hybrid BM25 arm, and recollect's candidate pool — finds
  any exact token that ever appeared anywhere in a session. The vector arms
  never see it (a BM25-only lane, operator-ratified 2026-07-21:
  exact-identifier recall was the pain; digest-led semantics is the point).
  **`code` is a BOUNDED evidence lane, not unbounded**: the first ship left
  the main-transcript portion completely uncapped (only the sidecar-text
  block had its own per-agent budgets), and on the live 916-row sessions
  corpus the corpus-wide sum of `code` bytes exceeded Arrow's `i32::MAX`
  (~2.147 GB) ceiling, panicking `lance`'s `interleave_bytes`
  (`arrow-select`'s `interleave.rs`, hit via `upsert_docs`'s `merge_insert`
  path — a small table fits inside one physical batch, so the whole corpus's
  `code` bytes land in one `interleave` call) on `kb reindex` and then on
  every subsequent `kb recollect` call. Fixed 2026-07-22:
  `sessions::truncate_code_field` caps the WHOLE `code` field (main
  transcript + sidecar-text combined, one guard) to
  `sessions::SESSION_CODE_FIELD_CAP_BYTES` (32 KiB/row) post-parse, in
  `prepare_doc`'s memory-session branch — head-60%/tail-40%-truncated around
  a marker line reporting the dropped byte count, UTF-8 char-boundary-safe.
  No entity-escaping step (unlike the sidecar-text scheme): at this point
  `code` is already HTML-UNESCAPED plain parser output (`.text()` over
  html5ever's decoded DOM) and is never re-serialized back into HTML, so
  there's no entity-boundary concern, only a byte-boundary one. Sizing: at
  32 KiB/row the corpus-wide ceiling is only reached at ~65,536 (2^16) rows —
  today's corpus is ~1.4% of that; even at 32,768 rows (2^15, well past "low
  tens of thousands") the worst-case sum is exactly 1 GiB, half the ceiling.
  The raw transcript on disk is untouched (#27) — `code` is an
  index-time-only derived field, never written back to the artifact. Backfill
  = `kb reindex --kb <sessions-kb>`.
- **Retrieval is pull-only, two verbs.** `kb why <file>` (`GET /api/why`) is a
  structured JOIN over `session_files`/`session_decisions`/`session_commits`
  (basename-matched, exact-vs-fuzzy by path alignment, batched session lookup,
  capped) — zero new index. `kb recollect <q>` (`GET /api/sessions/recollect`)
  is federated hybrid/BM25 over the R1 digests, re-ranked by
  `sessions::recollect_score` = `rel × recency_decay` (gentle 365-day
  half-life). **Success/error are SURFACED fields + near-tie-breakers, NEVER
  score terms** — a stronger digest match always wins (golden-pinned).
  **Staleness is a query-time SURFACED signal (age + `stale` flag), never used
  to drop a hit** (#27: episodes are immutable evidence, discounted not
  deleted). `project`, `folder`, `since` and `harness` decide in sqlite
  (`Db::sessions_in_scope`, newest captures; a period fits when the session's
  span touches it) which captures may answer BEFORE any is counted, and a
  helper counts as its root; an answer that stopped short says `more_not_read`,
  never a total. Both advertised once at SessionStart (`kb-wake.sh`), never
  per-turn-injected. (The POINTER amendment at the end of this entry narrows
  that to episodic SUBSTANCE and sanctions one bounded pointer lane.)
- **Insights are more child tables, deterministically parsed (R4/R5).**
  `session_research` (V0020) records kb/web searches, subagents, skills, plan
  spans — extracted from the SAME `tool_use` loop, "detected not ground truth"
  (#10), golden-pinned per block shape, cascade-deleted in `sessions_delete`.
  The session↔comments link (`GET /api/sessions/{sid}/comments`) is a
  computed-on-read JOIN (no edge table): in-corpus `target_artifact_id` →
  `review::load` (never parsing `.review/*` by hand, #6), fanned out (#28).

*Document links (2026-12):* where a session file leads is stored on its
`session_files` row at ingest, by `sessions::locate` ALONE (the transcript view
and `kb sessions relink-files` call the same function). A path that lies under
no corpus is tried through `[host_paths]`; matching is by path component and the
longest folder wins. The stored link is a cache of (path, cwd, mounts), so a
change of the table or of a corpus folder needs `relink-files`, which only the
storage actor writes. `in_corpus` says that a path lies under a corpus, NOT that
a document exists: draw a link only from a resolved `source_relative`. The
reverse lookup matches `target_kb` AND the id, because ids collide across
corpora. `written_by` and the card's `documents` are computed at read time and
surfaced, never a rank, sort or filter term; a session capture never has a
`written_by`. The card's `files.left` (KEEPPLANS) is the same kind of field: the
Markdown and HTML files the transcript says the session MADE
(`kb_core::sessions::left`), below its folder and in no corpus. It is named from the
capture, so it never says that a file is still there. A copy that was kept answers
`written_by.how = kept`, found by its place (`filestore::session_of_document`).

**Wave-0 amendment (kb-code program, 2026-07-18) — the capture envelope is a
split contract, and the session↔commit join is exact going forward.**
`kb sessions capture` (Rust, `crates/kb-cli/src/commands/sessions_capture.rs`;
`kb-capture.sh` shells out to it, bash heredoc kept as permanent fallback)
writes the same `session-<ts>-<sid>.html`: the `<pre>` transcript block stays
**byte-identical** to the historical heredoc (`recover_jsonl_from_capture`
reads only `<pre>` — round-trip safety is the invariant), while new blocks are
**additive after `</pre>` and absent when empty**: `<script type=
"application/json" id="kb-session-commits">` (one capture-time `git show -s` at
the record cwd resolves, per detected sha, `sha_full`, true subject, author,
parent count, and existing trailers — best-effort, `resolved=0` on
missing repo/unresolvable sha; old captures keep transcript-detected values,
`resolved=0`) and `<script … id="kb-session-subagents">` (the
`<sid>/subagents/agent-*.jsonl` sidecar walk, non-recursive so workflow
journals are excluded; 256 KB cap, truncation-flagged). Enrichment prefers the
blocks and falls back to transcript-only parsing. Three additive migrations —
**V0024** (`sessions.subagent_count/tokens/tool_calls/files_edited/
launched_unstatted`: sidecar-primary when the digest block exists — async
agents counted — parent `toolUseResult` sync-only fallback; launched-unstatted
kept separate so zeros never masquerade as "no subagents ran"), **V0025**
(`session_commits.sha_full/repo_root/resolved/author/parents/trailers`),
**V0026** (`session_files.via_subagent`, main-thread rows win on
`(path, action)` collision). The **`Kb-Session:` trailer**
(`plugins/kb-memory/hooks/git-dispatch/`, per-repo `core.hooksPath`
dispatchers, fail-open, source-arg gated, `$CLAUDE_CODE_SESSION_ID` primary /
repo-keyed marker fallback) makes future joins exact; the reverse lookup is
**`GET /api/sessions/by-commit?sha=`** (≥7 hex chars, prefix on `sha` and
`sha_full`, newest-capture-scoped, #28 fan-out) plus the flat bulk feed
**`GET /api/sessions/commit-map`** for external join precomputation (kb-code).

**W0.6 amendment (2026-07-21) — sidecar conversation text rides the
envelope.** A third additive tail block, `<section
id="kb-session-sidecar-text" hidden>` (one `<details
data-kb-sidecar-agent="<agent_id>"><summary>…</summary><pre>…</pre></details>`
per agent, sorted by agent_id), inlines each sidecar's raw JSONL:
truncate-then-escape (same 3-entity scheme as the main `<pre>`, so entities
never split; over-budget agents keep head 60% / tail 40% of their budget
around one fixed marker line), deterministic budgets
(`SIDECAR_TEXT_AGENT_CAP_BYTES` = 2 MiB raw, `SIDECAR_TEXT_TOTAL_CAP_BYTES`
= 8 MiB raw charged by actual use — rendered size may exceed by the
entity-expansion factor), absent when the session has no sidecars, and
byte-identical replacement (`replace_sidecar_text_block`) so
`--refresh-subagents`' NoChange no-op holds across the whole block pair. It
is a SEARCHABLE-EVIDENCE block, not a resumable transcript: round-trip
(`recover_jsonl_from_capture`, export/rehydrate) still reads only the FIRST
`<pre>`, and `subagents/workflows/**` stays excluded from the sidecar walk.
Written by `kb sessions capture`, the plain `kb import claude-history`
backfill, and `--refresh-subagents`, all from one shared sidecar walk.
*v0.48 SC:* that walk STREAMS each `agent-*.jsonl` once (line by line; the
digest parse and the secrets scrub ride the same pass) into a
`kb_core::sidecar_spool::SidecarSpool` that keeps only the scrubbed text's
exact length plus the head/tail windows a render can use, so capture memory no
longer scales with total sidecar bytes. The scrub is chunked only at a
`\n{` boundary (no secrets pattern can match across one — see
`SecretScrubStream`) and runs on the FULL text before any cut, so output, the
`truncated N bytes` marker, the redaction count and the digest are
byte-identical to the old read-whole pipeline (pinned by golden tests);
scrub CPU stays O(total sidecar bytes) on purpose, because the marker and the
budgets depend on every agent's exact scrubbed length.

**W0.6 fix amendment (2026-07-22) — the `code` FTS column is capped, not
unbounded.** The same commit that stopped clearing `fields.code` for
memory-session docs (above) left the MAIN transcript portion completely
uncapped — only the sidecar-text block above had its own per-agent budgets.
`code` is an Arrow `Utf8` column (`i32` offsets); `lance`'s
`interleave_bytes` (hit via `upsert_docs`'s `merge_insert` when re-upserting
matched rows — `dataset::write::merge_insert`'s `interleave_batches`)
accumulates a RUNNING TOTAL of bytes across every row folded into one merged
batch and panics past `i32::MAX` (~2.147 GB) — a corpus-wide cumulative
ceiling, not a per-row one. The live 916-row sessions corpus's uncapped
`code` column exceeded it, panicking on `kb reindex --kb sessions` (which
produced the oversized column) and then on every subsequent `kb recollect`
call (`ensure_fts_index` re-scans on its route). Fixed by
`sessions::truncate_code_field`, capping the WHOLE `code` field (main
transcript + sidecar-text combined — one guard is simplest and is what
actually bounds the corpus-wide sum, regardless of the row's internal mix)
to `sessions::SESSION_CODE_FIELD_CAP_BYTES` = 32 KiB/row, applied post-parse
in `indexer::prepare_doc`'s memory-session branch: head-60%/tail-40%
truncation around a marker line (mirrors the sidecar-text scheme's shape),
but with NO escape step — `code` at this point is parser output
(`.text()`-collected, already HTML-unescaped by html5ever) that's never
re-serialized into HTML, so only UTF-8 char-boundary-safety is needed, not
entity-boundary-safety. Sizing keeps `rows × cap` safely under the ceiling
even at "one giant interleaved batch" worst case: the ceiling is reached
only past ~65,536 (2^16) rows; at 32,768 rows (2^15, well past "low tens of
thousands") the worst case is exactly 1 GiB, half the ceiling. Lance-batching
finding (investigated, not patched): `lance`'s scan/index batching
(`LANCE_DEFAULT_BATCH_SIZE`, default 8192 rows) is ROW-COUNT-based, not
byte-size-based, and is a process-wide env var — no batch-size knob is
exposed on the `FtsIndexBuilder`/`merge_insert` call sites kb-core uses, so
it's not a targeted, safely-scoped lever from here. The per-row byte cap is
the correct fix regardless: it bounds the corpus-wide sum even if lance ever
batches the *entire* corpus into one `interleave` call (the observed
failure mode, since 916 rows already fit under lance's own 8192-row
default).

**All that was said (2027-01-01, `[sessions] everything_said`, off by default).** The
cap above stays; all that was said, the middle of a long conversation too, is in an index
of its own, `<state>/<kb>/said.db` (sqlite FTS5 and the messages in zstd blocks,
`kb_core::storage::said`; filled by `kb_server::said`). What holds it together:
- `routes::past_text` takes what was SAID from it, lines, turns and times, and opens no
  capture for that. It asks no clock for a phrase, so a conversation that has it is never
  behind scattered words nor "not read in time". Only what tools said is read in the
  captures, after it and within `READ_BESIDE`, and not at all when phrases fill the list.
- It is in no ranked search, no digest, no recall and on no reader or guest Host (R0
  stands). A line is scrubbed again on the way out, its session must still have a row, and
  a capture that is now smaller than the index knew it is read instead: text that was
  taken out of a file must not come back from here.
- It has what people and agents wrote, after the secrets scrub: no tool text, no thinking,
  nothing kb handed over. A helper with a session of its own is in the capture of that, and
  in its parent's only when that session has none.
- It is derived. One task compares the newest capture of each session
  (`sessions_link_captures`) with the size and times of its file; a new, replaced, deleted
  or rescrubbed capture is that same comparison. So it is in none of the three lifecycle
  lists of #2 ON PURPOSE: a cascade that forgets it loses nothing. It never goes into
  `index.db`, has no migration (another `VERSION` = made again) and is in no backup.
- A deleted FTS5 row leaves its words in the file, a deleted block stays in the journal.
  Whatever takes a message out owes a `clean` (merge, overwrite, empty the journal), which
  is remembered in the file itself; without it `kb sessions rescrub` would leave the secret on the disk. Switched off, the
  file is deleted, because nobody would take a word out of it any more.
- Until every old capture is in it as it is now, or while it takes nothing (a full disk),
  the answer says so (lane `said` in `degraded`). A damaged file is thrown away, also
  when only a search met the damage; one that is only busy or has no room is not.
- People, runs, conversations of one request and helpers have places of their own in its
  answer (`SaidAsk::most`), so a flood of one sort hides no other. A question reaches no log, not even in an error of sqlite.

**Canonical-join corollary (2026-07-21).** The trailing-dash incarnation of
the capture-hook meta bug (jq's newline → `tr` → `<sid>-` on 804/804
artifacts) proved the lance `kb_session` column can lie corpus-wide while
sqlite stays clean — recollect returned `{"sessions":[]}` for every query
because its lance→sqlite join keyed on the meta value. The rule going
forward: **lance `kb_session` is a display/filter HINT only; any join that
needs a session's identity resolves artifact_id→sqlite**
(`StorageMsg::SessionsGetByArtifactIds`, SC4 read lane — the `sessions`
table's PK is `artifact_id` and its `session_id` is JSONL-recovered).

**R0 single-kb opt-in default (2026-07-22).** R0 (above) is correct-by-
default for `scope=all` — federated search must not get polluted with
transcript noise across every corpus on the daemon — but is bad UX once a
user has directly scoped to the sessions kb itself: they'd have to know to
type `?category=memory-session` on every query. `KbConfig`'s per-kb
`KbSection` gained a field sibling to `memory_scope`,
`default_search_category: Option<String>` (`crates/kb-core/src/config.rs`,
`#[serde(default)]`, TOML `[kb.sessions] default_search_category =
"memory-session"`), threaded to the runtime `KbContext` exactly like
`memory_scope` is (`crates/kb-server/src/state.rs` / `lib.rs`) and exposed
read-only on `GET /api/kbs`'s `KbSummary.default_search_category`
(`routes/kbs.rs`) so the SPA can offer a "make searchable by default"
affordance and explain why a kb's transcripts already show up unprompted.
`routes/search.rs`'s single-kb `get` handler (the `scope=one` path, resolved
AFTER the `scope=="all"` branch has already returned to `federated_search`)
mutates the freshly-built `Filters` — `if params.category.is_none() { if let
Some(default_cat) = &ctx.default_search_category { filters.category =
Some(default_cat.clone()) } }` — so an absent `?category=` behaves exactly
as if the caller had typed the configured value (it also satisfies the R0
gate in `Filters::keep`, since `self.category` now equals
`MEMORY_SESSION_CATEGORY`). An EXPLICIT `category` param — any value,
including literally `memory-session` — always reaches `Filters::from_params`
unchanged and is never overwritten; the default fires ONLY on true absence.
**`scope=all` is completely unaffected**: `federated_search` builds its one
shared `Filters` from `Filters::from_params(params)` alone and never reads
`ctx.default_search_category` for any corpus in the fan-out, so R0 stays
default-exclude there regardless of whether a participating kb has the
field configured (`default_search_category_does_not_leak_into_scope_all`
pins this: a kb WITH the default set still has its memory-session rows
excluded from a `scope=all` query with no explicit `category`).

**Naming the sessions corpus (SESSFIND).** A single-corpus search of the
sessions corpus includes transcripts. The corpus is the one with
`default_search_category = "memory-session"`, or a kb named `sessions` (the
same test the recall and turn routes use to find the ledger). Without the
configured default, transcripts are let through next to the corpus's other
documents rather than narrowing to them. A federated search never does this.
`recollect` shows a matching sub-agent session as its root's row by default
(`tree=collapsed`, the list route's grammar). Folding happens after ranking: a
row takes the place and score of its best hit. The context pack asks for
`tree=flat`.

**W1 amendment (sessions-rethink, 2026-07-28) — ONE interpretation engine,
three presenters.** `crates/kb-core/src/sessions/view.rs` (grammar
`session-view/1`, const `VIEW_GRAMMAR`) is now the ONLY place a captured
transcript's JSONL gets INTERPRETED — requestId merge, `tool_use`↔
`tool_result` pairing, task-lifecycle threading, sidechain/side-lane
grouping, command/kb-command cards, wrapper-envelope classification
(`classify_user_text`, R14). Three presenters walk its `SessionView` IR and
add no interpretation of their own: `session_render.rs` (the HTML reader,
request-time; its own module doc states "the renderer no longer parses the
transcript itself"), `kb sessions read`
(`crates/kb-cli/src/commands/session_read.rs`), and
`GET /api/sessions/{sid}/view` (`routes/sessions.rs`). `TailBlocks`
(commits/subagents, already extracted from the envelope's tail blocks) is a
caller-supplied input, never re-parsed by the engine. *FUBRANCH (2026-11-19):* a rewound Claude Code prompt stays in the JSONL on a `parentUuid` branch; `SessionView::rewound` (wire `rewound_turns`) names those turns from the ONE shared chain walker (`sessions/chain.rs`, also the handoff's): derived per read, whole-record, never stored or ranked, no mark on an untrusted chain (cycle, missing parent, no uuids, or a walk that ended before the first conversation record) or after the resumed leaf, and never on the live append path itself (the equivalence golden covers a rewind fixture; the terminal's tail judges beside it, WAYS-LEFT below); a current auto-compaction whose boundary names the preserved segment's tail (written AFTER the boundary, chained back to it) continues from the last chain record written before the boundary, so the pre-compaction turns are recovered and marked, while every boundary whose target precedes it is walked exactly as before (but for a summary of a part, WAYS-LEFT below); the digest and the `code` lane leave these turns out since WAYS-LEFT (below). `ViewCarry` +
`view_append`/`view_finish`/`view_bootstrap` are the SAME engine's
incremental constructor — `session_view(jsonl, …)` is defined as
`view_finish(view_append(ViewCarry::default(), jsonl))`, golden-pinned as an
equivalence (`session_view` ≡ `view_finish` over the fold of `view_append`, across chunk sizes) — built for
W7's live-tail panel (memo R15/LF-4), consumed by the live-tail lanes
(`kb-server`'s `live_tail_cache.rs` and `terminal/conv_tail_cache.rs`,
`kb-core`'s `sessions/tail.rs`, `routes/sessions.rs`, `kb sessions read`). Extending interpretation (a new card shape, a new wrapper kind) is a
`view.rs`-only change; a presenter that starts re-deriving interpretation
locally reintroduces the exact drift this wave closed.
`Item::Image` carries a mime and an optional content-address (`sha256`) or inline size, never pixels — surfaced, never scored, never in the digest or the closure heuristic.
*TOOLVIEW (2026-12):* `Item::ToolCall` may carry a typed `view` (`ToolView`: a diff, a shell status, a todo list or a delegation outcome), derived at interpretation time inside the still-open turn and bounded by the engine's caps: surfaced, never scored, never the R1 digest, the `code` lane, a sort key, a filter or a ranking term; the grammar stays `session-view/1` (an additive optional field).
*PEERMSG (2026-12-31):* a message between two agent sessions is `Item::PeerMessage` (`sessions/peer.rs` reads the
records; the grammar stays `session-view/1`, an additive variant). A received one is **never the person's**: it stands
in the assistant turn that answers it, or in one of its own when the person writes first, so no title, first prompt,
count of prompts, outline, conversation row or quote can have it, and no other turn's ordinal or id moves; the beat hook
sends it as no `first_prompt`. A sent one takes the place of its `SendMessage` call once the result has a `msg_id`; a
message to or from the session's own helper has none and keeps the place it has. Never the R1 digest, never the `code`
lane, never a ranking term. The address of the other session (a path on the host) is on no wire. The link to the other
session is made of the `msg_id` alone, which both transcripts have (`peer::holds`; `POST /api/sessions/other-end`, asked
when a message is opened and kept nowhere): a name is no proof, and without proof there is no link. A guest reads one
fixed line instead. omp sessions write to one another too: the capture and `omp_tail` (twins) say it in the same
records. Another session is the one with a label (`fromLabel`, `toLabel`); a helper has none and keeps its place. omp
keeps no id that both sides have, so there is never a link.

**W1/M2 amendment — stable `t-<uuid12>` turn identity (moonshots M2, memo
R2).** A turn's id is `"t-"` + the first 12 hex chars (dashes stripped) of
its SEED record's own JSONL `uuid` (`turn_id_from_uuid`; a
content-independent hash fallback when no record in a merged group carries
one). This REPLACES the pre-W1 renderer's ordinal `id="turn-N"` scheme,
which reclaimed numbers whenever a card was skipped — so a milestone that
changes card-emission rules (this one does) would otherwise silently
renumber every existing permalink, jump-rail anchor, and comment anchor.
The break is deliberate and accepted (memo D5): a bookmarked pre-W1
`#turn-N` link no longer resolves to any element; `data-turn="<ordinal>"`
carries the old numeric position as DATA ONLY, never a live anchor. Every
nav surface targets `#t-<uuid12>` going forward: the jump rail, plan bands,
the outcome footer, `?turn=<N|end>` deep links (resolved via the outline,
which carries both `n` and `id`), M7's find-in-transcript hash target, and
turn-anchored comments (next amendment).

**W6 amendment (moonshots M2, memo R2) — memory-session comment-anchor
resolution, 2026-07-29.** #6's rule that `reanchor` is the only anchor
REWRITE is untouched; this is a RESOLUTION rule only. The indexer's
stale-anchor pass (`indexer::finish_indexed_doc`) normally re-resolves an
open comment's `review::Anchor` against the artifact's raw on-disk bytes
(`review::fuzzy_resolve_anchor_with`) — correct for an ordinary artifact,
but a `memory-session` capture's raw bytes are
`<h1>…</h1><pre>{escaped JSONL}</pre>` plus additive tail blocks: NEITHER a
`t-<uuid12>` id NOR the `#ses-outcome` footer NOR any rendered prose exists
anywhere in those bytes — the renderer mints all three at REQUEST time. A
`Section{id:"t-<uuid12>"}` or `Selection{snippet:"…rendered prose…"}`
anchor on a capture would therefore flap Stale on every reindex regardless
of whether its target was still there (the verified gap). The fix,
`sessions::view::resolve_capture_anchor`, is CATEGORY-GATED on
`kb-category==memory-session`: `Section` resolves against the live
`SessionView`'s turn ids plus the `SES_OUTCOME_ANCHOR` id; `Selection`
resolves against the DECODED transcript's prose/text content
(`Item::Prose`/`Thinking`/`Decision`/… — never the raw escaped characters),
reusing the generic resolver's matcher and threshold
(`review::{SelectionNeedle, fuzzy_threshold}`, `pub(crate)` for this reuse). `File`/`Chapter` anchors on a capture fall
through unchanged to the generic byte-level resolver (out of this fix's
scope — a capture's raw HTML has exactly one heading and no other
structure, so `Chapter` resolution there was already effectively dead;
`File` is `Exact("file")` everywhere regardless). This makes turn-anchored
review practical: the reader's existing `?cm=on` annotator already anchors
Section-scope on any `[id]` ancestor (a turn's `<article id="t-…">`
qualifies for free), and a `data-kb-turn-comment` "comment on this turn"
affordance (`session_render_runtime.js`, wired onto a per-turn permalink
`<a class="ses-turn__permalink" href="#t-…">` the CSS had carried since W1
but nothing linked until now) posts the SAME `cm:compose` message the
annotator's own click-to-compose path sends — no new anchor kind, no new
wire.

**ONE PROJECT — a working copy counts to its repository.** Which project a
session is has one answer, `kb_core::sessions::ProjectRule`, and every list
that shows, groups, counts or filters by project asks it: a declared
`[projects.*]` whose roots cover the session, else the stored `project_slug`
(the main checkout's name), else the derived `project_key`. A capture without
a slug takes the one of the newest capture with the same `project_key` or the
same `cwd`. It is read-time only: no column, no rewritten row, and the daemon
runs no git. A group and its `?project=` filter must hold the same sessions, so
a new list takes its predicate from `ProjectRule::filter` and never compares
`project_key` by itself. A SEARCH takes `ProjectRule::asked`: it accepts the label
that a list shows as well, keeps every project that has it, and the answer names
them (`ProjectRule::named`). `GET /api/search?project=` decides from the same names
which corpora and memories are of a project (`routes/search_project.rs`), and what
cannot be told is left out, never let through. In both, a raw `project_key` keeps
meaning its one folder. The slugs of a corpus are one read (`StorageHandle::session_projects`),
kept until a session of it is written. The slug is display and grouping, never
a rank. Two repositories with one folder name are one project, as they are one
`memory-<slug>` corpus. *Amendment (2026-12-31): a terminal and a session that runs*
have no row yet, so `ProjectRule::of_folder` names them by the folder ALONE: a declared
project that covers the main folder, else the main folder's name (`folder_slug`, the one
spelling captures, boards and `kb slate` share), else what a capture from there says,
else, outside git, the folder's name. What git says comes from the runner (#4,
`terminal/places.rs`); the daemon still runs none. The side panel's board and prompt
queue take the same name (`project_slug`) in every state of the session. A session that
is only guessed never supplies it.

**W2 amendment (sessions-rethink, 2026-07-29) — V0029, the frozen
sessions-columns manifest, the digest closure, and the one-reindex
budget.** Migration `V0029__session_project_and_outcome.sql` adds NINE
columns to `sessions` in one additive migration (memo R5's frozen bundle;
REJECTED alternatives recorded in the migration itself: a persisted
`trivial` bool, subsumed by `substance`, and a persisted
`outcome`/`outcome_reason`, rejected as in-daemon judgment — see the
substance ruling below): `project_key`/`repo_root` (P1's derived-key
ladder, rungs 2+3 shipped — rung 1, a forward-capture tail block, is
deferred), `harness TEXT NOT NULL DEFAULT 'claude'` (see the harness-lane
amendment below), `cc_version`, `last_assistant_text` (the closure
quintuple: the last real non-wrapper non-synthetic assistant prose,
head-capped `LAST_ASSISTANT_TEXT_MAX_CHARS` = 700 chars — the wire preview
`outcome`, ≤`OUTCOME_WIRE_MAX_CHARS` = 240 chars, is derived server-side
from this column, never persisted separately), `all_cwds`, `commit_count`,
`user_turns` (the wrapper-skipping "real prompts" count), `active_secs`
(R6/D4: sum of per-event-delta gaps each clamped to
`ACTIVE_DELTA_CLAMP_SECS` = 300s — the SAME fn both the reader header and
the persisted column call, so they can never disagree), and `substance`
(below). Backfill is `kb reindex` — no bespoke backfill path; the SAME
`SessionCaptureHook` that populates a fresh capture repopulates every
pre-existing row. Riding the SAME reindex, memo D1-B's digest change:
`session_digest_excerpt` (the search/recollect CARD text) is RECOMPOSED as
`title · first-prompt · closed: <text>` (previously a blind 400-char prefix
of the full digest body, whose line order puts decisions/research/
files/project context BEFORE the closure — a card almost never reached
it), and the full `session_digest` body gains its own capped `closed:`
line (`DIGEST_CLOSED_LINE_MAX_CHARS` = 200, shorter than both the
persisted column and the wire preview — one line among several here, not
the headline). **The R3 one-reindex budget is SPENT**: V0029's backfill and
the digest re-embed rode the SAME `kb reindex --kb <sessions-kb>` (run
once, live, 2026-07-29) — any FURTHER change to `session_digest`/
`session_digest_excerpt` output costs a second reindex and must justify
it explicitly. (W6's SGR-remnant strip and the anchor-resolution fix in
this same wave do NOT touch the digest — the unchanged
`session_digest_snapshots` golden suite is the proof.)

**Substance, not judgment (memo R4).** `substance` is the ONLY persisted
triage value — `'trivial'|'routine'|'substantive'`, with `NULL` meaning
un-backfilled (every reader MUST treat `NULL` as `'substantive'`:
un-backfilled history is never hidden behind a husk filter). There is
deliberately NO persisted outcome/shipped/blocked/decided enum: display-time
badges (commit count, error count, decision count — all already on the row)
are DERIVED at read time, never stored, keeping outcome CLASSIFICATION out
of the daemon (the no-in-daemon-LLM non-goal; `/kb-distill` — and now
`/kb-weekly`'s narrative step — is where judgment/prose happens, at the
agent layer, never in-daemon).

**W4 amendment — the by-job join (memo R8/ADD-2).**
`V0030__session_research_grok_job.sql` widens `session_research.kind`'s
CHECK constraint (a table rebuild — SQLite can't ALTER a CHECK in place) to
admit `'grok_job'`, whose `query` is a grokclaude job ulid. TWO independent
writers emit the SAME `(kind='grok_job', query=<ulid>)` row shape, joined
at READ time rather than via a new table: the DRIVER side
(`extract_grok_job`, a parse-time regex over Bash `tool_use`/`tool_result`
pairs matching `grokclaude {research,session,build,panel,fleet}` plus a
recovered ulid) runs on every Claude Code session from day one; the CHILD
side (the grok capture itself, W5) emits its own row when THAT capture IS
the invoked job. `GET /api/sessions/by-job/{ulid}` (`kb sessions by-job`)
fans out `session_research_by_job` per kb (#28), resolves each hit's owning
session, and tags it `JobLinkRole::Driver`/`Child` — one ulid, two
capture-time-independent writers, one federated join. `grok_job` rows are
excluded from `session_digest`'s `researched:` line (a bare ulid is opaque,
not topical ranking signal) — a documented digest EXCLUSION, not a change,
so it did not consume the V0029 reindex budget above.

**The by-terminal lookup (2026-12).** A capture hook passes the kb terminal of
its session (`KB_TERM_ID`) to `kb sessions capture` in `KB_CAPTURE_TERM`, and the
capture holds it as ONE envelope line, `<meta name="kb-terminal">`. The indexer
puts one word made of it (`sessions::term_index_word`) first in the `code` lane,
never in the digest. `GET /api/sessions/by-terminal/{term}` asks the full-text
index for that word and lets the envelope head of each session's NEWEST capture
decide, so a transcript that quotes the word is no answer, and no table or column
is needed. Rules: only the id is stored, never text, command, prompt or title of
a terminal; it is a client's hint, so it finds a session and never grants, binds
or gates anything; `kb sessions capture` reads `KB_CAPTURE_TERM` only, because a
replay or a backfill has a `KB_TERM_ID` of its own that belongs to another
session (a spool item and a capture intent carry theirs); a subagent session of
omp or opencode is captured without the id, because it may end after the session
the operator drives and the order looks at time only; the route sits behind
`auth_bearer` like by-job, as a property of the session, and never dials the
runner. The order is the last activity, with one-shot runs (`claude -p`,
`codex exec`, `omp -p`; `sessions::transcript_is_one_shot`, read from the stored
transcript) behind all others: they inherit the id of the agent that started
them. They keep the id, because a run a person started as the terminal's only
program looks the same and must still be found. `parent_session_id` is shown,
never sorted by. `POST /api/lookup` (2026-12) reads the same rows for a pasted
terminal link and leaves the one-shot runs out when anything else ran there.

**Who started a run (AGENTRUNS, 2026-12-30).** Whether a session was a one-shot run is
read from its own transcript, never stored in a column: Claude Code's `entrypoint`,
codex's `originator`, omp's `kb.run` entries, which the adapter hands on as `one_shot`
true or false. A capture that has none of them says nothing
(`sessions::transcript_one_shot` is `None`), which is not "no". The session whose agent
started the run is in the environment that the run inherits; the hooks pass it in
`KB_CAPTURE_PARENT`, `kb sessions capture` keeps it for a one-shot run only (an
interactive session started from another one is the person's), as one envelope line,
`<meta name="kb-started-by">`, and the indexer takes it as `parent_session_id` where the
transcript names no parent. `root_session_id` stays NULL: the run is no helper inside
that conversation and is not folded into it. Like the
terminal it is a client's hint and gates nothing. In the search in conversations a
recorded run is in a list of its own, its request is a `brief` and never `you`, and a
client that shows the answer MUST say how many there are and open them. A guess from the
text (`sessions::looks_like_a_brief`, one closed rule) may only put a conversation
behind the others of its list; it never moves it out of the list and never changes who
said a line. "Short" has one rule, `sessions::is_short_run`, for the Worklog, `kb
sessions list` and this search.

**W5 amendment — the harness lane (memo R5/R8, moonshots M5 Phase 1),
2026-07-29.** `sessions.harness` (V0029, `NOT NULL DEFAULT 'claude'`)
records which of the CLOSED set `kb_core::sessions::HARNESSES =
["claude","codex","opencode","grok","omp"]` produced a capture — extraction
ladder: an adapter-meta JSONL first line (`harness:"codex"|"opencode"|
"grok"|"omp"`) → `<meta name="kb-harness">` → `HARNESS_DEFAULT` (`'claude'`: a
transcript with no adapter fingerprint came from Claude Code itself;
un-backfilled history reads as honestly Claude, never a `NULL` hole).
Sibling capture adapters translate a foreign harness's own transcript
format into the SAME Claude-Code-shaped JSONL-in-`<pre>` envelope every
other amendment here already governs
(`plugins/kb-memory/hooks/kb-capture-{codex,opencode,grok}.sh`) — `grok` is
a DIALECT label, not a driver name (a grok capture launched via the
grokclaude skill or any other route is still `harness:"grok"`; the
launching tool may additionally be recorded in `adapter-meta`).
*2026-08-12:* `kimi` joined the set. *2026-11-17:* kimi support was REMOVED
(NOKIMI) — capture, live adapter, hooks, installer and kb-term profile are
gone and `kimi` left `HARNESSES`. Deployed corpora may still hold sessions
whose stored `sessions.harness` is `kimi` (and slate posts whose provenance
names it): no migration rewrites them, every read path lists and renders them
verbatim (fallback glyph, an honest not-resumable resume sentence), and a NEW
beat, `?harness=` filter, slate post or terminal launch naming `kimi` is
refused like any unknown harness. A capture whose adapter-meta or
`kb-harness` meta names `kimi` (a legacy capture re-extracted) stores it
VERBATIM: the ladder's rungs 1 and 2 never check `HARNESSES`, and
`HARNESS_DEFAULT` applies only when the value is absent (pinned by
`adapter_meta_harness_kimi_is_stored_verbatim`).
`kb-capture-grok.sh` is the newest and most elaborate: PREFERS the same
Rust shared writer (`kb sessions capture --transcript … --session-id …`)
every adapter prefers (atomic writes, one-file-per-sid reuse, git-commit
resolution, `kb-decay: fast`), falls back to a hand-rolled bash/jq
translation when `kb` is unavailable, supports `--backfill` (walk a
grokclaude blackboard root, unconditionally skipping `GROKCLAUDE_FAKE`
jobs) and `--with-report` (D5: render `report.md` + `findings/*.json` as a
linked kb artifact IN THE SESSIONS CORPUS, beside the transcript it
summarizes — not a separate corpus), and layers the existing
`session_scrub` three-layer scrub (a Grok chat may inline read file
contents the same way a Claude transcript's tool results do).

**W5 amendment — workflow journals + task-output snapshots are now
CAPTURED, reversing the earlier exclusion (memo R10/ADD-3), 2026-07-29.**
Earlier text in this file (and `sessions.rs`'s `collect_subagent_digests`
doc comment) described `subagents/workflows/**` as "DELIBERATELY excluded
from the sidecar walk" — true ONLY for the STRUCTURED subagents digest
block (`extract_subagents_block`, which stays scoped to direct
`agent-*.jsonl` sidecars; a workflow-launched subagent has no such sibling
file, so that walk still can't see it). As of W5, a SEPARATE walk —
`collect_extra_sidecar_sources` — extends the EVIDENCE-only sidecar-text
tail block (`<section id="kb-session-sidecar-text">`, the SAME caps as
every other sidecar: 2 MiB/agent · 8 MiB total raw · head/tail truncate)
with two more sources: `subagents/workflows/<wf_id>/journal.jsonl` (a
workflow-launched subagent's ONLY durable evidence — verified live, it has
no sibling `agent-*.jsonl`) and any TaskOutput truncation-marker path still
on disk at capture time. Rationale: `/tmp` is ephemeral — capture time is
the ONLY time this data exists; without it, a workflow-heavy session's
actual work renders as shadows. Neither source feeds the STRUCTURED digest
(`subagent_count`/`subagent_tokens`/… stay `agent-*.jsonl`-only) —
evidence-only, matching the sidecar-text block's existing "raw evidence,
not the digest" contract. A real bug this same wave fixed alongside the
reversal: workflow-only sessions (no direct `agent-*.jsonl` at all) were
previously DROPPED from subagent aggregation entirely by an
`agents.is_empty()` early return — the journal walk now gives them a
non-empty sidecar set, so they're no longer invisible.

**Live-lane corollary (SHIPPED W7, 2026-07-29, memo R15/LF-7 — NO new
invariant slot).** The CAPTURE remains the record. Everything the live
lane shows — `GET /api/sessions/presence` (LF-1's Tier-1 stat-only readdir
probe over opt-in `[sessions] live_transcripts_dir`, `KbConfig::sessions`),
`GET /api/sessions/{sid}/live?from=&raw=` (LF-3b's incremental delta route,
`kb_core::sessions::tail::{TailReader, resolve_live_transcript}` +
`sessions::view::{view_bootstrap, view_append}`), and `kb sessions read
--live`/`--follow` (LF-6, direct-disk, zero daemon, the SAME
`resolve_live_transcript` resolver) — is DERIVED, EPHEMERAL, and NEVER
STORED: no new table, no new column, no lance write, no review file. The
server-side `LiveTailCache` (`crate::live_tail_cache`, an `(sid,
inode)`-keyed LRU of in-memory `ViewCarry` state) is a pure perf
optimization, never load-bearing — a cache miss always falls back to a
stateless 2 MiB-window bootstrap that is independently correct. No
daemon-side capture trigger exists (a recorded refusal; capture stays
hook/CLI-driven, never daemon-initiated) — the CLI hint for a crashed/
no-Stop session is `kb sessions capture --transcript <path>`, manual by
design. **Security posture is STRICTER than every other sessions route**:
both `/presence` and `/live` refuse non-loopback with 403 even given a
valid bearer token (`middleware::is_loopback_origin` checked inside each
handler, invariant #3/#4's fail-closed ethos extended — unlike `/raw`/
`/export`/`/view`, which force a redaction floor instead of refusing, a
live transcript is unscrubbed mid-flight content with no floor that makes
it safe to serve remotely); both set `Cache-Control: no-store`. D-LF1
(mount `~/.claude/projects` into the prod container?) resolved NO for v1 —
Tier-1 is host/dev-daemon-only; the remote/phone lane is Tier-0
(`sessionPresence.ts`'s capture-derived "active" status, needing zero
config) plus D2's throttled mid-run capture, both already live since W5.
The live IR can never structurally contradict the captured IR: `view_append`
and `session_view` are two constructors over the SAME grammar
(`sessions/view.rs`'s `session_view(doc)` ≡ `view_finish` over the fold of
`view_append` equivalence golden), so a live turn's `t-<uuid12>` id is byte-identical to what the
eventual capture renders — the SPA follow-mode handoff
(`ArtifactPane.tsx`'s `session.captured` listener) reloads onto that exact
fragment with no jump.

**CT amendment (v0.38, 2026-08-21) — the memory-recall ledger parse has a
machine grammar; the derive pass census-counts its own gaps.** The
`memory_recalls` ledger derivation (`derive_memory_recalls`) no longer
depends solely on re-parsing kb-recall.sh's human-readable line: the hook
now appends a `kb-recall/1` machine marker
(`<!--kb-recall/1 kb=<kb-name> id=<hex12>[ pos=<n>]-->`) after each hit,
folded into the same `items[]` entry by `ingest_attachment`, and
`parse_recall_marker` PREFERS it — the free-text grammar
(`parse_recall_item_parts`, which also recovers the TITLE for CT-C5's
used-matching, stripping CT-C1's `⚠ disputed:` prefix) is the permanent
fallback for older captures. Both grammars are golden-pinned. *MR1
amendment (SL6, 2026-09):* the marker BODY is an unordered, whitespace-
separated bag of `key=value` pairs — `kb` and a 12-hex `id` are required,
`pos` (1–99, the hit's rank) is optional, and **unknown pairs are ignored,
so the grammar is forward-compatible**; a hook may add a pair without a
kb-core release landing first. The widening is not cosmetic: the pre-MR1
`split_once(" id=")` would have REJECTED layout v2's own `pos=` marker and
silently zeroed the ledger the day v2 shipped, with only
`DerivedRecalls.failed` as the tripwire. A malformed `id` is still the one
fatal defect (it is the row's identity); a malformed `pos` degrades to
`None` and never costs the row. The return type is `DerivedRecalls` — rows PLUS
a three-way parse census (`marker_parsed`/`fallback_parsed`/`failed`), so
the enrichment hook can `tracing::warn!` on "recalls happened but the parse
dropped them" (the exact string `kb doctor --hooks` greps for) instead of a
silent ledger gap. Additionally: `kb_cli_query` (the session research-row
extractor) now returns a `(kind, query)` pair with `ARTIFACT_OPEN_VERBS`
(`cat`/`get`) producing `artifact_open` rows (CT-A5 — these produced NO row
before, not a mis-kinded one); `extract_touched_ids` returns per-id
Exact/Fuzzy confidence tiers that ride the touches wire as labels (CT-A6 —
an Exact tier is never downgraded by a later Fuzzy hit on the same id); the
subagent aggregates + `via_subagent` chips render in the sessions SPA
(CT-A7; `all_cwds` is decided-dropped — it never reaches the wire).

**LSC amendment (2026-08-22) — the live-sessions cockpit: two independent
axes, push events never states, and a second, deliberately looser posture
for the derived-state lane.** Design:
[`docs/research/kb-live-sessions-cockpit-2026-08.html`](research/kb-live-sessions-cockpit-2026-08.html).
The design's own verdict (§10 "What this refuses to do") is explicit that
this is an amendment to invariant #11, not a new slot — the invariant
budget is capped at 35 and full (see the root `CLAUDE.md`'s "Invariant
budget" note), and the W7 live-follow round above set the precedent of
amending #11 rather than adding #36. Four phases landed it: LSC-1
(`kb-core/src/sessions/live.rs` — the pure two-axis model + the Claude Code
transcript adapter, `kb sessions status --local`), LSC-3
(`plugins/kb-memory/hooks/kb-beat.sh` — the push side), LSC-2
(`kb-server/src/live_registry.rs` + `routes/sessions.rs`'s `beat`/
`live_status` — the daemon side), LSC-5 (`kb-core/src/sessions/
live_adapters/{codex,grok,opencode}.rs` — the three sibling adapters +
`scan_all`, plus the abandon horizon below).

- **The model is two INDEPENDENT axes, not three buckets** (design §3):
  *who holds the ball* (`Holder::Agent | Human | Ended`, from turn-boundary
  evidence) and *how long since it moved* (silence, in seconds). Silence
  NEVER flips the holder axis — a 20-minute `cargo build` appends nothing
  to a transcript, but the agent still owns the turn; treating silence as
  "waiting on you" is the exact failure a retired internal cockpit prototype
  shipped (mined as prior art, design §2). Silence only ESCALATES within
  an axis: `Holder::Agent` walks `working` → `stalled` (45 min,
  `STALL_AFTER_SECS`) → `presumed_ended` (8h, `ABANDON_AFTER_SECS`,
  LSC-5 amendment below); `Holder::Human` walks `waiting` → `cold` (8h,
  `COLD_AFTER_SECS`). `Holder::Ended` is always `finished`, regardless of
  silence. All three thresholds live in `kb_core::sessions::constants` and
  are threaded through as a `LivePolicy` struct (never read as ambient
  constants inside `derive_state`, so the function stays independently
  testable). `derive_state` is the ONE place any of this is decided — both
  `kb sessions status --local`'s adapters and the daemon's
  `live_registry`/`routes::sessions::beat`/`live_status` call it, never
  reimplement it.
- **A beat is a PUSH EVENT, never a state** (design §5, `kb-beat.sh`'s own
  "THE DISCIPLINE" header comment). The wire vocabulary is closed:
  `start|prompt|tool|turn_end|blocked|unblocked|end`. `POST
  /api/sessions/beat` (`routes::sessions::map_event`) does the ONLY
  interpretation the daemon performs on intake — event → `(Holder, blocked:
  bool)` — and then defers entirely to `derive_state`; blurring that split
  (a hook asserting "I am waiting") defeats the whole design, so
  `kb-beat.sh` is structurally unable to emit one. `blocked` rides as a
  flag on `Holder::Agent` (not a new `LiveState` variant, per the
  design's own instruction) so a presenter can render a distinct
  "waiting on a permission prompt" sub-label without growing the state
  enum.
- **The abandon horizon (LSC-5) — silence has a horizon even for the
  "silence is not evidence" rule.** The first five-harness run pinned five
  grok sessions whose last record was `turn_started` six days earlier to
  the top of IN PROGRESS — no tool call runs for six days, so "the agent
  still owns the turn" had stopped being an honest reading. Past
  `ABANDON_AFTER_SECS` (8h, same horizon as `COLD_AFTER_SECS` — "past a
  working day, an unclosed turn is a corpse, not a build"), an
  agent-held session reports `presumed_ended` rather than `stalled`. This
  is DISTINCT from `finished`: `finished` requires an observed end
  (`Holder::Ended`: an explicit SessionEnd/equivalent signal, or the end of the
  kb-term terminal the row is verified-bound to); `presumed_ended`
  is an INFERENCE from a missing close, and the two states must never
  render as the same claim to an operator — one is a fact, the other a
  guess about an abandoned process.
- **Storage is NOTHING — the registry is in-memory only, LF-7 held.**
  `kb-server::live_registry::LiveRegistry` is a process-local `HashMap`
  behind a `std::sync::Mutex` (no `.await` inside the critical section,
  invariant #15); a daemon restart empties it outright, by design — no
  sqlite table, no migration, no lance write, keeping this clear of the
  in-flight v0.38 milestone's schema-epoch claims. Bounded two ways so a
  fleet running for months never leaks: `REGISTRY_CAP` (4096 sessions,
  LRU-by-touch eviction) and `REGISTRY_TTL_SECS` (7 days, swept on every
  write). The mitigation for the restart-loses-state cost is `GET
  /api/sessions/live-status`'s Tier-0 layer: rows rebuilt from landed,
  durable captures that have no registry entry, newest-capture-scoped
  (#11's multi-capture rule) and fanned out over `state.kbs` via
  `buffered_join` (#28) — always at `source:"capture"`,
  `confidence:"presumed"`, aged since the capture's own `ended_at`/
  `started_at`. A registry entry for a `session_id` always WINS over a
  Tier-0 row for the same id (never merged/enriched) — a freshly-restarted
  daemon is honest-but-coarse rather than empty, and the moment a beat
  lands for that session the row sharpens back to `source:"hook"`,
  `confidence:"observed"`. **Resend:** a process that outlives the daemon may
  say its session's last event again (`event:"resend"`, today only omp's
  extension, when its watch child connects to a new daemon run). It is not a beat
  of now: it keeps its original `at`, `LiveRegistry::record_resent` refuses it
  against anything this run heard that is as new or newer and against an ended
  row, it replaces only the row `bind_attested` guessed, it never takes a
  terminal, and the route stops after the registry: no dispatch, "send when
  done", go-on or unsaved-turn step runs. Its `session.state` carries
  `resent:true`, which the device messages and `[webhooks]` do not tell. A new
  event name, not a flag, so an older daemon refuses it instead of taking it for
  news. This is NOT the tie-break #11's W7 amendment
  set for the live transcript lane ("if the live view and a landed
  capture ever disagree, the capture wins by definition"): in the
  `live_status` merge the registry row wins even over a NEWER landed
  capture for the same `session_id`, because the Tier-0 row is dropped by
  id alone, with no timestamp comparison. Known gap, left open on
  purpose: a lost `turn_end` beat leaves the row agent-held (`working`,
  then `stalled` after 45 min, then `presumed_ended` after 8h) while a
  later Stop capture says the human has the turn. Closing it needs to know
  whether the capture's last turn CLOSED, because an opted-in
  `KB_CAPTURE_LIVE=1` also captures mid-turn (on `PostToolUse` and
  `PreCompact`), and such a snapshot must not demote a row that really is
  working. No lost `turn_end` has been observed (a beat is a
  fire-and-forget post with a 2 s timeout), so the fix waits for its
  trigger: a cockpit row stuck `working`/`stalled` beside a newest
  capture whose last turn closed.
- **The posture graduation is deliberate and narrow, not a loosening of
  #4/#11's live-lane fail-closed ethos.** `POST /api/sessions/beat` and
  `GET /api/sessions/live-status` ride ordinary `auth_bearer` — they are
  the ONE part of the sessions live-lane family that is NOT
  loopback-only, unlike `/presence` and `/{session_id}/live` (both
  untouched, still loopback-only HARD per the W7 amendment above). This
  is exactly the graduation the W7 text already wrote down as available:
  "if D-LF1 ever mounts live transcripts into prod, `/live` graduates to
  the export-route posture (token + forced scrub)." The live-sessions
  cockpit takes that documented path for the STATE lane only — "session
  X, harness claude, project kb, human has held the ball for 49 minutes"
  is metadata of the same kind kb already serves under `auth_bearer`
  elsewhere (e.g. `last_assistant_text`), not raw unscrubbed transcript
  bytes. The forced-scrub floor is real, not aspirational:
  `routes::sessions::redact_for_non_loopback` collapses `cwd` to its
  basename and re-caps `last_line` (`OUTCOME_WIRE_MAX_CHARS`) and the
  blocked `detail_reason` (`BLOCKED_REASON_MAX_CHARS`, 120) for any
  non-loopback caller, applied AFTER ordering/capping so it never skips a
  row. `ConnectInfo` is read as an axum extractor on `live_status` (the
  house pattern for a route HANDLER; invariant #3's "read from
  extensions" rule targets generic Request-taking middleware, not this).
- **File presence (OL PRES1) rides the same graduation, with the scrub made
  structural.** A Claude write-tool beat carries absolute `detail.paths` plus
  the session's `detail.root`/`detail.project`; the registry keeps only the
  path relative to that root (at most 48 per session, 3600 s, in memory only,
  no bus event), and `GET /api/sessions/live-touches` rides `auth_bearer` like
  `live-status`, identical for loopback and bearer peers. Absolute paths cannot
  appear in the response and the caller supplies no roots, so there is nothing
  for a loopback-only gate to protect; a tokenless non-loopback request gets
  the ordinary 401.
- **`session.state` fires ONLY on a CHANGE of the derived view `(state,
  blocked)` or of the pending request's fingerprint (GLANCE1) or of the flag `agents_working` (BGDONE, below) or of the open questions (`AsksMark`: which one is shown, how many more there are, `asks_unsure`, `stopped`; ASKTRUTH, below), or when the session told the operator something (TELL, at most twenty an hour), per invariant #24.** `routes::sessions::beat` builds the frame
  with `session_state_event`, which compares `RecordOutcome::previous_state`
  and `previous_blocked` (what `derive_state` and the row would have reported
  immediately before this beat, against the SAME `now_unix`) to the
  freshly-derived pair and emits iff they differ — never once per beat, or a
  busy fleet would flood every browser. It fires only from `beat`, from
  `terminal::tell` (the state as it is, nothing about a text) and from a
  verified-bound terminal's end (`terminal::events::end_bound_sessions`, always
  `finished`), and from `emit_asks` (the daemon found out that a question is over,
  or that it cannot see). From a beat or an end the
  new `state` is derived at about 0 s of silence, so it is `working`,
  `waiting` or `finished`; from `emit_asks` it can be `stalled` or `cold` too. A
  silence escalation (`stalled`, `cold`,
  `presumed_ended`) changes what `live-status` derives but emits no event;
  no timer, sweep or read emits `session.state` because time passed. `blocked`
  on an agent-held row is not a new `LiveState` (OL IDEA1): it means that at least
  one question of the session is open now. Registered in `routes/schema.rs`'s `V0_0_1_TYPES` +
  `per_type` (`SESSION_STATE_KEYS`, tied to the builder by a test); payload
  is `{session_id, harness, state, holder, project, since_unix, blocked,
  blocked_tool?, request_kind?, agents_working?, asked_unix?, asks_unsure?,
  stopped?, resent?}` — `blocked_tool` is a validated tool-name token, `asked_unix`
  (when the shown question was asked) is what tells one question from the next, and the
  payload is deliberately NOT `title`/`last_line`/`detail_reason` (free text
  leaks in only through the request/response bodies above, never the SSE
  broadcast).
- **ONE TRUTH about questions: the registry holds them, and a question ends when
  it is answered (ASKTRUTH, 2026-12).** `live_asks::Asks` on the live row is the list
  of the open questions of a session (at most eight, in memory). `blocked`,
  `request`, `blocked_tool`, `detail_reason` and `blocked_since_unix` are copies of
  the one that is SHOWN; the terminals list copies the row and never overrules it.
  *A question begins by an event only*, has one number and one start time for its
  whole life, and a later notification confirms it. *It ends by the first of:*
  (1) an event (`unblocked`, of one call, of one agent or of all; the turn of its
  thread ended or began; the session or its terminal ended); (2) the daemon's own
  knowledge (its hook fetched Allow, Deny or an answer, or a standing rule decided);
  (3) the screen of a VERIFIED Claude terminal (`terminal::asks`). This does not
  change the rule of this entry: hooks push EVENTS and only `derive_state` decides
  the STATE. The screen is a sanctioned source for one fact, "this question is
  over". It needs a POSITIVE proof (the box one types in is the last thing on the
  screen and no prompt is there, in two reads at least 300 ms apart that both began
  after the question was heard of, for a question whose prompt was seen or that is
  older than 3 s, and none that the daemon holds before its dialog). A prompt that was
  never seen proves less: Claude keeps a dialog back while somebody types in the input
  line, and that of a background agent while its permission hook waits, so then
  the box closes nothing (`asks::may_come`). The screen raises no
  question, it never flips the holder (a row that rested before a background
  agent asked goes back to that rest, which an event had said), and nothing of
  it is persisted, logged or sent. Every close is one
  compare-and-set (`LiveRegistry::close_questions`), so an old proof leaves a newer
  question alone. *What cannot be read closes nothing:* after 3 s of a screen that
  shows neither, or 30 s of a question in a session with no readable screen, the row
  says `asks_unsure`. *Silence never closes one*; it only stops being shown when
  the session itself is presumed ended. omp reports every answer and is never read
  for this. The task sleeps while nobody asks. `turn_end` with `detail.stopped` sets
  `stopped` on the row until something begins: it sends no marked message, tells no
  device "finished", is no failed turn, and frees no held dispatch message but the
  interrupt whose own Esc made it.
- **A turn that left background agents is not told as finished (BGDONE).**
  Presentation and notices only: `derive_state` is unchanged. While a
  human-held row reports `background.agent > 0`, pages and push messages hold
  the "finished" notice for at most one hour
  (`live_registry::AGENTS_WAIT_SECS`, `liveSessionLanes.ts`
  `awaitsAgents`), then send it once. Shells never count and an unknown count
  holds nothing. A block is told at once. `session.state` carries the flag
  `agents_working` and also fires when only that flag changes, because the last
  agent can report back without a change of state.
- **Tool-start evidence is a sub-label on a quiet agent-held row, never an
  axis (OL IDEA4).** Claude's `PreToolUse` sends a deduped `tool` beat with
  `detail.{tool,phase:"start"}`; the registry keeps the newest started tool in
  memory only (monotonic by beat `at`, cleared by `start|prompt|turn_end|end`)
  and `live-status` shows it only on `stalled`/`presumed_ended` rows or a
  `working` row silent >= 5 min. It is never a `derive_state` input (pinned by
  `tool_evidence_never_changes_the_derived_state`), never in the `session.state`
  payload, and passes one closed label grammar (`kb_core::sessions::live::
  tool_label`) at intake and again in the non-loopback scrub floor. `last:`
  means started, not running.
- **Push wiring is uneven across harnesses by design, and `--local` and
  daemon mode see different subsets as a result.** LSC-3 wires
  `kb-beat.sh` into Claude Code's full lifecycle (`SessionStart`/
  `UserPromptSubmit`/`Stop`/`StopFailure`/`SessionEnd`/`Notification` + a throttled
  `PostToolUse` heartbeat), codex's `UserPromptSubmit`/`Stop` only (no
  verified `SessionEnd`/`Notification`-equivalent hook exists yet); opencode's beat
  wiring is a documented TS snippet for the operator-managed
  `~/.config/opencode/plugin/kb-memory.ts` (outside this repo, not
  auto-applied). Grok has NO push wiring in this phase — `kb-beat.sh`'s
  own harness dispatch calls it out as "best-effort — no live-verified
  push-hook payload shape exists yet; dormant". A harness with no beats
  wired still surfaces in the daemon-backed default `kb sessions status`
  as a Tier-0 `presumed` row once it has landed at least one capture (all
  five harnesses capture normally) — just coarser and only as fresh as
  its last capture, never at `confidence:"observed"`. `kb sessions status
  --local` (LSC-5's `live_adapters::scan_all`) is unaffected by any of
  this: it reads each harness's own on-disk event file directly
  (`~/.claude/projects`, `~/.codex/sessions`, `~/.grok/sessions`,
  `~/.local/share/opencode/opencode.db`), independent of
  whether a push hook is wired for it.

*KT amendment (2026-11): the operator-intent terminal tier.* Add a
named tier next to the LSC postures: `/api/terms/*` (including the
terminal media route) is an operator-intent tier, distinct from the
scrubbed-output class and from the loopback-only class. `/presence` and
`/{id}/live` stay loopback-only HARD, unchanged. The cockpit's
read-only posture (docs/live-sessions.md) is scoped, not repealed:
behind `[terminal] enabled`, the SPA only may launch/attach/type/kill;
state still comes only from beats, except that a terminal's end ends the
row verified-bound to it (`LiveRegistry::end_for_term`; the pane's process
is the harness, so it can send no `end` beat; a folder guess, a `stale` list
entry and an empty list never end one); nothing is persisted (registry
in-memory, LF-7) but the terminal's id in a session's capture (the by-terminal
lookup above); there is no second screen interpreter and no
kb-cli/agent surface. A beat may carry an optional top-level `term`
(from `$KB_TERM_ID`) and the in-memory registry may hold a
term-to-session map derived from beats only; beat wire stays `v:1`
(additive, unknown keys already ignored). That `term` field is planned
(T13). Terminal bytes and pictures are unscrubbable, so they never
leave this tier.

*ELSEWHERE amendment (2026-12): `place` says where a session runs.* From the
beats alone (what counts when the SAFE-GOON amendment below has no answer) a
`live-status` hook row may carry `place`: `terminal` (the bound row), `inside`
(its newest lifecycle beat named a well-formed terminal but the row is not bound:
a helper, because a child inherits `KB_TERM_ID` and has another pid) or `outside`
(its newest lifecycle beat named none). Absent means NOT KNOWN: a capture row, an
ended or presumed-ended one, `[terminal]` off, an unbound claim younger than
`CLAIM_MEMORY_SECS` (20 s), or a harness nobody has checked to pass the id on
(`HARNESSES_THAT_CLAIM`; grok is not in it). **A missing `term` never means
"outside kb"**: before this field a helper and a session in another terminal
program looked the same. The registry keeps one instant (`claimed_since_unix`)
and never the claimed id, a `status` beat does not touch it, and it is display
only: never an input of `derive_state`, order, rank or a notice. It names no
terminal and no path, so it passes the non-loopback scrub. The place where the
web app shows what runs outside kb is the group "Running outside kb" of the
Terminals page, with helpers in a line of their own; `web/src/terminal/hub/elsewhere.ts`
is the ONE predicate behind the group, the number in the menu and "Go on".

*SAFE-GOON amendment (2026-12): who holds a session decides, not when it last
spoke.* For Claude and omp `terminal::holders` asks the runner (`session_holders`)
which program holds a session now. That answer sets `place` whatever the age of the
row or where it comes from: a session silent for two days, or one known only from
its capture after a restart of kb, still reads `outside` while its program runs.
Pages share one answer for 5 s; every start asks anew (#4). A beat newer than the
answer wins, so nothing jumps back. A session bound to a terminal keeps `terminal`
and `term` while the runner sees it `inside`, however silent, and one that named its
terminal less than 20 s ago has no `place` yet: neither is a helper. No answer (an older runner, one that is down,
`unread`, a program of that harness whose session is wholly unclear) leaves the word
of the beats, and only while the state is working, stalled or waiting: **"cannot
tell" is never read as "nobody"**. `derive_state` does not know of any of this, the
registry stays in memory, and `place` stays display only, never a rank, filter or
notice. An `end` beat whose pid is not the row's known pid is the late word of a
program that is gone and is dropped (`LiveRegistry`, `late_end`): it must not end the
one that went on with the session. The same table of cases runs for both harnesses.

*MOVE amendment (2026-12): the runner can end a program it did not start.* The op
`outside_end` sends ONE SIGTERM, through a pidfd, to the Claude or omp outside kb that
holds a session, and never SIGKILL. It takes a session, never a pid. It proves the holder,
the place, the terminal and the silence twice, against the mark of the `outside_check`
the person's question was built on. **Everything that cannot be read is a refusal, and a
refusal means that no signal was sent.** The runner cannot know whether something the
session started still runs, nor whether an omp is idle: the daemon has to check that
first. *(2026-12-31)* It does refuse when a program the agent started is newer than the last
line of the conversation: a `!` command of the person sends no beat. Its one caller is `terminal::move_in`, behind a gated route a person pressed and a
setting that is off by default (#4). Pinned by `crates/kb-term/tests/runner_outside.rs`,
one table for both harnesses. *(2026-12-31)* What the daemon checks of the live row, each a
fact that somebody said: the person holds the session, no question is open, the last end of
a turn said how much of what the session started still runs (`background_known`) and that
it is nothing, and no note says that the conversation is behind. The strict
`background_known: true` counts for Claude too here: its Stop hook sends it when the task
list is there and every entry has a type, and an end of a turn without that list (an
interrupt, an error, an older hook) is unknown, so it is not moved. The pause policy reads
Claude as before. When the runner saw the program gone, the row ends as after an `end` beat,
unless something newer was heard of it.

*WAITRESTART amendment (2026-12-31): after a restart the source is asked again, and
what stays open is said.* The registry stays memory only: no question, holder or time
is stored, because a stored question that was answered while kb was down would come
back as open. omp resends its last state (`record_resent`). Claude's own per-process
record says `busy`, `idle` or `waiting`, for what and since when; the runner passes it
on in `session_holders` as closed words (`stand`) and `terminal::after_start` turns it
into the raw facts of a beat, which only `derive_state` judges. It is taken for a
session no beat of this run told of (`record_stand`), and for a heard one only a
question that is older than the start (`recall_question`), also when a beat of the main
thread closed it and the record still tells of it ten seconds later (no terminal of kb,
so no screen to ask). A program that says it rests
is an observation, not silence. "Cannot tell" ends nothing and raises nothing. Such a
row is `inferred`, an attested one that nobody has told of `presumed`: neither is
`observed`, so neither is ever paused. The event carries `resent`, so no device is told
again. **A false zero is the worst answer:** `live-status` carries
`after_start {looked, not_known}`, and a reader that counts who waits must show it as
unknown. A question or permission of the dispatch ledger that a restart left open is
ended at boot, not at the next use of the ledger.

*RESTOREBACK amendment (2026-12-31): how an agent stood when the machine went off.* After a
restart no binding can be verified, so the two reads of `/api/terms/restart` take the
session from the note (seen in that terminal before the stop), never from a client. The
transcript is read once, before anything starts, and only up to the stop: an agent that is
back writes into the same file. Every text passes the secrets scrub and is held in memory
only. `was` is an observation for a row and for which ones may be told to go on; "cannot
tell" is said as nothing. It never enters the registry, a ranking or a capture.

*KBT2 amendment (2026-11): status, stats and the conversation view are derived,
surfaced, never scored.* (1) A beat of event `status` carries an optional
closed-field status object (model, context %, cost, permission mode, branch)
merged into the in-memory registry row only: it never changes holder, state or
lease, is never persisted, is dropped for an ended row, rides `live-status` under
its scrub floor, and emits `session.status` only on a change. (2) `SessionStats`
(tokens in/out, cache read/write, cache-hit ratio, turns, tool calls, the time
model, `context_tokens`, and `cost_usd` only when the harness reported it, never
estimated) is derived at read time from the transcript with ONE usage dedupe rule
keyed on message id (the earlier per-record sum overcounted), persisted nowhere,
and ridden by the session card's additive `stats` lane (memoised per capture,
lane-wise drop-on-error); no ranking module reads it. omp capture carries cache,
cost, duration and context in an additive per-response `harness_usage` block
beside the unchanged `usage`. (3) `/view?fields=conversation`
(`kb-conversation/1`) is an opt-in projection over the cached scrub-first IR,
derived per request and absent from the default response; its optional `conv_q` whole-session find (CONV3) adds a bounded derived `find` block of matching turn ids over the full scrubbed text, stores nothing and reads no terminal bytes. (4) A terminal row's
`session_hint` (a cwd match on an unbound row) is labelled `via:"cwd"`, derived
per request, never `verified`, never persisted. (5) With `KB_CAPTURE_LIVE=1` a
`blocked` beat triggers one debounced, interval-bypassing capture so a pending
question reaches the Conversation view; the default stays off and the
loopback-only rule for `/presence` and `/{id}/live` is not relaxed. (6) The
SPA reads a `session_hint` only as a PRESUMED binding: reads (rail tabs, status
chips) and an explicit label, never a write target, resume token, send gate,
needs-you banner or notification, so the hint stays derived and unverified end to
end. (7) `GET /api/terms` carries `max_terms` and `live_count`, derived per
request from the runner's list by the one function the launch cap uses; nothing
is persisted. (8) *CONVVIEW 2026-12:* the terminal's Conversation view presents `fields=turns` windows and the conversation projection, derived per request and persisted nowhere (the operator's own "Save to kb" on one answer writes that answer as an ordinary note through the notes route, #16; nothing else of the view is ever kept); the newest turn is shown as far as the last capture, or as far as the terminal tail (TAILCORE below) when the tier is on and the term is verified-bound, the view saying which, and a capture landing replaces the tail by turn id (the capture wins); find over tool output is client-side over one `turns=all` load with stated coverage; `/presence` and `/{id}/live` stay loopback-only HARD. (9) *GLANCE1 2026-12:* a `blocked` beat may carry `detail.request` (`{kind: permission|question|plan, tool?, asked_by? <=64, summary? <=120, question? <=240, options? <=4 x <=80}`; *ASKTODO:* `asked_by` is the asking subagent's name, shown in the web app and never put in a device message) and any beat a top-level `first_prompt` (<=70, once); a `status` beat may carry a validated top-level `title` (the harness's native session name). Every string is flattened to one line, capped by chars and secrets-scrubbed at intake (the whole unit is dropped when a high-precision token pattern survives the scrub, never a partial), then re-validated and re-scrubbed by the non-loopback scrub floor. They are memory-only fields on the registry row (never persisted): a request is stored by a blocked beat, kept by a later blocked beat that carries none (so a generic Notification beat never erases it), carried by `tool` beats, and cleared by the unblock, `end` or any other event; `first_prompt` is first-non-empty-wins and cleared by `end`; the native title survives later beats that omit it. They are surfaced and never scored: `derive_state` and every ranking module are blind to them (a source-scan test over the ranking modules pins it). `session.state` fires on a changed request fingerprint (kind, tool, asker, summary, question, options hashed in the registry; the hash never leaves it) and carries only the closed `request_kind` word, so no request text ever rides SSE; `live-status` carries `request`, `name` and `name_source`. `name` comes from ONE daemon ladder, native beat title, then the kb title, then the first prompt (beat hint, else the capture's), then `<project> · <first 8 chars of id>`, labelled `native|derived|fallback`, with the name a person gave the session before all of them (`operator`, *NAMESTAYS* in #6; never to a guest); the CLI renders the daemon's field and re-derives nothing. The beat route has no `deny_unknown_fields` on the body or on `detail`, so an older daemon ignores all of these fields and answers 200.

*TAILCORE amendment (2026-12-11, operator ruling): the terminal tier's tail is the
one sanctioned sibling of the loopback-only live lane.* `/presence` and
`/{id}/live` are untouched and stay loopback-only HARD. Beside them,
`GET /api/terms/{id}/conversation/tail?after=&from=&cursor=` (runner op `fs_tail`) answers
what the bound session's transcript holds beyond the last capture, including the
turn still being written as `provisional`. Its rules: (1) the gate is the terminal
tier's own (#4: operator intent, no token, no loopback bypass), not the live
lane's; (2) the session is the live registry's VERIFIED binding for that terminal
(`binding::claim_verified`), never the cwd `session_hint` and never a client
value, so an unbound or hint-only terminal answers `unbound`; (3) the transcript
is read on the host by the runner (contained beneath the harness's own transcript
folder, Claude and omp), never through a mount into the container; (4) a forced
SECRETS scrub floor, the same scrubber the capture path uses, runs over every
delta before it reaches the interpreter or the cache, so nothing the daemon holds
was ever unscrubbed, and per-delta scrubbing equals whole-document scrubbing
because every delta ends at a newline and every JSONL record starts with `{`;
(5) derived per request, persisted nowhere, no event, no log or marker file
carrying transcript text, its own small per-terminal cache (not the `/live` one,
so scrubbed and unscrubbed state never share a store); a poll that sends back the
`cursor` of its last answer gets only what follows it, the cursor names one window of
that one cache entry and holds no transcript text, and one that does not match gets
the whole answer; (6) capture wins by turn
id: the tail contributes only turns after the capture's newest turn (plus that
turn when it is still being written), an id minted from a restarting ordinal is
marked `stable:false` and never matched against a capture, and a capture the
window cannot reach is `gap:true`, never filled in; (7) version skew is not an
error: a runner that predates the op, or none reachable, is a 200
`tail-unavailable`, and so is a runner that serves Claude only when it is asked
for an omp session. *omp:* an omp capture line carries a `uuid` built from the
session id and the omp entry id: the session id with its first 8-hex group
replaced by the entry's 8-hex id, last key of the line, absent when the entry id
is not 8 lowercase hex or the session id is not a lowercase dashed UUID (a
segmented part uses the raw session id, a sidecar its own). The tail translates
omp's transcript into the same lines with a Rust twin of the capture's jq program
(`TRANSLATE` in `kb-capture-omp.sh`), kept in step by a parity test, so a tail
turn and its captured turn get one id. Turn ids of omp sessions captured before
this rule differ from the ids of their next capture (an accepted break, operator
ruling 2026-12-21). **In what sense this is "the same tier as the PTY bytes":**
the same gate and the same audience (the operator at the terminal, through the
terminal tier's operator-intent routes), and a posture the operator ruled on
2026-12-11. It is not an equivalence of content. Only secrets are scrubbed: file
paths, prompts, reasoning and tool output are NOT, and the transcript holds
reasoning and full tool output the PTY screen never showed, so the content is
wider than the screen; the scrub is the same secrets-only floor `/view` forces for a
non-loopback caller, and nothing more. This is
the terminal tier's own graduation (operator intent plus a forced secrets floor,
no token), distinct from the live lane's loopback-only posture and from the LSC
live-status lane's token-plus-scrub one. *GSESS (2026-12-24, operator ruling):* the
tail has ONE more caller, the guest surface, in process through
`conv_tail::bound_tail` and never through the route: a guest key with the
`sessions` grant reads a session in progress inside `[guest] session_roots` as
text, with paths and entropy scrubbed on top of the secrets floor and without
reasoning, memory notes or kb's own output (full rules in #4). The route's gate,
`/presence` and `/{id}/live` are unchanged.

*Usage by time amendment (2026-12-25): who used the plan.* `sessions.usage_json`
(V0053) holds the tokens of a capture in steps of ten minutes, per model and
provider (`kb_core::sessions::usage_time`), at most eight days back from its newest
step. It is folded in the one activity parse of a capture, with the ledger's own
reading and dedupe key, so it is a cut of `token_total`'s messages and not a second
count. A subagent's steps ride the capture's subagent block (`SubagentDigest.usage`)
and count to the session; a block from before that is read from the stored sidecar
text. `includes` names the omp subagents a capture has counted, so a capture of
their own is not counted again. NULL is "not counted yet", never zero: the captures
of the last eight days are counted once after a boot by a slow background task that
never writes over a capture's own figures. `GET /api/usage-by-session` (terminal
tier, #4) reads those sums for the newest captures active in the window, bounded per
kb, folds them by `COALESCE(root_session_id, segment_of, session_id)` and opens no
transcript. With `window=day` it cuts the same steps by the two ends of one day. What it does not cover is a field of the answer, never an estimate; a
cost is there only where the harness reported one per answer. SURFACED, NEVER
SCORED: no index on the column, no log, no event, not in the R1 digest, and no other
reader sorts, filters or ranks sessions by it (pinned by
`usage_time::no_ranking_module_reads_usage_by_time` and
`usage_by_session::no_ranking_route_reads_usage_by_session`).

*Workflow agents amendment (2026-12-29): they count, as facts.* The W5 text above
says that an agent of a workflow has no `agent-*.jsonl`. It has one, beside the
journal, in `<session>/subagents/workflows/<run>/`; it was only never read, so usage
and the subagent sums left these agents out. `kb sessions capture` now writes one
more block after the subagents block, `<script id="kb-session-workflow-agents">`
(`kb_core::sessions::workflow_agents`), absent without such agents: per run and
agent the label, phase, model, end, tokens, tool calls and errors, and the tokens of
all of them by time. No text of their transcripts is stored, and the `<pre>` and
every older block keep their bytes. The rules: (1) an agent counts once: by its id
over all runs, not at all when it is a direct subagent too, and a step that was tried
again is one agent with the tokens of both tries; (2) of a session stored in parts
only the LAST part carries the block (the capture hook names the session's folder for
that part alone), and a chain read takes the last block and never adds two; (3) a
capture computes the whole block anew from what it knows, so storing a session again
adds nothing; (4) a file with the size, time and inode it had is never opened again:
what was read is kept in `workflow-agents` under kb's cache directory, one private
file per session, safe to delete; (5) one capture reads at most 64 MiB or for 5 s,
the latest agents first, and says how many still wait; the hook's detached worker,
which nobody waits for, reads at most 256 MiB or for 20 s. No capture is started for
those that wait: they are read at the session's next one. `sessions.subagent_*` and
`usage_json` include them (`subagent_files_edited` and `subagent_launched_unstatted`
do not), and `usage_json.workflows` says from when the host counts them. A capture
from before is not counted anew. SURFACED, NEVER SCORED, like all of the above
(pinned by `workflow_agents::an_unchanged_file_is_not_opened_again`,
`workflow_agents::an_agent_counts_once_wherever_its_file_lies` and
`sessions_chain_view::a_chain_counts_its_workflow_agents_once`).

*LIVEWORDS amendment (2026-12-24): the message being written.* omp writes a
message to its transcript when it is finished. While somebody looks, kb's omp
extension reports the text and the reasoning so far to `POST
/api/sessions/writing` (the beat's posture; `terminal::conv_tail_words`), and the
tail route answers it as the additive field `writing`. Its rules: (1) only a poll
of the tail ROUTE counts as looking, for 10 s, and only such a poll is answered
with it: `conv_tail::bound_tail`, which the guest surface shares, knows nothing
of it, and no live-status row, SSE frame, `/live` answer, beat, log line, index
or capture carries it; (2) it is taken only for an omp session that is the
VERIFIED binding of a terminal; the extension sends no text before the daemon has
said that somebody looks; (3) rule (4) above holds for whole lines only, so a
growing text is scrubbed as a whole each time, in the form it will have in the
transcript, and what may be half of a secret is held back: the last word, and a
private key until its end marker (`session_scrub::scrub_growing`); nothing
unscrubbed is kept; (4) memory only, one text per terminal, bounded, forgotten
when the message ends or is in the transcript (known by omp's own start time of
it), at a `turn_end` or `end` beat, on another session in the terminal, after 15 s
of silence and when nobody looks. It is display only: never a `derive_state`
input, never merged into a turn.
*WAYS-LEFT amendment (2026-12-30): what a conversation went back from stays, and is
called so.* The same for Claude Code and omp. (1) The omp capture keeps the messages off
the live chain that were written after the last `/clear`, at their place in the file, each
with `leftBehind: {after}` as its last key; the lines of the live chain are byte-identical
to a capture without them. omp's own `branch_summary` is the text of that place
(`rewound_notes`), never a turn. A file whose chain does not reach its first entry
keeps and marks nothing. (2) A closed part of a session stored in parts is never
rewritten for a go-back: the row `{"type":"left-behind","ids":[…]}` of the open part names
what is left in the parts before it, and the newest such row decides for every line above
it. (3) One place decides who was left, `sessions/chain.rs`, for the view, the digest, the
find and the tail; nobody else works it out. In a Claude file a branch is left at a prompt:
what hangs beside the chain with no prompt under or above it (the answers of parallel calls)
is unknown, never "left". "Summarize from here" and "Summarize up to here" are no go-back
either: the walk goes on over what was summarized or kept
(`chain::a_summary_of_a_part_leaves_nothing_behind`). (4) Left messages are found by `conv_q` and by
the text search over captures (`routes::past_text`, so behind both its doors), labelled; they are in neither the digest nor the chunks nor
the evidence text of the `code` lane, so recall and search by meaning never return them.
That lane holds one marker word for a capture that has some, and no word of theirs. Their
tokens were spent: `usage` counts them. (5) The tail names them for its whole window on
every answer (`rewound_turns`, `judged_from`), so a branch the person went back TO is part of
the conversation again at once. (6) omp writes nothing for a go-back until the next message.
kb's extension reports it (`POST /api/sessions/went-back`, the posture of `writing`): two
entry ids in memory, which end with the next entry of the file. kb writes no row into the
person's session file for it. SURFACED, NEVER SCORED (pinned by
`omp_tail::a_go_back_that_is_not_in_the_file_is_told_and_ends_with_the_next_entry`,
`view::the_same_go_back_says_the_same_in_claude_and_in_omp` and
`chain::the_newest_left_behind_row_speaks_for_every_line_before_it`).
*AGENTS amendment (2026-12-29): the files beside the transcript.* While a session
works, its harness writes one transcript per agent, and Claude Code a journal and a
result file per workflow run. The terminal tier reads them live, under the rules of the
tail: VERIFIED binding only, in memory only, no event, no log of a name or a line.
Transcripts and journals are scrubbed of secrets before they are parsed. The result file
and an agent's `.meta.json` are parsed first, so EVERY text that is kept of any file must
go through `agents_facts::clean`, which scrubs it whole before it is cut. In addition: (1) the list
(`terminal::agents_facts`) holds facts and short names: times, counts, the name of a
tool and a few words on what it works on. Prompts, results and error texts are never on
it, but for one sentence (AGENTDATA, below). (2) A state is what a file says. `open` means that no end is recorded and nothing
more; there is no word for stuck or waiting, and a missing figure is absent, not 0.
(3) The runner finds the files in the ONE folder beside the session's transcript, by
fixed shapes, bounded in number and size, and parses no line. (4) The turns of an agent
come out of the tail's own `Entry`: no second interpreter. They join no capture. (5) The
layout belongs to the harness and is not documented: what is not understood is a missing
fact, never an error. SURFACED, NEVER SCORED, and never a `derive_state` input.
*AGENTDATA amendment (2026-12-30): what one agent was asked, did and gave back.* (1) The
list carries one sentence, `said`: of the answer of an agent that finished, or of the
error of an agent or a run that failed. No more of either is on it. (2) A request, a whole
answer, a whole error and the steps leave only on the three routes for ONE agent
(`terminal::agents_about`, #4). (3) They come from one fold,
`kb_core::sessions::agent_about`: by rule from the log and never by a model, so a sentence
is copied and never written. omp lines go through the tail's translator, and checks and
pull requests are found by the rules of `sessions::checks`. (4) Lines are scrubbed of
secrets before the fold and each kept text again as a whole, before it is cut; a text that
the scrub cannot give back is left out. (5) The fold is in memory only, for four agents,
and goes after five idle minutes, with its session and with its file. (6) `after` says
only that a result stands word for word in the request and was there first; that is not
kept either. SURFACED, NEVER SCORED: no figure of it ranks, sorts or filters anything, and
none is a `derive_state` input.
(9) *CAPFIX 2026-12:* freshness is bounded by capture cadence; refused/failed captures are surfaced (live-status `capture`, doctor, footer). A refused (over the 48 MiB cap, never raised, `--allow-oversized` never passed) or failed capture is a closed, content-free outcome (`ok|refused|failed` + `over_cap|timeout|error`, bytes, epoch) the hook records in a host-local marker for `kb doctor --hooks` and sends as ONE `status.capture` beat on a change; the daemon holds it in memory on the live row, surfaced only (never a `derive_state` input, never scored, never persisted). The mid-turn capture runs detached and single-flight, and Stop and the detached worker share one per-transcript lock around `kb sessions capture`'s read and publish, so the corpus file never goes backwards. In an attended session Stop hands its capture to that worker and returns; a content-free intent file, written before Stop returns, claimed under the lock before the transcript is read and removed only once a capture has landed (or the spool holds the raw copy), is what keeps the turn from being lost. After three killed workers an intent whose transcript still exists is given up only with a failed record. A spooled copy records the corpus it was captured for and is replayed into that one, never into the replayer's. A headless Stop stays synchronous.
*Addendum TELL (2026-12-27):* the live row's `told` (`{text, at_unix}`, the last line of
`kb tell`) is a field of the same kind as `request`: memory only, checked at intake and
again off loopback, surfaced (the terminal's row, its card on To review, a toast) and
never scored, never read by `derive_state` or a ranking module (the same source-scan
test). No beat carries or clears it; the end of the session or of its terminal does.
Whether it is still shown is the page's own rule: until the operator's last look at that
session (`term-looked`) is later than it. It puts no session on To review.
*Addendum GROUPS (2026-12-30):* the named group a session stands in (#6) is the
operator's own order of the page. Worklog's `group=` is a filter the operator chooses,
like `project=`; it selects rows, never orders or scores them, never reaches recall, and
the group is not written into the capture, the sessions table or the live row. A part or
a subagent stands where its main session does.
(10) *A session its agent stopped saving (2026-12):* a harness can go on working
while nothing reaches its own session file any more. The hooks notice it, never
the daemon: omp's extension compares the entries it holds with the end of the
file at a turn's end and again 20 s later; for Claude Code a second whole turn
without one new byte in the transcript is the sign. The outcome is a closed,
content-free `status.save` note (`saved|behind`, an epoch, whether kb holds a
copy) that goes the way of `status.capture`: in memory on the live row, scrubbed
like its neighbours, one `session.status` event per change, surfaced only (live
row, card `live` lane, terminal title bar, `kb sessions status`), never a
`derive_state` input, never scored, never persisted. For omp the extension keeps
a private copy of the session in omp's own format under the hook cache, and
`kb-capture-omp.sh` reads its bytes from there while the file is an earlier state
of it; the file's path stays the capture's identity, so the document is the one
the file would have given. kb never writes the harness's file or its lease. The
copy goes when the file catches up; one whose process ended is kept for 30 days,
because the capture is a translation and only the copy can be opened again (`kb
sessions recover --saved-copy`).
*Addendum (2026-12-26):* a session whose hook is too old to say so is found by the
daemon (`terminal/unsaved.rs`): turns end and no capture brings them. It sets the
same `save` note with the state `missing`, never over a `behind` of the hook, from
ids and times alone, in memory only.

*SUBAGVIEW amendment (2026-12-22): a subagent's turns come out of the same
engine.* `GET /api/sessions/{sid}/view?fields=turns&agent=<agent_id>` serves the
conversation of ONE sidecar subagent of the newest capture. The stored
sidecar text (the W0.6 block) is scrubbed with the request's layers and then
handed to the same `session_view` entry point the main transcript uses: there
is no second interpreter, and an omp sidecar needs no adapter here because the
capture already stores it in the translated shape. The answer is derived per
request and persisted nowhere. A transcript the capture cut answers
`subagent.truncated: true` and serves the whole lines that survive on each
side of the cut, never a guessed join; none may survive (an agent stored
after the capture's total text budget was spent is `available: true,
truncated: true` with no turns); a row with no stored text is
`available: false`; an id that names no row is a 404. Responses without `agent` are byte-identical to
before. The block's standing is unchanged: it never ranks (R1), and it is
still not a resumable transcript.

*POINTER amendment (2026-11-16, operator ruling; the lane is planned, not
built).* "Never auto-injected" is narrowed from episodic EXISTENCE to
episodic SUBSTANCE. The per-prompt recall hook may inject POINTERS to past
sessions. Content still reaches an agent's context only through the pull
verbs (`kb why`, `kb recollect`, `kb context`), and pulling stays the
agent's decision. Why the rule moved: the pull surface is out-competed, not
undiscovered (12 real `kb why`/`kb recollect` invocations across 4,793
transcripts, docs/research/episodic-pull-adoption-telemetry-2026-07.html),
and the turn-1 counts scent (CT-D1) reports the size of the search pool, so
it reads the same for every prompt. The two reasons for the original rule
(context rot, and sessions reinforcing themselves once injected as
guidance) still hold, so every condition below is load-bearing:

- **Closed field set.** A pointer is: sanitized title, date, project,
  session id, commit count. Never a digest excerpt, the `closed:` line,
  `last_assistant_text`, a first prompt, or any transcript or sidecar text.
- **One sanitizer.** A title derives from transcript text and has been
  observed carrying a previous recall block and harness wrapper tags. Every
  title passes ONE sanitizer (control tags and hook-injected blocks
  stripped, one line, length-capped) before it can be injected; a pointer
  that fed a prior injection back in would be the self-reinforcement loop
  by another route.
- **Eligibility.** A session with no title of its own (the title is its
  first prompt, or harness worker boilerplate) cannot be pointed at. Also
  excluded: `trivial` substance, the current logical session
  (`COALESCE(segment_of, session_id)`) and every other capture of it, and
  any capture that is not the newest.
- **An absolute relevance floor is a precondition.** The lane exists only
  while a score that is comparable ACROSS queries can say "nothing
  relevant". The rank-derived `recollect_score` is not such a score (a
  nonsense query outscores a real one). No floor means the lane is off; it
  never degrades to a top-N.
- **Bounds.** At most two pointers per turn, and each session is pointed
  at at most once per recalling session.
- **Framing.** Pointers render as unverified data with the command that
  opens them, never as guidance.
- **One home.** The pointer lines REPLACE the turn-1 counts scent; they are
  not added beside it.
- **Selection is relevance over the R1 digest only.** Success, errors,
  evidence and staleness stay SURFACED and never select or order a pointer,
  exactly as in `recollect`.
- **R0 is unchanged.** Sessions-category rows stay out of default search
  and out of memory recall. The pointer lane is its own lane: a pointer is
  never a row of the memory recall result, never enters
  `kb_core::memory`'s scoring, and writes no `memory_recalls` row.

When the lane lands it brings two negative tests that do not exist today:
one that fails if any field outside the closed set reaches an injected
block, and one that fails if an unsanitized title does. Revisit this
amendment once auto-distilled candidate memories are in use: if useful
episodes reliably become memories, the pointer lane may no longer earn its
place.

**PAUSE amendment (BPH-S2, 2026-12).** *PAUSE:* automatic eligibility is harness-gated: only `claude` and `omp` report background work (`REPORTS_BACKGROUND`), and `omp` counts only when its `turn_end` beat carries a strict `detail.background_known: true` (stored on the live row as `background_known`, memory-only); an unknown omp count is `Unreported` and vetoes. codex, grok and opencode are manual only. Eligibility is a pure consumer of derived live state (verified binding, Observed confidence, human holder Waiting/Cold, no blocked request, reported background count zero), surfaced and never scored: no ranking module and neither `derive_state` nor the registry reads pause records (source-scan test, GLANCE1 pattern). Unknown is ineligible; a Presumed row is never paused; the registry stays memory-only; a paused session's capture is untouched and capture wins.
*Addendum (2026-12-26):* a pause ends the program and Resume starts it from its own file,
so a policy pause needs proof that the file holds the last turn: the newest capture has
something newer than that turn's beginning (`terminal::unsaved::is_saved`, veto
`not_saved`). Unknown is not saved. The operator's own pause of a session with a `save`
note `behind` or `missing` needs `confirm_unsaved`.

*Addendum (2026-12-30): where a new session starts.* `GET /api/term-starts`
(`kb_core::sessions::starts`, terminal tier) puts the newest captures together as
projects for the launcher. It filters on the number of user turns and orders by how
often and how lately sessions started. That is for launching only: no list of
sessions, no search and no recall reads it, and it feeds no rank. It answers names
and folders, the name of a project's last session through the secrets scrub, and
never prompt or transcript text; nothing of it is logged, evented or persisted (the
rows are held in memory until a session is written).

*The corpora of a project (PROJCORPORA, 2026-12-30).* `GET /api/project-corpora`
(`kb_core::sessions::project_corpora`, one pure rule) reads the same grouping
(`starts::main_folders`) for the folder of a project that `[projects]` does not
declare. It is on the plain tier, so it answers names only, never a folder, whoever
asks. It offers corpora: no search, recall, access rule or rank reads it. `outside`
says what is known (the reader and guest ceilings, `[projects.<id>] public`); a corpus
that is not in it is not known to be seen, and nothing may call it private.

*Short runs (PASTPAGE, 2026-12-30).* `GET /api/changes?detail=day&fold=short` sets the
conversations of at most one request apart (`user_turns` summed over a conversation's own
parts, a recorded number and never a guess at who started it). It is display only: it
orders nothing and never reaches search, recall or a digest.

*Where live state is shown (PASTPAGE, 2026-12-30).* The Worklog (`/sessions`) is a page
of the past. Live rows are on the Terminals page, those outside kb included; a caller
without terminals has the same list (`ElsewhereGroup`, id `running-elsewhere`) on top of
the Worklog, so a session that waits is visible to both kinds of caller.

**SEARCHPAGE amendment (2026-12): conversations stand beside documents, never among them.** The page Search
shows past conversations as a group of its own, asked by itself through `POST /api/sessions/find` (their messages, every
harness, the newest capture), next to the documents, the memories and the boards. What is only about the same thing is
kept apart from what holds the words. Words asked under Conversations alone are not kept as a last search. R0 is unchanged: a transcript is in no default
search and no recall, and no score is compared across the groups; their order is fixed (`web/src/routes/search.tsx`).
An old address with `category=memory-session` opens that group.

### 12. Meta edits rewrite the SOURCE

The `PATCH /api/kb/{kb}/artifacts/{id}/meta` route edits tags/category by
rewriting the source file — HTML via `kb_core::meta_edit::set_meta_content`
(byte-preserving `<meta>` splice), Markdown via `markdown::set_frontmatter_field`
— then the watcher re-indexes (write-only path, new content hash dodges the dedup
gate). Lance stays the single source of truth, so the edit shows in every read
path for free. Two load-bearing constraints: (a) the HTML rewriter **skips
`<template>`/`<script>`/`<style>`/comment regions** and never scans inside
another tag's attribute values — a naive "first `<meta name=kb-tags>`" match
would corrupt `<template id="kb-prompt">` (#5); dedicated
`kb_prompt_template_untouched` test; (b) **strictly scoped to `kb-tags` +
`kb-category`**, plus the removal of `kb-expires-at` when a draft leaves the desk
(`kb_core::desk`) — never the memory metas
(`kb-salience`/`kb-decay`/`kb-global`/`kb-linked-kbs`; #10). Clearing all tags
reverts to path-derived; the response echoes the effective set.

### 13. Web config edits = persist-to-loaded-file + in-process restart

`PUT /api/config` rewrites the SAME file the daemon loaded (explicit `--config`
or the home-local default, threaded into `KbHandles.config_path`) and trips an
in-process restart so every field applies. Four load-bearing shapes:

- **`serve_loop` owns the restart, not `exec`.** `serve_with_paths` is
  single-shot, returning `ServeOutcome::{Restart, Shutdown}` after teardown; the
  loop re-reads + rebuilds on `Restart`, and on a failed boot **rolls back to the
  last-known-good config** (kept in-memory) so a bad edit can't strand the
  daemon. Pid file + state dir stay valid (no re-fork); `paths` are pinned, so
  `PUT` rejects a changed `[daemon] name` and **test-binds a changed `[server]
  addr`** before persisting (400 before disk).
- **Clean teardown is mandatory for reload, unlike OS-signal exit.** The metrics
  ticker + reconcile loop are infinite `interval` loops and the indexer holds an
  `EventBus` sender clone (a reference cycle) — an in-process reload would leak
  them + spawn duplicate kb-embedder subprocesses. So every spawned task watches
  the `shutdown` watch (`tokio::select!`); `bring_up_kb` returns its
  `JoinHandle`s; `serve_with_paths` joins them (+ aborts startup-compact, and
  any task still running after the 5 s deadline, such as a backup) before
  dropping `KbHandles`. `shutdown_signal` completes on the watch too so a
  `PUT`/`/api/shutdown` drains promptly.
- **Bind the listener BEFORE spawning per-kb tasks.** A failed rebind must return
  `Err` with nothing spawned (else partial tasks leak, since teardown only runs
  after the server future). Don't reorder.
- **`save_preserving` is a minimal diff, not a whole-file re-render.** It splices
  only changed fields via `toml_edit`, so comments + key order survive and
  omitted defaults aren't materialised. `KbConfig::save` (whole re-render) stays
  for `kb add`. Secrets are never in config — the `[share]` editor edits env-var
  *names*.
- **The route is locked by default (2026-12-22).** Config decides who is trusted
  and what the daemon runs, so `PUT /api/config` accepts a change to any key
  outside the short `OPEN_KEYS` allow-list only from a caller class the
  terminal tier admits under the RUNNING config
  (`caller_class_admitted`), and refuses it with 403 before anything is
  validated or written. A key added later is locked until someone classifies
  it (`every_config_key_is_classified_as_open_or_locked`). `[backup]
  remote_cmd` is a program: no caller changes it over HTTP. `GET` masks the
  values that are themselves secrets (the webhook URL, the uploader command
  and destination, redaction patterns) for a refused caller; a masked body
  sent back is no change, and the real values are restored before saving.
- **A rolled-back restart restores the file.** When the boot after a save fails,
  `serve_loop` puts the previous file content and permissions back, so the
  rejected config is not what the next start loads.

*KT amendment (2026-11): terminal relays close with 1012.* A WebSocket
relay MUST select on the shutdown watch and send Close 1012 (service
restart) on an in-process restart (`PUT /api/config`) or shutdown,
exactly as the SSE stream ends via `take_until`, otherwise graceful
drain waits out `GRACEFUL_DRAIN_SECS`. The terminal holders are
independent host processes and survive the restart; the SPA
reconnects with its resume offset.

*KBT2 amendment (2026-11): launch cap and ledgers across a restart.*
`[terminal] max_terms` is read per request, so a config edit applies to the next
launch without anything else; the launch lock and the prompt-ledger lock are
in-memory and come back empty after the in-process restart, while the prompt and
command-catalogue files on disk are untouched by it. The task that sends the
messages marked "send when done" watches the shutdown signal and is joined in
`teardown_tasks`; the marks are on disk and go on waiting. Which turns are over is
memory, so after a restart a mark waits for the next end of a turn it hears of. The
task that starts the timed launches (`terminal::timers`) is watched and joined in the
same way; what it was starting is `starting` on disk, and the next daemon tells it as
interrupted and does not start it again. So is the one of the terminals that go on by
themselves (`terminal::go_on`); after a start it hears the sessions for two minutes before
it writes anything.

*GUEST amendment (2026-12): runtime, tickers and ledgers across a restart.* The
guest runtime (`guest_runtime.rs`) is built once per boot by
`KbHandles::with_config` and is a NEW object after an in-process restart. The
acts ledger is re-read from disk (the process-wide registry returns the same
instance while the old runtime still holds it). The budget is rebuilt from the
access log (`rebuild_budget`), and the text cache and counters start empty.
`routes::guest::spawn_tasks` starts nothing when `[guest]` is not mounted. Its
two tasks (token-store tick and drop retention sweep, 5 s; access-log fsync,
1 s) select on the shutdown watch and are joined in `teardown_tasks`. A call is
never cancelled by a client hang-up. A drop call admitted by a runtime that has
since been shut down or replaced does not act: after the lock and again after
the body it answers `unavailable`. `[guest]` edits ride the normal
`PUT /api/config` restart.

**PAUSE amendment (BPH-S2, 2026-12).** `[terminal.pause]` keys are read per tick; persistence follows the existing persist-to-loaded-file path; in-memory brake/settle counters rebuild on restart.

### 14. Versions/Diff — three sources behind one façade; the git path base is load-bearing

`[kb.*] versions` (`auto`|`git`|`index`|`both`|`off`, default `auto`) selects
where `kb_core::versions::VersionCtx` reads revisions:

- **git** — `vcs::find_git_root` walked up from the corpus dir (**may be an
  ancestor** — a corpus is often a subdir of a larger repo), then `vcs::git_log
  --follow` / `vcs::git_show`. Git ops take the path **relative to the git root**
  (`abs.strip_prefix(git_root)`), NOT the corpus-relative `doc_rel_path` — mixing
  the two bases is the most likely bug. Shell-out to `git` (no `git2`/`gix`);
  absent/non-repo/untracked → empty history, **never a 500** (deployed container
  `.dockerignore`s `.git`).
- **index** — `artifact_snapshots`, appended by the `snapshot-capture`
  `EnrichmentHook` ONLY when `versions_mode.uses_index()` and the artifact isn't a
  `memory-session` (storing 25 copies of a transcript is the growth risk), pruned
  to `DEFAULT_SNAPSHOT_KEEP` (25). Stores raw source; prose re-extracted at diff
  time.
- **working tree** — the live on-disk file, always the newest timeline entry.

`auto` is **per-file**: git when the file has commits, else snapshots. The text
diff reduces EVERY source through `parser::text_blocks` (block prose, markdown
rendered first) so cross-source diffs are apples-to-apples (a markup-only change →
empty prose diff); `mode=raw` diffs source bytes. `git_root` + `versions_mode`
resolved once at bring-up, memoised on `KbContext`.

**Temporal resolution over the façade is ONE pure function, and it is
PER-ARTIFACT (CT-F6, v0.38).** `kb_core::versions::resolve_as_of` (MI-W2.4b) is
the only place a date/instant becomes a version ref; `resolve_memento` wraps it
without re-deciding anything, adding only honest metadata (`exact`,
`oldest_ts_unix`, `miss_note`) — so `kb diff --between`, `GET
…/versions?at=<unix>`, `kb versions --at`, and the SPA's `?at=` reader can never
disagree about which version a moment names. Three rules hold on every surface:

1. **The answer is the NEAREST version at or before the instant, and says so.**
   `relation` is always `"nearest-prior"`; `exact` is true only on a
   same-second hit. An approximate answer is never rendered as an exact one.
2. **An instant older than the oldest known version is a MISS** that names the
   floor (`found: false` + `note`) — never a silent degrade to the oldest
   version, which would claim the artifact stood that way before it existed.
3. **It is per-artifact resolution, not a timeline and not a ranking.** It
   resolves one artifact's own revision list. It is NOT the rejected `recall
   --as-of` (invariant #10: pin state / salience / decay policy are read as
   CURRENT values only, so an as-of RANKING would chimera history against
   present-day metadata) and it touches no scoring path at all.

`?at=` is additive on `GET …/versions`: without it the route returns the
`VersionsResponse` it always did, from the same code path (`VersionsAtResponse`
is a separate struct rather than an `Option` field, so additivity is structural,
not a `skip_serializing_if` convention) — pinned by
`at_body_is_the_plain_body_plus_a_trailing_memento_key`. The SPA resolves the
memento CLIENT-side from the timeline already in the `["versions", kb, id]`
query cache (`web/src/lib/memento.ts`, goldens mirrored case-for-case against
`kb_core::versions`'s) rather than issuing a second fetch — keep the two in
lock-step, the same way #29's wikilink grammar is kept.

**OL TIME1/TIME2 (v0.50).** a batch per-artifact memento read, `GET /api/kb/{kb}/docs/as-of?at=&ids=`, and the reader's `?at=` BODY both resolve through this same façade and ONE resolver (`memento_for`), never a second one: every batch item is the per-artifact `memento_for` answer (pinned by `asof_item_equals_per_artifact_memento`), and `?at=<unix>` on an artifact's own origin serves the nearest-prior version's verbatim source (`VersionCtx::raw_at`) through TODAY'S outbound pipeline (kb-prompt strip on non-loopback, runtime injection), a working-tree hit serves today's file unchanged, and an instant older than the oldest version is a 404 naming the floor. A historical render is not a read (no history row, no reading progress) and never carries the annotator. Any instant is answered (the working tree wins at `t >= mtime`; clients clamp). Still no corpus timeline: `/docs` stays as-of-blind (it ignores `at`), and ranking/search are never as-of.

*IDEA2 (OL):* since-visit (`GET …/artifacts/{id}/since-visit`, `kb diff --since-visit`) is a fourth surface over the ONE resolver (`memento_for`); its `memento` equals `…/versions?at=`'s (pinned), and a baseline below the floor is `changed_no_delta/no_version` naming the floor, never a diff against the oldest version.

### 15. Gallery row-set memo keys on a storage-actor index generation

`GET /docs` shares ONE `list_docs(u32::MAX)` scan + `edge_counts()` GROUP BY per
`(kb, generation)` via a single-slot `KbContext.gallery_cache`
(`Arc<Mutex<Option<GalleryMemo>>>`: the newest `GalleryCache` plus the build
lock). The generation is an `Arc<AtomicU64>` shared between `StorageActor` and
every `StorageHandle`; the actor bumps it
(`bump_generation`) inside `handle()`, or `store_docs()` for a document upsert,
on **exactly** the mutations that change
the non-atlas `list_docs` projection or the sqlite `edges` table — `UpsertDoc`,
`DeleteDoc`, `DeleteByPath`, `RecordEdges`, `DropKbData` (the last bumps the
instant lance is emptied, *before* the sqlite purge, so a torn drop can't strand
the cache). It must NOT bump on `UpdateAtlas` / `ClearEmbeddings` / `CompactAll`.
**Add a new lance-docs or edges mutation arm ⇒ decide its bump and update
`index_generation_bumps_only_on_row_set_and_edge_mutations`** (the test pinning
the set). `index_generation()` is a free atomic load; bump is `Release`, read
`Acquire` (read-your-writes). The cache holds `Arc<Vec<DocRow>>` +
`Arc<edge_counts>`; the handler filters/sorts over **borrowed refs** and clones
only the ≤limit page. The `std::sync::Mutex` guard is **never held across
`.await`**. Requests that miss together wait on the memo's own tokio lock, held
by the one that scans, then read the generation again and take its snapshot. A
hit requires `stored.generation == index_generation()` (strict `==`) so a
mid-scan bump only forces a future miss, never a stale serve.
Atlas-projection requests bypass the cache. Two smaller facts are kept against
the same generation inside `StorageHandle` itself, so a warm read sends the
actor no message: `row_kinds()` (which row kinds a corpus holds) and
`memory_counts_by_session()` (documents per origin session, transcripts not
counted). The actor reads both on its own loop, together with the generation
they hold for. `count_rows()` is kept the same way, under the generation read
before the count was asked for. `newest_doc_at()` (the newest arrival, for the
corpus menu) is kept against `first_seen_writes()` instead: an arrival is
recorded after its row, so the generation has already moved. The rows of one folder (`docs_in_folder()`, the
Desk) are kept beside them but against `doc_writes()`: the Desk shows
`mtime_unix`, and `TouchMtimes` changes that without moving the generation. That
count moves for every lance write except the ones `writes_doc_rows` names, so a
new write is on the safe side by default.

### 16. Notes are Markdown artifacts, not a new entity

A "note" (free-standing note / todo-list attached to a kb or folder) is an
ordinary **Markdown** artifact carrying `kb-category: note`, which buys search,
comments, versions, and folder-grouping for free; the only new capability is
**editing a note's body** (`routes/notes.rs`). **Note identity is
`kb_core::notes::is_note(path, kb_category)` = `kb-category: note` AND Markdown —
the markdown gate is load-bearing**, because `note` also predates this feature as
a *content* category on HTML write-ups; a category-only test would hijack those
out of the gallery into a broken native render. EVERY "is this a note?" site
agrees on `is_note`: `lance::list_notes`, the route `note_row` guard, the
gallery/folders exclusion, and the SPA `detail.tsx` `isNote`. Load-bearing
shapes:

- **Scope = file location** (`paths::doc_folder`; `""` = kb root). The canonical
  *notepad* is a deterministic `_notepad.md` per scope (idempotent create — never
  clobbered); ad-hoc notes are `note-<slug>-<unix>[-n].md`. Status rides
  `kb-status`, tags ride `kb-tags`. Pure path/compose/checklist logic lives in
  `kb_core::notes` (LLM-free).
- **The toggle index IS the document-order ordinal of GFM task items.**
  `notes::scan_tasks` parses with comrak's AST (the SAME parse
  `markdown::render_fragment` uses) and flips the symbol byte at each
  `NodeValue::TaskItem`'s `symbol_sourcepos`. So `POST …/toggle {index}`, the
  `task_done`/`task_total` lance columns, and the SPA's nth rendered checkbox
  address the same task for EVERY GFM form (bullet, ordered, blockquoted, nested)
  — don't regress to a line scanner (only handled bullets, silently diverged).
  `parser::tests::task_counts_match_source_scan` pins comrak-count == scanner.
- **A note's metadata is its front matter alone.** Its text can be anything
  (an agent's answer, a paste), so `parser::extract_markdown` takes nothing from
  raw HTML in it: no `<meta name="kb-*">`, no `<template id="kb-prompt">`. A body
  that starts with its own `---` block would become the front matter, so a caller
  that sends foreign text puts a line of its own first ("Save to kb" sends the
  source line). `POST …/notes` with `scrub: true` puts title and text through
  `session_scrub::scrub_text` before the file is written: set it for text that
  comes from a session.
- **Whole-file rewrite is safe** (vs #12's byte-preserving rule): nothing in a
  note's text is metadata, so no template has to survive. A note write emits
  a `watch.modify` nudge so the indexer picks it up even in a not-yet-watched
  subfolder; the content-hash dedup gate makes a duplicate event a no-op.
- **Notes are excluded from the gallery grid + atlas + `/folders` counts**
  (`DocsQuery::exclude_notes`, a markdown-aware `is_note` gate — NOT a flat
  `exclude_categories = ["note"]`, which would also hide HTML merely tagged
  `note`) but **stay searchable** (search bypasses `docs_query::matches`) and
  resolvable by id/path. The SPA renders a note NATIVELY in Detail (interactive
  checkboxes + inline editor, same-origin JSON); `rawView` falls back to the
  served-HTML iframe.

### 17. Indexer ingest is a per-kb back-pressured mpsc, NOT the shared bus

The indexer (`run_with_ingest`) drains a dedicated `tokio::mpsc<WatchWork>` per
kb — it NEVER reads `watch.*` off the `EventBus`. Every producer (live watcher,
reconciler walk + delete pass, operator reindex, quarantine/note nudges) pushes
through `kb_core::indexer::IngestSink`, which (a) `send`/`blocking_send`s onto the
bounded channel — **back-pressure**: a burst larger than the queue BLOCKS the
producer instead of dropping — and (b) **mirrors** the event to the bus as a
`watch.*` frame so the SPA event log / `kb events --follow` / webhook
subscribers are unchanged. Consequences:

- **The indexer can't lag on unrelated bus traffic** — it reads only its channel.
  `recv()` returning `None` = all senders dropped = shutdown.
- **`blocking_send` is illegal on a tokio worker.** The watcher's initial walk +
  the `walk_send_work` reconcile/reindex walks run on a std::thread /
  `spawn_blocking` for this reason. Don't call `IngestSink::blocking_send` from
  async code; use `send().await`.
- **A directory event stands for the files in it.** A new directory is watched
  only after it appeared, and a moved one is reported by a single event, so the
  watcher walks it once and sends each file through the live-event gates
  (`watcher::send_new_dirs`). The rows of a renamed directory move along first
  (#27, manual renames); those of one that is removed or moved out go with the
  next reconcile pass.
- **Overflow rescans pause.** A rescan reads the whole corpus, and what made the
  event queue overflow can go on for a while. Rescans of one corpus never
  overlap, and each is followed by a pause of 5 minutes (`watcher::rescan_loop`).
- Add a new producer ⇒ push through the kb's `IngestSink` (`KbContext.ingest`),
  never a bare `bus.emit("watch.*")` (the indexer won't see it). `run`
  (broadcast-receiver signature) is a back-compat TEST shim bridging
  `broadcast::Receiver` into the mpsc; production calls `run_with_ingest`
  directly. The mtime dedup lives in the shared `walk_core` so both walk flavours
  skip unchanged files identically.

**GC-B7 — batched storage commits.** The channel contract above is unchanged,
but the consumer now batches: after the blocking `rx.recv().await`, the indexer
opportunistically drains (`try_recv`, never blocking — an empty channel just
ends the batch, so a live-watcher trickle still indexes one file at a time with
no added latency) further same-kind (Created/Modified) items into a batch
capped at `INGEST_BATCH_MAX_DOCS = 32` total, prepares each (`prepare_doc`:
read → parse → embed),
and commits the group through ONE `upsert_docs` `merge_insert` per flush
(`flush_prepared_batch` → `commit_prepared_batch`) — a flush fires early when the
accumulated body+html+raw bytes would exceed `INGEST_BATCH_MAX_BYTES` (8 MB). A
failed batch commit falls back to per-doc retries, so one bad doc (e.g.
a wrong-dim embedding) can't sink the rest of the batch. A `Deleted` item ends
the drain and runs AFTER the batch it was drained alongside — recv FIFO order
is preserved, so a create-then-delete-same-path pair still deletes last.

**A stop in the middle of a batch.** The daemon may stop, crash or restart its
config at any point, and the commit above already stores the content hash that
makes the next pass skip the file. So the batch first writes one row per document
to `index_follow_ups` (sqlite, V0051), and a document's row is removed only when
its links, code refs, session rows, recall rows, snapshots and anchors are
written too. The next start runs the documents that still have a row, before it
drains the channel, and copies their stored vectors instead of embedding again.
A step that failed is queued again by the reconcile pass. After three failures on
the same bytes the document ends as an open, quarantined error like any other
failing file. The rules a change has to keep are in
[crates/kb-core/CLAUDE.md](../crates/kb-core/CLAUDE.md) (#6).

**A lost source root deletes nothing.** A Full cascade takes comments,
attachments, reading history, pins and memory links along, and an unmounted disk
makes every file look deleted. So `reconcile` first stats every row, then judges
the root (`indexer::lost_root`), and only then sends deletes:

- **Root missing or unreadable:** no delete and no orphan sweep.
- **Root there but without a document** (an unmounted disk leaves its mount
  point like this): vanished rows are kept and the orphan sweep does not run.
- **More files missing than the operator can be assumed to have deleted**
  (`indexer::needs_confirmation`): the same. That is more than 10 missing and
  more than are on disk, or at least 3 missing and no indexed document with its
  file left. A renamed root plus one session capture, which recreates the
  folder, looks like this. The first rule counts files, not rows: a renamed
  folder has all its files on disk at once, while their rows come one by one.
- **A hold is sticky.** Later passes keep every vanished row, however few, until
  no file is missing or the operator accepts. Otherwise a disk or backup that is
  being copied back passes the limit and the rest is deleted. The hold is the
  file `<state>/<kb>/.deletes-held`, so it survives a restart in the middle of a
  refill. It is not in backups; `kb restore` always sets it, because the files
  may not be back yet, and the first pass that misses none clears it.
- **Release:** `kb reindex --kb NAME --accept-deletes` runs one pass that deletes
  the missing files' rows with the Full cascade. An emptied corpus keeps its
  rows until its files are back or the operator does this. A missing root is
  never released: recreate the folder first.
- **A moved file is not missing.** A vanished row whose content is found in
  exactly one new file is neither deleted nor counted (`follow::drop_followed`);
  the indexer carries it over (#27). A new file that gets its row while the pass
  runs does not count as a document that still has its file.
- `KeepUserData` is not used for held rows: it still drops pins, memory links
  and session rows, and the whole corpus would be embedded again. A de-mapped or
  excluded file that is still on disk leaves the index as usual.
- The state is on `ReconcileSummary::held_by`, in `/api/stats` as
  `last_reconcile_held_by`, and in `kb status`. The daemon warns when it starts.

A live delete event still deletes, including the last file of a corpus, and does
not count towards the limit. A folder that is removed as a whole goes through
reconcile and does count. Each queued delete carries the root's device and
inode from when the file was found missing (`WatchWork::seen_on`), and
`process_delete` ignores it if the root is missing or another directory by then.
For an unmount the polling backend reports a removal per file, and inotify one
per watched directory (`Remove(Other)` with the info `unmount`, since notify 9).
So the watcher drops removals under a replaced root, and every event that only
reports an unmount (`watcher::drop_unmounted_removals`, `watcher::is_unmount`).
kb-code drops the events that only report an unmount too. A smaller loss is NOT
covered: a nested mount, or a refill that no pass saw begin, counts as deleted
when neither rule above applies.
Regressions: `renamed_root_keeps_every_document_until_it_is_back`,
`emptied_root_keeps_every_document_across_passes`,
`mass_delete_waits_for_the_operator`, `refill_past_the_half_mark_is_still_held`,
`recreated_root_with_one_new_file_is_held`,
`small_corpus_is_held_when_none_of_its_files_is_left`,
`queued_delete_is_ignored_once_the_root_is_another_directory`,
`last_file_deleted_live_still_removes_everything`,
`an_unmount_deletes_nothing`.

### 18. Comment attachments — manifest under `review_lock`, sniff-gated upload, XSS-safe serve

A file/image attached to a comment/reply. Blob bytes live at
`<state>/<kb>/.attachments/<artifact_id>/<aid>`; a sibling per-artifact
`_manifest.json` holds metadata + an `adopted` flag; the review JSON carries a
denormalized `attachments: Vec<Attachment>` on `Comment`/`Reply`.

- **The manifest is guarded by the SAME per-kb `review_lock`** (extends #6):
  every stage / adopt / detach / GC runs load→mutate→save under that guard (the
  stage endpoint takes the lock too).
- **Lifecycle = stage → adopt → GC.** The SPA stages an upload *before* the
  comment exists (to drop an inline `![](attachment:<aid>)` ref into the draft),
  then `addComment`/`addReply` adopt the staged ids via `attachment_ids`; a
  one-shot `POST …/comments/{cid}/attachments` (+ reply / + detach `DELETE`)
  uploads+adopts to an existing target.
- **GC is reference-counted** (`attachments::gc_plan`): a *referenced* blob is
  ALWAYS kept (robust to the save-review-then-save-manifest crash window); an
  `adopted` blob with no live reference is reaped immediately; a never-adopted
  *staged* blob only after a 24 h grace.
- **Upload gate = the daemon's magic-byte sniff** (`attachments::sniff_allowed`,
  NEVER the client's content-type) against a fixed allowlist
  (png/jpeg/gif/webp/pdf/utf-8 text). **Serve XSS guard**
  (`routes::attachments::serve`): `Content-Type` = sniffed type,
  `X-Content-Type-Options: nosniff` ALWAYS, `Content-Disposition: inline` ONLY for
  raster images — every other type is force-downloaded so an HTML/SVG/JS payload
  can't execute. Adding an inline-served type ⇒ re-audit the rule + its
  `attachment_text_is_served_as_forced_download` test.
- **Static-share comment publishing is opt-in** (`kb share --with-comments` →
  `ShareOpts.include_comments`): renders each body with
  `markdown::render_comment_fragment` (`render.unsafe = false` — raw HTML
  stripped), rewrites `attachment:<aid>` refs to relative paths, copies blobs. It
  PUBLISHES private review state — SPA/CLI warn first.
- **KBT2 amendment (2026-11): the files corpus is a second blob-bearing surface
  with its own rule.** `[terminal.files] kb` names a configured kb whose source is
  a writable mount (unset = the feature has no corpus). `kb_core::filestore`
  stores an operator upload, or an explicit Keep-from-cwd, as two siblings under
  `<YYYY>/<MM>/<termid>/`: a verbatim `*.kbblob` original (never indexed: the
  extension map has no `kbblob`; never served as an artifact: the entry and the
  sibling-asset walk 404 identically, with no existence oracle) and a stub
  artifact beside it, the only indexed file of the pair. Content is
  metadata-only by default; with the `index` opt-in, text up to 64 KiB is inlined
  HTML-escaped inside ONE `<pre>` (never a markdown fence, no raw `<`, no
  template tag), and for Keep-from-cwd, whose files may hold secrets, it goes
  through the secrets scrub first. The corpus quota is 2 GiB of originals; the
  kb copy is best effort and never fails the upload itself. The original is read
  back only through the terminal's `gate_read` door, always as an
  octet-stream attachment. The comment-attachment sniff allowlist above does not
  apply here (any file type is accepted); the safety is the serve rule: never
  inline, never a sender-chosen type.
  *Addendum (2026-12-04).* The corpus is left out of `scope=all` search and the
  `/api/context` artifact lane unless `[terminal.files] federated = true` or (search
  only) the request asks for it, by the kb's name or by `holds=files` (R0-style:
  dropped before the fan-out, never a `degraded[]` entry, `scope=one` unchanged;
  recall only reads corpora with a `memory_scope`).
  An `.eml` that opts into content indexing is rendered as its From/To/Cc/Subject/
  Date headers plus the first non-attachment `text/plain` part (decoded) inside
  the same single escaped `<pre>`, falling back to the raw inline when unparseable;
  the blob is untouched. A non-text file received from the OS share sheet is kept
  through the same spool and keep step (term id `share`, `index=false`, no scrub).
  *Addendum (2026-12-31).* The copy of an upload is no longer for good: it goes with the
  upload when the operator deletes that, page and originals, unless something needs it (the
  rule is in #4, FILEDELETE). `filestore::copies_of_upload` is the one place that knows
  which copy belongs to an upload: the terminal's own folders, the hash, the slug.

*FILEVIEW amendment (2026-12-31): the SPA may draw a terminal's file, the server still
never does.* The doors keep their one answer (octet-stream, attachment, `nosniff`). The
file layer reads the bytes by script and draws a web page only in `<iframe sandbox="">`
with `srcdoc`: neither `allow-scripts` nor `allow-same-origin`, ever. `files/stillPage.ts`
puts `default-src 'none'` first into that document and takes out scripts, templates (so
the prompt of an artifact too, #5), `<base>`, `<link>`, `http-equiv` metas, frames and the
address of every link: a link would load in the frame, which neither the sandbox nor the
policy forbids, and would add steps to the browser's Back (#20). The text the frame gets is
one that was itself read again with nothing found to take out: markup can be words in one
reading and a link in the next. A PDF gets a `blob:`
address of the fixed type `application/pdf`, and only when its bytes start with `%PDF-`.
No other type is ever given to a file's bytes, pictures through `MediaCache` aside.

*Guest (2026-12):* the `[terminal.files]` corpus is refused to `[guest]` with no
waiver (`KbConfig::guest_refusal`), and `guest::text::to_text` never emits an
attachment `src`; a guest drop body is plain Markdown in `<state>/guest/drops/`,
not an attachment.

### 19. Reading-progress follows the history lifecycle + is cumulative-idempotent

`reading_sections` is a child of the history `open` row via `visit_id … ON DELETE
CASCADE` — it shares history's append-except-upsert lifecycle. Deletion truth
(since the R2 systematic cascade, 2026-07): a TRUE artifact unlink runs
`cascade_delete_doc` in `CascadeMode::Full`, which DOES delete the artifact's
`history`, `reading_sections` and `reading_places` rows (they are the `keep_user_data_prunes:
false` steps in `CASCADE_STEPS`); only an EXCLUSION-shaped delete — file still
on disk but unmapped, `send_unmapped_delete` → `CascadeMode::KeepUserData` —
preserves them (alongside the `.review` sidecar) so re-widening the extension
map restores progress. `artifact_id` remains a denormalized query key, not a
lifecycle key. Rows also vanish on visit purge (`history_purge` /
`purge_kb_data` delete them explicitly, before the parent; `reading_places` goes
too). The iframe runtime
(`runtime_js`) holds CUMULATIVE per-visit dwell / enters / active_ms and the
server UPSERTs with `max()`, so a resent beacon or remount-restore can't
double-count or regress — kept correct across the 30-min resume by
**seed-on-open** (`POST …/history/open` echoes prior reading state in
`OpenResponse.reading`; the runtime restores once, guarded by `rSeeded`). The
reading endpoint emits **NO SSE** (mirrors scroll); the `Reading*` storage arms
do **NOT** `bump_generation` (sqlite side-channel, like all `History*` arms —
#15). `section_id` is the runtime's **live DOM heading id** (`kb-h-<slug>` from
`buildToc`) on BOTH capture and SPA-heatmap sides — join by that id; never
re-derive server-side. Recall enrichment (`read_pct` / `last_read_at` /
`stopped_at`) + session `/readings` are **best-effort + uncached**. Capture is
gated per-kb by `[kb.*] reading_progress` (default on) — disabled ⇒ `post_reading`
no-ops 204. **touched ≠ read**: `/touches` is what the agent referenced in a
transcript; a reading is what the human scrolled. The classifier separates read /
skim / unseen by dwell vs the section's expected reading time (words ÷ ~200 wpm),
NOT raw scroll.

**One place per person and document (`reading_places`), shared by the web app
and the reader surface.** `history` holds visits; this row outlives them. `pct`
is the place and follows the person, also backwards; `max_pct` is the furthest
point and only grows; both count words, so a pixel offset never decides a
percentage. `mark` is `read`, `unread` or NULL. The rules:

- **State and percentage come from ONE function, `reading::doc_state`**, for
  every list of the web app and every page of the reader: the mark on the
  document, then a reading-list override, then the furthest point (read at
  `FULLY_READ_PCT`). The scroll depth over all visits stands in only while no
  place exists. Never derive either from the newest visit: reopening a document
  would put it back to 0%.
- **The writers are three**: the reading beacon (`reading_place_from_visit` →
  `place_after_visit`), a page turn on the reader (`reading_turn`, one
  transaction, safe to repeat) and the mark (`reading_mark`: `PUT
  …/artifacts/{id}/mark` and the reader's form; a reading-list override clears a
  contrary one, #25). A page load must not move the
  place: the web app moves it back only to a section after the first that was
  really read in that visit. An open records a visit and moves nothing; a
  document only opened is `in_progress` at 0%. `answers_seen_at` on the same row
  is no reading: a row that holds only that counts as never opened.
- **`unread` hides the place, it does not delete it** (`ReadingPlace::visible`),
  so clearing the mark brings it back; a page turn, or a later web visit that
  gets somewhere, clears it and starts over. A `read` mark survives rereading.
- **The newest real time wins, not the last arrival.** A turn or a mark can be
  reported late, with the time it happened (`ReadingTurn::at`,
  `reading_mark_late`; the reader's form field `at`, never in the future, at most
  60 days old). When the place moved or a mark was set after that time, a late
  turn adds only to `max_pct`, and a late mark is dropped. A late `read` mark
  still holds over a newer MOVE, because reading on keeps a read mark; a late
  `unread` does not, because reading on clears it. Otherwise it works as usual
  and `updated_at` / `moved_at` say when it happened. A row that only holds
  `answers_seen_at` is nothing newer. Without a time an action is now, as before.
- **Next is an explicit signal.** The section that ended on the page counts as
  read however short the time was; one that goes on does not until its last page
  is left. A page adds at most 15 minutes.
- `reached_end` in the beacon makes the furthest point 100. Opening a one-screen
  document does not: the frame waits for half the reading time (20 s at most).
- **Retention does not prune it** (`[retention]` is about visits).
- Two rules exist twice and must change together, or the surfaces disagree on a
  percentage: how the words of a section are counted (`runtime_js` and
  `reader_pages`), and how a visit becomes a percentage (`place_after_visit` and
  `furthestPct` in `web/src/lib/reading.ts`).

*IDEA2 (OL):* since-visit and `read=changed` read the person's OWN opens only, in the web app or on the reader surface, never `cli` (`history_web_visits`, `reading_last_web_open`; a visit, never a read); READ3 (2026-11-02, operator ruling) made that the rule everywhere: the reading rollup (`?read=` states, reading badges, desk `read_state`/`changed_since_read`, resurface, recall enrichment) derives from those opens and the place only, so `kb cat`/`get`/`read` never mark anything opened or read (their history rows stay, append-only #8, and remain visible as agent activity); the section ids since-visit returns are `headings`-twin scroll targets, never joined with `reading_sections`.

### 20. Iframe back-button = `location.replace`, not push

A bubble-phase click interceptor in `runtime_js` converts eligible same-origin
`<a>` clicks inside an artifact iframe to a same-frame `location.replace` (the
sandbox lacks `allow-top-navigation`). The trampoline → `open-artifact` → parent
push (`detail.tsx`) then yields exactly one clean history entry per artifact (the
iframe is re-keyed per id) — a real PUSH would pollute the joint session history
so Back walks the iframe's internal stack. Hash links scroll natively; modified /
`_blank` / cross-origin clicks untouched. Bubble phase (not capture) so an
artifact's own handler can preventDefault first.

*Linkflow amendment (2026-08-07):* the interceptor gained a SECOND, mutually
exclusive branch — an artifact-shaped **cross-origin** link (a sibling
`<id2>.artifacts.<suffix>` subdomain, or an `/a/<kb>/<rel>` SPA permalink on the
own origin / the configured parent origin) is `preventDefault()`ed and relayed to
the parent as `kb:link-open {href}` instead of being left to navigate the iframe
natively (which silently desynced every piece of SPA chrome from the visible
content). The parent resolves the href purely (`web/src/lib/artifactLinks.ts`,
golden-pinned; id-only forms go through the `api/artifactLookup.ts` kb ladder)
and performs the SAME single router push — one history entry per artifact holds
on both branches, and no click can fire both (the same-origin relative path
still takes replace+trampoline, pinned by `spa-backbutton.spec.ts`). The
subdomain test derives the host remainder from `location.host` at runtime — #7,
never a hardcoded suffix. Both navigating branches post a synchronous `kb:scroll`
snapshot BEFORE handing the page over, and `pagehide` flushes one final snapshot
(mirroring the reading tracker's), so the recorded offset is the true
leave-point, not the 500ms-debounced one. The trampoline now recovers the
client-side-only `#fragment` from `location.hash` and forwards it as the
OPTIONAL `sec` field on `open-artifact` (absent ⇒ payload byte-identical), which
the parent decodes onto the pre-existing `?sec=` deep link. The runtime also
relays hover — `kb:link-hover {href, rect, text}` / `kb:link-clear` — for the
parent-side peek card; all three new messages are consumed under the pane's
exact `isOriginOfArtifact` gate (#8/#19). The reading-flow return (the ContextBar
chip / `u` / browser Back) rides a per-tab sessionStorage stack
(`web/src/lib/flowStack.ts`, `kb:flow:v1` — no URL params, #35) whose popped
scroll offset enters the pane's kb-probe seed ladder BETWEEN the `?sec=`/`?turn=`
deep links and the server's resume value. The pane answers `kb-probe` at once and
some answers are sent only once, so `runtime.js` is injected BEFORE `probe.js`:
in the other order an answer can reach a frame that does not listen yet.

*Citation-door amendment (OL IDEA6):* the citation is the door. A `<code>`
citation inside an artifact opens kb-code at that ref. The parent SPA computes
one door per code reference from data it already has (the `coderef/1` refs plus
the Links tab's own doclens queries, same keys — a second observer of the #23
exception, no refresh of its own) and posts `{kind: "kb:coderefs", doors}` into
its own frame at the exact `artifactOrigin` target (#7). The runtime block
(`routes/runtime_doors.js`, spliced into `runtime_js`) accepts the message only
from `window.parent` (and the configured origin when one is set), validates each
door independently (http/https href, closed class set), and decorates the
matching `<code>` elements — whole-element text or `data-kb-ref`, the k-th
occurrence of a raw taking the k-th ordinal, a nested `<code>` skipped exactly as
the extractor skips it, a citation inside a link/button/`<summary>`/`<label>`
consuming its ordinal without being decorated — with ATTRIBUTES and inline style
properties only (`data-kb-coderef*`, `title`, `role`, `tabindex`, an underline
keyed to the trust class: solid exact/moved, dotted unsure, dashed hint). It
never inserts, wraps, removes or retexts a node, so the annotator's css-path and
snippet anchors (#6) are untouched, and it posts nothing back: a plain click (or
Enter) calls `window.open(href, "_blank", "noopener,noreferrer")` from the
click itself, which rides the existing `allow-popups` sandbox flags and adds no
router push and no history entry. The trust class comes only from a successful
codelens/1 payload (#2: kb mints nothing and stores nothing); without one the
door is a dashed `hint` that opens kb-code's `#file` search and says why it is
unverified. A kb with no valid `code_url`, a `?p=` sub-page and a historical
(`?at=`) render get no doors. The golden `runtime_doors.golden.json` ties the
Rust extractor to the runtime's matching rule. Residual: an artifact's own
script can read the decoration, i.e. learn whether the paths it cites resolved
in the chosen checkout — the same posture as the annotator's comment payload
(see `privateNoteGate.test.ts`). Native notes get the same doors as a hast pass
wrapping the matched inline `code` in an anchor.

### 21. Daemon binds an IPv6 loopback companion alongside IPv4 loopback

`serve_with_paths` binds `[server] addr` (default `127.0.0.1:4000`) and, when
that primary bind is IPv4 loopback, ALSO a best-effort `[::1]:<port>` companion
serving the SAME router (fresh `shutdown_signal` each, joined via `try_join!` so
both drain on the shared shutdown watch). Why: where `/etc/hosts` / gai.conf
resolve `localhost` (and `*.artifacts.localhost` iframes) to `::1` first, an
IPv4-only bind leaves the browser hitting a dead `::1:<port>` and falling back to
a STALE cached page ("the app won't update"), though `curl` works via
happy-eyeballs. **Loopback-only** — NOT a `[::]` dual-stack bind, which would
expose private kb data to the LAN — and **best-effort**: an IPv6-disabled host
(or TIME_WAIT clash) keeps just the IPv4 listener (the `bind_with_retry` Err is
logged, not fatal). Bound up-front before any task spawn (shares #13's
bind-before-spawn guarantee); skipped when the primary bind is already IPv6 or
non-loopback.

### 22. The markdown composer is CodeMirror 6 with a hidden mirror `<textarea>` seam (ME-track)

Every comment/reply/note authoring surface shares
`web/src/components/MarkdownEditor.tsx`, which wraps a CM6 editor
(`web/src/editor/*` — syntax highlight + inline live-preview decorations + slash
menu + ⌘-shortcuts) and renders an **always-mounted, visually-hidden `<textarea>`
mirror** (`CodeMirrorInput.tsx`). CM6 is a `contenteditable` with no `.value`,
but the e2e suite drives composers via `getByRole("textbox",{name})` + `.fill()`
+ `.toHaveValue()` and the `.cp__*-input` classes — so the mirror carries the
**per-surface `ariaLabel` + `textareaClassName` + the controlled
`value`/`onChange`**, while CM6's content gets a GENERIC `aria-label` ("Markdown
editor") so a name query resolves to exactly one element. Both directions flow
through the single `value` state (human edits CM6 → updateListener → onChange →
value → mirror; Playwright fills the mirror → onChange → value → CM6
external-sync). Load-bearing consequences: (a) the mirror must stay
**layout-present** (1px/opacity-0/`tabindex=-1`, NOT `display:none`) so Playwright
sees it + `getByRole` finds the named ones — `styles/editor.css` is imported LAST
so `.cme__mirror` overrides the legacy `.cp__*-input` sizing; (b) keep the
`.cp__editor` wrapper + the `Write`/`Preview` tab roles + the
`.cp__editor-preview` pane (the third tab is `Split`); (c) the controlled bridge
(`useCodeMirror.ts`) creates the view ONCE per `configKey` and pushes external
value changes **only when `value !== doc`** (else cursor-jump on every
keystroke); (d) CM6 must never reach the `annotate` rollup input (10 KiB CI
guard) — don't import `editor/*` from `annotate.ts`; (e) `attachment:` paste/drop
still routes through the existing container `dndProps` → `insertAtCursor`
(unchanged); the toolbar 📎 + slash `/attach` open the same `ComposerAttachBar`
picker via its `open()` handle.

### 23. SPA server state lives in the TanStack Query cache; SSE invalidates it (TQ-track)

Fetch-shaped server state in the SPA rides ONE TanStack Query cache
(`web/src/api/queryClient.ts`), keyed by the documented contract — `["docs",
kb, …]`, `["doc", kb, relPath]`, `["review", kb, artifactId]`, `["notes"]`,
`["lists"]`, `["list", kb, listId]`, `["anchors"]`, `["memories", …]`, `["sessions"]`,
`["readingProgress", kb]`. The cache philosophy is **SSE-driven**: `staleTime:
Infinity`, no focus/reconnect refetching, retry once on 5xx only — data is
fresh until an event says otherwise. One **bridge**
(`startSseInvalidationBridge`) maps daemon events onto prefix invalidations
(`artifact.*` is burst-gated 1500 ms per kb; a `gap` frame invalidates the
world), so hooks carry NO fetch/abort/subscribe plumbing of their own.
*Scoped invalidation (2026-12-22):* an event invalidates what it can change,
not a whole family. `web/src/api/eventScope.ts` maps a session event to that
session's keys (ids match across a segmented chain) and to the cards of its
parent, root and continued-from session; a corpus event to that corpus. Two
safety nets keep a view from going stale for good: a `session.state` event
also refreshes cards and details last read a minute ago or more (some of
their data changes with no event that names them), and a resync still
invalidates the world. *Answered here (ASKPAGE, 2026-12):* after an answer that went through,
`markAnswered` takes that question off the CACHED live rows at once. It changes
nothing else, and the next read of the server confirms or corrects it. A live row
wins over what the terminals list says of the same session, because that list is a
copy of an earlier moment. The live rows are read again when the page comes back
to the front. A HIDDEN tab marks queries stale without fetching and
refetches each mounted one once when it becomes visible
(`web/src/api/eventRefresh.ts`); the live-session and terminal lists keep
fetching while hidden, because the tab title, the badge and notifications
read them. An event that arrives during a query's FIRST fetch reads it once
more when that fetch ends: its answer can be from before the event.
Optimistic mutations patch the cache via `setQueryData` and
invalidate-to-resync on failure (useReview), or roll back from a
`getQueryData` snapshot (useAnchors).

Deliberate exceptions fall into TWO structurally distinct categories, and the
distinction is the point — conflating them is what let the count drift.

**(a) Own bespoke SSE wiring.** These hooks ARE tied to the event stream; they
just subscribe themselves instead of going through the bridge, because their
invalidation key is finer-grained than the bridge's per-kb gates can express:
`useSessions` (per-session rows arrive mid-capture), the open `useNote`
(keystroke-level echo suppression), and `useStaleAnchors` (per-artifact anchor
drift). A new hook joins this category only with a concrete reason the bridge's
gate cannot serve it — the bridge remains the default.

**(b) No SSE tie at all.** These have no event to listen to, so they carry a
FINITE `staleTime` and an explicit manual-refresh affordance instead of
`staleTime: Infinity` + bridge invalidation: `["daycard", kb]` (a clock-derived
window, already annotated as such in `queryClient.ts`), `useLiveTail` and
`sessions/presence` (derived-ephemeral live lanes, invariant #11's live-follow
amendment — the capture is the record, the live view is a poll), and — DCB v1 —
the doclens queries `["doclens", kb, docId, repo]` / `["doclensScorecard", kb,
docId]`. doclens is the clearest case in the category: kb-code is a SEPARATE
DAEMON on a different origin with no connection to kb's `sse` facade, so there
is no "own wiring" to speak of, only its absence. It carries `staleTime` 30s
(it reads a live git worktree, which changes with no notification anyone could
forward), `retry: false`, and a manual `↻` beside the rendered `resolved_unix`
so the reader can always see how old the resolution is and re-run it.
The reader's Header Code chip (OL-SIBL2) reads these SAME two queries under the
same keys (enabled where the Links tab enables them), so it adds no request, no
store and no breaker; an unreachable kb-code costs the one failed request the
Links tab already makes, and the chip then stays hint-worded.
The session-card query `["sessionCard", "code", sid, repo]` joins the same
category under the same rules (`staleTime` 30 s, `retry: false`, manual
refresh): kb's SPA fetches kb-code cross-origin, so there is likewise no
bridge invalidation to forward. `["term","pull-standings",…]` (how the pull requests
stand that the agents in the terminals opened, kb-code's `/api/pulls`) is the one of
them that polls: 30 s while a check runs, else 60 s, only while the page is in sight and
only with a pull request to ask for. Which ones there are is kb's own
(`["term","pulls"]`, invalidated by `session.captured`).

Neither category is a licence to skip the bridge: a same-origin, same-daemon
query whose invalidation the bridge CAN express belongs on the bridge with
`staleTime: Infinity`, full stop.

Don't add per-hook
subscriptions for fetch-shaped state (the bridge owns invalidation; adding
one re-introduces the double-refetch class), don't lower `staleTime` (it
reintroduces polling the event system exists to avoid), and don't return
`Map`s from `queryFn` (structural sharing can't compare them — return rows
and derive in a module-level memoized `select`, see `useReadingProgress`).
Beacon/lifecycle flows (scroll + reading POSTs, the visit lifecycle, the SSE
plumbing itself) are NOT query-shaped and stay custom by design.

*KT amendment (2026-11): terminal bytes never enter TanStack.* The
terminal byte stream is not query state. A `["terms"]` list query, when
added, is a documented finite-staleTime exception with `term.*` SSE
invalidation, like `["sessions","live"]`.

*KBT2 amendment (2026-11): terminal queries.* The terminal queries are
configuration or derived reads, not terminal bytes. `["term","commands"]` is
SSE-invalidated by `term.commands` and written from the PUT response, an open
editor draft lives in component state outside TanStack; `["term","prompts",
project]` is invalidated by `term.prompts` (any `rev` change is a reload), and
`["term","when-done"]` (the marked messages of all projects) by the same event,
which also comes, with an unchanged `rev`, when one waits for another reason;
`["term","launches"]` (the saved launches) by `term.launches`, `["ideas"]` (what
was proposed for each project) by `ideas.changed`,
`["term","push"]` (the push devices and their quiet hours) by `term.quiet`
(2026-12-31: and every 10 minutes in a browser that gets push messages and has its own
notifications on, because no event tells that the daemon forgot a device),
`["groups"]` (the named groups of terminals) by `groups.changed`, which re-lists
`["terms"]` too, whose rows say their group; `term.order` re-lists `["terms"]`, whose rows
say their place (a move shows at once, and a read begun before its answer cannot take it
back: `terminal/order/orderMoves.ts`); `["group-sessions"]` (one group's saved
sessions in the Worklog) does not follow that event, so its rows do not move while they
are read (finite `staleTime` of 30 s, and a move made in the same tab); `session.named`
re-reads every query that shows a session by its name (`SESSION_NAME_READS` in
`api/sessionName.ts`, this one included: a name changes, no row does);
`session.link` (which session came from which) reads `["terms"]`, the cards, the
conversations and the days again, and not `["group-sessions"]`;
`["term","files",termId,root,path]` is a no-SSE-tie exception with a finite
`staleTime` (30 s) and a manual refresh, no polling, and uploads and downloads
are imperative; the Conversation, Changes and Knowledge tabs read capture-scoped
lanes whose only freshness is the existing sessions SSE bridge, and the Board
rides `slate.updated`. The hub's labels and pins are fields of the `["terms"]`
rows, invalidated by the `term.state` a write emits (a browser-local copy serves
only a runner that cannot keep them). The rail's open/tab state, the
screen-reader and notification preferences are browser-local and never enter the
cache, and the hub, switcher, badge and notifications are client-side joins of
queries that already exist (no new fetch). Another terminal asking or finishing
raises one toast from the existing `live-status` query joined to the terminals
list. Later additions follow the same rules: `["term","diff",termId,path]` (on
demand, 10 s `staleTime`, enabled only while a row is open) is a no-SSE-tie
exception with a finite `staleTime`, no polling and no persistence;
`["term","files","kept"]` (the kept list) has the same finite `staleTime`, and since
FILESTAB (2026-12) the bridge refreshes it too, on `artifact.indexed` and
`artifact.removed` of the files kb, because a kept file is listed only once its page is
indexed; the documents of a session, `["sessions","knowledge","memories",sid]` (the
Knowledge tab and "For you" on the Files tab), are refreshed by the same
two events of any kb, but not by the `artifact.indexed` of a transcript that lands. Both
are behind the burst gate; `max_terms`/`live_count` ride a tiny module store
written by the terminals-list read (no new query, stream or invalidation); older
Conversation pages are rail state validated against each new newest window, not
cache entries; Conversation bookmarks, the phone direct-typing preference and the
keep-index choice are browser-local (localStorage), never sent to the daemon. The Conversation view's own keys, `["sessions","conversation",sid,"turns"]` and `["sessions","files",sid]` / `["sessions","commits",sid]`, are read only while the view is mounted and open (the turns key also to decide whether a terminal opens as its conversation), with `staleTime: Infinity`, no new SSE kind and no polling. The turns key rides the existing bridge as a child of the conversation key that `session.captured` invalidates (a conversation read is built from captures only, so `session.state` leaves it alone), and files and commits are invalidated by `session.captured` alone (their tables change only when a capture lands), refetching only while the view is mounted.

*KBT2 addendum (2026-12-04): more terminal queries.* `["term","files",termId,
"recent"]` (the Changes tab's "Also written here", and "For you" on the Files tab) is one more no-SSE-tie
exception with the same finite `staleTime` (30 s, `FILES_STALE_MS`) and a manual
Refresh, no polling. `["term","files","shared",<ids joined by ",">]` (the
`/send-file` page after a share-sheet receive) is NOT finite-stale: it reads the
kept list with `staleTime: 0` and a bounded `refetchInterval` (1.5 s, at most 8
polls, stopping once every shared id has a name or on an error) so the page can
show names the indexer has not produced yet; it has no other refresh. Uploads
invalidate the listing prefix `["term","files",termId,"up"]` (the `up` root of
the listing key) after a write, and so does a delete (with the kept list, when the copy went). Turn notes (CONV3), the palette chord (CMDKEYS)
and the quick-reply fallback list are browser-local like bookmarks and never
enter the cache.

*FILES2 addendum (2026-12-31): two lists in the Files tab.* No new event and no
poll. "For you" is a client-side join of the documents of the session, the end of
the conversation (`["sessions","conversation",sid,"files"]`, a child of the
conversation key, so `session.captured` refreshes it) and, while the tab is on the
page, the whole of it (`["sessions","images",sid]`, marked stale by a capture and not
refetched under the reader); of a turn only paths, times and an answer that can name
a file are kept, never the transcript. The mark on a closed tab reads that end only
when the session was saved after the save whose list was last looked at (`ended_at` of
the session's own row; the time of that save is kept, not the time of the newest row), so opening a terminal reads no conversation, and a session that
is not saved yet (`capture_pending`) is never asked for one. `session.captured` also
refreshes
`["term","files",*,"recent"]` and `["term","files",*,"up"]`, but only while a
conversation read of that session is on the page: the event names a session, not a
terminal, and a turn that ends can have written files. `["term","files","kept",
"term",id]` is the kept list of one terminal, read only when it has ended, under the
prefix the kept list is refreshed by. What was seen, which list is open and the tick
"Searchable in kb" are browser-local. A row that is on the page does not move by
itself: what comes waits behind a press.

*Plan limits addendum (2026-12-25).* `["term","limits"]` (`GET
/api/usage-limits`, `web/src/terminal/limits/useUsageLimits.ts`) is a no-SSE-tie
exception: finite `staleTime` (5 min, as often as the runner asks omp), a 5 min
interval only while the hub's strip or the header of a terminal whose plan is
known is mounted, none while the page is hidden, one read when it is shown again
if the answer is stale, and a manual Refresh. The launcher reads the same key and
never polls. `["term","who-used",span,provider]` (`GET /api/usage-by-session`,
`web/src/terminal/limits/useUsageBySession.ts`) is one more: finite `staleTime`
(1 min), read only while "Who used it" is open, no poll, a manual Refresh.

*Starts addendum (2026-12-30).* `["term","starts"]` (`GET /api/term-starts`,
`web/src/terminal/starts/useTermStarts.ts`) is a no-SSE-tie exception: finite
`staleTime` (1 min), no poll, read by the pages with a New session button and
again when the launcher opens on an older answer. The launcher holds the order of
the first answer until it closes: a refresh moves no row.

*Project corpora addendum (2026-12-30).* `["project-corpora",project]`
(`GET /api/project-corpora`, `web/src/components/chrome/ProjectHereKeeper.tsx`) is a
no-SSE-tie exception: finite `staleTime` (5 min), no poll. The keeper at the app root is
its one reader; everything else takes the answer from `web/src/lib/projectHere.ts`, so a
menu has its rows before it opens.

*Worklog addendum (2026-12-26, amended 2026-12-30).* `["changes","day",since,until,
project]` (`GET /api/changes?detail=day&fold=short`, `web/src/hooks/useDay.ts`) is
bridged like `["changes",since]`: the same prefix, the same burst gate on
`session.captured`, `slate.updated` and `slate.deleted`. `project` is null for the
read of all projects, which a chosen project is taken from. It also has a finite
`staleTime` (1 min) and, on days that are not over, one read on window focus when it
is stale; no poll. `["term","who-used","day",since,until]` is read beside it for one
day, finite-stale, for admitted callers only. What runs now is not in it: the page
reads the shared `["sessions","live"]` and `["terms"]` for one line. The words of its
search and what they found stay in module memory, never in the cache.

*Separate copy addendum (2026-12-31).* `["term","copy-plan",cwd,name]` (what a separate copy
of a project would be) has no event either: it is read while the form of New session has a
folder, and for each name typed there (`terminal/owncopy/useOwnCopy.ts`).

*Repository addendum (2026-12-31).* `["term","clones"]` (the repositories that are fetched
for new projects) has no event: it is read only while the list of terminals counts one
(`clones`), or by the launcher that began one, every 1.5 s while one is under way and then no
more. `["term","clone-look",address,parent,name]` and `["term","clone-mine"]` are read while
the form is there; the first is dropped with it (`terminal/fromrepo/`).

*Copies addendum (2026-12-31).* `["term","copyroots",termId,filesAt]` (which folders are
copies of the terminal's repository, and what is not committed in those the session
touched, for the links of its conversation) is read once for each file list of the
session, and only when its corpus declares a kb-code repository. No event, no poll. Its
links are addresses (#2): the repository comes from the declared `code_repos` table by the
MAIN folder, never by a guess, and a file of a copy is linked only at its branch and only
when git's whole list says it is committed.

*Heavy jobs addendum (2026-12-26).* `["term","turns"]` (`GET /api/terms/turns`,
`web/src/terminal/turns/Turns.tsx`) is a no-SSE-tie exception: the jobs keep the queue
in files on the host, so nobody could send an event. Finite `staleTime` and a poll of
30 s, as for the memory figures beside it, only while the Terminals page is mounted,
none while it is hidden, one read when it is shown again if the answer is stale, every
2 s while a job is being ended, and none after the first answer of a host without the
queue. The answer of "Go first" and "Stop" is put into the cache.

*MOVE addendum (2026-12-31).* `["terms","move",sid]` (`GET /api/terms/move/{sid}`,
`web/src/components/MoveHere.tsx`) says whether a session that runs outside kb can be moved
here. No event says that nothing is typed there any more, so it is finite-stale and polled
every 10 s, only while the page of such a session is open and in sight and the machine has
`move_in` on, and every second while a move runs. The press reads it again before it asks.

*NOW2 addendum (2026-12-31).* The terminal's Now tab reads the project's board from the
shared `["slate",slug]` and `["slates"]`, which `slate.updated` refreshes
(`terminal/rail/now/useNowBoard.ts`): no key and no poll of its own, also for the number on
the control of the closed panel. A post from it (`useSlateWrite`) answers after the board
was read again, so the row it changes is drawn from what the daemon says.

*RESTOREBACK addendum (2026-12-31).* `["term","restart"]` (`GET /api/terms/restart`,
`web/src/terminal/restart/useRestart.ts`) is read only while the list of terminals says
`restart_rev`, again when that number is another one, and every 2 s only while terminals
are being opened or told. Each press puts its answer into the cache unless something newer
is there. `["term","restart","row",id]` is the opened row: read when it opens. With an
older daemon (`restart_rev` absent from the list) neither is asked. The switch in Settings
reads the first one also when there is nothing to reopen.

*WAYS-BUTTON (2026-12-30).* `["terms","way",id]` (how the last change kb made of a
terminal's conversation stands) and `["terms","way-plan",sid,turn]` (what `From here`
would do at one message) are children of `["terms"]`, so `term.state` and `session.link`
read them again in every browser. The first is asked only where kb made a change, and
polled (1.5 s) only while one is under way; the second only while its sheet is open. After
going back the turns both ways have are DRAWN from the earlier way's key
(`convview/useWentBack.ts`), never written into the key of the new session: what is
stored for a session is only what its own capture says. The text of a message put back on
the prompt is held in memory only; the browser keeps ids (`kb:term.ways-pressed`).

*BROWSER (2026-12-31).* `["term","browser",id]` is who has the browser of a terminal's
agent, one word: never the address of the page. A finite-stale poll of 10 s with no SSE tie,
only while a door to the view is on screen, and one read when the view closes. What the view
itself shows and sends never enters the cache.

*TAILCORE addendum (2026-12-11): the tail poll.* `["term","conversation","tail",
termId, sid, after]` (the Conversation view's live tail, `GET
/api/terms/{id}/conversation/tail`, `web/src/hooks/useConvTail.ts`) is a
finite-stale poll with no SSE tie: every 3 s while the view is open, the tab
visible and the session working; one read when a finished turn is not captured
yet; none for 60 s after an answer that says there is no tail. `after` is the
newest captured turn, so a capture that lands is a new key and an immediate read.
A card of the To review page (`/terminals/_review`) uses the same key for that one
read, when its capture is older than the end of the turn, and never polls. *ASKTODO:*
the Now tab's checklist line for an omp session follows the same rule while the Now
tab is shown (a poll while working, else one read), under the key with `checklist`
appended and every 15 s, so it never shares the view's timer or cursor; a list older
than the loaded turns is read once under `["sessions","checklist-before",sid,from]`
(at most 5 ranged reads). A column
of the page that compares answers (`/terminals/_compare`) polls it like the view, but
all columns share one timer (`ConvTailOpts.pace`), which exists only while an agent of
one of them works and the tab is visible.
The tail is merged by turn id under the held capture windows and dropped when a
capture lands. The server answers idle polls from a cache and reads the runner at
most once a second per terminal. Terminal bytes still never enter the cache; the
key holds interpreted, scrubbed turns only. *LIVEWORDS (2026-12-24):* while an
answer carries the message being written (#11) the same poll runs every second,
with the whole text so far each time; the text is held beside the turns, never as
one, and goes when the finished message arrives.

*AGENTS addendum (2026-12-29): the agents poll.* `GET /api/terms/{id}/agents` and the
turns of one agent are finite-stale polls without an SSE tie, for a view that is open in
a visible tab: every 3 s while an agent runs, more slowly when none does, and at most
once a minute after an answer without a list. The server lists the files at most every
2 s per terminal and reads only what is new, so several readers cost no more than one.

*AGENTDATA addendum (2026-12-30): the polls of one agent's page.* The server's side of
them. `/about` every 3 s while the agent is open and its page on screen, or while the
answer is `partial`; once more when its state leaves `open`, then not again; 10 s after a
read that failed. It takes the last `rev` and answers `unchanged` without the texts.
`/steps` when a group is opened, and again when `rev` changes while it is open. `/asked`
once, when it is opened. The log is read at most every 2 s per agent, and only what is new
in it; a listing made since that says it grew is read for at once, so that the last poll,
which follows the list, has the answer. No SSE tie and no event, as for the list.

*AGENTSUI addendum (2026-12-29): the agents of a session.* `["term","agents",termId,
sid]` (`GET /api/terms/{id}/agents`, `web/src/hooks/useTermAgents.ts`) is a no-SSE-tie
exception: the agents write files on the host and nobody sends an event. For a verified
binding only, and only while the page is visible and the session works or an agent is
open: every 10 s for the one line, every 3 s while the list is on screen, and one read
after the end for the last states. Every 10 s after a read that failed (what was read
stays; `unavailable` counts as one) and while the answer is `partial`. Every 60 s after
an answer without a list, for as long as the last list had open agents, and for an idle
session whose harness reports background agents.
`[..., "run", run]` is an older run, read when it is opened. `[..., "tail", run, agent]`
is one agent's turns: while they are on screen, every 3 s until the agent ends and once
more then; a read that failed is tried again after 10 s. An agent that is open larger
(`?agent=`) reads the same keys, and the list draws no turns, so an agent is
polled once. No stream is opened (#24) and nothing is persisted.

*AGENTVIEW addendum (2026-12-30): the page of one agent.* Three more keys under the
list's own (`web/src/hooks/useAgentAbout.ts`), each only while that part is on screen.
`[..., "about", run, agent]` (what it was asked, did and gave back): every 3 s while the
agent is open or its answer is `partial`, once more when it ends, then never; 10 s after
a read that failed. The poll names the `rev` it holds, and `unchanged` keeps the held
object, so nothing is drawn again. `[..., "steps", run, agent, kind]`: when its line is
opened, and again when `rev` moves. `[..., "asked", run, agent]`: the whole request, once.
A 404 is an answer: what the list says is shown, and it is asked no more. The turns
(`"tail"`) are read only on the side **All turns** of the large view. The list has ONE
key for the line, the count on the tab and the tab. Which agent and which lines are open
is kept in memory per terminal and session (`terminal/agents/agentsTab.ts`): ids, no text.

*BPH A2 addendum (2026-12-23): the `["terms"]` rows are decoded at the API edge.* The
row type is the generated `TermItem` (ts-rs from `routes/terms.rs`, drift-checked in
`web/src/api/drift.ts`), so every runner fact is as nullable in the SPA as on the
wire; a stale holder is `{id, stale: true}` with every fact `null` and stays a row
(it is the operator's only way to remove it), shown as ended and `unknown`, never
with an invented value. `listTermsEnvelope` decodes row by row (`decodeTermRow`), a
row without an id is dropped and counted (with the daemon's own `dropped_rows`),
and the count is said on the console once per change: a shorter list is never silent.
`harness` and `renderer` are strings on this wire so a newer runner cannot make a
terminal vanish. The goldens are shared with the Rust tests
(`tests/fixtures/terms-list-v1.json`), and `web/src/test/hostileWire.test.ts` runs
every variant through the pure consumers the app-wide hosts call. The cache shape
is unchanged.

*TERMUI addendum (2026-12): names, the peek card and the pulse history.* Three
later additions conform to the rules above and register no query key. The
automatic terminal names a browser remembers (`localStorage["kb-term-names"]`)
are browser-local: bounded, pruned to the listed terminals,
never sent to the daemon and never in the cache; they are written only when
this tab's own terminal list or live rows change, never in answer to another
tab's write. The same entries carry each listed terminal's last known
directory, harness, start time and bound session, which the `["terms"]` read
uses to keep a stale row (the daemon lists it with every runner fact null) in
its project and joined to its session's live row;
that read also shows a terminal that was alive in the previous read and is
stale in this one unchanged for that one read and asks for one settling
read 3 s later. That read may hold a different terminal that has just missed its
first probe, never the same one again, and at most three reads in a row hold
anything; a settling read that fails is tried once more, after which the held
rows read stale. So the `["terms"]` query still never polls. The hover preview (peek card)
is one more client-side join of the terminals list and `live-status`; its
screen text is terminal bytes, so it is held in module memory and never enters
TanStack. That text is read imperatively through the existing
`GET /api/terms/{id}/read` (`gate_read`) only while the one card is visible
(a live pane every 2 s, an ended pane once, one terminal at a time, each read
bounded at 8 s); it is not a polling query (no key, no
`refetchInterval`), it is not persisted, and nothing is derived from it. The Now
tab's pulse history (run-state spans, context and cost readings, tool starts) is
module memory too, folded from the answers of the existing `["sessions","live"]`
poll by a query-cache listener that is not an observer of the query: no new
query, no new polling and no persistence, so a reload starts it
empty. The run state every terminal surface shows is still the daemon's rows
named by one vocabulary; no cache entry or store holds a state read off screen
text. The terminal's
text size (`localStorage["kb-term-font"]`) and the Conversation reader's own
size, width and window mode (`kb-term-convview-font`, `kb-term-convview-width`, `kb-term-convview-full`), and when each session was last
looked at (`kb-term-looked`: a moment and a turn id, never text) are
browser-local like the other reader preferences and never enter the cache;
which terminals have their reader open is module memory for one page load, and so
are the text, the choice and the results of a message to several terminals. The last
such message that two or more terminals took is browser-local too
(`kb.term.compare`: its text, its time and the terminals' ids), so that its answers can
be found after a reload; it goes when fewer than two of these terminals are listed. The
reader still reads only the capture-scoped keys named above, mounted only
while it is open. The To review page registers one key of its own (below): each of its
cards reads the conversation's keys once it is near the screen, three cards at a time
(the page that compares answers registers none), and which cards there
are comes from the terminals list, `live-status` and the marks of `kb-term-looked`.

*To see addendum (2026-12-27).* `["term","to-see",termId,sid,finished]`
(`web/src/terminal/review/ToSee.tsx`) holds what a card of the To review page shows as
"To see": the answers of `GET /api/terms/{id}/ls?recent=1` and
`GET /api/sessions/{sid}/memories`, each empty when it could not be read. It is a
no-SSE-tie exception: read once for each end of a turn (`finished` is in the key), when
the card may load its text, with a finite `staleTime` (5 min) and no poll. The pictures
themselves are blob URLs in memory and never enter the cache.

*GUEST (2026-12):* the Guests board (`/guests`) reads `GET /api/guest` under
`["guest", "overview"]`. `guest.updated` (`{seq, kind, grant?, drop?}`) invalidates
the `["guest"]` prefix and nothing else; the overview also polls every 30 s,
because a key's last call is not an event. The activity feed lives under
`["guestlog", ...]` on purpose, outside that prefix: `staleTime: Infinity`, no
event or timer re-reads it, and a gap or daemon restart re-reads it with
everything else. It is one more no-SSE-tie exception.

*ELSEWHERE addendum (2026-12).* The Terminals page shows the sessions that run in no
terminal of kb (`web/src/terminal/hub/ElsewhereGroup.tsx`): this group, and not the Now
band, is where they are read, and `place` on a `live-status` row (#11) says which of its two
lists a row belongs to. It adds no query, poll or stream: the group, the count on the
Terminals door, the number in the tab title and the "Running" words in place of **Go on**
all read the shared `["sessions","live"]` entry and `["terms"]`; the header's questions and
decisions read `["slates"]` and the dispatch queries. `WaitingChip` draws nothing for a
caller with terminals but stays mounted, because it is the observer that keeps the
live-status poll running on every page.

**PAUSE amendment (BPH-S2, 2026-12).** *PAUSE:* `['term','memory']` is a finite-stale query with no SSE tie except `term.memory` (change-only) and `term.pause`; paused rows ride `['terms']`; no new stream; pins are server-side, so they are not browser-local.

**SEARCHPAGE amendment (2026-12): the wide half of Search has no SSE tie.** `["search-wide", …]`
(`web/src/hooks/useWideSearch.ts`) asks every other corpus, so it is asked after a pause of 600 ms or on Enter, never
at each letter, and a document that lands does not ask it again: finite `staleTime` (5 min) and a Try again. It is
outside the `["search"]` prefix for that reason; the search of the corpus you are in stays inside it. What it asks is
pinned with the command `kb search` by `tests/fixtures/search-asks.json`. Nothing drawn moves: a group that has not
answered after 3 s becomes one line of a fixed height, and its rows come only when they are asked for (`LatePart`; pinned
by `web/src/routes/search.dom.test.tsx`).

**KNOW2 amendment (2026-12-31).** `memory.verdict` `{kb, id}` refreshes `["memories"]`
(through its burst gate) and `["sessions","knowledge"]`, whose rows say the verdict.
`session.memory_served` `{session_id, n}` comes once for each turn that got memories, so it
refreshes `["sessions","knowledge","recalls",sid]` of that session alone and never
`["memories"]`, where every read is a recall.

*Before-off addendum (2026-12-31).* The page `/terminals/_before-off` has no SSE tie of its
own. `["term","typed",...ids]` is polled every 10 s while the page is in view and read again when it comes
back into view; after a read that failed every box is unknown, never what it was before;
`["term","before-off",...]` is read only for an OPENED row (the tail and the agents again
every 15 s). Both are `gcTime: 0`. Its rows are the shared `["terms"]` and
`["sessions","live"]` join, held in the order first seen. The unsent words of the side
panel (`terminal/drafts.ts`) are client state that now also lives in this browser's
storage for 14 days: typed words only, never sent anywhere.

*2027-01-01:* the Knowledge tab adds `["memories","find",...]`, `["memories","one",kb,id]`
(asked when a row is opened) and `["memories","aside",...]`, all `staleTime: Infinity` under
the prefix that the `memory.*` events refresh. Closing a report has no event, so that write
refreshes the lists itself. "Similar sessions" on the session page is
`["sessions","knowledge","similar",sid]`, asked only once he opens the section.

### 24. One SSE connection per daemon per BROWSER — a SharedWorker owns the streams (SW-track)

The daemon is HTTP/1.1-only, and Firefox caps persistent connections at 6
per host:port; per-tab SSE streams exhausted that pool (parked sockets →
new tabs hung loading forever). So the SPA holds **one unfiltered
`/api/events` stream per daemon for the whole browser**: a SharedWorker
(`web/src/workers/sse.worker.ts`) hosts the context-agnostic connection
core (`web/src/sse/core.ts` — no DOM, no localStorage, injected
`CursorStore`), and tabs are thin MessagePort clients
(`web/src/sse/transport.ts`, protocol in `web/src/sse/protocol.ts`).
Frames are parsed by a hand-rolled fetch/ReadableStream SSE decoder
(`web/src/sse/stream.ts`), NOT EventSource — the daemon names every frame
with `event:`, so EventSource delivers only pre-registered types
(hand-maintained type lists; types subscribed after connect silently
dropped until reconnect). The stream carries NO `?types=` filter —
`metrics.tick` rides along (1 Hz is noise; the old on-demand second
stream is gone) and new daemon event types reach subscribers with zero
client changes. **Never open EventSource or stream `/api/events` from tab
code** — go through the `sse` facade (`subscribe` / `subscribeEvent` /
`subscribeAll`); the facade keeps per-tab registries + aggregation, so
the invalidation bridge (invariant #23) is transport-blind. Rules that
keep it correct: the worker is the sole cursor ADVANCER (in-memory; tabs
mirror `kb:lid:<url>` to localStorage, throttled, and seed a fresh worker
via `hello.cursors` — re-introducing per-tab cursor writes re-introduces
the multi-tab skip race); a port joins the worker's broadcast set only
after a valid `hello`, so the `snapshot` reply is always the port's FIRST
message (late-joining tabs get correct accumulated status); `gap` →
worker clears its cursor + broadcasts `resync` and every tab invalidates
wholesale; bfcache restore (`pageshow.persisted`) re-joins with a fresh
port and fires the same resync path (the tab missed every port message
while frozen — its `staleTime: Infinity` cache would otherwise serve
stale data indefinitely). The **direct fallback** (same core, hosted
in-tab, localStorage cursors) is load-bearing, not vestigial: it is the
compat story (no-SharedWorker browsers), the failure containment (no
`snapshot` within the handshake timeout → degrade), and the test escape
hatch (Playwright cannot intercept SharedWorker-initiated requests) —
force it with `?sse=direct` or `localStorage["kb:sse:transport"] =
"direct"` (also the dev workaround: HMR never reaches a running
SharedWorker). The worker URL stays a HASHED asset: a deploy briefly runs
two worker generations (bounded 2× connections; the build-sha drift
banner nudges stale tabs), whereas a stable name would be cached
`max-age=3600` and serve a stale worker under a new shell. The daemon
gauges live consumers as `sse_subscribers` in `metrics.tick` (dedicated
counter + Drop-guard in `routes/events.rs` — NOT `receiver_count()`,
which counts internal bus subscribers); e2e:
`tests/e2e/sse-shared.spec.ts`.

*FRAMESRETRY (2026-12): a login answer is waited out longer.* The core's
reconnect cap is 30s. It is 5 min while the answer is a login one (401, 403, a
redirect to another origin that is readable, a 2xx that is no event stream). A
tab that gets focus, becomes visible or comes back online calls `wake()`
(message `wake` to the worker; a later `hello` wakes it too), which retries only
those waits. Every other disconnect keeps the 30s cap and ignores `wake()`.

*SILENTSTREAM (ASKPAGE, 2026-12): a stream that says nothing is not a live one.* The
stream carries `metrics.tick` every second, so the core reconnects after 20 s without
a frame, with the cursor it has: a phone that slept, or a proxy that dropped the
connection without closing it, would otherwise show an answered question until a
reload. When the page comes back the live rows are read again (#23), whatever the
stream says.

*KT amendment (2026-11): terminal WebSocket carve-out.* The
one-SSE-connection-per-browser rule governs `/api/events`. A terminal
WebSocket belongs to one browser tab and one terminal (one ticket per
connection), never goes through the SharedWorker, and never carries SSE
frames. It does not change the connection budget for events. *BROWSER (2026-12-31):* the view
of an agent's browser has one such socket while it is open and its page is visible, and none
otherwise; its doors read one word (`["term","browser",id]`, #23) and open no socket.

*KEPT OPEN (2026-12): one connection per terminal the tab holds, bounded.*
The xterm Terminal and its connection (`terminal/engine.ts`) outlive the panel
that shows them; `terminal/enginePool.ts` keeps them. A tab holds at most 6
terminals (3 on a phone) and 256 MiB (64 MiB) of estimated buffer. Besides the
one on screen at most 3 (1) keep their socket, for a minute (20 s) unless the
tap stops sending to a parked viewer; the others keep the screen only and resume
when shown. Four rules hold this together. **(a)** Only the shown terminal
reconnects by itself, on the network, a returning tab or a server restart: a
parked one that loses its connection sleeps, so none of these costs a ticket per
kept terminal. **(b)** A terminal nobody sees has no effect on the page or the
program: it refuses input, takes no grid, writes no clipboard, says nothing and
reads no list. *(2026-12)* A press may end the tap's silence before the terminal is shown
(`setComing`); that lets output in and changes nothing else of this rule (what that output
says of a changed size or of the mouse waits for the panel), and the pool ends it after
`COMING_MS` when no panel took the terminal. **(c)** The page's signals (network, tab, theme) are bound once, in
the pool; nothing of a panel stays mounted for a kept terminal. **(d)** Only the
pool disposes an engine it holds, and a panel's cleanup acts with the token it
was given, so a late one cannot take the terminal from a newer panel. The pool
imports no xterm (the hub calls it from the entry chunk) and writes nothing to
browser storage; terminal bytes stay out of the query cache (#23). Close
disconnects, leaving the page does not, and nothing is held after a reload. *(2027-01-01)*
A ticket may be asked for early (at a press, a finger's on the Terminals page included, and
before the first drawing at a terminal's own address), a connection may not: it waits for the
page to say that there is a terminal to connect.

*CONVERSATION FIRST (2026-12): no connection before the terminal is shown.* An
agent's terminal can open as its conversation alone (`terminal/openAs.ts`,
`terminal/convfirst/`; browser-local, off by default). Until the operator asks
for the terminal there is no engine, no ticket, no socket and no pool entry for
it, and nothing mints one ahead; what the page says of it comes from the terminals
list and the live status. Going back parks the terminal like any other one that is
left. Only `useOpenView` decides which of the two is mounted.

*KBT2 amendment (2026-11): no new stream.* The switcher, the needs-you
banner, the badge and the notifications add no stream and no SSE kind of their
own; the kinds of the daemon's own terminal ledgers (`term.prompts`,
`term.commands`, `term.launches`, `term.quiet`, `ideas.changed`, `groups.changed`,
`term.order`), `session.link`, `session.named` and `session.status`
arrive through the one SharedWorker connection like every other. Key handling is
capture-phase on mounted terminal chrome only (Alt chords, Alt+K) or a
documentation-only keymap scope that never fires while the pane has focus, so a
key typed into the terminal always reaches the terminal. The Conversation view adds no stream and no WebSocket either: over a terminal it opens and closes only by the reader's own act, its Esc is a keydown handled inside the view (an Esc or an Enter typed in the terminal is the agent's, except the one Esc that disarms an armed Run), the four scroll chords are read in the terminal's own key handler, and the one listener it adds on the terminal host is a capture-phase wheel listener that scrolls the view while it covers the terminal.

*AWAYNOTE amendment (2026-12-31): the pages of one browser and Web Locks.* A page of a
terminal-admitted caller holds one Web Lock, `kb-page:` with a JSON of what it is (has the
focus, is a terminal page, the terminals it shows), and reads the list of these locks when it
has a system notification to raise (`web/src/terminal/notify/windows.ts`). Nothing is
asked of the worker or the daemon, and nothing is sent between pages. "Away" is
`document.hasFocus()`, never the page's visibility, and each page works out the same
single speaker from the list. Without Web Locks a page goes by its own visibility.

*WINDOWS amendment (2027-01-01): a window of a project or a group, and the toast.* The lock's
JSON also says what the page is about (`scope`, from its address), whether nothing on it tells
who waits elsewhere (`covers`) and whether it is visible (`seen`); a page of an older version
counts as one about everything. Each page works out from the list, for each event, the one
page that raises the notification (`speaker`) and the one that shows the toast (`toaster`), and
folds only what is its own. Marks, counts and the title are every page's own, at once. Still no
channel between pages: one exchange is the service worker's, which at a tap asks the open
terminal pages whose the terminal is (`kb-yours?`, 300 ms) and goes on without an answer.

*TERMUI addendum (2026-12): still no new stream.* The run-state tally, the
terminals column (at every width, amended 2026-12-31), the right rail's mini strip, the hover
preview and the Now tab's pulse charts add no stream, no SSE kind and no
WebSocket. The preview's screen read is a plain same-origin GET per refresh
while the card is visible, never a stream and never through the SharedWorker;
the pulse history is fed by the one existing `live-status` poll. The column's
keys (Up, Down, Home, End) are plain keydown handlers on its own focused links,
the arrows on its edge likewise,
and Escape for the preview is a capture-phase listener that leaves the event
alone, so a key typed into the terminal still reaches the terminal. The
Conversation reader over a terminal opens and closes only by the reader's own act (the title
bar's icon, its Close button, Escape while the keyboard focus is inside it):
an Escape or an Enter typed in the terminal is always the agent's (except the
one Escape that disarms an armed Run), and no
scroll listener opens or closes it. While it covers the terminal the four
scroll chords (Shift+PageUp, PageDown, Home, End) and the strip's wheel move
the reader; every other key still reaches the terminal. The grid following the
window (a window resize, a side panel, a terminal opened or switched to) is
this window's own `resize` event and action handlers posting the existing
`take-size`: no stream, no SSE kind and no polling.

*GUEST (2026-12):* `guest.updated` is registered in the event schema and fires once
per acts-ledger append (a pause, a resume, a drop decision, an observed key
change) and never per guest call (#6). The SPA's one subscriber is the
`["guest"]` arm of the bridge in #23. It rides the one SharedWorker stream; no
tab opens its own.

### 25. Reading lists — derived read-state, review::Anchor reuse, no generation bumps (RL-track, v0.18)

Reading lists (the v0.13 bookmarks replacement; `lists` + `list_entries`,
V0015, V0016 dropped the old table) are per-kb sqlite side-channel state
with four load-bearing rules. **(a) Read state is DERIVED, never
stored** beyond the manual `read_override`: every list response builds
one `(DocSummary, reading::ReadingSummary)` per distinct artifact and
runs `kb_core::lists::derive_read_state` per entry — for a whole-artifact
entry the mark on the document first, then the override, then
section dwell (`Section{id}` joins `summary.sections` on the live DOM
heading id, the invariant-#19 id space), then the artifact's own state
(`reading::doc_state`, #19: the furthest point by words, ≥ `FULLY_READ_PCT`).
Setting an override on a whole-artifact entry clears a contrary document mark in
the same transaction, or the switch in the list would do nothing. Storing a
computed state would rot the
moment a visit lands. **(b) Entry anchors ARE `review::Anchor`** —
serialized canonically via `lists::anchor_to_json` (the dedupe index
compares anchor TEXT byte-wise; never hand-build the JSON) and
re-resolved by the indexer's `ListAnchorHook` (`enrich.rs`, registered
last) through `review::fuzzy_resolve_anchor`. Staleness is persisted ON
THE ROW (`anchor_stale` — restart-safe by construction); transitions emit
`list.entry.anchor_stale` / `_resolved` only AFTER the
`ListEntriesSyncResolution` write lands, and that machine write never
touches `updated_at`. **(c) No list mutation bumps the index
generation** (invariant #15's pin test asserts it) — lists never change
the lance row-set; a gallery list-membership badge must therefore use
the lifted-hook decoration pattern, never a generation bump. **(d)
Ordering is a dense 0-based renumber inside one sqlite transaction** —
race-free because all writes serialise through the storage actor; a
bulk import is ONE transaction and ONE `list.updated` emit (no per-entry
SSE storm), preserving entry ids/`created_at` on same-list round-trips
and reminting ids that live in another list (table-wide PK). The
portable kb-list/1 Markdown grammar is pinned by golden tests in BOTH
kb-core (`lists::tests::golden_markdown_export_is_stable`) and kb-cli —
divergence fails tests, not users. Surfaces: `routes/lists.rs`,
`commands/list.rs`, SPA `["lists"]` / `["list", kb, id]` keys +
`?sec=`/`?list=&entry=` deep links (docs/reading-lists.md).
*v0.33 X3 — prune:* tombstones stay READ-TIME derived (an entry whose
artifact_id no longer resolves — relocate rekeys entries, so a moved doc
is never a tombstone); `lists::prune_list` deletes every tombstoned
entry in ONE tx (dense renumber preserved), `POST …/lists/{id}/prune` /
`kb list prune` / the SPA "clean up" button all go through it, emitting
one `list.updated` only when removed > 0 — rules (b)/(c)/(d) unchanged.

### 26. ONNX Runtime is isolated to `kb-embedder` (portability)

`fastembed` (and the ONNX Runtime it bundles) is an **optional** kb-core
dependency behind the `local-embedder` feature. Only `crates/kb-embedder` enables
it (`kb-core = { features = ["local-embedder"] }`); kb-server and kb-cli
depend on kb-core WITHOUT the feature and link **zero** onnxruntime. So the heavy
native dep lives in exactly one binary — the niced sidecar the daemon spawns. The
daemon drives **both** embedding and reranking over the stdin/stdout NDJSON IPC
(`embed_ipc`): `IpcBackend` (embed) + `RerankerClient` (rerank, a
`kb-embedder --reranker` subprocess). `embed::Reranker`/`Embedder::new`/`download`
and the `fastembed::*` enum maps (`fastembed_model`/`fastembed_reranker`) are all
`#[cfg(feature = "local-embedder")]`; the model/reranker registry tables
(`ModelInfo`/`RerankerInfo`) are fastembed-free so the daemon reads `dim` etc.
without ORT. Load-bearing consequences: (a) ORT is **statically bundled**
(`ort-download-binaries-rustls-tls`, NOT `ort-load-dynamic`) — the old dlopen
path deadlocked (macOS-era finding); the static bundle also keeps the daemon
ORT-free and portable, and no in-process `Reranker` may come back into kb-server; (b)
`cargo {test,clippy} --workspace` must pass `--exclude kb-embedder`, else Cargo
unifies `local-embedder` ON across the shared kb-core rlib and pulls ORT into
every binary (the `justfile` `ci-workspace` does this; `ci-embedder` covers the
ORT surface); (c) every match on `EmbedderBackend` needs the `Local` arm gated, or
it's non-exhaustive with the feature off; (d) `kb model download` shells out to
`kb-embedder --download-only` (kb-cli links no ORT), and the sidecar compares a
model's files with the sha256 values in `crates/kb-core/model-digests.toml`
before ORT opens one (`embed_digests`; a mismatch loads nothing, a model without
an entry loads with a warning); (e) ORT binaries are fetched
from a CDN at build — for offline builds set `ORT_LIB_PATH=<dir>`
(`ORT_LIB_LOCATION` is the deprecated alias; `ORT_STRATEGY` does not exist in ort-sys 2.x) to link a local ONNX Runtime instead.

*BGEM3 amendment (2026-12-31): a large model is fetched only when asked for.* A model with `ModelInfo::download_by_hand`
(`bge-m3`, 2.3 GB) is loaded from the cache and never over the network: the sidecar of a daemon exits and names
`kb model download`, and the corpus answers by words. Only `--download-only` (`Embedder::download`) fetches it. The
published image does not carry it (`KB_EXTRA_MODELS` in the Dockerfile is empty). Pins: `embed.rs`
`bge_m3_is_registered_and_never_fetched_unasked`, `a_model_that_is_downloaded_by_hand_is_not_fetched_to_load_it`.

*Pin (AH9):* `scripts/ci/ort-isolated.sh` (ci.yml `supply-chain` job, self-tested by `scripts/ci/ort-isolated-selftest.sh`) fails when a workspace member other than kb-embedder can reach ORT or when a cargo command line would unify `local-embedder` as consequence (b) describes; see docs/invariant-test-map.md.

### 27. Stored `Doc.path` is canonical; artifact IDs are source-relative

The indexer's `prepare_doc` (formerly `index_file` — GC-B7 split it into
`prepare_doc`/`finish_indexed_doc`, batch-committed in between via
`commit_prepared_batch`; behaviour unchanged) stores
`paths::canonical_abs(path)` (canonicalise-or-fallback) and
`reconcile` walks the **canonical** source root, so a symlinked source root —
WSL/bind mounts — doesn't desync the canonical
prefix check in reconcile's delete pass or the exact-match in
`get_by_source_path`. The daemon also canonicalises `source_path` at bring-up, so
the watcher agrees. **Artifact IDs do NOT depend on this**: they derive from the
source-relative path via `paths::doc_rel_path`, which canonicalises BOTH sides
before stripping — changing the stored absolute representation must never change an
id (ids key review files, history, reading-progress). Existing indexes self-heal on
the first reconcile after upgrade (canonical rows replace raw ones); non-symlinked
roots are a no-op (raw == canonical). The daemon already canonicalised
`source_path` at bring-up before this change, so the standard daemon flow stored
canonical paths regardless — this hardens the **core** layer (tests, containers,
any caller that passes a raw symlinked root), not a live production data-loss.
Regression: `reconcile_emits_delete_through_a_symlinked_source_root`.

**Known limitations (symlinks below the root).** The fix covers a symlinked
*root*; two narrower shapes are out of scope: (1) an **intermediate** path
component that is a symlink can make `doc_rel_path` derive a different rel-path —
hence a different artifact id — between an index run (canonicalise succeeds) and a
delete pass for an already-gone file (canonicalise fails → raw fallback), so the
`artifact.removed` id and its id-keyed cleanups may target the wrong id; (2) a
source **file** that is itself a symlink to a target *outside* the root is stored
under its canonical out-of-root path, which then fails reconcile's
`starts_with(canonical_root)` check (never reconciled away). Neither can create a
row any more: `walkdir` does not follow symlinks, the watcher ignores anything
that is not a regular file, and `prepare_doc` refuses a path whose canonical form
is outside the canonical root, so no row can point outside its corpus. A row
left from before is refused by every handler that edits, replaces or removes its
file (`boundary::confine_source`). Symlinked source *files* stay unsupported;
keep corpora on real paths.

*Relocate amendment (F3, 2026-07-30):* ids stay path-derived — and every
change of an artifact's path goes through the **relocate engine**
(`kb_core::relocate`, `kb mv`, `POST …/docs/{id}/move`, `…/folders/rename`;
for a rename made outside kb see below). It writes a durable `moves` intent
row FIRST (V0032, `completed_at` stamped inside the same sqlite tx as the
rekey), renames source + `.review/<id>.json` (internal id rewritten) +
`.attachments/<id>/` under the per-kb `review_lock` (#6), then ONE actor
write-lane message clones the lance row under the new id PRESERVING the
embedding (chunks re-keyed, no re-embed), UPDATEs every id-keyed sqlite
consumer in one transaction (edges both ends, sessions + children incl.
`session_files.target_artifact_id`, history, reading_sections, reading_places,
`list_entries` — positions/notes untouched, #25 — memory tables, snapshots,
atlas points, `excluded_files.path`) and bumps the generation once (#15).
The watcher race is guarded two-layer (in-memory `PendingMoves`, 10 s TTL,
registered BEFORE the rename + durable moves-table suppression consulted by
`process_delete`); `bring_up_kb` replays incomplete moves idempotently and
ABANDONS never-renamed intents so they can't suppress a real delete
forever. Old identities keep resolving through the newest-wins `moves`
chain: SPA shell `/a/{kb}/{old_rel}` → 301 (query preserved), `/lookup`
returns the live doc as Exact, `/docs/{old_id}` → 301. A session captured in
ANOTHER corpus keeps the old id on its `session_files` rows: both directions of
the document link ask the `moves` chain at read time, an old id counting only
for the time it meant this document. `[host_paths]` never takes part in an id. Known accepted
costs: atlas historical coords strand until the next rebuild. (FU1 wired
the shared indexer DedupCache into relocate — rekey on move, no re-embed.)

A folder move (`relocate_folder`) takes the files without a document (images,
data) along after the documents. It checks every target first and moves nothing
if one is taken. Dot files, links, excluded files and files whose comments have
no document stay where they are and are reported as `left_behind`. So does a
file that `skip_patterns` keep out of the index, if no pattern covers the path it
would land at: the move would put it into the index. A file that a link in the
new folder would put into a dot directory stays as well. A directory that cannot
be read stays too, but if it holds a document the whole move is refused.

*Manual renames (`kb_core::follow`).* A file renamed or moved with `mv`, a file
manager, `git mv` or a checkout is already at its new path, so the indexer task
runs the second half of the engine for it (`relocate::finish_moves`): the same
`moves` row, sidecar rename, storage rekey, events and redirects. It does so in
queue order, before the new path is indexed and before the old one is deleted.

- **Evidence.** Either the watcher saw both ends (`WatchKind::Moved`, one unit
  per flush, files and whole folders; an edit in the same step is fine), or the
  content shows it (`follow::unseen_moves`): a document's file is gone, exactly
  one file without a document has the same bytes, and no other document has
  them. Blank files never match. Two candidates mean no move.
- **The name wins.** If the old path is occupied when the rename is reported,
  nothing moves: that is an editor's backup rename or its save through a
  temporary file. The exception is another document that moved there
  (`mv b c; mv a b`, a renumbering). It counts if the new path has the stored
  content and the old path has a document of the same flush or the stored
  content of another one, because a long chain spans several flushes. A file
  created at the old path after the report (`Rename::left`) is a new document.
- **Comments of two documents are never mixed.** A target with comments or
  attachments of its own keeps them, as `kb mv` refuses it. The renamed
  document's row leaves the index with the KeepUserData cascade: its comments
  and attachments stay on disk under the old id. A target that is not indexed
  (unmapped, skipped, excluded) is treated the same, so renaming back brings the
  comments back. In a renumbering (another document took the old path) a target
  document whose file is gone is deleted instead, comments included: otherwise
  one refusal would shift the comments of the whole chain.
- **Renamed twice.** If the new path is gone again when the indexer gets to a
  rename, the document waits under its old path for the event that tells where
  the file went, or for the next reconcile pass (`MoveFollower::moved_on`).
- **A late comment follows too.** One that is written to the old id after the
  rename, by an open page or an agent, goes to the new id, unless the old id has
  a comment file of its own (`comments::current_id`).
- **A delete waits for the move.** A reconcile pass that is about to delete waits
  for twice the watcher's debounce first, so it cannot overtake a rename. The
  delete of a document with comments runs one second after its flush or pass at
  the earliest, because a checkout removes the old files before it writes the
  new ones (`follow::REAPPEAR_GRACE`).
- **Cost.** Documents are rekeyed up to 100 or 8 MB per storage message
  (`StorageMsg::RelocateDocs`), and the dedup cache moves along, so the new
  paths are read and hashed but not embedded. The search by content walks the
  corpus once or twice per flush or pass, and only if a document lost its file or
  a new file has the content of a stored one.
- **A move that failed half way** is finished by the startup replay. Until then
  the orphan sweep keeps the state under the old id. The replay gives up if a new
  document has taken the old id.
- **An open page** follows: `artifact.removed` carries `moved_to`.
- **Not followed:**
  - Two names swapped: each name keeps its state, which then belongs to the
    other content. The daemon logs a warning with both names.
  - A move with an edit that no watcher saw, and a move to another corpus. The
    same goes for a rename followed at once by an edit that replaces the file
    (`mv a.html b.html && sed -i … b.html`): the watcher reports no pair for it.
    Agents use `kb mv`.
  - A copy that was indexed before the original was deleted.
  - A downward renumbering done slowly, one indexed step at a time, if the first
    document had comments: the comments shift by one.
  - A renumbering that a reconcile pass walks before the watcher reports it (a
    window of half a second): the comments shift by one.
  - An edited file renamed while more than 1,024 changes are queued: a reconcile
    pass can delete it first.
  - A comment sent from the open page of a deleted document: it can land on an
    older document that once had that name.
  - Text being typed when the page follows a rename: the draft stays in local
    storage under the old id, and the new page does not show it.
  - The second pane: it stays on the old id.
  - The other query parameters of the page after a move from its dialog: only
    `view` is sure to survive.

Regressions: `file_renamed_by_hand_takes_everything_along`,
`folder_renamed_by_hand_takes_everything_along`,
`file_moved_while_the_daemon_is_stopped_is_recognized`,
`moved_corpus_is_followed_and_not_held`, `two_candidates_are_not_a_move`,
`backup_rename_leaves_everything_with_the_name`,
`rename_over_a_commented_document_mixes_nothing`,
`rotated_names_keep_the_comments_with_their_content`,
`renumbering_over_two_flushes_keeps_the_comments_with_their_content`,
`renumbering_downwards_replaces_the_deleted_first_document`,
`renumbering_never_deletes_the_comments_of_a_file_that_exists`,
`a_second_delete_leaves_comments_that_were_kept`,
`renamed_twice_under_a_backlog_takes_everything_along`,
`renamed_and_deleted_under_a_backlog_leaves_nothing`,
`swapped_names_move_nothing_and_lose_nothing`,
`new_file_at_the_old_name_does_not_get_the_comments`,
`delete_right_after_a_rename_removes_everything`,
`pass_does_not_overtake_a_rename_the_watcher_still_holds`,
`comment_written_to_the_old_id_lands_on_the_renamed_document`,
`excluded_document_at_an_old_name_keeps_its_own_comments`.

### 28. Federated read handlers fan out concurrently in submission order

**Multi-kb, one process** — not multi-daemon. "Fleet" here means every
corpus in `state.kbs` on *this* daemon. Remote daemons (`daemons.toml`,
`kb fleet status`, SPA daemon switch) fan out on the **client** side;
the server never proxies scope=all to peer hosts.

Every "scope=all" / multi-kb read handler — `search` (browse + hybrid), `memory`
recall, `sessions` (list/get/memories/touches/readings + the find-first lookups),
`lists`, `notes`, `anchors` (corkboard + stale), `/inbox`, `/queries/zero-hit`
(GC-B3), `/stats`, `/kbs` — runs its
per-corpus work through `routes::buffered_join(futs, state.fanout_cap)`, NOT a
serial `for (name, ctx) in state.kbs` await loop. Latency was linear in corpus
count; the operator runs ~18 corpora. *PF-R1:* the cap is the operator-
configurable `[server] fanout_cap` (default 8 = the old hardcoded value;
`routes::FANOUT_CAP` remains the one true default constant backing
`ServerSection::default_fanout_cap()` — never let them drift), resolved once
at boot/restart onto `KbHandles::fanout_cap`. It changes CONCURRENCY only —
submission order, `buffered` (never `buffer_unordered`), and the fold are
untouched by any value, and `buffered_join` clamps 0 to 1.

Three things are load-bearing:

1. **Submission order, not completion order.** `buffered_join` is built on
   `futures::StreamExt::buffered` (ordered), never `buffer_unordered`. The merge
   is order-sensitive: per-hit kb attribution (see the 2026-08-21 `(kb, id)`
   amendment below — superseding the old `id_to_kb` first-wins map), the RRF
   arm order, and relevance-mode output all depend on iterating corpora in
   `BTreeMap` order (the
   `state.kbs` map is a `BTreeMap`, invariant: deterministic iteration). Callers
   build one boxed future per corpus, bake the kb name into each future's output,
   `buffered_join`, then fold in the returned (submission) order and apply the
   existing explicit sort. A completion-order collect would flip these under load
   — the golden gates are `federated_search_scope_all_is_deterministic_and_attributes_kbs`
   and the `memory_recall_*` / `l7_recall_*` suite.
2. **No `std::sync::Mutex` guard across a fan-out await (invariant 15).** Inside
   each future, take any guard (embedder, `last_reconcile`), extract the owned
   value, drop the guard, THEN await. `Embedder::model_name()` returns `&'static
   str`, so the embedder guard drops at the `let model` before the storage await.
3. **Per-corpus skip-on-error isolation.** Each future returns a partial
   (`Vec`/`Option`/`Result`); the caller folds and DROPS failures. A future must
   never `?`-propagate a per-corpus error — one corrupt corpus must not 500 the
   whole fleet view (the pre-refactor `continue`/`unwrap_or` behaviour).

`buffered_join` is `pub(crate)` in `routes/mod.rs` with `CorpusFut<'a, T>` (the
boxed-future alias) and a submission-order / cap-concurrency / fold-drop unit
test. The closure can't be higher-ranked over the item borrow (a `for<'b>` bound
quantifies over `'static` and the futures borrow non-`'static` handler locals), so
callers pre-build the `Vec<CorpusFut>` rather than passing a closure to a generic
`fanout(items, cap, f)`. Don't reintroduce a serial federated loop, and don't
swap `buffered` for `buffer_unordered`.

**CT amendment (2026-08-21) — federated merge attribution now keys on
`(kb, id)`, not id alone; submission-order determinism is retained.**
Bullet 1's original "`id_to_kb` first-wins" claim assumed `DocSummary::id`
(a source-relative-path hash, invariant #27) is globally unique across
corpora — disproven by the same collision the ARTIFACT HOST GRAMMAR v2
amendment (invariant #7) documents: two kbs sharing a rel path hash to
the same id. The old `id_to_kb.entry(id).or_insert(kb)` first-wins map
attributed EVERY hit sharing that id to whichever kb folded first, and
`rrf_fuse`'s id-only dedup then merged both corpora's score contributions
into a single row under that one kb — silently losing the other corpus's
hit rather than surfacing it. `federated_search` (`routes/search.rs`) now
tags every arm with its owning kb name AT FOLD TIME (`Vec<(String,
DocSummary)>` throughout the browse, hybrid, and rollup/rank-map paths —
no separate `id_to_kb` lookup map at all), and
`kb_core::fusion::rrf_fuse_keyed` (the keyed counterpart of `rrf_fuse`,
same `Σ 1/(k+rank)` + stable-sort contract) accumulates on `(key,
doc.id)` instead of `doc.id` alone: two arms sharing a key still merge
their contributions exactly like `rrf_fuse` (a corpus's own bm25 + vector
arms, pre-fused into one arm per corpus before reaching here), but two
arms with DIFFERENT keys never merge even on a colliding id — each keeps
its own row and its own score. Every per-hit merge map downstream of the
fan-out — the reading rollup, `bm25_rank`/`vec_rank`, the snippet-body
map, and `cmp_search`'s sort/tie-break key — is keyed the same way via
`hit_key(kb, id) = "{kb}:{id}"` (`:` is safe: `KbName::new` forbids it in
a kb name).

Submission order itself — the OTHER half of bullet 1 — still decides
ties: arms are submitted in `state.kbs` `BTreeMap` order, `buffered`
(never `buffer_unordered`) drives the fan-out, and first-appearance across
arms is the FINAL tie-break of the merge (see the RANK amendment below for
what now precedes it). Only the per-hit IDENTITY key changed here, not the
ordering discipline. Golden coverage:
`federated_search_scope_all_is_deterministic_and_attributes_kbs`
(`crates/kb-server/tests/end_to_end.rs`) plus `fusion.rs`'s
`keyed_fuse_keeps_same_id_distinct_across_different_keys`,
`keyed_fuse_still_merges_same_key_arms`, and
`keyed_fuse_matches_plain_fuse_when_every_arm_shares_one_key` tests, and
`search.rs`'s `cmp_search_uses_explicit_keys_not_the_docs_shared_id` test.

**RANK amendment (2026-10) — the cross-corpus merge is score-weighted RRF.**
(Since ONERANK below: only under `[server] search_ranking = "per-corpus"`.)
Rank-only RRF gave every corpus's rank-0 hit the same `1/K`, so all-corpora
search ordered by corpus NAME, not relevance. `federated_search` now calls
`kb_core::fusion::rrf_fuse_keyed_scored(arms, RRF_K, limit, w)` with
`w = FED_SCORE_WEIGHT` (0.25) over the post-filter survivors only (R0/#11,
category, read facets are applied inside each corpus's arm, so a filtered-out
hit never contributes to the normaliser `m` = the largest finite positive raw
score). Each contribution is `1/(K+rank) * ((1-w) + w*clamp(s/m, 0, 1))`; a
missing, NaN or non-positive score counts as `rel = 0`. Within-arm order is
inviolate: a contribution is clamped to at most the previous one in its arm.
With fewer than two non-empty arms, no usable `m`, or `w = 0` the modulation
is skipped entirely and the output is byte-identical to the rank-only fuse
(`rrf_fuse_keyed` is that `w = 0` call). The merge falls back to rank-only
(`w = 0`) when the CONTRIBUTING arms' raw scores are not one kind (contributing
= returned at least one hit, so a skipped, errored, empty or R0-emptied corpus
never counts; decided by `fed_scores_comparable(mode, ..)`): in `hybrid`, any
contributing corpus that fell back to plain BM25 (no embedder, failed/late
embed); in `semantic`, that, or more than one embedding model among them.
Embedding models do NOT matter for `hybrid` (RANK3): its arm score is the
per-corpus RRF of ranks, not a raw cosine.

**What is modulated is a bounded heuristic, and which score it is depends on
the mode.** `keyword` arms carry raw BM25, but IDF is corpus-local, so
cross-corpus magnitudes are only roughly comparable. `semantic` arms carry raw
vector similarity, only comparable on one model. The default `hybrid` arm
carries an already rank-based RRF value (1/60 per arm, plus title and graph
boost), so there the factor measures within-corpus arm agreement and boosts,
not an absolute relevance magnitude. The bound (`w = 0.25`, within-arm order
inviolate) caps the influence in every mode; this is not a claim of calibrated
cross-corpus relevance. Ordering is `total_cmp` on the fused score (NaN last),
then first-appearance across arms, so `BTreeMap` order is the final tie-break
only.
Pins: `fusion.rs` `scored_fuse_*` tests and `end_to_end.rs`
`federated_search_scope_all_orders_by_relevance_across_kbs`,
`federated_search_r0_filtered_transcript_does_not_affect_order`, and
`search.rs` `fed_scores_comparable_pins_every_branch`, `embed_rank3.rs`
`hybrid_scope_all_weights_by_score_despite_empty_keyword_corpus`, with
`federated_search_scope_all_is_deterministic_and_attributes_kbs` now a true
score tie. The fused `Hit.score` is comparable only within one response.

**SEARCHPAGE amendment (2026-12): a federated search can say whom it asks.** `holds=` (kinds of corpora, csv) and
`except=` (corpora, csv) on `GET /api/search?scope=all` drop corpora BEFORE the fan-out, so one that is left out costs
nothing and is not in `degraded[]`; one that was asked and failed or was late still is. An unknown word in `holds` is a
400. Without the two the answer is what it was.

**KEPTREPL amendment (2026-12): what is asked for by kind is answered as such.** `holds=files` reaches the files corpus
also with `[terminal.files] federated` off. With `holds=memory` forgotten memories are taken out of each arm before the
fuse (unless `status=` is given), and a replaced one names its successor (`replaced_by`) and moves behind the others
AFTER the page is cut, so the merge, its scores and the order inside an arm are untouched. The claims are read from the
gallery memos (#15) of every memory corpus, beside the arms; one that cannot be read is `search.replaced` in
`degraded[]`. A claim is a bare id: it means the claimant's own corpus when that has the id. Plain search without
`holds=memory` still finds tombstones. Every `scope=all` hit carries `kind`. Pins: `tests/search_replaced.rs`,
`federated_files_corpus.rs` `kept_files_answer_to_their_kind_with_the_setting_off`, `search.rs`
`a_replaced_memory_leads_to_the_newest_one_that_stands`.

**PLACE amendment (2026-12): the passage is found after the page is cut.** `routes/search_place.rs` looks only at the
hits that are returned, in every scope, and sets `snippet`, `section` and `by_meaning`; it never moves, drops or scores
one. Bodies are read one round trip per corpus and keyed on `(kb, id)`; the page of an HTML hit is read and parsed on
the blocking pool (the first 50 hits, 4 MiB each), both through `buffered_join`. Words are compared by the index's
analyzer, twice for a word with an accent, because it takes the ending off before the accent. A section is a heading
the browser will go to: h1 to h3, the FIRST of its id, from `parser::text_blocks_placed` (pinned to the runtime's ids,
#14); otherwise the nearest one above it. Navigation is never the place. A corpus that failed or was late here is
`search.place` in `degraded[]`; with a `deadline_ms` that is used up it still has one second, so one slow corpus does
not take the passages of the others, and without a `deadline_ms` it has five, so a folder that hangs does not hold
back the hits. A transcript is never `by_meaning`: its words are also in `code`, which is not looked at.
No word of the query goes to a log. Pins: `tests/search_place.rs`, `search_place.rs` `of_two_headings_with_one_id_only_the_first_is_an_address`,
`a_corpus_whose_places_are_late_is_named_once`.

**ONERANK amendment (2026-12-31): a search is ONE list over all corpora.** The merges above let the best hit of every
corpus compete for the first places, also of one with nothing to say. By default (`[server] search_ranking = "one-list"`)
an arm now returns the hits of its two searches as they came, filters applied, and `kb_core::fusion::one_list` orders
them after the fan-out: hits by words by score (made comparable, see below), hits by meaning by similarity,
joined once by place. `scope=one` in `hybrid` is the same function over one corpus. What stays: the fan-out and its submission order (it breaks ties), the
`(kb, id)` identity, a failing corpus dropped and named (also when only one of its two searches failed), nothing read
that was not read before. What does not hold any more: the order within an arm can change in the merge. Load-bearing:

- **Similarities compare only within one space** = (model, whole documents or passages). Each space has its own list,
  its hits spread to where they would stand on average if all spaces were equally good. Never sort two models together.
- **A corpus without a space** (no embedder, a failed or late embed, no vectors yet) counts its words for both halves.
  Without any space at all the answer is that of `mode=keyword`.
- **Small corpora**: BM25 is made with the IDF of its own corpus, so a rare word weighs five times as much in 2,000
  documents as in five. For the list of all corpora `across_corpora` divides a score by the root of the most a word can
  weigh in its corpus (from the row count, which is kept in memory), and by a little more for each further hit of the same
  corpus. The order within a corpus stays. Without it no document of a corpus under 60 documents was among the first ten
  of a search by words. Never compare raw BM25 scores of two corpora.
- **Weights**: 3 to 1 for meaning in a question, even up to three words and when a word is written like an identifier
  (`retry_limit`, `ERR42`, `parseQuery`; `LaneWeights::for_search`). With even weights the words win a tie. With 3 to 1 a
  looked-up identifier fell from the first five in 23% of the cases to 9%, with even weights it is there in 45%.
- **Titles**: `title_words` leaves out common Italian and English words and those of three letters or fewer.
- `bm25_rank` / `vec_rank` are the places in the lists the score was made of, so across corpora and after the filters.
- Recall (#10) and the search in conversations (#11) do not use it.

**BGEM3 amendment (2026-12-31): vectors of two models are never compared inside a corpus either.** Two models can have
the same width (bge-large and bge-m3), so the check of the width at the start does not see a change. sqlite knows the
model of each vector (`doc_embedding_model`); one without a record is from a model older than the records, so never
from one with `ModelInfo::always_recorded`. While more than one document in twenty is behind
(`KbContext::re_embedding`), the arm gets no query vector: it is a corpus without a space, as above, and `degraded[]`
says `reembed`. The same holds for recall, recollect, the artifacts of `/api/context` and `atlas/similar`. A new reader
of vectors that takes a query from outside the corpus asks `re_embedding()` first. `vectors_current` only goes from
false to true: a change of model restarts the daemon (#13). Pins: `tests/re_embedding.rs`; `embed.rs`
`vectors_of_another_model_are_counted`.

`per-corpus` is the code before, unchanged, and goes when nobody needs it. Pins: `fusion.rs` `one_list_*`,
`a_word_that_is_looked_up_is_found_before_what_is_only_near`, `a_sentence_with_an_identifier_in_it_is_a_lookup_too`,
`a_large_corpus_does_not_hide_a_small_one`, `small_words_lift_no_title`; `tests/search_one_list.rs`;
`end_to_end.rs` `federated_search_without_any_embedder_is_the_search_by_words`; `embed_rank3.rs` for the old order.

### 29. Wikilinks/backlinks ride the existing edge graph; resolution is pure + corpus-local

A note's `[[target]]` / `[[target|alias]]` reference is the connective tissue
that links notes to any artifact, note, or session. It is NOT a new entity or a
new table — it rides the v0.3 `edges` table (`kind="link"`), so wikilinks flow
into the backlink/outlink counts, the atlas link-layer, and the graph route the
same way HTML `<a href>` links always have. Load-bearing shapes:

- **Parsing + resolution live in `kb_core::links`, pure + LLM-free.**
  `parse_wikilinks` uses comrak's wikilink AST (`wikilinks_title_after_pipe`),
  so code spans/fences are skipped exactly like `notes::scan_tasks`. `resolve`
  is a pure function over a supplied `&[DocLite]` (the caller does the I/O) with
  a deterministic first-hit ladder: **id → source-relative path → exact title
  (ci) → unique basename (ci)**. Tiers 3–4 may be `Ambiguous` (the graph drops
  those — a shared title isn't an unambiguous edge). Resolution is
  **corpus-local** (each kb's edges live in its own sqlite); never resolve a
  wikilink cross-kb.
- **The grammar is golden-pinned in BOTH languages and must stay in lock-step**
  — `kb_core::links` (Rust, comrak) and `web/src/lib/wikilink.ts` (the SPA hast
  pass), the same dual-render contract callouts use. The SPA does NOT re-resolve:
  the server hands it a resolution map (`NoteDetail.links`, keyed by
  `normalize_target(target)`) and the SPA looks targets up by the same
  normalization, so a rendered link and the recorded edge always agree.
- **The render path is unchanged.** `markdown::kb_options` does NOT enable the
  wikilink extension — resolving a target to a permalink needs storage, which the
  pure render path lacks — so served HTML leaves `[[…]]` literal and the SPA
  renders links from the map. A dangling/ambiguous link is a muted "pending"
  affordance, never an error.
- **The edge hook parses from `raw_source`, gated on a literal `[[`.** The
  `EdgeRecordHook` (invariant kb-core #5) resolves a Markdown note's `[[…]]`
  against `list_link_names()` (id, path, title of every document, in
  `list_docs` order, listed once per flushed batch: all its rows are stored
  before the first hook runs) and records `kind="link"` edges deduped with the
  HTML-link pass; `EnrichCtx.source_root` maps candidate abs paths to rel. Plain
  notes (no `[[`) pay nothing. Reverse lookups go through `backlinks_of(id)`.
- **Resolution is index-time; danglers heal on the SOURCE's next index, not the
  target's.** A `[[B]]` written before B exists records no edge; when B later
  appears, the edge materialises only when A is re-indexed (touch/edit A). The
  SPA's inline render of A self-heals immediately (outgoing links are resolved
  live per request), but B's backlink panel won't list A until then — an
  accepted limitation (no retroactive reverse re-resolution scan). The SPA
  backlink panel listens to `artifact.indexed` (not just `note.*`) so it
  refreshes the moment any reindex commits an inbound edge.
- **Memory-to-memory wikilinks: declined again (2026-08 close-out, Unit 4)**,
  re-investigated on the hypothesis that widening `EdgeRecordHook`'s
  `is_markdown(ctx.path)` gate to admit memory HTML might be a safe small
  change. It is not, and the reason is sharper than "memories are HTML
  artifacts": `parse_wikilinks` (comrak's CommonMark block parser) finds
  **zero** wikilinks inside ANY `<p>...</p>`-wrapped content — CommonMark
  treats `<p>` (like `<html>`/`<body>`) as an HTML-block-starting tag, so its
  content is captured verbatim as an opaque `NodeValue::HtmlBlock` and never
  walked as inline markdown text, where the wikilink extension's inline scan
  actually runs. Only genuinely tag-free plain text triggers it. Proven by
  `links::tests::wikilinks_are_invisible_inside_any_p_wrapped_html_only_bare_
  text_works`, which round-trips a full memory HTML document, a bare `<p>`
  fragment, and multiple blank-line-separated `<p>` blocks (all `[]`) against
  tag-free plain text (finds both links). `crate::memory::text_to_body_html`
  wraps EVERY memory body in `<p>…</p>` unconditionally — this isn't an edge
  case the gate could special-case around, it's the universal shape of a
  memory's stored body. Widening the gate alone would ship a feature that
  silently does nothing. A real fix would need a memory-specific HTML→plain-
  text inverse of `text_to_body_html` run before the parse — which has no
  general inverse for a memory body that ISN'T `text_to_body_html`'s own
  output (`kb remember --source fetched-web`, SPA-authored bodies, anything
  with real markup) and would stand up a THIRD parsing/sanitization pipeline
  (alongside the Rust/comrak ↔ SPA/hast pair this invariant already keeps in
  lock-step) whose entity-unescaping and tag-stripping edge cases would have
  to independently agree with what the corpus actually renders. That is a
  rework of the note-only assumption, not a safe widening — still declined
  until there's an actual design for that inverse-extraction step.
- **CT-F3 (v0.38) — unlinked mentions are a DERIVED queue, never a hook.**
  "The graph you wrote is half the graph you meant": `kb_core::mentions`
  finds docs whose PROSE names another artifact's exact title or unique
  basename with no `kind="link"` edge to show for it, and
  `GET /api/kb/{kb}/links/suggest` reports them **computed per request,
  persisted nowhere** (the memory dupes/triage posture; the same
  never-cache-a-claim rule as invariant #2's trust classes). Nothing runs on
  the ingest path and nothing is ever auto-linked: the only mutation is the
  explicit `POST …/links/apply` (`kb links apply`), which RE-DERIVES the
  mention against the current corpus before splicing. It is not a second
  scanner — `links::prose_text` is the SAME comrak parse `parse_wikilinks`
  uses (so code spans/fences, existing `[[…]]`, and Markdown link labels are
  skipped by construction), and `mentions::apply_wikilink` verifies its
  splice by re-running `parse_wikilinks` + `prose_text` on the candidate
  rather than translating a prose offset back to the source. Guard rails:
  self-mentions, already-edged pairs (directionally — a `dst → src`
  backlink does not suppress `src → dst`), names below
  `mentions::MIN_MENTION_LEN` (12 chars, the CT-C5 floor precedent, surfaced
  on the wire), ambiguous names (dropped exactly as the resolver's ladder
  drops them), and `memory-session` transcripts (R0, invariant #11) are all
  excluded. The authored target is always VERIFIED to resolve back to the
  destination through `ResolveIndex`, so applying can only ever write an
  edge the hook will agree with. **The memory ruling above is untouched**: a
  memory (like any HTML artifact) can be a link TARGET but never a link
  SOURCE, so its rows are reported with the honest
  `mentions::Applicability` note and `apply` refuses them with a 400, file
  untouched.

### 30. Reader chrome — one home per action; ONE side panel (v0.20 → v0.23)

Every reader-chrome feature has exactly ONE home, by altitude:

- **ContextBar** (`web/src/components/chrome/ContextBar.tsx`) owns the
  per-artifact verbs. **Since v0.50 ("One Language", OL-R1) it shows four
  actions and a More menu**: annotate (only while a review is active) ·
  add-to-list · share · **More** (`data-kb-act="more"`). The More menu holds
  anchor · copy-link · split · folio · **fullscreen** (`data-kb-act="fullscreen"`
  → `setImmersive(true)`, binds `o`) · **bare** (`data-kb-act="bare"`, binds
  `b`) · ebook (`data-kb-act="ebook"`) · **exclude from index** (`data-kb-act="exclude"`, moved out of the rail
  by OL-R2, still behind the `useConfirm` modal). Every row keeps its
  `data-kb-act` value and shows its key; hotkeys are unchanged (they bypass the
  menu). Mobile keeps `inspect` visible. Copy-link shows a 1.5 s inline
  "copied ✓" swap (`is-ok`/`is-fail`); the failure path surfaces via the F1
  toast. Every other `data-kb-act` value is unchanged. **Mark as read / unread**
  (`data-kb-act="mark-read"`, `x`) has its one home in the Reading part of the panel's About tab, not
  in the ContextBar: it changes the state the line shows. `useReadMark` owns the
  state and the key, for the focused pane. The frame forwards nine bare keys
  (`FWD_KEYS` in `runtime_js`, `FORWARDED_KEYS` in `lib/artifactKeys.ts`, pinned
  equal).
- **The panel beside the document is ONE strip of six tabs** (`PreviewInspector`)
  on the frame the terminals' panel has (`ui/src/SidePanel.tsx`): four of its own
  (`data-kb-itab`: `all` = **About**, `links`, `folder`, `sessions`) and two that
  belong to the route (`data-kb-act="dock-{comments,versions}"`). The open tab
  says its name, the others are icons. The order is About, Comments, Links,
  Folder (**Work** on the record of a session), Sessions, Versions. A seventh tab
  breaks this: a new thing goes INTO one of the six.
  - **One tab, one body.** Only the open tab's body is mounted, and no tab stacks
    the others. So whatever must outlive a tab change lives in the shell or in a
    hook it calls: the contents the frame sends ONCE (`kb:toc`), the saving of
    tags and category with its error and Undo (`useMetaEdit`), the code citations
    and their drift (`useDocCode`, asked while About or Links is open). The body
    is keyed by document, so an editor, a fold or a longer list never stays open
    for the next one.
  - **One number: open comments** (`comments-badge`; private notes are never in
    it, #6). What a tab merely holds is not counted. A dot says that something
    went wrong: a save of tags on About, a drifted citation on Links.
  - Pressing the open tab does nothing; the arrows OPEN the next tab. A panel is
    left by opening another tab (`showBody` in detail.tsx, which also puts the
    pencil away when the comments go). The top bar's Code chip opens Links also over
    Comments and Versions: the shell hears `setTab`'s own event. A control that goes
    away when it is pressed hands the focus on.
  - **`panelMode`** ("inspect"|"comments"|"versions", detail.tsx) says whether the
    route's part is open; its panel comes in as `panelSlot` and fills the body,
    with its own scroller. The other four are `useInspectorTab`'s, kept in
    localStorage and opened again at the next document (a documented #23
    carve-out; the stored names of tabs that are gone still open the tab that has
    their content). Hooks stay unconditional above every return.
  - At most one main button in a tab. A list shows five rows and the rest on
    demand; "none" is said only once the answer is there, a failure says so and
    can be asked again.
  - **Shrunk** (`data-kb-act="dock-toggle"`) it is `PanelMini`: the same six tabs
    without a body, and an icon opens the panel on its tab. The control that
    takes the place of the pressed one gets the focus.
  - A jump goes through the address (`?sec=`, or the third field of `?pane2=`).
    The section that is there already is asked for again by a counter
    (`onJumpAgain`), never by a message to the frame from here.
  - **e2e drives panels through `dock-comments`** at 1280×720 (never a mobile
    ContextBar toggle).
  - The dock column is `360px` until the reader drags its edge (`DockGrip`,
    `lib/dockWidth.ts`: 300 to 640 px, never over half the window, kept as
    `kb:dock-width`), the same for every tab, so nothing moves when another one
    is opened. In a window up to 1100 px wide it starts
    shrunk (`useInspectorCollapsed` keeps that choice under
    `kb:inspector-collapsed.detail.narrow`); whatever asks for a panel (an anchor,
    a marker, `?panel=`, View changes, the pencil) opens it (`raisePanel`).
- **v0.22 — metadata is navigation; three explicit viewing modes.** The reader
  became a faceted-discovery surface (see also the gallery deep-link grammar in
  #35):
  - **Clickable-metadata passport** (the line under the title in About; the id,
    the dates and the counts are in its Details): folder
    renders as a per-segment breadcrumb of gallery `<Link>`s (shared
    `FolderCrumbLinks`, root → "(root)"), category + mtime + each tag deep-link
    via `galleryUrl()`, the id copies to clipboard. `TagPill` gained an optional `to` (renders a `<Link>` when set).
  - **Each facet leads to the gallery from the one place it is shown**: folder,
    category and mtime in the Passport, each tag from its chip. Tag and category
    counts come from `useFacetCounts(kb)`: ONE cached fetch each of /tags +
    /facets + /folders, intersected client-side (never per-facet count queries).
  - **Links tab is a directed graph**: Outlinks → (`src===self`) + ← Backlinks
    (`dst===self`), both from the corpus-local edge graph (#29). The dead
    `doc.backlinks/outlinks` Metrics rows (null on the single-doc GET) are gone.
  - **Related memories are re-anchored** to the artifact (recall `q` = title +
    summary), in the Links tab, via the
    `useRelatedMemories(kb, query?)` TanStack hook (under the `['memories']`
    SSE-invalidated prefix). `useVersions`/`useFacetCounts` are likewise TanStack
    queries refreshed by the `docsGate` (now also invalidates
    `['versions'|'facets'|'folders']`).
  - **Three viewing modes** — embedded (default) · immersive (`o`, now URL-
    derived `?view=immersive` so it is SHAREABLE; the iframe key is id-based so
    `?view` never reloads it) · **bare** (`b` / the ContextBar bare button):
    opens the artifact's own `<id>.artifacts.<suffix>` origin in a new tab with
    `rel="noopener noreferrer"` — `noreferrer` makes the daemon's referrer-gated
    bounce (`routes/artifact.rs`) skip so it renders chrome-free. The bare URL
    MUST be the artifact origin, NOT `/a/{kb}/{rel}` (SPA shell, #34) nor
    `/api/kb/{kb}/artifact/{id}` (`CSP: sandbox` neuters scripts). Zero server
    change.
- **v0.23 — mobile is ONE button, ONE sheet.** At ≤860px the ContextBar drops
  its standalone `comments`/`versions` `--mobile` toggles; the SOLE mobile entry
  is the surviving `data-kb-act="inspect"` button — kept by name (no e2e/rename
  ripple), badged with the open-comment count (`.kb-ctxbar__cnt`) and carrying
  `aria-expanded` / `aria-controls="kb-reader-sheet"` / `aria-haspopup="dialog"`.
  It flips `inspectorOpen`, **re-scoped** from "inspector-mode sheet gate" to
  "the mobile sheet is open in ANY panelMode".
  - **The sheet IS `.kb-pinsp`** promoted to `position:fixed; inset:auto 0 0 0`
    in EVERY panelMode, so all six tabs ride inside it and Comments and Versions
    fill its body like on a computer. It is half the window high; with the
    keyboard up the comments get more, so that Send stays in view.
  - **`panelMode` is orthogonal to `inspectorOpen`:** opening
    another tab keeps the sheet open; the
    AnnotatorBridge `onComposeAnchor` / `onFocusComment` callbacks call
    `setInspectorOpen(true)` so an in-artifact tap surfaces the sheet on comments.
  - **Slide-in** mirrors `.kb-drawer`: mounted-and-translated
    (`translateY(100%)`→`translateY(0)` + `visibility` on the
    `.detail--inspector-open` gate, `.24s var(--ease)`, `prefers-reduced-motion`
    honored). The gate class MUST be applied in BOTH render paths (`detailClass`
    AND the native-note inline className) on all three `detail--with-*` branches —
    a missed edit silently leaves notes without the sheet.
  - **Z-order fix:** a tap-to-dismiss `.kb-pinsp-scrim` (mirrors
    `.kb-drawer-scrim`) sits at `--z-scrim` UNDER the sheet at `--z-drawer` and
    OVER the immersive FAB at `--z-float` — the pre-v0.23 sheet sat at
    `--z-popover-hi` (30), BELOW the FAB (35). The FAB is also hidden while
    `.detail--inspector-open`.
  - **Dismiss** = the handle at its top (`PanelHandle`, a 44 px button named
    "Close the panel") + scrim tap + Esc (guarded
    against typing, disjoint from the immersive Esc effect) + the platform
    close request (CloseWatcher via `ui/src/useCloseRequest.ts`; Android Back on
    Chrome 126+; never a history entry; a focused artifact iframe is blurred so
    the request reaches the reader) (AH4). `role=dialog` /
    `aria-modal` / `id="kb-reader-sheet"` are gated to mobile via the new
    `asSheet` prop so the desktop docked `<aside>` semantics + e2e are untouched.
  - A session in progress is drawn in the PAGE on a phone too (`LiveTailPanel`,
    at most 30% of the window), not in the sheet: there is no portal between the two.
  - **Deferred:** multi-detent drag/snap gestures. Desktop (>860px) is byte-for-byte unchanged
    (`.detail--inspector-open` has no desktop rule).

**v0.29 amendment — TWO panes, still ONE panel.** The reader gained a two-pane
artifact compare mode, and "one home per action" survives it by making the panel
focus-keyed rather than pane-local:

  - **ONE `.kb-pinsp` for the whole reader**, fed by the FOCUSED pane's
    kb/doc/id. ContextBar IS duplicated per pane (it is per-*artifact* chrome —
    anchor, add-to-list, copy-link, share, bare, split); the panel is NOT: a
    second one breaks this invariant.
  - **Pane location is derived PURELY from `?pane2=`** (`web/src/lib/paneUrl.ts`,
    golden-pinned, `parsePane2` is TOTAL — malformed ⇒ `null`, never partial).
    There is deliberately no "is a split open" React state to drift out of sync
    with the URL; that is what keeps back/forward and permalink-sharing honest
    (#23). `pane2` is appended LAST in `artifactHref` so every pre-existing
    golden string is byte-unchanged when it is absent.
  - **Only an ARTIFACT may occupy a pane.** No search/gallery/list pane: four
    singletons block the general case (`useScrollRestoration` keys on
    `pathname+search` and assumes the page's own scroller (#31); `useRovingCursor` owns one
    unscoped window keydown listener; `useDocumentTitle`/`lastGalleryUrl` are app
    singletons; every route sits behind a `React.lazy` boundary that exists to
    keep CodeMirror/atlas out of first paint).
  - **Per-pane visit lifecycle is load-bearing for #8/#19.** `isArtifactOrigin`
    is SUFFIX-only, so every artifact iframe passes it — with two panes, pane 2's
    `kb:scroll`/`kb:reading` beacons would be accepted by pane 1's handler and
    POSTed against the WRONG artifact. Use
    `isOriginOfArtifact(origin, id, kb, suffix)` (exact origin equality; the
    kb-qualified id is in the hostname — host-grammar v2, #7) and keep the
    visit refs inside `ArtifactPane`.
  - **Mobile never renders pane 2.** Two cross-origin iframes each wanting full
    viewport height do not degrade by stacking; ≤860px is simply "single pane,
    ignore `?pane2`", leaving the v0.23 one-button-one-sheet contract intact.
  - **Pane chords are doc-only in the registry.** The `w`-prefix family
    (`w v`/`w q`/`w h`/`w l`/`w o`) is registered for the cheat sheet but
    EXECUTED by an independent handler in `detail.tsx`: at `scope: "global"`,
    `useRovingCursor`'s sibling window listener would also see the `h`/`l` and
    move the gallery cursor (`preventDefault()` does not stop a sibling
    listener). `Ctrl-w` is unavailable regardless — `HotkeyRoot` returns early on
    any modifier and Cmd/Ctrl-W is the browser's close-tab.
  - **Registers SUBSUME marks**, they do not sit beside them: shipping both would
    make `m <letter>` and `" <letter>` two homes for "remember this place" —
    exactly the failure this invariant exists to prevent. One tagged `Ref` union
    store (`web/src/lib/registers.ts`), marks are the artifact-position kind, old
    entries migrate forward on read. Browser-local, never crosses the network ⇒
    **recorded CLI-parity exemption**.
  - *Linkflow amendment (2026-08-07):* the reading-flow return chip
    (`data-kb-act="flow-back"` + its stack popover, `u` keybind) is ContextBar
    chrome on the PRIMARY pane only — NOT a tab of the panel and never on the compare pane. ONE `PeekCard` component
    serves BOTH peek triggers (the pre-existing Alt-hover on SPA-native `/a/`
    links via `HotkeyRoot`, and the in-artifact hover relay via
    `ArtifactPane`) — two triggers, one home. The flow stack is per-tab
    sessionStorage (like the scroll-restoration tier, not the registers tier)
    and browser-local ⇒ same **recorded CLI-parity exemption** as registers.

*SIBL1 (v0.50):* the shared Spine gained an optional `crossing` slot (not hidden at <=860px) that kb-code's TopBar fills with a Cited-by chip reusing the rail strip's `useDocRefs` query; it is chrome beside the one side panel, not a second home for an action, and adds no key binding. *READ2 (v0.50):* reading mode - ContextBar More-menu row (first) + bare `r`, per-pane, per-kb local-pref default, live `kb:read` toggle (server-owned /_kb/reading.css, enums-only payload); orthogonal to `?view=`; never rewrites artifact text or body nodes; an artifact's own `prefers-color-scheme` follows the OS, not the SPA theme (e2e-pinned spike), so only the reading sheet follows the theme. *PH2 (2026-12, phone contract):* on a phone the frame is the Spine, a tab bar of at most five slots and ONE sheet for reader tools and navigation; every touch target is `var(--touch-min)` (44 px), and phone rules live in `web/src/styles/phone/*` as `:root:root` overrides of the base rules, which are deleted only in a sweep once nothing renders them. The ContextBar's phone visible set is back, title, full screen, comments, tools and More, with every other `data-kb-act` value inside More. *KIT (2026-12, one side panel):* the frame of a panel beside a page is ONE shared part, `ui/src/SidePanel.tsx` (tabs, one body in one scroller, the closed strip, a phone sheet's handle row, sections, rows, folds). It only draws: no fetch, timer, stream or storage in it (#23, #24); which tab is open, what is stored and where the focus goes is the page's. The number on a tab is what waits for the reader, never how many things there are. The terminal page is its first user; a page keeps its own class beside the panel's only for place, size and what is its own.

*LIBFIRST (2026-12):* the ContextBar names the document by its TITLE on every width (the file name is the tooltip). The neighbours of the folder have one visible home, the first rows of More (`data-kb-act="next"` / `"prev"`, with "N of M"), and are the walk the keys `]` / `[` make; there is no counter and no arrow in the bar. On `/` the capture sheet has its one home in the page (**Add**, `data-kb-act="capture"`), so the Spine draws neither its capture button nor, on a computer, its search launcher there; every other page keeps them. The Library's filters have one home behind its Filter button: no filter rail beside the page, none in the NavSheet.

### 31. Scroll restoration keys on the full URL; the in-app back must replay it (X1)

`useScrollRestoration(key)` (`web/src/hooks/useScrollRestoration.ts`) persists
the scroll offset of the page. The page scrolls in the shell's `#main > .view`
(`web/src/lib/pageScroller.ts`), never in the window: the shell is one viewport
tall and clips, so `window.scrollY` stays 0 and the window fires no scroll
event. The Library's virtual lists read the same element
(`usePageVirtualizer`); search is a plain list. The offset is kept in
sessionStorage keyed on `location.pathname + location.search`. Load-bearing:

- **The key is the FULL filtered URL** (every view/filter/query keeps its own
  slot), so the reader's back arrow MUST return to the *originating* URL — not a
  bare `/?kb=` — or the key misses and the scroll is silently lost. The gallery
  records its URL+kb, and the search page its URL+kb with the documents it shows,
  in `web/src/lib/lastGalleryUrl.ts` (`returnTarget`). The ContextBar's back arrow
  replays the search when that was the last view and it holds this document ("Back
  to search results"), else the gallery's when it is for this artifact's kb, else
  the bare grid ("Back to Library"). A conversation is opened from more than one page
  with results (search, Worklog, Terminals), so the link names its page in the router
  state (`from`, and `entry` where the page keeps its answer by history entry:
  `web/src/lib/foundPlace.ts`); that comes first, and `setLastResult` keeps it while the
  reader rewrites its own address. The words searched, the line and a helper's name are
  content: tab memory only, never in the state, the address or a storage (TALKPLACE).
- **Restore is a bounded per-frame retry** (≤`MAX_RESTORE_FRAMES`) that waits
  until the virtualizer has laid out enough height to reach the target, then
  `scrollTo` once — self-terminating, never a standing loop. The
  passive `scroll` listener wakes only while scrolling.
- **The `dirty` guard is load-bearing:** persist only after a real (or restored)
  scroll, so a fast navigate-away before the restore lands never clobbers the
  saved slot with 0.
- `history.scrollRestoration = "manual"` (set in `main.tsx`) makes the hook the
  single source of truth so the native restore doesn't race its rAF.

**LIBFIRST amendment (2026-12): nothing arrives late above the restored rows.** The Library's Continue reading box is a
read of its own. The browser keeps how many rows it drew last (`kb:library:continue`) and leaves that room while the answer is on
its way; without a remembered number the documents wait for the answer, at most 1.5 s; an answer that comes
later is kept for the next visit and not drawn. So a restored offset shows the rows it was
saved on.

**W3.D/S2 amendment (sessions-rethink, 2026-07-29) — the `ephemeralParams`
carve-out.** `useScrollRestoration(key, ephemeralParams?)` gained an optional
second argument: a list of query-param NAMES stripped from the STORAGE key
only (`normalizeScrollKey`, pure + unit-pinned in
`useScrollRestoration.test.ts`) — the URL itself is untouched, and the stored
offset still restores to whatever the live URL shows. This is NOT a general
"ignore some params" escape hatch: the key still derives PURELY from the URL
(no new component state to drift), it just canonicalises params that toggle
**ephemeral UI on top of a stable scrollable view** rather than genuinely
re-scoping the content. The motivating case was a sheet over the old
sessions list whose visibility was a query param: each row tap would have
fragmented the list's ONE scroll position into a new sessionStorage slot. That list
is gone (2026-12-30: `/sessions` is the Worklog, a row opens the session's page) and
no route declares an ephemeral param now. The parameter defaults to `[]`, which
`normalizeScrollKey` short-circuits to a byte-identical return, so this is a
strict superset of the pre-amendment contract. A future ephemeral param
(e.g. a sheet-open flag with no URL correlate) would extend the SAME
declared list, never grow a second mechanism.

**A page that scrolls an element of its own** (the desktop `/review-notes`)
passes it as the third argument, `{ ref, ready }`: the same
full-URL key and the same `dirty` guard, its own `kb:scroll-in:` prefix. The two
offsets never share a slot, because on a phone the same URL scrolls the page
and in a wide window it scrolls the element. `ready` = the rows are drawn; before
that the element is too short to be put back.

**A list that loads page by page with rows of unequal height** (`/memory`) keeps
a row, not an offset: `useListPlace` (`web/src/hooks/useListPlace.ts`), the same
full-URL key and `dirty` guard under `kb:row-at:`. Only drawn rows have a
measured height, so after a return the same offset is another row. It stores how
many rows were loaded and loads that many again, never more. It replaces
`useScrollRestoration` on that page: the two must not run on one scroller.

### 32. Resilience: one promise-based confirm host, one toast surface, route ErrorBoundary (v0.20)

- **`useConfirm()` is the only destructive-prompt path**
  (`web/src/components/ConfirmProvider.tsx`): a single `<ConfirmModal>` host
  mounted at the app root (never unmounts), driven by a promise resolver in a
  ref, so a call site stays a one-line `if (!(await confirm(...))) return;`.
  `ConfirmModal.expectedToken` is optional — omit for a plain yes/no, keep it
  for the type-the-token path (Admin DRAIN/forget). NEVER reintroduce
  `window.confirm` (comment-thread delete shipped unguarded once). The dialog is
  `dialog.confirm`; e2e clicks `.confirm__go` instead of accepting a native
  dialog.
- **One toast surface** (`web/src/lib/toast.ts` + `<Toasts>`): a user-action
  `.catch` must `toast.err`, never swallow silently (a stale-ETag 409 that
  looked successful was the bug). Background prefetches stay silent.
- **Route ErrorBoundary** (`web/src/components/ErrorBoundary.tsx`) wraps the lazy
  routes with **`resetKey={loc.pathname}` cleared in `componentDidUpdate` — NOT
  `key={pathname}`** (a `key` remounts Detail on every nav, resetting panel
  state + breaking 2 e2e).
- **BPH-A1 amendment (2026-12): the page is never blank — five layers.** React 19
  unmounts the whole root on an error no boundary catches (2026-12-22: a terminal
  row with null facts threw in `NotifyHost`, mounted outside any boundary). So:
  (a) a CLASSIC inline boot guard in `web/index.html` (no module, no imports; it
  also runs when the bundle fails to load or throws while evaluating) shows the
  static `#kb-crash` card (a sibling of `#root`, filled via `textContent` only) on
  a pre-mount window error, unhandled rejection, failed script load, or after 10 s
  with an empty `#root` ("still loading" wording); `main.tsx` stands it down with
  `window.__kbBooted()` after the first commit. (b) A shell `ErrorBoundary`
  around EVERYTHING, providers included, whose fallback `ShellCrashCard` is
  self-contained (no router, no query client, inline styles with literal colours,
  plain buttons: Reload, Reload in safe mode, Reset local settings, Copy details,
  plus the build sha). (c) `createRoot`'s `onUncaughtError` / `onCaughtError` /
  `onRecoverableError` (`lib/rootErrors.ts`; setting them replaces React's default
  logging, so the sink logs) — an uncaught error shows the static card from (a).
  (d) Every app-wide region in `app.tsx` sits in a labeled `HostBoundary`
  (Header, banners, tab bar, hotkeys, Cmdk, CaptureSheet, nav sheet, nav panel,
  Toasts, NotifyHost): visible chrome gets a plain-link fallback
  (`components/degraded.tsx`), invisible hosts `null`; each caught failure joins
  `lib/degradedHosts.ts`, whose lines are appended to the `warnings` list that
  `app.tsx` already passes to the Header status popover, the phone tab bar's More
  mark and the NavSheet status row (the phone has no floating pill), plus one toast
  per label. `HostBoundary` resets on navigation via `resetKey`, never a `key`.
  `app.boundaries.test.ts` parses `app.tsx` and fails when a host is mounted
  outside a boundary. (e) `lib/errorSink.ts` is the one seam every layer reports
  through (bounded in-memory ring + console; a network beacon attaches behind
  `addErrorSink`, never a second reporting path).
  **Safe mode** (`lib/safeMode.ts`, `?safe=1|0` or localStorage `kb:safe`, seeded
  in `main.tsx` before the router like PHIN3's direct seed): skips NotifyHost, the
  terminal attention poll, NewBuildNotice and the cross-daemon sibling chip, forces
  the direct SSE host (still ONE stream per daemon, #24), and shows a persistent
  strip with an Exit button. Two root crashes within 60 s (a `sessionStorage` log)
  turn it on automatically, because an installed phone app has no address bar: every
  recovery is an in-page button. "Reset local settings" removes every `kb:`/`kb.`/
  `kb-` localStorage key except the `kb:lid:` event cursors. `loadPrefs` validates
  field by field (`sanitizePrefs`): a corrupt persisted value degrades to the default
  and can never outlive a server fix. The guard script and `safeMode.ts` duplicate
  the flag/reset logic on purpose (the guard cannot import); `bootGuard.test.ts`
  evaluates the real script from `index.html`.

### 33. kb-select: scope-aware pill + per-tab live URL + cold-seed lastKb (K1)

The active kb is a pure function of the tab's URL (`useExplicitKb`/`useActiveKb`
in `useActiveKb.ts`, both off the shared `["kbs"]` query), so two tabs on
different corpora are already independent — **per-tab live selection is the URL
and is never written to shared storage** (that would make them fight).
Load-bearing:

- The Header pill is honest: scoped (explicit path / `?kb=`) shows the kb;
  unscoped section views show the fallback **dimmed + "click to pin"**
  (`kb-ws--unscoped`), with the `.kb-ws-name` text byte-identical (e2e asserts
  it by value).
- **The fallback is the first DOCUMENT corpus** (`defaultKb` in
  `web/src/lib/corpora.ts`), not `kbs[0]`: for the person a corpus is a place
  of documents, and memories and sessions have their own pages. The server
  states what a corpus holds (`kind` on `/api/kbs`, `KbConfig::corpus_kind`,
  display only); the web reads it through `kindOf`, and `documentCorpora` is
  the one list (all rows when none are documents). An explicit memory or
  sessions corpus in the URL is still honoured.
- **A door built on a memory or sessions page may point at the last document
  corpus** (`useNavKb`: this tab's last gallery, then `lastKb`, both checked
  against `documentCorpora`; the default corpus adds no `?kb=`, so a bare
  `/sessions` stays bare). That only builds an explicit link. It never
  selects: the active kb stays a pure function of the URL. The Memory door
  carries no kb, because `/memory?kb=X` means "memories visible to X".
- **On Memory and the Worklog pages the pill names no corpus** (`outsideDocuments`:
  it says "Corpora"), because none is in force there; a pick goes to
  `/?kb=NAME`. The menu (`CorpusPicker`, one list for the computer and the
  phone) and the Ctrl+K rows list corpora of documents; a memory or sessions
  corpus is found by typing its name and opens its own page. Every pick goes
  through `useSwitchCorpus` and only writes the URL.
- **`lastKb` (in the `prefs.ts` blob) is read ONCE on a cold bare-"/" entry**
  (ref-guarded, validated against the live document corpora — ghost-kb guard
  #13, skipped when it is the default) and `navigate(replace)`d to; an address
  with a query string is not bare. It is written on every EXPLICIT choice (the
  corpus is in the address and holds documents), never for the fallback: the
  writing effect runs before the reading one and would replace what it is about
  to read (`useRememberedCorpus`). `recentKbs` (at most five) is written with it
  and only offers rows in the menu, it never selects. Both are deliberately
  **OUT of the `patchSettings` allow-list**
  (browser-local nav preference, not daemon UI state) — no new query/SSE (#23),
  no BroadcastChannel (#24). `search.tsx` uses the shared `useKbs()` (not a
  private `fetchKbs`) so its default matches the pill's.
- **The project the person came from is only offered** (`lib/projectHere.ts`, 2026-12-30):
  module memory of the tab, written by `ProjectHereKeeper` alone from the terminal,
  session or board in the address. It puts rows first in the menu and in the lists where
  one saves. It never selects the active kb, and it is not stored.
- **What a window of the terminals is about follows the same rule** (`terminal/hub/scopeHere.ts`,
  2026-12-31): everything, one project (`?project=`) or one named group (`?group=`, which wins).
  What a page SHOWS comes from its address alone (`useScope`); the value the tab remembers
  (`sessionStorage` `kb.term.scope`, one writer: `App`, with each address it draws) only BUILDS
  links, so `buildHubUrl` keeps the choice and no caller can forget it. `scopeLinks.test.ts`
  refuses a link to the terminals written by hand. `scopeRows` is the ONE filter for the
  column, the keys, Alt+J and the page; what is not inside is elsewhere, never by a second rule.
  The last terminal per choice has a copy in `localStorage`: a hint for a tab that has none, never
  what an open tab shows. `/w/p/<project>` and `/w/g/<id>` are ways in that redirect, not a
  second grammar. With a page behind them (`/w/g/<id>/terminals`) the window is an app of its own
  (`windowApp.ts`): that path is the router's `basename` for the life of the page, so code that reads
  `location.pathname` itself takes `routePath()`, and an address that names no choice is about
  `appScope()`. The button that changes the choice (`ScopeChoice`) only goes to another address.
- **Connection-loss surfacing (E1)** — `DaemonDownBanner` (also subscribe-only on
  `useDaemonStatus`, never a new connection #24) shows a slim banner when the SSE
  link drops. Gate it on a **per-daemon** connected signal
  (`daemons.some(d => d.phase !== "disconnected")`), NOT the aggregate `phase`:
  aggregate `idle` means BOTH "connected & quiet" and "never connected yet", so
  gating on it flashes the banner on first load.

### 34. Permalink shells carry server-injected, escaped OpenGraph meta (OG1)

A `/a/{kb}/{source_rel}` permalink is a byte-for-byte static SPA shell, so client
`useDocumentTitle` is invisible to crawlers/unfurlers. `serve_artifact_shell`
(`crates/kb-server/src/routes/spa.rs`) looks the doc up at request time
(`get_by_source_path`) and splices **HTML-attribute-escaped** `<meta
name=description>` + `og:title`/`og:description`/`og:type` immediately before
`</head>`. Load-bearing: **best-effort** (no dist / unknown kb / not-found →
plain shell, never a failure); description prefers the authored `kb-summary`
else the body excerpt; the splice only touches the parent `<head>` (the
kb-prompt `<template>` #5 is never in the shell); source-rel is used verbatim
(URL-safe paths — an escaped path just misses the lookup). The XSS-critical
splice/escape is pure-function unit-pinned in `spa.rs` tests. **Slow is a miss
too (v0.45 N12):** the permalink's storage reads (the single
`get_by_source_path`, then the moves chain on a miss) are ONE future bounded by
`SHELL_LOOKUP_DEADLINE` (750 ms); the storage actor handles a lookup only between
two writes, so without it a
busy kb (bulk reindex, ingest) left the navigation with no response at all. On
timeout the plain shell is served and a `warn` is logged. Trade-off: a MOVED
artifact whose lookup times out gets the plain shell at the OLD url instead of
the 301, and the SPA does not recover it client-side (`docs/by-path` does not
follow the moves log, so that tab shows not-found); re-requesting the URL once
the actor is idle yields the 301. A 503 for every permalink during a busy spell
was rejected as worse for the common (live artifact) case. Pinned by
`wedged_lookup_degrades_to_plain_shell_within_deadline` and
`prompt_lookup_is_passed_through` (the deadline helper, driven by a never-ready
future — the actor's wedge message is `#[cfg(test)]` inside kb-core and not
reachable from kb-server), with `spa_permalink_injects_og_meta_for_real_artifact`
and `relocate_redirects_spa_lookup_and_docs` keeping the idle-actor OG + 301
paths green.

### 35. Reader→gallery deep-links go through ONE builder; the gallery filter grammar is SPA↔wire↔server lock-step (v0.22)

Every clickable metadata atom in the reader (tag pill · category · folder
breadcrumb segment · mtime pivot) builds its URL
through the single `galleryUrl(kb, {tags, category, folder, from, to, sort, dir})`
helper (`web/src/lib/galleryUrl.ts`, golden-test-pinned) — never ad-hoc string
concatenation — so the gallery's URL grammar has one source of truth and can't
drift. The gallery (route `/`) reads each param and the filter is enforced at
THREE layers that must stay in lock-step (like the `?q=` DSL, #14-adjacent):
the SPA reads `?category`/`?from`/`?to` (`gallery.tsx`) + mirrors them in the
defense-in-depth client filter; `fetchDocsPage` serialises them
(`api/client.ts` `DocsQueryParams`); and the server applies them in
`kb_core::docs_query::matches` — `category` is an exact positive `kb-category`
gate and `from`/`to` are an absolute **`mtime_unix`** window (NOT the
`indexed_at`-or-`mtime` recency `since` uses), both applied ACROSS every OR
branch (route-injected, no DSL atom), unit-pinned in `docs_query.rs`. These
filters are PER-KB (every reader deep-link carries `?kb=`); a fleet variant
would be NEW work under #28. The category facet that makes a deep-link
refinable comes from `GET /api/kb/{kb}/facets` (the Library's Category
filter + the reader's category count both read it). **W1.A** extends the same
builder/wire grammar with a fourth flat param, `?read=` (csv over
`never-opened|unread|in_progress|read`) — unlike `category`/`from`/`to` it is
enforced as a route-side set-membership filter in `routes/docs.rs::list` over
the per-kb reading rollup rather than inside `docs_query::matches` (the
read-state signal isn't on `DocSummary`), applied after the `docs_query` pass
and before sort + paginate, and joined onto the visible PAGE (never the
corpus, never the `GalleryCache` memo — invariant #15) via
`reading_rollup_for_ids` on the `default` projection only.

**W2.3a — the `ids=` atom.** `galleryUrl(kb, {ids})` serialises an explicit
artifact-id set, enforced by `docs_query::matches` across every OR branch like
the others. It is a HARD filter (non-members disappear), capped at
`MAX_IDS_FILTER = 500` **both** client-side (`AtlasView`) and server-side
(`routes/docs.rs`, which 400s on overflow rather than silently truncating).

**v0.33 Y1/X1 — the `folder_exact=1` flag.** `galleryUrl(kb, {folder,
folderExact})` serialises `folder_exact=1` only when the flag is on AND
`folder` is set (existing goldens stay byte-identical); `fetchDocsPage`
mirrors it; the server dispatches `docs_query::folder_matches_exact`
(pure equality) instead of the descendant-inclusive prefix match, gated by
`DocsQuery.folder_exact` across every OR branch. The gallery's
defense-in-depth client filter applies the SAME exact-vs-prefix split — a
fourth lock-step point unit-pinned on both sides. Absent flag =
descendant-inclusive, byte-identical to pre-v0.33.

**v0.29 amendment — the pivot atom is the ONLY new grammar, deliberately.**
Wave 3 added three surfaces that each wanted their own time/selection filter,
and all three were routed through what already exists rather than growing the
lock-step:

  - **The reflection canvas brush** (four synchronized UTC-day tracks) resolves
    SERVER-side to per-lane artifact-id sets and pivots through the existing
    `?ids=` atom. The obvious-looking design —
    `comment_from`/`comment_to`/`session_from`/`session_to` on `/docs` **and**
    `/search` — is **8 params × 2 surfaces**, each one a four-file lock-step with
    goldens on each. The gallery grammar therefore gains **ZERO** atoms here.
    Degradation is explicit, never silent: a creation-only brush over the 500-id
    cap falls back to `galleryUrl(kb, {from, to})` (the mtime window already
    exists); a mixed brush disables the pivot and says why, driven by the
    server's per-lane `truncated` flags.
  - **Atlas lasso/selection and map-home** pivot through the same `?ids=` atom.
  - **Atlas search-dimming is NOT a filter at all** — the dim set is ephemeral
    component state, never a URL atom, because dimming and filtering are
    different operations: `ids=` removes rows, dimming must leave them in place.
    Do not "unify" them.

Corollary for future work: a new *view* over existing rows (a brush, a lasso, a
selection) is a client concern that ends in `ids=`; only a genuinely new
*predicate over the corpus* earns an atom, and earning one means touching
`galleryUrl.ts` + `fetchDocsPage` + `docs_query::matches` + `routes/docs.rs`
together, with goldens.

**OL TIME1/TIME2 (v0.50).** `at` is NOT an atom of this grammar — `/docs` ignores it (pinned by `docs_ignores_at_param_byte_identical`); `?at=` is reader view state (the artifact's own body as it stood), and the batch per-artifact memento read rides the separate route `GET …/docs/as-of?at=&ids=` (ids capped at 100, 400 over the cap, never truncation).

*IDEA2 (OL):* `read=` on `/docs` gains `changed` (web-opened AND `mtime_unix` newer than the newest web open) — Library only; `/search`'s `read=` drops it as unknown.

*LIBFIRST:* the opening page of the Library is not in the grammar. `/` with no atom of it draws the boxes per folder (`web/src/lib/docGroups.ts`, over the rows of the ordinary list), and each box links with `folder` (plus `folder_exact` when its subfolders have boxes of their own). `?view=` gained no value: the List is the absence of one, and `grid`, `list`, `atlas`, `history`, `press` and `canvas` mean what they meant. A filter an address can carry MUST have its words in `library/ActiveFilters`, because the filters themselves are out of sight.

## Where to find things

| Need | Where |
|---|---|
| HTTP route handler | `crates/kb-server/src/routes/` |
| Middleware (auth, rate, scrub, origin) | `crates/kb-server/src/middleware.rs` |
| Router stack order | `crates/kb-server/src/router.rs` |
| Daemon state (KbHandles, KbContext) | `crates/kb-server/src/state.rs` |
| Storage actor + handle | `crates/kb-core/src/storage/actor.rs` (lance reads run on tasks, `start_read`; writes wait for them, `drain_reads`; sqlite reads are answered while documents are stored, `store_docs`) |
| Gallery row-set memo + index-generation counter | `crates/kb-core/src/storage/actor.rs` (`index_generation`/`bump_generation`) + `crates/kb-server/src/state.rs` (`GalleryMemo`/`GalleryCache` + `KbContext.gallery_cache`) + `crates/kb-server/src/routes/docs.rs` (`gallery_snapshot`); `kb_core::docs_query::{matches,cmp_rows}` (see invariant #15) |
| `/facets` aggregate memo (SC3) | `crates/kb-server/src/state.rs` (`FacetsCache` + `KbContext.facets_cache`) + `crates/kb-server/src/routes/facets.rs` (`facets_snapshot`, rebuilds via `routes::docs::gallery_snapshot` so both memos share one `list_docs` scan) — same generation-keyed discipline as the gallery memo (invariant #15) |
| Lance schema + queries | `crates/kb-core/src/storage/lance.rs` |
| sqlite migrations + edges | `crates/kb-core/src/storage/sqlite.rs` + `crates/kb-core/migrations/` |
| HTML parser + extract_links | `crates/kb-core/src/parser.rs` |
| Atlas (UMAP + PCA + k-means) | `crates/kb-core/src/atlas.rs` |
| kb-comments/1 + fuzzy resolver + export | `crates/kb-core/src/review.rs` |
| Fine-grained comment HTTP handlers (add/reply/resolve/edit/delete + resolve-all, under `review_lock`) | `crates/kb-server/src/routes/comments.rs` |
| Review GET + export route | `crates/kb-server/src/routes/review.rs` (`get`, `post_export`) |
| Comment attachments — sniff/sanitize/manifest/GC/ref-rewrite (kb-core) | `crates/kb-core/src/attachments.rs` (`sniff_allowed`, `sanitize_filename`, `is_inline_image`, `Manifest`/`gc_plan`, `rewrite_attachment_refs`) + `Attachment` + mutations on `crates/kb-core/src/review.rs` + `paths.rs` (`kb_attachment_{dir,blob,manifest}`) + `[server.attachments]` in `config.rs` + `markdown::render_comment_fragment` (see invariant #18) |
| Attachment HTTP routes (stage/serve/adopt/detach) | `crates/kb-server/src/routes/attachments.rs` (`stage`/`serve`/`upload_to_comment`/`upload_to_reply`/`detach_*`); `attachment_ids` adoption + delete-GC in `routes/comments.rs`; `attachment_routes` sub-router (review limiter + the sole `DefaultBodyLimit`) in `router.rs` |
| Attachment CLI verbs | `crates/kb-cli/src/commands/comments.rs` (`upload`/`attach` + `--attach` on `add`/`reply` + `export --out-dir` bundle) |
| Attachment SPA (inline embeds + strip + composer upload + lightbox) | `web/src/components/{CommentBody,AttachmentStrip,ComposerAttachBar,AttachmentLightbox}.tsx` + `web/src/hooks/useComposerAttachments.ts` + `web/src/lib/attachmentUrl.ts` + `web/src/styles/attachments.css`; wired in `CommentsPanel`/`CommentModal`/`useReview`/`api/client.ts` |
| Static-share comment publishing (opt-in) | `crates/kb-core/src/share/mod.rs` (`inject_comments`/`render_comments_section`; `ShareOpts.include_comments`/`review_dir`/`attachments_root`) + `routes/share.rs` + `kb share --with-comments` + SPA `ShareModal` |
| Indexer pipeline + anchor lifecycle | `crates/kb-core/src/indexer.rs` |
| Post-upsert enrichment hooks (session → memory-recall-ledger → memory-link → edge → code-refs → snapshot → list-anchor) | `crates/kb-core/src/enrich.rs` (`EnrichmentHook` + `EnrichCtx` + `default_hooks`) — ordered, best-effort; invoked by `indexer.rs::finish_indexed_doc` after the batched `upsert_docs` commit (GC-B7). See kb-core CLAUDE.md invariant #5 |
| iframe injection (probe + annotator) | `crates/kb-core/src/iframe.rs` |
| Reader links (token store, grants, gate, pages, sanitiser, CLI) | `crates/kb-core/src/reader_tokens.rs` + `crates/kb-core/src/reader_html.rs` + `crates/kb-core/src/reader_pages.rs` (cuts the sanitised body into pages) + `crates/kb-server/src/routes/reader.rs` + `routes/reader_render.rs` + `routes/reader_comments.rs` + `routes/reader_keep.rs` (copies a device keeps, forms it sends later) + `crates/kb-cli/src/commands/reader.rs` + `crates/kb-server/src/routes/boundary.rs` (the shared floor both Hosts call: `grant`, `visible`, `confine`, `snapshot`, `match_token`, `client_ip`) + `crates/kb-core/src/boundary_search.rs` |
| Guest tier (`[guest]`: pure pieces, runtime, surface, operator API, CLI) | `crates/kb-core/src/guest/{mod,text,render,acts,access,drops}.rs` + `crates/kb-core/src/boundary_search.rs` + `crates/kb-core/src/invisible.rs` + `crates/kb-core/src/reader_tokens.rs` (`GUEST` family, `kbg_`, `kb-guest-token/1`) + `crates/kb-server/src/guest_runtime.rs` + `crates/kb-server/src/routes/{guest,guest_api,guest_gate}.rs` + `middleware::guest_boundary` + `crates/kb-cli/src/commands/guest.rs` (+ `guest_live.rs`); tests `crates/kb-server/tests/guest_{boundary,surface,api}.rs`; SPA `web/src/routes/guests.tsx` |
| Config schema (kb.toml) | `crates/kb-core/src/config.rs` |
| Fleet status sweep (daemons.toml fan-out) | `crates/kb-cli/src/commands/fleet.rs` (`kb fleet status`; identity/stats/open-errors per daemon) |
| Operator SSE tail (`kb events --follow`) | `crates/kb-cli/src/commands/events.rs` (wraps the `kb push` tail loop: Last-Event-ID reconnect + backoff) + `crates/kb-cli/src/sse.rs` |
| Request counter middleware | `crates/kb-server/src/middleware.rs::count_requests` + `state::RequestMetrics`; the line for a slow request is `log_if_slow` (+ `kb_core::queue_wait`, `kb_core::process_memory::disk_reads`) |
| Built web files (from memory, `ETag`/304, `.br`/`.gz` copies) | `crates/kb-server/src/web_files.rs` + `crates/kb-server/src/precompressed.rs` + `crates/kb-server/src/routes/spa.rs` (`serve_file`, `file_response`) |
| Metrics ticker (1Hz `metrics.tick` SSE) | `crates/kb-server/src/lib.rs::spawn_metrics_ticker` |
| Event→webhook bridge | `crates/kb-server/src/lib.rs::spawn_webhook_bridge` (daemon-wide `[webhooks]` subscriber → POST; shutdown-aware + joined in `teardown_tasks`) + `kb_core::config::WebhooksSection`. Extension model in `docs/extending.md` |
| Storage actor queue depth | `crates/kb-core/src/storage/actor.rs::StorageHandle::{queue_depth, queue_capacity}` + `pub const CHANNEL_CAPACITY` |
| CLI clap surface | `crates/kb-cli/src/main.rs` |
| CLI subcommand impls | `crates/kb-cli/src/commands/<verb>.rs` |
| SSE byte-stream parser | `crates/kb-cli/src/sse.rs` |
| Comments reply verb | `crates/kb-cli/src/commands/comments.rs` (`reply`) |
| Live comment watch loop (SSE scope + diff) | `crates/kb-cli/src/commands/comments_watch.rs` |
| SPA SSE facade (registries + aggregation) | `web/src/api/sse.ts` |
| SSE connection core (worker- or tab-hosted) | `web/src/sse/core.ts` + parser `web/src/sse/stream.ts` |
| SSE SharedWorker + tab transport + wire protocol | `web/src/workers/sse.worker.ts` + `web/src/sse/transport.ts` + `web/src/sse/protocol.ts` (see invariant #24) |
| SPA review hook | `web/src/hooks/useReview.ts` |
| Markdown composer (CodeMirror 6 — comments/replies/notes) | `web/src/components/MarkdownEditor.tsx` (orchestrator: Write/Preview/Split + toolbar) + `web/src/components/{CodeMirrorInput,EditorToolbar}.tsx` + `web/src/editor/{useCodeMirror,extensions,theme,commands,slash,livePreview}.ts` + `web/src/styles/editor.css` (container queries + `.cme__mirror` seam); call-sites `CommentsPanel.tsx`/`CommentModal.tsx`/`NoteEditor.tsx`; `ComposerAttachBar.tsx` exposes `open()` for the toolbar/slash 📎; e2e `tests/e2e/spa-editor.spec.ts` + unit `web/src/editor/commands.test.ts` (see invariant #22) |
| SPA atlas view | `web/src/components/AtlasView.tsx` |
| Annotator (in-iframe) | `web/src/scripts/annotate.ts` |
| History storage methods | `crates/kb-core/src/storage/sqlite.rs` (`history_*` impl block) |
| History HTTP routes (open/scroll/search/list) | `crates/kb-server/src/routes/history.rs` |
| In-iframe scroll runtime | `crates/kb-server/src/routes/artifact.rs` (`runtime_js`) |
| SPA history client + timeline view | `web/src/api/history.ts` + `web/src/components/HistoryTimeline.tsx` |
| Path-permalink resolver (by source-relative path) | `crates/kb-server/src/routes/docs.rs` (`get_by_path`, route `docs/by-path/{*path}`) |
| SPA permalink helper (`/a/<kb>/<path>` + `?p=`) | `web/src/lib/artifactHref.ts` |
| SPA path→id resolution + iframe origin | `web/src/routes/detail.tsx` (`fetchDocByPath`, `artifactOrigin`) |
| Share engine (resolve→stage→scrub→links) + backend | `crates/kb-core/src/share/{mod,host,assets}.rs` |
| Cloudflare client (Pages Direct Upload + Access) | `crates/kb-core/src/share/cloudflare.rs` (`asset_hash`, `gate_to_include_rules`) |
| GitHub Pages client (public lane) | `crates/kb-core/src/share/github.rs` |
| Share config (`[share.*]`) + env-secret read | `crates/kb-core/src/config.rs` (`ShareSection`, `read_secret_env`) |
| Share registry (`shares_*` + V0004) | `crates/kb-core/src/storage/sqlite.rs` + `crates/kb-core/migrations/V0004__shares.sql` |
| Share HTTP routes | `crates/kb-server/src/routes/share.rs` |
| Share CLI verb | `crates/kb-cli/src/commands/share.rs` (`Cmd::Share` in `main.rs`) |
| SPA Share button + modal | `web/src/components/chrome/ContextBar.tsx` + `web/src/components/ShareModal.tsx` + `web/src/api/client.ts` (`createShare`/`listShares`/`revokeShare`) |
| Agent-memory rerank + `render_artifact` | `crates/kb-core/src/memory.rs` (pure `rerank` on rank-position×salience×decay; shared HTML builder) |
| Recall fan-out route (`GET /api/memory/recall`) | `crates/kb-server/src/routes/memory.rs` (scope resolution, embed-once-per-model, tombstone scan) |
| Paged list of every memory (`?sort=` / `?cursor=` on the same route) | `crates/kb-server/src/routes/memory/list.rs` (keyset cursor over the gallery snapshot; the scorer is the same, at rank 0) |
| Context pack (`GET /api/context`, CT-D1) | `crates/kb-server/src/routes/context.rs` (the ONE context assembler — composes `memory::recall_compose` + `sessions::recollect_compose` + `inbox::collect_open` + `code_refs_of`; pure `fit_lane`/`lane_budget`/`scent_line` budget core) + `crates/kb-cli/src/commands/context.rs` (`Cmd::Context`, pure `render_human`) + `plugins/kb-memory/hooks/kb-recall.sh` (the turn-1 SCENT branch + `tests/test-recall-scent.sh`) + `plugins/kb-memory/skills/kb-distill/SKILL.md` (Step 5 arm 1 / Step 8 visibility). **Both engines were split out of their axum handlers for this** (`recall`/`recollect` are now thin `Ok → Json` wrappers) — extend those `*_compose` fns, never fork a second copy of the fan-out |
| Memory ingest + forget routes | `crates/kb-server/src/routes/artifacts.rs` (`POST` write-only + collision-safe slug; `DELETE`) |
| Supersede tombstone scan | `crates/kb-core/src/storage/lance.rs` (`list_supersede_targets`) + `actor.rs` (`ListSupersedeTargets`) |
| Memory CLI verbs | `crates/kb-cli/src/commands/memory.rs` (`Cmd::{Remember,Recall,Forget}` in `main.rs`) |
| SPA `/memory` view | `web/src/routes/memory.tsx` + `hooks/useMemories.ts` + `hooks/useListPlace.ts` + `components/memory/` (the question on top, the groups by project, the row, the list, the windows behind "…", `?view=how`) + `components/MemoryActions.tsx` (forget) |
| Claude Code plugin marketplace | `.claude-plugin/marketplace.json` (lists `kb-memory` + `kb-research` + `kb-comments`) — each self-contained under `plugins/<name>/`. The repo is a *marketplace*, not a single root plugin. |
| Claude Code memory hooks (LLM-free) + plugin | `plugins/kb-memory/` — `hooks/` (`kb-recall`/`kb-wake`/`kb-capture`.sh + `hooks.json` + `CLAUDE.memory.md`) + `.claude-plugin/plugin.json` |
| Claude Code research/comments plugins | `plugins/kb-research/` (`kb-artifact` authoring skill + `/kb-tools` command) + `plugins/kb-comments/` (`/kb-comments` + `/kb-comments-watch` commands). Packaging only — every command drives the `kb` CLI; see `docs/extending.md`. |
| Redesign chrome (Header / Sidebar / ContextBar / HotkeyRoot) | `web/src/components/chrome/{Header,Sidebar,ContextBar,HotkeyRoot}.tsx` + `web/src/styles/{tokens,chrome}.css` |
| Design tokens + Inter Tight / JetBrains Mono / Source Serif 4 | `web/src/styles/tokens.css` |
| Atlas inspector + regions strip + canvas refinements | `web/src/components/{AtlasInspector,AtlasView}.tsx` |
| The document's side panel + TOC mini-spy | `web/src/components/PreviewInspector.tsx` (shell), `web/src/components/inspector/{About,Links,Folder,Sessions}Tab.tsx`, `web/src/hooks/useDocCode.ts`, `web/src/components/TocSpy.tsx` + runtime `kb:toc`/`kb:section` emit in `crates/kb-server/src/routes/artifact.rs::runtime_js` |
| Anchor corkboard | `crates/kb-core/src/corkboard.rs` + `crates/kb-core/migrations/V0005__corkboard.sql` + `crates/kb-server/src/routes/anchors.rs` + `web/src/{routes/anchors.tsx,hooks/useAnchors.ts}` |
| Reading lists | `crates/kb-core/src/lists.rs` + `crates/kb-core/migrations/V0015__lists.sql` (V0016 drops the old bookmarks table) + `storage/sqlite.rs` (`list_*`) + `crates/kb-server/src/routes/lists.rs` + `crates/kb-core/src/enrich.rs` (`ListAnchorHook`) (replaces v0.13 bookmarks; orthogonal to corkboard and to artifact-authored `<meta name="kb-status">`) |
| Sessions | `crates/kb-core/src/sessions.rs` + `crates/kb-core/migrations/V0008__sessions.sql` + `storage/sqlite.rs` (`sessions_*`, compound keyset cursor `(before, before_id)`) + `kb_session` lance column on every projection + `crates/kb-server/src/{routes/sessions.rs,touches_cache.rs}` + `crates/kb-cli/src/commands/sessions.rs` + SPA `web/src/{routes/sessionPage.tsx,routes/worklog.tsx,components/worklog/,hooks/{useDay,useSessions}.ts,api/sessions.ts,lib/{day,sessionsUrl}.ts,styles/{sessions,worklog}.css}` (semantics: invariant #11) |
| Live-follow (W7, R15) — tailer + resolver | `crates/kb-core/src/sessions/tail.rs` (`TailReader::read_delta`, `resolve_live_transcript`, `read_bootstrap_window`) + `SessionsSection` (`crates/kb-core/src/config.rs`, `[sessions]`) + `sessions::view::{view_bootstrap,view_append,ViewCarry::stats}` |
| Live-follow — routes + server-side cache | `crates/kb-server/src/routes/sessions.rs` (`presence`, `live`, `build_live_delta`, `locate_capture_cwd_and_ended`) + `crates/kb-server/src/live_tail_cache.rs` (`(sid,inode)`-keyed `ViewCarry` LRU, never load-bearing) + `router.rs` (`/sessions/presence` static, `/sessions/{sid}/live`) (semantics: invariant #11's live-lane corollary) |
| Live-follow — CLI | `crates/kb-cli/src/commands/session_read.rs` (`run_live`, `follow_raw_loop`, `follow_interpreted_loop`, `live_wire_json`, `live_not_found_hint`) — `kb sessions read --live [--follow]`, direct-disk, zero daemon |
| Live-follow — SPA | `web/src/hooks/useLiveTail.ts` (ref-accumulated poll loop, NOT a TanStack entry) + `web/src/components/reader/LiveTailPanel.tsx` (the ticker) + `web/src/lib/sessionPresence.ts` (Tier-0/Tier-1 derivation) + `web/src/hooks/useSessions.ts::useSessionPresence` (30s poll, `["sessions","presence"]`) + follow-mode/handoff wiring in `web/src/components/reader/ArtifactPane.tsx` + the Follow chip in `web/src/components/reader/SessionContextCard.tsx` |
| Notes / todo-lists | `crates/kb-core/src/notes.rs` (pure: paths/compose/split/toggle/append/counts + `NoteSummary`) + `parser.rs` (`task_done`/`task_total` counts) + additive `task_*` lance columns (`storage/{schema,lance}.rs` lance-schema-v17 migration + `list_notes` + `StorageMsg::ListNotes`) + `crates/kb-server/src/routes/notes.rs` (CRUD + `/toggle` + `/tasks` + `note.*` SSE) + `docs_query.rs::DocsQuery.exclude_categories` + `crates/kb-cli/src/commands/notes.rs` + SPA `web/src/{routes/notes.tsx,hooks/useNotes.ts,api/notes.ts,components/{NoteMarkdown,NoteEditor,NotesPanel}.tsx,styles/notes.css}` + native render in `routes/detail.tsx` + gallery rail in `routes/gallery.tsx`; e2e `tests/e2e/spa-notes.spec.ts` (semantics: invariant #16) |
| Reading-progress | `crates/kb-core/src/reading.rs` (pure classify / summarize, the place rules, `doc_state`) + `crates/kb-core/migrations/V0014__reading_sections.sql` + the `reading_places` migration + `storage/sqlite.rs` (`reading_*`, `history_opens_in_window`, purge wiring) + `storage/actor.rs` (`Reading*` msgs — no `bump_generation`) + `[kb.*] reading_progress` (`config.rs` → `KbContext.reading_progress`) + capture **and** the back-button interceptor in `crates/kb-server/src/routes/artifact.rs::runtime_js` + `routes/history.rs` (`post_reading`, `get_reading`, seed-on-open `OpenResponse.reading`) + recall enrichment `routes/memory.rs` + session readings `routes/sessions.rs::readings` + `plugins/kb-memory/hooks/kb-recall.sh` + `crates/kb-cli/src/commands/reading.rs` + SPA `web/src/{api/reading.ts,hooks/useReading.ts,components/{TocSpy,PreviewInspector}.tsx,routes/{detail,sessionPage}.tsx}`; e2e `spa-backbutton.spec.ts` + `spa-reading-progress.spec.ts` (semantics: invariants #19, #20) |
| Query DSL parser | `crates/kb-core/src/query.rs` (Pratt-style; Expr/Atom/Key; `parse`/`to_docs_query`/`from_docs_query`/`to_url_params`); docs route `?q=` in `crates/kb-server/src/routes/docs.rs` (response carries `ms` + `query_warnings`) |
| Saved queries (localStorage only) | `web/src/hooks/useSavedQueries.ts` + popover in Header's `SavedQueriesButton`. Daemon-side sync (a migration + per-kb sqlite table) is still open. |
| Memory pin + DecayPolicy | `crates/kb-core/src/memory.rs` (`DecayPolicy::{Strict,Balanced,Loose}::drop_threshold` + `rerank_with_policy` + `RecallHit.pinned`) + `crates/kb-core/migrations/V0006__pinned_memories.sql` + `crates/kb-server/src/routes/memory.rs` pin/unpin POST/DELETE + `/api/memory/policy` GET/PUT; SPA `web/src/components/memory/MemoryHow.tsx` (`/memory?view=how`) |
| Memory decay-policy persistence | `crates/kb-server/src/state.rs::{load_memory_policy, save_memory_policy}` → `<state>/memory-policy.json` (path helper `KbPaths::memory_policy_file` in `kb_core::paths`) |
| Cross-cutting hotkeys + KeyHelp overlay | `web/src/components/chrome/HotkeyRoot.tsx` (g-chord 800ms; `j/k/g a/g g/g m/g h/g s/?/Esc`; KeyHelp modal inlined) |
| Cmdk command rows | `web/src/components/Cmdk.tsx` (`COMMANDS` array; substring-match against label/hint; commands first then search hits) |
| Live request rate | `web/src/hooks/useMetrics.ts` subscribes to `metrics.tick` SSE (consumers `settings/Live.tsx` and `settings/Traffic.tsx`); pulse flips `is-active` purple with `kb-pulse` keyframe animation |
| Meta editors (edit tags/category in source) | `crates/kb-core/src/meta_edit.rs` (HTML `<meta>` splice) + `crates/kb-core/src/markdown.rs::set_frontmatter_field` + `parser::slugify_tag`; route `crates/kb-server/src/routes/artifacts.rs::patch_meta` (`PATCH …/artifacts/{id}/meta`); SPA editor in `web/src/components/inspector/AboutTab.tsx` + `web/src/hooks/useMetaEdit.ts` + `web/src/api/client.ts` (`updateArtifactMeta`) + refetch-on-`artifact.indexed` in `web/src/routes/detail.tsx` (semantics: invariant #12) |
| Links to and from a document | `web/src/components/inspector/LinksTab.tsx` (over `useEdges`) |
| Config validate + comment-preserving save | `crates/kb-core/src/config.rs` (`validate`→`ValidationIssue`, `save_preserving`→`merge_changes`/`item_value_differs`, `write_atomic`; `toml_edit` dep) (semantics: invariant #13) |
| Daemon restart loop + teardown | `crates/kb-server/src/lib.rs` (`ServeOutcome`, `serve_loop`, single-shot `serve_with_paths`, `bind_with_retry`, `teardown_tasks`, watch-aware `shutdown_signal`); `crates/kb-server/src/state.rs` (`KbHandles.{config,config_path,restart_requested,terminate}` + `with_config`); callers `crates/kb-cli/src/commands/daemon.rs` + `crates/kb-server/src/main.rs` |
| Config GET/PUT route | `crates/kb-server/src/routes/config.rs` (GET running config + env presence + model registry; PUT validate→test-bind addr→`save_preserving`→`daemon.restarting` SSE→restart) + `router.rs` `/config` |
| SPA config editor | `web/src/routes/settings.tsx` (Config tab) + `web/src/components/settings/DaemonConfig.tsx` (save→restart→reconnect via `/api/identity` `started_at` poll; addr-change `ConfirmModal` + new-origin link) + `web/src/components/settings/config/{fields,sections}.tsx` + `web/src/api/config.ts` (`mergeConfig` deep-merge; `ConfigValidationError`) + `web/src/api/sse.ts` (`daemon.*`) |
| Versions/Diff — git bridge + diff engine | `crates/kb-core/src/vcs.rs` (`find_git_root`, `git_log`/`git_show` shell-out, `VersionsMode`, `diff_lines` via `similar`) + `parser::text_blocks` (block-structured prose for diffing) (semantics: invariant #14) |
| Versions/Diff — snapshot store + unified façade | `crates/kb-core/migrations/V0013__artifact_snapshots.sql` + `storage/sqlite.rs` (`snapshot_*`) + `storage/actor.rs` + `enrich.rs` (`SnapshotCaptureHook` + `DEFAULT_SNAPSHOT_KEEP`) + `crates/kb-core/src/versions.rs` (`Version`/`VersionCtx::{list,raw_at,prose_at}`) |
| Versions/Diff — HTTP route + CLI + SPA | `crates/kb-server/src/routes/versions.rs` (`/artifacts/{id}/versions` + `/diff`) + `KbContext.{git_root,versions_mode}` (state.rs, memoised at `bring_up_kb`) + `crates/kb-cli/src/commands/versions.rs` (`kb versions`/`kb diff`) + `web/src/{api/versions.ts,hooks/useVersions.ts,components/VersionsPanel.tsx,styles/versions.css}` + ContextBar `data-kb-act="versions"` |
| Reader chrome action-model (v0.20) | `web/src/components/chrome/ContextBar.tsx` (artifact verbs + fullscreen) + `web/src/routes/detail.tsx` (`showBody`, `o`/immersive) + `web/src/components/PreviewInspector.tsx` (the six tabs) + `web/src/hooks/useInspectorTab.ts` (semantics: invariant #30) |
| Resilience: confirm/toast/error-boundary (v0.20) | `web/src/components/ConfirmProvider.tsx` (`useConfirm`) + `web/src/components/settings/ConfirmModal.tsx` (optional `expectedToken`) + `web/src/lib/toast.ts` + `web/src/components/{Toasts,ErrorBoundary}.tsx` (semantics: invariant #32) |
| Scroll restoration (v0.20) | `web/src/hooks/useScrollRestoration.ts` + `web/src/lib/lastGalleryUrl.ts` (gallery and search record, ContextBar back replays) + `history.scrollRestoration="manual"` in `web/src/main.tsx` (semantics: invariant #31) |
| kb-select cold-seed + daemon-down (v0.20) | `web/src/api/prefs.ts` (`lastKb`, `recentKbs`, `rememberKb`) + `web/src/hooks/useRememberedCorpus.ts` (cold-seed) + `web/src/components/chrome/CorpusPicker.tsx` + `web/src/lib/corpusGroups.ts` + `web/src/lib/projectHere.ts` + `web/src/hooks/useSwitchCorpus.ts` + `web/src/hooks/useActiveKb.ts` (`useExplicitKb`/`useActiveKb`) + `web/src/hooks/useDocumentKb.ts` + `web/src/lib/corpora.ts` + `web/src/components/chrome/DaemonDownBanner.tsx` (semantics: invariant #33) |
| Lazy CodeMirror at composer mount (v0.20) | `web/src/components/LazyMarkdownEditor.tsx` (React.lazy wrapper, forwardRef-preserving) — imported by `CommentsPanel`/`CommentModal`/`NoteEditor`; `editor.css` ships in the `MarkdownEditor` lazy chunk (was eager in `main.tsx`) |
| Permalink OpenGraph meta (v0.20) | `crates/kb-server/src/routes/spa.rs` (`serve_artifact_shell`/`artifact_meta_tags`/`inject_head_meta`/`escape_html_attr`) (semantics: invariant #34) |
| Quick capture — engine (staged uploads, provenance stamping, opt-in sanitize) | `crates/kb-core/src/capture.rs` (filename policy + collision loop, md front-matter / html head-splice stamping, `ammonia` sanitize profile, url/text stub builder, id derivation shared with the indexer — #27) + `[server.capture]`/`capture_dir` in `crates/kb-core/src/config.rs` |
| Quick capture — HTTP routes | `crates/kb-server/src/routes/capture.rs` (`POST /api/kb/{kb}/capture` + share-target `POST /capture`, shared `do_capture` core) + `router.rs` (`capture_routes` body-limit sub-router; `route_layer`'d auth on the outside-`/api` share-target route — #4) |
| Quick capture — CLI verb | `crates/kb-cli/src/commands/capture.rs` (`kb capture [FILES.. \| -] --kb --title --tags --sanitize --url --text --name`) |
| Quick capture — SPA sheet + share-target landing | `web/src/{api/capture.ts,components/CaptureSheet.tsx}` (picker/drag-drop/paste, kb picker, sanitize toggle) + `web/src/lib/capturedParam.ts` (`?captured=` parser, consumed by `app.tsx`'s one-shot toast) + Cmdk/drawer entries dispatching `kb:capture.open` + `web/public/manifest.webmanifest`'s `share_target` |
| Slate engine (kb-slate/1: types, validation, `project`/`project_append`/`project_finish`, liveness, displaced/nudge) | `crates/kb-core/src/slate.rs` + `crates/kb-core/src/paths.rs` (`slate_dir`/`slate_ledger_file`/`slate_meta_file`/`slate_archive_file`) + `crates/kb-core/tests/slate_fixtures/*.jsonl` (see invariant #6's SLATE amendment) |
| Search on boards (words over ledgers and archives; state, order, extract) | `crates/kb-core/src/slate/find.rs` (over the word rules of `find_words.rs`) + `crates/kb-server/src/routes/slates_search.rs` (files, time limit, unreadable boards) |
| Which word of a search finds nothing, and the nearest one that is there | `crates/kb-core/src/near_words.rs` (pure) + `Storage::rows_with_word` + `crates/kb-server/src/routes/search_words.rs` + `crates/kb-cli/src/commands/search_words.rs` + `web/src/hooks/useSearchWords.ts`, `aboutWords` in `web/src/lib/searchParts.ts` |
| Slate HTTP routes + per-slate lock + `slate.updated` SSE | `crates/kb-server/src/routes/slates.rs` + `crates/kb-server/src/slate_registry.rs` (`SlateRegistry`, the `LiveRegistry` precedent) + `KbHandles::slate_lock_for` in `state.rs` |
| Slate CLI verbs (`kb slate open/take/found/drop/edit/mark/pin/promote/…`) | `crates/kb-cli/src/commands/slate.rs` (see its module doc — the CLI never renders a digest, exit codes 1/2/3, the client-side cursor/topic markers) + `Cmd::Slate`/`SlateAction` in `main.rs` |
| Slate hook wiring (session-start hybrid block, per-prompt delta, protocol paragraph) | `plugins/kb-memory/hooks/{kb-wake.sh,kb-recall.sh,kb-omp.ts,memory-protocol.txt,CLAUDE.memory.md}` + `plugins/kb-memory/hooks/tests/test-*-slate.sh` |
| Slate tidy/distill skills | `plugins/kb-memory/skills/{kb-slate-tidy,kb-slate-distill}/SKILL.md` |
| Upkeep skill (bounded pass over `kb chores`; queues proposals, never writes memory) | `plugins/kb-memory/skills/kb-upkeep/SKILL.md` + `kb-distill`'s `--propose` mode |
| Slate operator doc | `docs/slate.md` |
| Slate dispatcher bridge (digest-in / take-on-spawn / harvest-out, all five job-exit paths) | an external, separately-repo'd dispatcher tool (`with_kb_slate_digest`, `post_kb_slate_take`, `trigger_kb_slate`/`trigger_kb_slate_abandoned`, `reap` — outside this repo, not shipped here) + `plugins/kb-memory/hooks/kb-slate-harvest.sh` (kb-side adapter) + `plugins/kb-memory/hooks/tests/test-slate-harvest.sh` |

## Common pitfalls

- **The `kb` binary has its own allocator on x86-64 Linux** (jemalloc,
  `crates/kb-cli/src/allocator.rs`): the one of glibc kept freed memory, almost
  5 GB after a day. Two things follow. `libc::mallinfo2` and `malloc_trim` say and
  do nothing in this process, so ask `kb metrics --memory`; and a memory problem
  seen only in production may not show in a library test, which runs on glibc's.
  `MALLOC_CONF` in the environment changes its settings without a build.
- **Never call kb-code's `Store` inline from async context** (2026-08-31 prod
  incident, three consecutive v0.40 deploy rollbacks): an inline `Store` call
  blocks a tokio async-worker thread for its whole mutex-wait + query; under
  a sink reconcile burst enough concurrent store-touching probes saturate ALL
  workers and the runtime can't poll ANYTHING — `/healthz` included — while
  the process sits at near-zero CPU (worker starvation, not deadlock). Every
  async-context call goes through `store::StoreBlocking::run_blocking` (the
  blocking-pool hop); and the conn mutex is `parking_lot::Mutex`, because
  std's unfair handoff let the sink's per-file lock loop starve a parked
  reader for an entire burst (observed: `/api/identity` >90 s while single
  sink messages were ~11 s). Full narrative: `store/mod.rs` module doc; the
  regression pin is `kb-code-server/tests/starvation.rs`. Trigger to
  remember: if this repo's checkout is bind-mounted into a running kb-code
  instance (e.g. a prod deployment indexing its own source), an agent
  session editing it IS a live reconcile burst against that daemon.
- **Raw-string `#` collisions in HTML test fixtures**: `r#"..."#` ends at the
  first `"#` — embedded `<a href="#section">` aborts the string. Use `r##"..."##`
  for HTML fixtures with `#` in attributes.
- **clippy `items_after_test_module`**: code after `#[cfg(test)] mod tests` trips
  this. New `pub fn`s belong before the test module.
- **`format!` arg-passing to `impl Into<String>`**: passing `&format!(...)` trips
  `clippy::needless_borrows_for_generic_args`. Drop the `&`.
- **Doc-comments on function args**: not allowed. Move to the function-level doc
  with a "param notes" prose section.
- **`cargo fmt` rewrites widely**: run before each commit. A cleanup commit at
  each milestone end captures fmt-only changes.
- **Concurrent cargo jobs corrupt the incremental target dir**: running
  `cargo test` + `cargo clippy` (or two `cargo build`s) simultaneously can
  produce phantom `E0063 "missing field …"` errors on a struct you can see is
  fully populated. Run Rust checks SERIALLY; a clean re-run passes. (Also: a
  `cmd | tail` pipe reports `tail`'s exit, not cargo's — and zsh populates
  `$pipestatus`, not `$PIPESTATUS`.)
- **Gating a "connection lost" UI on the aggregate SSE phase flashes on load**:
  `AggregatedStatus.phase === "idle"` means BOTH "connected & quiet" AND "never
  connected yet" (empty snapshots), and `connectOne` emits a `connected:false`
  snapshot synchronously on start. Gate a daemon-down banner on a per-daemon
  signal (`daemons.some(d => d.phase !== "disconnected")`), not the aggregate
  phase (see `DaemonDownBanner`, invariant #33).
- **Test fixture corpus has no kb-prompt template**: scrub-strip tests must drop a
  fixture HTML file with `<template id="kb-prompt">` themselves (see
  `boot_with_outbound_and_promptful_artifact`).
- **Auth tests need `X-Forwarded-For` to bypass loopback**: 127.0.0.1 + no XFF =
  loopback bypass. To exercise the auth path, send `X-Forwarded-For: 8.8.8.8`.
- **Middleware on the `/api` router sees NEST-STRIPPED paths**: `count_requests`
  (and any `.layer` on `api` inside `.nest("/api", api)`) receives
  `req.uri().path()` WITHOUT the `/api` prefix — e.g. `/kb/canon/docs`, not
  `/api/kb/canon/docs`. Path classifiers must normalise both forms
  (`path.trim_start_matches('/')` then strip an optional `api/`), as
  `classify_route` + `kb_from_path` now do. The TM-track surfaced a latent bug
  here: the original `classify_route` only stripped a literal `/api/`, so every
  per-route request counter except the `Other` catch-all silently read zero. Unit
  tests pass full `/api/...` paths and won't catch this — assert the stripped form
  too.
- **`KB_TEST_INDEX_TIMEOUT_SECS` — the "seed a corpus, then wait for the
  watcher/indexer" test deadline (MI test-hardening, 2026-08)**: `kb-server/
  tests/common/mod.rs` and `kb-cli/tests/common/mod.rs` (`poll_until`/
  `poll_until_sync`, one copy per crate — integration-test binaries can't
  share code across crates) replace every hardcoded 10s poll deadline (and
  every bare fixed-`sleep`-then-single-shot-query) with one idiom: poll with
  geometric backoff (50ms → capped 500ms) against a deadline that scales
  from this env var (default 30s), panicking with a message naming WHAT was
  awaited and for how long. Five test families false-red under host I/O
  contention with the old hardcoded-10s/bare-sleep shape before this fix:
  `atlas_backfill.rs`/`atlas_points_memo.rs` (a DIFFERENT root cause — see
  below), `notes_cli_links_and_backlinks`/`notes_cli_round_trip_against_
  daemon`, `cat_read.rs`'s `cat_offline_flag_*`/`cat_via_daemon_*`/
  `cat_record_flag_*`, and `api_artifact_route_scrubs_on_non_loopback`. Bump
  the env var on a slower/more contended box rather than hand-editing a call
  site or a hardcoded constant. The atlas test files' failure mode is
  SEPARATE and not fixed by this knob: `atlas_backfill.rs`/`atlas_points_
  memo.rs` are this crate's heaviest lance/datafusion consumers (full corpus
  scan + PCA per call) and have produced lance/datafusion memory-pool
  exhaustion when run concurrently — `common::atlas_lance_lock()` (a
  per-binary `tokio::sync::Mutex`, held for the whole test body) serializes
  them against each other instead; raising a timeout does nothing for that
  failure mode. **Same root cause, kb-core's own unit tests (2026-08
  follow-up):** seven `kb_core::atlas::tests` functions (in-crate, not an
  integration-test binary, so they can't share `common::atlas_lance_lock` —
  see `atlas.rs`'s `lance_heavy_test_lock`) hit the identical lance/
  datafusion `FairSpillPool` exhaustion; same fix shape (a plain
  `tokio::sync::Mutex`). The module comment there spells out why the
  shortfall is byte-CONSTANT (a fixed `sort_spill_reservation_bytes`-derived
  per-partition reservation, not data-volume-dependent) and why the fix
  isn't instead `LANCE_BYPASS_SPILLING=1` (kb-cli's `main()` already sets
  this for production, but setting it from `cargo test` code would call the
  now-`unsafe` `std::env::set_var` from a binary that runs many tests
  concurrently on separate OS threads — unlike `main()`, which is guaranteed
  single-threaded at that point). Honesty note: the race did NOT reproduce
  locally across 8 attempts (`--test-threads=1`, default ×6, `--test-
  threads=32`, and the full 1659-test suite) — it's a genuine low-probability
  scheduling race, plausibly more likely under CI's cgroup-throttled
  containers than an idle dev box, and the fix (removing the concurrent-
  access precondition) doesn't depend on reproducing it. **Also 2026-08:**
  `notes_cli_links_and_backlinks` resurfaced with a THIRD, different failure after the
  `poll_until` fix above — not a poll timeout but `kb notes new`'s own
  outbound HTTP request timing out, because the CLI's per-call timeouts are
  literals hardcoded at each `client_with_timeout_and_bearer` call site
  (5-600s) with no env override. Fixed the same way: a narrowly-scoped
  test-only override, `KB_TEST_HTTP_TIMEOUT_SECS`, read inside
  `client_with_timeout_and_bearer` (`kb-cli/src/http.rs`) and passed to the
  spawned `kb` subprocess via `Command::env(...)` from `kb-cli/tests/common/
  mod.rs::http_timeout_secs()` — a per-child-process env var, so (unlike the
  atlas case above) there's no multi-threaded `set_var` hazard on either
  side. Production's default timeouts are untouched since the var is never
  set outside a test harness.
- **The reconcile backstop is blind to a SAME-SECOND rewrite (2026-08,
  `memory_*` census family)**: `memory_salience_patch_round_trips_and_
  survives_reindex` and `memory_forget_soft_then_purge_round_trip` false-red
  on the CI runners — three runs, ending in a 120s "timed out … waiting for:
  census to reflect the patched salience" with the widened knob already
  applied, i.e. 120s of an IDLE pipeline (the daemon answered every census
  poll throughout, so storage + runtime were healthy — nothing was ever
  EMITTED for the changed file). Mechanism, and the reason a *faster* disk
  makes it worse: both of those tests have the daemon rewrite a seeded source
  in place (`kb_core::memory::set_salience` / the soft-forget tombstone, via
  `fsx::write_atomic`) and then wait for the reindex. If the seed and that
  rewrite land in the SAME wall-clock second — the seed→boot→patch path is
  sub-second on NVMe, >1s on this HDD box, which is exactly why it passes
  locally — then the reconcile pass's G5 producer-side dedup skips the file
  FOREVER: `kb_core::indexer::walk_core` compares `disk_mtime ==
  Some(stored)` with `.as_secs() as i64` on BOTH sides, so a same-second
  rewrite is indistinguishable from an untouched file and every later pass
  re-stats the same second and skips again. So the live watcher is the ONLY
  thing that can heal such a rewrite, and if that one event is missed the
  test waits out its whole deadline. (Since notify 9 the polling backend
  compares the full mtime and the size, so it sees such a rewrite too.) What
  the runner misses is narrower than "inotify is broken
  there": `l6_link_mutation_emits_memory_linked_sse` is green in the same CI
  job and needs a live event for a post-boot file CREATE (`POST …/artifacts`
  → plain `std::fs::write`, artifacts.rs), whereas both failing tests mutate
  through `fsx::write_atomic`, i.e. a RENAME over an already-watched,
  already-indexed path (`MOVED_FROM`+`MOVED_TO` folded through
  notify-debouncer-full's file-id cache). Test-side fix: `boot_memory_corpora` backdates
  every seeded file's mtime (`seed_memory_file`, 10s) so any post-boot
  rewrite is strictly newer in whole seconds, and sets `reconcile_secs = 5`
  so the pass heals it well inside `index_wait_deadline()` — the family no
  longer depends on live fs events on any runner. **Open, product-side:**
  the same second-granularity gap means a real user's rewrite-within-a-second
  of an indexed file is invisible to the "self-healing" reconciler if the
  watcher also misses it. The precedented fix is git's *racily-clean* rule —
  never dedup a file whose mtime is in the CURRENT second (`disk_mtime ==
  stored && disk_mtime < now_unix()`), costing at most one extra
  content-hash-deduped emission per file touched in the second a pass runs.
  Not shipped here (it touches the v0.24 SC1 storm fix's hot path and wants
  its own change + bench).
- **A test must never resolve kb state paths from the developer's real HOME.**
  It surfaced twice: a hook test that ran the real `kb` replayed and deleted a
  developer's parked capture spool (a landed capture makes `hook_adapter_land`
  run `--replay-spool`, the replay deletes what it lands, the test's EXIT trap
  deletes the landing dir), and the `ce-*-test` / `.plock` leaks into the real
  state and cache dirs. Shell hook tests call `kb_test_sandbox`
  (`plugins/kb-memory/hooks/tests/lib-sandbox.sh`); `hook_shell.rs` runs every
  script through `hook_command` (throwaway HOME/XDG, inherited `KB_*`/`CLAUDE_*`
  stripped); in-process Rust tests use `KbPaths::rooted_at`.
  `crates/kb-cli/tests/cli_offline/test_sandbox_lint.rs` enforces all three.
  Per-child `Command::env`/`env_remove` only, never `std::env::set_var`.

## Dev-environment tips

- **Mold linker** (optional, machine-local — put in `~/.cargo/config.toml`,
  NOT the repo, since a repo-level config would apply to CI too and a runner
  without mold installed would break):
  ```toml
  [target.x86_64-unknown-linux-gnu]
  rustflags = ["-C", "link-arg=-fuse-ld=mold"]
  ```
  No `clang` needed if gcc ≥12.1 (supports `-fuse-ld=mold` natively — check
  `gcc --version`). Cuts the kb-cli link ~60s → ~5s. **sccache was tried and
  REMOVED (2026-07-30)**: three build-blocking wedges in one day
  (permission-denied `.d` writes) for a measured 10–20% benefit on this
  disk-bound box — don't re-add it without new evidence; the wrapper line
  in older copies of this tip is the stale part.
- **Dev debuginfo is `line-tables-only`** (`[profile.dev]` in Cargo.toml,
  PF-B1): full debuginfo grew `target/debug` to 224 GB on the disk-bound dev
  box and once SIGBUS'd the CI linker. Backtraces keep file:line; only
  debugger variable-inspection fidelity degrades. If you flip it back
  locally, do NOT reintroduce the old `CARGO_PROFILE_DEV_DEBUG` env in CI —
  one source of truth. A one-time `cargo clean --profile dev` (or deleting
  `target/debug`) reclaims the historical bloat after pulling PF-B1.
- **Per-commit rebuilds are broken by `kb-buildstamp`** (PF-B1): the ONLY
  build.rs watching `.git/HEAD` lives there. Keep it that way — a lib that
  links kb-buildstamp (or any new build.rs with a `.git` rerun trigger)
  silently re-cascades the every-commit rebuild of kb-server + kb-cli +
  kb-code-server + kb-code-cli that PF-B1 removed. Bins only.
- **cargo-nextest** (`cargo install cargo-nextest --locked` — don't pull it
  from a distro package manager if that would drag in a second, conflicting
  Rust toolchain package; check whether the active `cargo`/`rustc` are
  rustup-managed first) reports one line per failing test instead of cargo
  test's opaque *"error: N targets failed"*, and gives `--retries` for known
  flaky tests (e.g. lance-backed tests under concurrent load).
- A Bash/shell timeout kill on `cargo build` terminates the top-level cargo
  process but does not reliably kill rustc children it already spawned — they
  can keep compiling into the target dir after the parent is reported dead.
  Harmless if left alone, but don't start a *new* concurrent build against the
  same target dir until `ps`/`fuser` confirms they've exited (same corruption
  class as running two cargo invocations against one target dir at once).

- **Gates an agent will meet** (compile-free, run them locally before a push).
  `scripts/check-doc-anchors.sh` refuses a `path:LINE` anchor in `docs/*.md`
  whose basename is ambiguous or whose line is out of range.
  `scripts/check-pinned-by.sh` refuses a citation of the form "pinned by" plus a backticked name, or a
  backticked file-and-test token, that resolves to no definition.
  `scripts/check-kt-amendments.sh` requires the literal "KT amendment (2026-11)"
  in sections #4, #11, #13, #23 and #24 and the `*KT` pointers in the
  `CLAUDE.md` index: append here, never reword; never append to the index.
  `scripts/check-claude-md.sh` caps the size of the root `CLAUDE.md` and checks that
  its 35 entries are there. `scripts/check-invariants.sh` reports
  which of the 35 invariants have a test carrying `// invariant:N`. The other
  guards are `check-license-set.sh`, `check-ts-shadows.sh`,
  `check-wire-ratchet.sh` (ceilings only go down), `check-posture-swallow.py`
  with `ci/posture-swallow-baseline.toml`, `ci/test-floors.toml` (floors only go
  up) and the `scripts/ci/` helpers (`public-gate`, `witness`, `selfcheck`).
