# Security policy

kb is a self-hosted daemon. There is no multi-tenant kb.dev — every
deployment is a single process an operator runs themselves, so this policy
covers the code, not a hosted service.

## Supported versions

Security fixes target the **latest tagged release** and **`main`**. There is
no long-term-support branch; upgrade to the latest tag to pick up a fix.

A fix is released as a new `v*` tag within 72 hours of landing on `main`
(the cadence is recorded in [packaging/README.md](packaging/README.md)).
Release tarballs and container images carry build-provenance attestations.
Check the signing workflow and the tag, not only the repository: see
[Verifying a release](docs/packaging.md#verifying-a-release). The release job
that signs and publishes compiles nothing, and the jobs that compile hold no
write token.

## Reporting a vulnerability

**Please do not open a public issue for a security report.** Use GitHub's
private vulnerability reporting on this repository: **Security tab → Report a
vulnerability**. That opens a private advisory thread with the maintainers
before anything is public. There is no security email address — the GitHub
flow is the only reporting channel.

## The boundary, in one table

kb has **one trust tier**: identity is attribution, not authorization. Every
request kb admits is a full co-operator, with one limit: a caller that signs in
with a token cannot change the settings that decide who is trusted or what the
daemon runs (the `PUT /api/config` row below). There are no roles, no per-corpus
ACLs inside that tier and no public mode, and none are planned: *the corpus
mount is the access boundary* (what a daemon's `kb.toml` mounts is what it can
show), and anything that must cross a trust boundary goes through `kb share`,
which scrubs. There are TWO deliberate, narrow exceptions, both off by default,
each on its own dedicated Host and outside `/api`: `[reader]` (a second trust
boundary: link tokens for a browser, read-only unless a token is granted
comments or one user's reading state) and `[guest]` (a third: `kbg_` bearer tokens for an agent that is not
yours, read-only unless a key is granted drops, which stay inert until the
operator promotes them). Neither grants an identity, and neither is an ACL
inside the operator tier.

"Loopback peer" means the **raw TCP peer** is a loopback address
(`127.0.0.0/8`, `::1`, or the IPv4-mapped `::ffff:127.0.0.1`) and any
`X-Forwarded-For` it sends holds only loopback addresses. A header that cannot
be read as addresses counts as a remote client. A peer listed in
`[server] trusted_proxies` is **not** a loopback peer: it is believed about
the client's address and the user's name, and it needs a token like any other
peer. **A same-host proxy that sends no `X-Forwarded-For` makes every one of
its clients the operator, so it must always set that header.** The `Host`
guard below looks at the raw TCP peer only.

| Surface | Who can reach it | Auth | Notes |
|---|---|---|---|
| `/api/*` (kb daemon) | Loopback peer; any other peer that presents a token | `auth_bearer`: loopback peer is the operator; otherwise a registry token or the shared token; a token-less non-loopback request is `401`, unless `KB_ALLOW_NO_AUTH=1` is set and no shared token is configured: then every request that reaches `/api` is admitted as the operator (the web terminal still refuses it), so every edge route to the daemon must authenticate | Behind the `Host` guard (see below). A non-loopback bind with no token refuses to start unless `KB_ALLOW_NO_AUTH=1`. |
| `PUT /api/config` (settings) | As `/api`, but a token caller may change only a short list of harmless keys | As `/api`, then the terminal tier's caller rule for every other key: no token callers while `[terminal] refuse_token_callers` is `true` (default) | Locked by default, so a new setting is protected until it is listed as open. `[backup] remote_cmd` is a program and is never accepted over HTTP. `GET /api/config` hides the webhook URL, the uploader command and destination, and redaction patterns from the same callers. See [configuration.md](docs/configuration.md#who-may-change-a-key-over-http). |
| `/capture` (web share target) | Same as `/api` | `auth_bearer` + `Host` guard | A corpus write that lives outside the `/api` nest because browsers post to a fixed path. |
| `/healthz` | Anyone who can connect, on every host except the reader Host and the guest Host (each answers its own uniform 404) | None | Liveness only; carries no corpus data. |
| `/metrics` (Prometheus) and `/api/metrics` | As `/api` | `auth_bearer` + `Host` guard | Coarse counters by default; detailed tables need `[server] metrics = true`. |
| Artifact hosts `<id>.artifacts.<suffix>` | **Whoever can resolve and reach the host** | **None.** They sit outside `auth_bearer` by design | Serve sandboxed HTML for the SPA's iframes. Non-loopback requests get the outbound scrub. See "Artifact hosts" below. |
| Web app pages (`/`, `/a/<kb>/<path>`, every other non-`/api` path on the main host) | Anyone who can connect | None | The same static page for everyone. On `/a/<kb>/<path>` a caller that `/api` would admit, on an allowed `Host`, also gets the document's title and description in the page head, or a redirect if it moved; off loopback the `[outbound]` redactions apply to that text. Anyone else gets the bytes of `/`. No other page can frame these pages. |
| `?cm=on` annotator payload | Same as artifact hosts | None | Inlines the comment sidecar for the annotator. Private notes are stripped structurally and the ETag is computed over the filtered body. |
| Live transcript routes (`/api/sessions/presence`, `/api/sessions/{id}/live`) | Loopback peer only | Loopback, checked in the handler; no override | Serve unscrubbed mid-flight transcript bytes. `live-status` and the slate routes ride `auth_bearer` with a forced scrub floor. |
| kb-code working-tree and ref mutations (checkout, suggestion apply, branch/ref writes), raw transcript text | Loopback peer only | Loopback; no `KB_ALLOW_NO_AUTH`-style override | Review-scoped mutations (comments, verdicts, dispositions) open to a bearer caller only with `[review] remote_mutations = true` (default `false`). |
| kb-code `/api/*` (reads) | As the kb daemon | `auth_bearer` + its own `Host` allowlist | Loopback peers are always `Host`-checked; other peers once `hostnames` is non-empty. |
| Reader links (`[reader]`, off by default) `GET /r/<token>/...` on the dedicated reader Host | **Whoever holds a link token** | A bearer capability in the URL path: SHA-256 compared in constant time against issued records, expiry (default 90 days, max 365) and revocation, per-token and per-client budgets | Read-only apart from two grants. Comments (opt-in per token AND per corpus): it can add plain-text comments and replies, attributed `<label>.<token-id>@reader` (a comment also tagged `reader-link`), and resolve or reopen its own; it cannot edit or delete anything. Reading state (opt-in per user in `[reader] reading_users`, per token in `reads_as` AND per corpus in `reading_progress`): it shows what that user has read there and can change their marks and places. The username opens nothing else and is on no page. In both cases: an explicit corpus allowlist, never a memory-scope corpus; sanitised, redacted pages; every denial is one empty 404. Residual risks: **a leaked link that reads as a user shows what that user has read in the granted corpora and lets its holder change it**, until it is revoked (which takes effect within about 5 seconds); with the comments grant its holder can also resolve and reopen the comments that user wrote. The `Origin` check on the forms must accept `Origin: null` (what a `no-referrer` page sends) so it is a second line, not a CSRF token, and the unguessable path is the credential; and agents read comments, so a comments grant is in effect permission to leave instructions for the operator's agents (provenance `@reader` / `reader-link` is the mitigation). No page can frame the reader unless the operator sets `[reader] frame_ancestors`; then only the listed origins can in a browser that reads `frame-ancestors`, and any page can in an older one. A listed page holds the link token and can place its own content over the reader, so list only a page you control. The reader Host is refused on `/api`, `/capture` and `/metrics`. A plain-http hit is logged by the proxy in front of the daemon. See `docs/configuration.md` `[reader]`. |
| Guest surface (`[guest]`, off by default) `/g/v1/*` on the dedicated guest Host | **Whoever holds a `kbg_` token** | `Authorization: Bearer` only; SHA-256 compared in constant time; expiry (default 30 days, max 90) and revocation; per-token, per-client and per-day budgets | Text views of an allowlist of corpora; memory, session and terminal-file corpora are refused with no waiver. With the drop grant AND `[guest] drops = true`, a key may file inert Markdown for review. With the sessions grant AND a non-empty `[guest] session_roots`, a key may read (never write to) the conversation of sessions in progress whose working directory is inside those directories: secret shapes, home paths and high-entropy strings are removed, everything else the operator and the agents wrote or printed is not. Never reaches `/api`, `/capture`, `/metrics`, `/healthz`, the SPA or an artifact. An empty 404 outside `/g/v1`, one empty 401 for every credential failure. Every served call is logged before it is answered. |
| `/api/guest*` (the operator's side of the guest tier) | As `/api` | `auth_bearer`; resume, promote and restore also need an exact `Origin`, `X-Kb-Intent: guest` and a non-token caller | Pause and reject ride plain auth, but a request that carries an `Origin` must carry the app's own. A guest's query text and drop text are returned only to a request that passes the read gate. The gate stops cross-site requests, not a local process that forges both headers. |
| Terminal tier `/api/terms*` and `/api/term-prompts*` (`[terminal]`, off by default) | The operator's browser | Exact `Origin` on mutations, `X-Kb-Intent: terminal`, token callers refused by default, no loopback bypass | A local process can forge both headers: this is a guard against cross-site requests, not a sandbox. |
| Webhooks (`[webhooks]`) | Outbound only | n/a | Adds no inbound surface. Destinations are policy-filtered and the dialled IPs pinned per POST; redirects are disabled. |

### The `Host` guard (DNS rebinding)

A browser always sends `Host`, and that is the one request header a
DNS-rebinding page controls. Without a check, a page at
`http://evil.example:4000` whose DNS flips to `127.0.0.1` arrives from a
loopback peer and would inherit the loopback bypass. kb refuses a request
whose `Host` is not a loopback label, the host of `parent_origin`, an entry in
`[server] hostnames`, or the host literal of `addr`. Enforcement is decided on
the raw TCP peer:

- a **loopback peer or a `trusted_proxies` peer is always checked**, with no
  configuration;
- any **other peer is checked only once `[server] hostnames` is non-empty**.
  This is deliberate (an upgrade must not 403 a deploy that never listed its
  proxy), and it means **a reverse-proxied or LAN deployment is not protected
  by this check until you set `hostnames`**. Set it.

This guard first shipped after v0.43. v0.43 and earlier are affected.

### Artifact hosts

Artifact hosts are unauthenticated and an artifact id is
`sha256(source-relative path)[:12]` with no secret key, so the id of any
common path (`index.html`, `README.md`) is computable by anyone. Treat
`*.artifacts.<domain>` as readable by whoever can reach it:
**gate it at your edge** (the same identity-aware proxy or network allowlist
as the rest of the deployment). Do not rely on the id being unguessable.

An artifact host serves the documents of its corpus and the ordinary files
beside them (styles, scripts, images, data). It answers `404`, as for a file
that does not exist, for a path with a file or folder name that starts with a
dot (`.git/config`, `.env`) and for a file you removed with `kb exclude`. A
document that itself lives in a dot-folder opens, and can load the ordinary
files of that folder; other documents cannot.
Every other file in the corpus folder can be read, and text files other than
HTML and Markdown are not scrubbed. Do not keep secrets in a corpus folder.

### Posture details

The points below are the load-bearing ones (full detail, with rationale, in
[docs/architecture-invariants.md](docs/architecture-invariants.md) §3-§4):

- **Loopback bypasses auth and outbound scrubbing**, but only when the TCP
  peer itself is loopback and every `X-Forwarded-For` entry is loopback too.
  A listed proxy on another address never gets the bypass.
- **`trusted_proxies` is empty by default.** A same-host reverse proxy already
  connects from loopback and needs no configuration; a proxy reaching the
  daemon from elsewhere (e.g. a container bridge) must be listed explicitly.
  Entries may be IPs or DNS names (re-resolved every 30 s; a name stops being
  trusted after about 5 minutes of failed resolution).
- **`X-Forwarded-For` is walked right-to-left**, over every header line, so a
  client cannot forge a leading `127.0.0.1`. An entry that is not an address
  ends the walk and the client counts as remote.
- **A non-loopback bind with no token refuses to start**, and a token-less
  non-loopback request gets `401` at request time too, unless
  `KB_ALLOW_NO_AUTH=1` is set and no shared token is configured. Then every
  request that reaches `/api` is admitted as the operator, so every edge route
  to the daemon must authenticate.
- **Identity is attribution, not authorization.** Restricting what a
  deployment can see is done by what its `kb.toml` mounts, not by an
  in-daemon permission model.
- **Artifacts are served under a separate host suffix**
  (`[server] artifact_host_suffix`) so untrusted rendered HTML/JS cannot
  script the daemon's own API origin. Artifact-iframe `Host`s are refused on
  `/api`, `/capture` and `/metrics`, and a state-changing request whose
  `Origin` is an artifact page is refused on every path.
- **The web app cannot be framed.** Its pages send
  `Content-Security-Policy: frame-ancestors 'none'` and
  `X-Frame-Options: DENY`, so no page can place it under a decoy and borrow a
  click. The one page made to be framed, `/sketch.html` (drawings), sends
  `sandbox allow-scripts; frame-ancestors 'self'` and never has the web app's
  origin. Embedding the UI in another site's iframe is not supported.

## Known open edges

These are public, tracked, and not yet closed. The adversarial review that
found most of them is public:
[docs/research/kb-adversarial-review-2026-09-30.md](docs/research/kb-adversarial-review-2026-09-30.md)
(see also [kb-week-review-2026-09-28.md](docs/research/kb-week-review-2026-09-28.md)).

- **`hostnames` is fail-open for non-loopback peers until it is set** (see
  above). A boot warning fires when it is empty and the bind is non-loopback,
  `trusted_proxies` is set, or `KB_ALLOW_NO_AUTH=1`.
- **HTTP/2 `:authority`.** The guard reads `Host`, or the request-URI
  authority when `Host` is absent. Whether every HTTP/2 front-end presents a
  consistent value is not proven for all proxies; terminate with one that
  rewrites `Host` to the name you publish.
- **Artifact-id predictability** and the unauthenticated artifact hosts (above).
  Edge gating is a requirement, not an option.
- **Transcripts are scrubbed for secrets only** (see "Data at rest"): personal
  data in a transcript is stored as written.

## Data at rest

What kb keeps on the box that runs it. Nothing here leaves the box unless you
configure `[webhooks]`, a backup `remote_cmd`, `[reader]` or `[guest]`, run
`kb share`, or publish the daemon or its artifact hosts. A reader link or a
guest key serves corpus text to whoever holds it; revoking it, or pausing a
guest, stops new reads but does not recall what was already read.

| What | Where | Scrubbed? | How to remove it |
|---|---|---|---|
| Your corpus files (HTML/Markdown) | The source directories you mount | n/a (they are your files) | Delete the file; `kb exclude` hides one from the index |
| The search index (text, chunks, embeddings) | `<state>/` per kb (LanceDB + SQLite) | No: it indexes your files as they are | `kb reset --kb NAME` (daemon stopped, or `--force`) |
| Captured agent transcripts (sessions corpus) | The sessions corpus directory, as artifacts | **Secrets only**, at capture time (`kb sessions scrub`); not PII | `kb sessions rescrub --apply` re-scrubs old captures; delete the artifact file to remove one |
| Subagent sidecar text and resolved commit subjects | Inside the same capture artifact | Secrets scrubbed at capture; commit subjects too | As above |
| Reading history, places, marks and progress, per user | SQLite in `<state>/` | No | `kb reset` (wipes index state, including history); Settings > Admin can wipe the history of one kb. `[retention]` prunes old visits, not places and marks |
| Zero-hit search queries | In the daemon's memory (a bounded ring) | No | Restart the daemon |
| Memory recall ledger (`memory_recalls`) | SQLite in `<state>/` | No | `kb reset`; `kb forget --purge` removes a memory itself |
| Comments and notes | `<state>/<kb>/.review/` (attachments in `.attachments/`) | No | Delete the comment; `kb reset --kb NAME --all` also removes `.review/`, but not `.attachments/` or `.proposals/` |
| Slates, dispatch ledger, terminal prompts | `<state>/slates/`, `dispatch/`, `term-prompts/` | Dispatch text is secrets-scrubbed | Remove the file with the daemon stopped |
| Reader and guest token records | `<state>/reader-tokens/`, `<state>/guest-tokens/` | SHA-256 only | `kb reader revoke`, `kb guest revoke` |
| Guest acts and drops | `<state>/guest/` | Drop bodies as submitted | A rejected or withdrawn body is deleted after 30 days; in backups |
| Guest access log (calls, networks, redacted queries) | `<state>/guest-access/` | Queries redacted | Rotated, never younger than 24 h; not in backups |
| Backups | `<state>/exports/` and any `remote_dest` | Not separately scrubbed: a backup holds the data listed above | Delete the tarball; retention is `[backup] keep_exports` |
| Daemon logs | `<state>/log/` | Not a scrub target: the daemon's own diagnostics | Deleted after `log_retention_days` (default 14) |

Outbound scrubbing (`[outbound]`) applies when an artifact **leaves** the
daemon to a non-loopback caller, and `kb share` always strips the
`kb-prompt` template, from HTML and from Markdown source, unless you pass
`--no-scrub`. Outbound scrubbing covers the artifact hosts, the
single-artifact read, the `.zip` download and the version diff. A captured
transcript read any of these ways also loses known secret shapes and long
random-looking strings, with or without an `[outbound]` section. It is not an
at-rest control.

Sharing one document publishes that document and the page assets it loads. It
does not publish other documents, hidden files or files outside the corpus, even
when the page names them.

If you find a way to defeat any of the above (bypass the loopback gate, forge
an identity, escape the artifact-host isolation, or trigger a mutation without
a token), that is exactly what the private reporting channel above is for.
