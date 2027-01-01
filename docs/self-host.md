# Self-host kb (v0.4+)

Production deployment guide. v0.4 added bearer-token auth + rate
limiting on `/api/*` (with a loopback bypass so local dev is
unaffected) and mDNS daemon advertisement. v0.6 made the artifact
host suffix + parent origin configurable so the daemon can be
fronted on any domain. The kb-server itself stays plain HTTP — a
reverse proxy in front (Traefik in this guide) terminates TLS for
`*.artifacts.<domain>` plus the parent SPA origin.

## Platforms (Linux · WSL2)

kb runs on Linux and Windows via WSL2 (a real Linux kernel). Native Windows
is not supported — use WSL2.

- **ONNX Runtime is statically bundled** into `kb-embedder` (no system
  onnxruntime needed at runtime — the binary is self-contained, no
  `ORT_DYLIB_PATH`). Binaries are fetched from a CDN at build time; for
  offline/air-gapped builds set `ORT_LIB_PATH=<dir>`
  (`ORT_LIB_LOCATION` is the deprecated alias; `ORT_STRATEGY` does not exist) to link a local ONNX Runtime. Only `kb-embedder`
  links it; `kb` and `kb-server` carry no ORT.
- **Paths** default to platform-native dirs. Override on any OS with `KB_HOME`
  (→ `<home>/{state,config,cache}`) or the per-dir `KB_STATE_DIR`/`KB_CONFIG_DIR`/
  `KB_CACHE_DIR` (handy for containers; `XDG_*` only applies on Linux).
- **WSL2 file watching:** native inotify does **not** fire for corpora on Windows
  drives (`/mnt/c/...`, DrvFs/9p). Either keep the corpus in the Linux filesystem
  (e.g. `~/corpus`), or set `[indexer] watch_mode = "poll"`. The periodic
  `reconcile` pass is the correctness backstop regardless — it re-walks on
  `reconcile_secs` (default 60s); lower it for faster pickup on `/mnt`.

