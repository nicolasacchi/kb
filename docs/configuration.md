# kb.toml configuration reference

A daemon reads one `kb.toml` (default `~/.config/kb/kb.toml`, override
with `--config`). It declares the daemon's identity, the HTTP server,
indexer tuning, UI defaults, and one `[kb.<name>]` table per knowledge
base. This page is the complete key reference; for deployment-shaped
guidance (TLS, reverse proxies, auth) see
[`self-host.md`](self-host.md), and for the schema source of truth see
`crates/kb-core/src/config.rs`.

Multi-daemon discovery for the fleet verbs (`kb fleet status`) is a
*separate* file, `~/.config/kb/daemons.toml` — see
[daemons.toml](#daemonstoml-fleet-discovery) at the bottom.

## Minimal example

```toml
[kb.notes]
path = "/home/me/notes"
embedding_model = "bge-small-en-v1.5"
```

Everything else has defaults; a single `[kb.<name>]` with a `path` is a
working config.

## Who may change a key over HTTP

`PUT /api/config` (the web settings editor) writes this file. Most keys
decide who is trusted, what is readable, where data goes or what the daemon
runs, so they are **locked**: only a caller the terminal tier admits by
identity may change them. That is a caller on the daemon's own machine
without a token, or one a trusted proxy names in the `[identity]` header. A
caller that signs in with a token is refused while
`[terminal] refuse_token_callers` is `true` (the default), whether or not the
terminal itself is on.

Every caller may change these **open** keys:

| key | why it is open |
|---|---|
| `[ui]`, `[kb.<name>.ui]` | looks only |
| `[memory] scoring_v2_relevance`, `scoring_v2_stability`, `scoring_v2`, `[kb.<name>] decay_policy` | recall ranking weights |
| `[server] search_ranking`, `[kb.<name>] graph_boost`, `[kb.<name>.search]`, `[kb.<name>.resurface]` | search and resurfacing weights |
| `[retention]` | how long visit history is kept; the API can already purge it |
| `[server.rate_limit]` | request budgets for callers that are already admitted |
| `[indexer] debounce_ms`, `reconcile_secs`, `indexer_nice`, `[kb.<name>] reconcile_secs` | when files are looked at, never which ones |
| `[kb.<name>.atlas]`, `[kb.<name>.slo]` | map layout and report targets |

Every other key is locked, and so is any key added later, until it is listed
here. Adding or removing a `[kb.<name>]` table is a locked change too.

- **A refused change** is a 403 that names the first locked key that differs.
  The problem type is `urn:kb:errors:terminal-config-locked` for a
  `[terminal]` key and `urn:kb:errors:config-locked` for any other. Nothing
  is written and the daemon does not restart. To make the change, edit
  `kb.toml` on the host and restart the daemon.
- **`[backup] remote_cmd` is a program the daemon runs**, so no caller may
  change it over HTTP. Edit the file and restart the daemon.
- **Secret values are hidden** from the callers that may not change locked
  keys. `GET /api/config` shows them `(hidden by kb)` in place of
  `[webhooks] url`, `[backup] remote_cmd` and `remote_dest`, and the
  `pattern` of each `[kb.<name>.outbound]` redaction. Sending that text back
  is not a change: the daemon keeps the real value.

If a reverse proxy adds the shared token to every request and sends no
identity header, every browser behind it is a token caller. Send the header
(see [`[identity]`](#identity-v034)), or set `refuse_token_callers = false` in
the file, which also opens the terminal tier to those callers.

## `[daemon]`

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | `default` | Daemon name. Used in `kb fleet status` output, the pid-file path (`<state>/kb/<name>/`), and `/api/identity`. |

## `[server]`

| key | type | default | meaning |
|---|---|---|---|
| `addr` | string | `127.0.0.1:4000` | Listen address. Bind to `0.0.0.0:PORT` only behind a reverse proxy with auth. |
| `mdns` | bool | `false` | Opt-in: advertise `_kb._tcp.local.` so other daemons / fleet tooling on the LAN can auto-discover. |
| `artifact_host_suffix` | string | `.artifacts.localhost` | Subdomain root for sandboxed artifact iframes. In production set `.artifacts.<your-domain>` (needs wildcard DNS + cert). |
| `parent_origin` | string | `http://localhost:4000` | Origin the SPA is served from; used for the CSP + postMessage target. Set to `https://kb.<your-domain>` in production. Left at the default, artifact responses still send `frame-ancestors http://localhost:* http://127.0.0.1:*;`. |
| `trusted_proxies` | [string] | `[]` | Reverse-proxy IPs the daemon trusts to name the client (`X-Forwarded-For`, used for the per-client budgets) and the user (the `[identity]` header). Loopback always counts; a proxy in a container or on another host must be listed. **Listing a proxy does not let its requests skip the token.** The token-less loopback bypass needs a TCP peer that is itself loopback and an `X-Forwarded-For` chain that is absent or all loopback; a chain the daemon cannot read counts as remote. A proxy on any other address must send a token, see [self-host.md](self-host.md#trusted_proxies-v071). IPv4-mapped addresses (`::ffff:172.17.0.1`) match their IPv4 form. An entry may also be a DNS name (e.g. a compose service name, `["traefik"]`): it is resolved at boot and re-resolved every 30 s, a failed lookup keeps the last good addresses (never widens), and every change is logged at info. Entries that are neither an IP nor a DNS name are dropped with a warn at boot (and are a hard validation error via the config API). |
| `hostnames` | [string] | `[]` | **Host-header allowlist.** A request's `Host` must be a loopback label (`localhost`, `127.0.0.0/8` literals, `[::1]`, any port, a trailing root dot tolerated), the host of `parent_origin` (always admitted), an entry here, or the host literal of `addr` (wildcards excluded). Entries are lower-cased and any port is stripped, so `"KB.Example.com:8443"` matches `Host: kb.example.com`. An entry containing a scheme or `/`, a `*` wildcard, or a non-ASCII name (write the `xn--` punycode form) is a **hard** validation error at boot, because it could never match a browser's `Host` and, with the list non-empty, would turn the guard ON for every peer and 403 the name you thought you had listed. A browser always sends `Host`, so this is the surface a **DNS-rebinding** page controls: without a check, a page at `http://evil.example:4000` whose DNS is flipped to `127.0.0.1` arrives from a loopback peer with a `Host` it chose, and kb's loopback bypass hands it operator authority with no credential. Enforcement is decided on the **raw TCP peer** (never `X-Forwarded-For`): a **loopback peer or a peer listed in `trusted_proxies` is always checked** (no config needed), so a reverse proxy you list is Host-checked and the name you publish must be admitted - it is, automatically, when it is the host of `parent_origin`; any additional name (a LAN name, the compose service name `kb` that a sibling `kb-code` uses to reach it through a trusted hop) needs an entry here. Any other peer (an unlisted proxy, a LAN client) is checked **only once this list is non-empty**, so an upgrade cannot 403 a deploy that never listed its proxy, at the cost of leaving that shape open until you set the key. Artifact-iframe hosts (`<id>.artifacts.<suffix>`) are refused on `/api`, `/capture` and `/metrics` unconditionally. A boot warning fires when the list is empty and the bind is non-loopback, `trusted_proxies` is set, or `KB_ALLOW_NO_AUTH=1`. Browsing a loopback daemon by LAN name (`http://my-laptop:4000`) needs `["my-laptop"]` - the 403 body names this key. |
| `metrics` | bool | `false` | Opt-in detailed metrics. The coarse per-route latency histograms + `metrics.tick` SSE are always on (cheap atomics); this adds the richer layer to `GET /api/metrics`: per-search-stage (embed/bm25/vector/hybrid) + per-kb + per-route request timing, and ingest-pipeline timing (indexer throughput, index-side embed latency, storage-actor queue-wait + handler-time). Read once at boot; a config edit restarts in-process to apply. View with `kb metrics` or the SPA Settings → Traffic tab. |
| `log_retention_days` | u32 | `14` | v0.24 (L2) — retention window for the daemon's ndjson log files under `<state>/log/` (see [Daemon logging](#daemon-logging-v024) below). Files older than the window are deleted at boot + daily. Always on (logs are the daemon's own diagnostics; an unbounded daily-rolled log dir is a disk-fill risk); must be ≥ 1 — `0` is a hard validation error. |
| `fanout_cap` | usize | `8` | PF-R1 — concurrency cap for federated (`scope=all`) read handlers' per-corpus fan-out (`search`, `memory` recall, `sessions`, `lists`, `notes`, `anchors`, `/inbox`, `/desk`, `/queries/zero-hit`, `/stats`, `/kbs`, …; invariant #28's `routes::buffered_join`). Bounds how many corpora are queried concurrently for one such request — caps `spawn_blocking` pool + embedder IPC pressure. Raising it lowers fan-out latency on many-kb fleets at the cost of more parallel storage-actor pressure per request; lowering it trades latency for a gentler per-request load. Read once at boot; a config edit restarts in-process to apply (invariant #13). Never changes fan-out order — corpora are still queried in the same deterministic (`BTreeMap`) submission order regardless of this value. |
| `usage_counts` | bool | `true` | Count which routes are called, per UTC day and per kind of caller, and which pages of the web app are opened, per UTC day and on phone or computer, in `<state>/usage-counts/` (one small file per day, kept 400 days). It is **not telemetry**: kb sends the counts nowhere, they stay on this machine, and only whoever may use `/api` can read them. Kept are the route as registered (`GET /api/kb/{kb}/docs`), the method and one of `web`, `cli`, `unknown`; never a real path, a query, an id, a user or an address. Of a page only a word from a closed list (`library`, `worklog`, `terminals`, ...) and `phone` or `computer` are kept ([http-api.md](http-api.md), `POST /api/metrics/page`). Read them with `kb metrics --days 30`. Turning it off leaves the stored files where they are; delete the folder to forget them. |
| `search_ranking` | string | `"one-list"` | How the hits of `GET /api/search` are put in order. `one-list`: all corpora are ranked as if they were one, a question of four words or more counts meaning three times as much as words (not when it names an identifier), and common words ("the", "per", "che") lift no title. `per-corpus`: the order before 2026-12, where each corpus makes its own list and the lists are put together by place, so the best hit of every corpus comes near the top. Set it to `per-corpus` to go back: nothing is indexed again. It does not touch agent-memory recall or the search in conversations. Read [Which order](#which-order-search_ranking) below. Read once at boot; a config edit restarts in-process to apply. |

### Which order (`search_ranking`)

`one-list` is the default for every installation, new or not. With several
corpora the old order was not a matter of taste: the first hit of thirty
corpora competed for the first places whatever it was about. On a library of
about 2,000 documents in 30 corpora and 161 questions, half Italian and half
English, the right document was among the first five for 29% of the questions
with `per-corpus` and for 47% with `one-list`, with the same model
(`bge-large-en-v1.5`), and for 72% with `one-list` and `bge-m3`. Inside one
corpus the difference between the orders is small (62% and 65%). This was
measured through `GET /api/search`, on one library: `kb bench` says what it is
on yours. `one-list` alone does nothing for an Italian question with an English
answer (3 of 40 before, 1 of 40 after); that takes a model such as `bge-m3`.

Good to know:

- **One model for all corpora is best.** Distances from two models do not
  compare, so corpora on another model get a list of their own, whose hits are
  spread evenly over the places. That is still better than `per-corpus`, but
  not as good as one model.
- **A small corpus** is not hidden by a large one: the scores by words are made
  comparable, as far as that is possible without counting every word everywhere.
- **A corpus without vectors** (no `embedding_model`, a model that does not
  answer, a first indexing that has not ended, a new model whose vectors are not
  made yet) is not put last: there the
  words stand for the meaning too. While a corpus is only partly indexed, a
  document without its vector is found by words alone and stands lower.
- **Up to three words** (a name, an error), and any search with a word written
  like an identifier (`retry_limit`, `ERR42`, `parseQuery`), weigh words and
  meaning the same, and at equal places the words win. Meaning knows nothing of
  an identifier, and would put a hundred documents before the one that has it.

### Daemon logging (v0.24)

Both daemon paths (`kb daemon`, `kb-server`) write **ndjson** (one JSON
object per line) to a daily-rolled file,
`<state>/log/kb.ndjson.YYYY-MM-DD`. The file layer defaults to `info`;
override at boot with the `KB_LOG_FILE_LEVEL` env var (an `EnvFilter`
string, e.g. `debug` or `kb_core=debug,info`), or flip it at runtime —
no restart — via `PUT /api/log-level` / `kb daemon log-level <filter>`
(`GET /api/log-level` / bare `kb daemon log-level` reads it back). The
runtime flip is process-local (not persisted); the sweep governed by
`log_retention_days` above only ever deletes aged `kb.ndjson.*` files.

An `/api` request that takes a second or longer gets one `info` line, `slow
request`. It names the route as registered (`GET /api/kb/{kb}/docs`), never the
path, the query or an id, and says where to look: `storage_wait_ms` (all waits in
the queue of a corpus, added up) and `storage_wait_longest_ms`, then
`process_major_faults` and `process_read_bytes`, which are what the whole process
read from the disk meanwhile. Event streams and sockets get no line. The time
ends when the answer starts, and messages sent by a task of its own are not in
the waits.

### `[server.rate_limit]`

Per-token request caps (req/min). Loopback bypasses entirely. Omit the
table to keep defaults; set any subset of keys to override.

| key | default | applies to |
|---|---|---|
| `search` | 60 | `GET /api/search` |
| `atlas_recompute` | 60 | `POST /api/kb/{kb}/atlas/recompute` |
| `review_post` | 240 | fine-grained comment mutations (`POST .../comments`, `/resolve`, `PATCH`/`DELETE`, …) + `/export` |
| `history_post` | 600 | `POST /api/kb/{kb}/history/{open,scroll,search}` |

`history_post` is higher on purpose: scroll updates are debounced to
~1/s in the SPA, so active reading legitimately runs at ~60–180/min; the
limiter exists to bound a buggy/adversarial client, not throttle real
use. Over-cap requests get `429` + `Retry-After`.

```toml
[server.rate_limit]
search = 120
history_post = 1200
```

### `[server.attachments]`

Upload limits for **comment attachments** (`kb comments upload`/`attach`,
the SPA composer's file picker). Omit the table to keep defaults. Distinct
from `[server.capture]` below (quick-capture / Share Target) — a different
upload surface with its own cap.

| key | type | default | meaning |
|---|---|---|---|
| `max_file_bytes` | u64 | 10 MiB | Max size for a single staged attachment. Over-cap → `413`. `0` is a hard validation error. |
| `max_per_comment` | usize | 20 | Max attachments one comment/reply can carry. `0` is a hard validation error. |
| `gc_grace_hours` | i64 | 24 | Hours a staged-but-never-adopted attachment (uploaded, never referenced in a comment body) survives before the GC sweep reaps it. `0` is accepted but warned on (reaps a staged upload almost immediately). |

```toml
[server.attachments]
max_file_bytes = 20_000_000
max_per_comment = 10
```

### `[server.capture]`

v0.25 (U1/U2) — quick-capture upload limits + the Web Share Target
destination kb. Omit the table to keep defaults. Distinct from
`[server.attachments]` above (comment attachments) — a different upload surface
with its own cap.

Both routes (`POST /api/kb/{kb}/capture` and the share-target `POST
/capture`) accept a MULTI-FILE batch, so `max_file_bytes` and
`max_request_bytes` are two independent budgets — one file over
`max_file_bytes` still 413s even if the batch is under
`max_request_bytes`, and a batch whose COMBINED size is over
`max_request_bytes` 413s up front (before any file is parsed) even if
every individual file is under `max_file_bytes`.

| key | type | default | meaning |
|---|---|---|---|
| `max_file_bytes` | u64 | 10 MiB | Max size for a SINGLE captured file, streaming-enforced per file. Over-cap → `413`. |
| `max_request_bytes` | u64 | 64 MiB | Max COMBINED size for one capture request (every file in the batch together). Checked against `Content-Length` before multipart parsing starts. Over-cap → `413` with a `detail` naming the limit. |
| `default_kb` | string | none (first configured kb) | Destination kb for the Web Share Target route (`POST /capture`), which carries no `{kb}` path segment — the Android share sheet can't pick a kb. `None` falls back to the daemon's first configured kb (lexicographically-first `[kb.<name>]` table name). |
| `desk_kb` | string | none | The corpus of the desk: where `kb desk offer`, `ls`, `update` and `wait` go without `--kb`. See below. |

```toml
[server.capture]
max_file_bytes = 20_000_000
max_request_bytes = 80_000_000
default_kb = "notes"
desk_kb = "notes"
```

**`desk_kb`: where an agent puts a page it wants to show you.** With several
corpora `kb desk offer FILE --as NAME` has to know which one. Name it here once,
and nobody has to pass or guess `--kb`:

- It is never chosen for you, not even from `default_kb`. Without the key, and
  with more than one corpus, those verbs refuse and name this key. With a single
  corpus they use that one.
- `--kb` on the command line still wins. `expire` and `promote`, which delete and
  move a document, do not read the key.
- Agents in a kb terminal are told the short command once the key is set (Claude
  Code and omp alike), and the one with `--kb KB` until then. A session that is
  already running was told the old one.
- `kb desk where` prints the corpus.
- **Choose a corpus that only you read.** When `[reader] corpora` or
  `[guest] corpora` lists it, whoever has a link to that corpus can read the
  drafts too. kb does not refuse that, but the daemon warns in its log at start
  and `kb doctor --hooks` warns in the row `desk-corpus`. A name that is no
  configured corpus gets a warning in the same places, and so does the upload
  corpus (`[terminal.files] kb`): the Files tab of a terminal lists no draft from it.
- It is a locked key (see [who may change a key](#who-may-change-a-key-over-http)), and a change
  in the file needs a restart.

## `[identity]` (v0.34)

Who gets credit for reads, comments, and API calls. **Attribution only** —
kb never authenticates (the edge does) and every identity carries the same
full authority; see [README → Non-goals](../README.md#non-goals) and
invariant #4. Absent section = single-operator behaviour, unchanged.

| key | type | default | meaning |
|---|---|---|---|
| `operator` | string | `"operator"` | Attribution for loopback callers and the legacy shared token. **Set this to your own Authelia username** so local and edge work attribute to one identity. Must be lowercase `[a-z0-9._@-]{1,64}`. |
| `header` | string | `"Remote-User"` | Identity header, honoured ONLY from a trusted hop (loopback or a listed `[server] trusted_proxies` IP). `X-Remote-User` / authentik / oauth2-proxy names go here. |
| `users` | array of tables | `[]` | Optional display metadata: `{ name = "jordan", display = "Jordan" }`. Purely cosmetic — an unconfigured user still attributes verbatim and shows up in `GET /api/users` as observed. |

```toml
[identity]
operator = "alex"
header   = "Remote-User"

[[identity.users]]
name    = "alex"
display = "Alex"

[[identity.users]]
name    = "jordan"
```

**Per-user API tokens** live OUTSIDE this file (never put secrets in
`kb.toml`): `<config>/tokens`, one entry per line, mode 0600 —

```
# <user>:sha256:<hex>   (preferred; `kb token issue <user>` writes this)
alex:sha256:9f2c…
jordan:sha256:41ab…
```

Mint with `kb token issue <user>` (prints the plaintext once), remove with
`kb token revoke <user>`; the daemon loads the file at startup, so restart
after changing it. A client presents the token as `Authorization: Bearer
<token>` or — behind a proxy that rewrites `Authorization`, as
`kb-inject-bearer` does in the reference deployment — as `X-Kb-Token`.
The legacy single `<config>/token` still works and attributes to `operator`.

Resolution order, verification, and the deployment wiring:
[self-host.md → Team identities](self-host.md#team-identities-v034).

## `[ui]`

Daemon-wide UI defaults (a per-kb `[kb.<name>.ui]` overrides these for
that kb). The SPA's Settings page can also change these at runtime.

| key | type | values |
|---|---|---|
| `theme` | string | `paper`, `ink` |
| `accent` | string | an accent id from the fixed palette |
| `density` | string | `compact`, `normal`, `spacious` |
| `theme_family` | string | a kbc-theme/1 family id, `[a-z0-9-]{1,40}` (e.g. `kb-classic`). Normally set by the SPA's theme picker via `PATCH /api/settings`; the sibling kb-code daemon's `GET /api/kb/ui` relay reads it so its SPA can follow kb's family. |

## `[indexer]`

Daemon-wide watcher + reconciler tuning. Each key has an env-var
override that wins when set (handy for one-off runs without editing the
file).

| key | type | default | env override | meaning |
|---|---|---|---|---|
| `debounce_ms` | u64 | 400 | `KB_DEBOUNCE_MS` | notify debounce window — how long to coalesce a burst of filesystem events before reindexing. |
| `reconcile_secs` | u64 | 60 | `KB_RECONCILE_SECS` | Periodic full re-walk interval. `0` disables it (the explicit `POST /api/kb/{kb}/reindex` and `kb reindex` still work). Its job is to catch what notify missed (inotify overflow, NFS/FUSE mounts, dropped events). The walk skips emitting `watch.modify` for files whose on-disk mtime matches the last index (producer-side dedup), and the indexer's content-hash pre-gate drops any that slip through, so a no-op pass is near-free and puts ~zero events on the bus. While the source folder is missing or holds no document, or more files are gone at once than are left (more than 10, or at least 3 if no indexed document has its file left), a pass deletes nothing: the documents stay in the index until every file is back or you run `kb reindex --kb NAME --accept-deletes` (`kb status` shows the state). A single file deleted while the daemon watches is not held. PF-I1: a per-kb `reconcile_secs` overrides this for one kb — see `[kb.<name>]` below. The periodic auto-compact ticker follows the same resolved value (per-kb when overridden). |
| `indexer_nice` | i32 | 20 | `KB_INDEXER_NICE` | `nice` value for the `kb-embedder` subprocess (0–19; clamped). 20→lowest priority so embedding yields to interactive work; `0` disables de-prioritisation. Applied at fork so ONNX worker threads inherit it from birth. |
| _(embedder CPU cap)_ | — | `min(4, available cores)` | `KB_EMBEDDER_CPUS` | How many CPUs the `kb-embedder` subprocess (embedding and reranking) may use. Env-only, read from the daemon's environment each time the subprocess is spawned; a value that is not a number is ignored. On Linux the subprocess is pinned to CPUs 0 to n-1, and this replaces an affinity the daemon inherited (`taskset`, systemd `CPUAffinity=`). `0` = no pin: the inherited affinity is kept and the thread count follows it, so use `0` together with your own affinity to choose the CPUs yourself. The cap exists because a small model was slower on all cores than on four on the reference machine. Where SMT siblings have consecutive numbers, 4 CPUs are 2 physical cores: raise the number or set your own affinity. |
| `watch_mode` | string | `auto` | `KB_WATCH_MODE` | Filesystem-watch backend: `auto` (native inotify, with a WSL `/mnt/*` heads-up logged at startup), `native`, or `poll`. Use `poll` for filesystems where native events don't fire — WSL2 `/mnt/*` (DrvFs/9p), SMB/NFS. An unrecognised value logs a warning and falls back to `auto`. The `reconcile_secs` pass is the correctness backstop regardless; lowering it is an alternative to `poll`. |
| _(poll interval)_ | — | `2000` ms | `KB_POLL_INTERVAL_MS` | Re-stat interval for `watch_mode = "poll"` (env-only). Coarse by design — polling re-stats the whole tree; raise it on a large SMB/NFS mount. Ignored under native backends. |
| `indexable_extensions` | table | built-in set | — | v0.24 (X1) — daemon-wide indexable-extension map: bare extension → parse-pipeline name (`"html"` or `"markdown"`), e.g. `[indexer.indexable_extensions]` with `txt = "markdown"`. Absent → the built-in set (`html`/`htm` → HTML, `md`/`markdown` → Markdown). A per-kb `indexable_extensions` overrides this for that kb. A set table is the ENTIRE map (it replaces, not extends, the default). Unknown pipeline names and empty/dotted extension keys are hard validation errors. This configures WHICH extensions parse — the two pipelines are the whole set; it never adds a parser (D1). Shrinking the map does NOT delete already-indexed files (reconcile never cleans present-on-disk files) — remove them explicitly via `kb exclude` / the exclusions API, or delete the file on disk. |

### Path overrides

By default kb uses Linux XDG dirs (`directories` crate): `~/.local/state|config|cache/kb` (honouring `XDG_*`). `KB_HOME` and the per-dir overrides still exist so tests and containers can redirect paths deterministically (highest precedence first):

| env | overrides |
|---|---|
| `KB_STATE_DIR` / `KB_CONFIG_DIR` / `KB_CACHE_DIR` | one dir each (the daemon segment is still appended to the state dir) |
| `KB_HOME` | all three under one root: `<home>/{state,config,cache}` |

These pin paths deterministically — used by the test suite and handy for containers / air-gapped installs.

### ONNX Runtime (embedder)

`kb-embedder` statically bundles ONNX Runtime (`ort-download-binaries`, fetched from a CDN at build time); the resulting binary is self-contained (no `libonnxruntime` at load time, no `ORT_DYLIB_PATH`). For offline/air-gapped builds set `ORT_LIB_PATH=<dir containing libonnxruntime>` (`ORT_LIB_LOCATION` is the deprecated alias; there is no `ORT_STRATEGY` variable in ort-sys 2.x) so the build links a local copy instead of fetching from the CDN. No system onnxruntime is required at runtime.

**`KB_EVENT_BUS_CAPACITY`** (env-only, default `1024`, floor `256`) — sizes the
daemon-wide SSE event bus (both the live broadcast channel and the
Last-Event-ID replay ring). The escape hatch for a corpus large enough that a
single burst of *genuinely changed* files (a bulk edit, a `git checkout` of the
whole tree, an operator `reindex`) exceeds 1024 envelopes and overflows the
channel. No-op reconcile passes don't stress it (they emit ~nothing since the
producer-side dedup above), so most deployments never need this.

```toml
[indexer]
debounce_ms = 250
reconcile_secs = 30
indexer_nice = 10

[indexer.indexable_extensions]
txt = "markdown"
md  = "markdown"
html = "html"
htm  = "html"
```

## `[storage]`

Daemon-wide lance storage tuning — per-connection heap-cache caps and a
minimum interval between index updates. Host-level resource guards,
not per-corpus policy. Every key is optional; an absent `[storage]` section
resolves to the capped shipped defaults below. Each key shares one opt-out
convention: an explicit `0` restores the pre-knob lance behavior.

| key | type | default | meaning |
|---|---|---|---|
| `lance_index_cache_mb` | u64 | 256 | Cap for lance's per-connection index cache (MiB). Lance's own default is **6 GiB per kb connection** (byte-weighted, held for the table's lifetime) — the cap is what keeps a multi-kb daemon's heap bounded. `0` → lance's default. |
| `lance_metadata_cache_mb` | u64 | 64 | Cap for lance's per-connection metadata cache (MiB; lance default 1 GiB). `0` → lance's default. |
| `index_rebuild_min_secs` | u64 | 300 | Minimum interval between two updates of a corpus's full-text indexes, and independently between two updates of a vector (IVF-PQ) index. Updates run in the background once writes pause; no search waits for one. A full-text update removes the rows that are gone and reads the text of new and changed rows only; ranking is the same as after a full rebuild. The first update after a start is not held back, and a start over up-to-date indexes does none. Until an update lands, lance scans the rows the index lacks (flat BM25 for full text, brute force for vectors), so no rows are missed; only typo tolerance has to wait for the index. A vector index exists only on a corpus of 20,000 documents or more (it goes again below 10,000) and is trained anew once it lacks a tenth of them; on a smaller corpus every vector search compares all vectors, which is exact. `0` → update after every pause in writes. |

```toml
[storage]
lance_index_cache_mb = 256
lance_metadata_cache_mb = 64
index_rebuild_min_secs = 300
```

Related maintenance behavior (not knobs): after every successful index
update and after `compact_all`, kb garbage-collects orphaned
`<table>.lance/_indices/<uuid>` dirs — superseded index builds, which lance's
own cleanup removes only with the last version that names them. Only uuid-shaped dirs not referenced by the current
manifest and older than a 60-minute grace window are removed; reclamations
are logged at INFO (`orphan index GC reclaimed …`).

Every write leaves the version before it on disk, with the files only that
version uses. These old versions are deleted once they are 24 hours old: by
every compaction, and every 6 hours on a corpus that needs none. So an old
version stays for 24 to about 30 hours. Deletions are logged at INFO
(`old versions removed`).

A smaller corpus may still have a vector index from an older kb, in up to
thousands of parts. The first start removes it (`vector index removed` at INFO),
and the first compaction then joins the data files it had kept apart. That
compaction rewrites most of the corpus once. Searches are answered meanwhile;
changes to that corpus wait until it is done.

## `[defaults]`

D1 — daemon-wide fallback for any `[kb.<name>]` that omits its own
`embedding_model`. Precedence (highest first): per-kb `embedding_model` →
`[defaults] embedding_model` → the registry default (`bge-small-en-v1.5`).
See [self-host.md → Embedding model](self-host.md#embedding-model--picking-and-switching-d),
and before you change it on indexed corpora
[Changing the model](self-host.md#changing-the-model-of-an-existing-kb): until
`kb reindex` has made the vectors again, those corpora are searched by words.

| key | type | default | meaning |
|---|---|---|---|
| `embedding_model` | string | none | Daemon-wide embedding-model fallback, used when a `[kb.<name>]` omits `embedding_model`. Must match a `kb_core::embed::SUPPORTED_MODELS` entry; an unknown name here is treated the same as unset (warn at boot). |
| `disable_embedder_fallback` | bool | `false` | D2 — suppress the final registry-default fallback. When `true`, a kb with no per-kb AND no `[defaults]` model resolves to `None` (lexical-only search, no embedder subprocess spawned). Useful for tests/CI that skip downloading model weights, or a deliberately no-embedder daemon. |

```toml
[defaults]
embedding_model = "bge-large-en-v1.5"
# disable_embedder_fallback = true   # lexical-only daemons / CI
```

## `[retention]`

v0.24 (R3) — opt-in retention windows for user-data tables. Daemon-wide
(uniform across kbs). Every key defaults to unset = **keep forever**, so
an absent `[retention]` section changes nothing. A set window arms one
background prune task (daily tick + once at boot) that deletes rows
older than `now - window`. Pruning is the documented retention exception
to the history append-only invariant (#8) — never an edit path.

| key | type | default | meaning |
|---|---|---|---|
| `history_days` | u32 | unset (keep forever) | Deletes `history` rows whose `started_at` is older than the window; each pruned visit cascades its child `reading_sections` rows. `0` is a hard validation error (it would delete ALL history on the next tick). |
| `reading_sections_days` | u32 | unset (share parent's lifetime) | Independent, more-aggressive prune of `reading_sections` rows by `last_at`, without touching the parent visit. `0` is a hard validation error. |

Only these two tables are prunable by age. `edges` has no timestamp
column and cannot be time-pruned — dangling edges are swept by the
delete cascade + reconcile orphan pass instead. `reading_places` (one row per
person and document: the place, the furthest point and the read/unread mark)
is kept on purpose: where somebody is in a document does not age, so the
percentage and the state in the lists outlive the pruned visits.

```toml
[retention]
history_days = 365
```

## `[sessions]`

W7 (sessions-rethink R15/LF-1) — daemon-wide (not per-kb; live transcripts
aren't corpus-bound) opt-in config for **Tier-1 live-follow**: the
"transcript IS the presence signal" liveness the `GET /api/sessions/presence`
probe and `GET /api/sessions/{sid}/live` route need. Omit the table (the
default) and Tier-1 is entirely off — every deployment stays byte-unchanged
from before W7: `/presence` answers the stable `{"enabled":false,"live":[]}`
and `/live` 404s. **Host/dev daemon only** — operator decision D-LF1
recommends leaving this unset in prod; the host/dev daemon is where the
operator actually sits during a live session, and mounting
`~/.claude/projects` into a prod container is a deliberate, separate
follow-up decision (never a silent flip). Tier-0 (capture-derived
presence/staleness, `sessionPresence.ts`) needs no config and works
everywhere already.

| key | type | default | meaning |
|---|---|---|---|
| `live_transcripts_dir` | path | unset (Tier-1 off) | Directory holding `<claude-project-slug>/<session_id>.jsonl` live transcripts — point this at `~/.claude/projects` (Claude Code's own transcript dir). `~`/`~/rest` is tilde-expanded at read time; anything else is used verbatim (resolved against the daemon's cwd, like every other path in this file). |
| `live_window_secs` | u64 | `120` | Seconds since a live transcript's last write before the presence probe drops it from the `live` set. `0` is accepted but warned on — it makes every transcript instantly read not-live regardless of recency (unset `live_transcripts_dir` instead to disable Tier-1). |
| `everything_said` | bool | `false` | Keep an index of all that was said in the captured conversations, so that a sentence is found at once, in the middle of a long one too. See below. |

```toml
[sessions]
live_transcripts_dir = "~/.claude/projects"
# live_window_secs = 120   # default; rarely needs changing
# everything_said = true
```

**All that was said (`everything_said`).** The index of a corpus has 32 KiB of a long
transcript, tool output included, so a sentence in the middle can be missed. With this key
the daemon keeps `<state>/<kb>/said.db`: what the person and the agents wrote (no tool
text, no thinking), after the secrets scrub, each message with its turn, who said it and
when. `POST /api/sessions/find`, and with it the page Search, `kb search` and the past
conversations of the page Terminals, takes the lines from it. No capture is opened for
them, so the longest conversation answers as fast as a short one, and no limit of time
hides a sentence that is in it.

- Tool text is not in it. Captures are read for that as before, but only for a moment
  (0.3 s, and none of more than 2 MB) when the words were said somewhere together, and not at all when as many
  conversations as the list shows have the whole phrase: a tool's line stands behind each
  of these. The answer then has `more`.
- It is filled beside everything else, one capture at a time, the newest first, resting as
  long as it works (about 25 minutes for 12,700 captures of 6 GB), and goes on after a
  restart. Until the old ones are in it, the answer is
  `partial` with the lane `said` in `degraded`.
- It follows the captures within seconds: new, replaced, deleted, `kb sessions rescrub`.
  A word that was taken out is also removed from the bytes of the file, at most ten
  minutes later.
- Size: about 1 byte for each byte said, half of it the words and half the text, which is
  compressed: about 140 MB for 12,700 captures of 6 GB.
- A file of another version is thrown away and made again in the background. Until that is
  done the answer says that it is not whole, as on the first day.
- It can be deleted at any time and is made again. It is in no backup. Switched off, the
  next start deletes it. Before you go back to a version without this key, switch it off
  and start once, or delete `said.db*` by hand: that version does not know the file.
- Damaged, it is made again. On a full disk it is tried again every ten minutes, and the
  answer says that it is not whole.
- It has the text of the conversations, so it is as private as they are:
  mode 0600, never on the reader or guest Host.

**Security posture (LF-5):** both routes are **loopback-only, HARD, v1** —
a non-loopback request 403s even with a valid bearer token (stricter than
every other sessions route; `/raw`/`/export`/`/view` force a redaction
floor instead of refusing, since a live transcript is unscrubbed mid-flight
content with no floor that makes it safe to serve remotely). Both set
`Cache-Control: no-store`. See [`docs/http-api.md`](http-api.md)
for the route shapes and `kb sessions read --live`/`--follow` for the CLI's
direct-disk twin (zero daemon required).

**Beat hook environment (`KB_BEAT_PATHS`).** The Claude write-tool beat
(`PostToolUse` on `Edit|Write|MultiEdit|NotebookEdit`) carries the touched
paths so kb-code can show which files an agent is in. `KB_BEAT_PATHS=0` in the
hook's environment removes `detail.tool`, `detail.paths`, `detail.root`,
`detail.project` and `detail.worktree` from every beat (the beat itself is still sent); `KB_BEAT=0`
still kills every beat. There is no daemon-side key: the daemon keeps the
paths in memory only and relative to the repo root the beat named. See
[`docs/live-sessions.md`](live-sessions.md#file-presence).

## `[terminal]`

kb-term — SPA-only terminal API. Absent the table, the feature is off
entirely: every `/api/terms` route answers a bodiless 404, so a
disabled daemon leaks nothing about the terminal tier. The `kb-termd`
runner owns every terminal on the host (tmux, the tap, the responder)
and speaks one-JSON-line RPCs over its unix socket; kb-server is only a
relay and keeps no terminal state except an in-memory ticket table that
is rebuilt empty on every restart. See
[`docs/http-api.md`](http-api.md) for the route shapes and
[`docs/kb-term.md`](kb-term.md) for the architecture, install guide and
security model. If `kb.toml` is mounted read-only into the container, a
config edit cannot be written back through the daemon: edit the host
copy of the file instead.

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | Whether the terminal API answers at all. **Off by default** — set `true` to opt in. |
| `runner_socket` | path | `/run/kb-term/runner/runner.sock` | The `kb-termd` runner socket. `~`/`~/rest` is tilde-expanded at read time; anything else is used verbatim. Almost never set (the socket lives under the `/run/kb-term` bind mount the runner owns) except in tests and split deployments. |
| `ticket_ttl_secs` | u64 | `30` | Single-use WebSocket ticket lifetime in seconds, clamped into `1..=120`. |
| `refuse_token_callers` | bool | `true` | Refuse `Token`/`Legacy` identity callers on terminal routes (see Security posture below). |
| `files` | table | absent | The `[terminal.files]` sub-table (below): which kb receives uploaded files. Absent = off. |
| `max_terms` | u64 | `8` | The most live terminals a launch may leave running. A launch that would exceed it is refused with `429` and problem type `urn:kb:errors:terminal-cap`. The count is the runner's own `list`, excluding terminals whose pane has ended; the check and the spawn run under one daemon-side lock, so concurrent launches cannot both pass. `0` refuses every launch (it is not "unlimited"); a runner error fails the launch closed. Read per request, so an edit applies to the next launch. Each launch attempt writes one audit log line (harness, last cwd component, resume sid, identity, outcome; never prompt text or the full path). |
| `runner_timeout_secs` | u64 | `5` | Base runner RPC deadline (connect+write+read) in seconds, clamped into `1..=60`. Per-op budgets are floors over this base: input ops (paste/keys) use it directly, `list` gets at least 30 s, `enter` at least 15 s, and `launch`/`kill`/`read`/`history` at least 60 s. `exec` waits for the command's own time limit plus 15 s. |
| `exec` | bool | `false` | Whether the operator may run the commands of an answer on the terminal's host from the web app, in a small terminal of their own (the routes below `/api/terms/{id}/runs`, see [kb-term.md](kb-term.md#running-the-commands-of-an-answer)). It also opens the older `POST /api/terms/{id}/exec`, which the rest of this row describes: one command line without a terminal. The runner starts it with `sh`, `bash` or `zsh` in the terminal's launch directory, outside the agent, with no terminal and no stdin. **Off by default.** With it on, the operator can run any command on the host from the web app, under the same gate as the terminal itself. It needs `enabled` too. Off, the route answers 404 with problem type `urn:kb:errors:terminal-exec-disabled` and the runner is never asked. The limits are fixed: one line of at most 2000 bytes with no control, invisible or text-direction characters, a time limit of 30 s by default (1 to 120 s per request), 256 KiB of output, two commands at a time per runner. The command and its output are never logged, never put on an event and never stored; one log line carries the terminal id, the command's length, the outcome and the duration. Read per request. `GET /api/identity` reports it as `terminal.exec`. |
| `move_in` | bool | `false` | Whether the page of an idle Claude Code or omp session that runs outside kb has the button **Move here** (`/api/terms/move/{sid}`). **Off by default**, for each machine. With it on, kb asks a program that it did not start to end, after a yes in the page, and goes on with its session in a terminal. Off, the routes answer a typed 404 and the runner is never asked. It needs a `kb-termd` that lists `outside_end`; without one the button is not shown. See [Move here](kb-term.md#move-here). |
| `browser` | bool | `false` | Whether the page may show the hidden browser of an agent and let the operator take it over. **Off by default**, needs `enabled`, and the runner has a switch of its own (`KB_TERM_BROWSER`). `GET /api/identity` reports it as `terminal.browser`. Without a runner that has the browser too, the key shows nothing. See [The shared browser](kb-term.md#the-shared-browser). |

The `[terminal]` section, `[terminal.files]` included, is locked against the
callers it keeps out: a `PUT /api/config` from such a caller that changes any
key of it gets 403 `urn:kb:errors:terminal-config-locked` with nothing
written. See [Who may change a key over HTTP](#who-may-change-a-key-over-http).

```toml
[terminal]
enabled = true
# runner_socket = "/run/kb-term/runner/runner.sock"  # default; rarely set
# ticket_ttl_secs = 30     # default; 1..=120
# refuse_token_callers = true
# runner_timeout_secs = 5  # default; 1..=60
# max_terms = 8            # default; 0 refuses every launch
# exec = false             # default; true lets the operator run commands on the host
# move_in = false          # default; true lets a page end an idle session outside kb and go on with it here
# browser = false          # default; true shows the browser of an agent
```

Limits that are not `kb.toml` keys: the runner's own settings (the quiet
interval before `enter` presses Enter, 400 ms by default, and its 5 s
give-up; the default grid; the cell pixel size) are `kb-termd` flags with
built-in defaults, and so are the two of the plan limits: `--usage-limits`
(environment `KB_TERM_USAGE_LIMITS`, default `true`; `false` never runs omp)
and `--omp-bin` (`KB_TERM_OMP_BIN`, default: `omp` on the runner's `PATH`, then
`~/.local/bin`). Whether a program in a terminal may open a window on the desk
of that machine is `--desktop-windows` (`KB_TERM_DESKTOP_WINDOWS`, default
`true`; see [Windows on the desk](kb-term.md#windows-on-the-desk)). The shared browser
has `--browser` (`KB_TERM_BROWSER`, default `false`), `--browser-bin`
(`KB_TERM_BROWSER_BIN`) and `--browser-max` (`KB_TERM_BROWSER_MAX`, default `4`);
`kb-term doctor` says which one was found or what is missing. How many heavy jobs run at once (`kb-term turn`, one by
default) is `KB_TERM_TURNS`, or a number in `~/.local/share/kb-term/turns`.
These are fixed constants: the 48-socket cap, the
32 KiB paste cap, the 8 MiB picture cap (`/upload`), the 32 MiB per-file
cap for `/files`, `/file` and Keep (moved in chunks of at most 8 MiB), the
per-session upload area of 256 files (an older runner: 64) / 128 MiB, the
files corpus quota of 2 GiB (the sum of stored originals; over it the kb copy
is skipped with reason `quota`), the 4 KiB Keep request body, the 8 KiB exec request body, the 80 KiB body of a run,
the 16 KiB prompt-queue body (100 items per project, 64 projects) and the
64 KiB command-catalogue body.

### `[terminal.files]`

Where the terminal Files feature stores uploaded files. Each file is
written as a verbatim `.kbblob` original (never indexed or served as an
artifact) plus a small stub artifact beside it that carries the metadata
and, for text-like content the operator opts to index, an HTML-escaped
copy. Absent the table (or with a blank `kb`), the feature has no corpus
and is off.

A Markdown or HTML document kept from the page of a session (**Left in the
folder**) is stored as itself, below `kept/`, and is indexed and searched like any
document of a corpus.

A file uploaded through `POST /api/terms/{id}/files` is also stored here when
`kb` is set (a `skipped` answer says why when it is not); the upload itself
still succeeds without it.

| key | type | default | meaning |
|---|---|---|---|
| `kb` | string | unset (off) | Name of the `[kb.<name>]` corpus that receives the files. It must exist (a missing name is a hard config error) and its source directory must be a writable mount. |
| `browse_roots` | array of absolute paths | `[]` (off) | Extra directories, on the machine that runs the runner, that the Files tab may browse and download from beside the terminal's launch directory. At most 8; each must be absolute, not `/`, with no `.` or `..` component, and unique after trailing slashes are dropped (any violation is a hard config error naming the key). Each entry is resolved with `realpath` by the runner when it is opened, and a root that no longer exists answers `not-found`. The Files tab shows a "Location" switcher only when the list is non-empty, and only the basename of an extra root is ever sent to the browser. Read-only: uploads still land in the upload area. |
| `federated` | bool | `false` | Whether the files corpus joins federated reads. By default it is left out of `scope=all` search and of the `/api/context` pack, the way transcripts are left out of default search, so stored files do not show up in everyday results. A request that asks for it still gets it, by its name (`kb=<name>`) or, in a search, by its kind (`holds=files`, as the Search page does), `scope=one` on the kb is unchanged, and the skip is never a `degraded[]` entry. `true` treats it like any other corpus. Recall is unaffected: it only reads corpora with a `memory_scope`. |

```toml
[terminal.files]
kb = "files"
browse_roots = ["/srv/shared/reports"]
# federated = false   # default; true puts the files corpus in every scope=all result
```

The runner applies a fixed hard deny list on every root except the per-session
upload area (`up`): it never serves a file whose name starts with `.env`
(`.env`, `.env.example`, `.envrc`, `.env-prod`, `.environment`) or ends with
`.env`, anything below a directory named `.env`, `*.pem` or `*.key` files
(extension compared ASCII case-insensitively), a file named `id_*` that does not
end in `.pub` and sits below a `.ssh` directory component, or anything below an
`objects` directory at any depth under a `.git` component. `.env.example` stays
denied: the rule fails closed. This covers the launch directory too, and
the per-file diff (`GET /api/terms/{id}/diff`), since a diff body is file
content. A denied read is a typed `denied` refusal (403); listings omit such
entries and count them in `skipped` (the list of changed files,
`GET /api/terms/{id}/changes`, in `unnamed`); a denied path that does not exist is
still `denied` (no existence oracle). Keep from the launch directory goes
through the same check, so those files cannot be copied into the files corpus.

**Roots inside `.ssh` or `.git` are refused.** The denies look at the path
components below the root the runner opened, so a root that is itself a key or
object directory would make its files look ordinary. The runner therefore
resolves each configured root with `realpath` (a symlink into such a directory
counts) and refuses one whose real path has a `.ssh` or `.git` component with a
typed `denied` answer (403) when the root is opened. A root that merely
contains a `.git` directory below it (an ordinary project) is allowed, and its
`.git/objects` stays denied. The launch directory is not checked this way.
Extra roots are download-only in the SPA (no Keep, no Paste).

The runner and the daemon deploy separately: a runner older than this key
answers a browse request (only a request that carries a `browse:` root sends
the list) with 501 `urn:kb:errors:terminal-runner-too-old` ("update the
runner") and still serves the launch directory. Only the old runner's own
refusal maps to it (the unknown field `browse_roots`, or the pre-browse-root
"root must be `cwd` or `up`" wording, and only when the request sent roots);
any other `bad-request` from the runner stays a 400 with the runner's message.

Deploy notes for the files corpus: the `[kb.<name>]` source directory must
be a **writable** mount (a read-only one makes every store answer `failed`),
the daemon user must own it, and it is a normal corpus in every other
respect, so give it the quota and backup treatment any corpus gets. Keep
from the working area copies a file only on the operator's explicit click;
its content is indexed only when "index content" is ticked, and then it is
HTML-escaped and secrets-scrubbed first.

### `[terminal.pause]`

Pause to free memory (BPH-S2). Under memory pressure the daemon can pause
idle harness terminals: it stops the harness through its own exit steps,
records why, and later resumes the SAME terminal id by hand from the hub
(`POST /api/terms/{id}/resume`). Nothing is ever resumed automatically,
including after a reboot, and nothing limits how many terminals you may open
or gates a launch. `[terminal.pause]` is a sub-table of `[terminal]` (the
`pause` key of `TerminalSection`) and only takes effect when
`[terminal] enabled = true` and the runner is new enough to answer the
`memory`, `pause` and `ended` ops (an old runner answers `runner-too-old`;
nothing else changes).

`mode` is read on EVERY tick, so flipping it is a kill switch with no restart.
Every figure is clamped into the range shown; out of range reads as the
nearest bound.

| Key | Default | Range | Meaning |
|---|---|---|---|
| `mode` | `"off"` | `off` \| `dry_run` \| `on` | `off` pauses nothing and only says when memory runs out; `dry_run` records and announces what it WOULD pause and never stops a terminal; `on` pauses. Anything else reads as `off`. |
| `idle_secs` | 1800 | 300-86400 | A terminal must have been quiet this long to be eligible. |
| `idle_floor_secs` | 600 | 300-`idle_secs` | The floor the idle requirement escalates down to after `escalate_secs` of unrelieved pressure. |
| `escalate_secs` | 300 | 30-3600 | How long pressure must stay tight before the idle requirement drops to the floor. |
| `arm_psi` | 30 | 10-75 | Memory-stall level (PSI `full avg10`, percent) that arms the policy. |
| `arm_hold_secs` | 15 | 5-300 | How long an arm condition must hold. |
| `arm_swap_pct` | 70 | 40-75 | Swap-used percent that arms the policy together with low available memory. |
| `arm_avail_mib` | a quarter of the memory, 6144 at least | 512-65536 | Available memory below which high swap arms. The host's killer acts when most of the memory AND most of the swap are used; on a big machine that is many GiB before the memory is gone. |
| `release_psi` | 10 | 1-`arm_psi` | PSI below which the policy calms. |
| `release_swap_pct` | 60 | 20-`arm_swap_pct` | Swap-used percent below which the policy calms. More is calm too while more memory than `arm_avail_mib` is available. |
| `release_hold_secs` | 60 | 10-1800 | How long calm must hold before the state returns to calm. |
| `settle_secs` | 45 | 10-3600 | The gap after one act before the next (so the effect of a pause is seen first). |
| `max_per_hour` | 6 | 1-60 | The policy's acts per hour (dry-run acts count). |
| `boot_grace_secs` | 600 | 60-3600 | After a daemon start the policy waits this long before acting. |
| `warn_secs` | 20 | 0-120 | The warning window between "planned" and the stop; Keep, input or activity cancels it. 0 pauses at once. |
| `stop_grace_secs` | 20 | 5-60 | Time the harness gets to exit on its own before a forced stop. |
| `min_gain_mib` | 512 | 64-65536 | A pause must free at least this much to be worth doing. |
| `viewer_quiet_secs` | 300 | 30-3600 | Reserved: the runner's viewer guard is now "any viewer attached", so this key no longer changes a pause. |
| `input_quiet_secs` | 300 | 30-3600 | The runner refuses a policy pause (and a draft counts) while input arrived this recently. |
| `resume_immunity_secs` | 3600 | 300-86400 | A resumed terminal is not paused again for this long. |
| `retention_days` | 14 | 1-365 | How long a paused or ended record stays before it is swept. |
| `notify` | `true` | bool | Show the web app's notifications about pausing: a paused session, a stop by the out-of-memory killer, `Would pause`, and nothing idle to pause. The `term.pause` events are sent either way. |
| `reclaim_cache` | `false` | bool | Reserved; no effect. |
| `prekill_hook` | `false` | bool | Reserved; no effect. |

The policy only ever pauses a terminal whose harness session is VERIFIED
bound and observed, whose human is the holder (waiting or cold), that has no
blocked question, no draft, no dispatch act in flight, no background work
(Claude reports a count today; a harness that reports none is never paused),
that is not pinned with Keep and can be resumed. The ledger lives in the
daemon-wide state member `term-pauses` (`<state>/term-pauses/ledger.jsonl`),
included in `kb backup` and `kb restore`.

### Plugin environment for the terminal (not `kb.toml` keys)

These are read by the kb-memory plugin's hooks on the machine that runs the
harness, so they go in the harness's own environment (for Claude Code, the
`env` block of its user settings), never in `kb.toml`. The daemon has no
matching key.

| variable | default | meaning |
|---|---|---|
| `KB_TERM_DAEMON_URL` | unset | The daemon that serves the terminals, when it is not the one with the memories: beats go to both, asks, permission requests, words in progress, `kb dispatch`, `kb tell`, `kb idea` and `kb group` to this one only. Loopback only. Set it in the runner's environment. See [Terminals on a daemon of their own](kb-term-install.md#terminals-on-a-daemon-of-their-own). |
| `KB_TERM_TOKEN_FILE` | unset | Absolute path of a file whose first line is the token of that daemon. Only for one that does not see its callers as loopback (a container). |
| `KB_CAPTURE_LIVE` | unset (off) | `1`/`true`/`yes` turns on mid-session captures: a throttled capture on tool use and compaction, plus ONE interval-bypassing, debounced capture when a `blocked` beat arrives, so a pending question reaches the Conversation and needs-you views. Off by default in the public plugin; each capture costs a re-embed and reindex. |
| `KB_CAPTURE_MIN_INTERVAL_SECS` | `240` | The throttle between mid-session captures (the blocked capture bypasses it). |
| `KB_CAPTURE_BLOCKED_DEBOUNCE_SECS` | `20` | Per-session debounce of the blocked-beat capture. |
| `KB_CAPTURE_DETACHED_BUDGET_SECS` | `120` | CAPFIX: wall budget of the detached capture worker (the mid-turn trigger and Stop's hand-over), independent of the 20 s hook deadline. A timeout is recorded as a failed/timeout outcome. |
| `KB_CAPTURE_LOCK_WAIT_SECS` | `8` for Claude's Stop hook, `60` for the omp capture hook | CAPFIX: how long a Stop that captures synchronously waits for the per-transcript capture lock before handing its payload to a detached worker instead of dropping it. |
| `KB_CAPTURE_STOP_DETACH` | unset | Whether the end of a turn returns before its capture has landed. Unset: only when a person is at the session (Claude Code sets `CLAUDE_CODE_SESSION_ATTENDED=1`; omp has a UI); a headless run waits. `0` always waits, `1` never does. omp waits 15 s at most. |
| `KB_CAPTURE_CLAUDE_SEGMENTS` | unset (on) | CAPSEG: `0` turns Claude segmented capture off: a transcript past one segment is captured whole by the single `kb sessions capture` call and one over the 48 MiB cap is refused (the CAPFIX behaviour). On by default; the omp adapter has its own `KB_CAPTURE_SEGMENTS`. |
| `KB_CAPTURE_SEGMENT_BYTES` | `16777216` | The raw byte target of one segmented-capture part, for both Claude (CAPSEG) and omp: a transcript larger than this is cut into a chain of parts, each under the 48 MiB capture cap by construction. Tests lower it. |
| `KB_DOCTOR_CAPTURE_LAG_SECS` | `1800` | CAPFIX: `kb doctor --hooks` WARNs when a turn that finished after a session's last ok capture has waited for a capture longer than this; a turn still running does not count (transcripts idle for 24 h are ignored). |
| `KB_SAVE_CHECK` | unset (on) | `0` stops the check, once per turn, whether omp or Claude Code still saves the session to its own file. |
| `KB_SAVE_RECHECK_SECS` | `20` | omp only: a file that lacks the newest entry is looked at again after this long before anyone is told. |
| `KB_UNSAVED_DIR` | `~/.cache/kb/unsaved-sessions` | Where kb keeps its private copy (mode 0600) of a session omp stopped saving. `$KB_CACHE_DIR/unsaved-sessions` when that is set. |
| `KB_STATUS_MIN_INTERVAL_SECS` | `5` | Floor between `status` beats (model, context %, cost, mode, branch); a status is sent only when it changed. |
| `KB_STATUS_REFRESH_SECS` | `120` | An unchanged status is re-sent this often so the daemon's in-memory row stays fresh. |
| `KB_BEAT_STATUS` | unset (on) | `0` turns every status send off (the statusLine tee, its companion and the omp extension). `KB_BEAT=0` still stops all beats. |

The statusLine tee wrap and the omp extension are described in the plugin's
hook README; the operator steps are in
[`docs/kb-term-install.md`](kb-term-install.md#host-steps-for-the-web-terminal-2-features).

**Security posture** (the full model is in
[`docs/kb-term.md`](kb-term.md#security-model)). Terminal routes are
SPA-only, behind `enabled = false` by default. Every route needs an exact `Origin` (absent fails
closed; only the configured parent Origin or a same-host Origin passes
— artifact-subdomain origins never do, even on GETs), and every POST
needs an `X-Kb-Intent: terminal` header. The WebSocket upgrade needs a
single-use short-lived ticket minted by an authenticated POST, written
only into the mint response body. The loopback bypass does NOT apply —
agents run on loopback, so admission by the bearer gate is necessary
but never sufficient. Terminal bytes and pictures are unscrubbed and
never leave this gate; the CLI and agents never call these routes (there
is no CLI verb). A config edit restarts the daemon in-process (invariant
#13), so a new `runner_socket` or timeout applies to the very next
request; open terminal sockets close with code 1012 (the holders, tap and
runner are untouched) and a ticket never survives that restart. `refuse_token_callers`
proxy caveat: where a reverse proxy injects the shared token into every
request (e.g. a "kb-inject-bearer" style layer), the identity ladder
(registry token > trusted-hop header > legacy token) resolves an
Authelia `Remote-User` request to `header` only when that header is
present on the request. Before enabling, verify once on the real
deployment via `GET /api/identity` (`identity_source`); `refuse_token_callers
= false` is the escape hatch when the SPA resolves to a token source
anyway. With `KB_ALLOW_NO_AUTH=1` and no token, a caller that is not on
loopback can use the terminal only when a trusted proxy (loopback, or listed
in `[server] trusted_proxies`) sends the identity header. Without that header
every terminal route answers 403, whatever `refuse_token_callers` says.
This is a convention gate for light security, not a hard
boundary: a local non-browser client can forge both the `Origin` and
the intent header.

## `[dispatch]`

The agent-control dispatch tier: a daemon-wide, append-only ledger
(`kb-dispatch/1`, at `<state>/dispatch/ledger.jsonl`) that records every act
one session or the operator directs at another session, plus what acts on it:

- the `/api/dispatch` routes (board, send, resume, stop, reply, interrupt,
  start, standing rules) and the delivery service that pastes into a session's
  kb-term terminal;
- the `kb dispatch` CLI: `ls`, `show`, `rules`, `wait`, `send`, `resume`,
  `stop`, `reply`, `ask`, `interrupt`, `permit`, `answer`, `claim`, `report`,
  `new` and `watch`;
- the consent flow: an act an agent directs stays `pending-operator` until the
  operator approves it (an interrupt always does, whoever asks);
- the `kb-ask.sh` and `kb-perm.sh` hooks (the kb-memory plugin) behind
  `ask_hook` and `permission_hook`;
- the omp claim and report seam, through which an omp session outside kb-term
  takes its own acts and reports their end.

The whole tier answers a bodiless 404 while `enabled` is off, the way
`[terminal]` does.

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | Whether the dispatch tier is on. Absent or `false` = off. |
| `token_agents_free` | bool | `false` | Whether an agent that reaches the daemon from another address with a token may act without the operator's tap. Off: its `start`, `send`, `reply` and `resume` always wait in Needs you, whatever session it names, because kb cannot tie that session to the caller. On: the same rules apply as for an agent on the daemon's own host, so the session must still hold a terminal the runner vouched for. See below. |
| `ask_hook` | bool | `false` | Answer a Claude `AskUserQuestion` from outside the terminal: the `kb-ask.sh` PreToolUse hook (kb-memory plugin) records the question, waits a short bounded time for an answer from the Dispatch board or `kb dispatch answer`, and otherwise leaves the native dialog in charge. Needs `enabled`; both off = the routes answer a bodiless 404 and the hook prints nothing. |
| `ask_wait_secs` | int | `20` | The longest the hook waits for an answer, in seconds (clamped to 1..=120). The wait happens BEFORE the native dialog can appear, so every second here is a second the person at the terminal waits when nobody answers elsewhere: keep it short. The hook's own `KB_ASK_WAIT_SECS` can only lower it. |
| `permission_hook` | bool | `false` | Whether the Claude permission hook (`kb-perm.sh`) may queue permission requests in Needs you. Needs `enabled` too. Off: the hook routes answer a bodiless 404 and the hook prints nothing, so the native dialog is the only path. The operator's standing permission rules (`POST /api/dispatch/rules`, at most 24 hours each, exact or prefix, never glob) ride the same switch: with it off the rule routes answer a bodiless 404 too. The omp extension honours the same key through the daemon's answer (nothing is posted unless the daemon says it is on) plus two env off-switches, `KB_PERM=0` (shared with the Claude hook) and `KB_PERM_OMP=0`; `KB_PERM_WAIT_SECS` bounds its wait as for Claude. `KB_PERM_POLL_SECS` (1..5, default 1) is a test-only knob for the extension's poll interval. |
| `keys_fallback` | bool | `false` | The keys fallback for a blocked permission dialog that has NO hook request (the hook is off, lost or the harness has none): the Dispatch board shows an Allow once / Deny card and, on the operator's tap, the daemon writes ONE single-use key into the session's kb-term terminal. Needs `enabled` too. Off: `GET /api/dispatch/keys-offer` and `POST /api/dispatch/keys-answer` answer a bodiless 404 and the board shows no key buttons. The key map is a closed table in code per harness and harness version family (Claude Code 2.1 on the Bash tool only; never an always-allow, don't-ask-again or auto-mode option) and the daemon needs the harness version, which it reads from the session's live transcript (`[sessions] live_transcripts_dir`): without a readable version no key is sent and the card says so. Never used while a hook request for the same session is pending. No CLI verb. |
| `draft_guard` | string | `"clear"` | What delivery does about an operator's unsent draft in the target terminal. `clear` (the default, and the behaviour of every earlier release): one Ctrl-U before every paste, so a draft is discarded. `hold`: while the daemon's own relay saw operator input for that terminal (browser keystrokes over the terminal WebSocket, or the composer's paste, Enter and keys routes) in the last 20 seconds, the daemon sends nothing to it (no Esc, no Ctrl-U, no paste); the act stays `queued` with the reason `held:operator-typing` on the board and in `kb dispatch show`, and is retried every second and at the target's turn end, expiring at the usual 15 minute queue TTL. Pane text is never read. Blind spot: typing from a client that does not go through kb (an ssh tmux attach) is not seen. Answer keys, kill and launch are never held. Any other value means `clear`. |

```toml
[dispatch]
enabled = false
token_agents_free = false
ask_hook = false
ask_wait_secs = 20
permission_hook = false
keys_fallback = false
draft_guard = "clear"
```

An agent acts without a tap only inside its own chain, and only from a session
that holds a kb-term terminal the runner vouched for. A session in any other
terminal can still ask: the act waits for the operator.

A daemon in a container needs one more decision. The agents on its own host
reach it through the container bridge, so they look like token callers from
another address and every act of theirs waits. Set `token_agents_free = true`
to give them the ordinary rules back. The daemon then trusts every holder of
the token to name its own session honestly, so turn it on only when the token
stays on that host. The runner socket must be mounted into the container as
well: without it no session can be verified, and every act waits.

The ledger directory is part of the daemon-wide state that `kb backup`
carries and `kb restore` returns (with the slates and the terminal prompt
queues), and `kb reset` leaves it alone. Text in a row is stored
secrets-scrubbed and capped at 32 KiB; every other caller-supplied free
string (ids, harness names, reasons, tool names) is scrubbed the same way and
capped at 256 bytes, refused rather than truncated; raw text is never written.

## `[reader]`

Reader links: a **second trust boundary** beside the operator tier, for a
browser that cannot run the SPA (an e-ink reader) and for sharing a view
without handing out the operator bearer. It is read-only, with TWO opt-in
exceptions: a token granted comments may comment and reply (see "Comments"
below), and a token that reads as a user shows and changes that user's reading
state (see "Reading state" below). **Off by default**; with no
`[reader]` section, or `enabled = false`, nothing is mounted and the reader
Host is just an unknown Host.

When enabled, ONE dedicated Host serves hand-rendered, sanitised
pages (a home page, corpus lists, keyword search, documents in pages, their
contents and comments) to anyone holding an unguessable link token in the
URL path, `https://reader.example.com/r/<token>/`. A token names corpora and
its grants: it is no identity, never reaches `/api`, and no header
(`Authorization`, `X-Kb-Token`, `Remote-User`) is read on that Host. The user a
token may read as is only a key into that user's reading state. The
reader Host is refused on `/api`, `/capture` and `/metrics`, and is never the
SPA shell. The only header read for identity is none; `Cookie` is read for
display preferences only, and `Origin`/`Sec-Fetch-Site` only to refuse a
foreign form post. This is a deliberate, narrow amendment to the
one-trust-tier rule (README Non-goals, invariant #4), not an ACL inside the
operator tier.

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | Master switch. |
| `hostname` | string | `""` | The Host the reader answers on, a bare label such as `reader.example.com` (no scheme, port or path). Required when enabled. It must not appear in `[server] hostnames`, equal the `parent_origin` host, sit under `artifact_host_suffix`, or be a loopback name: the operator surface and the reader surface never share a Host. |
| `corpora` | list of kb names | `[]` | The CEILING: the only corpora any token can ever read. An explicit allowlist, never a deny list; empty = nothing. Each token's own list is intersected with it. |
| `tokens_dir` | path | `""` | Directory holding one small JSON record per token (`<id>.json`: id, label, SHA-256 of the token, corpora, created, expires, revoked, and the comments and `reads_as` grants when set). Empty = `<state>/reader-tokens/`. `kb reader` writes it (tmp + fsync + atomic rename); the daemon re-lists it at most every 5 seconds and re-reads on a changed inode/mtime/size, so a revocation takes effect within about 5 seconds. A missing directory is an empty store; an unreadable directory, or ANY record that cannot be read or parsed, makes the daemon DENY EVERY TOKEN until it is repaired (fail closed). Records are world-readable on purpose (a hash of a 256-bit value plus a label) so a daemon running as another uid, in a container, can read them. When the CLI and the daemon are on different hosts or containers, share a DIRECTORY by bind mount: a single bind-mounted file keeps pointing at the old inode after a rename and a revocation would silently not apply. |
| `page_size` | int | `30` | Titles per page on the corpus list (1..=200). |
| `max_doc_bytes` | int | `400000` | A document larger than this (checked on the raw file, before parsing) shows a "too large for this reader" stub instead of being rendered (1..=5000000). |
| `rate_per_minute` | int | `60` | Requests per minute per token before 429. A page turn with a reading grant costs two (the form and the redirect), and so does opening a document at its place. |
| `fail_per_minute` | int | `10` | Failed token presentations (a well-shaped token that is wrong, expired or revoked) per minute per client address before another failed one is answered 429. Stray requests on the Host (`/favicon.ico`, scanners, wrong methods) cost nothing, and a token that validates is never refused by this budget. The client address is the TCP peer, or the real client from `X-Forwarded-For` only when the peer is a `[server] trusted_proxies` entry; loopback gets no bypass. |
| `default_expiry_days` | int | `90` | Lifetime `kb reader issue` applies without `--expires`. |
| `max_expiry_days` | int | `365` | Longest lifetime `kb reader issue` accepts. Hard maximum 365 whatever is configured. |
| `comment_corpora` | list | `[]` | Corpora in which a token carrying the comments grant (`kb reader issue --comments`) may read public comments, add comments and replies, and resolve or reopen its own. An explicit allowlist; every entry must also be in `corpora`. Empty = no reader link can see or write a comment, whatever its record says. See "Comments" below. |
| `comments_per_hour` | int | `20` | Comments and replies, counted together, that one token may add per hour (1..=600). |
| `reading_users` | list of usernames | `[]` | Usernames a link may read as (`kb reader issue --reads-as USER`). Such a link shows and changes what that user has read, in every corpus it names that has `reading_progress` on. Write the name as `kb whoami` prints it for that person: lower case, and never one that ends in `@reader` or `@guest`. Empty = no link shows or records anything about reading. See "Reading state" below. |
| `frame_ancestors` | list of origins | `[]` | Origins whose pages may show the reader in an `<iframe>`, such as an e-reader's own page (e.g. `http://reader.local:8765`). At most 4 exact origins, `http://host[:port]` or `https://host[:port]`: lower case, no path, no trailing slash, no wildcard. Empty = no page may frame the reader. See "Inside another page" below. |
| `unsafe_allow_personal_corpora` | bool | `false` | Waive the NAME, default-category, terminal-files and `/capture` refusals below. It does NOT waive the floor: a corpus with `memory_scope` set, and any row in a `memory*` category, is never served, whatever this says. Leave it off. |
| `acknowledge_capture_corpora` | list of kb names | `[]` | Corpora that are the `/capture` destination (`[server.capture] default_kb`, or the first configured kb when unset) AND that you knowingly expose. A capture target receives whatever a phone shares, so it is refused unless named here. |

```toml
[reader]
enabled = true
hostname = "reader.example.com"
corpora = ["docs", "notes"]
# tokens_dir = "/var/lib/kb/reader-tokens"
```

**Invalid configuration leaves the reader unmounted.** Besides config
validation (which gates a reload), the daemon re-runs the `[reader]` checks at
boot: any hard problem other than a single refused corpus (a bad or shared
hostname, an out-of-range number, an empty `corpora`, a `comment_corpora`
entry that is not also in `corpora`, a `reading_users` entry that is not a
valid username, a `frame_ancestors` entry that is not an
exact origin) means the reader is not mounted
and the Host behaves as an unknown one; a refused corpus is just left
out of the ceiling. Both are logged at WARN.

**Corpora that are always refused** (at config validation AND again when the
daemon boots and on every request): a corpus with `memory_scope` set, a name
starting `memory` or `sessions`, a `default_search_category` starting with
`memory`, the `[terminal.files] kb` upload corpus, and the `/capture`
destination unless acknowledged above. A row in a `memory*` category is also
never listed, searched or shown inside an otherwise allowed corpus.

**Tokens.** `kb reader issue --label ereader --kb docs,notes [--expires 90d]`
prints the link once (`kbr_` + 32 random bytes, base64url); only its hash is
stored. `kb reader list` shows id, label, state, expiry, whether the token may
comment (`COMMENTS`), the user it reads as (`READS AS`) and corpora and never a
secret; `kb reader revoke <id>`
ends one. `kb reader issue ... --comments` mints a token that may also read and
add comments, and `--reads-as USER` one that keeps that user's reading state.
`kb reader set <id> --comments on|off` and `--reads-as USER|off` switch either
for an already-issued token without re-issuing it (the daemon applies it within
about 5 seconds). A grant that could have no effect is refused: none of the
token's corpora is in `comment_corpora`, the user is not in `reading_users`, or
none of the token's corpora records reading. There is no HTTP endpoint that
mints or revokes a token. Use one token per device, with a short expiry: a
lost device holds a working bookmark until it expires or is revoked.
The daemon records each token's last use (at most one write a minute) in
`reader-last-used.json` in ITS state directory, never in `tokens_dir`, and `kb
reader list` shows it as LAST USED. It also logs one INFO line per authorised
request carrying the token id (never the token), route, kb, client and status,
and one INFO line, with the id and `revoked` or `expired`, when a token that
was once issued is presented after it died. A record whose `expires` is more
than 365 days after its `created` is refused by the daemon (and denies the
whole directory, like any corrupt record), not only by the CLI.

**What the reader serves.** Every route is listed in
[http-api.md](http-api.md). With no grant beyond its corpora a link gets:

- Home: the allowed corpora with counts and the 20 most recent documents.
- The list of a corpus, newest first, in pages of `page_size`. The 12 most used
  tags stand above it, and one tag at a time cuts the list (`?tag=`). A tag the
  corpus `[outbound]` rules would rewrite is neither offered nor accepted, and
  neither is one that is also the name of a folder above its document: the
  indexer takes such names as tags when a document declares none.
- Keyword search in one corpus (20 hits) or in all of the link's (10 hits per
  corpus, each corpus under its own heading, because the scores of two indexes
  cannot be compared). `q` is capped at 200 characters; see "Search" below.
- A document in pages ("Pages" below) and its contents, the headings with the
  page each is on.

The comments grant and the reading grant add to these pages and bring the only
routes that accept a POST. Every page is also served without its trailing
slash, and every link on a page is relative and computed from the depth it was
served at, so one bookmark keeps working.

Every refusal (bad, expired or revoked token,
wrong method, unknown path, a corpus outside the grant, a missing document, a
token that grants nothing right now, `/healthz` on this Host, a request
whose grant is missing, somebody else's comment) is ONE
byte-identical empty 404. The other statuses are 303 (a preference change, a
document opened at its place or at the heading a link names, and every form
that worked), 429, and a bare 500 when a corpus listing or a store fails; and,
ONLY to a token that holds the grant of the form, a bare empty 408 (a body that
did not arrive in time; no page) and the 409, 413, 422 and 429/500 pages of the
comment forms. A document too large to keep (below) is an empty 413. A
slash-less `/r/<token>` page links relatively and so
carries the token in its own link targets; that is by design and the token
never appears in a response header.

**Pages.** A document is shown in pages of about 700 words, cut on the server.
The cuts depend only on the document, not on the text size or the article view,
so page 4 is the same page on every device. A new page starts at a chapter or
section heading once there is enough on the page, and otherwise before the
block that would pass 700 words. Paragraphs, and table rows joined by a
`rowspan`, are never cut. A list goes on with the next number, a table repeats
a short header, and code is cut every 60 lines. A heading is not left alone at
the foot of a page. What cannot be cut makes a longer page; no text is dropped.
A link to a heading leads to the page that heading is on, also from another
document.

**Reading state.** Off by default, and three things must agree before a link
shows or records anything about reading: the username in `[reader]
reading_users`, the token's own `reads_as` (`kb reader issue --reads-as`, `kb
reader set`), and the corpus's `reading_progress`. Where one is missing,
documents still come in pages, but Next is a plain link and nothing about
reading is recorded or shown.

```toml
[reader]
reading_users = ["alice"]
```

A link that reads as `alice` shares one state with her web app, in both
directions: what is read on the e-reader is read in the Library, and a document
opens on either where she stopped on the other. (Within 30 minutes of a visit
the web app restores its exact scroll position, unless she has read on in the
document on the e-reader since that visit began; then it opens at her place.)

- Home shows what to go on with (the page and the minutes left), new answers to
  her comments when the link may comment too, the documents that came in since
  her last visit and are not opened yet, and the number of unread documents per
  corpus. "Last visit" is her newest visit, in the web app or on the reader,
  that ended more than four hours ago.
- Lists show Unread, the percentage or Read, and can be cut to unread, started,
  read or changed (`?show=`). Changed means that the file is newer than the last
  time she opened it.
- **Next** and **Finished** mark the page she leaves as read and move her place;
  Finished, on the last page, makes it 100%.
  Previous, the contents and links do neither. Going back is therefore free;
  Next from an earlier page moves the place there, and the furthest page stays
  one tap away.
- **Mark as read** and **Mark as unread** set the state by hand. Unread also
  takes the place back to the start; the next page turn clears it. Turning
  pages in a document marked read does not un-read it.
- Opening a document records a visit, as the web app does, and moves neither
  the place nor the percentage. A document that was only opened counts as
  started, at 0%.
- When a document changes, the place is found again by its heading, or by its
  percentage when that heading is gone. A change never un-reads a document; its
  page says "Changed since you read it". A page turn sent from an older version
  marks nothing and shows the place in the new one.

The percentages count words, up to the furthest point. The time a page was open
is stored too, at most 15 minutes per page. The username is never on a page, but
anyone who holds the link sees and changes this state, so give `--reads-as` to a
link only its user carries.

**Without a network.** An e-reader's own software can keep copies: `/keep` lists
what is worth keeping (what she is reading and what is new, or the newest
documents for a link without the reading grant), and `/k/<kb>/d/<id>/keep` is one
document with all its pages, at most 8 MB. Both are for software, not for a
browser, and need no setting: a link gives the same text here as on its pages.
They count against `rate_per_minute` like a page, one request each. Fetching a
copy is not reading, so nothing is recorded.

What she does without a network is sent later with the time it happened. The
newest real time wins, not the last arrival: a page turned on the train does not
take back the place she reached at home in the evening, it only adds to the
furthest point. A comment carries the date it was written. A form that is sent
again because the answer was lost is done once; for that the daemon keeps the
names of the last 500 such forms per link, for 60 days, in
`reader-answered.json` in its state directory.

Revoking a link stops new copies and everything the device would still send. It
cannot take back a copy that is already on a device.

**Search.** A reader search answers only from text the link may read. A
document is listed only when EVERY word of the query is in its title or body
after the corpus `[outbound]` redaction rules were applied to that text,
checked with the full-text index's own analyzer (so `reports` finds `report`).
Every visible heading and code block is part of the body, so all the text a
reader can see is searched; the body joins text nodes with a space, so a word
broken by inline markup (`<b>H</b>ello`) is matched as its pieces. `headings`,
`code` and a document's kb-prompt are never searched on this surface. Words that occur only inside a redacted span
find nothing, a query the rules would rewrite is answered with no hits, and
rows in a memory category never occupy the window of rows examined. There is
no typo tolerance on this surface (`[kb.*.search] typo_tolerance` applies to
the operator's search only), and a query that is only stop words finds nothing.
When there are no hits the page says so in one line: every word must appear,
exact words, two to four specific ones.

Limits, stated as they are:

- Among the hits returned the ORDER is the index's, so it still reflects raw
  term counts (presence is the property, order is not).
- The rows examined are those matching ANY word of the query, best-scoring
  first, at most 100. A readable document missing from the results can mean
  about 100 better-scoring rows the reader cannot see matched.
- The check runs on the indexed text with the rules applied, not on the
  converted reading view: it sees tag-less, whitespace-joined text. A value
  hidden on the page only by a rule that needs markup, line structure (`^` or
  `$`) or exact whitespace is hidden on the page and still confirmable by
  search. Write `[outbound]` rules that match the plain text.
- Timing is not hidden: a guess that occurs only in withheld text makes the
  daemon read and analyse rows that an absent word does not.
- Text inside a `<template>` (the kb-prompt bundle) is indexed in the `prompt`
  column only. Rows indexed by an older daemon also hold it in `title`,
  `headings` or `code`. The reader never reads `headings` or `code`, but it
  DOES search, justify and print `title`: until `kb reindex`, a document
  indexed before this fix whose title came from a prompt heading is still
  listed and found by that title. Search over `body` does not depend on the
  reindex. Nothing re-extracts an unchanged file after an upgrade, so run
  `kb reindex` once for every corpus exposed through `[reader]`.

**Text size and article view.** The person reading can pick one of five text
sizes (root 16, 18, 20, 23 or 27 px; 20 is the default and the original look)
and switch a document to an article view (no navigation, serif, a measured
column, generous leading, a single link out). Both are one cookie, `kbr_view`
(`f<1-5>a<0|1>`), set by a GET with `?fs=N` or `?am=0|1` that answers `303`
back to the clean URL (so the Back button never re-sets an old size), with
`Set-Cookie: kbr_view=f4a0; Path=/r/; Max-Age=31536000; HttpOnly;
SameSite=Lax`. Host-only (no `Domain`), scoped to `/r/` and not to the token
path so the token is never written into a header and the choice survives a
re-issued link; no `Secure`, on purpose, because it is a display preference
with no authority (with `frame_ancestors` set it is `Secure; SameSite=None`
instead, see "Inside another page" below). It is read for those two values only
and never takes part in the gate: a forged cookie changes a font size. An
invalid value is ignored.
The slash-less home `/r/<token>` ignores the parameters (its relative root is
the token itself). Everything works with no JavaScript and with cookies off
(the choice then simply does not stick).

**Comments.** Off by default, and three independent switches must all be on:
the token's own grant (`kb reader issue --comments`, `kb reader set`), the
corpus in `[reader] comment_corpora` (a subset of `corpora`), and the
corpus in the token's own list. A token with the grant sees the
public comments of a document on a page of their own (never private notes;
resolved ones folded away; passed through
the corpus's `[outbound]` redaction rules, which is NOT the same guarantee as
the "no filesystem path" one for documents). In the text, a line after each
section says how many open comments it has and leads to a form for that
section (article view leaves these lines out). "My comments" lists the threads
the link takes part in, in all of its corpora. A token without the grant sees
nothing about comments
and its requests are the uniform 404. Authors are shown by role only: "You"
(this link, and the user it reads as), "Claude" (an agent), "Reviewer" (the
operator tier) and "Another reader"
(any other link); a stored user name of anybody else is never shown.

What the grant allows:

- **A comment** on the whole document or on one section, with an optional quoted
  passage. It is attributed to `<label-slug>.<token-id>@reader`, by role `you`,
  and tagged `reader-link`. A comment on a section is stored as the web app
  stores one on a heading.
- **A reply** to any public comment, attributed in the same way. Replies have no
  tags; the `@reader` name is what tells them apart.
- **Resolve and reopen**, only for a comment written through this link or, where
  the link has a reading grant, by the user it reads as. An agent that works
  under that user's name does not count as the user.

Nothing can be edited or deleted through a link. With a reading grant as well,
answers that came after the last look are marked NEW and counted on Home. The
last look is the last time the document's comments were open on the reader or
the document in the web app, or a press on "Mark all as seen".

Everything lands in the SAME review sidecar
the SPA and `kb comments` use, under the same lock and with the same events, so
it is never mistaken for
the operator's own; `@reader` is a reserved suffix, and the operator may
resolve, reply to, retag, edit and delete such a comment. The quoted passage
is stored as a leading Markdown blockquote. The text is stored as plain text
(never interpreted as HTML; `![` is neutralised so a remote image cannot be
fetched by the SPA).

Gate order of a comment or a reply: grant, `Origin`/`Sec-Fetch-Site` (absent,
`null` or the reader host accepted), form content type, the document resolves
as for a GET, a body of at most 64 KiB read within 20 seconds, then 4000
characters of text and 500 of quote, at most 100 open link comments per
document and 30 link replies per comment, and a per-token budget of
`comments_per_hour` for both together; a repeat of a text sent
in the last 10 minutes is not stored twice. The form names a section by its
number in one version of the file: when the document changed in the meantime,
the answer is a 409 that keeps the text and offers the whole document instead.
The forms without text (page turns, marks, resolve, reopen, seen) check the
grant, the origin and the content type in the same way. The `Origin` check is a second line
behind the unguessable path, not a CSRF token. Agents read comments: a
comments grant is in effect permission to leave instructions for the operator's
agents, so grant it only to links you would trust with that (see
`docs/comment-workflow.md`).

**Rendering.** Documents go through a fixed pipeline, not through their own
CSS or scripts: the `kb-prompt` template is removed unconditionally (not
gated on `[outbound] strip_kb_prompt`, and a rewriter error shows a stub, never
the document), the corpus's `[outbound]` redaction rules are applied to the
source and again to the sanitised output, which is then sanitised once more
(a rule that spans a quote or `>` cannot leave live markup behind), links are rewritten (relative links that
resolve inside the same corpus become reader links, unresolved ones plain
text, external ones non-clickable text with the URL printed; a `#fragment`
leads to the page of its heading, and one with no target becomes plain text.
Headings carry a number as their id, never the document's own id, which could
hold a value the rules withhold), `data:` images are capped at 256 KiB and limited to
png/jpeg/gif, inline SVG and MathML become a "[figure omitted]" marker, and an
allowlist (headings, paragraphs, lists, tables, `pre`/`code`, `blockquote`,
`figure`, links, images) removes everything else, whole subtrees for
`template`, `script`, `style`, `title`, `noscript`, `svg`, `math`, `iframe`
and `object`. Pages are one inline black-on-white stylesheet.

**Response headers on every reader response:** `Content-Security-Policy:
default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action
'self'; base-uri 'none'; frame-ancestors 'none'` (no `sandbox`: on an old
WebKit it can block the search form, and the server-side sanitiser, not the
header, is the control), `X-Content-Type-Options: nosniff`, `Referrer-Policy:
no-referrer`, `X-Frame-Options: DENY`, `X-Robots-Tag: noindex, nofollow`,
`Cache-Control: private, no-store`. A `Set-Cookie` (the view preference only)
and a `Location` (relative, never containing the token) appear only on a 303.
`frame_ancestors` changes two of them, as follows.

**Inside another page.** By default no page can show the reader in an
`<iframe>`. An e-reader's own page may want to, for example to keep a way out
above the reader when the browser's bars are hidden. List that page's origin:

```toml
[reader]
frame_ancestors = ["http://reader.local:8765"]
```

Three things then change, for every visitor of the reader Host and not only
inside the frame:

- Every reader response, refusals included, says `frame-ancestors
  http://reader.local:8765` (all entries, separated by a space) instead of
  `frame-ancestors 'none'`. The rest of the policy stays.
- No reader response carries `X-Frame-Options`: it cannot name an origin, so it
  would still forbid the frame in a browser that honours it. A browser too old
  for `frame-ancestors` then lets any page frame the reader.
- The view cookie ends in `HttpOnly; Secure; SameSite=None` instead of
  `HttpOnly; SameSite=Lax`, because a browser neither keeps nor sends a `Lax`
  cookie in a frame on another site. It is therefore kept over https only. A
  browser that blocks third-party cookies does not keep it either: text size
  and article view then do not stick, and everything else works.

A script in a listed page cannot read the reader. But the page holds the link
token in the frame's address, so it can do whatever the link can, including
posting a comment from a browser that sends no `Sec-Fetch-Site`. Serve that page
over https or from the device itself. It also decides what surrounds the reader
and could cover a button with its own, so list only a page you control. If the
frame has a `sandbox`
attribute, it needs `allow-forms` (search, page turns and comments) and
`allow-same-origin` (without it the browser treats the reader's own pages as
foreign to each other: a browser that sends `Sec-Fetch-Site` has its page turns
and comments refused, and an old WebKit can block the search form). Do not let the proxy add
its own `X-Frame-Options` to the reader Host.

**Deployment notes (the daemon cannot do these for you).** Give the reader
Host its own router at the edge that does NOT attach SSO and does NOT inject
the operator bearer, strips `Authorization`/`X-Kb-Token`/`Remote-User`, sets a
tight rate limit and in-flight cap keyed on the client address, forwards `POST`
on that Host when a link may comment or read as a user (a comment has a body of
up to 64 KiB, and Next is a form), and sends
`Referrer-Policy: no-referrer`. The token is in the URL path, so: serve it
over https only (a request typed without `https://` sends the token in
cleartext before any redirect, and a plain-http hit on the reader Host is
written to the proxy's access log); turn the proxy's access log off for that
router, or redact the path, because the daemon's own span log redacts the
token (`/r/_/...`) but the proxy's log is outside its reach; and treat the
token like a password in a bookmark. The link reaches the device inside a
document you control: there is no pairing-code route.

## `[guest]`

Guest links: a **third trust boundary**, beside the operator tier and
`[reader]`, for an agent that is not yours (a cloud agent that reads documents
and files notes for review). **Off by default**: with no `[guest]` section, or
`enabled = false`, nothing is mounted, nothing is created on disk, and the
guest name is just an unknown Host.

When enabled, ONE dedicated Host (`https://guest.example.com`) is reserved for
the guest surface. One outermost layer diverts that Host before routing, so no
operator route can be reached on it, and it serves only the `/g/v1` calls to
an agent holding a `kbg_` token: identity (`GET /g/v1/`), `search`, `docs`
(list) and `docs/{kb}/{id}` (read), plus, for a grant that may drop,
`POST`/`GET /g/v1/drops` and `DELETE /g/v1/drops/{id}`, and, for a grant that
may follow sessions, `GET /g/v1/sessions` and `GET /g/v1/sessions/{id}`. The
calls are in
[http-api.md → Guest surface](http-api.md#guest-surface-gv1). Before a token
validates there are exactly two answers. Every path outside `/g/v1` (and every
path at all while the surface is unmounted: section absent, off, or refused at
boot) is one uniform empty `404` (`Cache-Control: no-store`, no body, no
`Content-Type`). Under `/g/v1` any missing, malformed, unknown, expired or
revoked credential, any method and any sub-path is one empty `401` with
`WWW-Authenticate: Bearer`. Only a well-shaped token that matches nothing live
spends `fail_per_minute` and is then answered `429` with `Retry-After`. After a
token validates, every refusal is `application/problem+json`. The guest Host
never reaches `/api`, `/capture`, `/metrics`, `/healthz`, the SPA shell or an
artifact, and the operator Host never honours a guest token. A guest token
(`kbg_` + 43 base64url characters) names corpora and nothing else: it is a
bearer capability, never an identity. The credential is the `Authorization:
Bearer` header. The only other request headers read are `Content-Type` and
`Content-Length` (drop submit), `If-None-Match` (drop list), and
`X-Forwarded-For` for the client address when the peer is a `[server]
trusted_proxies` entry. A `[guest] hostname` that is itself invalid (also in
`[server] hostnames`, or the `parent_origin` or reader Host) is not diverted:
the name keeps its previous owner and the daemon says why at boot.

**What a grant can reach.** Only corpora inside the `corpora` ceiling, narrowed
further by each token. **What leaves the machine.** Whatever a guest reads has
left the machine: pausing or revoking a grant stops new calls and does not
recall what already went out. **No key waives the memory floor.** A corpus with
`memory_scope` set, a name starting `memory` or `sessions`, a
`default_search_category` starting `memory`, and the `[terminal.files] kb`
upload corpus are always refused (at validation AND again at boot), and the
`/capture` destination is refused unless named in `acknowledge_capture_corpora`.
There is no `unsafe_allow_personal_corpora` for guests; writing that key under
`[guest]` waives nothing.

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | Master switch. |
| `hostname` | string | `""` | The Host the guest surface answers on, a bare label such as `guest.example.com` (no scheme, port or path). Required when enabled. It must not appear in `[server] hostnames`, equal the `parent_origin` host, sit under `artifact_host_suffix`, be the `[reader] hostname` of an enabled reader, or be a loopback name. |
| `corpora` | list of kb names | `[]` | The CEILING: the only corpora any guest token can ever read. Explicit allowlist; empty = nothing. Each must pass the exposure rule above. |
| `tokens_dir` | path | `""` | Directory of one JSON record per guest token. Empty = `<state>/guest-tokens/`. Must differ from `[reader] tokens_dir` (compared after trimming and dropping a trailing `/`). Share a DIRECTORY, not a file, when the CLI and the daemon are on different hosts. |
| `refuse_token_callers` | bool | `true` | The guest gate (operator-side guest routes) refuses `Token` (registry token) and `Legacy` (shared token) callers, exactly as `[terminal] refuse_token_callers` does; a trusted-hop identity (an operator behind a forward-auth proxy) and a loopback operator are admitted. Setting it to `false` does NOT turn the key off for proxy users: it admits bearer-token agents, so leave it `true` unless an edge proxy injects the shared token. `GET /api/identity` reports `guest.admitted` computed from this per request. |
| `rate_per_minute` | int | `60` | Requests per minute per token (at least 1). |
| `fail_per_minute` | int | `10` | Failed token presentations per minute per client network before throttling (at least 1). |
| `default_expiry_days` | int | `30` | Lifetime `kb guest issue` applies without `--expires` (1..=`max_expiry_days`). |
| `max_expiry_days` | int | `90` | Longest lifetime accepted. Hard maximum 90 whatever is configured (1..=90). |
| `max_doc_bytes` | int | `400000` | A document larger than this is answered `too-large` (1..=5000000). |
| `max_read_bytes` | int | `65536` | Largest window one read returns (1024..=1048576). |
| `bytes_per_day` | int | `16777216` | Bytes one grant may read per rolling day; crossing it pauses the grant. At least `max_read_bytes`. |
| `docs_per_day` | int | `200` | Distinct documents one grant may read per rolling day (at least 1). |
| `drops` | bool | `false` | Let a token file drops: staged Markdown that stays inert until the operator promotes it. |
| `max_drop_bytes` | int | `262144` | Largest drop body (1..=1048576). |
| `max_pending_drops` | int | `20` | Pending drops one grant may have at once (1..=200). |
| `drops_per_day` | int | `50` | Drops one grant may submit per rolling day (1..=1000). |
| `poll_min_seconds` | int | `300` | Shortest poll interval the self-description advises, in seconds (30..=86400). |
| `session_roots` | list of absolute directories | `[]` | A key issued with `--sessions` may read the conversation of sessions IN PROGRESS whose working directory is one of these or below it. Empty = no key can, whatever it was issued with. Absolute paths, no `.` or `..`, not `/`; the last component is the project name the guest sees, so two entries may not share it. Read [Following your sessions](guest-agents.md#following-your-sessions) before you set it. |
| `acknowledge_capture_corpora` | list of kb names | `[]` | Corpora that are the `/capture` destination AND that you knowingly expose to guests. Each must be a configured kb. |

```toml
[guest]
enabled = true
hostname = "guest.example.com"
corpora = ["docs"]
# drops = true
```

**Invalid configuration leaves the guest surface unmounted.** The daemon
re-runs the `[guest]` checks at boot: any hard problem other than a single
refused corpus leaves the surface unmounted (the reason is kept for the
operator board), and a refused corpus is just left out of the ceiling.

**State.** The daemon keeps `<state>/guest/` (the acts ledger and the drop
store; part of `kb backup`) and `<state>/guest-access/` (the access log; kept
across restarts, never packed in a backup and never a reason to take one). The
log keeps every row younger than 24 hours: an archive is deleted only when
more than 16 exist AND it is older than a day, so its disk use is bounded by
what the grants can write in 24 hours, not by a fixed size.
`<state>/guest-tokens/` is the default token directory.

## `[ebook]`

Books made from documents (`kb ebook`, or the ebook dialog of the web app),
and the Folio they are sent to. Without the table a book can be made and saved,
but not sent. Guide: [`ebooks.md`](ebooks.md).

| key | type | default | meaning |
|---|---|---|---|
| `author` | string | none | Author of a book whose documents and `ebook.toml` name none. |
| `language` | string | none | Language (`it`, `en`) of a text whose language cannot be told. |
| `folio_url` | string | none | Address of the Folio that receives the books, `http://` or `https://`. Redirects are not followed. |
| `folio_token_file` | path | none | File whose first line is Folio's import token, made on its Users page. It is read at each send, so a new token needs no restart. The token is never shown or logged. |
| `new_skip` | [string] | `[]` | What stays out of [a book of what is new](ebooks.md#choose-what-goes-in). An entry is a pattern for `<kb>/<path>`, `tag:<tag>` or `category:<category>`. It wins over `new_only`. |
| `new_only` | [string] | `[]` | When it is not empty, only what one of its entries matches goes into such a book. The entries are written as in `new_skip`. |
| `new_kindle_days` | integer | none | After so many days, 1 to 365, a book of what is new [leaves the Kindle by itself](ebooks.md#a-book-that-leaves-the-kindle-by-itself). Without the key it stays. |
| `notes_for` | string | none | Whose Folio token this is: a user of `[identity]` (`operator` or one of `users`). What this person underlines and writes in a book comes back as their comments on the documents, every five minutes. Another name is an error, and the daemon does not start with it. Blank or absent: no notes come back. Without a Folio it does nothing, with a warning. |

A send needs both `folio_url` and `folio_token_file`; `kb config validate`
warns when only one is set. The `[kb.<name>.outbound]` rules apply to every
book, also for a caller on the daemon's own machine.

An entry of `new_skip` or `new_only` that is written wrong is an error. While it
is there, no book of what is new is made without `--all`, and the Settings page
of the web app refuses every save, also of another setting. A pattern that
starts with the name of a kb this file does not have is a warning.

```toml
[ebook]
author = "Serena Bianchi"
language = "it"
folio_url = "https://folio.example.com"
folio_token_file = "/etc/kb/folio-token"
new_skip = ["books/**/drafts/**", "tag:draft", "category:notes"]
new_kindle_days = 14
```

## `[webhooks]`

Daemon-wide reactive bridge: one background subscriber forwards selected
event-bus envelopes (see [`docs/http-api.md`](http-api.md)
for `GET /api/events`) to an external URL as JSON POSTs. Omit the table to
disable it (nothing is spawned). It is
**read-only + post-emit** — it only reads the firehose and makes an
outbound request, so it adds no inbound surface and never writes storage.
See [`extending.md`](extending.md) for how this fits kb's extension model.

| key | type | default | meaning |
|---|---|---|---|
| `url` | string | **required** | Destination for `POST <url>` with the event envelope (`{v, id, type, ts, payload}`) as the JSON body. Must be `http://` or `https://`. |
| `types` | [string] | `[]` | Allowlist of event `type`s to forward, matched exactly (e.g. `artifact.indexed`, `comment.added`, `session.captured`). Empty forwards nothing — there is deliberately no "all events" form. |
| `timeout_ms` | u64 | `5000` | Per-POST timeout. The bridge `await`s each POST (bounded by this) only to log the result. |
| `allow_private` | bool | `false` | When `false`, only **loopback** and **public unicast** are allowed. When `true`, also permit **RFC1918 + ULA** (LAN hooks). **Always refused** (even with `allow_private`): link-local (`169.254/16`, `fe80::/10`), cloud metadata (incl. IPv4-mapped IMDS, AWS `fd00:ec2::/32`, Alibaba `100.100.100.200`), multicast, unspecified, CGNAT. |

**Outbound policy:** config validate and bridge spawn check URL syntax +
any IP-literal policy (no DNS, so the async config path never blocks);
**each POST** runs `prepare_webhook_dial` (resolve → filter → **pin** dial
IPs via `reqwest` `resolve_to_addrs`), closing the DNS-rebinding TOCTOU
between policy check and connect. The URL is parsed with the same
`reqwest::Url` the client dials, so the pin can't be keyed on a host the
client won't use. Redirects are disabled so a `302` cannot retarget past
the pin. Public unicast destinations are always OK.

Delivery is fire-and-forget and **eventually-consistent**: a slow or
unreachable endpoint makes the subscriber lag and *drop* events (logged
at warn) rather than back-pressure the daemon — the bounded event-bus
guarantee. Consumers must tolerate gaps; never use a webhook for a
synchronous in-request decision.

```toml
[webhooks]
url = "http://127.0.0.1:9000/kb-hook"
types = ["artifact.indexed", "comment.added", "session.captured"]
timeout_ms = 3000
# allow_private = true   # only if the receiver is on your LAN
```

For a concrete `session.state` → ntfy stanza (plus the shell-based
alternative for a filtered, human-readable notification), see
[`live-sessions.md` → Notification](live-sessions.md#notification-without-writing-daemon-code).

## `[backup]`

GC-B4 / O2 — daemon-wide, optional. Omit the table (the default) and `kb
backup` behaves exactly as before: a local-only tarball under
`<state>/exports/`, and no scheduled backups. Set `remote_cmd` and
`remote_dest` to run an off-host copy step right after each successful
local backup; set `schedule_hours` to have the daemon take backups on its
own.

| key | type | default | meaning |
|---|---|---|---|
| `remote_cmd` | [string] | none | Explicit argv for the off-host copy command — **not** a shell string, so no shell is ever invoked (no quoting/injection surface). `{src}` is substituted with the local tarball's path, `{dest}` with the destination (see below). The program is resolved via `PATH`. Changed in the file only: `PUT /api/config` refuses it from every caller. |
| `remote_dest` | string | none | Base destination, e.g. `remote:bucket/path` (rclone) or `user@host:/path/` (scp/rsync). See "How `{dest}` is built". |
| `schedule_hours` | integer | unset | Daemon backup period in hours. Absent or `0` = unset (no scheduled backups). A positive value arms an **in-process** task that runs every period. Its first run is at boot only when a backup is owed: a kb changed and its newest scheduled tarball is missing or a period old, or an off-host copy never arrived. Otherwise it waits until the next tarball is a period old, so a restart or a config save does not export everything again. It does not run the `kb` CLI. |
| `remote_timeout_secs` | integer | `7200` | Wall-clock deadline for ONE off-host copy. The uploader runs in its own process group and the whole group is killed at the deadline; the copy is then reported as failed (and retried, see below). `0` means the default. |
| `keep_exports` | integer | `7` | Scheduled tarballs kept **per kb** under `<state>/exports/`; older ones are deleted after a successful scheduled write. `0` disables pruning. Any `<kb>-YYYYMMDD-HHMMSS.tar.gz` in that directory counts, including ones made by hand with `kb backup`; to keep a tarball long-term, use `kb backup --out <path>` or set `keep_exports = 0`. |

Both `remote_cmd` and `remote_dest` must be set for the copy to run;
either alone is a no-op and `kb config validate` warns. An empty
`remote_cmd` array is a hard validation error (nothing to execute). A
positive `schedule_hours` with no `remote_cmd` still writes local
tarballs and `kb config validate` warns that the off-host copy will not
run.

### How `{dest}` is built

A single `kb backup <kb>` passes `remote_dest` **verbatim** as `{dest}`.
`kb backup --all` and the daemon schedule write several kbs, so they pass
`{dest}` = `remote_dest` + `/` + the tarball's file name
(`remote:bucket/kb-backups/` becomes
`remote:bucket/kb-backups/docs-20260922-120000.tar.gz`; a trailing `/` is
not doubled). Without that, `rclone copyto {src} {dest}` would write every
kb onto the same object and keep only the last. Use `copyto`-style
commands (or `scp`/`rsync` to a directory path). `rclone copy` treats the
destination as a directory and will nest the file under a directory of
that name — every kb still gets its own object, but the layout is
unusual.

### What the scheduled task does

* **Skips unchanged kbs.** A kb is exported only when something its
  tarball packs is newer than that kb's newest tarball: `index.db` (and
  its WAL), `lance/`, `.review/`, `.attachments/`, `.proposals/`. The
  daemon-wide state (`slates/`, `term-prompts/`, `term-commands.json`,
  `term-launches.json`, `term-looked.json`, `term-rules.json`, `ideas.json`, `groups.json`, `term-order.json`, `session-links.jsonl`, `session-names.json`, `ebooks.json`, `dispatch/`, `guest/` (the guest acts ledger and drops),
  `saved-queries.json`, `memory-policy.json`, `tombstone-era.json`; not `term-push.json`, a secret:
  after a restore each device turns its messages on again, nor `term-open.json`, `term-restart.json`, `term-go-on.json` and `term-merges.json`, which say what runs on this machine) is packed into **one** kb's tarball — the first
  kb in name order — and only that kb's skip check watches it, so a slate
  append no longer forces a full export of every kb.
* **Writes atomically.** The tarball is built as `<name>.<pid>.partial`
  and renamed on success; a failure leaves no file under the real name. Its
  mtime is the instant the snapshot started.
* **Retries a failed upload.** A copy that exits 0 leaves a
  `<tarball>.uploaded` marker. A quiet kb whose newest tarball has no
  marker has that **existing** tarball copied again on the next tick.
  Pre-existing tarballs (written before off-host copy was configured) are
  uploaded once.
* **Reports honestly.** `maintenance.backup.written` carries
  `remote` = `unset` (no off-host copy configured), `ok` or `failed`.
* **Prunes** per `keep_exports`.

Not backed up, on purpose: `<state>/query-embed-cache.json` (a
regenerable perf cache), `<state>/kb-daemon.pid`, the `exports/` dir
itself, `<state>/quarantine/`, `<state>/guest-access/` (the guest access
log), `<state>/usage-counts/` (the usage counts), `<state>/<kb>/said.db` (the index of all that was said, made again from the captures), `<state>/state-instance`, and the token directories (`reader-tokens/`,
`guest-tokens/`). After a restore onto a new host, reader links and guest keys
must be issued again.

The record of which embedding model produced each stored vector lives in
the kb's sqlite database (`doc_embedding_model`, v0.44) and so IS part of
the backup. Deployments upgraded from before v0.44 carry the same record
in `<state>/quarantine.embedding-models.json` (beside the quarantine dir); the daemon imports it
into sqlite once on first touch and renames the file to `*.migrated`.

The copy is **best-effort**: it runs after the local tarball is already
written, and a failed or unreachable remote (bad credentials, network
down, uploader not installed) is reported loudly — a stderr warning plus
an annotated summary line on `kb backup`'s own stdout, an error log line
in the daemon — but never fails the backup itself (`kb backup` exits `0`;
the local tarball is already a complete backup on its own).

```toml
[backup]
schedule_hours = 24
remote_cmd     = ["rclone", "copyto", "{src}", "{dest}"]
remote_dest    = "remote:bucket/kb-backups/"
keep_exports   = 7
```

## `[memory]`

MI-W2.1/2.2, split MI-W5.R (2026-08-08 operator ruling) — daemon-wide,
optional. Same precedent as `[retention]`/`[backup]`: an operator-level
toggle, not per-corpus (a `RecallHit` already spans corpora inside one
`/api/memory/recall` fan-out).

The original single `scoring_v2` flag gated two factors the W5.1 live-corpus
bench measured UNEQUALLY: relevance is strongly evidenced (25 queries, 14
better / 11 wash / 0 worse, 23/25 returning a different id set, +3% mean
latency); stability (the FSRS term) was never exercised at all, since the
bench didn't load the sessions corpus its `memory_recalls` ledger lives in.
The flag was split so the measured factor could ship without also enabling
the unmeasured one.

| key | type | default | meaning |
|---|---|---|---|
| `scoring_v2_relevance` | bool | `true` | Gates invariant #10's v2 **relevance** factor: a per-corpus min-max normalized search-engine relevance term folded into `score` alongside `rel`. **Measured** on the live corpus (W5.1 bench) — ships ON. `false` reverts this factor to the pre-W2 formula exactly (skipped, not multiplied by a neutral `1.0`). |
| `scoring_v2_stability` | bool | `false` | Gates invariant #10's v2 **stability** factor: an FSRS-inspired multiplier derived from the memory's own `memory_recalls` ledger (W1) — a memory that keeps getting actually recalled decays more slowly, bounded so it can never become immortal. **Unmeasured** on the live corpus (the W5.1 bench never loaded the sessions corpus this ledger lives in) — stays OFF pending a bench that does. |
| `scoring_v2` | bool | *(absent)* | **Deprecated** back-compat alias for both flags above. If present, overrides BOTH `scoring_v2_relevance` and `scoring_v2_stability` to its own value (reproducing the pre-split "one flag gates both" behavior) and logs a one-line deprecation warning at boot. Migrate to the two flags above instead of relying on this. |
| `min_similarity` | float, 0 to 1 | *(absent: off)* | The match floor of recall. A memory that shares no word with the query is dropped when its cosine similarity to it is lower, pinned ones too; nothing takes its place, so a query about nothing kept gets no memory. A memory the text search found always stays, and so does everything in a corpus without an embedder. `no_floor=true` skips it. The right value depends on the embedding model and on what is stored: measure it with `kb bench recall` (arm `cosine-floor`) before setting it. A value outside the range is refused by `PUT /api/config`; in a hand-edited file it is ignored with a warning in the log. Locked over HTTP: a wrong value can hide every memory. |

`min_similarity` compares with `1 - vector_distance / 2`. `vector_distance`,
on each hit of `/api/memory/recall`, is the squared Euclidean distance of the
two vectors, which have unit length. In a corpus of 20,000 documents or more
the vector index makes it an approximation.

Each factor is always surfaced independently when its own flag is on
(`relevance_factor`/`stability` on the wire hit, never silently absorbed
into `score` alone), so `kb recall --explain` renders the full arithmetic of
whichever factors are active.

```toml
[memory]
scoring_v2_relevance = true
scoring_v2_stability = false
```

### `Kb-Memory` commit trailers (CT-F1) — **not** a kb.toml key

The memory↔commit exact-id join (`GET /api/kb/{kb}/memories/{id}/commits`,
`kb why-memory`'s "committed in (exact-id citations)" section, the SPA
dossier's "Cited in commits") is fed by a `Kb-Memory: <hex12>` commit
trailer that `plugins/kb-memory/hooks/git-dispatch/trailer-logic.sh`
stamps. Writing opaque memory ids into git history is fine in a private
repo and not a sane default (operator ruling, 2026-08-20), so it is
**opt-in per repo and OFF by default**.

The gate deliberately does NOT live in `kb.toml`: the decision is a
property of the REPO being committed to, not of the daemon or of a
corpus — one machine routinely commits to both private and public repos,
and a daemon-wide switch could only ever be wrong for one of them. It is
therefore a repo-local git config key, set in the repo you want stamped:

```sh
git config --local kb.memoryTrailers true       # opt this repo in
git config --local --unset kb.memoryTrailers    # opt back out
git config --local --get kb.memoryTrailers      # check
```

`--local` is enforced by the hook (`git config --local --get --bool`), so
a value inherited from `~/.gitconfig` or the system config is ignored:
opting one repo in can never leak ids out of another. An un-opted-in repo
pays one `git config` read per commit and nothing else — no daemon call,
byte-identical commit messages.

The READ side is unconditional (kb always parses a `Kb-Memory:` trailer
it finds), and an empty result is a non-signal — see
[plugins/kb-memory/hooks/README.md](../plugins/kb-memory/hooks/README.md)
(“`Kb-Memory` trailers”) for the full contract, the 20-per-commit cap,
and the fail-open behaviour.

## `[share]`

`kb share` publishing config (Cloudflare Pages + Access, GitHub Pages).
Daemon-wide, optional — omit the table entirely and `kb share` errors with
a setup hint naming which host you asked for. Secrets are never inlined
here (see [self-host.md → Sharing artifacts](self-host.md#sharing-artifacts-kb-share)
for env-var wiring on systemd/Docker).

| key | type | default | meaning |
|---|---|---|---|
| `live_origin` | string | none | Live kb origin used to build absolute links (`kb share --links absolute`); only required for that mode. |
| `cloudflare` | table | none | See `[share.cloudflare]` below. |
| `github` | table | none | See `[share.github]` below. |

### `[share.cloudflare]`

| key | type | default | meaning |
|---|---|---|---|
| `account_id` | string | **required** | Cloudflare account id. |
| `team_domain` | string | **required** | Zero-Trust team domain, `<team>.cloudflareaccess.com`. |
| `google_idp` / `github_idp` | string | none | Pre-registered IdP UUID, for `--gate google`/`--gate github`. |
| `api_token_env` | string | `"KB_CF_API_TOKEN"` | Name of the env var the daemon reads the Cloudflare API token from at share time (the token itself never lives in `kb.toml`). |

### `[share.github]`

| key | type | default | meaning |
|---|---|---|---|
| `owner` | string | **required** | GitHub user/org that owns the created share repos. |
| `token_env` | string | `"KB_GH_TOKEN"` | Name of the env var the daemon reads the GitHub token from. |

```toml
[share]
live_origin = "https://kb.example.com"

[share.cloudflare]
account_id  = "<cf-account-id>"
team_domain = "<team>.cloudflareaccess.com"

[share.github]
owner = "<github-user-or-org>"
```

## `[kb.<name>]`

One table per knowledge base. `<name>` is the kb's identifier used in
URLs (`/api/kb/<name>/…`) and `--kb`.

A kb keeps its state in a folder of the same name, beside the daemon's own
state folders. These names are taken, and `kb add` and config validation refuse
them: `dispatch`, `exports`, `guest`, `guest-access`, `guest-tokens`, `log`,
`quarantine`, `reader-tokens`, `runs`, `slates`, `state-instance`,
`term-prompts`, `usage-counts`.

Only files inside `path` belong to the kb. `path` itself may be a link, but a
link below it is not followed out of the folder: a file it leads to outside
`path` is never indexed, and kb does not write through it.

| key | type | default | meaning |
|---|---|---|---|
| `path` | path | **required** | Source folder watched + indexed for this kb. |
| `skip_patterns` | [string] | `[]` | Glob patterns to skip during indexing (e.g. `.git`, `*.tmp`, `drafts/**`). |
| `embedding_model` | string | none | Model name (must match a supported model). **Absent → no embedder:** the indexer skips embedding and `/api/search?mode=hybrid\|semantic` returns `400` (keyword search still works). After a start the daemon answers at once and loads its models in the background, up to a minute for a large one: until then these searches answer by keyword and say so in `degraded`. Changing it on an indexed kb: [self-host.md → Changing the model](self-host.md#changing-the-model-of-an-existing-kb). |
| `reranker_model` | string | none | SQ4 — opt-in cross-encoder reranker name (from the reranker registry, ~1 GB model). A load failure is non-fatal (falls back to unranked hybrid/keyword results). |
| `chunked_embeddings` | bool | `false` | SQ5 — opt-in passage/chunk embeddings into a separate `artifact_chunks` table for finer-grained semantic hits. Flipping it on needs a `kb reindex` to backfill existing artifacts. |
| `graph_boost` | float | none | GS-track — additive post-fusion hybrid-search boost from the edge graph: `weight/60 × sqrt(in_degree)/sqrt(max_in_degree)`. Sane range `(0, 4]`; an out-of-range value warns at validate time and still applies verbatim. |
| `memory_scope` | string | none | v0.9 (M2) — marks this corpus as agent-memory: `"global"` or `"project"`. Unknown value warns and is treated as unset. A sessions corpus takes no part in recall even with `"global"`; the value still keeps it out of e-books, reader and guest grants. |
| `project_slugs` | array of strings | empty | ux-01 — git main-checkout basenames that resolve to THIS corpus instead of a derived `memory-<basename>`, on both the recall read ladder and the memory write ladder (`kb remember`, `kb recall`, `kb turn`, `kb context`; `kb doctor --hooks` checks it). The daemon does not interpret it; the CLI does. Exposed on `GET /api/kbs` (always an array, empty when unset), so a machine with no local `kb.toml` resolves the same aliases the daemon was started with; the local config remains the fallback for an older or unreachable daemon. |
| `decay_policy` | string | none | v0.13 — recall decay curve for a memory corpus: `"strict"`, `"balanced"`, or `"loose"`. Only meaningful when `memory_scope` is set; unknown value warns and falls back to the daemon-wide policy cell. |
| `default_search_category` | string | none | R0 — per-kb default for the `?category` filter on a `scope=one` search when the request omits it (e.g. `"memory-session"` on a sessions corpus). Never applies to `scope=all` (federated search builds its filters from the request alone). A kb named `sessions` needs no setting for a search that names it to include transcripts, next to its other documents. |
| `reading_progress` | bool | `true` | RP-track — per-kb reading-progress capture toggle. `false` makes `POST …/history/reading` a no-op (`204`) for this kb, answers `PUT …/artifacts/{id}/mark` with `400`, keeps the web app from continuing at a stored place, makes every list leave out the places and marks stored before (they return when it is on again), and keeps every reader link from showing or recording what has been read here. |
| `versions` | string | `auto` | Source for the artifact **Versions/Diff** timeline (`kb versions` / `kb diff`, the SPA Versions panel): `auto` (git history when the file is tracked, else kb index snapshots — per-file hybrid), `git`, `index`, `both` (union), or `off`. Index snapshots are captured on each changed-content re-index and pruned to the newest 25 per artifact (memory-session transcripts excluded); a `git`/`off` kb stores none. The deployed container ships `git` but usually sees no `.git` for a bind-mounted subdirectory corpus, so `git`/`auto` degrade cleanly to snapshots / an empty timeline unless you bind the repo with `git_dir` (below). |
| `git_dir` | path | none | GITX — a directory that CONTAINS the repo's `.git`, used for this kb's git history instead of the ancestor walk. For a bind-mounted **subdirectory** corpus, mount the repo's `.git` read-only at `<git_dir>/.git`, outside every corpus path; see [self-host.md](self-host.md#git-history-for-a-bind-mounted-subdirectory). Stored paths, artifact ids and source slugs do not change. A `git_dir` with no `.git` inside disables git for the kb (logged at boot, and `kb config validate` warns); it never falls back to the walk. Absent = the ancestor walk, exactly as before. |
| `git_prefix` | string | `""` | GITX — where the corpus directory sits inside the `git_dir` repo, e.g. `docs/research`; a file `<corpus>/a/b.html` is looked up in git as `<git_prefix>/a/b.html`. Relative, `/`-separated, no `..`/`.` segments, no leading `/`; anything else (or a `git_prefix` without `git_dir`) is a hard validation error. Omit when the corpus is the repo root. |
| `indexable_extensions` | table | inherit | v0.24 (X1) — per-kb override of `[indexer] indexable_extensions` (same shape + validation rules; see that entry). Absent → inherit the daemon-wide map, else the built-in set. |
| `reconcile_secs` | u64 | inherit | PF-I1 — per-kb override of `[indexer] reconcile_secs` (same semantics — `0` disables the background walk, just for this kb; the explicit `POST /api/kb/{kb}/reindex` still works). Absent → inherit the daemon-wide `[indexer] reconcile_secs`, else 60. Resolution order is `KB_RECONCILE_SECS` env (still trumps everything, including this) → this kb's `reconcile_secs` → daemon-wide `[indexer] reconcile_secs` → 60. The periodic auto-compact ticker, which is already spawned per kb, follows this same resolved value. |
| `capture_dir` | string | `"capture"` | v0.25 (U1) — subfolder (relative to `path`) quick-captured files land in (`kb capture`, the SPA capture sheet, the Web Share Target route). Provenance-stamped, then indexed like any other artifact — not a separate storage surface. It must lie inside `path` once links are followed; otherwise a capture is refused with a 400. |
| `code_url` | string | none | v1 (DCB) — kb-code SPA base URL this kb's Code section resolves references against (e.g. `https://kbc.example.com`, or `http://127.0.0.1:4747` for a colocated local dev daemon). Absent → the Links tab's Code section renders ONE honest "not linked to a code repo" note and nothing else — the raw extracted rows are deliberately NOT shown (an unresolved ref with no href and no repo context reads as noise). Follows `ProjectSection.code_url`'s field shape (`config.rs`) but lives on `[kb.<name>]` directly — `code_repo` (singular checkout pin) is deliberately NOT carried over: DCB's checkout selection is a per-read-time human pick (the scorecard). The one sanctioned pin is the operator-declared `code_repos` table below. |
| `code_repos` | table | empty | CONVREADER — operator-declared map from an ABSOLUTE repo root, as it appears in captured session paths, to the kb-code repo name: `code_repos = { "/work/example" = "example" }`. Used by the SPA's Conversation view (with this kb's `code_url`) to open a file chip at its line and a commit chip at its commit page in the kb-code reader, and by **Open in kb-code** in a terminal's Changes tab; a path under no declared root stays a copy chip, and the longest root wins on a `/` boundary. Declare the main folder only: its copies (git worktrees) are found through git and open as their branch, unless one is declared itself. In Changes, two corpora that name different repositories for one folder give no button. A declared CLAIM, never a trust class: kb makes no call to kb-code and persists nothing, and kb-code validates the path when the reader opens. Keys must be normalised absolute paths (no trailing slash, no `//`, no `.`/`..` segment, not `/`); names match `[A-Za-z0-9][A-Za-z0-9._-]*`; a bad entry is a hard config error. Exposed on `GET /api/kbs` (omitted when empty) beside `path`, to the same callers. |
| `id_patterns` | [string] | `[]` | Dated-slug regexes for the lookup ticket arm (`GET /api/kb/{kb}/lookup`). Empty: that arm does not run and lookup is unchanged. A non-empty list also enables bare-digit and `#<digit>` tokens. Each entry is compiled once; an invalid regex is ignored with a validation warning, never a route 500. |

### What a corpus holds

The web UI calls a corpus a place of documents. Memories and sessions have
their own pages, so their corpora are not mixed into its lists of corpora. The
daemon decides what each corpus holds and sends it as `kind` in
`GET /api/kbs`. There is no key for it. The first rule that fits wins:

1. `files`: the corpus is the `[terminal.files] kb`.
2. `sessions`: `default_search_category = "memory-session"`, or the corpus is
   named exactly `sessions`.
3. `memory`: `memory_scope` is set.
4. `documents`: everything else.

A corpus with a `memory_scope` counts as `memory` even when it also holds
documents: give the documents their own corpus to see them in the lists. When
no corpus is `documents`, the lists show all of them. `kind` only says where a
corpus is shown. It changes no name, address, search, recall or permission,
and the reader and guest hosts keep their own, stricter rules.

What you share from a phone's share sheet goes to `[server.capture]
default_kb`, or to the first corpus by name. When that first corpus holds
memories, set `default_kb`.

### `[kb.<name>.ui]`

Same keys as the top-level `[ui]` (`theme`, `accent`, `density`),
overriding the daemon default for this kb only.

### `[kb.<name>.atlas]`

Per-kb 2-D layout overrides for the SPA atlas view.

| key | type | default | meaning |
|---|---|---|---|
| `k` | usize | √n | Cluster count (k-means). Set a fixed value to pin the legend; clamped to `[1, MAX_CLUSTERS]`. |
| `layout` | string | `umap` | `umap` (default) or `pca`. Use `pca` only when a corpus's UMAP layout collapses. Unknown values fall back to `umap` with a warn. |

### `[kb.<name>.search]`

Query-time keyword-search knobs.

| key | type | default | meaning |
|---|---|---|---|
| `typo_tolerance` | bool | `false` | GC-D1 spike: a zero-hit **fallback**, not a query rewrite. The exact query always runs first, unchanged; only when it returns **zero hits** does `mode=keyword` (and the BM25 half of `mode=hybrid`) retry through lance's native fuzzy full-text query (max edit distance 1 — a Levenshtein automaton over the FTS index's own term dictionary) and return that instead. Any query the exact pass answers is byte-identical whether the flag is on or off, so `true` is bench-confirmed quality-neutral (an always-fuzzy rewrite was rejected — it regressed Recall@1 0.150→0.000 on typo-free queries). Query-time only, no reindex on flip. `false` (the default) issues the exact same single query as before this knob existed — deterministic tie order is unaffected either way. Bench findings: `docs/research/typo-tolerance-spike-2026-07.html`. |

```toml
[kb.notes.search]
typo_tolerance = true
```

### `[kb.<name>.resurface]`

W2.9 — per-kb override of the resurfacing queue's scoring weights (`kb
resurface` / the gallery strip / the review overlay). All five fields are
independently optional; an absent field keeps the shipped default for
just that knob. These are **tuning knobs, not architecture** — like
`graph_boost`, a nonsensical value (non-finite, non-positive weight/
half-life, or a `0` saturation) warns at `PUT /api/config` time and boot
still applies the shipped default for that ONE field; the daemon never
refuses to start over a bad resurface value. Every renderer (the CLI's
`--explain`, the SPA score chips) reads the ACTUAL weights back off the
`GET .../resurface` response, so a tuned kb's arithmetic can never drift
from what's displayed — tune and observe via `kb resurface --explain`,
there's no auto-flip.

| key | type | default | meaning |
|---|---|---|---|
| `comment_weight` | f32 | `0.6` | Weight of the open-comments term. |
| `read_weight` | f32 | `0.4` | Weight of the unfinished-read term. |
| `comment_saturation` | u32 | `4` | Open-comment count where the comment term saturates at 1.0. |
| `read_halflife_days` | f32 | `45.0` | Half-life (days) of the unfinished-read term's decay. |
| `score_floor` | f32 | `0.05` | Items scoring below this are dropped entirely. |

```toml
[kb.notes.resurface]
comment_weight = 0.8
read_halflife_days = 20.0
```

### `[kb.<name>.slo]`

CT-F5 — per-kb **corpus-health SLO targets**. Five indicators computed from
tables kb already keeps, read via `GET /api/kb/<name>/slo`, `kb slo status`,
and the SPA's Settings → **SLOs** tab.

**Surfaced, never enforced.** Nothing changes behaviour on a missed target:
no alert, no gate, no retry, no auto-repair, and no ranking/recall consumer
anywhere. `kb slo status` exits `0` even on a warn — deliberately, so an SLO
never lands on a CI gate's critical path and becomes a number people tune to
stay green. If you want an alert, build it from `kb slo status --json`.

**Every key is optional and so is the whole table.** A kb with no `[slo]`
section still gets a full five-indicator report — every indicator *measured*,
every status `unknown` for want of something to judge it against. Configuring
a target adds a verdict; it never adds an indicator.

**Status vocabulary** is `ok | warn | unknown`, with no `fail` (a "fail"
invites something to act on it). `unknown` covers two honest cases, told apart
by whether `value` is present: *not measurable* (the inputs genuinely aren't
there) and *measured but untargeted*. A `null` value is never rendered as `0`
— an unmeasured indicator and a measured zero are different facts.

Out-of-range targets (negative, non-finite, or a percentage above 100) **warn
at validate time and still apply verbatim** — the `graph_boost` precedent. The
daemon never refuses to start over an SLO target, and a bad one only pins its
own indicator to a constant status.

| key | type | direction | meaning |
|---|---|---|---|
| `coderef_resolution_pct` | f64 | **minimum** | Percentage of this corpus's extracted `code_refs` hints whose kind carries a **local-tree path shape** (`path`, `path_line`, `path_range`, `path_list`). Symbol (`Foo::Bar`, `Foo#bar`), `issue` and `external` (gem/vendor) hints stay in the denominator but never the numerator — none of them names a file in the local tree. **This is a structural measure, not a resolution result:** kb has no checkout and never calls kb-code (invariant #2), so a counted hint may still point at a file that no longer exists. It answers "what share of what this corpus cites is even the *kind* of thing a code daemon could resolve" — a corpus drifting toward bare symbol names and vendored paths is drifting out of reach of the doc↔code bridge. `unknown` when the corpus has no `code_refs` rows at all (never 0% — a corpus that cites no code has not failed at citing code). |
| `orphan_kb_sessions` | f64 | **maximum** | Count of docs carrying a `kb_session` for which **no `sessions` row exists anywhere on this daemon**. The join is daemon-wide on purpose (invariant #11): a memory written during a session routinely lives in a different corpus than its transcript, so a per-kb-only check would call every memory an orphan. An orphan is a dangling provenance pointer — the capture never landed, the transcript was deleted, the transcripts corpus isn't mounted here (a legitimate deployment), or the `kb_session` hint itself is dirty. A nonzero count is an invitation to look, not a defect. Transcripts are included in this scan (unlike the `memory_count` reads, which exclude them). A corpus where nothing carries a `kb_session` measures an honest `0`. |
| `ledger_parse_failure_pct` | f64 | **maximum** | Percentage of injected memory-recall hits that parsed via **neither** the `kb-recall/1` machine marker **nor** the free-text fallback grammar, and therefore produced no `memory_recalls` row — `failed / (marker_parsed + fallback_parsed + failed)` over the CT-A3 census (V0039), scoped to the newest capture per session. A nonzero rate means the recall ledger is silently under-recording: memories were shown to an agent and no row says so, which is invisible from every other surface. `unknown` when no capture carries a census — captures written before V0039 are **not backfilled**, so this reads `unknown` until the next capture lands — or when the censused captures walked zero injected hits (an empty denominator is not 0%). |
| `capture_freshness_hours` | f64 | **maximum** | Hours between now and the newest `sessions.started_at` in this corpus. The staleness of the capture pipeline itself: a sessions corpus whose newest capture is four days old usually means the Stop hook stopped firing — a failure mode that is otherwise completely silent (the daemon is healthy, search works, the corpus just stops growing). Clock skew clamps to `0.0` rather than reporting a negative age. `unknown` when the corpus has no `sessions` rows (a non-sessions corpus is not stale, it simply has no capture pipeline). |
| `recall_coverage_pct` | f64 | **minimum** | v0.44. Percentage of served memory injections that **landed in a capture**: `landed / (landed + lost)` over the newest capture per session in the trailing window (7 days by default; see `recall_coverage_window_days`), sessions the live registry still tracks excluded (capture lag is not loss) and subagent captures left out (no memory is served to them). `lost` = a live-serve the hook answered that no landed capture row covers. A turn with no relevant memory serves nothing and is in neither half, so user turns are not the denominator. `unknown` when nothing was served or landed in the window (an empty denominator is not 0%). |
| `recall_coverage_window_days` | integer | (window, not a target) | v0.45. Trailing window, in days, that `recall_coverage_pct` is measured over. Absent = `7`. Values below 1 or above 365 **warn at validate time and are clamped** to `1..=365` (never a boot failure). The indicator's `detail` text always names the window in use, so the number is never read as 7d by mistake. It is not a target and adds no indicator; the closed set stays five. `GET /api/sessions/recall-coverage` keeps its own `?days=` (default 7, same clamp). |

The closed set is **five** indicators (`kb_core::slo::SloKey` is the source of
truth). The comment in `crates/kb-core/migrations/V0039__slo.sql` still lists
the original four: that migration is checksummed and applied, so the comment is
left as written and this table is the current list. `slo_snapshots.indicator` is
free TEXT, so `recall_coverage_pct` rows needed no migration.

```toml
[kb.sessions.slo]
capture_freshness_hours  = 48      # warn if nothing captured in 2 days
ledger_parse_failure_pct = 1.0     # warn above a 1% silent-drop rate
orphan_kb_sessions       = 0       # warn on any dangling session pointer
recall_coverage_pct      = 80.0    # warn if under 80% of served injections land
recall_coverage_window_days = 14   # measure that over 14 days instead of 7

[kb.research.slo]
coderef_resolution_pct = 70.0      # warn below 70% path-shaped citations
```

**The snapshot log.** `kb slo snapshot [--kb NAME]` appends one row per
indicator to a per-kb, **append-only** `slo_snapshots` table (`kb slo log`
reads it back, newest first; `GET /api/kb/<name>/slo/snapshots`). Every run
lands — there is deliberately no skip-if-unchanged, because a flat line is
itself the signal. The daemon **never snapshots on its own**: an operator (or
their cron) decides when a reading is worth keeping, so the log can't quietly
become a retention question. Each row stores the target it was judged by, so
an old reading stays interpretable after you change your targets. There is no
prune and no update path.

### `[kb.<name>.outbound]`

Optional privacy scrub applied **only when an artifact leaves the daemon
for a non-loopback origin** (e.g. through a reverse proxy to an outside
reviewer). Loopback requests are never scrubbed. See the README's
"Outbound scrubbing" section.

| key | type | default | meaning |
|---|---|---|---|
| `strip_kb_prompt` | bool | `false` | Drop any `<template id="kb-prompt">` element before sending. |
| `redactions` | [table] | `[]` | Ordered regex rules; each `{pattern, replacement}` is applied to the full body. An invalid pattern no-ops with a warn. |

A rule that only matches across markup, line structure (`^`/`$`) or exact
whitespace hides its value on a served page, but a `[reader]` or guest search
checks the plain, whitespace-joined text and can still confirm that value:
write rules that match the plain text.

```toml
[kb.work.outbound]
strip_kb_prompt = true
redactions = [
  { pattern = "INTERNAL-\\d{4}", replacement = "[redacted]" },
]
```

### `[kb.<name>.templates]`

Named HTML templates resolvable by `kb new --template <name>`. Keys are
short names; values are paths (prefer absolute — relative paths resolve
against the cwd at `kb new` time). Templates support `{{title}}`,
`{{date}}`, `{{slug}}`, and any `{{key}}` from `--var key=value`.

```toml
[kb.notes.templates]
idea = "/home/me/kb-templates/idea.html"
fix  = "/home/me/kb-templates/fix.html"
```

```bash
kb new --template idea --title "Ring buffer sizing" --kb notes --out notes/ring.html
```

## `[host_paths]`

Which folder of the host is which folder of this daemon. A session records the
paths of the machine the agent ran on (`/home/me/project/notes/plan.html`). A
daemon in a container knows the same file by its mount (`/srv/notes/plan.html`),
so without this table no session is linked to the documents it wrote: the
reader says "No session known" and the session page has no Documents.

Leave the table out when the daemon runs on the host itself.

```toml
[host_paths]
"/home/me/project/notes" = "/srv/notes"
"/home/me/project/docs"  = "/srv/docs"
```

Each line is `host folder = the same folder as this daemon sees it`. Both must
be absolute paths without `..`. The longest host folder that matches a path
wins. A line may point at the folder of a corpus, above it or below it; a line
that touches no corpus is a warning and is ignored. The table links the files of
a session, and it tells kb in which [project](#projectsid) a corpus lies. It never
changes the id of a document.

For a container, Docker can print the lines:

```bash
docker inspect <container> --format '{{range .Mounts}}{{if eq .Type "bind"}}{{printf "%q = %q\n" .Source .Destination}}{{end}}{{end}}'
```

Lines for non-corpus mounts can be left out.

New captures are linked from the next start on. For the sessions already
stored, run the relink once: first without `--apply`, to read what would
change, then with it.

```bash
kb sessions relink-files
kb sessions relink-files --apply
```

The key is [locked](#who-may-change-a-key-over-http).

## `[projects.<id>]`

W3.A — a declarative registry that relabels/merges how sessions are
grouped by project. `<id>` is a stable, operator-chosen key (e.g.
`[projects.kb]`); zero config still gives useful groups via
auto-projects, so this whole table is optional: a session counts to its
repository by the name of the main checkout, whichever worktree it ran in, and
a folder that no saved conversation knows as a repository is a project of its
own. A declared project comes before both. Two repositories whose folders have
the same name count as one project; give one of them an entry here to keep them
apart.

| key | type | default | meaning |
|---|---|---|---|
| `label` | string | the registry id | Display label for this project. |
| `roots` | [string] | `[]` | Absolute path prefixes this project owns (worktrees, renamed subdirs). Empty matches nothing (warn); a non-absolute entry is a hard validation error. |
| `kb` | string | none | Primary `[kb.<name>]` corpus this project maps to, if any. It is the first of the project's corpora. |
| `corpora` | [string] | `[]` | Corpora of this project that lie outside its folders. A name that is no `[kb.<name>]` is a warning. |
| `public` | bool | `false` | The repository in `roots` is public. A corpus inside it is marked where you save. Needs `roots` (warn): without them only the folder where the past sessions of this project ran counts. |
| `code_url` | string | none | kb-code SPA base URL for this project, if any (P7/P8 integration). |
| `code_repo` | string | none | The `:repo` route segment kb-code uses for this project, if any. |

```toml
[projects.kb]
label = "kb"
roots = ["/home/me/project/kb"]
kb    = "research"
corpora = ["reviews"]
public = true
code_url  = "https://kbc.example.com"
code_repo = "kb"
```

**The corpora of a project.** A corpus belongs to a project when its folder lies
in a folder of that project: one of its `roots`, or, for a project without an
entry here, the folder its past sessions started in. With a daemon in a container
the folder of a corpus is read through [`[host_paths]`](#host_paths). Nothing else
is needed for a corpus inside the project; `corpora` is for one that lies elsewhere.

- A corpus can belong to several projects, and a project can have none.
- When two projects without an entry could have a corpus, the nearer folder has it.
- The order is `kb`, then `corpora`, then those found by their folder, by name.

It is only used to offer: the corpus menu lists them under **This project**, a
session and a terminal have a link **Documents of ...**, and a list where you save
offers them first. It changes no search, no recall and no access.

**Who can see a corpus.** Where you save, a corpus is marked `(public)` when it lies
in a folder of a project with `public = true`, and `(open outside)` when it is in
`[reader] corpora` or `[guest] corpora`. kb does not ask the network whether a
repository is public, and does not guess it from a remote: without the `public` line
it does not know. No mark means "not known", not "private".

## A fuller example

```toml
[daemon]
name = "workstation"

[server]
addr = "127.0.0.1:4000"
artifact_host_suffix = ".artifacts.localhost"

[server.rate_limit]
search = 120

[indexer]
reconcile_secs = 30

[ui]
theme = "ink"

[kb.notes]
path = "/home/me/notes"
embedding_model = "bge-small-en-v1.5"
skip_patterns = [".git", "*.tmp"]

[kb.notes.atlas]
k = 8

[kb.work]
path = "/home/me/work-artifacts"
embedding_model = "bge-base-en-v1.5"

[kb.work.outbound]
strip_kb_prompt = true
```

## kb-code.toml (kb-code daemon config)

`kb-code` — the separate, sibling read-oriented code-browsing daemon (see
[`docs/kb-code.md`](kb-code.md)) — reads its own
`kb-code.toml` (default `<KbPaths::new("kb-code").config>/kb-code.toml`,
override with `--config`; schema source of truth:
`crates/kb-code-server/src/config.rs`). It is a **completely separate file**
from `kb.toml` above — the two daemons share nothing but the config-dir
layout convention. This section covers only the sections v0.39 ("The PR
Room" / lip track), S2-B ("Mobile mutations," kb-code v6.0), V77-P3
(the bounded parallel boot walk) and the kb-code review store
(`[review.store]`, `[[review.repos]]`) added; the full section list
(`[server]`, `[indexer]`, `[[repos]]`, `[watcher]`, `[semantic]`,
`[transcripts]`, `[doclens]`, `[github]`, `[kb_daemon]`, `[scip]`,
`[comments]`, `[rails_lens]`, `[review]` — with its `[review.store]` and
`[[review.repos]]` subsections — `[[intel.providers]]`, `[security]`,
`[search]`, `[behavioral]`, …) is enumerated in that file's own module doc.

`[[repos]]` entries carry `name` and `path`, plus an optional
`projects = ["..."]` (default `[]`): extra labels kb's presence relay
(`GET /api/kb/presence`) may call this repo, for a checkout whose directory
name is neither `name` nor the basename of `path` (a bind mount). Matched
case-insensitively, alias first, then `name`, then the path basename; see
`docs/kb-code.md`.

### `[kb_daemon]`

Where the Search-Everywhere box's sessions lane, the join ladder's
session↔commit federation, and the unified inbox's kb lane all federate to
`kb` — the OTHER daemon in this workspace, a separate process/binary. **V76-R4f:
DISABLED unless `url` is configured.** A minimal, `[[repos]]`-only
`kb-code.toml` must never federate against a live kb it was never pointed
at — a throwaway/local install used to inherit kb's own documented default
bind (`127.0.0.1:4000`) and quietly reach for whatever happened to be
listening there.

`enabled` therefore has no static default — it resolves from what the
operator actually wrote:

| `enabled` in toml | `url` in toml | resolved `enabled` |
|---|---|---|
| absent | absent | `false` |
| absent | set | `true` |
| `true` | absent | **boot error**, names `kb_daemon.url` |
| `true` | set | `true` |
| `false` | absent or set | `false` |

i.e. `enabled` defaults to `url.is_some()`; writing `enabled = true` with no
`url` refuses to boot rather than silently defaulting to `127.0.0.1:4000`.
Every kb-federated lane already degrades honestly when the section is off —
an additive `disabled` reason beside the existing `unreachable` one, never a
silent empty and never a `500` — so a daemon with no `[kb_daemon]` at all
still boots and answers every route, just without a sibling kb to ask.

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `url.is_some()` | Master switch — see the table above. |
| `url` | string | none | kb's federation base URL (e.g. `http://127.0.0.1:4000` for a native side-by-side install, `http://kb:4000` for a container deployment). |
| `token_file` | string (path) | none | File holding kb's bearer token — needed whenever kb's `auth_bearer` doesn't see this daemon as loopback (e.g. the docker-published shape, where the container's peer is the bridge gateway IP). The FILE path lives in config, never the secret itself. |
| `public_url` | string | none | The browser-facing base URL for links kb-code's UI builds into kb's own SPA. Falls back to `url` when unset — correct for the native side-by-side install, wrong for a hosted/container deployment where `url` is a container hostname a browser can't resolve. |

```toml
[kb_daemon]
url = "http://127.0.0.1:4000"
```

An existing deployment that already sets `url` explicitly is unaffected by
this amendment — it only changes the behaviour of a `kb-code.toml` that
never configured the section at all.

### `[scip]`

PRR-N12 (N1)'s per-repo SCIP-indexer config — array-of-tables, one
`[[scip.repos]]` entry per repo `kb-code scip run` knows how to index. The
daemon only ever **parses** this table; it never spawns the configured
`command` itself — `kb-code scip run` (kb-code-cli) is the only thing that
executes it, after it printed the command and you confirmed it (`--yes` skips
the question), and only for a daemon on the same machine. A repo with no
`[[scip.repos]]` entry simply reports
`ScipStatus::configured = false` on `GET /api/repos` — this section carries
no implicit per-repo default.

| key | type | default | meaning |
|---|---|---|---|
| `repos` | `[[scip.repos]]` | `[]` | See below. |

One `[[scip.repos]]` entry:

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | — required | Must match a configured `[[repos]] name` exactly. |
| `command` | [string] | — required | Argv array (`command[0]` is the executable, the rest its args) — **never** a shell string; spawned via `Command::new(command[0]).args(&command[1..])`. |
| `output` | string | — required | Repo-root-relative path to the `.scip` file the indexer writes (e.g. `"index.scip"`); `kb-code scip run` chains straight into `scip ingest` against `<repo_path>/<output>` once the indexer exits 0. |
| `langs` | [string] | `[]` | Informational only — surfaced on `GET /api/repos`'s `ScipStatus` and used to compute `docs_total`; never gates or validates the ingest. |

```toml
[[scip.repos]]
name = "kb"
command = ["rust-analyzer", "scip", "."]
output = "index.scip"
langs = ["rust"]
```

### `[comments]`

V72-J1's `comments/1` annotation keyword grammar (`crate::comments::
keywords`). One key. Absent (or an all-blank list) ⇒ the shipped default
set.

**The override REPLACES the default set; it does not extend it.** That is
the point: the default is a *vocabulary*, and a team whose codebase says
`DEBT`/`PERF` wants those eight gone, not eight more. Matching is
case-sensitive, at ASCII word boundaries, anywhere in a comment line, with
the LEFTMOST hit winning; a colon is not required (RuboCop's
`RequireColon` is a rule about how to WRITE an annotation, not about what
exists in the tree).

The effective set is part of the per-row `comments_version` key, so
changing it re-extracts every file rather than leaving rows classified
under the old vocabulary. It is read ONCE at boot — no live reload, same
posture as `[occurrences]`/`[scopes]` — and `GET /api/comments/keywords`
(`kb-code comments keywords`) reports what is actually in force.

| key | type | default | meaning |
|---|---|---|---|
| `keywords` | [string] | `[]` | Uppercase annotation keywords. Empty ⇒ `TODO FIXME OPTIMIZE HACK REVIEW NOTE XXX BUG` — RuboCop `Style/CommentAnnotation`'s six, plus the two extra markers the pre-`comments/1` TODO index scanned. |

```toml
[comments]
keywords = ["TODO", "FIXME", "DEBT", "PERF"]
```

**This narrows `GET /api/todos` too.** That route is a filtered view over
the same index (`kind = annotation` and a keyword in the legacy family
`TODO FIXME HACK XXX BUG`), so a keyword the effective set no longer names
stops appearing there as well — the honest consequence of there being
exactly one scanner over these lines.

### `[rails_lens]`

PRR-N3's operator override for the Rails-lens auto-detection gate
(`frameworks::rails::detect_is_rails`, which greps a repo's working tree for
`config/routes.rb` + a `Gemfile` `gem "rails"`/`gem 'rails'` line). Unlike
`[semantic]`/`[occurrences]` (an explicit on/off default an operator opts
into), the base decision here is auto-detected per repo — this section is a
pair of override lists reached for only when auto-detection is wrong (a
vendored Rails-shaped fixture that isn't really a Rails app, or a Rails app
that keeps `routes.rb` somewhere non-conventional). `disabled_repos` is
checked first — an explicit "never" always wins over an explicit "always,"
which in turn wins over the auto-detected default.

| key | type | default | meaning |
|---|---|---|---|
| `repos` | [string] | `[]` | Repo NAMEs force-**enabled** regardless of auto-detection. |
| `disabled_repos` | [string] | `[]` | Repo NAMEs force-**disabled** regardless of auto-detection (checked before `repos`). |

### `[review]`

`remote_mutations` (S2-B, "Mobile mutations," kb-code v6.0) graduates FIVE
review-mutation route families — finding disposition `PUT`/`DELETE`,
verdict `PUT`/`DELETE`, finding/verdict publish-recording `POST`, and
manual finding create `POST` — off pure loopback-only so a non-loopback
caller carrying a valid bearer token can reach them too (e.g. from a phone
on the same tailnet). **Fail-closed default**: `false` — a non-loopback
caller keeps getting the same `404` a loopback-only route always returned
(never a `401`/`403` that would confirm the route's existence) until an
operator opts in. A loopback caller is unaffected either way. **The
working-tree mutation line never moves**: `checkout`, suggestion apply/
apply-batch, `scip/ingest`, `prs/fetch`, and every OTHER review mutation
(create/snapshot/patch/delete/viewed/gc, `/reviews/pr`, `/reviews/sweep`,
`/reviews/{id}/report`, `findings/import`) stay loopback-only HARD
regardless of this flag — see `crates/kb-code-server/src/review_gate.rs`'s
module doc for the full admission table. `GET /api/identity`'s
`remote_mutations` field mirrors this setting for capability discovery
(never required — the SPA renders a small "Remote review mutations: on/off"
chip on Home when present, but every route enforces the gate itself).

`[review]` also carries the two review-store subsections documented below —
`[review.store]` and `[[review.repos]]` (the store `[[repos]]` entries are
matched against, the fetch-credential ladder, the store root). They are
separate TOML tables nested under the same `[review]` block; the gotcha that
governs where each key lands is stated under `### [[review.repos]]` below.

| key | type | default | meaning |
|---|---|---|---|
| `remote_mutations` | bool | `false` | Admit a non-loopback bearer caller on the five graduated route families. |

```toml
[review]
remote_mutations = true
```


### `[review.store]`

RS-U3's kb-owned review store — one bare git store per repo, holding that
repo's refs so a review read is served from the store instead of the user's
working tree. The whole table is optional and is resolved **once at boot**
(`crates/kb-code-server/src/review_store/settings.rs`'s
`StoreSettings::resolve`, from `ReviewStoreSection` at
`crates/kb-code-server/src/config.rs:1465`); there is no live reload.

| key | type | default | meaning |
|---|---|---|---|
| `root` | string (path) | `<state_dir>/git` | Where the stores live. `~` is expanded (`review_store/settings.rs:165-170`); absent ⇒ the daemon's own `kb-code` state dir joined with `git` (`crates/kb-code-server/src/config.rs:1467-1468`, `review_store/settings.rs:32-33`). Every store is one bare repo at `<root>/<uuid>.git` (`seed::store_dir`, `review_store/seed.rs:258-261`) — nothing else lives under `root`, and the `keys/`/`ssh/` directories the section's own doc comment names (`crates/kb-code-server/src/config.rs:1449`) deliberately do **not** follow it. (This build creates neither directory: its fetch ladder has no deploy-key rung — see `credential` below.) **Must be absolute, and must neither sit inside nor contain any configured `[[repos]]` entry or its git directories** (work tree, `.git`, shared common dir) — see "the store-disabled guard" below. |
| `seed_on_boot` | bool | `true` | Seed `absent` stores in the background after boot, for repos that already have reviews (`crates/kb-code-server/src/config.rs:1471`). **Local only — no credential, no network**: a boot seed never fetches, and base branches arrive with the first explicit `store sync` or capture (`review_store/boot.rs:15-18`). |
| `allow_inherited_credentials` | bool | `false` | Whether the ambient-environment (`inherit`) rung of the fetch ladder may be used at all (`crates/kb-code-server/src/config.rs:1490`). **`false` (the default) REMOVES the rung**: under `auto` it is **skipped** with the recorded reason `allow_inherited_credentials = false` (`review_store/cred.rs:1126-1138`), and an explicit `credential = "inherit"` is a **refused error**, not a fall-through to another rung (`review_store/cred.rs:1010-1016`). `inherit` is the weakest rung — the only one that neither clears the environment nor resets `credential.helper` — so an unconfigured daemon does not start there; set this to `true` to opt back in (a deliberately ambient-identity install), which resolves amber rather than silently (`cred_kind = inherit`, a `credential-inherit` doctor warning). |
| `base_fetch_timeout_secs` | integer (seconds) | `1800` (30 min) | The deadline for **one base (network) store fetch** — the fetch a review `create`/`snapshot`/`store sync` makes against the forge (`crates/kb-code-server/src/config.rs:1491-1517`). **A configured value outside `10 × WORK_FETCH_TIMEOUT … SEED_FETCH_TIMEOUT` (1200 s … 3600 s) is still honoured — it is your lever — but it warns, and the warning is a `store doctor` finding.** Both directions are real: below the floor the fetch is killed before a 748 MB clone can transfer, which is the defect this key exists to fix; above the ceiling a base fetch outlives the whole-clone seed import that precedes it. The compile-time pins guard the DEFAULT only — a configured value is range-checked at boot, not by the compiler. Absent ⇒ the daemon's own `BASE_FETCH_TIMEOUT` (`review_store/git.rs:135`), resolved at boot into `StoreSettings::base_fetch_timeout` (`review_store/settings.rs:140-147`, `review_store/settings.rs:202-224`) and threaded into the store spawner once (`review_store/git.rs:578-585`, `review_store/registry.rs:481-482`); every base fetch reads it back off the spawner (`review_store/git.rs:570-576`) — there is no second path to the value. **Why 1800 and not 30:** the fleet this store exists for is five member clones carrying ~3.6 GB of `.git` between them, one ~748 MB (README §5.2); 1800 s moves that clone at a sustained ~0.4 MB/s, and a 30 s bound could not (it is exactly what failed the U13 acceptance run's `create` and `snapshot`). **It is still a hard deadline**, enforced on the fetch's whole PROCESS GROUP, which is SIGKILLed when it expires (`review_store/proc.rs:181-198`) — a hung fetch cannot wedge a store. `0` is **not** "no deadline": it is refused at resolve time with a warning and the default is used (`review_store/settings.rs:204-210`). |

### `[[review.repos]]`

Per-repo store settings — array-of-tables, default `[]`, resolved into a
`name → RepoStoreSettings` map at boot (`crates/kb-code-server/src/config.rs:1440`, `crates/kb-code-server/src/config.rs:1526`;
`review_store/settings.rs:225-274`). One entry per `[[repos]]` name; several repos can share
one store, and the first member carrying an entry is the one whose settings
drive the store-wide fetch credential (`review_store/registry.rs:402-446`).
The enum-valued keys are held as raw strings by serde and parsed tolerantly
at resolve time, not by the deserializer.

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | — required | A configured `[[repos]]` name — the join key; an entry naming no configured repo is meaningless. Trimmed before matching; a blank name, a name matching no `[[repos]]`, or a duplicate is **ignored with a warning, never an error** (`crates/kb-code-server/src/config.rs:1528`; `review_store/settings.rs:226-243`, where a duplicate keeps the FIRST entry). |
| `base_url` | string | none | Rung 2 of the registration base-URL ladder (`review_store/ladder.rs:6-7`) — below the explicit `store set-base-url` rung, so an operator statement always wins. Must name a forge project URL; anything else is refused as `base-url-invalid` (`review_store/ladder.rs:246`, `review_store/ladder.rs:263-281`). If the repo already has a store and the URL normalizes to a different store key, that is a **doctor error** — "a store is never re-keyed" (`review_store/routes.rs:256-265`) — not a silent re-key. |
| `credential` | enum | `auto` | `auto \| gh-cli \| deploy-key \| token \| anonymous \| inherit \| none` (`crates/kb-code-server/src/config.rs:1532`; `review_store/cred.rs:706-717`). A pinned rung that fails is an error, never a fall-through. `deploy-key` **parses but is refused at resolve time in this build** — "deploy keys are Phase 2" (`review_store/cred.rs:985-989`); under `auto` that rung is recorded as skipped, not tried (`review_store/cred.rs:1068-1073`). Unknown value: warning + `auto`. |
| `gh_user` | string | none | Which `gh` account must answer, for the `gh-cli` rung (`crates/kb-code-server/src/config.rs:1534`; `review_store/cred.rs:545-554`). Setting it **binds the store to that account**: with a pinned `gh_user` or a recorded `cred_account`, any gh-cli failure — logged out, `gh` missing, keyring locked, `gh` too old — **stops the ladder** rather than falling through to `token_file`/`anonymous`/`inherit`, which would silently swap the identity the store fetches as (`review_store/cred.rs:1037-1054`). A different account answering later is a typed `credential-account-mismatch` (`review_store/cred.rs:118-125`, `review_store/cred.rs:563-583`). |
| `token_file` | string (path) | none | An owner-only token file for the `token` rung; `~` is expanded (`crates/kb-code-server/src/config.rs:1536`; `review_store/settings.rs:265-269`). **Read on the `token` rung AND on rung 4 of the `auto` ladder** — the latter whenever `token_file` is configured, the remote has an https form, and no `gh_user` is pinned and no account is recorded. That is the DEFAULT posture (neither `gh_user` nor a recorded `cred_account` is set unless you set them), so configuring `token_file` alone and leaving `credential = "auto"` DOES open the file on every fetch. Only if the file is owner-only — mode `0600`/`0400`, the same rule as `[github] token_file`; anything group- or world-readable is refused unread (`review_store/cred.rs:919-925`). |
| `default_branch` | string | none | Pins the project's default branch (`crates/kb-code-server/src/config.rs:1537`). Read as the first rung of the default-branch ladder, ahead of the store's cached forge symref and its `refs/remotes/base/*` candidates; when it is set the forge `ls-remote --symref` probe is skipped entirely (`review_base/capture.rs:1012-1031`, `review_base.rs:687-723`). Also the documented fix for the `default-branch-guessed` / ambiguous-default refusals (`review_base.rs:704-723`). |
| `forge` | enum | `auto` | `auto \| github \| gitlab \| gitea \| forgejo \| bitbucket-server \| none` (`crates/kb-code-server/src/config.rs:1539`; `review_store/settings.rs:50-61`). Unknown value: warning + `auto`. `auto` is resolved against the store key's host and detects **only** `github.com`, `gitlab.com` and `codeberg.org` (→ `forgejo`); every other host is *unknown* and must be named with `forge = …` (`review_store/settings.rs:98-109`). **GitHub is the only forge verified in this build** (`review_store/settings.rs:111-114`). |

```toml
[review]
remote_mutations = false

[review.store]
root = "/var/lib/kb-code/kb-code/git"
seed_on_boot = true
base_fetch_timeout_secs = 1800

[[review.repos]]
name = "kb-rs"
base_url = "https://github.com/acme/kb-rs.git"
credential = "gh-cli"
gh_user = "octo-builder"
default_branch = "main"

[[review.repos]]
name = "internal-tools"
credential = "token"
token_file = "~/.config/kb/kb-code/store-token"
```

**TOML ordering.** A `[review]` key such as `remote_mutations` must appear
**before** any `[review.store]` or `[[review.repos]]` header: TOML binds every
bare key to the most recently opened table, so a `remote_mutations` line
written after one of those headers is read as a key of that subtable and the
`[review]` default silently applies instead.

**Behaviour that is not per-key.**

- **Tolerant enums.** `credential` and `forge` are parsed
  case-insensitively after trimming, and an unrecognised value produces a
  warning (collected in `StoreSettings::warnings`, logged at boot and shown
  by `store doctor`) plus a fall-back to the default — a typo never stops the
  daemon (`review_store/settings.rs:1-5`, `review_store/settings.rs:50-61`, `review_store/cred.rs:706-717`).
- **A slow fetch and a hung fetch are not told apart.** The deadline is one
  number and the only thing it can do is kill: `proc::run` polls the child and,
  past the deadline, `killpg`s the group (`proc.rs:181-198`) — there is no
  progress signal in the capture (a stalled socket and a transferring one are
  the same bytes), so a fetch that is making headway and one that is wedged
  are indistinguishable, and the second is only prevented from wedging the
  store by being killed. `base_fetch_timeout_secs` is therefore the whole
  operator lever: raise it for a big clone on a slow link, lower it for a
  small one where a fast failure is worth more than a patient wait. A real
  liveness signal (bytes on the wire, a negotiated rate floor) would be a
  separate design change to `proc.rs`, not a knob.
- **Three ignored-entry classes.** A `[[review.repos]]` entry is dropped with
  a warning, and the rest of the config keeps working, when it has no `name`,
  when its `name` matches no configured `[[repos]]`, or when the same `name`
  appears twice (first entry wins) — `review_store/settings.rs:226-243`. None of the three
  is a boot error.
- **What the `auto` ladder actually reads.** `auto` is not "try nothing
  unless pinned". Rung 4 opens `token_file` whenever it is configured, the
  remote has an https form, and no `gh_user` is pinned and no account is
  recorded (`review_store/cred.rs:1092-1105`; the binding predicate is `review_store/cred.rs:1042`) — and
  that last condition is the DEFAULT, since neither key is set unless you
  set it. So `token_file` is read on the default path, not only on
  `credential = "token"`. Pin `gh_user` (or let a first successful fetch
  record `cred_account`) to make a gh-cli failure stop the ladder at rung 2
  instead of reaching the token file. The file is only ever OPENED if it is
  owner-only; a group- or world-readable one is refused unread, so a
  mispermissioned file leaks nothing — it just never produces a credential.
- **The `[[repos]]` dependency.** `name` is a `[[repos]]` name, so
  `[[review.repos]]` only has meaning next to a `[[repos]]` table of
  `{ name, path }` entries (`crates/kb-code-server/src/config.rs:498-502`) — this file cross-references
  `[[repos]]` but does not document it. A `[[review.repos]]` entry that names
  nothing configured is ignored, so a typo in a repo name degrades to "no
  store settings for that repo", not to a boot failure.
- **The store-disabled guard.** A `root` that is not absolute, or that
  overlaps any configured `[[repos]]` entry — its work tree, its `.git`
  directory, or its shared git COMMON DIR, the directory the store actually
  fetches from — in either direction (both sides canonicalised first, so
  `..` and a symlinked parent cannot sneak past) sets
  `StoreSettings::disabled` with the reason
  (`review_store/settings.rs:171-183`, `review_store/settings.rs:331-361`). The store is then disabled
  for that boot and `store doctor` reports it as a `store-disabled` error
  beside the warnings (`review_store/routes.rs:158-166`); reads fall back to
  the user repo exactly as they did before the store existed.
- **Derived, not configurable.** Three paths are computed by the daemon from
  its own state dir and are deliberately **not** moved by `root`
  (`review_store/settings.rs:275-278`): `<state>/git-home` (`GIT_HOME_DIR`, the `HOME` for
  scrubbed store git calls), `<state>/backups` (`BACKUPS_DIR_NAME`, where
  `store-<uuid>-<ts>.bundle` lands — a bundle has to survive a store removal
  or a bad `root`), and `<state>/review-store-restore-guard.json`
  (`RESTORE_GUARD_FILE`, the restore-guard sentinel, which must sit outside
  the sqlite volume so that restoring `index.db` alone can never also roll
  the sentinel back — the asymmetry its epoch-rollback detector depends on;
  see `review_store/maint.rs`'s `restore_guard`) (`review_store/settings.rs:42-48`). There
  is no key that moves any of them.

#### Deployment decision: forge features stay local-only until the store is pinned

This is an operator policy for a deployed kb-code, not a new code path. On a
deployed daemon, leave the review-store **forge features** (PR fetch,
`start-pr`, PR drift probes, a PR-based `retrack`) switched off for a repo —
use local review only (snapshot, diff, comments, findings on a local branch) —
until BOTH of these are configured for it: an `https://` remote (`base_url`),
and a pinned, owner-only `token_file` (mode `0600`/`0400`) selected with
`credential = "token"`. Leave `allow_inherited_credentials` at `false`.

Why: a deployed daemon's ambient credentials are whatever its service account
happens to hold; an `ssh`/`git@` remote cannot use a token at all; and the
`auto` ladder described above can read `token_file` or fall to other rungs
without the operator having chosen an identity. A pinned `https` remote plus a
pinned token file is the one shape where the identity a fetch runs as is
written down in config rather than inferred.

### `[[intel.providers]]`

PRR-L2's lip/1 provider registry (`crate::lip`) — the live-LSP overlay
(`precision: "lsp-live"`) that sits ahead of the deterministic SCIP/
resolve-ladder tiers for a configured `(repo, lang)` pair. Array-of-tables,
mirroring `[scip]`'s per-repo shape; empty by default (no repo carries a
live-LSP overlay until explicitly configured). The language server behind a
provider runs code from the repository it opens, so only list repositories you
trust; [`providers/README.md`](../providers/README.md) says which code. `[semantic]`-style allowlist
semantics: a provider only applies when **both** its `langs` and `repos`
lists name the pair — an empty `repos` opts in **zero** repos, never "every
repo."

| key | type | default | meaning |
|---|---|---|---|
| `providers` | `[[intel.providers]]` | `[]` | See below. |

One `[[intel.providers]]` entry:

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | — required | This daemon's own label for the provider (need not match the adapter's own `server_name`); echoed back on `GET /api/repos`'s `intel.provider`. |
| `url` | string | — required | Base URL of the running `kb-lip` instance (e.g. `"http://127.0.0.1:4841"`). |
| `langs` | [string] | `[]` | Language ids this provider covers (e.g. `["ruby"]`). |
| `repos` | [string] | `[]` | Allowlist of `[[repos]] name`s this provider applies to — empty means none, not all. |

```toml
[[intel.providers]]
name  = "ruby"
url   = "http://127.0.0.1:4841"
langs = ["ruby"]
repos = ["my-rails-app"]
```

The provider itself — `kb-lip`, a new crate/binary (`crates/kb-lip`) that
adapts one LSP process to the closed `lip/1` HTTP protocol — is configured
and run separately from `kb-code-server`; see
[`providers/README.md`](../providers/README.md) for the full walkthrough
(installing a language server, the reference `ruby-lsp.toml`/
`solargraph.toml` configs, the blob-guard mechanism, and live-smoke evidence
against a real Rails app). S2-D adds four more reference configs alongside
those two — `rust-analyzer.toml`, `typescript-language-server.toml`,
`pyright.toml`, and `gopls.toml` (ports 4845/4847/4849/4851, one language
each) — plus matching `Dockerfile.rust`/`Dockerfile.typescript`/
`Dockerfile.python`/`Dockerfile.go` sidecar images, all reference-only and
never CI-built, same posture as `Dockerfile.ruby`.

A repo can legitimately carry **more than one** `[[intel.providers]]` entry
— a mixed-language repo like kb itself (Rust + TypeScript) is the motivating
case. `GET /api/repos`'s `intel` field stays single-valued (the FIRST
config-order match, back-compat); `intel_providers` (additive) is the full
array of every provider entry naming a given repo, in config order — same
`{provider, langs, alive, server_version}` shape as `intel`, just one row per
matching provider instead of one.

### `[server]` — V70-A2 hardening keys

`addr` is the pre-existing listen address. V70-A2 ("local-daemon
hardening," the v7 security critique's SEC-02/SEC-15) adds `hostnames` and
`git_fanout`; the other `git_` keys limit what one git command may take.

| key | type | default | meaning |
|---|---|---|---|
| `hostnames` | [string] | `[]` | Non-loopback `Host:` values this daemon answers to, beside the always-allowed loopback forms (`localhost`, `127.0.0.1`, `[::1]`, `::1`, any port). |
| `git_fanout` | int | `4` | Expensive git reads (blame, a log, a diff of many files, a merge check) that all pages together run at once. `0` is coerced to `1`. |
| `git_timeout_secs` | int | `120` | Seconds one git read of a page may run, and may wait for its turn. After that the page answers `504` or `503`. At least `5`. |
| `git_background_timeout_secs` | int | `1800` | Seconds one git command of background work (the index, the live mirror, the history walks, a review job) may run, and one that changes a clone. At least `60`, and never less than `git_timeout_secs`. |
| `git_output_max_mib` | int | `32` | MiB one git read of a page may print. More is a `413`, never a shortened answer. Between `1` and `1024`. |

**When to change the git limits.** Raise `git_timeout_secs` if pages of a very
large repository answer `504` on a host that is only slow. Lower `git_fanout`
if page loads make the disk busy; raise it on a fast disk with many readers.
Every page may hold `git_output_max_mib` in memory a few times over, so keep
it small in a container with little memory. What happens at a limit is in
[kb-code.md](kb-code.md#limits-on-git).

**`hostnames` and the DNS-rebinding gate.** kb-code's `Host` allowlist is
enforced **unconditionally for a loopback peer** (the raw TCP peer - a
forged `X-Forwarded-For` cannot move that, and the name is read from `Host`
or, when absent, the request-URI authority) — that is the rebinding
attack (the victim's browser resolves `attacker.com` to `127.0.0.1`,
connects from the box, and inherits the daemon's tokenless loopback
bypass), and closing it needs no configuration. For a **non-loopback**
peer the check is enforced only once `hostnames` is non-empty, so an
already-deployed reverse-proxied daemon (e.g. `kbc.example.com`, where
`auth_bearer` is the real gate) does not go dark on upgrade; the daemon
logs one boot warning naming this key when it binds non-loopback with the
list empty. **Set it in any reverse-proxied deployment** to get strict
Host checking on every peer:

```toml
[server]
addr = "0.0.0.0:4747"
hostnames = ["kbc.example.com"]
```

Origins are checked against the same allowlist (plus the request's own
`Host`, plus every `[doclens] origins` entry) — an absent `Origin` passes,
matching kb's own `origin_allowlist` rule for curl/CLI/in-process callers.
The exception is a request that the browser marks as loaded by a page of
another site (`Sec-Fetch-Site: cross-site`), such as an image: it is refused.
A link from another site still opens.
Full admission table: `crates/kb-code-server/src/security/origin.rs`.

The kb reader's Code chip (hint-first, upgraded by kb-code's doc-lens reads) needs
the kb origin in `[doclens] origins`; without it the browser blocks those reads
and the chip stays hint-worded, never reading as verified.

### `[security]`

V70-A2's denylist + strict-mode knobs (SEC-13, SEC-02).

| key | type | default | meaning |
|---|---|---|---|
| `secret_globs` | [string] | `[]` | Extra denylist globs, **additive** to the built-in floor — config can widen the policy, never narrow it. |
| `strict_request_header` | bool | `false` | Require `X-Kbc-Request: 1` on EVERY mutating `/api` request, not only browser-originated ones (those carrying an `Origin`). |

The built-in floor, always enforced, on `GET /api/file`, `GET /api/pack`
and every other content-returning read: `.env`, `.env.*`, `*.key`,
`*.pem`, `*.p12`, `*.pfx`, `id_rsa*`, `config/master.key`,
`config/credentials/*`, `*.sqlite3`, `*.keystore`. A match is a typed
`403` (`urn:kb:errors:redacted-by-policy`) naming the matched **pattern**,
never the bytes. A pattern containing `/` matches the repo-relative path;
every other pattern matches the basename; `*` never crosses a `/`. Case is
ignored, and so are extra slashes and `.` segments. The pattern is checked
against the path as asked for and against the file it leads to, so a symbolic
link cannot give a secret another name. Anything under a `.git` directory is
refused the same way.

A file that matches is also left out of the index. It does not appear in the
files, symbols or text search, nor in the reader's file tree. The plain
directory listing (`GET /api/tree`) still shows its name. Note that `.env.*`
covers `.env.example` too. After you add a pattern, restart the daemon: the
boot walk removes the rows stored earlier. Symbolic links are not indexed
either.

Separately, served text is content-sniffed for private-key headers,
AWS-shaped access keys and line-leading `password=`/`secret=` assignments;
a match sets an additive `redaction_hint: true` on the file wire and
**withholds nothing** — the denylist refuses, the hint only informs.

`strict_request_header` is a tightening opt-in. By default the
`X-Kbc-Request: 1` requirement applies to requests carrying an `Origin`
(every browser-driven mutation), which is what stops a page on another
localhost port from driving this daemon; turning it on extends the
requirement to `curl`/CLI callers too (`kb-code` already sends the header
on every request).

```toml
[security]
secret_globs = ["*.enc", "deploy/*.yml"]
strict_request_header = true
```

### `[search]`

V71-D1's per-signal ranking flags for the Search-Everywhere box
(`crates/kb-code-server/src/search/Factors`, design D3). One boolean per
FACTOR — kb's own MI-W5.R amendment is the precedent: a single omnibus
"smart ranking" switch is what forced that milestone to split its flag after
a bench measured only one of its two factors.

| key | type | default | meaning |
|---|---|---|---|
| `frecency` | bool | `true` | Files lane: an additive open-history recency boost (3-day half-life, capped) blended into the fuzzy score. Shipped ON since W2.1 — this key only makes it switchable and explainable. |
| `demote_generated` | bool | `false` | Multiply a vendored/generated path's score by 0.5 (`node_modules/`, `vendor/`, `dist/`, `build/`, `target/`, `tmp/`, `*.min.js`, `db/schema.rb`, lockfiles…). A demotion, never an exclusion. **Off by default: plausible but unmeasured** — no bench has scored it, and the MI-W5.R rule is that an unmeasured factor ships off. |
| `lexical_rarity` | bool | `true` | Text lane: order files by the rarity of the identifier atoms they actually matched (dual whole-token + camel/snake sub-token tokenisation, document frequency counted across the result set) instead of alphabetically. On by default because the order it replaces (`ORDER BY path`) is not a relevance signal at all, and because it is derived purely from the query and the hits in hand — nothing learned, nothing personal. |

A factor whose flag is off is **skipped entirely**, not multiplied in as a
neutral `1.0` — so the arithmetic with it off is byte-identical to the
arithmetic before it existed — and it is surfaced on `explain:1`'s
per-hit decomposition **iff its own flag is on**. The hard `exact` →
`prefix` → `fuzzy` tier ladder is deliberately NOT a flag: it is structural,
sits above every factor, and no configuration can let a learned signal
displace an exact name match.

```toml
[search]
frecency = true
demote_generated = false
lexical_rarity = true
```

### `[indexer]`

V77-P3's bounded PARALLEL boot-walk knob — a large-repo re-measure (a
GitLab CE mirror, ~75k tracked files) found the boot HEAD-tree walk running
at ~99% of ONE core with the rest of the box idle: `sink::step_boot_job`'s
per-chunk pure per-blob work (read the blob, run the tree-sitter symbol +
highlight passes, `ingest::extract_pure`) was entirely sequential. This
section's one key bounds how many of those blocking tasks run at once per
chunk; the Store side stays single-writer regardless (`crates/
kb-code-server/CLAUDE.md`'s invariant 11 amendment).

| key | type | default | meaning |
|---|---|---|---|
| `walk_workers` | usize | `min(available cores, 4)` | Bounded concurrency for the boot walk's parallel extraction fan-out. `0` is coerced to `1` — never zero concurrency. The default mirrors kb-core's own embedder CPU cap (`crates/kb-core/src/embed_ipc.rs`): this host class is documented as IO-bound (HDD RAID5 — root `CLAUDE.local.md`'s build rules), so saturating every core buys little and risks disk-seek contention against sibling processes on a shared box. |

```toml
[indexer]
walk_workers = 4
```

Not this daemon's own `[indexer]` in the kb-only sense — kb.toml's
`[indexer]` section (above) governs a completely different daemon's
periodic-reconciliation cadence; this is kb-code's OWN `[indexer]`,
scoped to the single boot-walk fan-out knob described here.

## daemons.toml (fleet discovery)

`~/.config/kb/daemons.toml` (same config dir as `kb.toml`; honours
`KB_CONFIG_DIR`/`KB_HOME`) lists the daemons the cross-daemon tooling
sweeps — `kb fleet status` fans out identity/stats/open-error probes to
every entry. The SPA keeps its *own* daemon list in
`localStorage["kb:daemons"]` (managed from the Settings page); the two
lists are independent.

```toml
# ~/.config/kb/daemons.toml
[daemon.laptop]
endpoint = "http://127.0.0.1:4000"

[daemon.server]
endpoint = "https://kb.example.com"
```

Each entry is just a name + `endpoint`. If the file is absent, the fleet
verbs default to a single `local` entry at `http://127.0.0.1:4000`. The
bearer token for an auth-on daemon comes from `~/.config/kb/token` (the
same file the rest of the CLI uses).

## secret.toml (keys and passwords)

`~/.config/kb/secret.toml` (same config dir as `token`; honours
`KB_CONFIG_DIR`/`KB_HOME`) is read by `kb secret` on the machine where the
agents run, and by nothing else: no daemon reads it, and no route changes it.
Without the file the defaults below hold. An unknown key is an error.

```toml
# ~/.config/kb/secret.toml
provider = "proton-pass"   # default, and the only one there is
vault = "Agents"           # default: the one vault kb looks in and saves to
timeout_secs = 30          # default: for each call to the password manager

[proton-pass]              # what only this provider has; all of it optional
command = "pass-cli"                      # default: looked up on PATH
session_dir = "~/.local/share/kb-agents"  # PROTON_PASS_SESSION_DIR
key_provider = "fs"                       # PROTON_PASS_KEY_PROVIDER: fs, keyring or env
token_file = "~/.config/kb-agents-token"  # an access token: kb logs in again with it
login = "sh ~/bin/agents-login.sh"        # shown when the login is over; never run
```

What `[proton-pass]` leaves out comes from the environment, as for `pass-cli`
itself. Set `session_dir` and `key_provider` here when more than one agent
program uses the vault: some pass their own environment on to what they run, and
some do not. Agents can read `vault`, `login`, `command`, `session_dir` and
`key_provider` in a message of kb, so no token belongs in them; `token_file` is
the path of a file, not the token. The token in `token_file` (mode 600) goes to `pass-cli` in its
environment only. See [secrets.md](secrets.md).