> **⚠️ Never point two daemon processes at the same state dir.** The
> storage actor's single-writer guarantee (kb-core invariant #2) is
> **per-process only** — sqlite is opened in WAL mode with a 5s
> `busy_timeout` and lance has no advisory/cross-process lock at all.
> There is **no flock or cross-process guard** on `KB_HOME` (or the
> per-kb `<state>/<kb>/{index.db,lance/}`). Two daemons (or two
> machines) writing the same corpus state — including via Syncthing,
> NFS, SMB, or an iCloud/Dropbox-synced folder — **will** corrupt
> `index.db` and/or the `lance/` dataset; sqlite WAL semantics assume a
> single local writer, and lance's optimistic-commit protocol is not
> designed to arbitrate across independent OS processes on different
> hosts. **One physical state dir, one daemon, always.** If you need
> access from a second machine, run **one daemon** and reach it over
> the network as a remote bearer-token client (see [Bearer-token
> auth](#bearer-token-auth-v04) below) — do **not** sync or
> network-mount the state dir itself. See
> [docs/multi-machine.md](multi-machine.md) for the supported
> multi-machine topology.

## Threat model

- **Personal/local (v0.3 default):** daemon binds `127.0.0.1:4000`,
  no token written, no proxy. Loopback bypass means the existing
  CLI/SPA flow is unchanged.
- **Self-host/team (v0.4+):** daemon binds an internal address the
  proxy can reach (the docker bridge `172.17.0.1:4000` for a
  Dockerised Traefik on the same host, or `127.0.0.1` for a
  host-installed proxy). Traefik terminates TLS on the public IP and
  every `/api/*` request needs `Authorization: Bearer <token>` (a shared
  token or a registry token; every admitted identity is a full
  co-operator - kb has no per-kb ACLs inside that tier, the corpus
  mount is the access boundary). Comments, atlas
  recompute, and search are rate-limited per token. Set `[server]
  hostnames` to the names the proxy publishes: that is what makes the
  DNS-rebinding `Host` check apply to proxied peers (see
  [SECURITY.md](../SECURITY.md)).

- **Reader links (opt-in, a second trust boundary).** `[reader]` lets ONE
  extra Host (for example `reader.example.com`) serve a sanitised view (read-only,
  unless a token is granted comments or one user's reading state) of an explicit
  allowlist of corpora to whoever holds a link token, with
  no login and no `/api` access, for a browser that cannot run the SPA (an
  e-ink reader). The operator tier above is unchanged and the section is off
  by default; see [configuration.md](configuration.md#reader) for the keys and
  the deployment notes (what the edge must and must not do for that Host: no
  bearer injection, no SSO, no access log or a redacted one, https only, a
  tight rate limit; when a link may comment or read as a user it must also
  forward `POST`, with bodies up to 64 KiB).

- **Guest keys (opt-in, a third trust boundary).** `[guest]` lets ONE more
  Host (for example `guest.example.com`) answer `/g/v1` to an agent that is not
  yours and holds a `kbg_` key: text views of an allowlist of corpora and, if the
  key is granted it, a drop box whose content stays inert until you promote it,
  and the conversation of your sessions in progress in the directories you list
  (`session_roots`, empty by default). It reaches nothing else: no `/api`, no
  memory, slate or dispatch, and it cannot write to a terminal. What a guest
  reads has left the machine: pausing or revoking stops
  new calls and recalls nothing. The edge rules differ from the reader's in one
  way that matters: the guest sends its own `Authorization` header and the
  edge must pass it through. See [Publishing the guest Host](#publishing-the-guest-host)
  and [guest-agents.md](guest-agents.md).

The artifact subdomains (`<id>.artifacts.<domain>`) intentionally stay
auth-free — they serve sandboxed HTML that is meant to be embedded in
iframes by the SPA. An artifact id is an unkeyed `sha256(source-relative
path)[:12]`, so the id of any common path (`index.html`, `README.md`) is
computable by anyone: **gate `*.artifacts.<domain>` at your edge** with the
same access control as the SPA host. The `outbound` scrubbing layer (v0.3 G3) runs on
non-loopback requests to those subdomains, so any prompt or PII can be
stripped before bytes leave the box.

### Fail-closed on a token-less public bind

The daemon **refuses to start** if it is told to bind a **non-loopback**
address (anything other than `127.0.0.1` / `::1` — including the
catch-all `0.0.0.0`) while neither a shared token nor a per-user token
registry is configured. A token-less
public bind would otherwise expose every `/api/*` verb — including the
destructive `DELETE /api/kb` — to the whole network with no
authentication, which is the single worst misconfiguration for this
daemon. The boot fails with an explicit message naming the token file.

To run a public bind you therefore do **one** of:

- **Configure a token** (recommended for a direct bind): `kb token generate`
  writes `~/.config/kb/token` (mode 0600); restart the daemon. Off-loopback
  requests then need `Authorization: Bearer <token>`.
- **Set `KB_ALLOW_NO_AUTH=1`** when an **upstream proxy is the
  authentication gate** (Authelia, oauth2-proxy, …) and you deliberately
  run kb token-less behind it. This is a loud, explicit opt-out — without
  it the daemon will not bind a public address unauthenticated.

The same rule is enforced a second time at request time: even on a
loopback bind (the reverse-proxy-on-the-same-host case), a request whose
genuine client is **not this machine** (its `X-Forwarded-For` chain names any
other address, or cannot be read; see `trusted_proxies` below) is rejected `401` when
no token is configured and `KB_ALLOW_NO_AUTH` is unset, rather than
silently bypassing. (The `kb.example.com` reference deploy binds `0.0.0.0`
*and* mounts a token, so neither gate fires there.)

### Artifact bytes are non-executable on the API origin

`GET /api/kb/{kb}/artifact/{id}` returns artifact source bytes inline on
the **parent (trusted SPA) origin** — for `kb get --format html`, the SPA
download control (`?download=1`), and `kb pull`. Interactive artifacts are
meant to render only on the isolated `<id>.artifacts.<suffix>` **subdomain**,
so this main-origin endpoint hardens the bytes against ever executing in
the trusted origin: it always sends `X-Content-Type-Options: nosniff` and
`Content-Security-Policy: sandbox` (a unique opaque origin with scripts,
forms, and same-origin access disabled). Header-blind byte consumers (the
CLI) and the save-to-disk download path are unaffected.

### The web app cannot be framed

Every HTML page on the main host sends
`Content-Security-Policy: frame-ancestors 'none'` and `X-Frame-Options: DENY`.
A dashboard or portal that shows kb in an `<iframe>` gets the browser's error
page; link to kb instead. Do not strip these headers at the proxy: without them
any page you visit could place the web app under a decoy button. Artifact pages
have their own policy (`frame-ancestors <parent_origin>`, below), and
`/sketch.html` may be framed by the web app only. The `[reader]` Host refuses
framing in the same way, unless `[reader] frame_ancestors` lists the origin of
the page around it (see [configuration.md](configuration.md#reader)).

### Link previews and permalinks

The page behind `/a/<kb>/<path>` carries the document's title and description
for link previews, and redirects when the document has moved. The daemon does
this only for a request that `/api` would admit: a loopback caller, or one that
sends the token. Any other request gets the plain page, which still opens the
document once the app has loaded and its `/api` calls succeed. If your proxy
adds the token to `/api` only, add it to `/a/` too, behind the same login, or
old links to moved documents stop redirecting. Off loopback, the
`[kb.<name>.outbound]` redactions apply to the title and description.

## v0.6 [server] block — host suffix + parent origin

Production daemons need two extra fields in `kb.toml`:

```toml
[server]
addr                 = "172.17.0.1:4000"           # reachable from the proxy
artifact_host_suffix = ".artifacts.example.com"    # production wildcard
parent_origin        = "https://kb.example.com"    # parent SPA origin
trusted_proxies      = ["172.17.0.1"]              # see below — v0.7.1
# hostnames          = ["kb"]                      # EXTRA Host names only - see below
```

**`Host` guard and `hostnames`.** `/api`, `/capture` and `/metrics` check the
request's `Host` against an allowlist (the DNS-rebinding defence). The check
is decided on the raw TCP peer: loopback and every `trusted_proxies` entry are
ALWAYS checked, and the host of `parent_origin` (`kb.example.com` above) is
always admitted - so the config above works with no `hostnames`. Add
`hostnames` only for other names that reach the daemon through that proxy or
over loopback (a LAN name, or the compose service name `kb` that a sibling
`kb-code` uses to federate through a trusted hop). Your proxy must pass the
browser's `Host` through (Traefik `passHostHeader: true`, nginx
`proxy_set_header Host $host`). `<id>.artifacts.example.com` hosts are refused
on these routes unconditionally; do not list them.

Defaults preserve the old behavior (`.artifacts.localhost` /
`http://localhost:4000`, empty `trusted_proxies`), so local dev + tests
are unchanged. The suffix flows two places:

- **dispatcher** — `Host: <id>.artifacts.example.com` routes to the
  artifact serve handler, anything else falls through to the SPA.
- **origin allowlist**: a POST, PUT, PATCH or DELETE whose `Origin` is
  `https://<id>.artifacts.example.com` is always refused with `403`
  `origin-refused`, on every path. Artifact pages are untrusted content, so
  a script in one must not be able to change anything through the API. The
  scripts kb adds to an artifact page talk to the SPA with `postMessage`
  only. Accepted origins are `parent_origin` and an `Origin` equal to the
  request's own `Host`. No setting admits an artifact origin.

Reads carry **loopback-only CORS** (SW3): GETs on `/api/*` answer
`Access-Control-Allow-Origin` only when the requesting page's origin is
`http(s)://localhost`, `127.0.0.1`, or `[::1]` (any port). That's what
lets the SPA served by one local daemon stream `/api/events` from the
other daemons in a multi-daemon fleet (DaemonsManager URLs on other
ports). It is intentionally NOT configurable and never matches a
non-loopback origin — a drive-by website cannot read your local API; on
a public deployment behind TLS the SPA and daemon share one origin and
CORS never engages. Writes are untouched (same-origin + the allowlist
above).

The `parent_origin` field replaces the hardcoded
`http://localhost:4000` whitelist entry — set it to the URL the
browser sees the SPA at.

Setting it to a non-default value **also enables artifact-subdomain
lockdown**: the probe + cross-artifact trampoline postMessage to that
specific origin (not `'*'`), and every artifact response carries
`Content-Security-Policy: frame-ancestors <parent_origin>;` so only
the configured SPA can iframe artifacts. The default
`http://localhost:4000` is treated as "not configured for production"
and keeps the dev posture so the common dev flows (SPA at
`127.0.0.1`, vite proxying on `:4738`) work without silent drops. That
posture is still not "anyone": artifact responses carry
`frame-ancestors http://localhost:* http://127.0.0.1:*;` (any loopback
port, so a page on the open web cannot frame
`<id>.artifacts.localhost:4000/?cm=on`), and the injected scripts post to
the parent's real origin whenever the browser reports it
(`location.ancestorOrigins`, Chromium and Safari), falling back to `'*'`
only where it does not (Firefox) - there the `frame-ancestors` policy is
what bounds the parent. On a non-loopback bind with the default
`parent_origin`, a SPA served from the public name is NOT in that list and
cannot frame artifacts: set `parent_origin`. (The annotator script,
`annotate.js`, still posts with `'*'` in every mode; the parent validates
`event.origin`, and in production `frame-ancestors` bounds who the parent
can be.)

### trusted_proxies (v0.7.1)

`trusted_proxies` lists the source IP(s) of the reverse proxy in front
of the daemon. A listed proxy is believed about two things: the client's
address (`X-Forwarded-For`, used for the per-client budgets) and the user's
name (the `[identity]` header).

- **Empty (default).** No proxy is assumed. A **same-host** proxy still
  works without configuration: it connects from loopback, which is always
  believed about the client's address and the user's name.
- **Populated.** List the proxy's IP when it is **not** on loopback, for
  example a Dockerised Traefik that reaches a host daemon over the bridge
  network (`172.17.0.1`).

**Listing a proxy does not let its requests skip the token.** The loopback
bypass (no token, no rate limit, no outbound scrub) applies only when both of
these hold:

1. The TCP connection itself comes from loopback.
2. `X-Forwarded-For` is absent, or every address in it is loopback.

A proxy in a container or on another host never meets the first condition,
whatever it forwards: its `127.0.0.1` is its own loopback, not the daemon's.
Such a deployment needs one of these:

- **A token (recommended).** The proxy adds `Authorization: Bearer <token>`
  to every `/api` request, see
  [Authenticating SPA traffic](#authenticating-spa-traffic-from-the-browser).
  If the proxy also sends the identity header, each request is credited to
  that user.
- **No token, with the proxy as the only gate.** Leave the token unset and
  start the daemon with `KB_ALLOW_NO_AUTH=1`. The daemon then admits every
  request that reaches it, so nothing but the proxy may be able to connect.
  The identity header credits each request to a user. The header alone never
  admits a request.

The header is read **right-to-left**, and every `X-Forwarded-For` line is
read, the last one first. A proxy appends the client's address on the right,
so a client cannot forge a leftmost `X-Forwarded-For: 127.0.0.1` to look
local. An address may carry a port (`203.0.113.9:4711`, `[2001:db8::1]:443`).
Anything that is not an address (`unknown`, an empty header, bytes that are
not text) makes the request count as remote. If a same-host proxy sends such
a value, its requests need a token.

An IPv4 client of a daemon bound to `[::]` shows up as `::ffff:a.b.c.d`. The
daemon treats that as the plain IPv4 address, both for loopback and for the
entries here. Entries that are neither an IP literal nor a DNS name are
dropped with a warn log at boot.

**DNS names (docker compose).** A proxy container's IP changes whenever it is
recreated, which silently turned a pinned `172.18.0.x` into a stale entry.
An entry may therefore be a DNS name, typically the compose service name:

```toml
[server]
trusted_proxies = ["traefik"]      # the compose service name of the proxy
```

Names are resolved at boot (before the first request) and re-resolved every
30 seconds; the trusted set is swapped atomically and every change is logged
at `info` as `trusted_proxies set changed old=[..] new=[..]`. A lookup that
fails or returns nothing keeps the last good addresses and logs a `warn` -
it never widens the set, and a name that has never resolved trusts nothing.
IP literals keep their exact-match semantics and can be mixed with names.
Note that a name trusts every address it resolves to, so only list names you
control (a service name on a private compose network).

**Verification (v0.7).** The SPA derives the artifact host suffix from
`window.location` and cross-checks it against the daemon's
authoritative `artifact_host_suffix` + `parent_origin` from
`/api/identity`. A mismatch — the classic symptom of a reverse proxy
forwarding a `Host` the daemon's config doesn't expect — surfaces as a
console warning plus a banner across the top of the SPA. The
derivation still drives the runtime; the banner is a loud "your proxy
is mis-wired" signal, not a hard failure. If you see it, the two
`[server]` fields above don't match what the browser actually loads.

## Editing config from the web (CE)

The daemon loads `kb.toml` from an explicit `--config <file>` or the
home-local default `~/.config/kb/kb.toml`. Either way it remembers the
path, and the SPA's **Settings → Config** tab edits that file in place:

- `GET /api/config` returns the running config; `PUT /api/config`
  validates it, writes it back to the **same file** the daemon loaded
  (via a byte-preserving splice — your comments + key order survive, and
  defaults you omitted aren't materialised), then **restarts the daemon
  in-process** so every field takes effect. No supervisor needed; the pid
  file + state dir are untouched (no re-fork).
- **Last-good rollback.** If the edited config fails to boot — most often
  an unbindable `[server] addr` — the daemon reverts to the previously-
  serving config and stays up, logging the failure. It also puts the
  previous `kb.toml` back on disk, comments and permissions included, so the
  rejected edit is not loaded at the next start. If someone else changed the
  file in the meantime, it is left alone and the log says so. A changed addr
  is also test-bound at save time and rejected (400) before it can reach
  disk.
- **Two fields can't change this way:** `[daemon] name` (it pins the
  state dir + pid file for the process's lifetime — rejected with a hint
  to `kb daemon stop` + restart), and secret *values* (the `[share]`
  editor edits the env-var **names** like `KB_CF_API_TOKEN`; the daemon
  reads the value from its environment — see "Embedding model" and the
  share docs). Changing `[server] addr` moves the daemon to a new socket;
  the web UI warns and links you to the new origin.
- **Not every caller may change every key.** The endpoint sits behind the
  same sign-in as the rest of `/api/*`, but a caller that uses a token may
  change only a short list of harmless keys (looks, ranking weights,
  retention, rate limits). Everything else needs a browser on the daemon's
  own machine or a trusted proxy that sends the identity header, and token
  callers do not see secret values. `[backup] remote_cmd` is changed in the
  file only. The list and the rule are in
  [configuration.md](configuration.md#who-may-change-a-key-over-http).
- **In a container**, a request from the host through the published port
  normally does not arrive from loopback, so it carries a token and is a
  token caller. The same goes for a CLI that sends the token. Edit the
  mounted `kb.toml` on the host and restart the container to change a locked
  key. The `kb` verbs that change the config (`kb add`, `kb model`) edit the
  file and are not affected.

## Docker

The published image (`Dockerfile` at the repo root) is a multi-stage
build: a `rust:1.96-trixie` builder produces the `kb` binary + the
`kb-embedder` sidecar, a `node:22` stage builds the React SPA, then a
`debian:trixie-slim` runtime ships the binaries at `/usr/local/bin/` and
the SPA bundle at `/usr/local/share/kb/web/dist`. `KB_SPA_DIST` points
the daemon at that bundle, so the full web UI serves out of the box — no
`web/dist` mount or in-container rebuild needed. (Pass
`--build-arg KB_GIT_SHA=$(git rev-parse --short HEAD)` and
`--build-arg KB_BUILD_VERSION` so the binary and
SPA carry the same build stamp and the drift banner stays quiet.)
Both build args are required (`KB_GIT_SHA` and `KB_BUILD_VERSION`), and `KB_BUILD_VERSION` must be a git-describe version
(`git describe --tags --match 'v[0-9]*' --always`, leading `v` stripped,
falling back to the sha if describe fails).

The image **bakes in two models**: the registry default
`bge-small-en-v1.5` (what a `kb.toml` with no `embedding_model` uses,
including the one `kb add` writes) and `bge-large-en-v1.5` (opt-in, the
bake-off's Recall@1 win). Semantic and hybrid search therefore work
without a first-run download, offline, with either the default config or
`[defaults] embedding_model = "bge-large-en-v1.5"`. ONNX Runtime is
**statically linked into `kb-embedder` at build time** (fastembed's
`ort-download-binaries`; `ort-sys` fetches a known-good ORT from a CDN
during `cargo build`), so the runtime stage carries no `libonnxruntime`
and sets no `ORT_DYLIB_PATH` — it ships only `libgomp1` (ONNX Runtime's
CPU provider links OpenMP). The builder pre-fetches the model into the
image cache and compares it with the sha256 values committed in
`crates/kb-core/model-digests.toml`; a model without an entry there is baked in
with a warning. For an offline/air-gapped Docker build, pass
`ORT_LIB_PATH=<dir>` into the builder so
`ort-sys` links a local ONNX Runtime instead of reaching the CDN. Cost:
the image is ~1.8 GB (the ~1.34 GB bge-large model plus ~130 MB for
bge-small). To bake fewer models instead — e.g. a bge-small-only image
for a memory-constrained deployment — delete the
`kb model download bge-large-en-v1.5` line in `Dockerfile`. To bake more,
name them: `--build-arg KB_EXTRA_MODELS=bge-m3`.

```bash
KB_GIT_SHA=$(git rev-parse --short HEAD)
KB_BUILD_VERSION=$(git describe --tags --match 'v[0-9]*' --always 2>/dev/null || printf '%s' "$KB_GIT_SHA")
KB_BUILD_VERSION=${KB_BUILD_VERSION#v}
docker build \
  --build-arg KB_GIT_SHA="$KB_GIT_SHA" \
  --build-arg KB_BUILD_VERSION="$KB_BUILD_VERSION" \
  -t kb:latest .
docker run -d --name kb \
  -p 127.0.0.1:4000:4000 \
  -v /srv/kb/config:/var/lib/kb/config:ro \
  -v /srv/kb/state:/var/lib/kb/state \
  -v /srv/artifacts:/corpus:ro \
  kb:latest
```

The image's default config binds `127.0.0.1:4000` inside the container,
which `-p` cannot reach. For a published port, set `[server] addr =
"0.0.0.0:4000"` in the mounted `kb.toml` **and** generate a token (the daemon
refuses a token-less non-loopback bind); for a local, token-less try-out on
Linux use `--network host` instead of `-p` (see the
[quickstart](quickstart.md)). Keep the `127.0.0.1:` in `-p`: without it Docker
publishes the port on every interface of the host. For access from other
machines, put a TLS reverse proxy in front of that loopback port and keep the
token set.

Mount a `kb.toml` under `/var/lib/kb/config/kb/` whose `[kb.<name>]`
sections point at corpus paths visible inside the container (e.g.
`/corpus`). A kb with no `embedding_model` uses the baked
`bge-small-en-v1.5` (384-dim). To use the baked `bge-large-en-v1.5`
instead, set `[defaults] embedding_model = "bge-large-en-v1.5"` once
for every kb, or pin per-kb via `[kb.<name>].embedding_model`. For a kb
that is indexed already, read
[Changing the model](#changing-the-model-of-an-existing-kb) first.
`kb model list` inside the container reports the resolved daemon
default and flags both baked models as `downloaded`. A dockerised Traefik reaching the daemon over the
docker bridge connects from a non-loopback peer, so bearer auth + rate
limiting always apply to it: have Traefik send the token. List that bridge
IP in `trusted_proxies` (above) if you want the daemon to believe the client
address and the identity header Traefik sends. Listing it does not remove
the need for a token.

### Embedding model — picking and switching (D)

The bake-off at
[`docs/research/foundation/14-embedding-bakeoff-2026-05-19.html`](research/foundation/14-embedding-bakeoff-2026-05-19.html)
benchmarks bge-small vs bge-base vs bge-large on kb's own design
corpus. On technical-English prose, bge-large lifts hybrid Recall@1 by
+15.6pp over bge-small; bge-base barely moves the needle. The Docker
image bakes in both bge-small (the registry default, ~130 MB) and
bge-large (the bake-off-recommended pick, ~1.34 GB); opt into bge-large
with `[defaults] embedding_model = "bge-large-en-v1.5"` (an existing kb has
to be embedded again, see below). For a memory-constrained image, delete the bge-large
`kb model download` line in `Dockerfile`.

**Texts in more than one language: `bge-m3`.** The bge models above know
English. `bge-m3` (MIT, 1024-dim) reads about a hundred languages, and finds a
text in one of them for a question in another. On a library of about 2,000
documents and 161 questions, half Italian and half English, it found the right
document among the first five more often than bge-large. It costs more: 2.3 GB
of disk, about as much memory while it runs, and more time for each document.
Before you choose, `kb bench` can tell you what it does on your documents.

It is not the default and nothing carries it: it is not in the published image,
and the daemon never fetches it by itself. Until you download it, a kb that
names it is searched by words and the log says which command is missing.

Three layers compose to pick the model at daemon startup (highest
precedence first):

1. `[kb.<name>].embedding_model` in `kb.toml` — per-kb override.
2. `[defaults].embedding_model` — daemon-wide default.
3. Registry default (`bge-small-en-v1.5`) — fires when both above are
   absent.

`kb add --embedding-model <name>` writes layer 1 at creation time. To
flip every existing `embedding_model`-less kb at once, set layer 2:

```toml
[defaults]
embedding_model = "bge-large-en-v1.5"

# Optional — turn off the registry-default fallback. Useful for
# lexical-only daemons; tests in CI use this to avoid spawning the
# embedder subprocess. Default false.
# disable_embedder_fallback = true
```

`kb model list` prints the resolved daemon default above the table so
the operator can confirm which model fires for unconfigured kbs.

### Changing the model of an existing kb

Vectors of two models do not compare, so every document has to be embedded
again. What you do depends on the width of the two models (`kb model list`
prints it as DIM). Best is one model for all corpora: only then does a search
over all of them compare every document with every other.

**The same width** (bge-large and bge-m3 are both 1024, bge-base and
jina-v2-base-code both 768):

1. Make a backup with `kb backup --all`, and note the model you have now.
2. Get the new model. The daemon can keep running.

   ```bash
   kb model download bge-m3
   ```

   In Docker, give the published image a folder for this model only, so the
   models inside the image stay as they are. The folder must belong to uid 1000:

   ```bash
   mkdir -p /srv/kb/models/bge-m3
   docker run --rm \
     -v /srv/kb/models/bge-m3:/var/lib/kb/cache/kb/models/models--BAAI--bge-m3 \
     kb:latest model download bge-m3
   ```

   Then add the same `-v` to the container of the daemon. Or build an image of
   your own with `--build-arg KB_EXTRA_MODELS=bge-m3`.
3. Set the model in `kb.toml` and restart the daemon. A `[kb.<name>]` with an
   `embedding_model` line of its own keeps that one.

   ```toml
   [defaults]
   embedding_model = "bge-m3"
   ```

4. Embed the corpora again, one after the other:

   ```bash
   kb reindex --kb research
   ```

   This makes only the vectors that are not from the model in use. You can stop
   it and run it again, and it goes on where it was. It takes long: about two
   hours for 6,000 documents on a machine with four old cores.

**Until a corpus is done it is searched by words only**, because the old vectors
would bring up anything. The answers name it in `degraded` with the reason
`reembed`, `GET /api/kbs` counts what is left in `vectors_behind`, and the log
says it at every start. The search by meaning comes back when no more than one
document in twenty is left. If the number does not go down to zero, a file
cannot be read or the corpus is paused: `kb reindex` again after you put it right.

Going back:

- **Before step 4** the old vectors are all still there. Put the old line back
  into `kb.toml` and restart. If documents changed in the meantime, a
  `kb reindex` makes the few vectors of the new model again.
- **After it**, put the old line back, restart and run `kb reindex --kb …`
  again. For a model without records (bge-large, when the corpus was indexed
  long ago) that works too: every vector made since has its model written down.
- Or `kb restore <tarball> --kb <name> --force` with the daemon stopped and the
  old line in `kb.toml`. It is quicker, but comments, reading history and all
  the rest of that kb go back to the day of the backup too.

`kb model set <name> --kb <kb>` writes the line for one kb instead of step 3.
With `--in-place`, and the daemon stopped, it also takes out all old vectors, so
the next start embeds everything by itself, without step 4. It does so also when
the old model came from `[defaults]`. There is no way back from it without
embedding again.

What else changes: `kb memory dupes` and the "same memory" checks compare
vectors with a fixed threshold. With bge-m3 the distances are larger, so they
find fewer pairs.

**Another width** (for example bge-small to bge-m3): the daemon compares the
width of the index on disk with the one of the model at the start (invariant 4
in `crates/kb-core/CLAUDE.md`). If they differ it says so and leaves that kb out,
while the others come up. The index has to be built again:

```bash
# 1. Stop the daemon.
systemctl stop kb-daemon        # or docker stop kb / kill <pid>

# 2. Remove the index of this kb. The others are not touched, and neither are
#    comments and history. The way back is this again with the old model, or
#    `kb restore` of a backup made before.
rm -rf /var/lib/kb/state/kb/<daemon-name>/<kb-name>/lance/

# 3. Set the new model and start. Every document is indexed and embedded again.
systemctl start kb-daemon
```

## Local-dev with mkcert

For testing the production path on your laptop without ACME:

```bash
# 1. Install mkcert + the local CA.
sudo pacman -S mkcert      # Arch
mkcert -install

# 2. Issue a wildcard cert for *.artifacts.localhost.
cd /tmp
mkcert "*.artifacts.localhost" "artifacts.localhost" localhost 127.0.0.1

# 3. Drop a Traefik static config (traefik.yml) that watches a
#    dynamic file directory for service definitions.
cat > traefik.yml <<'EOF'
entryPoints:
  websecure:
    address: ":443"
providers:
  file:
    directory: ./dynamic
    watch: true
EOF

# 4. Dynamic config for the kb upstream + TLS.
mkdir -p dynamic
cat > dynamic/kb.yml <<'EOF'
tls:
  certificates:
    - certFile: /tmp/_wildcard.artifacts.localhost+3.pem
      keyFile:  /tmp/_wildcard.artifacts.localhost+3-key.pem

http:
  routers:
    kb-parent:
      rule: "Host(`localhost`)"
      entryPoints: [websecure]
      tls: {}
      service: kb
    kb-artifacts:
      rule: "HostRegexp(`^[a-z0-9._-]+\.artifacts\.localhost$`)"
      entryPoints: [websecure]
      tls: {}
      service: kb
  services:
    kb:
      loadBalancer:
        servers:
          - url: "http://127.0.0.1:4000"
        passHostHeader: true
EOF

# 5. Run kb daemon + Traefik in two terminals.
kb daemon &
traefik --configFile traefik.yml
```

Now `https://kitchen-sink.artifacts.localhost/` works in the browser
without a self-signed warning. Traefik sets `X-Forwarded-For` on its
own — it connects from loopback (a trusted hop) and appends the real
client IP — so the daemon resolves a non-loopback client and enforces
auth + outbound scrubbing as if from a real client. No
`trusted_proxies` entry is needed for this same-host setup.

## Public deployment with DNS-01 wildcard

Traefik can pull a wildcard cert via Let's Encrypt's DNS-01 challenge
using its built-in DNS providers — no plugin build required (unlike
Caddy's `xcaddy` flow). Static config selects the resolver:

```yaml
# traefik.yml (static)
entryPoints:
  web:
    address: ":80"
    http:
      redirections:
        entryPoint:
          to: websecure
          scheme: https
  websecure:
    address: ":443"

certificatesResolvers:
  myresolver:
    acme:
      email: you@example.com
      storage: /letsencrypt/acme.json
      dnsChallenge:
        provider: namedotcom    # or cloudflare, route53, etc. —
                                # see https://doc.traefik.io/traefik/https/acme/
                                # for the full list

providers:
  file:
    directory: /etc/traefik/dynamic
    watch: true
```

Provider credentials come from environment variables (Traefik reads
them at boot — e.g. `NAMECOM_USERNAME`/`NAMECOM_API_TOKEN`,
`CF_DNS_API_TOKEN`, `AWS_ACCESS_KEY_ID`, etc.).

```yaml
# dynamic/kb.yml — substitute example.com
http:
  routers:
    kb-parent:
      rule: "Host(`kb.example.com`)"
      entryPoints: [websecure]
      service: kb
      tls:
        certResolver: myresolver
        domains:
          - main: example.com
            sans: ["*.example.com", "*.artifacts.example.com"]
    kb-artifacts:
      rule: "HostRegexp(`^[a-z0-9._-]+\.artifacts\.example\.com$`)"
      entryPoints: [websecure]
      service: kb
      tls:
        certResolver: myresolver

  services:
    kb:
      loadBalancer:
        servers:
          # Daemon on the host, Traefik in a container: use the
          # docker-bridge IP and set `extra_hosts:
          # host.docker.internal:host-gateway` on the Traefik service.
          - url: "http://host.docker.internal:4000"
        passHostHeader: true
```

Traefik v3's `HostRegexp` takes a plain Go regular expression; the older
`{name:regex}` form is v2 only. `passHostHeader: true` is the default but listed
for clarity — the daemon's dispatcher reads the unmodified Host
header. Traefik auto-renews ACME certs ~30 days before expiry.

### Compression

The scripts and styles of both web apps (everything under `/assets/`) are
compressed once, when the app is built, and the daemon sends that copy to a
browser that accepts brotli or gzip. This works without a proxy too. Traefik's
`compress` middleware leaves an answer that already has a `Content-Encoding`
[as it is](https://doc.traefik.io/traefik/reference/routing-configuration/http/middlewares/compress/#compression-activation).
Keep that middleware on the main router: pages, artifacts and `/api` answers
leave the daemon uncompressed.

### Authenticating SPA traffic from the browser

The kb-daemon's loopback bypass applies only when the connection comes from
loopback and every `X-Forwarded-For` address is loopback too.
Behind a proxy a remote browser never meets that rule, so every
`/api/*` request the SPA makes from a remote browser needs a Bearer
token. The cleanest single-operator workflow:

1. Run `kb token generate` and capture the token (Phase B below).
2. Put it in your Traefik env file as `KB_BEARER_TOKEN=...`.
3. Add a Traefik middleware that overwrites the `Authorization`
   header on `/api/*` so the browser never has to learn the token:

   ```yaml
   http:
     middlewares:
       kb-inject-bearer:
         headers:
           customRequestHeaders:
             Authorization: "Bearer ${KB_BEARER_TOKEN}"
   ```

   `customRequestHeaders` **replaces** any header the browser sent —
   chain it after your edge auth (e.g. `basic-auth-global`) so the
   browser challenge runs first and the bearer injection happens
   second. Attach both to the **kb-parent** router. Attach them to
   kb-artifacts only if you need the artifact origin to authenticate
   to `/api`: it does not (the daemon refuses artifact `Host`s on
   `/api`, `/capture` and `/metrics`), and injecting the operator bearer
   there hands every artifact script that bearer's reach if that
   refusal is ever bypassed:

   ```yaml
   routers:
     kb-parent:
       middlewares: [basic-auth-global, kb-inject-bearer]
       # ...
   ```

Per-user tokens exist (`kb token issue <user>`, see
[Team identities](#team-identities-v034)). They carry attribution, not reduced
authority. Behind an edge that overwrites `Authorization`, send them as
`X-Kb-Token`.

Never attach this middleware to the reader or guest router.

## Publishing the guest Host

This is the edge recipe for `[guest]` (see
[configuration.md](configuration.md#guest) for the keys and
[guest-agents.md](guest-agents.md) for the whole operator walk-through). The
daemon chooses the guest surface by `Host` alone, so a mistake at the edge
usually shows as the wrong surface answering, not as an error. The examples
use `guest.example.com`.

Before you publish: a public DNS name that resolves to the edge, port 443, a
certificate from a publicly trusted CA, and a router for that exact Host. The
agent is a program with one bearer key: it follows no redirects, runs no OAuth
and keeps no cookies. Do not add `guest.example.com` to `[server] hostnames`
(that is a hard config error, and the Host then stays with the operator tier).
Do set `[server] hostnames` to your operator names, so a guest name that is
not diverted is refused on `/api`. Remove the router before you disable
`[guest]`.

| The proxy must | Why |
|---|---|
| Match the exact Host and the path prefix `/g/v1`, and answer 404 itself for anything else. Never be the default or catch-all router. | The daemon chooses the surface by `Host` only. If `[guest]` is off, or its hostname is invalid, the same name falls through to the operator tier: `/healthz` and the web app answer, and `/api` answers whenever the `Host` guard does not apply. With `KB_ALLOW_NO_AUTH=1` that is operator access with no login. |
| Forward `Host: guest.example.com` unchanged. | Any other value is the operator tier. |
| Set `X-Forwarded-For` to the real client and drop what the client sent. | It is read right to left, and only from a peer in `[server] trusted_proxies` (or loopback); a chain that cannot be read counts as the proxy's own address. It keys the failure budget and the logged network. A same-host proxy that sends neither a matching `Host` nor `X-Forwarded-For` makes the internet the operator. |
| Be loopback or listed in `[server] trusted_proxies`. | Otherwise every guest shares the proxy's address and one failure budget. |
| Pass the client's `Authorization` through, exactly once. | Zero or two headers answer 401. |
| Never inject the operator bearer. | It replaces the guest's key: every call answers 401, the daemon warns once, and `GET /api/guest` shows `edge_warning: true`. |
| Never attach SSO, forward-auth, basic auth, a login redirect or a browser challenge. | The guest has one bearer key and cannot answer a challenge. |
| Strip `Cookie`, `X-Kb-Token`, your `[identity] header` (for example `Remote-User`), `X-Kb-Intent` and `X-Kb-Visibility`. | The guest surface ignores them. Stripping keeps them harmless if the Host ever falls through to the operator tier. |
| Pass `Content-Type`, `Content-Length`, `If-None-Match`, the query string, and the methods GET, POST and DELETE. | A drop must be `text/markdown`, and a declared length must match the body. |
| Return status, body and headers untouched: `WWW-Authenticate`, `Retry-After`, `ETag`, `X-Kb-Doc`, `X-Kb-Rev`, `X-Kb-Bytes`, `X-Kb-Next-Offset`. No custom error pages. | Paging and error recovery ride on them. |
| Not cache. | Every answer is `Cache-Control: no-store`; a cached answer would also skip pause, revocation and the access log. |
| Serve https only, with a publicly trusted certificate, and do not rely on an http-to-https redirect. | On plain http the key has already been sent in clear before any redirect. |
| Buffer the request body and allow 1 MiB. | A drop is capped by `max_drop_bytes` (256 KiB default, 1 MiB maximum); the daemon answers its own `drop-too-large`. A slow upload holds that key's lock. |
| Use an upstream read timeout of at least 75 s. | A call may wait 30 s for its key's lock plus 20 s for the body. A call finishes even if the proxy gives up; repeating the same drop returns the existing one. |
| Rate-limit by client address and set connection limits. | No daemon layer, body limit or timeout runs before this surface. The daemon allows 60 calls a minute per key. |
| Log the path without the query string, and never log `Authorization`. | The key is not in the URL, but searches and drop titles and notes are. |

Traefik, as a dynamic file (syntax from Traefik's documentation, not tested
here):

```yaml
http:
  routers:
    kb-guest:
      rule: "Host(`guest.example.com`) && PathPrefix(`/g/v1`)"
      entryPoints: [websecure]          # no router for this Host on :80
      service: kb
      middlewares: [kb-guest-strip, kb-guest-body, kb-guest-rate]
      tls: { certResolver: myresolver }
  middlewares:
    kb-guest-strip:
      headers:
        customRequestHeaders:           # an empty value removes the header
          Cookie: ""
          X-Kb-Token: ""
          Remote-User: ""
          X-Kb-Intent: ""
          X-Kb-Visibility: ""
          # do NOT list Authorization here
    kb-guest-body:
      buffering: { maxRequestBodyBytes: 1048576 }
    kb-guest-rate:
      rateLimit: { average: 120, period: 1m, burst: 40 }
```

Leave the entry point's `forwardedHeaders` untrusted, so Traefik discards a
client's own `X-Forwarded-For`. With only this router for the Host, any other
path on `guest.example.com` has no router and Traefik answers its own 404.

nginx (syntax from nginx's documentation, not tested here):

```nginx
server {
  listen 443 ssl;
  server_name guest.example.com;        # never default_server
  client_max_body_size 1m;
  access_log off;                       # or a format that logs $uri, not $request
  location / { return 404; }
  location /g/v1 {
    proxy_pass http://127.0.0.1:4000;
    proxy_set_header Host guest.example.com;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header Cookie "";
    proxy_set_header X-Kb-Token "";
    proxy_set_header Remote-User "";
    proxy_set_header X-Kb-Intent "";
    proxy_set_header X-Kb-Visibility "";
    proxy_read_timeout 75s;
    proxy_cache off;
    proxy_intercept_errors off;
  }
}
```

Checks after deploy:

- `curl -si https://guest.example.com/g/v1/` answers 401 with an empty body and
  `WWW-Authenticate: Bearer`.
- `/`, `/healthz` and `/api/kbs` on that name answer 404.
- A call with a real key answers 200.
- `GET /api/guest` on the operator Host shows `edge_warning: false`.

After a binary that changes search or rendering for the boundary Hosts, run
`kb reindex` once for every corpus exposed through `[reader]` or `[guest]`.

## Daemon as a systemd unit

`/etc/systemd/system/kb-daemon.service`:

```ini
[Unit]
Description=kb daemon
After=network.target

[Service]
User=kb
Group=kb
Environment=XDG_STATE_HOME=/var/lib/kb/state
Environment=XDG_CONFIG_HOME=/var/lib/kb/config
Environment=XDG_CACHE_HOME=/var/lib/kb/cache
Environment=RUST_LOG=warn,kb=info
ExecStart=/usr/local/bin/kb daemon --config /var/lib/kb/config/kb/kb.toml
Restart=on-failure
RestartSec=5

# Hardening
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/kb
PrivateTmp=true

[Install]
WantedBy=multi-user.target
```

```bash
useradd -r -d /var/lib/kb -s /sbin/nologin kb
mkdir -p /var/lib/kb/{state,config,cache}
chown -R kb:kb /var/lib/kb
sudo -u kb env XDG_CONFIG_HOME=/var/lib/kb/config kb token generate    # writes /var/lib/kb/config/kb/token
systemctl enable --now kb-daemon
```

### Redeploying from a source checkout

`just redeploy CONFIG` (kb daemon) and `just redeploy-code` (kb-code-server)
rebuild the release binary and SPA bundle from the current tree, then hand
the swap to `scripts/redeploy-units.sh`:

- **A systemd user unit that runs the process is restarted**, never shadowed
  by a second copy. The unit is found by its `ExecStart`, not by name: for
  the daemon, the `kb` binary with `daemon` and the same `--config`; for the
  code server, `kb-code-server` (and the same `--config` when the unit has
  one). Pin it explicitly with `KB_REDEPLOY_UNIT` / `KB_REDEPLOY_CODE_UNIT`
  (a unit name, or `none` to force a plain spawn). Two matching units abort
  with a request for the override; masked units, and disabled units that are
  not running, are ignored. The unit's `ExecStart` must point at the binary
  the build produced (`target/release/...`): if it runs another binary the
  recipe stops before restarting (`KB_REDEPLOY_ALLOW_STALE_BIN=1` restarts
  with a warning). The recipe restarts the unit but does not install the
  binary.
- **With no unit, the process starts under `env -i`** plus an allow-list:
  `HOME`, `PATH`, `USER`, `LOGNAME`, `LANG`, `LC_*`, `XDG_*`, `RUST_LOG`,
  `CLAUDE_CONFIG_DIR` and every `KB_*` variable (`KB_HOME`, `KB_*_DIR`, `KB_SPA_DIST`,
  `KB_ALLOW_NO_AUTH`, the share-token names ...). Nothing else from the
  calling shell reaches a long-running daemon. Logs go to
  `<state-dir>/kb/redeploy/` (`KB_REDEPLOY_LOG_DIR` overrides).
- **The old process is stopped by the port it holds** (`[server] addr` of the
  config; kb-code: `kb-code.toml`, found through `KB_CONFIG_DIR`, `KB_HOME` or
  `XDG_CONFIG_HOME`, default `127.0.0.1:4747`): TERM, then KILL, whatever
  its command line was. It refuses (and kills nothing) when the holder is not
  a `kb` or `kb-code-server` process, unless `KB_REDEPLOY_FORCE=1`. Needs `ss`.
- **It then verifies**: the pid is alive, it is the process holding the
  port, and `GET /healthz` answers (`KB_REDEPLOY_WAIT` seconds, default 20).
  Otherwise the recipe exits non-zero and points at the log.

`redeploy-code` also stamps the build (`KB_BUILD_VERSION` and `KB_BUILD_SHA`,
taken from git), so `kb-code-server --version` and `GET /api/identity` name the
commit. A server built by hand without the two variables reports `0.0.0-dev`.

`scripts/redeploy-units-selftest.sh` exercises all of this against stub
`systemctl`, `ss` and `curl`; it runs in `just ci-selfcheck`.

## Hotfix lanes (shipping a fix while main is busy or red)

A fix must be able to reach a running host within hours, whatever main is
doing. The pipeline provides these lanes (BPH-A3); the host's redeploy script
chooses the image, nothing here deploys anything.

- **main is never cancelled.** `ci.yml` cancels an in-flight run only for a
  `pull_request`. A push to `main`, `hotfix/**` or `release/**` (and a
  `workflow_dispatch`) always runs to a verdict; GitHub keeps one pending run
  per branch and replaces it with the newest push, so main is tested one run at
  a time and each run tests the newest tip (it covers every commit merged
  meanwhile). Because a run can therefore cover a batch, the `code-*` path
  filters do not diff against the previous push on push events: they always
  run. Tag releases only on a commit that has its own green push run.
- **Only green runs are imaged.** `build-image.yml` queues only a green push
  run (one queue per branch); cancelled, failed and PR-triggered completions
  take no queue slot. `main` publishes `main-<sha12>`; a `hotfix/**` branch
  publishes `hotfix-<sha12>` (kb and kb-code). `release/**` is not imaged by
  this workflow: point releases are built by `release.yml` from the tag, and its
  `verify-ci` accepts a green push run for the exact sha on `main` or on a
  `release/*` branch (never a PR run or a feature branch).
- **Tree-equivalence promotion (BPH-A5).** `promote-by-tree.yml` runs on every
  push to `main`. When the squash commit's git tree equals the tree its pull
  request's last successful `ci` run tested (`merge(base, head)` of that run,
  recomputed with `git merge-tree`; the run must be for the PR's final head),
  it calls `build-image.yml` at once, so `main-<sha12>` exists without waiting
  for main's own full run. Any mismatch, missing or non-success run, or a run
  older than the PR head means no promotion, and the normal green-push path
  images the commit later (it then finds the tag present and skips the build).
  A promoted image carries the label `io.kb.promoted-from` ("tree-equivalence
  from PR #N run R"); read it with `docker buildx imagetools inspect --raw` or
  `docker inspect`. It is for deploy speed only: main's own ci run still runs
  to completion and stays the record, and `release.yml`'s `verify-ci` still
  requires that green push run, so a promoted commit cannot be tagged on a PR
  run. The workflow triggers on push only, holds no secrets, reads with a
  read-only token, and only the job that pushes the finished image has
  `packages: write`. Decision logic and its self-test:
  `scripts/ci/tree-equiv.py`, `tree-equiv-selftest.sh`.
- **Full hotfix.** Cut `hotfix/<slug>` from the deployed sha, cherry-pick the
  fix, push. Full ci runs on the branch, then `hotfix-<sha12>` is published
  (about ci plus one cold image build). Deploy that image pinned, then merge
  the same fix to main, or the next main deploy regresses it.
- **SPA overlay (web/ or ui/ only).** `gh workflow run spa-hotfix.yml --ref
  hotfix/<slug> -f base_tag=main-<deployed12>` builds the SPA and publishes
  `kb:spa-hotfix-<deployed12>-<spa12>` = the deployed image plus one new
  `web/dist` layer (`Dockerfile.spa-overlay`), in minutes and without a Rust
  build. It refuses unless the dispatched sha has a green ci push run on the
  hotfix branch, the deployed sha is an ancestor of it, and every changed file
  is under `web/` or `ui/` (not `web/src/api/generated/`). The old hashed
  chunks stay in the image, so open tabs keep working. The bundle is stamped
  `<deployed12>+spa.<spa12>`; `baseSha` in `web/src/lib/artifactHost.ts`
  strips the `+spa.` suffix, so the daemon/bundle build-mismatch banner stays
  quiet. This reverses, for hotfixes only, the v0.44 A15-3/A15-4 ruling that the
  SPA is always baked from the same commit as the daemon: the ancestry and path
  gates are what keep the HTTP contract from moving.
- **Advisories do not block a fix.** `npm audit` and `cargo-deny advisories`
  fail the job only on a pull request that changes the relevant manifest or
  lockfile; on push runs and other PRs a finding is a warning plus a job
  summary line (`scripts/ci/advisory-mode.sh`). Licenses, bans and sources stay
  blocking everywhere. The required check names are unchanged.
  Nobody reads a warning in a job log, so `.github/workflows/advisories.yml`
  runs the same two checks against `main` once a day (and on demand) and keeps
  ONE issue, "Security advisories on main" (label `advisory`): opened or
  refreshed while findings exist, closed with a comment once the checks are
  clean. The run succeeds whenever it reported; it fails only when a tool could
  not run, and then leaves the issue untouched.
- **What can I deploy now?** `scripts/deploy-candidates.sh --deployed <sha>
  [--needs <fix-sha>]` is read-only: for every first-parent commit of
  `origin/main` newer than the deployed one it shows whether `main-<sha12>`
  exists on ghcr (a registry manifest probe, no GitHub API), whether it
  contains the fix, how many migration files it adds, and whether kb-code
  changed, and prints the pinned deploy line for the newest suitable row.
- **Pinning.** Deploy by exact image (`<image>:main-<sha12>`, `hotfix-<sha12>`
  or `spa-hotfix-...`), never by a moving tag. To keep the running image and
  its rollback target from being pruned, add a `deployed-<sha12>` tag next to
  `main-<sha12>`: `gh workflow run pin-image.yml -f sha12=<sha12>` (the host
  only needs `read:packages`; the workflow holds the write grant). The
  contract the deploy script can rely on: `ghcr-gc` never deletes a version that
  carries any tag other than `main-*` (so `deployed-*`, `hotfix-*`,
  `spa-hotfix-*` and release tags are safe); `hotfix-*` and `spa-hotfix-*`
  images are pruned by hand.

## Sharing artifacts (`kb share`)

`kb share` publishes an artifact/folder to Cloudflare Pages + Access
(gated) or GitHub Pages (public). The engine runs **inside the daemon**
— the CLI and the SPA "Share…" button both POST `/api/kb/{kb}/share` —
so the host API tokens must live in the **daemon's environment**, not
the CLI's. kb has no `pass://` resolver by design; inject the secrets at
daemon launch.

- **systemd:** keep them in an `EnvironmentFile` (mode 0600, owned by
  `kb`) and reference it from the unit:

  ```ini
  # /var/lib/kb/config/kb/share.env   (chmod 600, populated out-of-band
  # from your secret store — e.g. a deploy script that reads Proton Pass)
  KB_CF_API_TOKEN=cf_xxx
  KB_GH_TOKEN=ghp_xxx
  ```
  ```ini
  [Service]
  EnvironmentFile=/var/lib/kb/config/kb/share.env
  ```
  then `systemctl restart kb-daemon`.

- **Docker Compose:** pass the vars into the `kb` service from the
  compose `.env` (itself populated from your secret store), then
  `docker compose up -d` to recreate the container:

  ```yaml
  services:
    kb:
      environment:
        - KB_CF_API_TOKEN=${KB_CF_API_TOKEN}
        - KB_GH_TOKEN=${KB_GH_TOKEN}
  ```

`kb.toml` names the account + IdPs (never the token itself):

```toml
[share]
live_origin = "https://kb.example.com"     # for --links absolute

[share.cloudflare]
account_id  = "<cf-account-id>"
team_domain = "<team>.cloudflareaccess.com"
# api_token_env defaults to KB_CF_API_TOKEN
# google_idp / github_idp = "<pre-registered IdP UUID>"  # for --gate google|github

[share.github]
owner = "<github-user-or-org>"
# token_env defaults to KB_GH_TOKEN
```

**What a share contains.**

- **One document**: the document itself and the page assets it loads (style
  sheets, scripts, JSON and source maps, images, fonts, audio, video). Other
  files are left out even when the page names them: other HTML or Markdown
  documents, any other file type, hidden files and folders (a name that starts
  with a dot), and links that lead out of the corpus. A reading list follows
  the same rule for each of its documents.
- **A folder**: every file in it, except hidden files and folders and stored
  `.kbblob` originals. Symbolic links are not followed.
- The `kb-prompt` template is always removed, from HTML and Markdown alike,
  unless you pass `--no-scrub`.

The daemon log has one warning line for each file that was left out.

**Troubleshooting.** A daemon started without the token variable runs
normally and only fails when you run `kb share` create/update/revoke.
`kb daemon doctor` reports this up front: its `share-token` line is a yellow
warning when `[share]` is configured but the daemon process has no token
(export the variable named by `api_token_env` / `token_env` to the daemon and
restart it). The check sees only two flags, never the token.

The Cloudflare token is one custom token with **Pages:Edit**, **Access:
Apps and Policies:Edit**, and **Access: Organizations, Identity
Providers, and Groups:Edit**; the GitHub token needs repo create/delete
+ Pages write. A `--gate google|github` needs the matching IdP
pre-registered once (callback
`https://<team>.cloudflareaccess.com/cdn-cgi/access/callback`); email
gates ride Cloudflare's built-in One-Time PIN with no IdP.

**Reverse-proxy timeout.** A deploy uploads files and waits on the
host's build — tens of seconds for a large share. The daemon has no
request timeout, but a reverse proxy in front (Traefik/nginx) may cut a
long `POST /share`; raise the proxy's read/response timeout for the kb
backend if you share big folders.

**State-dir note (v0.7).** Each kb keeps a small
`<XDG_STATE_HOME>/kb/<daemon>/<kb>/.anchors-stale.json` sidecar tracking
which comment anchors went stale on the last reindex. It lets
`comment.anchor_resolved` still fire for a comment that went stale in a
*previous* daemon process. It's safe to lose (the next reindex rebuilds
it), but don't single it out for deletion — leave the kb's state dir
intact across restarts and upgrades.

**Upgrading to v0.7.1 — review files.** v0.7 changed the artifact id
from a content hash to a hash of the source-relative path, which left
pre-v0.7 `.review/<id>.json` comment files keyed on the old id. v0.7.1
migrates them automatically: the first index of each artifact renames
its review file from the old content-hash id to the path-based id when
the file's bytes still match (an artifact edited before the upgrade
already had its review orphaned under the old scheme). No `kb reset` or
manual step is needed — just start the v0.7.1 daemon.

## Git history for a bind-mounted subdirectory

The reader time machine (`?at=`), "since your last visit" and the Versions panel
use git history when the corpus sits in a repo. kb finds the repo by walking up
from the corpus path, so a corpus that is a bind-mounted **subdirectory** of a
repo (the container sees no `.git` above it) only gets index snapshots. Do not
mount the repo root instead: that changes every stored path and source slug
(invariant #27). Bind the repo's `.git` read-only somewhere outside every corpus
path and tell kb where the corpus sits in it:

```yaml
# docker-compose.yml, kb service
volumes:
  - /path/to/repo/docs/research:/srv/notes            # the corpus (unchanged)
  - /path/to/repo/.git:/srv/_git/notes/.git:ro        # the repo's history, read-only
environment:
  # Docker creates /srv/_git/notes (the mount point's parent) as root, and git
  # refuses a repo whose worktree directory another user owns ("dubious
  # ownership"), even when the container user owns .git itself. Trust exactly
  # the binding tree (the /* form needs git >= 2.46):
  - GIT_CONFIG_COUNT=1
  - GIT_CONFIG_KEY_0=safe.directory
  - GIT_CONFIG_VALUE_0=/srv/_git/*
```

```toml
[kb.notes]
path       = "/srv/notes"
git_dir    = "/srv/_git/notes"   # the directory that holds .git
git_prefix = "docs/research"     # where the corpus lives inside the repo
```

Ids, stored paths and source slugs are untouched. Check with
`kb versions --kb notes` (git rows appear beside the snapshots) and
`git -C /srv/_git/notes log --oneline -1` inside the container. If git still
refuses with "dubious ownership", the `safe.directory` environment above is
missing or the image's git is older than 2.46 (list each `/srv/_git/<name>`
instead of the `/*` form: one `GIT_CONFIG_KEY_<n>=safe.directory` /
`GIT_CONFIG_VALUE_<n>=/srv/_git/<name>` pair per repo, `n` counting from 0, with
`GIT_CONFIG_COUNT` set to the number of pairs); if it reports a permission
error, the container user cannot read the mounted `.git`.

The container can then read the **whole** repo history, including blobs outside
the corpus and anything ever committed. Routes only expose `git show
<sha>:<path>` for validated hex shas, but the process itself has the access, so
bind only repos you would be willing to serve.

**How kb runs git.** A repository's directory can come from a captured
transcript, so the daemon and the `kb` command never let a repository choose a
program to run. Pagers, external diffs, text conversion, clean filters,
file-system monitors, hooks, signature checks and fetching of missing objects
are all off. Your own system and global git configuration is not read either,
with one exception: `safe.directory`, from those files or from the
`GIT_CONFIG_*` environment above. It is read once when the process starts, so
restart the daemon after changing it. `GIT_DIR` and other `GIT_*` variables are
ignored.

## Rolling back across V0045 (segmented capture, v0.46)

V0045 adds two nullable columns and one partial index to `sessions`
(`segment_of`, `segment_idx`, `idx_sessions_segment_of`) and nothing else; it
backfills nothing, and nothing in the read-side release emits a segmented part.
Like every schema migration it raises the volume's **refinery epoch**, so a
daemon built BEFORE V0045 **refuses to boot** on a migrated `index.db`
(`refusing to boot: schema epoch V45 on disk at <path> is NEWER than this
binary's V44 …` — the `refuse_if_volume_ahead` guard, deliberately loud rather
than a silent downgrade). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`), or accept a re-derive: the `sessions`
   table is rebuilt by `kb reindex` from the capture files, so deleting a kb's
   `index.db` and reindexing on the older binary is safe for session data
   (comment sidecars and `.review/` files are untouched either way).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration. Parts
already captured under `<raw id>-pNN` (once the adapter ships) are ordinary
sessions to an older daemon: they show as unrelated rows, which is the
accepted degradation.

## Rolling back across V0046 (session evidence, OL IDEA3)

V0046 adds one nullable column to `sessions` (`evidence_json`) and nothing else;
it backfills nothing. NULL means "not extracted": every capture indexed before
the upgrade reads as `not_extracted` until `kb reindex <kb>` of the sessions
corpus re-derives it from the captured transcript, and new captures get it at
capture time. Like every schema migration it raises the volume's **refinery
epoch**, so a daemon built BEFORE V0046 **refuses to boot** on a migrated
`index.db` (`refusing to boot: schema epoch V46 on disk at <path> is NEWER than
this binary's V45 …` — the `refuse_if_volume_ahead` guard, deliberately loud
rather than a silent downgrade). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`), or accept a re-derive: the `sessions`
   table is rebuilt by `kb reindex` from the capture files, so deleting a kb's
   `index.db` and reindexing on the older binary is safe for session data
   (comment sidecars and `.review/` files are untouched either way).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration. The
column holds derived facts only, so losing it loses nothing a reindex cannot
rebuild.

## Rolling back across V0047 (session lineage, Track A)

V0047 adds three nullable columns to `sessions` (`parent_session_id`,
`root_session_id`, `project_slug`) and nothing else; it backfills nothing.
NULL means "not stamped": every capture indexed before the upgrade reads as
`not_extracted`-style NULL until `kb sessions backfill-tree` stamps it from
the host's omp sessions tree, and new captures get it at capture time. Like
every schema migration it raises the volume's **refinery epoch**, so a daemon
built BEFORE V0047 **refuses to boot** on a migrated `index.db`
(`refusing to boot: schema epoch V47 on disk at <path> is NEWER than this
binary's V46 …` — the `refuse_if_volume_ahead` guard, deliberately loud
rather than a silent downgrade). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`), or accept a re-derive: the `sessions`
   table is rebuilt by `kb reindex` from the capture files, so deleting a kb's
   `index.db` and reindexing on the older binary is safe for session data
   (comment sidecars and `.review/` files are untouched either way).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration. The
columns hold display-only lineage, so losing them loses nothing a
`kb sessions backfill-tree --apply` cannot re-stamp.

## Rolling back across V0048 (session handoff lineage)

V0048 adds two nullable columns to `sessions` (`continued_from_harness`,
`continued_from_session_id`) and a non-unique index on the latter; it
backfills nothing. They record which session a handed-off session continues
(`kb sessions handoff`, omp ⇄ Claude Code), read from the `[kb-handoff from
<harness> session <id>]` marker on a session's first real prompt. NULL means
"not a handoff continuation": every capture indexed before the upgrade stays
NULL until `kb reindex` re-parses it. Like every schema migration it raises
the volume's **refinery epoch**, so a daemon built BEFORE V0048 **refuses to
boot** on a migrated `index.db` (`refusing to boot: schema epoch V48 on disk
at <path> is NEWER than this binary's V47 …` — the `refuse_if_volume_ahead`
guard, deliberately loud rather than a silent downgrade). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`), or accept a re-derive: the `sessions`
   table is rebuilt by `kb reindex` from the capture files, so deleting a kb's
   `index.db` and reindexing on the older binary is safe for session data
   (comment sidecars and `.review/` files are untouched either way).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration. The
columns hold display-only lineage derived from the transcripts, so losing
them loses nothing a reindex cannot rebuild.

## Rolling back across V0049 (read-path indexes)

V0049 only creates and drops indexes, on `sessions`, `session_files` and
`index_runs`. It changes no row and rewrites no table. It runs once per kb, on
the first start of the new daemon, and SQLite reads each of those tables a few
times to build the indexes. Expect a small extra delay before the daemon
answers on a kb with many captured sessions and a slow disk.

After the upgrade the daemon also trims `index_runs`, the log of index passes.
It keeps the newest 200 runs of each source and removes older ones, at most 100
each time it indexes a file. The last index time shown for a kb does not change.

Like every schema migration, V0049 raises the volume's **refinery epoch**, so a
daemon built BEFORE V0049 **refuses to boot** on a migrated `index.db`
(`refusing to boot: schema epoch V49 on disk at <path> is NEWER than this
binary's V48 …`, from the `refuse_if_volume_ahead` guard). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration.

## Rolling back across V0050 (recall ledger index)

V0050 replaces one index on `memory_recalls`, the ledger of recalled memories.
It changes no row and rewrites no table. It runs once per kb, on the first
start of the new daemon, and reads that table once to build the index.

Like every schema migration, V0050 raises the volume's **refinery epoch**, so a
daemon built BEFORE V0050 **refuses to boot** on a migrated `index.db`
(`refusing to boot: schema epoch V50 on disk at <path> is NEWER than this
binary's V49 …`, from the `refuse_if_volume_ahead` guard). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration.

## Rolling back across V0051 (unfinished index work)

V0051 adds two small tables, `index_follow_ups` and `index_follow_ups_check`. It
changes no existing row. The first table names the files the daemon has stored
but not finished: their links, code references, session data or snapshots are
still to be written. It is empty when nothing is being indexed. If the daemon
stops in the middle of its work, the next start finishes those files and does
not embed them again.

The first start after the upgrade also looks once for files that an older version
left half finished. The next reconcile pass finishes the ones it finds. It cannot
recognise every case: a file whose work was cut off in the middle, and a session
capture that was indexed before and then changed, can look complete. If links or
session data are missing for such a file, run `kb reindex <kb>`. It writes all of
it again and embeds nothing that did not change. The same command helps after a
power cut, which can lose the newest entries of the table.

A file that fails three times in a row is no longer tried. It shows up as an open
error that starts with `follow-up:` and in the quarantine list. Fix the cause,
then restore the file from quarantine or run `kb reindex <kb>`.

Like every schema migration, V0051 raises the volume's **refinery epoch**, so a
daemon built BEFORE V0051 **refuses to boot** on a migrated `index.db`
(`refusing to boot: schema epoch V51 on disk at <path> is NEWER than this
binary's V50 …`, from the `refuse_if_volume_ahead` guard). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration.

## Rolling back across V0052 (reading places)

V0052 adds one table, `reading_places`: per person and document, where
they are, how far they got and the read/unread mark they set by hand. The web
app and reader links share it. It runs once per kb, on the first start of the
new daemon, and fills the table from the web visits recorded so far, so
percentages do not start again at zero. Opens by agents are left out. No other
table changes. Expect a short extra delay before the daemon answers on a kb with
a long reading history.

The percentage in the lists changes its meaning with it: it is the furthest
point over all visits, counted in words, and no longer the scroll depth of the
newest visit. After the upgrade a document can therefore show a higher number
than before.

Like every schema migration, it raises the volume's **refinery epoch**, so an
older daemon **refuses to boot** on a migrated `index.db` (the
`refuse_if_volume_ahead` guard names both epochs). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration. What was
read and marked since the upgrade is lost with the restored file; comments and
replies are not in `index.db`, but the same archive holds them as they were at
the backup. Token records need no change: an older daemon ignores `reads_as` in
a record and `reading_users` in the config, and such a link is then an ordinary
one.

## Rolling back across V0053 (tokens by time)

V0053 adds one nullable column to `sessions`, `usage_json`: the tokens of a
capture in steps of ten minutes, for "Who used it" on the Terminals page. No row
is changed by the migration. With the terminal tier on, the captures of the last
eight days are counted once in the background after the first start; older ones are
never read.

Like every schema migration, it raises the volume's **refinery epoch**, so an
older daemon **refuses to boot** on a migrated `index.db` (the
`refuse_if_volume_ahead` guard names both epochs). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration.

## Rolling back across V0054 (which session came from which)

V0054 adds eight nullable columns to `sessions` (`origin_kind`, `origin_harness`,
`origin_session_id`, `origin_at_key`, `origin_at_n`, `origin_proof`,
`first_message_key`, `own_from_line`) and one index. No row is changed by the
migration. New captures are read for it as they arrive; the older ones once, with
`kb sessions backfill-tree --links` (a dry run; add `--apply`). What was done from kb
itself is in `<state>/session-links.jsonl`, which an older daemon does not read and
leaves alone.

Like every schema migration, it raises the volume's **refinery epoch**, so an
older daemon **refuses to boot** on a migrated `index.db` (the
`refuse_if_volume_ahead` guard names both epochs). To roll back:

1. Stop the daemon.
2. Restore each kb's `index.db` from the `kb backup` taken before the upgrade
   (`kb restore <archive> --kb <name>`).
3. Start the older binary.

Take the backup BEFORE upgrading; there is no in-place down-migration. The columns
are for showing only. The next upgrade fills them again from the captures; what
only a file said that its tool has since deleted, and no capture holds, is lost.

## Rolling back across V0055 (what two sessions share)

V0055 adds one nullable column to `sessions`, `shared_json`, and one partial index. It
holds what a session has in common with other ways of the same conversation: figures,
times, commit subjects and file paths, no text of a message. No row is changed by the
migration. It is filled when a capture arrives and, for the sessions that are linked
already, in the background some seconds after a start, one conversation at a time.

Like every schema migration, it raises the volume's **refinery epoch**, so an
older daemon **refuses to boot** on a migrated `index.db`. To roll back, follow the
same three steps as for V0054, with the `kb backup` taken before the upgrade. Nothing
is lost: the next upgrade reads it from the captures again.

## Rolling back across V0056 (what the owner says about a memory)

V0056 adds one table, `memory_verdicts`: one row for each thing the owner said about a
memory (useful, wrong, not needed in this project), with his note, his name and the time.
No row is changed by the migration, and no memory file.

Like every schema migration, it raises the volume's **refinery epoch**, so an
older daemon **refuses to boot** on a migrated `index.db`. To roll back, follow the
same three steps as for V0054, with the `kb backup` taken before the upgrade. The rows
said since then are lost, because nothing else holds them: on the older version agents
get those memories again. A memory that must stay away needs `kb forget` first.

## Backup & restore (B1)

`kb backup <kb>` writes a **consistent** `tar.gz` of a kb's persistent
state — `index.db`, the `lance/` dataset, and the sidecar families
`.review/` (comments), `.attachments/` (comment images) and `.proposals/`
(queued memory proposals) — to
`<state>/exports/<kb>-<timestamp>.tar.gz` (override with `--out PATH`).
The daemon-wide state (`slates/`, `term-prompts/`, `term-commands.json`,
`term-launches.json`, `term-looked.json`, `term-rules.json`, `ideas.json`, `groups.json`, `term-order.json`, `session-links.jsonl`, `session-names.json`, `ebooks.json`, `dispatch/`, `guest/` (the guest acts ledger and drops), `saved-queries.json`,
`memory-policy.json`, `tombstone-era.json`; not `term-push.json`, the devices that
get push messages, which is a secret, nor `term-open.json`, `term-restart.json`, `term-go-on.json`
and `term-merges.json`, which say what runs on this machine) rides in the same tarball for
a single `kb backup <kb>`; `kb backup --all` and the schedule pack it once,
into the first kb's tarball:

```bash
kb backup research                       # → <state>/exports/research-20260522-…​.tar.gz
kb backup research --out /backups/kb.tgz
```

- **The tarball is readable by its owner only** (mode 0600), because it holds
  private notes and transcript text. If another user copies it off the host,
  let that user run the copy as the owner, or use `[backup]` below.

- **sqlite is snapshotted with `VACUUM INTO`**, so the copy is
  transactionally consistent even while the daemon writes — no torn
  `index.db`, no `-wal`/`-shm` to reconcile.
- **lance is copied metadata-first** (`_versions/` … before `data/`, so
  every file a copied manifest names exists), **then validated** by
  re-opening the staged dataset. If
  the daemon commits mid-copy the backup fails loudly and asks you to
  retry; for a guaranteed-consistent lance snapshot under heavy indexing,
  **stop the daemon first** (the sqlite half is consistent regardless).
- `RequestMetrics` (process-RAM counters) are deliberately not captured.
- `<state>/query-embed-cache.json` — the daemon-wide query-embedding cache,
  persisted on shutdown so hot hybrid/semantic searches stay warm across a
  restart (incl. the in-process config restart) — is a **regenerable perf
  cache**: not part of a kb backup, and safe to delete (the next searches
  just re-embed and re-warm it). After a start the daemon also loads the
  embedding models one after the other (the next one after two minutes at the
  latest) and asks each one question, so the first
  search does not wait for a large model to be read from the disk; until then it
  answers by keyword. Only words typed into a search are in it.
  Memory recall, the context pack and the search in past sessions get whole
  messages, and those stay in memory. A file from an older version can hold
  messages: the first start of the new version deletes it.

**Backups must leave the box.** `kb backup` writes its tarball under the
same host's `<state>/exports/`, so a local-only backup shares every
single-point-of-failure with the live state it's protecting (disk
failure, host loss, an accidental `rm -rf` that takes both the live dir
and its sibling `exports/` with it). Copy the tarball off-host as part of
any real backup routine.

GC-B4 — an optional `[backup]` section in `kb.toml` runs an off-host copy
step right after a successful local backup:

```toml
[backup]
remote_cmd  = ["rclone", "copyto", "{src}", "{dest}"]
remote_dest = "remote:bucket/kb-backups/"
```

- `remote_cmd` is an **explicit argv** (never a shell string — no shell is
  invoked, so there's no quoting/injection surface); `{src}` is replaced
  with the local tarball's path, `{dest}` with `remote_dest` (verbatim for
  `kb backup <kb>`; `remote_dest/<tarball file name>` for `kb backup --all`
  and the schedule, so kbs never share one object). Any argv
  works — `["scp", "{src}", "user@host:/path/"]`, `["rsync", "{src}",
  "{dest}"]`, a wrapper script, etc. The program is resolved via `PATH`
  like any other command.
- Both `remote_cmd` and `remote_dest` must be set for the copy to run;
  either alone is a no-op (`kb config validate` warns).
- The copy is **best-effort**: a failed or unreachable remote (bad
  credentials, network down, `rclone` not installed) is reported loudly —
  a stderr warning plus an annotated summary line in `kb backup`'s own
  stdout — but never fails the backup itself. The local tarball is
  already a complete backup on its own; treat the remote copy as
  best-effort insurance, and watch for the warning if you rely on it.
- Absent `[backup]` (the default), nothing changes — `kb backup` behaves
  exactly as before, local-only.

Restore with `kb restore <tarball> --kb <name>`:

```bash
systemctl --user stop kb-daemon          # the daemon holds index.db open
kb restore /backups/kb.tgz --kb research # refuses a non-empty state…
kb restore /backups/kb.tgz --kb research --force   # …unless --force (replaces it)
```

Restore reads the whole tarball before it writes anything. The tarball must
hold this kb's `index.db` (which catches a wrong tarball or a `--kb` that
doesn't match), and every member must be a regular file or a directory with a
relative path and no `..`. A link, a device, a pipe, a file over 64 GiB, more
than 256 GiB in total, or a wrong checksum refuses the tarball. It is then
unpacked into a new directory beside the live state, with files readable by
their owner only, and swapped in once that succeeded. **A bad tarball leaves
the live state as it was.** Restore needs free space for both copies until the
swap is done.

**Stop the daemon for that kb before restoring**: it holds `index.db` open, and
restore refuses to replace a kb's state while a daemon runs on that state dir.
`--force` is required to replace a non-empty state. It replaces all of it, so
the restore is clean (no stale leftovers), which
includes `.attachments/` and `.proposals/`. A tarball written before those
were part of the backup carries neither, so `--force` with such a tarball
prints a warning naming what it is about to delete. The daemon-wide
members in a tarball (`slates/`, `term-prompts/`, `dispatch/`, `term-pauses/`, `guest/`, the
daemon JSON files) are restored only when the destination does not already have
them; `--force` never replaces them. Not in a backup: `guest-access/` (the guest
access log), `usage-counts/` (the usage counts), `said.db` of each corpus (made again), `guest-tokens/` and `reader-tokens/`. After a restore onto a new
host, reader links and guest keys must be issued again.

## Bearer-token auth (v0.4)

The daemon reads the shared token from `<config>/token` and per-user tokens
from `<config>/tokens` at boot. Requests whose genuine client is loopback skip the auth check
entirely — the local SPA and CLI work unchanged. "Genuine
client is loopback" means: the TCP peer itself is loopback, and
`X-Forwarded-For` is absent or holds only loopback addresses. A proxy on
another address never qualifies, even when it is listed in
`trusted_proxies` (see the `[server]` block above).
Every other request must present the shared token as
`Authorization: Bearer <token>`, or a per-user token there or in
`X-Kb-Token`, or it gets a 401 problem+json (unless `KB_ALLOW_NO_AUTH=1`
applies).

```bash
# Create the token (refuses to overwrite an existing one).
kb token generate

# Show the file path (for `chmod`, ACL probes, etc.).
kb token path

# Print the token to stdout (script-friendly).
TOKEN=$(kb token show --print)

# Rotate (overwrites the file with a fresh 32-byte hex value).
kb token rotate
```

The token file is created mode 0600, owned by the user that ran
`kb token generate`. Rotation is a single-file overwrite — the
daemon picks up the new value on the next restart (`systemctl
restart kb-daemon`).

## Rate limiting (v0.4 + v0.5)

Hot endpoints are bucketed per-token. The defaults are in the table below.
Loopback requests are not bucketed. Over-limit requests get 429
`urn:kb:errors:rate-limited` problem+json with `Retry-After`.

| Endpoint | kb.toml key | Default |
|---|---|---|
| `GET /api/search` | `search` | 60 |
| `POST /api/kb/{kb}/atlas/recompute` | `atlas_recompute` | 60 |
| review comment mutations (`POST .../comments`, `/resolve`, `PATCH`/`DELETE`, …) + `/export` | `review_post` | 240 |
| `POST /api/kb/{kb}/history/{open,scroll,search,reading}` | `history_post` | 600 |

v0.5 Q1 makes each independently configurable:

```toml
[server.rate_limit]
search          = 120  # bump for heavy search use
atlas_recompute = 6    # one recompute every ~10s is plenty
review_post     = 240  # default; fine-grained comment mutations + export
history_post    = 600  # default; reading-history beacons
```

Four separate per-token bucket maps so search bursts don't starve
review writes. Each field optional — omit to keep the default.

## Team identities (v0.34)

kb can attribute reads, comments, and API calls to named users while staying
**one trust tier**: it never authenticates anyone, and every identity keeps the
operator's full authority (admin verbs, config, delete, shared memory and
sessions). Adding a teammate means accepting that — see
[README → Non-goals](../README.md#non-goals). Config reference:
[configuration.md → `[identity]`](configuration.md#identity-v034).

**How identity is resolved** (first match wins, per request):

| # | Source | Wins when |
|---|---|---|
| 1 | Per-user token — `Authorization: Bearer <t>` **or** `X-Kb-Token: <t>` matching a `<config>/tokens` entry | any peer (possession is the credential) |
| 2 | Identity header (default `Remote-User`) | the immediate peer is loopback or a listed `[server] trusted_proxies` IP |
| 3 | Legacy shared `<config>/token` | → `[identity].operator` |
| 4 | Loopback, no credential | → `[identity].operator` |
| 5 | Not loopback, no credential (admitted only with `KB_ALLOW_NO_AUTH=1`) | → `[identity].operator`, source `unauthenticated`; the web terminal refuses it |

Tokens beat the header deliberately: an agent or script behind the proxy must be
able to attribute as itself, and Authelia's `client_credentials` flow sets **no**
`Remote-*` headers at all (machine clients have no username to forward), so
tokens are the only machine attribution lane.

### The drawing frame behind an authentication proxy

Mermaid drawings (slate posts, and ` ```mermaid ` fences in a terminal's
Conversation view) render inside `<iframe sandbox="allow-scripts"
src="/sketch.html">`. That frame has an opaque origin, so the browser fetches
its scripts from `/assets/` without cookies. A proxy that demands a session
on every path answers those requests with its login redirect and the frame
stays empty; the Conversation view then shows the fence's source with a note,
and a slate drawing shows nothing.

To let drawings work, route `/assets/` around the authentication middleware.
The files there are the content-hashed build output of the web app (scripts,
styles, fonts): the same bytes for every user, with no corpus content. A
missing file there answers 404, and a path with no file extension answers
with the web app's static shell page, also the same for everyone. Every
`/api` path stays behind your gate.

```yaml
- "traefik.http.routers.kb-assets.rule=Host(`kb.example.com`) && PathPrefix(`/assets/`)"
- "traefik.http.routers.kb-assets.priority=100"
- "traefik.http.routers.kb-assets.service=kb"
```

`kb` is the service your existing kb router points at. The router lists no
authentication middleware, and its higher priority makes it win over the
host-wide rule for this one prefix.

The snippet leaves three things to your setup:

- **Entry point and TLS.** Give the router the same `entrypoints` and `tls`
  labels as your existing kb router, unless your entry point sets TLS for
  every router. A Traefik router without TLS configuration answers plain HTTP
  only, so the browser's HTTPS requests never reach it.
- **Other middleware.** Once this router exists, every `/assets/` request
  takes it, the web app's own bundles included. Repeat on it any middleware of
  the main router that is not authentication. Compression is not needed here:
  the scripts and styles are [compressed already](#compression).
- **No credentials.** If your main router injects a bearer header, do not
  inject it here, and blank the `Authorization`, `X-Kb-Token` and identity
  headers a client may have sent. A request on this router then reaches the
  daemon with no credential and no identity, whatever the client put in it:

  ```yaml
  - "traefik.http.routers.kb-assets.middlewares=kb-assets-anon"
  - "traefik.http.middlewares.kb-assets-anon.headers.customrequestheaders.Authorization="
  - "traefik.http.middlewares.kb-assets-anon.headers.customrequestheaders.X-Kb-Token="
  - "traefik.http.middlewares.kb-assets-anon.headers.customrequestheaders.Remote-User="
  ```

To check it, request one file from `/assets/` with no cookie: it should
answer 200 with `access-control-allow-origin: *`, where before it answered
with the proxy's login redirect. `/api/kbs` without a cookie should still
get that redirect.

### Compression behind Traefik

The daemon sends its answers uncompressed and leaves compression to the proxy.
In Traefik one middleware covers the web app, the API and the artifacts:

```yaml
- "traefik.http.middlewares.kb-compress.compress.includedcontenttypes=text/html,text/css,text/plain,text/markdown,text/javascript,application/javascript,application/json,application/problem+json,application/manifest+json,image/svg+xml"
```

Put it on every kb router, `kb-assets` included. Scripts and styles shrink to
about a third.

- **Name the types to compress.** With `compress=true` alone Traefik also
  compresses fonts, pictures, archives and PDFs. They are compressed already:
  a font comes out a few bytes larger and costs CPU on every request.
- **The event stream stays plain.** `text/event-stream` is not in the list, so
  `/api/events` is passed on event by event. Traefik accepts either a list of
  included types or a list of excluded ones, never both.
- **Leave the order of encodings alone.** Traefik compresses each answer while
  it sends it and prefers gzip. Brotli saves about a tenth more on a large
  script, and takes longer to start.
- **Terminals are not compressed.** They use a WebSocket, which Traefik passes
  through untouched.

An `inflightreq` limit on the main router counts every open terminal and event
stream for as long as it is open, not only short requests. The daemon allows 48
terminal connections, so a limit near that number answers 429 to ordinary
requests while many terminals are open. Set it to 128 or more.

### Wiring it behind Authelia + Traefik

The reference deployment needs no new middleware — Authelia already returns the
`Remote-*` set and Traefik already forwards it:

```yaml
- "traefik.http.middlewares.authelia.forwardauth.address=http://authelia:9091/api/authz/forward-auth"
- "traefik.http.middlewares.authelia.forwardauth.trustForwardHeader=true"
- "traefik.http.middlewares.authelia.forwardauth.authResponseHeaders=Remote-User,Remote-Groups,Remote-Name,Remote-Email"
```

**Required, not optional:** the header named by `[identity].header` MUST appear
in `authResponseHeaders`. Traefik *deletes* the client-supplied value of every
listed header before copying the auth server's, so listing it is what makes a
forged `Remote-User` from a browser impossible; an **unlisted** header passes
through untouched and would be trusted forgery. kb's own trusted-hop gate
(`trusted_proxies` must name the proxy's exact IP) is the second lock — a
request arriving from anywhere else has its identity header ignored entirely.

Adding a teammate:

1. Add them to Authelia (`users_database.yml`) and to the `kb.example.com`
   access rule — that is the whole authentication story.
2. Optionally add `[[identity.users]] name = "…"` for a display name.
3. If they use the CLI or an agent: `kb token issue <user>`, hand them the
   printed plaintext over your own secure channel (it is shown once), restart
   the daemon. They set it as `Authorization: Bearer` locally, or `X-Kb-Token`
   when their traffic crosses an edge that rewrites `Authorization`.
4. Rotate = `kb token revoke <user>` → `kb token issue <user>` → restart.

Verify:

```bash
kb whoami                       # user + how it was resolved
kb users                        # configured ∪ observed roster
curl -s -H 'Remote-User: alice' localhost:4000/api/identity | jq '.user,.identity_source'
```

A request whose `Remote-User` arrives from an untrusted peer must come back as
the operator with source `unauthenticated` or `legacy`, never `header`. If it does not,
`trusted_proxies` is wider than you think.

## Doc-code bridge CORS (DCB v1)

kb's reader (kb.example.com) calls kb-code's `/api/doc-lens` directly, browser-side,
cross-origin — kb never proxies this server-side (Scope→Out: no kb→kb-code
client). Two deployment shapes, both supported with zero CORS config:

- **Loopback-colocated** (the default, e.g. local dev): browser, kb, and
  kb-code all on `127.0.0.1`/`localhost`. kb-code's doc-lens sub-router
  carries the SAME loopback-origin GET-only `CorsLayer` predicate kb-server
  already ships (`is_loopback_web_origin`, `kb-server/src/middleware.rs:158`)
  — works with an empty `[doclens] origins`, no config needed.
- **Public, same-site** (kb.example.com calling kbc.example.com — a
  same-site kb + kb-code deployment): set `[doclens] origins =
  ["https://kb.example.com"]` in kb-code's hosted `kb-code.toml`. The
  browser's fetch carries `credentials:'include'` (the Authelia SSO session
  cookie, domain-scoped to `*.example.com`, rides same-site) so Authelia's
  forward-auth on the `kbc.example.com` router passes; after that, the
  reverse proxy's bearer-injection middleware overwrites `Authorization`
  with kb-code's own daemon token regardless (same pattern as the
  equivalent middleware on kb.example.com) — the CORS allowlist governs
  only whether the BROWSER is permitted to read the cross-origin response,
  not authentication. The response needs an exact-origin
  `Access-Control-Allow-Origin: https://kb.example.com` +
  `Access-Control-Allow-Credentials: true` (never a wildcard with
  credentials — the browser rejects that combination outright). PNA
  (Private-Network-Access preflight) does not apply here: both origins are
  public HTTPS, not a public page reaching into a private address.

**This origin allowlist is layered ONLY on the doc-lens sub-router, never
`/api`-wide** — kb-code's `/api` nest is NOT uniform (a separate
`loopback_only` sub-router covers raw-transcripts/session-diff/checkout,
`crates/kb-code-server/src/router.rs:1283` for the sub-router and `:1625` for its `loopback_only` layer); an `/api`-wide CORS layer would additionally expose
`GET /api/file` (full repo contents) and `GET /api/search/transcripts` to any
allowlisted browser origin, not just doc-lens. Verify with:

```bash
curl -si -H 'Origin: https://kb.example.com' https://kbc.example.com/api/doc-lens?kb=platform\&doc=x | grep -i access-control
curl -si -H 'Origin: https://kb.example.com' https://kbc.example.com/api/file?repo=kb\&path=README.md | grep -i access-control   # MUST be empty
curl -si -H 'Origin: https://kb.example.com' https://kbc.example.com/api/search/transcripts?q=x | grep -i access-control       # MUST be empty
```

**Example redeploy flow: enabling DCB on an existing deployment.** If your
kb-code container currently mounts doc corpora that don't need the bridge
yet, and you want to light up DCB for a corpus with a linked code checkout:

1. Add a `[[repos]]` entry to `kb-code.toml` for the checkout(s) you want
   browsable, and a bind-mount volume in your compose file's `kb-code`
   service for each (read-only, same pattern as your existing repo mounts).
2. Add `[doclens]` to the same `kb-code.toml`:
   `kbs = ["<kb-name>"]` (opt-in allowlist — empty = feature off entirely) and
   `origins = ["https://kb.example.com"]`.
3. Rebuild and restart the kb-code service (e.g. `docker compose build
   kb-code && docker compose up -d kb-code`, or your platform's equivalent
   rebuild-and-swap step).
4. If `kbc.example.com`'s access rule is narrower than `kb.example.com`'s
   (e.g. admins-only vs. a wider readers group), a kb.example.com reader
   without kbc access sees the honest "code bridge unavailable — you don't
   have kb-code access" degrade, never a lying "kb-code down".
5. Add `code_url = "https://kbc.example.com"` to the relevant
   `[kb.<name>]` section in kb's own `kb.toml` (the `[kb.<name>]`
   `code_url` row in `configuration.md`) and restart the kb container
   (config-put restart per invariant #13, or a compose restart).

## Multi-user comment isolation

The artifact subdomain handler injects a user's comment payload when
`?cm=on`. To prevent reverse proxies (Caddy's cache, Cloudflare, etc.)
from leaking one user's comments to another, the response carries:

```
Cache-Control: private, no-store
Vary: Authorization, Accept, Cookie
```

Plain artifact bytes (no `?cm=on`) stay cacheable.

## mDNS daemon discovery (opt-in)

When the daemon runs on a LAN with multiple kbs, opt in to mDNS so
peers can discover each other automatically:

```toml
# kb.toml
[server]
addr = "0.0.0.0:4737"
mdns = true
```

This is a **non-loopback (`0.0.0.0`) bind**, so it is subject to the
[fail-closed rule](#fail-closed-on-a-token-less-public-bind) above: the daemon
**refuses to start** here unless you either run `kb token generate` first (then
non-loopback peers send `Authorization: Bearer <token>`) or set
`KB_ALLOW_NO_AUTH=1` to acknowledge an upstream auth gate. Do **not** run this
recipe token-less and unauthenticated on a shared LAN — it would expose every
`/api/*` verb (including `DELETE /api/kb`) to the network.

The daemon advertises `_kb._tcp.local.` with TXT record `v=<version>`.
The fleet verbs (`kb fleet status`) read `~/.config/kb/daemons.toml` —
auto-population from mDNS isn't wired in the consumer side yet
(deep-review D4). Browse advertised daemons from the shell:

```bash
avahi-browse -r _kb._tcp -t              # Linux (avahi-utils)
```

## Capture from the Android share sheet (v0.25)

The SPA ships a Web App Manifest `share_target` (`manifest.webmanifest`), so
once it's installed as a PWA, kb shows up as a share destination for any
`.md`/`.html`/`.txt` file (or a shared URL/selection) from another Android
app. **Android/Chrome only** — Safari on iOS has no `share_target` API, so
this recipe doesn't reach iPhones; use `kb capture` from a shell or the SPA's
in-app capture sheet there instead.

1. **Install the PWA.** Open the daemon in Chrome on the phone (e.g.
   `https://kb.<your-domain>`), then "Add to Home screen" / the install
   prompt. Chrome only offers a `share_target` app once it's installed —
   visiting the site in a regular tab isn't enough. The app has no address bar.
   It works behind an authentication proxy when you are logged in: the page
   asks for the manifest with its cookies. An icon made before that is only a
   bookmark; remove it and install again.
2. **Share into kb.** From any app's share sheet (a browser's "Share page…",
   a file manager, another PWA), pick kb. Chrome POSTs the file(s) + any
   shared `title`/`text`/`url` straight to `POST /capture` on the daemon —
   no intermediate upload UI, no service worker in the loop (kb's only one
   shows push messages and handles no request; the daemon handles the POST
   directly). A shared **URL or
   plain-text selection** (no file) lands as a small `.md` stub — the daemon
   never fetches the URL itself (SSRF ruling; kb dials a URL only for the
   `[webhooks]` outbound POST and for [push messages](kb-term.md#push-messages),
   and even then pins/filters the resolved
   IP — see [`configuration.md` § webhooks](configuration.md#webhooks)).
3. **Pick the destination kb.** The share-target route carries no `{kb}` in
   its URL (the OS decides where to POST, not the user), so set
   `[server.capture].default_kb` in `kb.toml` to the kb you want share-sheet
   captures to land in; unset, it falls back to the first configured kb. See
   [`configuration.md` § `[server.capture]`](configuration.md#servercapture).
4. **Sanitize-on-by-default for shared HTML.** Unlike the CLI/SPA capture
   paths (sanitize is opt-in there), an `.html` file arriving via the
   share-target route is sanitized (`ammonia`) by default — a page saved
   from a random app is untrusted content, and the stored source *is* the
   sanitized output.
5. **On success**, Chrome navigates to `/?captured=<kb>:<source_relative>`
   and the SPA shows a toast; there's no direct jump to the artifact detail
   because indexing is async (the watcher's next debounce), so the artifact
   may not exist yet at redirect time.
6. **Authelia (or any upstream auth gate) can swallow the share.** If the
   daemon sits behind an authentication proxy and your browser session has
   gone stale, Chrome's share-target POST hits the login redirect instead of
   `/capture` — the share silently fails (no toast, no error surfaced to the
   share sheet) rather than prompting you to log in inline. Open the PWA
   directly first to refresh the session if a share seems to have vanished;
   this is a known gap in how `share_target` interacts with redirect-based
   auth and out of scope for kb itself to fix.

## Web terminal (optional)

The SPA's Terminals hub is off unless `[terminal] enabled = true`, and it needs
the host-side `kb-term` runner. The install guide is
[`kb-term-install.md`](kb-term-install.md); the keys are in
[`configuration.md`](configuration.md#terminal). Deploy-side steps an operator
takes beyond that, each opt-in: a writable files corpus for uploads and Keep
in kb (`[terminal.files] kb`, a read-write bind mount for its source
directory); live capture on the harness machine (`KB_CAPTURE_LIVE=1`) so a
blocked session's question reaches the Conversation tab; and the status
beat (the statusLine tee wrap for Claude Code, a plugin checkout update and
omp restart for omp). `[terminal] max_terms` (default 8) bounds how many
live terminals a launch may leave running. Remember the gate is a convention
for one machine, not a boundary: keep the tier off unless you trust every
local process.

### Redeploying the terminal tier

The daemon, the host runner and the host `kb` CLI are three separate
artifacts. When a release touches the terminal tier, update them in this order:

1. **The daemon image** (your usual rebuild-and-swap of the kb container). New
   routes and fields appear here first; the SPA is baked into the image.
2. **The host runner**: re-run the `kb-term` installer with the new archive (see
   [`kb-term-install.md`](kb-term-install.md)) and `systemctl --user restart
   kb-termd.service`. Restart `kb-termd` only, never the `kb-term@*` holder
   units.
3. **The host `kb` CLI** (`kb` is what the harness hooks and the panes call, and
   it must resolve on the runner's `PATH`). Redeploying the container never
   updates it; `kb doctor --hooks` reports a CLI that is behind or ahead of the
   daemon as `cli-skew`.

A new daemon talking to an older runner does not break: a runner that predates
an op or a request field answers with a typed refusal the SPA shows as "update the
runner". Eight cases exist today: the per-file diff (`GET /api/terms/{id}/diff`,
also when only its `base` or `copy` is unknown), the list of changed files
(`GET /api/terms/{id}/changes`, also when only its `copy` is) and the list of copies
(`GET /api/terms/{id}/copies`) answer 200 `{"state":"runner-too-old"}`, running a command
(`POST /api/terms/{id}/exec`, off unless `[terminal] exec = true`) answers 200
`{"state":"runner-too-old"}` with empty output, a Files request for an extra
`browse_roots` location and the recent-files listing
(`GET /api/terms/{id}/ls?recent=1`) answer 501
`urn:kb:errors:terminal-runner-too-old`, and writing a terminal's label or pin
(`PATCH /api/terms/{id}`) answers 409 with that same type (the web app does not get
that far: the old runner lists no label, so it keeps labels and pins in the browser).
Deleting a file that was sent into a terminal (`DELETE /api/terms/{id}/files/{name}`)
answers 501 with it too, and the web app shows no bin with such a runner. The commands of
an answer (`/api/terms/{id}/runs`, the same switch as `exec`) answer 501 with it as well;
no other new operation has a typed old-runner answer.
Only the old runner's own refusal messages map to these (a runner `bad-request`
that is anything else stays a 400 with the runner's message).

What an update does to open terminals: restarting `kb-termd` does not end them.
Each terminal is a `kb-term@<id>` holder unit that owns its tmux server, and
`kb-termd.service` is `KillMode=process`, so the sessions survive a runner
restart. Restarting the kb container (or any in-process config restart)
closes every open terminal WebSocket with code 1012; the terminal itself keeps
running and a viewing panel reconnects with a fresh ticket, so a panel in a
browser does drop and re-attach. Restarting a `kb-term@*` holder unit does end
its session.

A holder that is killed or fails leaves an exit record under the runtime
directory (`/run/kb-term/s/<id>/exit.json`, written by the per-instance
`kb-term-ended@<id>.service` failure handler through `kb-term record-exit`),
and every terminal leaves a `launch.json` at start. They live on tmpfs and are
removed with the terminal's directory. The runner's `ended` and `memory` ops
read them and the holder cgroups; `kb-term ls --memory` and four `kb-term
doctor` rows show what a host can report. No unit reaps on exit and none sets
`ManagedOOMPreference=avoid`: whether and how a memory policy acts is a
separate, default-off setting of the daemon, not of these units.

## Hardening checklist

- Bind kb-server to `127.0.0.1` only (or the docker bridge address a
  dockerised proxy reaches); let the reverse proxy (Traefik in this guide)
  own the public IP.
- Set `[server] hostnames` to the names your proxy publishes, and keep
  `trusted_proxies` to exactly the proxy peers. Without `hostnames`, a
  non-loopback peer is not `Host`-checked.
- Give the reader and guest Hosts their own exact-Host routers, with no SSO and
  no bearer injection, and remove those routers whenever the section is
  disabled. The guest router must pass `Authorization` through.
- After a build that changes search or rendering on a boundary Host, run
  `kb reindex` once for every corpus exposed through `[reader]` or `[guest]`.
- Gate `*.artifacts.<domain>` at the edge (artifact hosts have no daemon
  auth). They serve every ordinary file in the corpus folder, so keep secrets
  out of it. Names that start with a dot and files removed with `kb exclude`
  answer `404`. One exception: a document inside a dot-folder (`.plans/a.html`)
  opens, and can load that folder's ordinary files. A link to it from a document
  outside the folder answers `404`; open it from the gallery or search.
- Set `KB_DEV_ORIGIN_ANY=0` (the default) — only the production
  proxy host(s) should pass the Origin allowlist. (Artifact origins are
  refused either way.)
- `kb token generate` and verify `stat -c %a $(kb token path)` is
  `600`.
- Keep the state dir private. New installs create it `0700`, and new
  comment files, attachments, slates, backups and captures `0600`. Files and
  directories from an older version keep their mode; tighten them once with
  `chmod -R go-rwx <state dir>`. Do the same for a sessions corpus unless
  another user has to read it.
- Enable systemd `ProtectSystem=strict` + `PrivateTmp=true`.
- For comments + reviews, enable `[kb.<name>.outbound]` scrubbing
  (v0.3 G3) so any kb-prompt or PII is stripped on egress.
- If you enable `[webhooks]`, prefer a **loopback** receiver. LAN
  receivers need `allow_private = true` (RFC1918/ULA only). Link-local
  and cloud-instance metadata are always refused; dial IPs are pinned
  after resolve. See [`configuration.md` § webhooks](configuration.md#webhooks).
- Rotate the token any time the proxy config or operator set
  changes (`kb token rotate && systemctl restart kb-daemon`).
- Monitor `GET /healthz` from your uptime checker. It needs no token and
  reports only the daemon name, uptime and kb count. The reader and guest Hosts
  answer 404 there, so probe the operator Host.

To expose a read-only subset of public documents, do not harden your main
daemon; follow the [public mirror recipe](public-mirror.md) (a dedicated daemon
behind an allowlisting edge).
