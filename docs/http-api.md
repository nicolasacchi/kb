# HTTP API

The narrative canon for the daemon's HTTP surface: what each endpoint is
for, its parameters, its response shape and the behaviour behind it.
Everything lives under `/api` unless noted; auth is a bearer token with a
loopback bypass ([self-host.md](self-host.md)), and errors are RFC 7807
`application/problem+json`.

Two generated companions keep this page honest:
[`api-routes.md`](api-routes.md) is the complete method/path/handler table
extracted from `router.rs` (`just api-docs`; CI fails when it is stale) and
never trails a new endpoint, and
[`web/src/api/generated/`](../web/src/api/generated/) carries the wire types
for SPA-facing responses. Read this page for meaning, the table for
completeness.

Related: [CLI reference](cli.md) · [kb-code](kb-code.md) ·
[project overview](../README.md).

```
GET  /healthz                               unauthenticated liveness probe → {status,daemon,uptime_secs,kbs}
                                            (top-level route, NOT behind bearer-auth or rate-limiting)
POST /api/client-errors                     BPH-B2: the SPA's error beacon. Body <= 4 KiB (413
                                            problem+json past it) from a CLOSED field set
                                            {kind: root|boundary|window|unhandledrejection|boot,
                                            label, name, message, stack, component_stack,
                                            build_sha, path, ua_family}; unknown fields are
                                            ignored, a bad kind or a non-object body is 400.
                                            `path` loses any `?`/`#`; `stack` and
                                            `component_stack` keep their top 10 lines; text
                                            fields go through the sessions secrets floor (a
                                            surviving token pattern drops the whole field).
                                            204. An ordinary `auth_bearer` /api route in its
                                            own rate-limited sub-router (60/min/token,
                                            loopback bypass like its neighbours). Memory-only:
                                            nothing is indexed or written but one tracing line.
GET  /api/client-errors                     the in-memory ring (newest 200 posts, empty after a
                                            restart), newest first:
                                            `{schema:"kb-client-errors/1", since_boot:{total,
                                            distinct, by_kind}, errors:[{fingerprint, kind,
                                            label, name, message, stack, component_stack,
                                            build_sha, path, ua_family, at_unix, count}]}`.
                                            `fingerprint` is a stable hash of kind + label +
                                            name + first stack frame (the message when there
                                            is no stack); `count` is its running count.
                                            `kb daemon doctor` prints one `browser` line from it.
GET  /api/identity                          daemon name + version + kbs, plus
                                            the caller's resolved `user`,
                                            `identity_source` (header|token|
                                            legacy|loopback|unauthenticated;
                                            the last is a caller with no
                                            credential that is not on loopback,
                                            admitted only by
                                            `KB_ALLOW_NO_AUTH=1`) and the configured
                                            `operator` (v0.34). Also the
                                            kb-sibling/1 HELLO: `build_sha`,
                                            `sibling_protocol` ("kb-sibling/1"),
                                            `sibling_major` (1) and
                                            `schema_epoch` (this binary's
                                            highest embedded migration — the
                                            number the boot guard compares each
                                            volume against). `terminal_admitted`
                                            says whether this request's caller
                                            may use the terminal surface at
                                            all (`[terminal] enabled` AND the
                                            gate's caller class admits it) —
                                            computed per request, never a
                                            grant (Origin + intent header +
                                            single-use ticket still apply).
                                            `guest` is `{enabled, admitted}`:
                                            `[guest] enabled` and whether this
                                            request's caller class is admitted
                                            by the guest gate
                                            (`[guest] refuse_token_callers`),
                                            computed per request, never
                                            omitted, never a grant.
                                            `state_instance` is a random,
                                            non-secret marker (32 hex, no
                                            paths) the daemon writes into its
                                            own state dir at boot; `null`
                                            when it could not persist one, and
                                            absent on an older daemon. `kb
                                            doctor --hooks` compares it with
                                            the marker in the state dir the
                                            CLI can read to tell whether
                                            `backup-age` is looking at the
                                            daemon's own state. A sibling daemon
                                            handshakes here before its first
                                            call and fails closed on a mismatch;
                                            /healthz stays pure liveness.
                                            `terminal` is `{enabled, files,
                                            exec}` (`files` is `null` or `{kb,
                                            federated}`): the `[terminal]` /
                                            `[terminal.files]` names and flags
                                            only, never a path or a count;
                                            `kb doctor --hooks` reads it.
                                            `exec` is true only when the tier
                                            is enabled and `[terminal] exec`
                                            is true (the commands of an
                                            answer can be run: `POST
                                            /api/terms/{id}/runs`, and the
                                            older `/exec`); a
                                            config flag, never a grant, and
                                            absent on an older daemon.
                                            `browser` is the same for
                                            `[terminal] browser` (`GET
                                            /api/terms/{id}/browser`).
                                            `share` is `{configured, token_present}`
                                            (two booleans): `[share.cloudflare]`
                                            or `[share.github]` is configured,
                                            and at least one configured host has
                                            a non-empty token in the daemon's
                                            environment. Never a token, a length
                                            or a variable name; `kb daemon
                                            doctor` warns on `true`/`false`.
                                            `desk` is `{kb, served_by}`: the corpus
                                            `[server.capture] desk_kb` names (`null`
                                            when not set; not checked against `kbs`)
                                            and which of `reader` and `guest` may
                                            serve it. `kb desk` without `--kb` and
                                            `kb doctor --hooks` read it; absent on an
                                            older daemon.
GET  /api/users                             v0.34 — configured ∪ observed users
                                            {name,display,configured,observed}
GET  /api/kbs[?counts=false]                list configured kbs. Default: with
                                            doc_count, last_index_at and
                                            newest_doc_at (when the newest
                                            document arrived, null without
                                            documents). The counts and the
                                            arrival are kept until they change.
                                            counts=false: config fields only
                                            (name, path, memory_scope, kind,
                                            default_search_category,
                                            code_url, code_repos [omitted when
                                            empty], embedding_model,
                                            project_slugs [always an array,
                                            empty when unset], paused) — never
                                            touches the storage actor; the per-prompt
                                            pre-flight (remember / recall
                                            auto scope / context / doctor).
                                            The count fields are ABSENT, not
                                            0. An older daemon ignores the
                                            param and returns counts. Every row,
                                            in both forms, carries `paused`
                                            (bool, read from memory): nothing
                                            is indexed until resume. An older
                                            daemon sends no `paused`.
                                            With counts, `vectors_behind`: how many
                                            documents still have the vector of an
                                            earlier model after the model was
                                            changed. `kb reindex` makes them again.
                                            Omitted at 0.
                                            Both forms carry `kind`: what the
                                            corpus holds, one of `documents`,
                                            `memory`, `sessions`, `files`. For
                                            display only (which list or page
                                            shows it): never access, recall or
                                            ranking. How it is decided:
                                            docs/configuration.md,
                                            "What a corpus holds".
GET  /api/project-corpora[?project=NAME]     the corpora that belong to a project:
                                            {label?, corpora:[{kb, why}],
                                            outside:[{kb, readers, guests,
                                            public_repo}]}. NAME is the project's
                                            id, the slug of its sessions, its
                                            label or the name of its folder. An
                                            unknown name answers 200 without
                                            `label` and with no corpora. `why` is
                                            `named` ([projects.<id>] `kb` and
                                            `corpora`, first) or `folder` (the
                                            corpus lies in the project). `outside`
                                            lists, whatever the project, the
                                            corpora in the reader ceiling, in the
                                            guest ceiling, or in a repository
                                            marked `public`; one that is not
                                            listed is not known to be seen. Names
                                            only: no folder of the host, whoever
                                            asks. Only to be offered: no search,
                                            recall or access rule reads it
GET  /api/kb/{kb}/sources                   sources in a kb
GET  /api/kb/{kb}/docs[?offset=N&limit=N&projection=slim|default|atlas
   &folder=PATH&folder_exact=1&tags=CSV&caps=CSV&since=7d|30d|all&index=1
   &category=KB-CATEGORY&from=UNIX&to=UNIX
   &read=never-opened|unread|in_progress|read|changed (csv any-of)
   &sort=recent|indexed|created|title|words|residue&dir=asc|desc&group=folder]
                                            list/filter artifacts. Bare array
                                            by default; pass offset= (or
                                            envelope=1) for the paginated
                                            {docs,total,offset,limit,has_more}
                                            envelope. projection=atlas (or the
                                            legacy include=atlas) adds
                                            atlas_x/y/cluster fields. category=
                                            is an exact kb-category include;
                                            from=/to= bound mtime_unix (the
                                            reader's "modified around" pivot).
                                            W1.A: default/full rows carry
                                            read_state/read_pct/last_opened_unix
                                            (page-scoped rollup join, never
                                            memoized — #15); read= filters on it
                                            (never-opened = absent from the
                                            rollup; the antilibrary facet).
                                            READ3: the rollup counts the
                                            caller's own visits only, in the
                                            web app or through a reader link
                                            that reads as them; an
                                            agent `kb cat`/`get`/`read` leaves
                                            the artifact never-opened. The state
                                            is the mark on the document, else a
                                            reading-list override, else the
                                            furthest point by words (read from
                                            95%); read_pct is that point, so
                                            opening again never lowers it.
                                            CT-F4: default rows also carry
                                            session_residue — how many OTHER
                                            memories were born in this doc's own
                                            kb-session, summed across the
                                            memory-scoped corpora (page-scoped,
                                            absent when zero, SURFACED never
                                            scored). sort=residue orders by it
                                            ("docs whose conclusions someone
                                            kept"); docs with no kb-session sort
                                            last under either dir.
GET  /api/kb/{kb}/docs/{id}                 single artifact metadata. A MOVED
                                            old id 301s to the new id via the
                                            moves chain (F3).
GET  /api/kb/{kb}/docs/by-path/{*path}      resolve a source-relative path to
                                            the artifact (path-based permalink).
                                            A MOVED old path follows the moves
                                            chain and answers 200 with the LIVE
                                            doc (its `source_relative` differs
                                            from the request; the SPA uses that
                                            to replace the URL). Unknown: 404.
POST /api/kb/{kb}/docs/{id}/move            move/rename ONE artifact. Body:
                                            {to: source-rel path}. Runs the
                                            relocate engine (id changes with the
                                            path; comments/history/lists/edges/
                                            sessions migrate; moves row serves
                                            redirects). Returns {old_id, new_id,
                                            old_source_rel, new_source_rel,
                                            broken_links?: […]}: the relative
                                            links of the page that worked before
                                            the move and lead to nothing now;
                                            absent when there are none.
                                            409 target exists · 404 unknown ·
                                            400 escape/invalid. Parent dirs are
                                            created (no mkdir op). `to` names a
                                            file inside the corpus: 400 for an
                                            absolute path, a `..` part, a
                                            trailing `/`, a part that starts with
                                            a dot, or an extension the kb does
                                            not index. `//` and `/./` are
                                            collapsed, and links are followed,
                                            before the id is derived. Also 409
                                            when comments or attachments of
                                            another document are stored for the
                                            target. 400 when the target would be
                                            read as another file type (.html to
                                            .md).
POST /api/kb/{kb}/folders/rename            batch-relocate every artifact under
                                            {from} to {to} (deterministic order,
                                            stop-on-first-error; completed items
                                            stay consistent). The other files
                                            (images, data, not indexed yet) move
                                            along after them. Returns {moved:[…],
                                            files_moved:[{old_source_rel,
                                            new_source_rel}], left_behind:
                                            [{source_rel, reason}]}: dot files,
                                            links, excluded files and files with
                                            comments but no document stay, and
                                            files that skip_patterns hide now but
                                            would not hide at the new path, and
                                            files that a link at the new path
                                            would put into a dot directory. A
                                            directory that cannot be read stays
                                            too (500 if it holds a document).
                                            Every target name follows the `move`
                                            rules and is checked before the first
                                            file moves; 409 when one is taken.
PATCH /api/kb/{kb}/artifacts/{id}/meta      edit kb-tags / kb-category in the
                                            artifact's source ({tags?:[],
                                            category?:""}); rewrites the HTML
                                            <meta> or .md frontmatter in place
                                            (byte-preserving) then re-indexes.
                                            Returns the effective {tags,
                                            kb_category} after re-parse. Also
                                            {remove_tags?:[], remove_category?,
                                            clear_expires_at?}: take single tags
                                            out and leave the text of the others,
                                            remove the category only where it has
                                            this value, remove a draft's
                                            kb-expires-at (`kb desk promote`).
                                            400 when tags and remove_tags are
                                            both set, and when
                                            a value has a line break or another
                                            control character. 404 when the file
                                            is outside the corpus folder; the
                                            same holds for `…/content`, `DELETE
                                            …/artifacts/{id}` and the notes
                                            routes.
PUT  /api/kb/{kb}/artifacts/{id}/content    replace-in-place: ONE multipart
                                            file. Extension must resolve via
                                            the kb's ext map AND the same
                                            pipeline family as the existing
                                            file (.md cannot replace .html
                                            → 415). Capture byte caps.
                                            Atomic write; watcher reindexes.
                                            Optional fields for a desk draft:
                                            `restamp=true` keeps its category,
                                            tags, session and expiry in the new
                                            text, `ttl_secs` renews the expiry
                                            (400 outside `handoff/`, or when
                                            the file is not valid UTF-8).
                                            Returns {id, source_relative,
                                            bytes}. 401 on token-less
                                            non-loopback.
GET  /api/kb/{kb}/artifacts/{id}/versions[?at=<unix>]
                                            version timeline: {mode, versions:
                                            [{ref, source: working|git|index,
                                            label, author, ts_unix, short}]},
                                            per the kb's `versions` mode.
                                            CT-F6 (RFC 7089 Memento): `at`
                                            (unix SECONDS) additionally
                                            resolves the timeline AT that
                                            instant, adding `memento:
                                            {at_unix, relation:
                                            "nearest-prior", found, exact,
                                            version?, oldest_ts_unix?,
                                            note?}` and a `Memento-Datetime`
                                            header carrying the RESOLVED
                                            version's own datetime. The
                                            answer is always the newest
                                            version at or before `at` —
                                            `exact` says whether it landed
                                            on that version's own second,
                                            and an instant older than every
                                            version is `found:false` + a
                                            `note` naming the oldest, NEVER
                                            a silent fallback to it.
                                            Per-artifact resolution only —
                                            not a corpus timeline, and it
                                            touches no ranking (`recall
                                            --as-of` stays rejected). Absent
                                            `at`, the response is unchanged.
GET  /api/kb/{kb}/docs/as-of?at=<unix>&ids=<id>,<id>,...
                                            OL TIME1 (Library time scrubber):
                                            the per-artifact `versions?at=`
                                            answer for a page of ids in ONE
                                            call. {at, mode, items:[{id,
                                            state, reason?, memento?}],
                                            summary:{hit,miss,pending,
                                            unavailable,unknown}}, items in
                                            the order of `ids`. `memento` is
                                            byte-for-byte the per-artifact
                                            memento (nearest-prior; a miss
                                            carries `oldest_ts_unix` + `note`
                                            and never degrades to the oldest
                                            version). States: hit | miss |
                                            pending (not finished within the
                                            5 s wall deadline) | unavailable
                                            (`reason`: mode_off | transcript
                                            | error — one failing item never
                                            fails the request) | unknown (no
                                            such id). 400 problem+json: `at`
                                            missing/malformed (ANY instant is
                                            otherwise answered; the working
                                            tree wins at `t >= mtime`, so
                                            clients clamp); `ids` empty or
                                            more than 100 (refused, never
                                            truncated). Ordinary bearer auth
                                            (401 token-less non-loopback), no
                                            loopback gate. An OVERLAY:
                                            `GET .../docs` ignores `at`, and
                                            ranking/search are never as-of.
                                            Intended consumers: a page of
                                            visible artifacts that wants
                                            "which version stood at T" for
                                            many ids in one call (one request
                                            instead of N `versions?at=`
                                            reads). The reader does not use
                                            it: it opens ONE artifact's body
                                            via `?at=` on the artifact origin
                                            (see below).
GET  /api/kb/{kb}/artifacts/{id}/diff[?from=&to=&mode=text|raw]
                                            diff between two version refs
                                            (defaults: most recent prior
                                            version → working tree; mode=text
                                            is rendered prose, raw is source
                                            text). A caller that is not on
                                            loopback gets both modes after the
                                            kb's outbound scrub, applied to
                                            each side before the diff: the
                                            prompt template dropped (with
                                            strip_kb_prompt), redactions
                                            applied, and a captured
                                            transcript's secrets and long
                                            random strings masked. Returns
                                            {from, to, mode,
                                            hunks:[{old_start, new_start,
                                            lines:[{tag, old_lineno,
                                            new_lineno, text}]}]}. An `index:<n>`
                                            ref opens only this artifact's own
                                            snapshots (400 otherwise).
GET  /api/kb/{kb}/artifacts/{id}/since-visit
                                            OL IDEA2: what changed in this
                                            artifact since the CALLER'S last
                                            VISIT, in the web app or through a
                                            reader link that reads as them (a
                                            visit, never a
                                            "read": agent `kb cat/get/read`
                                            opens don't count). Returns
                                            {state, mode, reason?, baseline?,
                                            last_visit_unix?, working_ts_unix?,
                                            modified?, memento?, sections?,
                                            added_lines?, removed_lines?}.
                                            state: no_visit | unchanged |
                                            changed | changed_no_delta |
                                            unavailable. Baseline = a visit's
                                            START: the caller's newest
                                            visit if finished (no open for
                                            30 min), else the visit in
                                            progress when the doc changed
                                            after it began (baseline:
                                            current_visit), else the visit
                                            before it (previous_visit). The
                                            instant resolves through the SAME
                                            nearest-prior resolver as
                                            `versions?at=` (its `memento` is
                                            identical); below the oldest kept
                                            version it is changed_no_delta/
                                            no_version naming the floor,
                                            never a diff against the oldest.
                                            reason: no_version | mode_off
                                            (changed_no_delta); transcript |
                                            error (unavailable). unchanged
                                            with modified:true = the file
                                            moved but its prose did not.
                                            sections[] = {id?, title?, level?,
                                            change: changed|added|removed,
                                            added, removed} in prose space
                                            (id = the runtime's heading DOM
                                            id, a scroll target only). Same
                                            exposure as `…/diff` headings and
                                            counts, never prose bodies. 404
                                            for an unknown kb/id; any later
                                            failure is 200 unavailable/error.
                                            Read-only: writes no history row,
                                            emits no event.
POST /api/search/words                      after a search that found nothing
                                            or almost nothing: which word is
                                            nowhere, and the question with the
                                            nearest word that is there. Body
                                            `{text, kinds?, kb?}`; see "Which
                                            word finds nothing" below.
POST /api/lookup                            what is this link, id, file name
                                            or post number, over every
                                            corpus. Body `{text}`, at most
                                            2048 characters; answers `{asked?,
                                            hits, more, not_asked, degraded}`;
                                            see "What a pasted text is" below.
GET  /api/kb/{kb}/lookup?q=<id|path|file>   resolve a 12-hex id, path, or
                                            unique filename; returns {kind:
                                            exact|unique_suffix|ambiguous|
                                            not_found, ...}. Backs `kb find`.
GET  /api/kb/{kb}/artifact/{id}[?download=1] raw artifact HTML bytes (the body
                                            `kb get --format html` fetches).
                                            `?download=1` adds a
                                            Content-Disposition: attachment
                                            header (basename filename) so a
                                            browser saves the raw source
                                            instead of rendering it.
                                            Header `x-kb-masked: 1` = outbound
                                            redaction changed these bytes for
                                            this caller; `0` = they are the
                                            document. `x-kb-forgotten: 1` =
                                            a Markdown source marked forgotten
                                            (the rendered page drops that).
GET  /api/kb/{kb}/download[?folder=<path>]  .zip of the source artifacts in
                                            <folder> (descendant-inclusive,
                                            same filter as ?folder= on /docs);
                                            omit folder for the whole kb.
                                            application/zip + Content-Disposition
                                            attachment; entries keyed by
                                            source-relative path. 404 when the
                                            folder is empty; 413 over the size /
                                            file-count cap.
GET  /api/kb/{kb}/ebook/plan?target=<t>     what the ebook of a document or a folder
                                            would hold: {plan, folio, keep, sent}.
                                            `target` is a
                                            12-hex id, a source-relative path, a
                                            folder or a unique file name, in this
                                            order; a trailing `/` always means the
                                            folder, `/` alone the whole kb. `plan`
                                            has the title, the author, the chapters
                                            and `notes` for a person to read;
                                            `folio` = a Folio is configured; `keep` =
                                            kb sends it again by itself; `sent` =
                                            when it was last sent, Unix seconds or
                                            null.
GET  /api/kb/{kb}/ebook?target=<t>          the book: application/epub+zip +
                                            Content-Disposition attachment,
                                            Cache-Control: no-store. The kb's
                                            [outbound] rules always apply, also on
                                            loopback.
GET  /api/kb/{kb}/ebook/manifest?target=<t> an `ebook.toml` to start from, as
                                            application/toml.
POST /api/kb/{kb}/ebook/send                make the book and send it to the
                                            configured Folio. A caller that hangs up
                                            does not stop it. Body: {target, kindle,
                                            kindle_days?, keep?}: `kindle_days` =
                                            with `kindle`, the book leaves the Kindle
                                            again after so many days, 1 to 365, else
                                            400; `keep` = send it again by itself
                                            when its documents change; left out, that
                                            stays as it is.
                                            Returns {status: created|updated|
                                            unchanged, title, url, kindle: null |
                                            {status: queued|already|none, device,
                                            keep_days?}, keep, notes}. `keep_days` =
                                            the days as Folio took them, absent when
                                            the book stays; `notes` = what of the
                                            lists or of the new documents was left
                                            out, and that this Folio does not know
                                            the days.
                                            Errors of the four routes: 400 when the
                                            target cannot be a book, its manifest is
                                            wrong or a file name is not unique; 404
                                            unknown target; 413 too large. Of the
                                            send: 409 without a Folio or its token;
                                            502 `urn:kb:errors:folio` when Folio
                                            cannot be reached or refuses, with its
                                            reason in `detail`.
GET  /api/ebook/plan, GET /api/ebook        the same two answers for a book from reading
                                            lists, `?list=<kb>/<list id>` (more than one
                                            are joined in this order), or of what is
                                            new, `?new=<days>d[&kb=a,b][&all=1]`: the
                                            documents first seen in the last days, today
                                            included, without what `[ebook]` new_skip and
                                            new_only leave out. `all` takes that too, but
                                            no document tagged `no-book`. Nothing new, or
                                            nothing left of it = 404
                                            `urn:kb:errors:nothing-new`; a malformed entry
                                            in the two lists = 409 without `all`.
POST /api/ebook/send                        the same send. Body: {list: ["<kb>/<id>"],
                                            kindle, kindle_days?, keep?} or {new: "7d",
                                            kb: "a,b", all?, kindle, kindle_days?,
                                            keep?}. Without `kindle_days` a book of what
                                            is new has `[ebook]` new_kindle_days; 409
                                            when that is not 1 to 365.
GET  /api/ebooks                            the books that were sent, the last one first:
                                            {books: [{key, title, url, source_label, kb,
                                            keep, last_sent, problem: null | {text,
                                            since, person}, notes}], notes, folio, lost}.
                                            `key` is the plan's `identifier` without
                                            `urn:uuid:`; `kb` is null for a book from
                                            several; `problem.person` = it waits for
                                            somebody, else kb tries again by itself.
                                            Beside `books`: `notes` = notes made in Folio
                                            come back as comments, `folio` = one is
                                            configured, `lost` = null, or a sentence when
                                            the list could not be read and was put aside.
PATCH  /api/ebooks/{key}                    {keep: bool}: keep it up to date, or no
                                            longer. Returns the book; clears `problem`,
                                            and a kept book that was refused is tried
                                            again.
DELETE /api/ebooks/{key}                    kb forgets the book; Folio keeps it. 204, or
                                            404 when kb never sent it.
                                            SSE: `ebook.sent` {key, title, status,
                                            by_itself}; `ebook.failed` {key, title,
                                            detail, person} when a kept book could not be
                                            sent again: once, not at each try.
POST   /api/kb/{kb}/share                   publish a source-relative file/folder
                                            to a static host. Body: {target, host,
                                            gate[], public, links, update,
                                            no_scrub}. Runs the engine server-side
                                            (deploy + gate); returns {name, url,
                                            host, gate, danglers, files, updated}.
                                            A file target adds only the page assets
                                            it loads (never another document, a
                                            hidden file or a file outside the
                                            corpus); a folder target leaves out
                                            hidden files and .kbblob originals. Each
                                            file left out is a warning in the
                                            daemon log.
                                            Host API tokens come from the daemon's
                                            environment. 400 on a bad host/gate
                                            combo or unconfigured host; 502 on an
                                            upstream Cloudflare/GitHub failure.
POST   /api/kb/{kb}/share/export            stage the target (scrub, relativize in-share
                                            links, render Markdown) and return a
                                            self-contained offline `.zip`. No host,
                                            registry row or tokens; `host`, `gate`,
                                            `public` and `update` are ignored.
                                            Body: {target, links, no_scrub,
                                            include_comments}.
POST   /api/kb/{kb}/share/export/page       stage ONE artifact uncompressed in
                                            its native format. Body: {target,
                                            no_scrub}. Returns the bytes (HTML:
                                            scrubbed standalone .html; Markdown:
                                            .md source without its kb-prompt
                                            template) with Content-Type +
                                            Content-Disposition attachment; the
                                            x-kb-share-danglers header lists
                                            cross-artifact links dead offline.
                                            No host/registry/tokens. 400 on a
                                            folder target; 404 if missing.
POST /api/kb/{kb}/lists/{id}/share/export   stage a READING LIST as a
                                            self-contained offline .zip: ordered
                                            entries are the export set and a
                                            generated index.html TOC (title,
                                            notes, Section-anchor #fragments) is
                                            the entry page. Same scrub/links
                                            knobs + zip shape as /share/export;
                                            tombstoned/unresolvable entries are
                                            skipped and reported via the
                                            x-kb-share-skipped header (entry
                                            ids); 400 when nothing resolves
                                            (never an empty zip).
GET    /api/kb/{kb}/shares                  list recorded shares (newest-first).
DELETE /api/kb/{kb}/shares/{name}           revoke: tear down host objects + drop
                                            the registry row. 404 if unknown.
POST /api/kb/{kb}/sources/{src}/reindex     trigger reindex
POST /api/kb/{kb}/reindex                   reindex every source in the kb.
                                            Both take optional booleans, as
                                            query params or JSON fields, off by
                                            default: re_embed (embed again
                                            instead of reusing vectors) and
                                            accept_deletes (for this run, delete
                                            the documents of missing files that
                                            the daemon keeps; see
                                            last_reconcile_held_by in the stats;
                                            409 while the folder is missing)
POST /api/kb/{kb}/sources/{src}/{pause,resume}
                                            v0.24 D6: paused is ENFORCED at the
                                            ingest gate (watcher + reconcile +
                                            reindex all stop until resume)
GET    /api/kb/{kb}/exclusions              v0.24 X3: per-file exclusions (path,
                                            note, artifact_id, present_on_disk)
POST   /api/kb/{kb}/exclusions              exclude {path, note?} — KeepUserData
                                            cascade (comments + history survive)
DELETE /api/kb/{kb}/exclusions/{path}       re-include + forced reindex; {path}
                                            is ONE percent-encoded segment (%2F).
                                            Reindexes only a path that was
                                            excluded, has an indexed extension
                                            and lies inside the corpus
GET  /api/kb/{kb}/errors                    list open errors
POST /api/kb/{kb}/errors/{err}/{dismiss,apply-fix}
GET  /api/kb/{kb}/runs[?limit=N]            v0.6 R1: recent indexing runs.
                                            One row per run id with status
                                            (running|complete), ok/err counts,
                                            duration_ms. Cap 256 per kb.
GET  /api/kb/{kb}/queries[?limit=N]         v0.6 R1: recent search queries.
     [&zero_hit=true[&min_count=N]]         One row per `query` envelope
                                            (newest first). Cap 256 per kb.
                                            GC-B3: zero_hit=true switches to
                                            the corpus-gap report — the ring's
                                            zero-hit queries grouped by
                                            normalized text (count + last_seen
                                            per group, sorted count-desc);
                                            limit then caps GROUPS (top-N by
                                            count); min_count drops groups
                                            seen fewer than N times (default 1).
GET  /api/queries/zero-hit[?min_count=N&limit=M]
                                            GC-B3: the same zero-hit report
                                            fanned out across every kb on the
                                            daemon (#28, sibling to /stats) —
                                            one {kb, groups} row per corpus in
                                            BTreeMap order. Backs `kb queries
                                            --zero-hit --scope all`.

# Reader surface (`[reader] enabled = true`, off by default) - NOT under /api
#
# A second, narrow trust boundary for a dumb reading client (an e-reader
# browser). Served ONLY when the request's Host equals `[reader] hostname`;
# on any other Host these paths are the ordinary unknown routes. The reader
# Host answers 403 on /api, /capture and /metrics; every other path on it,
# /healthz included, is the one empty 404. No header
# is read for identity (`Cookie` is read for display preferences only,
# `Origin`/`Sec-Fetch-Site` only to refuse a foreign form post). The
# credential is the token in the path.
#
# Two opt-in grants add routes. COMMENTS: the token's own grant and the corpus
# in `[reader] comment_corpora`. READING: the token's `reads_as` user listed in
# `[reader] reading_users`, and the corpus's `reading_progress`. A request whose
# grant is missing gets the same empty 404 as an unknown path.
#
# Pages (GET, HEAD), under /r/{token}:
#   /                             home: the corpora this token may read; with the
#                                 reading grant also what to go on with, new
#                                 answers and new documents, else the 20 most
#                                 recent documents
#   /search?q=...                 keyword search in every corpus of the token, 10
#                                 hits each, grouped by corpus
#   /comments                     my comments: the public threads this link takes
#                                 part in, new answers first (COMMENTS)
#   /k/{kb}/                      corpus list, `?page=N`, `?tag=T`, and (READING)
#                                 `?show=all|unread|started|read|changed`
#   /k/{kb}/search?q=...          keyword search in ONE corpus, 20 hits
#   /k/{kb}/d/{doc-id}            one page of the document (sanitised, redacted).
#                                 `?p=N` names a page, from 1. Without it the
#                                 document opens at the place of the user the link
#                                 reads as (303), else at page 1. `?h=ID` answers
#                                 303 to the page and heading a link from another
#                                 document names (page 1 when it is unknown).
#                                 `?n=changed` shows the notice after a page turn
#                                 that found a newer file
#   /k/{kb}/d/{doc-id}/contents   the headings, each with its page
#   /k/{kb}/d/{doc-id}/comments   the public comments and their forms (COMMENTS);
#                                 `?s=N` only those on section N (from 1);
#                                 `?sent=<cid>`, `?replied=<cid>` show the notice
#                                 after a comment or a reply was saved
#
# Copies for a device that also works without a network (GET, HEAD), under
# /r/{token}, as application/json with `schema` = `kb-reader-keep/1`. They
# record nothing: no visit, and nothing becomes started, seen or unchanged.
# Everything a page withholds is withheld here:
#   /keep                         {schema, docs: [{kb, id, title, rev, pages,
#                                 page, read, bytes}]}: with the reading grant
#                                 the 10 documents read last and not finished,
#                                 then 5 of "New since your last visit"; without
#                                 it the 10 newest. A document the reader does
#                                 not show is left out. `rev` changes when a
#                                 kept copy would look different: with the text,
#                                 the title, the redaction rules, the comments
#                                 counted on its pages, the page layout and the
#                                 grants of the link; not when the file is only
#                                 touched, and not with what has been read.
#                                 `page` (from 1) is where the document opens,
#                                 `bytes` about the size of all its pages
#   /k/{kb}/d/{doc-id}/keep       {schema, kb, id, title, rev, v, page, contents,
#                                 html}: `html[n]` is the page `?p=<n+1>` and
#                                 `contents` the page `.../contents` as a GET
#                                 shows them now, with links for those URLs; `v`
#                                 is the version its forms carry. More than 8 MB
#                                 is an empty 413
#
# Forms (POST, application/x-www-form-urlencoded), under /r/{token}:
#   /k/{kb}/d/{doc-id}/turn       (READING) `from` = the page that was read, `v` =
#                                 the file version its page carried. Marks that
#                                 page as read and answers 303 to the next one;
#                                 on the last page the document is finished.
#                                 Sending it twice changes nothing more. `v` of
#                                 another version: nothing is marked, 303 to the
#                                 place with `&n=changed`. `v` follows the text
#                                 of the document, not the date of its file
#   /k/{kb}/d/{doc-id}/mark       (READING) `to` = read|unread, `from` = the page
#                                 to return to; 303
#   /k/{kb}/d/{doc-id}/comment    (COMMENTS) `text` up to 4000 characters, `quote`
#                                 up to 500; `s` = section number with `v`, absent
#                                 = the whole document. 303 to
#                                 `.../comments?sent=<cid>#kbr-c-<cid>`
#   /k/{kb}/d/{doc-id}/comment/{cid}/reply
#                                 (COMMENTS) `text`, to any public comment; 303 to
#                                 `.../comments?replied=<cid>#kbr-c-<cid>`
#   /k/{kb}/d/{doc-id}/comment/{cid}/status
#                                 (COMMENTS) `to` = resolved|open; only a comment
#                                 written through this link, or by the user it
#                                 reads as where it has the READING grant; 303
#   /comments/seen                (both, in at least one corpus) every answer up
#                                 to now counts as seen; 303
#
# A form that is sent later than it was filled in: `turn`, `mark`, `comment` and
# `reply` take two more fields. A field of another shape is ignored.
#   at    unix seconds when it really happened. In the future = now; more than
#         60 days ago = as if absent. The newest real time wins: when the place
#         was moved or a mark set after `at`, a turn adds only to the furthest
#         point, and a mark is dropped. One exception: `read` still holds when
#         the document was only read on since, because reading on never un-reads.
#         Otherwise the form works as usual and is dated `at`; a comment or a
#         reply always is
#   ref   [a-z0-9]{8,40}, a name for this one action. The same `ref` of the same
#         token again gets the first answer (303) and changes nothing. The daemon
#         remembers the last 500 of a token for 60 days, also over a restart; a
#         form that was refused is not remembered. A comment on a section of a
#         document that has changed goes on the whole document instead of the 409
#
# With the reading grant, a GET of a document page records the visit (source
# `reader`), and a GET of its comments marks its answers as seen; only the forms
# move the place, the percentage or the mark. A HEAD records nothing, and
# neither do the two `keep` routes.
#
# Query parameters on every page: `fs=1..5` (text size), `am=0|1` (article view,
# document page), `at=end`; a valid one answers 303 to the clean URL with a
# `Set-Cookie: kbr_view=f<size>a<0|1>; Path=/r/; Max-Age=31536000; HttpOnly;
# SameSite=Lax` (display preference only, never part of the gate); with
# `[reader] frame_ancestors` set it ends in `HttpOnly; Secure; SameSite=None`.
# Every page also answers without its trailing slash (and
# those slash-less home/corpus URLs print the token into their relative links,
# by design, so the page can be bookmarked). Every denial (bad/expired/revoked
# token, a token granting nothing, unlisted or memory-scope corpus, unknown
# path, a missing grant, somebody else's comment, a foreign `Origin`, any other
# path on that Host including /healthz) is the same empty 404.
# The other statuses are 303 (as above, and a preference change), 429 (a
# budget; Retry-After), a bare 413 (a document too large to keep) and a bare 500
# when a corpus listing or a store fails, and, only to a
# token that holds the grant of the form, a bare empty 408 (the
# body did not arrive in time; no page) and the 409/413/422/429/500 pages of the
# comment and reply forms, which keep the typed text (413 cannot). 409 means
# one of three things: the document already has 100 open comments from reader
# links; the comment already has 30 replies from reader links; or the document
# changed while the comment on a section was written, and the form now offers the
# whole document. Comments and replies share the hourly budget
# `[reader] comments_per_hour`. /api, /capture and /metrics on that Host are 403. Responses carry `Cache-Control: private, no-store`, a strict CSP,
# `Referrer-Policy: no-referrer` and `X-Robots-Tag: noindex`. No page can frame them
# (`frame-ancestors 'none'`, `X-Frame-Options: DENY`) unless `[reader] frame_ancestors`
# is set: every response of the reader itself (not the 403s above) then names the
# listed origins in `frame-ancestors` and carries no `X-Frame-Options`, so only those
# origins can frame it in a browser that reads `frame-ancestors`, and any page can in
# an older one. See configuration.md.

# v0.6+ H — per-user activity log (history)
GET  /api/kb/{kb}/history[?limit=N&before=UNIX&kind=open|search|comment|all]
                                            newest-first activity log: artifact
                                            opens (with scroll position),
                                            search queries (5s dedup), and
                                            comments authored. open + comment
                                            rows enriched with the artifact
                                            title via lance. An open row's
                                            `source` is web, reader (a visit
                                            through a reader link; its scroll
                                            fields count words, not pixels) or
                                            cli. The CALLER'S own open rows
                                            carry `read_pct` and `read_state`:
                                            how far they got in the document
                                            over all visits, as every list
                                            shows it.
POST /api/kb/{kb}/history/open              register an artifact-view visit.
                                            body: {artifact_id}; returns
                                            {visit_id, scroll_y, reading?,
                                            place?}. 30-min gap
                                            rule: re-opening within the window
                                            bumps the same row + returns its
                                            scroll for the runtime to resume.
                                            A web open (source omitted or
                                            "web") only ever resumes a web
                                            row: it never folds into a "cli"
                                            visit (`kb cat/get/read`), so the
                                            browser visit stays its own row.
                                            A "cli" open still resumes the
                                            newest row of any source, but does
                                            not extend a person's visit. A mark
                                            as unread, or a move of the place on
                                            the reader surface, ends the web
                                            visit begun before it: the next open
                                            is a new visit at offset 0 and says
                                            place_moved=true (omitted when
                                            false).
                                            place = {section_id?, pct, max_pct,
                                            mark?, state}: where the caller is
                                            in this document, from any earlier
                                            visit in the web app or on the
                                            reader. section_id is the live
                                            heading id; pct is the place and
                                            max_pct the furthest point, both by
                                            words. Absent when nothing is known
                                            yet or the kb has
                                            reading_progress=false.
POST /api/kb/{kb}/history/scroll            UPDATE scroll on an open visit.
                                            body: {visit_id, scroll_y,
                                            scroll_max}; 204 No Content, or
                                            404 if the visit is unknown / not
                                            an open row.
POST /api/kb/{kb}/history/search            record a search query (dedup'd
                                            5s server-side). body: {query};
                                            returns {id}.
# RP — reading-progress (per-section dwell, read vs skim, stop-point)
POST /api/kb/{kb}/history/reading           per-section reading beacon. body:
                                            {visit_id, artifact_id, sections[],
                                            active_ms, last_section,
                                            reached_end?} (cumulative
                                            per visit; server max-merges). 204;
                                            404 stale visit; no-op 204 when the
                                            kb has reading_progress=false. No SSE.
                                            reached_end=true: the end of the
                                            document has been in view, so the
                                            furthest point is 100%. The beacon
                                            also moves the caller's place, which
                                            a reader link that reads as them
                                            shares.
                                            (history/open also echoes the prior
                                            reading state for seed-on-open.)
PUT  /api/kb/{kb}/artifacts/{id}/mark       mark a document read or unread by hand,
                                            for the caller. body: {mark: "read" |
                                            "unread" | null}; the key is
                                            required, null clears the mark.
                                            Returns the place (as history/open).
                                            read shows 100%; unread shows 0% and
                                            takes the place to the start, and
                                            clearing it brings the earlier place
                                            back. The mark comes before
                                            everything else the lists derive the
                                            state from. 404 unknown artifact;
                                            400 when the kb has
                                            reading_progress=false. Emits
                                            history.recorded without an id.
GET  /api/kb/{kb}/artifacts/{id}/reading[?lite=true]
                                            reading summary merged across visits:
                                            completion % (furthest point by
                                            words), state, mark (when set by
                                            hand), words-weighted read %, active time,
                                            stop-point, and per-section
                                            read/skim/unseen + interest ranking.
                                            ?lite omits the per-section breakdown. 404
                                            when no doc has the id and nothing was
                                            recorded under it.
GET  /api/search?q=…&mode=hybrid|keyword|semantic[&kb=NAME]
                                            [&scope=one|all][&limit=N][&detail=full]
                                            [&deadline_ms=N][&holds=…][&except=…]
                                            [&project=NAME][&since_unix=T][&until_unix=T]
                                            limit defaults to 20 and is capped at 200.
                                            holds and except choose the corpora of a
                                            scope=all search before anything is asked:
                                            holds (csv of documents|files|memory|
                                            sessions, another word is 400) keeps those
                                            of these kinds (`kind` on GET /api/kbs),
                                            except (csv of names) leaves some out. What
                                            is left out is not in degraded[].
                                            The files corpus answers a scope=all search only
                                            when it is asked for, by its kind (holds=files) or
                                            its name (kb=), or when `[terminal.files] federated`
                                            is on.
                                            holds=memory shows the memories that hold now: a
                                            forgotten one is left out unless status= asks for
                                            it, and one that a newer memory replaces carries
                                            replaced_by {kb, id, title, source_relative,
                                            forgotten?} and stands last, unless sort= names an
                                            order. It names the newest memory of the chain that
                                            was not forgotten, from any memory corpus;
                                            forgotten: true says that all of them were. A memory
                                            corpus whose rows could not be read for this is in
                                            degraded[] as `search.replaced`: its hits are there,
                                            but what it replaces is not known. A search without
                                            holds=memory still finds forgotten memories and
                                            marks nothing.
                                            A memory the owner set aside is found like
                                            any other, in its place, and carries
                                            `set_aside: true`: one he called wrong
                                            always, one that is "not here" only when
                                            `project` names that project.
                                            `search.verdicts` in degraded[]: a corpus
                                            whose verdicts could not be read.
                                            Every scope=all hit carries kb and kind
                                            (documents|files|memory|sessions).
                                            project keeps what is of a project, by its id
                                            or by the label a list shows; see "One search,
                                            three questions". since_unix (included) and
                                            until_unix (not included) keep what since_field
                                            puts between them: modified (the default) is the
                                            last change, created the day it was made. They
                                            work with scope=one and without q too. With one
                                            of the three the answer has narrowed {projects?,
                                            corpora?, since_unix?, until_unix?, cut}: what
                                            was applied. A daemon that does not know them
                                            says nothing there, so a client can tell.
                                            projects are the {project, label} that have the
                                            name, corpora those of the asked corpora that have
                                            something of them, cut says that more rows of a
                                            corpus have the words than the 400 looked through.
                                            deadline_ms is an optional federated budget
                                            in ms: an arm that misses it is dropped and
                                            named in degraded[] (error_class: timeout);
                                            scope=one is not bounded by it. The query
                                            embed (one per embedding model) may use half
                                            of what is left of it, at most 2.5 s; after
                                            that the corpora answer from keywords and
                                            degraded[] names `search.vector` (timeout).
                                            A corpus whose model was changed and whose
                                            vectors are not made again yet (more than
                                            one document in twenty) answers from
                                            keywords too: `search.vector` (reembed).
                                            The same holds for deadline_ms on
                                            /api/memory/recall, /api/context and
                                            /api/sessions/recollect.
                                            Q-track filters (all optional, csv where
                                            multi): category, folder, tags, exclude_tags,
                                            status, severity, caps, since=day|week|month|year
                                            (&since_field=created|modified), session, list,
                                            read=unread|in_progress|read,
                                            read_from/read_to=UNIX (W1.C: keep only
                                            artifacts with a history open row in the
                                            window — per-corpus in scope=all). Sort:
                                            sort=relevance(default)|opened|modified|created|
                                            indexed|title|words|progress (&dir=asc|desc).
                                            Empty q + any filter/sort = browse listing.
                                            Hits carry snippet, the passage that holds
                                            the most different words of q, rare ones
                                            first; section {id, heading}, the heading
                                            above that passage, whose id opens the page
                                            there (`?sec=` of the reader); and
                                            by_meaning: true when no word of q is in the
                                            title or the text. Each is absent when there
                                            is nothing to say: no snippet when only the
                                            title or a list of contents has the words,
                                            no section for the text under the title and
                                            for what is not HTML (Markdown gets its
                                            heading ids when it is rendered). Common
                                            Italian and English words do not count, and
                                            accents never matter. Passages come after
                                            the ranking and change nothing in it. A
                                            corpus where they could not be made is in
                                            degraded[] as `search.place`: its hits are
                                            there. They may take one second more than
                                            deadline_ms, and five seconds at most without
                                            one. A conversation is never by_meaning: only
                                            its digest is looked at. Also bm25_rank/vec_rank:
                                            the places (from 0) in the list of the hits by words
                                            and in that of the hits by meaning, which score was
                                            made of. ONERANK: all corpora are ranked as one, so
                                            with scope=all these are places in the lists of all
                                            corpora, after the filters (corpora on another model
                                            have a list by meaning of their own). A search of
                                            four words or more counts meaning three times as
                                            much as words; a shorter one, or one that names
                                            an identifier (retry_limit, ERR42), both the same. A corpus
                                            without vectors counts its words for both; without
                                            any vectors the order is that of mode=keyword.
                                            Hit.score is meaningful only within one response,
                                            not across requests or with a scope=one score.
                                            [server] search_ranking = "per-corpus" brings back
                                            the order before: each corpus its own list, put
                                            together by place.
GET  /api/stats                             cross-kb summary
GET  /api/kb/{kb}/stats                     per-kb stats
GET  /api/kb/{kb}/slo                       CT-F5 corpus-health SLOs: five
                                            indicators over EXISTING tables
                                            (code-ref path shape, orphan
                                            kb_session docs, recall-ledger
                                            parse-failure rate, capture
                                            freshness, recall coverage), each with value +
                                            optional [kb.*.slo] target +
                                            ok|warn|unknown. SURFACED, NEVER
                                            ENFORCED — nothing changes
                                            behaviour on a miss. A null value
                                            means not measurable, never 0.
POST /api/kb/{kb}/slo/snapshot              append one reading to the per-kb
                                            append-only slo_snapshots log
                                            (one row per indicator, sharing
                                            taken_at_unix); echoes the report
                                            it stored. Every run lands — no
                                            skip-if-unchanged, a flat line is
                                            itself the signal. The daemon
                                            never snapshots on its own.
GET  /api/kb/{kb}/slo/snapshots             newest-first page over that log
                                            (&limit=N, clamped 1..=1000)
GET  /api/metrics                           request + pipeline timing snapshot.
                                            Coarse per-route latency histograms
                                            (count + p50/p95/p99 + raw buckets)
                                            always present, plus embedder health
                                            (embedder_degraded +
                                            embedder_respawn_count, v0.24 T1,
                                            1 Hz-ticker-refreshed); the detailed
                                            block (per-search-stage, per-kb,
                                            ingest pipeline, `slowest_routes`)
                                            is non-null only when [server]
                                            metrics = true. `slowest_routes`:
                                            the 40 routes with the most total
                                            time since boot, each named by
                                            method and registered route
                                            (`GET /api/kb/{kb}/docs`, never a
                                            real path) with count, total_ms,
                                            max_ms, p50/p95/p99 and buckets.
                                            Storage kind `maintenance` = index
                                            updates and compaction, which run
                                            beside the queue. `?memory=1` adds
                                            `memory`: resident_bytes,
                                            anonymous_bytes, in_use_bytes,
                                            kept_free_bytes (freed by kb and
                                            kept by the allocator); absent when
                                            not asked for or not Linux with
                                            glibc.
                                            curl-able companion to the
                                            metrics.tick SSE.
GET  /api/metrics/usage                     which routes are called, kept across
                                            restarts (kb-usage/1). `?days=N`, 1 to
                                            400, default 30, UTC, today
                                            included. `daemon`, `enabled`,
                                            `from`, `to`, `counted_since` (the
                                            oldest day there is a count for),
                                            `routes` (`route` as registered,
                                            `calls`, `callers`, `days`; most
                                            called first) and `unused` (routes
                                            of this build without a request).
                                            A request counts whatever the
                                            answer, except 401. It is a request,
                                            not a person: the web app also asks
                                            by itself, and `cli` includes hooks
                                            that run `kb`. `unknown` = neither
                                            the kb command nor a browser. `pages`
                                            says which pages of the web app were
                                            opened, most opened first: `page`,
                                            `opens`, `devices` {`phone`,
                                            `computer`}, `days`. A page is never
                                            among `routes` or `unused`. Off with
                                            [server] usage_counts = false.
                                            Never sent anywhere.
POST /api/metrics/page                      the web app says that it opened a
                                            page: `{"page": word, "device":
                                            "phone"|"computer"}`, 204. `page` is
                                            one of front, library, document,
                                            search, memory, worklog, session,
                                            day, slates, slate, terminals,
                                            terminal, lists, list, notes, inbox,
                                            dispatch, guests, settings, other.
                                            `front` is `/` with no corpus in the
                                            address (the Library on its default
                                            corpus), `library` is `/?kb=`.
                                            Any other word or field, or a body
                                            over 256 bytes, is 400 and counts
                                            nothing. Kept: the page word, the
                                            device word and the UTC day. Not
                                            kept: the address, a query, an id, a
                                            title, a corpus, a person. The app
                                            sends one for a page that stayed for
                                            a second in a visible tab (a reload
                                            is one opening; a changed filter or
                                            search is none), and nothing in safe
                                            mode or under an automated browser.
                                            Same auth and Origin rule as other
                                            writes, 60 a minute for a caller not
                                            on this machine. With usage_counts
                                            off: 204 and nothing kept.
GET  /metrics                               the same snapshot as Prometheus text
                                            0.0.4 (top-level, same auth). Also
                                            carries BPH-B2's
                                            `kb_client_errors_total{kind}`: a
                                            counter of ACCEPTED browser error
                                            reports since boot, one series per
                                            kind in the closed set root|
                                            boundary|window|unhandledrejection|
                                            boot (zeros included; a refused
                                            post never counts; memory-only, so
                                            it resets on restart). Prometheus
                                            only; the JSON snapshot is unchanged.
GET  /api/settings                          ui prefs (theme/accent/density/
                                            theme_family)
PATCH /api/settings                         update ui prefs. OL S1: body may
                                            carry `theme_family` (alias
                                            `themeFamily`), the kbc-theme/1
                                            palette family id, validated as
                                            `[a-z0-9-]{1,40}` — a malformed id
                                            is ignored, never a 400. The
                                            sibling kb-code daemon reads it
                                            back via its `GET /api/kb/ui`
                                            relay (below).

kb-code daemon routes that relay FROM kb (served by `kb-code-server`, not by
this daemon; ordinary bearer reads, never CORS'd; docs/kb-code.md "Sibling
lanes"):

GET  /api/kb/search?q=&limit=              OL S1: kb's `GET /api/search`
                                            (scope=all, keyword) reshaped to
                                            `{hits:[{kb,id,title,url,snippet}],
                                            kb_public_url}`; `url` is the
                                            artifact permalink on kb's PUBLIC
                                            url. q shorter than 2 chars never
                                            reaches kb; limit clamps to 20.
                                            Always 200: an unreachable /
                                            disabled kb answers `{hits:[],
                                            unavailable:"kb unreachable" |
                                            "kb search timed out" |
                                            "kb disabled"}`, a kb-sibling/1
                                            mismatch `unavailable:
                                            "kb_sibling_mismatch"`.
GET  /api/kb/blocked                       OL IDEA1: kb's
                                            `GET /api/sessions/live-status?
                                            blocked=1` reduced to `{sessions:
                                            [{session_id, harness, project?,
                                            blocked_tool?, since_unix}],
                                            kb_public_url, total, truncated}`
                                            (oldest block first, 20 rows max).
                                            No cwd, title, last line, reason,
                                            model or host. `kb_public_url` is
                                            empty unless `[kb_daemon]
                                            public_url` is set. Always 200:
                                            `unavailable:"kb disabled" |
                                            "kb unreachable" |
                                            "kb_sibling_mismatch"`.
GET  /api/kb/presence[?repo=NAME]          OL PRES2: kb's `GET /api/sessions/
                                            live-touches` mapped onto the
                                            configured repos, as
                                            `kbc-presence/1` `{available,
                                            caption?, now_unix, files:[{repo,
                                            worktree?, path, session_id,
                                            harness, state, age_secs}]}`,
                                            newest first, one row per
                                            (repo, worktree, path, session),
                                            200 rows max. A row with
                                            `worktree` is an edit in a linked
                                            worktree, NOT in the main
                                            checkout's file. Always 200: a
                                            failure gives `available:false`
                                            plus a caption ("kb disabled",
                                            "kb_sibling_mismatch", "kb timed
                                            out", "kb unreachable", "kb too
                                            old for presence", "unknown
                                            repo"); unmapped / ambiguous
                                            projects are counted in the
                                            caption ("N edits outside
                                            configured repos", "N edits in
                                            ambiguous projects").
GET  /api/pulls?prs=owner/name/7,…         kbc-pulls/1: how named pull requests
                                            stand. `pulls`: {repo, number,
                                            code_repo, title, state (`open`,
                                            `merged`, `closed`), draft, updated_at,
                                            checks?: {passed, failed, running,
                                            failed_names}} (skipped checks count as
                                            passed; the first 3 names). `unread`:
                                            {repo, number, reason} for one that
                                            cannot be read (no configured repo, no
                                            credential, the forge's error), which
                                            fails nothing else. 60 at most. An
                                            answer is kept in memory: 30 s while
                                            checks run, 60 s else, an hour once
                                            merged or closed. A malformed list is a
                                            400 that does not repeat it. On the
                                            doc-lens CORS set: kb's terminals page
                                            asks for it.
GET  /api/session-card?sid=                kbc-session-card/1: one read
                                            answering "what did this session do
                                            on the code side", as four lanes:
                                            commits (repo name, sha, join-ladder
                                            confidence and via, attributed_here;
                                            20 rows max, total + truncated),
                                            reviews (id, repo name, title, state,
                                            verdict; 20 max), findings
                                            (per-severity authored counts),
                                            presence (file count + newest edit
                                            age). With `/api/pulls` the one kb-code
                                            route on the credentialed doc-lens
                                            CORS set beside the doc lens (kb's SPA
                                            fetches it cross-origin;
                                            kb itself never calls kb-code).
                                            Each lane `{available, caption?,
                                            ...}`: a failing lane never fails
                                            the request (`store error`, else
                                            the shared `kb ...` captions).
                                            A missing/malformed `sid` (plain
                                            token, at most 128 bytes) or an
                                            unknown `repo` is a 400 (never
                                            echoes the rejected `sid`); any
                                            well-formed `sid` is a 200, even
                                            with empty lanes. `?repo=NAME`
                                            scopes commits and reviews
                                            (including the doc-authored half);
                                            findings and presence are
                                            session-scoped only and ignore
                                            the filter. No paths, no
                                            file contents, no text.
GET  /api/kb/ui                            OL S1: kb's `theme_family` +
                                            `theme` from `GET /api/settings`
                                            (malformed values -> null), same
                                            always-200 `unavailable` caption.
                                            Read-only: kb-code never writes a
                                            preference back to kb.
GET  /api/config                            running kb.toml as JSON + its
                                            source path + share-token env
                                            presence (names only) + the
                                            embedding-model registry. A caller
                                            that may not change locked keys
                                            (see PUT) reads `(hidden by kb)`
                                            in place of `webhooks.url`,
                                            `backup.remote_cmd`,
                                            `backup.remote_dest` and each
                                            `kb.*.outbound` redaction pattern
PUT  /api/config                            validate + write the whole config
                                            back to its source file (comments
                                            preserved), then restart the daemon
                                            in-process to apply; rolls back to
                                            last-good if the new config won't
                                            boot, and puts the previous file back
                                            on disk. A changed [daemon] name or an
                                            unbindable addr is rejected (400).
                                            Only the open keys listed in
                                            docs/configuration.md "Who may change
                                            a key over HTTP" may be changed by
                                            every caller. A body that differs from
                                            what GET shows this caller in any
                                            other key is accepted only from a
                                            caller the terminal tier admits by
                                            identity (the live `[terminal]
                                            refuse_token_callers` rule: no bearer
                                            or registry-token caller by default;
                                            no Origin or intent header is asked
                                            for). Any other caller gets 403 with
                                            the first such key in `detail`:
                                            `urn:kb:errors:terminal-config-locked`
                                            for a `[terminal]` key,
                                            `urn:kb:errors:config-locked` for any
                                            other, before anything is validated,
                                            written or restarted. A changed
                                            `backup.remote_cmd` is 403
                                            `urn:kb:errors:config-locked` for
                                            every caller: edit the file. Hidden
                                            values sent back as `(hidden by kb)`
                                            keep their real value; from a caller
                                            that is shown the real values that
                                            text is a 400
GET  /api/log-level                         L2: current FILE-layer log filter
                                            {filter, installed, env}; filter
                                            is null when the daemon process
                                            never initialised file logging
PUT  /api/log-level                         L2: {"filter": "debug"} flips the
                                            ndjson file layer's EnvFilter
                                            LIVE (no restart; stderr/RUST_LOG
                                            untouched). 400 bad directives;
                                            409 when file logging is off
POST /api/kb/{kb}/atlas/recompute           v0.3: real PCA + k-means; returns
                                            202 + run; tail SSE for
                                            atlas.recompute.complete payload
                                            {points, clusters, duration_ms}
POST /api/kb/{kb}/atlas/recluster[?k=N]     Q5: re-runs only k-means on
                                            existing atlas coords (no UMAP).
                                            Same 202 + run shape; emits
                                            atlas.recluster.{start,complete}.
GET  /api/kb/{kb}/atlas/labels              W1.B: deterministic c-TF-IDF cluster
                                            labels (top-5 terms/cluster with the
                                            tf/ft/score decomposition + avg_tokens),
                                            recomputed whole-kb on every atlas
                                            recompute/recluster (V0027 table);
                                            empty clusters list before the first
                                            recompute. CLI: kb atlas labels.
GET  /api/kb/{kb}/atlas/similar/{id}[?limit=N]
                                            W2.3a: true cosine neighbors from the
                                            ORIGINAL embedding space (in-route
                                            cosine over real vectors, self-hit
                                            dropped; honest no-embedding shape, and
                                            reason `re-embedding` while the vectors
                                            are from an earlier model;
                                            404 for an id no doc has;
                                            atlas coords per neighbor back the
                                            SPA's 2-D-vs-high-D honesty badge).
                                            CLI: kb similar <id>.
GET  /api/kb/{kb}/atlas/points               M-a: the FULL-corpus atlas point
                                            set (id/coords/cluster/title) in
                                            ONE memoised scan — fixes the
                                            gallery's paged ?projection=atlas
                                            silently truncating the map past
                                            its 200-doc default limit. MI-W4.5:
                                            each point additionally carries
                                            salience/decay_bucket/pinned/
                                            forgotten/supersedes ONLY when the
                                            kb is memory-scoped ([kb.*]
                                            memory_scope set) — byte-unchanged
                                            for an ordinary corpus. Backs the
                                            SPA atlas's salience/decay color
                                            modes + supersede-chain edges.
                                            CLI: kb atlas points.
GET  /api/kb/{kb}/atlas/history             W3 T-b: the corpus time-lapse
                                            frame list (V0028), newest first
                                            — id/when/points/clusters/layout/
                                            provenance, no points. Frames
                                            start EMPTY (kb retains no past
                                            layout/embedding, so history is
                                            unwatchable until recomputes
                                            accumulate going forward); an
                                            empty frames:[] is 200, never
                                            404. Emits atlas.snapshot.recorded
                                            {kb, id, points} when a recompute/
                                            recluster actually appends a new
                                            frame (a dedup no-op emits
                                            nothing). CLI: kb atlas history.
GET  /api/kb/{kb}/atlas/history/{id}[?align_to=N]
                                            W3 T-b: one frame's points,
                                            Procrustes-aligned SERVER-SIDE
                                            (kb_core::procrustes — closed-form,
                                            no atan2/sin/cos, bit-identical
                                            across libcs) against align_to
                                            (default: newest frame) — the CLI
                                            and SPA time-lapse then agree on
                                            the SAME aligned coordinates byte
                                            for byte. Response carries the
                                            fitted transform + the residual
                                            over the id-joined overlap; the
                                            residual is EXPECTED to stay
                                            nonzero even for identical
                                            geometry (atlas coords are x/y
                                            min-max-normalised per axis
                                            INDEPENDENTLY, an anisotropic
                                            stretch no similarity transform
                                            can fully undo — this is not a
                                            bug). 404 when {id} or align_to
                                            doesn't name a stored frame. CLI:
                                            kb atlas show <id> [--align-to N].
POST /api/kb/{kb}/atlas/history/backfill[?frames=N]
                                            W3 T-d: seed the time-lapse with
                                            RECONSTRUCTED frames — for each of
                                            N evenly-spaced mtime_unix cut
                                            points (N<=12, default 8; 400
                                            outside that range), lay TODAY's
                                            embeddings out over the docs that
                                            existed then and store the result
                                            with provenance='reconstructed'.
                                            NOT history: nothing retains a
                                            past layout or embedding, so this
                                            answers "where would these docs
                                            have sat, had I run the atlas
                                            then, knowing what I know now" —
                                            every surface prints the word.
                                            Time axis is mtime_unix, never
                                            indexed_at_unix (one kb reindex
                                            stamps the whole corpus with
                                            today). Same deterministic layout
                                            kernel as recompute, same insert
                                            path (coord_hash dedup +
                                            prune-to-24); re-running is
                                            idempotent (skip on coord_hash).
                                            202 + the PLAN (cut points + doc
                                            counts) computed synchronously,
                                            then the work is spawned: shares
                                            recompute's single-flight slot and
                                            rate-limit bucket. Emits atlas.
                                            backfill.{start,complete} +
                                            atlas.snapshot.recorded per frame
                                            written. Never touches the live
                                            lance atlas columns or labels.
                                            CLI: kb atlas backfill [--frames N].
POST /api/kb/{kb}/atlas/history/prune?keep=N
                                            W3 T-b: explicit operator
                                            retention — drop all but the
                                            newest N frames (points cascade).
                                            The insert path already
                                            self-prunes to
                                            DEFAULT_ATLAS_FRAMES_KEEP=24 on
                                            every recompute/recluster; this
                                            is for tightening the bound on
                                            demand. keep= is required (400
                                            without it); response is honest
                                            about how many it actually
                                            removed, never N itself. CLI:
                                            kb atlas prune --keep N.
GET  /api/kb/{kb}/atlas/field                W3 F-b: the dual-field atlas's
PUT  /api/kb/{kb}/atlas/field                operator half — a JSON Canvas
                                            sidecar (<src>/atlas/operator.
                                            canvas — ONE per kb, index-inert,
                                            store-what-parses, 256 KiB cap,
                                            stored verbatim) the operator
                                            hand-positions islands/artifacts
                                            into, overlaid on the machine
                                            layout above. No membership: a
                                            node exists only because a hand
                                            placed it (not a list — see the
                                            route module doc); atlas.field.
                                            updated SSE on PUT. CLI: kb atlas
                                            field / kb atlas field set.
GET  /api/kb/{kb}/atlas/field/disagreement  W3 F-b: machine-vs-operator
                                            displacement — Procrustes-aligned
                                            server-side (same fit atlas/
                                            history/{id} uses), sorted
                                            largest-disagreement-first, ids
                                            present on only one side dropped
                                            (never invented). CLI: kb atlas
                                            field diff.
GET  /api/kb/{kb}/echoes[?limit=N]          W2.2: on-this-day pull surface —
                                            created/read/worked-on this UTC day
                                            at 6mo/1-3y anniversaries (29-Feb +
                                            short-month days skip, never clamp;
                                            sessions newest-capture collapsed).
GET  /api/kb/{kb}/history/calendar[?from=&to=]
                                            W2.10: per-UTC-day open/search/
                                            comment counts (bounded GROUP BY,
                                            ~400-day span cap) behind the
                                            history view's density grid.
GET  /api/kb/{kb}/timeline[?from=&to=]      C-a: four synchronized, UTC-day-
                                            bucketed lanes (created/read/
                                            session/comment) sharing one axis,
                                            each with a capped resolved
                                            artifact-id set for gallery pivot
                                            (?ids=). CLI: kb timeline.
GET  /api/kb/{kb}/daycard[?day=&since=       Unit 2: the e-ink desk radiator —
     &format=]                               a deterministic, per-(kb, UTC day)
                                            "day at a glance" view built ONLY
                                            from existing primitives (top
                                            resurface items, today's
                                            open/search/comment counts, a
                                            couple of recent/never-opened
                                            docs). Content-negotiated: no
                                            Accept: application/json header
                                            and no ?format= => a
                                            self-contained HTML+inline-SVG
                                            document (one URL, no JS, no
                                            external assets — an e-ink panel's
                                            whole diet); Accept: application/
                                            json or ?format=json => the same
                                            data as JSON (SPA's /ambient, `kb
                                            daycard`). day defaults to today
                                            (UTC). No daemon bitmap pipeline —
                                            the daemon emits markup only; pull-
                                            only (no push, no streaks/goals/
                                            completion %, no badges). CLI: kb
                                            daycard. CT-E1 — ?since=<unix|
                                            YYYY-MM-DD> ("what happened while
                                            I was away") replaces the day view
                                            with a since..now window,
                                            mutually exclusive with day=
                                            (400 on both): sessions captured
                                            in-window, memory-note docs by
                                            created time, every other
                                            artifact by mtime, and comments
                                            raised in-window + how many of
                                            those are still open. `to_unix` is
                                            wall-clock "now", NOT reproducible
                                            like day mode. Every lane is
                                            capped + honestly flagged
                                            `_truncated`. CLI: kb daycard
                                            --since <unix|YYYY-MM-DD>.
GET  /api/kb/{kb}/boards/{list_id}/canvas   W2.4: a reading list's JSON Canvas
PUT  /api/kb/{kb}/boards/{list_id}/canvas   geometry sidecar (<src>/boards/
                                            <list_id>.canvas — index-inert,
                                            corpus-versioned, stored verbatim
                                            after a store-what-parses gate,
                                            256 KiB cap; board.updated SSE).
                                            CLI: kb board / kb board set.
GET  /api/kb/{kb}/artifacts/{id}/prompt     W2.11: the stored kb-prompt column,
                                            behind the EXACT artifact-bytes
                                            scrub gate — strip_kb_prompt +
                                            non-loopback => {prompt:null,
                                            stripped:true}; redactions applied;
                                            loopback verbatim. CLI: kb prompt.
POST /api/kb/{kb}/review/{id}/verdict       W2.15a: three-state review verdict
DEL  /api/kb/{kb}/review/{id}/verdict       (comment|approve|request_changes,
                                            note?) in the kb-comments/1 sidecar
                                            under review_lock; kb-tags mirror
                                            status-approved/-changes-requested.
                                            CLI: kb comments verdict.
POST /api/kb/{kb}/proposals                 W2.15b: the tribal-knowledge
GET  /api/proposals[?kb=]                   proposal inbox — agent-authored
POST /api/kb/{kb}/proposals/{id}/approve    kb-proposal/1 candidates in a
POST /api/kb/{kb}/proposals/{id}/reject     per-kb .proposals/ queue; approve
                                            fires the existing memory ingest
                                            with session provenance; the human
                                            gate is the point. CLI: kb propose,
                                            kb proposals. The submit body may
                                            carry `memory_created_at` (unix
                                            secs, > 0): the approved memory's
                                            `kb-created` (imported facts).
                                            Approving into a paused corpus
                                            answers `paused: true` (omitted
                                            when false).
GET  /api/anchors/stale                     Q1: fleet-wide cold load for the
                                            SPA stale-anchors dashboard.
                                            Reads each kb's persisted
                                            .anchors-stale.json sidecar.

# v0.14 — sessions (track S)
GET  /api/sessions[?cursor=<unix>&limit=N   Cross-kb list of captured Claude
     &folder=&q=&project=&substance=         Code transcripts (memory-session
     &harness=&undistilled=1&since=          artifacts), newest-first. Cursor
     &collapse=logical&tree=collapsed|flat]
                                            paginated; default limit 50, cap
                                            1000. `q=` looks in the title, the
                                            first prompt, the folder and the
                                            name a person gave (`given_name`,
                                            absent without one). Response carries
                                            `next_cursor` (omitted at EOL).
                                            `folder=` (a full cwd path) is
                                            LEGACY — the SPA no longer emits
                                            it (`web/src/lib/sessionsUrl.ts`
                                            is the sole builder). W3.A —
                                            `project=` is the `project` of a row:
                                            a `[projects.*]` registry id, a
                                            repository's slug, or the key of a
                                            folder without one. It finds exactly
                                            the sessions that
                                            `/api/sessions/projects` counts under
                                            that id. A raw `project_key` keeps
                                            finding its one folder. Filtered in
                                            SQL WHERE (keyset-cursor-safe).
                                            `substance=` (W3.C/S1) is a csv
                                            over `trivial|routine|
                                            substantive`; absent/empty =
                                            no filter (every session shown,
                                            including un-backfilled `NULL`
                                            rows, which always count as
                                            substantive). `harness=` (W5/I)
                                            is a csv over the closed set
                                            `claude|codex|opencode|grok|omp`
                                            (`kb_core::sessions::HARNESSES`),
                                            closed-set validated (an unknown
                                            token is a 400, OK1); absent/empty
                                            = no filter. v0.44 F10 —
                                            `undistilled=1` (`1|true|yes`) is
                                            the distill-debt queue: newest
                                            capture, `commit_count > 0`,
                                            `memory_count = 0`, substance not
                                            `trivial` (NULL passes); an
                                            explicit `substance=` is
                                            intersected with that, never
                                            overridden. Derived per request,
                                            nothing stored; the walk fills a
                                            page from successive keyset pages
                                            and `next_cursor` is the last row
                                            returned (or, if the round budget
                                            ran out, the last row scanned) so
                                            no row is skipped or repeated.
                                            `since=<unix>` stops the walk at
                                            the first session that started
                                            earlier. CLI: `kb sessions list`/
                                            `kb sessions search <q>`
                                            (`--folder`/`--project`/
                                            `--substance`/`--harness`/
                                            `--limit`/`--undistilled`/
                                            `--since`/`--collapse`).
                                            v0.46 SEG-A — a harness session
                                            whose translation outgrew the
                                            segment target is captured as an
                                            ordered CHAIN of ordinary
                                            sessions (part 1 under the bare
                                            raw id, part k>=2 under
                                            `<raw>-pNN`); each part is its own
                                            row, listed once, carrying the
                                            additive `segment_of` (the raw
                                            id; absent on part 1),
                                            `segment_idx` (1-based; derived 1
                                            on part 1) and `segment_count`
                                            (derived at read time). All three
                                            are ABSENT for an ordinary
                                            session, so an unsegmented corpus
                                            serialises byte-identically.
                                            Every row (and the detail route,
                                            which flattens it) carries `resume`:
                                            the copy-only command for its
                                            harness from the same table as
                                            `live-status` and `kb sessions
                                            resume`. A segment part uses its
                                            raw id. A3 — a row with a
                                            `root_session_id` targets the
                                            ROOT's id (omp resumes only
                                            top-level sessions), never its
                                            own. When none is known it is an
                                            honest not-resumable sentence.
                                            `group=<id>` (`GET /api/groups`)
                                            lists only the sessions of that
                                            named group of terminals, open or
                                            closed: a part through its
                                            `segment_of`, a subagent through
                                            its root (listed with
                                            `tree=flat`), one row per logical
                                            session (`collapse=logical` is
                                            implied), in the order of the whole
                                            list. It composes with the other
                                            filters. An id that names no group
                                            is 404 `group-not-found`, never an
                                            empty list; an unreadable groups
                                            file is 500.
                                            `tree=` (A3) is closed:
                                            absent/empty/`collapsed` (the
                                            default) hides subagent children
                                            (`root_session_id IS NULL` in SQL
                                            before LIMIT, so the keyset
                                            cursor stays coherent; NULL-root
                                            rows stay visible), `flat` shows
                                            every row; any other value is a
                                            400. (An empty `tree=` value is an
                                            explicit alias for `collapsed`,
                                            not a 400.) Every row carries
                                            `child_count`: how many children
                                            it has by the card predicate
                                            (a root counts its whole flood,
                                            any depth; a non-root counts its
                                            direct children) — the same
                                            number the card's children lane
                                            reports. Surfaced, never scored.
                                            `collapse=logical` (opt-in; the
                                            default and `none` show every part
                                            so nothing is hidden silently;
                                            any other value is a 400) keeps
                                            only the LAST part of each chain.
                                            OL IDEA3 — every row carries an
                                            additive `evidence` object: the
                                            session evidence card, DERIVED at
                                            read time from the persisted
                                            `sessions.evidence_json` (V0046).
                                            `verdict` is one of `verified`
                                            (a check passed after the last
                                            edit) · `failing` · `unconfirmed`
                                            (checks ran after the last edit
                                            but none ended decisively) ·
                                            `stale` (the last check ran
                                            before the last edit) ·
                                            `unchecked` (edited, no check at
                                            all) · `no_edits` · `not_extracted`
                                            (a NULL, unreadable or
                                            future-versioned column: a
                                            pre-V0046 capture, `kb reindex`
                                            fills it). Alongside it: `phrase`
                                            (the ONE sentence, absent for
                                            `no_edits`/`not_extracted`),
                                            `deciding` (the check it rests
                                            on: `label`, `cmd`, `outcome`,
                                            `basis`, `why`, `exit_code`,
                                            `at`, `after_last_edit`, `text`),
                                            `last_edit_at`, `checks_total`,
                                            `checks_after_edit`,
                                            `edits_ignored` and `uncommitted`
                                            (files edited, no commit
                                            detected). MAIN TRANSCRIPT ONLY:
                                            edits are Edit/Write tool calls
                                            (edits made through Bash or by
                                            subagents are not seen) and
                                            checks are a closed list of test,
                                            lint and build commands. SURFACED,
                                            NEVER SCORED: no route sorts,
                                            filters or ranks on it. V0047 —
                                            every row also carries additive
                                            `parent_session_id` /
                                            `root_session_id` /
                                            `project_slug` (absent when NULL:
                                            a top-level session or a
                                            pre-V0047 capture). SURFACED,
                                            NEVER SCORED (invariant #11).
                                            `project` is the project the session
                                            counts to, worked out as the row is
                                            read (absent when nothing is known):
                                            a declared `[projects.*]` id, else
                                            `project_slug`, else the slug of the
                                            newest capture with the same
                                            `project_key` or the same `cwd`,
                                            else `project_key`. `/api/why`, the
                                            session detail and `recollect` carry
                                            it too.
                                            V0048 — optional
                                            `continued_from: {harness,
                                            session_id}` when the session's
                                            first real prompt opens with a
                                            `[kb-handoff from <harness>
                                            session <id>]` marker (absent
                                            otherwise). `GET
                                            /api/sessions/{id}` and the card's
                                            summary lane also carry
                                            `continued_in: [{harness,
                                            session_id}]` — newest sessions
                                            across all kbs whose
                                            `continued_from` is this session
                                            (absent when empty). SURFACED,
                                            NEVER SCORED.
                                            V0054 — optional `origin` (the one session
                                            it came from) and `ways` (the sessions
                                            that came from it, side questions among
                                            them), each `{kind, harness, session_id?,
                                            term?, title?, captured,
                                            left_at:{message_key?, n?}, by, at_unix?,
                                            state, proof}` (`kb-session-link/1`):
                                            `kind`
                                            way|back|continued|handover|part|started|question|same,
                                            `by` you|agent|tool|unknown, `state`
                                            planned|opened|failed, `proof`
                                            marker|shared-messages|tool-pointer|act|parts.
                                            `left_at.n` is the number of the person's
                                            message the two part at, absent when it is
                                            not known; `captured: false` = no saved
                                            session of that id, and `term` is then its
                                            terminal. The list, the detail, the card,
                                            the brief (`ways_total` when some are left
                                            out) and the rows of `GET /api/terms`
                                            carry them, absent when empty;
                                            `continued_from` and `continued_in` come
                                            from the same record. No message text.
                                            SURFACED, NEVER SCORED.
                                            V0055 — the list and the detail also
                                            say, absent when there is nothing to
                                            say: `way_count` (how many ways the
                                            conversation has, from two on; a side
                                            question and a way in which nothing was
                                            said yet are none; on the rows of `GET
                                            /api/terms` too), `shared: {session_id,
                                            title?, answers}` (what it copied of an
                                            older saved session) and
                                            `changed_in_both` (the files another way
                                            changed too after the two parted, by the
                                            changes the tools recorded).
                                            The list also says `family` (the first
                                            session of the conversation it is one of)
                                            and `aside: true` (a side question, or a
                                            way in which nothing was said yet), so that
                                            a page can show one row for each
                                            conversation; the card has `way_count`,
                                            `shared` and `changed_in_both`.
                                            **What is shared counts once.** A row's
                                            own figures are of its whole
                                            conversation. Every sum over sessions
                                            (`folders`, `projects`, `ledger`,
                                            `work`, `/api/changes`,
                                            `/api/usage-by-session`) gives what two
                                            sessions both have to the OLDER one, and
                                            to the oldest that is still saved when
                                            that one is deleted. Two messages are
                                            the same when their keys are; nothing is
                                            guessed. Sessions are compared when a
                                            capture arrives, and once some seconds
                                            after a start; until then, and when a
                                            file cannot be read, both count in full.
                                            `funnel` and `research-rollup` count
                                            what is in each session, so what two
                                            share is in them twice.
GET  /api/sessions/recall-coverage[?days=7]  v0.44 F10 — recall-hook coverage
                                            per harness over the trailing
                                            window (default 7, clamp 1-365),
                                            newest captures of MAIN
                                            sessions only. Subagent
                                            captures (`root_session_id`
                                            set, what `tree=collapsed`
                                            hides) are only counted, in an
                                            additive `subagents` per row;
                                            they are in no other number.
                                            Only omp captures carry that
                                            stamp (older ones after `kb
                                            sessions backfill-tree
                                            --apply`); a capture without it
                                            counts as a main session.
                                            A segmented session counts
                                            once. Per row: `sessions`,
                                            `user_turns`, `landed_turns`
                                            (distinct turns a capture parse
                                            found an injection on — the
                                            canonical "a recall happened"),
                                            `lost_turns` (distinct serve
                                            instants of V0042 `served-*` rows
                                            that NO landed capture row covers,
                                            same rule as every counting
                                            reader), `landed_pct`, `lost_pct`
                                            (null without a denominator),
                                            plus a `total` row. Sessions the
                                            live registry still tracks are
                                            excluded (`excluded_live`):
                                            capture lag reads low. A FLOOR,
                                            not a target — a turn with no
                                            relevant memory lands nothing.
                                            Surfaced, never scored (#10);
                                            no new table. CLI: `kb sessions
                                            coverage [--days]`.
GET  /api/sessions/projects                 W3.A/P4 — one card per
                                            `[projects.*]` registry entry or
                                            auto-project (`source:
                                            "registry"|"derived"`), merged
                                            cross-corpus: `count`, `latest`/
                                            `earliest`, `edited_total`,
                                            `token_total`, `commit_total`,
                                            `error_sessions`,
                                            `active_secs_total`, and a
                                            `harness_mix` breakdown. A registry
                                            entry holds every session whose
                                            `repo_root`, else cwd, falls under a
                                            declared root. Every other session
                                            counts to its repository (`id =
                                            label =` the slug of the main
                                            checkout, so all working copies are
                                            one card); two repositories with the
                                            same folder name are one card. A
                                            folder without a slug is its own
                                            auto-project (`id = project_key`,
                                            `label = basename`). What a session
                                            copied of an older one is in the totals
                                            once; `count` counts both. No page of the
                                            web UI reads it now.
GET  /api/sessions/{session_id}             Single session + memory_ids list.
                                            404 when no kb holds a matching
                                            enrichment row. v0.46 SEG-A — for a
                                            chain the same `segment_*` fields
                                            as the list plus `segment_chain`
                                            (every part's session id, part 1
                                            first; absent for an ordinary
                                            session), the `evidence` object
                                            above plus `checks` (the newest 16
                                            checks the capture ran, oldest
                                            first, each with its server-made
                                            `text` and `after_last_edit`),
                                            `unnamed_edits` (basenames of
                                            counted edits the closing text
                                            never names, capped at 12) and
                                            `unnamed_edits_total` (each absent
                                            when empty), and `memory_ids` for the
                                            RAW id also covers memories
                                            stamped with a part's own id (a
                                            part asked by its own id reads
                                            only itself). `/memories` and
                                            `/recalls` widen the same way;
                                            surfaced, never scored. CLI: `kb sessions
                                            show <id>` (fetches this + the 8
                                            sub-resources below — scope with
                                            `--section a,b,...` to fetch only
                                            some of them) and `kb sessions
                                            resume <id> [--json]`.
GET  /api/sessions/{session_id}/card        A3 — the ONE read model
                                            (`kb-session-card/1`): one
                                            in-process fan-out over the
                                            existing per-lane readers,
                                            scoped to the NEWEST capture
                                            (#11). Every lane degrades on
                                            its own (`available: false` +
                                            `reason`, never a 500);
                                            NO transcript body or raw turns
                                            ever ride the card; the
                                            `terminal` lane is
                                            `{available, admitted, term_id?,
                                            harness?, state?, blocked?,
                                            via?, reason?}`: filled from
                                            the live registry's
                                            terminal binding (`via:
                                            "root"` on a child session)
                                            and `{available: false,
                                            reason}` when none, with
                                            `admitted` the caller's own
                                            terminal-tier admission.
                                            `summary.resume_in_folder` (absent
                                            unless it applies) is `summary.resume`
                                            with the folder it works from: `cd
                                            '<folder>' && claude -r <id>`. Claude
                                            only, and only when `terminal.admitted`.
                                            Id and folder are those of the ONE
                                            session `resume` names (tree root,
                                            else first part, else itself), the
                                            folder the one it was started in.
                                            Absent for a session kb has no capture
                                            of, and for a folder that is unknown,
                                            relative, or holds a control character
                                            or a backslash.
                                            The `control` lane (DISP14) is
                                            `{available, reason?, pending_in,
                                            pending_out, queued_in, sent,
                                            received, hands_off}`: dispatch
                                            counts for this session derived
                                            per request from the ledger (counts
                                            and one flag only, no text, no
                                            other session's id; surfaced,
                                            never scored), `{available: false,
                                            reason: "dispatch disabled"}` when
                                            `[dispatch]` is off.
                                            The `files` lane also has
                                            `documents[{kb, source_relative,
                                            title, action: write|edit}]`
                                            (first 20, written ones first) and
                                            `documents_total`: the corpus
                                            documents the session wrote or
                                            edited that exist now. One that it
                                            only copied from an older session is
                                            in that one's list. Memories,
                                            sessions and terminal uploads are
                                            not in it.
                                            `left[{path, at?, kept?: {kb,
                                            source_relative, at}}]` (newest first,
                                            first 20) and `left_total`: the
                                            Markdown and HTML files the session
                                            MADE below its folder that are in no
                                            corpus, from the record in the capture;
                                            no folder is looked at, so an entry may
                                            be gone. `kept` is the copy in the
                                            files corpus. A file it only edited is
                                            not listed, nor one a shell command
                                            made. omp's record does not say whether
                                            a write made the file: there a file it
                                            had not read or changed before counts.
                                            What a helper of Claude Code made is listed
                                            last, without a date; an omp helper has a
                                            card of its own. The folder is the one the
                                            session began in, or where it worked most
                                            when that is elsewhere.
                                            The `comments` lane reads
                                            at most 200 touched files; when
                                            there are more, `caption` says how
                                            many were checked.
                                            kbt2 adds a `stats` lane
                                            (additive): `{available,
                                            reason?, model?, stats?}`
                                            where `stats` is the
                                            deterministic `SessionStats`
                                            over the NEWEST capture's
                                            transcript: `input_tokens`,
                                            `output_tokens`,
                                            `cache_read_tokens`,
                                            `cache_write_tokens`,
                                            `cache_hit_ratio` (null on a
                                            zero denominator), `turns`
                                            (human), `tool_calls`,
                                            `assistant_messages`,
                                            `usage_conflicts`,
                                            `usage_schema_unknown`,
                                            `context_tokens` (the
                                            context the LAST
                                            main-thread non-synthetic
                                            record held; never a
                                            percentage, the window is
                                            not in a transcript),
                                            `cost_usd` (only what the
                                            harness reported: omp, or a
                                            Claude `cost-state` record,
                                            latest wins; never estimated
                                            from a price table, null
                                            otherwise), `cost_reported_at`
                                            (the timestamp of the record
                                            before that `cost-state`
                                            record, which has none of its
                                            own; a lower bound when the
                                            harness flags an unpriced
                                            model) and
                                            `time` (`wall_secs`,
                                            `active_secs`, per-turn
                                            mean/median/max with
                                            `turn_source`, operator
                                            wait with its gap counts,
                                            `pending_ask`,
                                            `clock_regressions`). Token
                                            usage is deduped by message
                                            id, so a response repeated
                                            across content blocks counts
                                            once. Computed per request
                                            (memoised per capture, never
                                            persisted), lane-wise
                                            drop-on-error (`available:
                                            false` with reason `capture
                                            not found`, `capture
                                            unreadable`, or `no capture
                                            yet` on a live-only card);
                                            surfaced, never scored, and
                                            never a rank, sort or
                                            filter term. The
                                            daemon fills `text` (plain,
                                            <= 80-char lines); the CLI
                                            prints it verbatim and never
                                            renders. SSE: no new kind —
                                            A4 will key `["sessions",
                                            "card", sid]` and invalidate
                                            on `session.*` and
                                            `slate.updated`. CLI:
                                            `kb sessions card <id>`
                                            (`--json` = this wire
                                            verbatim). 404 when no kb
                                            holds the session AND the
                                            live registry does not know
                                            it either. FUWEBOPEN: a sid
                                            with NO capture row but a
                                            live-registry row (a hook
                                            beat; first capture lands at
                                            the end of the first turn)
                                            answers 200 with a LIVE-ONLY
                                            card: `capture_pending:
                                            true` (the one additive key,
                                            omitted when false so every
                                            capture-backed card is
                                            byte-identical), `kb` and
                                            `artifact_id` empty,
                                            `summary` from the registry
                                            row (harness, project =
                                            cwd basename, cwd-less
                                            `resume`), `live` and
                                            `terminal` from the same
                                            registry paths as ever, and
                                            every capture-backed lane
                                            `available: false, reason:
                                            "no capture yet"`. Exposes
                                            no more than `live-status`
                                            under its forced scrub
                                            floor (no cwd path, no
                                            `last_line`, no `model`);
                                            derived per request,
                                            persisted nowhere. CLI:
                                            `kb sessions card` prints
                                            the daemon `text`, which
                                            says "capture: pending".
GET  /api/sessions/{session_id}/children    A3 — paged children of one
     [?after=&limit=N]                       session, oldest first by
                                            `(started_at, session_id)`.
                                            `limit` defaults to 50, clamps
                                            to 1..=200. `after` is the
                                            opaque `"<started_at>:<id>"`
                                            cursor (ids may contain
                                            `:`); malformed is a 400.
                                            ONE predicate decides: a root
                                            sees its whole flood, a
                                            non-root its direct children —
                                            the same predicate the card's
                                            children lane uses. 404 when
                                            no kb holds the session.
GET  /api/sessions/{session_id}/brief       BRIEF13 — the budgeted session brief
     [?budget=N]                            (`kb-session-brief/1`): a deterministic,
                                            QUOTE-ONLY machine summary of one
                                            session, built from the card's
                                            per-lane readers plus the interpreted
                                            transcript, scoped to the NEWEST
                                            capture and chain-aware (a segmented
                                            session reads as one: stored rows
                                            fold across parts without double
                                            counting, the view spans the chain,
                                            the closing text is the tail part's).
                                            Lanes: `did` (opening prompt with its
                                            turn id, user turns, files touched
                                            with action counts, commits, the
                                            checks verdict and checks), `decided`
                                            (the session's decision rows), `open`
                                            (pending asks from the conversation
                                            projection, `not_committed`, failing
                                            checks), `closed` (the closing text
                                            QUOTED with its turn id and stop
                                            reason; `source` says `view` or, when
                                            the transcript cannot be read,
                                            `stored`), `lineage` (root, parent,
                                            segment chain, child and continuation
                                            counts), `live` (only when the
                                            registry has a row) and `pointers`
                                            (`resume`, `card_url`, `view_url`).
                                            `?budget=` is in characters, default
                                            4000, clamped to 500..32000 (garbage
                                            means the default, never a 400).
                                            `text` and every list obey it by a
                                            fixed priority (header, closed, open,
                                            decided, did, lineage, live,
                                            pointers); the header and pointers
                                            always ship. Each list carries
                                            `<lane>_total` (exact) and
                                            `<lane>_truncated`; `budget_exceeded`
                                            is true when even the header and
                                            pointers overflow, and the optional
                                            lanes then say `available: false`
                                            with reason `over budget`. Every
                                            string is a stored value (possibly
                                            cut with an ellipsis) or a fixed
                                            label: no composed prose, no "next
                                            step", no model. Off loopback every
                                            quoted string passes the secrets-only
                                            scrub, exactly as `/view` forces
                                            `scrub.secrets`; `scrubbed` echoes it.
                                            A failing reader degrades its lane
                                            (`available: false` + `reason`),
                                            never a 500. A sid with a registry
                                            row and no capture answers 200 with
                                            `capture_pending: true`, the header,
                                            `live` and `pointers` from the row
                                            under the live-status scrub floor and
                                            every capture lane `available:
                                            false, reason: "no capture yet"`. The
                                            `{session_id}` is an exact id, else
                                            (at least 6 chars of `[0-9a-zA-Z-]`)
                                            a unique prefix of a newest-capture
                                            id resolved across kbs: several
                                            matches answer 409
                                            (`urn:kb:errors:ambiguous-session`)
                                            with up to 10 `candidates`
                                            (`session_id`, `kb`, `harness`,
                                            `title`), none answers 404. Derived
                                            per request, persisted nowhere,
                                            surfaced and never scored; the daemon
                                            fills `text` and the CLI prints it
                                            verbatim. CLI: `kb sessions brief
                                            <id|prefix> [--budget N] [--json]`.
GET  /api/sessions/{session_id}/name        The name a person gave the session:
                                            `{"session_id", "name":
                                            string|null}`, null while it has its
                                            automatic one. 404 for a session kb
                                            does not know.
PUT  /api/sessions/{session_id}/name        Give it one: `{"name"}`, on one line
                                            and cut at 40 characters like the
                                            label of a terminal; an empty one
                                            takes it back, and the automatic
                                            name is shown again. kb keeps it in
                                            `<state>/session-names.json` by the
                                            id of the whole conversation (a
                                            later part of a chain names the
                                            chain) and writes no file of Claude
                                            Code or omp. A given name comes
                                            before every automatic one, also
                                            before a title that the program sets
                                            later: rows carry it as
                                            `display_name`, `title` and
                                            `given_name`, `live-status` with
                                            `name_source: "operator"`. A fork, a
                                            session that continues this one and
                                            a helper do not have it. When the
                                            session runs in a terminal, or did
                                            last in one that is paused, and the
                                            caller passes the terminal gate,
                                            that terminal gets it as its label.
                                            Posture of the other session routes:
                                            `auth_bearer`, tokens included; the
                                            reader and guest Hosts have neither
                                            route and show automatic names. 200
                                            as the GET. 400
                                            `urn:kb:errors:bad-session-name` for
                                            text that looks like a password or a
                                            key (never repeated), 409
                                            `session-names-full` at 5000 names,
                                            500 `session-names-unreadable`. A
                                            change emits `session.named`
                                            `{session_id}`, never the name. No
                                            CLI verb: the name is the person's,
                                            not an agent's.
GET  /api/sessions/{session_id}/memories    Full memory rows for the session
                                            (transcript itself excluded).
GET  /api/sessions/{session_id}/recalls     MI-W4.2c — the PULL side of
                                            /memories' WRITE side: every
                                            memory this session's kb-recall
                                            hook actually injected, read
                                            from the session's OWN
                                            memory_recalls ledger (a single-
                                            kb read — the ledger lives with
                                            the RECALLING session's kb).
                                            title/source_relative are best-
                                            effort (absent when the memory
                                            no longer resolves — the ledger
                                            row still stands regardless).
                                            {recalls:[{kb, id, title?,
                                            source_relative?, turn_id?,
                                            recalled_at?, about?}]}. `about` is
                                            the one of GET /api/kb/{kb}/memories/{id},
                                            also on each row of /memories. A session
                                            that no capture holds yet answers too,
                                            with what live recalls served it; 404 only
                                            when there is no such row either.
GET  /api/sessions/{session_id}/touches     Artifact ids the transcript body
                                            references (12-hex literal hits =
                                            confidence=exact;
                                            source-relative path substring =
                                            fuzzy). LRU-cached on
                                            (kb, artifact_id, mtime_unix).
                                            The scan runs detached and
                                            single-flight, so a client that
                                            gives up does not cancel it. After
                                            a bounded wait (6 s) a scan still
                                            running answers 200 with empty
                                            lists and `pending: true` (absent
                                            on a completed answer); the next
                                            request after it finishes is a
                                            cache hit. A segmented session
                                            (chain of captures) is scanned
                                            part by part and unioned.
GET  /api/sessions/{session_id}/readings    RP — what the HUMAN read in the SPA
                                            during the session's time window
                                            (history opens + read %), the
                                            read-counterpart to /touches (what
                                            the agent referenced). Cross-kb.
GET  /api/sessions/{session_id}/research    R4 — the kb/web searches, subagents,
                                            skills, and plan spans the session
                                            ran (detected, not ground truth).
GET  /api/sessions/{session_id}/comments    R5 — open review comments on the
                                            in-corpus artifacts the session
                                            touched (computed join; #6-safe).
                                            Cross-kb. Each comment carries
                                            `user` when stored (`...@reader` =
                                            a reader-link comment).
GET  /api/sessions/threads                  sessions clustered into continued-effort
                                            threads (grouped by folder, split on
                                            time gaps), newest first.
GET  /api/sessions/{session_id}/files       the files the session read, edited or
                                            wrote; in-corpus files carry a link
                                            target and title.
GET  /api/sessions/{session_id}/decisions   the session's decisions log, in order.
GET  /api/sessions/{session_id}/commits     the git actions the session produced,
                                            in order.
GET  /api/sessions/{session_id}/export      stream `<sid>.kbsession.zip`. A
                                            non-loopback caller always gets the
                                            secrets scrub floor (headers
                                            `x-kb-session-scrubbed`,
                                            `x-kb-redactions`).
GET  /api/sessions/{session_id}/commits/{sha}/files
                                            MI-W4.6 — the provenance thread's
                                            3rd hop: the files `sha` (one of
                                            the session's recorded commits)
                                            touched, each with a best-effort
                                            "changed again since" flag + last-
                                            touched timestamp (one bounded,
                                            on-demand git read via
                                            kb_core::vcs::commit_touched_files
                                            — no new storage). `available:
                                            false` (never a 404) when the
                                            commit's capture-time resolution
                                            never ran or the repo isn't
                                            resolvable on this host.
GET  /api/sessions/{session_id}/handoff    Cross-harness handoff BRIEF
     [?to=claude|omp&budget=N&tail=N]       (`kb-handoff/1`, omp ⇄ Claude
                                            Code): deterministic, LLM-free
                                            text a NEW session of the target
                                            harness takes as its first prompt,
                                            rendered from the NEWEST capture
                                            (#11), whatever harness it is
                                            from. `to` defaults to the other
                                            harness of the session's source,
                                            `claude` when that is neither (a
                                            bad value → 400); `budget` is the
                                            brief size in chars (default 8000,
                                            clamped 1000..=32000); `tail` is
                                            the verbatim recent turns (default
                                            8, clamped 0..=50). Unknown
                                            session / unreadable capture /
                                            capture without a conversation →
                                            404. Response `HandoffOut`:
                                            `{schema:"kb-handoff/1",
                                            session_id, source_harness,
                                            source_kind:"capture", target,
                                            brief (starts with the
                                            `[kb-handoff from <harness>
                                            session <id>]` marker), chars,
                                            truncated:[lane…], notes:[…],
                                            command, scrubbed}`. `command` is
                                            copy-only text — `kb sessions
                                            handoff <id> --to <target>
                                            --launch` — the server never runs
                                            it; for a session id that is not a
                                            plain token it is the "not
                                            resumable" sentence instead.
                                            **Fail-closed like /export**: a
                                            non-loopback client always gets the
                                            `secrets` scrub floor on `brief`
                                            (#4), reported as `scrubbed:true`.
                                            Brief only: the native-session
                                            transplant (`claude -r` / `omp -r`)
                                            needs the host's harness files, so
                                            it is CLI-only (`kb sessions
                                            handoff --transplant`).
GET  /api/sessions/{session_id}/replay      W3.R-b — the `session-replay/1`
     [?artifact=<id>&limit=N&scrub=…]        timeline: one beat per narrative
                                            moment (prompt · assistant · read/
                                            edit/write · bash · commit ·
                                            decision · search · subagent) on
                                            the transcript's own clock, run-
                                            collapsed with honest truncated/
                                            dropped counters. Built from the
                                            NEWEST capture (#11); each beat's
                                            raw path resolves to
                                            (kb, artifact_id, source_relative)
                                            and — for a ranged read — the
                                            nearest preceding heading id
                                            (`kb:scroll-to-id`); an out-of-
                                            corpus path keeps its plain path.
                                            **Fail-closed like /export**: a
                                            non-loopback client always gets the
                                            `secrets` redaction floor before
                                            the timeline is built (#4), with
                                            `x-kb-session-scrubbed` /
                                            `x-kb-redactions` on the response.
                                            LRU-cached, one entry per session
                                            and scrub posture, replaced by a
                                            newer capture.
                                            CLI: `kb sessions replay <id>`
                                            (`--json` = this wire verbatim).
                                            R7/S6: `?from_seq=&limit=` is a
                                            SERVE window over the FULL computed
                                            timeline (kb-core's compute cap
                                            raised 2,000→50,000, a safety
                                            ceiling only); response gains
                                            `window:{from_seq,returned,total}`.
                                            Beats gain `turn` (a best-effort
                                            `t-<uuid12>` ref into
                                            `session-view/1`) and the
                                            `outcome` kind (the closure beat).
GET  /api/sessions/{session_id}/view        W2/R1 — the `session-view/1`
     [?fields=header,turns,outline,          interpreted IR (ONE engine, three
       tasks,subagents,minimap,stats         presenters — this is the wire
       &turns=A..B&scrub=…                  presenter): joined turns, outline,
       &agent=<agent_id>]                   task board, subagent summaries,
                                            minimap, and honesty stats.
                                            `fields=subagents` also gives
                                            `workflow_agents` when the capture has
                                            agents of workflows: `{since_unix,
                                            waiting, totals:{agents, tokens,
                                            tool_calls, errors}, runs:[{run_id, name,
                                            status, started_unix, totals, agents:
                                            [{agent_id, label, phase, model, state,
                                            tokens, tool_calls, errors}],
                                            not_listed}]}`, `state` one of
                                            finished|failed|retried|stopped|open.
                                            `Item::Image` carries a mime and an optional content-address (`sha256`) or inline size, never pixels.
                                            `item: "PeerMessage"` `{sent, name, text,
                                            at, msg_id}` is a message between this
                                            session and another one (PEERMSG): never
                                            the person's words, always in an
                                            assistant turn. `sent`: from this session.
                                            `name` null: the transcript has only an
                                            address, which is not given.
                                            `msg_id` null (always for omp): the other
                                            session cannot be known surely.
                                            A tool call (`item: "ToolCall"`)
                                            may carry a typed `view`
                                            (TOOLVIEW; the key is omitted
                                            when the call has none), tagged
                                            by its own `view` key:
                                            `diff` `{path, hunks:
                                            [{old_start, new_start, lines}],
                                            added, removed, synthesized,
                                            truncated}` (every line starts
                                            with a space, `+` or `-`;
                                            `synthesized` hunks come from
                                            the call's own old/new strings
                                            and carry no line numbers; at
                                            most 200 lines and 16 KiB across
                                            the hunks, 500 chars per line,
                                            `truncated` when anything was
                                            cut); `shell` `{command, exit,
                                            interrupted, background}` (`exit`
                                            only when the harness reported
                                            one, never read from output
                                            text; `command` at most 4 KiB);
                                            `todo` `{items: [{text, state:
                                            pending|active|done, group}],
                                            truncated}` (at most 100 items
                                            of 200 chars); `delegate`
                                            `{agent_id, agent_type, status,
                                            tool_calls, tokens, duration_ms,
                                            background}`. Unknown values are
                                            `null`. Display only: never
                                            scored, never in the digest.
                                            `?fields=` projects to a subset
                                            (absent = everything); `?turns=A..B`
                                            windows the `turns`/`side_lanes`
                                            sections by turn ORDINAL. Newest-
                                            capture-scoped (#11), scrub-first
                                            then interpret, same fail-closed
                                            non-loopback floor as `/replay`
                                            (#4). LRU-cached, one entry per
                                            session (a segmented one as a
                                            whole) and scrub posture, replaced
                                            by a newer capture — the FULL view is
                                            what's cached; `?fields=`/`?turns=`
                                            are response-time projections.
                                            `?fields=conversation` (opt-in,
                                            never part of the default) adds
                                            a derived per-human-turn list
                                            (`kb-conversation/1`: prompt and
                                            answer previews, asks with a
                                            trailing `pending`, commits,
                                            files, errors, subagent count);
                                            window it with `&conv_from=<n>`
                                            `&conv_limit=<1..200>` and poll
                                            cheaply with `&conv_gen=<the
                                            capture_gen you hold>`
                                            (`unchanged: true`, no rows).
                                            `&conv_q=<text>` (+ optional
                                            `&conv_q_in=prompt`) adds a
                                            derived, bounded `find` block to
                                            the projection: a case-insensitive
                                            substring match over the FULL
                                            scrubbed prompt, final answer and
                                            ask text of every turn (the row
                                            previews are capped, the match is
                                            not), `{q, scope: all|prompt,
                                            total_matches, truncated,
                                            matches: [{n, id, field:
                                            prompt|answer|ask, excerpt,
                                            left_behind}]}`
                                            with at most 100 matches (in the
                                            order of time: the oldest 100,
                                            or the newest with
                                            `&conv_q_end=newest`) and
                                            excerpts of at most 160 chars
                                            cut from already-scrubbed text.
                                            Under 2 chars is ignored, over
                                            100 is cut, never a 400; a valid
                                            `conv_q` bypasses the
                                            `conv_gen` short-circuit; absent
                                            `conv_q` leaves the response
                                            byte-identical. Nothing is
                                            stored and no terminal bytes are
                                            read.
                                            `fields=…,lean` (TURNSLIM, opt-in,
                                            never part of the default) is the
                                            Conversation view's slim `turns`:
                                            no `raw_lines`, `side_lanes` or
                                            per-call `input_view`, and on a WINDOWED
                                            read a tool result body over 8192
                                            bytes becomes `raw: ""` with
                                            `raw_truncated: true` and
                                            `raw_bytes: N` (the preview stays;
                                            a call's typed `view` is kept);
                                            read that turn alone, without
                                            `lean`, for the whole body
                                            (`turns=A..A`). `turns=all` with
                                            `lean` keeps every body whole.
                                            Every other key is as in the full
                                            shape; a daemon or caller that
                                            does not know the token gets the
                                            full shape. A segmented chain
                                            read through any member id takes
                                            the lean shape too, with the
                                            chain's `turns_total` and its
                                            `segment`.
                                            `&agent=<agent_id>` serves one
                                            subagent's own conversation.
                                            `<agent_id>` is the `agent_id` of a
                                            `fields=subagents` row. The body is
                                            the `fields=turns` object (the same
                                            turn objects, the same `turns`
                                            window, the `lean` shape when
                                            `fields` names `lean`) built from
                                            that subagent's stored sidecar
                                            transcript by the same engine, plus
                                            `subagent: {agent, available,
                                            truncated}`. Every other `fields`
                                            value is ignored. `kb`,
                                            `artifact_id` and `segment` still
                                            describe the session. `available:
                                            false` with `turns: []` means the
                                            capture has the row but stores no
                                            text for it (an older capture).
                                            `truncated: true` means the capture
                                            cut the stored transcript. The whole
                                            lines that survive on each side of
                                            the cut are served, the torn lines
                                            are not, and the response does not
                                            say where the cut is. None may
                                            survive: the agents of one capture
                                            share a total budget in id order,
                                            and an agent stored after it is
                                            spent answers `available: true,
                                            truncated: true, turns: []`. An
                                            `agent` that names no
                                            row is a 404 problem. A segmented
                                            session looks the agent up across
                                            its chain and reads the newest part
                                            that stores its text. The request's
                                            scrub layers apply before the
                                            engine. Built per request, never
                                            cached, nothing stored: each request
                                            reads the whole capture file, so its
                                            cost follows the capture size, not
                                            the subagent's. `raw_lines`
                                            index the subagent's stored lines,
                                            which `/raw` does not serve. Absent
                                            `agent` leaves the response
                                            byte-identical.
                                            CLI: `kb sessions read <id>`
                                            (`--json` prints this wire
                                            verbatim; `--full`/`--tail N`/
                                            `--turn A..B`/`--grep PAT` select
                                            what's shown). v0.46 SEG-A — a
                                            chain part's response carries
                                            `segment: {of, idx, count, prev?,
                                            next?}` (absent for an ordinary
                                            session); `kb sessions recover
                                            <id> --chain` concatenates the
                                            parts' `/raw` bodies in order.
                                            `ways_at: [{turn_id?, origin, way}]` (with
                                            `turns` or `conversation`, absent when
                                            empty, not with `agent=`) says after which
                                            turn another session of the conversation
                                            parts from this one: `origin: true` for the
                                            one it came from, else one that came from
                                            it; `way` is a link as in `origin` and
                                            `ways` of the list. Without `turn_id` it
                                            stands at the end: the terminal went back
                                            and on from here (until the person writes
                                            in this one again). A side question, a
                                            handover and a link whose point is not known
                                            are not in it. It is of now, not of the
                                            capture: it can change while `capture_gen`
                                            stays the same.
                                            Left behind (WAYS-LEFT): messages the
                                            conversation went back from stay in the
                                            transcript, the same for Claude Code and omp.
                                            `rewound_turns: [turn id, …]` names the turns
                                            of the answer that sit entirely on a branch
                                            that was left (additive, windowed like
                                            `turns`, absent when empty, also with `lean`);
                                            `rewound_notes: [{turn_id, text}]` is what the
                                            agent itself wrote about a branch (omp, when
                                            its option is on); `rewound_elsewhere: [turn
                                            id, …]` comes with `fields=turns,lean` alone
                                            and names the left turns of the session that
                                            are not among `turns`, so a reader that keeps
                                            older turns can mark them. The HTML reader and
                                            `kb sessions read` caption them "rewound - not
                                            in the final conversation" and still render
                                            them in full. Derived per read, never stored,
                                            ranked or filtered on: for Claude Code from
                                            the same `parentUuid` walk the handoff uses,
                                            for omp from the mark `leftBehind` its capture
                                            writes on each such line (and, in a session
                                            stored in parts, the row `left-behind` of the
                                            open part, which speaks for the parts before
                                            it). The digest, the chunks and the `code`
                                            evidence lane leave these turns out, so recall
                                            and search by meaning do not find them;
                                            `conv_q` and `POST /api/terms/search/past` do,
                                            and label them. No mark when the chain cannot
                                            be trusted (no uuids, a cycle, a missing
                                            parent), and none for Claude Code records
                                            written after the resumed leaf, beside the
                                            chain with no prompt of a person, or summarized
                                            by "Summarize from here" / "up to here". The
                                            live `/live` lane never marks; the terminal's tail
                                            does.
                                            Measured 2026-11-19 over the sessions
                                            corpus (257 Claude Code sessions with a clean
                                            chain walk, 4001 real prompts, newest capture
                                            per session): 72 prompts (1.8%) in 24 sessions
                                            (9.3%) sat on an abandoned branch before the
                                            leaf, over the 1% / 5% marking thresholds.
GET  /api/sessions/{session_id}/raw         W2/R1 — the decoded JSONL
     [?scrub=…]                              transcript, `text/plain`, byte-
                                            identical to what `claude -r`
                                            would read (`?raw=1` companion at
                                            the wire grain). The LEAST
                                            mediated surface kb serves: a
                                            non-loopback client's floor is
                                            STRICTER than `/export`/`/replay`/
                                            `/view` — `entropy` is forced on
                                            alongside `secrets` (#4).
                                            `Cache-Control: no-store`.
                                            Newest-capture-scoped (#11). CLI:
                                            `kb sessions read <id> --raw`.
GET  /api/sessions/presence                 W7 (sessions-rethink R15/LF-1) —
                                            the Tier-1 stat-only presence
                                            probe over `[sessions]
                                            live_transcripts_dir` (opt-in,
                                            daemon-wide, unset by default):
                                            `{enabled, live:[{session_id,
                                            mtime_unix, bytes,
                                            project_slug}]}`. Bounded
                                            `readdir` walk, no file opened.
                                            `enabled:false` (the stable, cheap
                                            answer) when unconfigured — every
                                            prod/phone deployment today.
                                            **Loopback-only HARD** (403 even
                                            with a valid token — `#4`'s
                                            fail-closed ethos extended;
                                            stricter than every other
                                            sessions route, since
                                            `project_slug` discloses
                                            filesystem paths and there is no
                                            redaction layer for it).
                                            `Cache-Control: no-store`. Static
                                            route.
GET  /api/sessions/{session_id}/live        W7 (R15/LF-3b) — a loopback-only,
     [?from=<byte>&raw=1]                    request-response DELTA over the
                                            LIVE JSONL transcript (same
                                            `[sessions]
                                            live_transcripts_dir` as
                                            `/presence`). No standing stream
                                            (#24) — poll every few seconds,
                                            loop `from = next_from` until
                                            `next_from === size`. Interpreted
                                            `session-view/1` IR events by
                                            default (`events:
                                            [ViewEvent...]`, incremental via
                                            a server-side carry LRU — always
                                            falls back to a stateless
                                            2 MiB-window bootstrap on a
                                            miss); `?raw=1` returns decoded
                                            JSONL lines instead
                                            (`raw_lines:[...]`), no
                                            interpretation. Response also
                                            carries `{sid, from, next_from,
                                            size, live, ended,
                                            truncated_restart,
                                            parse_failures}`. **Loopback-
                                            only HARD** (403, same posture as
                                            `/presence` — a live transcript
                                            is unscrubbed mid-flight content,
                                            stricter than `/raw`'s forced-
                                            secrets-floor). `Cache-Control:
                                            no-store`. CLI: `kb sessions read
                                            --live [--follow] <id>` (direct-
                                            disk, zero daemon required — the
                                            SAME `resolve_live_transcript`
                                            resolver this route uses).
                                            Inline base64 images are
                                            replaced by `{"type":"image",
                                            "source":{"type":"ref",...}}`
                                            (sha256 of the decoded bytes
                                            plus its length) before a delta
                                            is built, in raw and
                                            interpreted mode alike; offsets
                                            stay source-file byte offsets.
POST /api/sessions/beat                     LSC-2/3 (live-sessions cockpit
                                            §5/§6) — adapter push intake: one
                                            lifecycle EVENT (`start|prompt|
                                            tool|turn_end|blocked|unblocked|
                                            end`) per POST, never a state —
                                            the daemon alone DERIVES state via
                                            `kb_core::sessions::live::
                                            derive_state`. Body `{v,
                                            session_id, harness, event, at,
                                            at_ms?, host?, pid?, cwd?, model?,
                                            lease_secs?, title?, last_line?,
                                            term?, detail?, came_from?}`; unknown keys ignored
                                            (hook/daemon version-skew is
                                            expected), a malformed beat 400s
                                            (problem+json), never a 500.
                                            `term` is echoed from `KB_TERM_ID`
                                            (opaque, `^[a-z0-9]{1,32}$`); it is
                                            ignored unless `[terminal] enabled`
                                            and the beat's `pid` equals the
                                            runner's pane pid — never a 400.
                                            `came_from` rides omp's `start` beat only:
                                            `{kind, session_id}`, what the header
                                            of a copied session says of the one it was
                                            copied from. One kb cannot read is
                                            ignored, never a 400.
                                            STATREG — `event:"status"` is not a lifecycle event: it
                                            carries an optional `status:{model?, provider?, context_pct?,
                                            cost_usd?, permission_mode?, branch?}` merged per field
                                            into an EXISTING registry row (unknown session or
                                            harness mismatch -> `applied:false`; no row is created).
                                            model/branch 1..64 chars, context_pct 0..100, cost_usd
                                            0..100000, permission_mode `default|plan|accept|bypass|
                                            other`, provider 1..40 of `[A-Za-z0-9._-]` (who serves the
                                            model, as omp names it); an invalid field is dropped, never a 400. It never
                                            changes holder, state or lease, is never persisted, and
                                            answers `{ok, session_id, applied, changed}`. Fires
                                            `session.status` `{session_id, harness}` only when the
                                            merged status changed. Rides `live-status` as `status`,
                                            re-validated under the non-loopback scrub floor.
                                            re-validated under the non-loopback scrub floor.
                                            CAPFIX — `status.capture:{state:"ok"|"refused"|"failed",
                                            reason?:"over_cap"|"timeout"|"error", bytes?, at?}` is the
                                            capture hook's content-free outcome for the session's
                                            newest capture attempt (a bad `state` drops the note, a
                                            bad `reason`/`bytes`/`at` is dropped alone, never a 400).
                                            `ok` is stored: it clears a refusal. In memory only;
                                            surfaced (the Conversation view footer), never a state input.
                                            `status.save:{state:"saved"|"behind", since?, copy}` says
                                            whether the agent still writes the session to its own file:
                                            `since` is the unix second of the first thing missing from
                                            it, `copy` whether kb keeps the rest. The same rules (a bad
                                            `state` drops the note, `saved` is stored and clears, memory
                                            only, never a state input). The session card's `live` lane
                                            carries it as `save`, and its `text` as a sentence, only
                                            while it is `behind`.
                                            `status.rate_limits:{five_hour?, seven_day?}`, each
                                            `{used_pct, resets_at}` (0..100, unix seconds no further
                                            ahead than the window is long), from Claude Code only: the
                                            plan of its login, not a fact of the session. It is kept
                                            apart (memory only, no session needed), never rides
                                            `live-status` or an event, and shows in
                                            `GET /api/usage-limits`.
                                            `event:"resend"` + `resent_event:
                                            "prompt"|"turn_end"|"blocked"`
                                            says a session's last event again
                                            to a daemon that restarted since,
                                            with its original `at` and the
                                            `detail` it had. It sets the row
                                            only where this run knows nothing
                                            as new: a beat that is as new or
                                            newer, an ended row, another
                                            harness or a turn silent for 8 h
                                            answers `applied:false`. It
                                            replaces the row a terminal's
                                            attestation made and keeps its
                                            terminal. No message goes out, no
                                            wait ends, no device is told.
                                            Answers `{ok, session_id,
                                            applied}`; another `resent_event`
                                            is a 400, and so is `resend` on a
                                            daemon that does not know it.
                                            Daemon-wide, NOT `{kb}`-scoped (a
                                            beat arrives before any capture
                                            exists to attribute it to).
                                            Storage is NOTHING — an in-memory
                                            registry (LF-7), 7-day TTL, capped
                                            at 4096 sessions. Fires
                                            `session.state` SSE only when the
                                            derived view `(state, blocked)`,
                                            the pending-request fingerprint
                                            or the open questions
                                            actually CHANGE (never per beat,
                                            #24); the payload is
                                            `{session_id, harness, state,
                                            holder, project, since_unix,
                                            blocked, blocked_tool?,
                                            request_kind?, asked_unix?,
                                            asks_unsure?, stopped?,
                                            agents_working?, resent?}`, never
                                            free text. `asked_unix` (blocked
                                            only) is when the shown question
                                            was asked and tells one question
                                            from the next; `asks_unsure` and
                                            `stopped` are as on
                                            `live-status`. `resent` is `true` when
                                            a session said it again after a
                                            restart: not news, and
                                            `[webhooks]` leaves it out.
                                            `agents_working` is
                                            `true` while a turn ended with
                                            background agents still reported
                                            (no count), and a change of it
                                            fires the event too. `blocked` means
                                            that a question is open now
                                            (ASKTRUTH; [live-sessions.md](live-sessions.md#blocked-on-you)).
                                            A `blocked` beat raises one, a
                                            `tool` beat keeps it. All of the
                                            next are optional, and a malformed
                                            one is dropped with the beat kept:
                                            `at_ms` (unix ms, when the hook
                                            started), `detail.agent` (a
                                            subagent, 1..128 of
                                            `[A-Za-z0-9_.:-]`; absent = the main
                                            thread), `detail.call` (the call that
                                            asks, 1..200 of the same set),
                                            `detail.confirm: true` on `blocked`
                                            (a notification of a question that
                                            was told of: it keeps that one and
                                            its start), `detail.scope:
                                            "call"|"agent"` on `unblocked` (ends
                                            the question of that call, or those
                                            of that agent; absent = all),
                                            `detail.stopped: true` on `turn_end`
                                            (a person stopped the turn). `prompt`
                                            and `turn_end` end the questions of
                                            the main thread (all of them outside
                                            a verified Claude terminal),
                                            `start` and `end` all. A `blocked`
                                            beat not newer than the end of its
                                            own call, heard within 10 s, asks
                                            nothing. A question also ends by a
                                            decision of `/api/dispatch/perm` and
                                            on the screen of a verified Claude
                                            terminal. On a `blocked`
                                            beat `detail.reason` is capped at
                                            120 chars and `detail.tool` is
                                            kept only as a plain token
                                            (`[A-Za-z0-9_.:-]`, 1..128); an
                                            invalid tool never rejects the
                                            beat. OL IDEA4 — a `tool` beat
                                            with `detail:{tool, phase:"start"}`
                                            (Claude `PreToolUse`, deduped
                                            hook-side) records the newest
                                            STARTED tool in memory: the name
                                            is reduced to a label (`mcp` for
                                            `mcp__…`, `unknown` outside
                                            `^[A-Za-z][A-Za-z0-9_.-]{0,31}$`)
                                            and the instant is capped at now;
                                            `start|prompt|turn_end|end` clear
                                            it, every other beat keeps it, and
                                            an older beat never replaces a
                                            newer one. No event is emitted for
                                            it and the SSE payload never
                                            carries it.
                                            AH7 — on `turn_end` ONLY,
                                            `detail.background` `{agent, shell,
                                            other}` (unsigned integers <= 99,
                                            counted by closed bucket; never a task
                                            id or description) is kept in memory for
                                            display; anything malformed is dropped
                                            silently, never a 400. Every other beat
                                            clears it, it never changes the derived
                                            state, and it is not in the
                                            `session.state` payload.
                                            On `turn_end` ONLY, `detail.failed`
                                            `{why: limit|server|other, until?}`
                                            says that the turn failed; absent for a
                                            normal end and for one that was
                                            interrupted. `until` (epoch seconds) is
                                            the end of a limit or an outage, when
                                            the harness was told it; one that is over or more
                                            than 8 days away is dropped, and an
                                            unknown `why` reads as `other`. Kept
                                            for the terminal of the session only
                                            (`go_on` of its row).
                                            GLANCE1 — on `blocked` ONLY,
                                            `detail.request` `{kind:
                                            permission|question|plan, tool?,
                                            asked_by? (<=64, a subagent's
                                            name), summary? (<=120), question?
                                            (<=240), options? (<=4 x <=80)}`
                                            and, on any beat, a top-level
                                            `first_prompt` (<=70, once) are
                                            kept in memory, flattened to one
                                            line and secrets-scrubbed; a token
                                            pattern that survives drops the
                                            WHOLE request/prompt (a malformed
                                            shape is dropped silently, never a
                                            400). A later `blocked` beat with
                                            no request keeps it; it goes with
                                            its question. A `status` beat may carry a
                                            top-level `title` (the harness's
                                            native session name). Unknown
                                            fields (body or `detail`) are
                                            ignored, so an older daemon
                                            answers 200. `session.state` also
                                            fires when only the request
                                            changes (a fingerprint) and then
                                            carries `request_kind?` (the enum
                                            word) and no text, and after a
                                            `POST /api/tell`, with nothing
                                            that says so.
                                            Response
                                            `{ok, session_id, state, holder,
                                            confidence}`. `auth_bearer` — see
                                            invariant #11's LSC amendment for
                                            why this lane is NOT
                                            loopback-only like `/presence`/
                                            `/{id}/live` above. CLI:
                                            `plugins/kb-memory/hooks/
                                            kb-beat.sh <harness> <event>`
                                            (fire-and-forget, hard 2s
                                            timeout, unconditional exit 0 —
                                            see
                                            docs/live-sessions.md).
POST /api/sessions/went-back                WAYS-LEFT — kb's omp extension says that the
                                            person went back in omp's session tree. omp
                                            writes nothing about it until the next
                                            message, and kb writes no row into the session
                                            file. Body `{session_id, leaf, last}`: the omp
                                            entry the conversation stands at now (`null`:
                                            before the first message) and the newest entry
                                            of the session at that moment; unknown keys
                                            are ignored, a body off this shape is 400.
                                            Answers `{taken}`: false for any other
                                            harness, a session that is not the VERIFIED
                                            binding of a terminal, and with terminals off.
                                            Two ids per session, no text, in memory only,
                                            64 sessions; it ends when the transcript holds
                                            a newer entry. Read by the terminal's live
                                            tail alone. Posture of `/sessions/writing`.
POST /api/sessions/writing                  LIVEWORDS — kb's omp extension reports
                                            the message omp is writing, which is in
                                            no transcript until it is finished. Body
                                            `{session_id, phase: "asking"|"writing"|
                                            "ended", began_ms?, age_ms?, blocks?:
                                            [{kind: "text"|"thinking", text,
                                            ended?}], cut?}`; unknown keys are
                                            ignored, a body off this shape is 400.
                                            Answers `{watched}`: whether somebody
                                            polled `/api/terms/{id}/conversation/tail`
                                            of the terminal this session is the
                                            VERIFIED binding of, within 10 s. False
                                            for any other harness, an unbound session
                                            and with terminals off; nothing is kept
                                            then, and the extension sends no text
                                            before it was told true. `blocks` hold the
                                            whole text so far each time: it is
                                            scrubbed as a whole, and the last word (or
                                            a private key without its end) is held
                                            back, because half of a secret matches no
                                            rule. `began_ms` is omp's own start time
                                            of the message, which tells when the
                                            transcript holds it. At most 200 KiB and
                                            64 blocks per message, 16 terminals; kept
                                            in memory only and dropped at `ended`, a
                                            `turn_end` or `end` beat, 15 s of silence,
                                            another session in the terminal, or when
                                            nobody looks. Read back by that one tail
                                            route and nothing else. `auth_bearer`,
                                            like `/api/sessions/beat`. No CLI verb.
GET  /api/sessions/live-status              LSC-2 — the merged cockpit read:
     [?state=&harness=&project=&limit=      every beat-tracked registry row
      &blocked=1]
                                            (`source:"hook"`,
                                            `confidence:"observed"`) PLUS a
                                            Tier-0 degraded layer rebuilt from
                                            recent captures with NO registry
                                            entry (`source:"capture"`,
                                            `confidence:"presumed"`), fanned
                                            out over `state.kbs` via
                                            `buffered_join` (#28) — so a
                                            freshly-restarted daemon is honest
                                            rather than empty. Beside the rows:
                                            `after_start: {looked, not_known}`,
                                            never filtered. `looked: false`: the
                                            programs were not asked yet how they
                                            stand, so nobody can say how many
                                            wait. `not_known`: sessions from
                                            before the daemon's start that may
                                            wait without kb knowing it. A reader
                                            that counts blocked rows must not
                                            take either for zero. A session known
                                            only from its program's own record
                                            is `confidence:"inferred"`, one only
                                            attested by the runner `presumed`.
                                            A row's `project`
                                            is the slug its capture has, or a
                                            capture made in its cwd (a session
                                            that was never captured), else the
                                            folder's name; `project=` takes that
                                            name, the folder's name or a project
                                            id. Ordered/capped
                                            server-side per lane
                                            (working+stalled
                                            most-recently-active-first,
                                            waiting longest-wait-first,
                                            cold+finished+presumed_ended
                                            newest-first); `limit` caps EACH
                                            lane independently. `auth_bearer`,
                                            deliberately NOT loopback-only
                                            (unlike `/presence`/`/{id}/live`
                                            above — see invariant #11's LSC
                                            amendment): a non-loopback caller
                                            gets the SAME rows through a
                                            forced-scrub floor (`cwd`
                                            collapsed to its basename,
                                            `last_line` and `detail_reason`
                                            secrets-scrubbed and re-capped, and
                                            `resume` rebuilt without `--cwd`)
                                            rather than a 403. Both texts are
                                            scrubbed at the beat too, so the
                                            loopback read carries no known
                                            secret shape either; a token that
                                            survives the scrub drops the field.
                                            A blocked row also carries
                                            `blocked_tool?`,
                                            `blocked_since_unix?` (when the
                                            question was asked, the same for its
                                            whole life), `asks_unsure?` (`true`:
                                            kb cannot see whether it still
                                            waits), `asks_more?` (how many more
                                            are open), and
                                            GLANCE1 `request?` (kind, tool?,
                                            asked_by?, summary?, question?, options?;
                                            re-scrubbed off loopback, dropped
                                            whole on a surviving token). Every
                                            row carries `name` (the one daemon
                                            ladder: the name a person gave,
                                            native beat title, kb
                                            title, first prompt, `<project> ·
                                            <id8>`) and `name_source`
                                            (`operator|native|derived|fallback`).
                                            A hook row whose
                                            session told the operator something
                                            carries `told?` `{text, at_unix}`
                                            (the last line of `POST /api/tell`;
                                            until the session ends, checked
                                            again off loopback). OL IDEA4:
                                            a quiet agent-held hook row also
                                            carries `last_tool?` (a label,
                                            never arguments) and
                                            `last_tool_at?` (unix seconds) —
                                            only when the state is `stalled`
                                            or `presumed_ended`, or `working`
                                            and silent >= 5 min; absent
                                            otherwise and on every Tier-0
                                            row. Started, not running. A
                                            non-loopback caller's scrub drops
                                            a `last_tool` that fails the
                                            label grammar.
                                            AH7 — a `waiting` hook row may also
                                            carry `background?` `{agent, shell,
                                            other}` (the work the harness reported
                                            still running at the turn end; a hint,
                                            never a state); it is absent on every
                                            other state and on every Tier-0 row. A
                                            non-loopback scrub drops an out-of-range
                                            value.
                                            A hook row may also carry `term?`
                                            (the kb-term terminal bound to this
                                            session, an opaque validated id);
                                            it is present only on the bound row
                                            while `[terminal] enabled`, and it
                                            survives the non-loopback
                                            forced-scrub floor because it is
                                            an opaque validated id (names no
                                            path and no host; grants nothing).
                                            A row may carry `place?`: where
                                            the session runs. `terminal` = the
                                            bound row; `inside` = in a kb terminal
                                            of which it is not the program
                                            (a helper an agent started there);
                                            `outside` = in none.
                                            For Claude and omp the terminal runner
                                            says which program holds the session
                                            now, so `place` is there for as long as
                                            the program runs, after a silent night
                                            and after a restart of kb, on a capture
                                            row too: a session that is held and has
                                            a capture is listed however old it is.
                                            The answer is shared for 5 s. A
                                            session silent for hours in its own
                                            terminal keeps `terminal` and `term`.
                                            Without one (an older runner, one that
                                            is down, a program it cannot tell) it
                                            is what the last beat said, and only
                                            while the state is working, stalled or
                                            waiting.
                                            Absent = it does not run or it is not
                                            known (`[terminal]` off, a claim
                                            younger than 20 s, a harness that does
                                            not pass the id on, today grok):
                                            a missing `term` alone never means
                                            "outside". Display only, no pid, no id
                                            and no path, also for a non-loopback
                                            caller.
                                            `?blocked=1|true|on` keeps only
                                            rows blocked on the operator
                                            (not `presumed_ended`) and skips
                                            the Tier-0 fan-out, so it is
                                            memory-only. `Cache-Control:
                                            no-store`. CLI: `kb sessions
                                            status` (this IS the default
                                            mode; `--local` is the
                                            direct-disk, every-harness twin).
GET  /api/sessions/live-touches            OL PRES1 — which files live agent
     [?project=…&project=…                  sessions are touching: per touch
      &max_age_secs=&harness=]              `{project, worktree?, rel,
                                            session_id, harness, state,
                                            age_secs, tool}` (`worktree` =
                                            a linked worktree's basename,
                                            absent for the main checkout;
                                            kb-live-touches/1), freshest
                                            first, 500 cap + `truncated`.
                                            `rel` is relative to a repo root
                                            the daemon never kept, so no
                                            absolute path can appear; the
                                            caller supplies no roots.
                                            `project` repeatable (max 32);
                                            `max_age_secs` default 900,
                                            clamped 60..3600. `auth_bearer`
                                            like `/live-status`, identical
                                            for loopback and bearer peers; a
                                            tokenless non-loopback request
                                            gets the ordinary 401.
                                            `Cache-Control: no-store`.
                                            Memory-only (a restart empties
                                            it); see docs/live-sessions.md.
# kb-term (SPA-only, [terminal] enabled=false)
GET  /api/terms                             SPA-only terminal relays
                                            (T11). Behind `[terminal]
                                            enabled = false` by
                                            default: a disabled daemon
                                            answers a bodiless 404 on
                                            every route below, so the
                                            tier is invisible. The gate
                                            runs in the handler (not
                                            middleware). Mutations: an
                                            exact `Origin` (absent fails
                                            closed; only the configured
                                            parent Origin or a
                                            same-host Origin passes,
                                            artifact-subdomain origins
                                            are refused) and an
                                            `X-Kb-Intent: terminal`
                                            header. Every GET (this
                                            list, `/{id}`, `/{id}/history`,
                                            `/{id}/grid`, media) uses
                                            one shared GET gate: a
                                            same-origin `fetch` sends no
                                            `Origin`, so `X-Kb-Intent:
                                            terminal` is REQUIRED, a
                                            present `Origin` must be
                                            exact, and a present
                                            `Sec-Fetch-Site` must be
                                            `same-origin` or `none`. The loopback bypass
                                            does NOT apply, and
                                            `Token`/`Legacy` callers are
                                            refused (see
                                            `[terminal] refuse_token_callers`
                                            in docs/configuration.md).
                                            Terminal ids are
                                            `[a-z0-9]{1,32}` (else
                                            400); every response carries
                                            `Cache-Control: no-store`.
                                            No CLI verb; agents never
                                            call these routes. These
                                            routes are NOT in
                                            docs/public-mirror/
                                            allowlist.txt and must
                                            never be. Architecture and
                                            the security model:
                                            docs/kb-term.md.
# Runner errors: a refusal of what the caller sent keeps the runner's own
# words. A failure on the host (`io`, `tap-timeout`, `tmux-*`, `internal`, an
# unknown code), and any message that names an absolute path, is answered with
# fixed words; the runner's text is in the daemon log.
GET    /api/terms                           Relay the runner's session
                                            list as `{"terms":[...],
                                            "max_terms":N,
                                            "live_count":N,
                                            "launch_renderers":[...],
                                            "fullscreen_harnesses":[...]}`
                                            (`restart_rev` is the number
                                            of `/api/terms/restart`,
                                            null when there is nothing
                                            to reopen;
                                            `max_terms`/`live_count`
                                            omitted on a malformed
                                            runner list;
                                            `launch_renderers` is the
                                            runner's `ping` capability
                                            list, e.g. `["classic",
                                            "fullscreen"]`, omitted
                                            when the runner predates
                                            it or the probe fails;
                                            `fullscreen_harnesses` are
                                            the harnesses it takes
                                            `fullscreen` for, e.g.
                                            `["claude", "omp"]`,
                                            omitted by a runner that
                                            takes it for Claude
                                            alone; the SPA offers the
                                            full-screen choice only
                                            for those). A full-screen
                                            Claude or omp row carries
                                            `renderer:"fullscreen"`;
                                            a classic row has no
                                            `renderer` key.
                                            `move_in: true` means that an
                                            idle session outside kb can be
                                            moved here (`[terminal]
                                            move_in` is on and the runner
                                            can do it); omitted otherwise.
                                            `file_delete: true` means that
                                            a file sent into a terminal can
                                            be deleted (`DELETE
                                            .../files/{name}`); omitted for
                                            a runner that cannot.
                                            `launch_look: true` means the
                                            runner takes a `look` at
                                            launch and later
                                            (`PUT .../look`); omitted by
                                            one that does not. A row has
                                            `look` (`light`|`dark`) once
                                            it was given one, and
                                            `look_follows: true` when kb
                                            started its program on a
                                            theme that follows it.
                                            `live_count` is
                                            the rows whose pane has not
                                            died, counted by the very
                                            function the launch cap uses,
                                            so `live_count >= max_terms`
                                            is exactly when a launch
                                            would be 429; `max_terms: 0`
                                            means launching is disabled.
                                            An older daemon omits both
                                            fields and the SPA then shows
                                            neither the "N of M" header
                                            note nor the at-cap caption.
                                            `session_hint {session_id,
                                            via:"cwd"}` is a derived
                                            folder-match guess on unbound
                                            rows, never verified, never
                                            persisted. A row whose size
                                            the web owns carries
                                            `grid_browser {id, here}`
                                            when the browser that took
                                            it named itself
                                            (`X-Kb-Browser`: 8..32 of
                                            a-z0-9, on `/ticket` and
                                            `/take-size`): compare the
                                            id with your own; `here`
                                            is false 60 s after its
                                            last socket closed.
                                            `when_done` counts the
                                            messages marked "send when
                                            done" for it that are not
                                            settled; absent for none.
                                            `go_on` `{on, stop?: {why:
                                            limit|server|other,
                                            at_unix, until_unix?,
                                            next_unix?, tries}}`:
                                            whether it goes on by
                                            itself, and the turn that
                                            failed last while none
                                            began since; absent for
                                            neither. `project` is the project of
                                            its folder: a declared
                                            `[projects.*]` that covers the MAIN
                                            folder of its repository, else the
                                            name of that main folder, else the
                                            slug a capture made there has;
                                            outside git the name of the folder.
                                            So a terminal in a copy stands under
                                            its repository from the start.
                                            Absent, only the folder is known.
                                            `project_slug` is the name of that
                                            project's board and prompt queue (it
                                            differs for a declared project that
                                            is not called like its folder).
                                            `place` `{main, root?, copy?,
                                            branch?}` is what git says of the
                                            folder: its main folder (`null`: in
                                            no repository), the top folder of
                                            the copy it is in, the name of the
                                            copy (absent in the main folder) and
                                            the branch. The runner asks git at
                                            the start and again, behind a list,
                                            once the answer is 5 minutes old;
                                            `place` is absent while nobody could
                                            say and from an older runner.
                                            `group`,
                                            `group_name`, `group_by`
                                            (`you|command|inherited`),
                                            `group_harness?` and
                                            `group_at_unix` say in which
                                            open named group it stands
                                            and who put it there; all
                                            absent when it stands under
                                            its project. `group_alone`
                                            is there (`true`) while that
                                            group gets no heading: an
                                            agent made it, nobody kept
                                            it and nothing else stands
                                            in it. `order_id`,
                                            `order_since_unix`,
                                            `order_at?` and `order_fixed`
                                            are the operator's own order:
                                            the chain of terminals that
                                            go on from one another, when
                                            its first one started, its
                                            place in the one sequence of
                                            all, and whether its project
                                            or group stands still.
                                            `order_block?`: the place of
                                            that project or group among
                                            all of them, absent while
                                            nobody moved one. No
                                            `order_at`: no place yet; no
                                            `order_fixed`: the order
                                            cannot be read.
                                            Each row is the generated
                                            `TermItem` (the runner's
                                            facts, plus `session_id`,
                                            `state`, `blocked`,
                                            `session_hint`, always
                                            present). Every runner fact
                                            is nullable: a stale holder
                                            (socket on disk, nothing
                                            answering) is `{id,
                                            stale:true}` with every
                                            fact `null`, and a client
                                            must show it as ended, never
                                            invent a value. `harness` and
                                            `renderer` are plain strings
                                            (a newer runner may report
                                            one this daemon does not
                                            know). A row that does not
                                            parse is left out and
                                            counted in `dropped_rows`
                                            (omitted when 0).
                                            `clones` (omitted when 0)
                                            counts the repositories that
                                            are fetched or failed and not
                                            yet closed. A row says
                                            `first_message:true` while the
                                            first message of a fetched
                                            repository waits for it: `POST
                                            /api/terms/{id}/first-message`
                                            hands it out once.
                                            The shared
                                            goldens are
                                            `tests/fixtures/terms-list-v1.json`.
                                            A row also carries `label`
                                            (string or `null`), `pinned`
                                            (bool) and `title` (string or
                                            `null`: the title the program
                                            set on its own terminal,
                                            cleaned, at most 120
                                            characters, `null` when there
                                            is none or it is the
                                            machine's host name). All
                                            three keys are ABSENT when
                                            they are not known: an older
                                            runner, or a stale row. They
                                            pass through as the runner
                                            sends them and are not part
                                            of the generated `TermItem`.
POST   /api/terms                           Launch: body `{harness,
                                            resume_sid?, handoff_from?,
                                            cwd?, cols?, rows?,
                                            renderer?, rules?, model?,
                                            look?, own_theme?, group?,
                                            started_from?, way_from?,
                                            second_copy?, place_of?}`.
                                            `way_from` `{session_id,
                                            turn_id?, request}` opens
                                            another way of a conversation
                                            of claude or omp: a copy up to
                                            just before the message
                                            `turn_id`, or all of it. It
                                            excludes `resume_sid`,
                                            `handoff_from`,
                                            `started_from` and `model`
                                            (400), and `cwd` defaults to
                                            that of the conversation.
                                            `request` (8 to 64 of
                                            `A-Za-z0-9._:-`) names the
                                            press: sent again it answers
                                            200 with the same terminal.
                                            The answer has `way`
                                            (`TermWayMade`). When it is
                                            not possible: 409
                                            `urn:kb:errors:no-way`, as
                                            below.
                                            `started_from` is the session this new one
                                            is started from: it takes over nothing of
                                            it, kb writes down which came from which.
                                            A plain token; with `resume_sid` or
                                            `handoff_from` 400. Kept by the daemon,
                                            never sent to the runner.
                                            `group` is the id of the
                                            named group it starts in
                                            (`/api/groups`; 400 when it
                                            is no id). Without it, one
                                            that goes on from a session
                                            (`resume_sid`,
                                            `handoff_from`) starts where
                                            that one stands, and any
                                            other by its project. When
                                            the place could not be saved
                                            the terminal starts all the
                                            same and the answer has
                                            `group_not_saved: true`.
                                            `place_of` is the id of a
                                            terminal (400 when it is
                                            none), for a start that names
                                            no session: the new one takes
                                            its place in the list, or
                                            stands next to it while it
                                            runs (`/api/terms/order`).
                                            One kb does not know changes
                                            nothing. Never sent to the
                                            runner.
                                            A start with `resume_sid` or
                                            `handoff_from` that would put a
                                            second program on a session
                                            that runs is 409
                                            `urn:kb:errors:session-running`
                                            with `reason` `outside`,
                                            `inside` or `unknown` and one
                                            sentence to show as it is ("It
                                            still runs outside kb. End it
                                            there first."); nothing is
                                            started. The runner is asked
                                            anew each time, and a start of
                                            the same session in the last
                                            two minutes counts too, a
                                            dispatch `resume` included,
                                            until its terminal is over or
                                            on another session.
                                            `second_copy: true` ("Go on
                                            here anyway") passes it, and
                                            nothing else does. A handoff
                                            to another harness is a new
                                            session and is not refused.
                                            Neither is `way_from` for the
                                            conversation it leaves: it opens
                                            a copy that kb makes for it,
                                            never one that a program has.
                                            When the runner cannot answer,
                                            the last beats decide, as for
                                            `place` above.
                                            `look` is `"light"` or
                                            `"dark"`, how the page shows
                                            terminals (400 otherwise). A
                                            launch without it takes what
                                            a page said last since kb
                                            started, or none. Claude and
                                            omp then start on a theme
                                            that follows the terminal,
                                            for that session only;
                                            `own_theme: true` leaves them
                                            on their own setting. A
                                            runner that predates it is
                                            not told, and the launch is
                                            as before (`launch_look` on
                                            the list).
                                            `model` is one name as the tool
                                            takes it after `--model` (<= 120
                                            characters, no spaces, never
                                            an option), for a fresh
                                            session of Claude, Codex,
                                            Grok or omp (400 otherwise);
                                            a runner that predates it
                                            answers 409
                                            `urn:kb:errors:terminal-model-unsupported`.
                                            `rules: false` starts
                                            without the operator's
                                            rules for new sessions
                                            (`/api/term-rules`), which
                                            otherwise go with every
                                            launch of Claude and omp;
                                            their text is never in
                                            this body. `renderer`
                                            is `"classic"` (the
                                            default, forwarded as
                                            absent) or `"fullscreen"`
                                            (the harness's own
                                            full-screen renderer):
                                            Claude and omp only, and
                                            for Claude never with
                                            `handoff_from` (400), any
                                            other value is 400, and a
                                            runner that predates it,
                                            or takes it for Claude
                                            alone, answers 409
                                            problem type
                                            `urn:kb:errors:terminal-renderer-unsupported`.
                                            `harness` must be
                                            one of the six known
                                            harnesses; `resume_sid`/
                                            `cwd` are non-empty, <= 512
                                            bytes, no control chars;
                                            `cwd` is absolute. `cwd`
                                            defaults to `/`; `cols`/
                                            `rows` default to the
                                            runner's own 120x40 when
                                            omitted (the relay sends
                                            `null` so the runner's
                                            default applies).
                                            `handoff_from` is the source
                                            session id of a cross-harness
                                            handoff (the pane runs `kb
                                            sessions handoff <id> --to
                                            <harness> --transplant
                                            --launch --cwd <cwd>`, see
                                            docs/kb-term.md): a plain
                                            token (<= 128 bytes, first
                                            char alphanumeric, rest
                                            alphanumeric or `.` `_` `:`
                                            `-`), `harness` must be
                                            `claude` or `omp` (400 "handoff
                                            targets claude or omp"), it
                                            excludes `resume_sid` (400),
                                            and `cwd` is then required and
                                            absolute (400). An invalid
                                            token is 400 too; nothing
                                            reaches the runner on a 400.
                                            201 with the runner's reply.
                                            Cap (HUBGUARD): the
                                            runner's own `list` is
                                            counted (rows whose pane
                                            died do not count) and the
                                            spawn runs under ONE
                                            daemon-side lock, so
                                            concurrent launches cannot
                                            both pass. At or over
                                            `[terminal] max_terms`
                                            (default 8; `0` refuses
                                            every launch) the answer is
                                            429 problem type
                                            `urn:kb:errors:terminal-cap`
                                            and nothing reaches the
                                            runner; a runner error on
                                            the pre-count fails closed.
                                            The gate runs first and
                                            unchanged. Every attempt
                                            that passed the gate writes
                                            one audit log line (harness,
                                            last cwd component, resume
                                            sid, identity, outcome;
                                            never prompt or handoff
                                            text, never the full cwd).
GET    /api/terms/way                       What another way and going back
       ?session_id=&turn_id=                would do at one message, and why
                                            not (`TermWayPlan`; terminal
                                            read gate). Without `turn_id`
                                            the end of the conversation.
                                            `n` is the message's own
                                            number and `after` how many of
                                            the person's messages follow;
                                            both absent when kb does not
                                            have it. `changed_files` are
                                            those kb knows of, so at least
                                            these. `no_way` and `no_back`:
                                            `{why, words, term?}`, the one
                                            reason and its sentence.
POST   /api/terms/{id}/go-back              Open a copy that ends before
                                            the message in the SAME
                                            terminal. Body `{session_id,
                                            turn_id, request}`; the session
                                            must be the one that is open
                                            in it. Terminal-tier gate. 202
                                            with a `TermWayStep` in state
                                            `planned`: it was typed, and
                                            nobody has said yet that it
                                            began. 409
                                            `urn:kb:errors:no-way` with
                                            `detail` (the sentence) and
                                            `reason` (`TermWayWhy`) when
                                            anything in the terminal could
                                            be lost, or kb cannot tell;
                                            503 with the same shape when
                                            the runner does not answer.
                                            Nothing is changed then. The
                                            same `request` again answers
                                            how that one stands.
POST   /api/terms/{id}/return               Open another way of the same
                                            conversation here, the earlier
                                            one above all. Body
                                            `{session_id, request}`, the
                                            session to open. 400 when it is
                                            no way of the one in the
                                            terminal; 409 `open-elsewhere`
                                            when another program has it
                                            open, with `term` when that is
                                            a terminal of kb. Else as
                                            go-back; it makes no link.
GET    /api/terms/{id}/way                  How the last change of this
                                            terminal's conversation stands
                                            (`TermWayStep`; read gate).
                                            `state` is `planned`, `opened`
                                            or `failed`; `opened` only by
                                            the verified start of the
                                            expected session. `turn_id`
                                            is the message the act was at,
                                            absent for a return and after
                                            a restart of the daemon.
                                            For a new session at the first
                                            message there is a step once it
                                            began.
                                            `fresh`: nothing was sent in
                                            the new session yet. `no` says
                                            what the person can know
                                            meanwhile: `slow` after 20 s,
                                            `asks-at-start`,
                                            `other-session`. 404 when kb
                                            changed none.
POST   /api/terms/{id}/ticket               Mint a single-use
                                            WebSocket ticket: the runner
                                            must have terminal `id` (else
                                            404, nothing minted). Returns
                                            `{"ticket","expires_in",
                                            "term"}` — the ticket exists
                                            ONLY in this body (T12's WS
                                            client carries it in the
                                            upgrade query; it is never
                                            logged). [terminal]
                                            `ticket_ttl_secs` (30s
                                            default, clamped 1..=120),
                                            bound to the terminal and the
                                            caller; consumed once at
                                            the upgrade.
POST   /api/terms/{id}/upload               Phone Drive: store one
                                            picture and answer its path.
                                            Raw body (NOT multipart),
                                            `Content-Type` one of
                                            `image/png`, `image/jpeg`,
                                            `image/gif`, `image/webp`
                                            (else 415), at most 8 MiB
                                            (else 413; the limit is
                                            enforced twice, by the body
                                            extractor and by the
                                            handler). Same terminal-tier
                                            gate as every POST above
                                            (exact Origin, intent
                                            header, no loopback bypass);
                                            the bytes are NOT scrubbed
                                            and never leave the gate.
                                            The runner sniffs the bytes
                                            (PNG/JPEG/GIF/WebP magic
                                            only, never SVG, HTML, PDF
                                            or text; a declared type
                                            that disagrees is 415),
                                            names the file by its
                                            sha256 inside the session's
                                            own upload directory (mode
                                            0700, tmpfs, removed with
                                            the session, kept while it is
                                            paused; at most 256 files (an
                                            older runner: 64) / 128 MiB per
                                            session, else 413 naming the
                                            quota;
                                            an identical picture is a
                                            success without a rewrite)
                                            and returns `{"path",
                                            "bytes","mime","sha256"}`,
                                            an absolute path with no
                                            spaces. kb persists no
                                            pixels on this door (any
                                            file: see `/files`). The SPA pastes the
                                            path, never Enter. Unknown
                                            session 404.
POST   /api/terms/{id}/files                Upload ANY file into the
                                            terminal's working area (and
                                            into kb when `[terminal.files]
                                            kb` is set). Raw body (NOT
                                            multipart); query
                                            `?name=<url-encoded file name>`
                                            (required, 1-255 bytes, no NUL)
                                            and optional `&index=1` (inline
                                            text content into the kb
                                            stub) and `&keep=0` (the
                                            terminal only, no kb copy;
                                            absent or `1` keeps one; any
                                            other value is 400).
                                            `Content-Length` is
                                            required (400 without it,
                                            400 for 0 bytes); more than
                                            32 MiB is 413 before any body
                                            byte is read. The request
                                            `Content-Type` is only a hint
                                            forwarded to the runner and is
                                            never echoed or served; a
                                            picture type is not checked
                                            against the bytes here (an SVG, a
                                            HEIC or a misnamed picture
                                            goes through). The body
                                            is streamed to the runner in
                                            chunks of at most 8 MiB (never
                                            buffered whole); a short or
                                            long body, a client abort or
                                            any runner error aborts the
                                            runner upload and stores
                                            nothing. The session's `up/`
                                            area holds at most 128 MiB and
                                            256 files (an older runner: 64),
                                            with at most 4 uploads open at
                                            once: past any of them is 413
                                            `urn:kb:errors:terminal-upload-quota`,
                                            with the runner's sentence as
                                            `detail`. A paused terminal
                                            keeps its files (an older
                                            runner drops them).
                                            Runner down 503, unreadable
                                            reply 502. Same terminal-tier
                                            gate as every POST above
                                            (no loopback bypass). Answers
                                            (`Cache-Control: no-store`,
                                            `X-Content-Type-Options:
                                            nosniff`) `{"path","name",
                                            "bytes","kind","sha256",
                                            "mime","kb"}`: `path` is the
                                            runner's absolute path to
                                            paste; `mime` is the runner's
                                            sniffed type for a picture and
                                            null otherwise; `kb` is
                                            `{"status":"stored"|"skipped"|
                                            "failed","reason","id",
                                            "stub_rel","created",
                                            "inlined"}` (`skipped`
                                            reasons `not-configured`,
                                            `not-asked` (`keep=0`) and
                                            `quota`; a kb-side failure
                                            never fails the upload). The
                                            kb copy records the session
                                            verified in the terminal at
                                            that moment, never a
                                            working-folder guess or a
                                            value the client sent.
POST   /api/terms/{id}/files/keep           Keep a file of the working
                                            area in the files corpus
                                            (`[terminal.files] kb`; unset
                                            is 409 `terminal-files-not-
                                            configured`, checked before
                                            the runner is dialled). JSON
                                            body (at most 4 KiB, unknown
                                            fields refused) `{"path",
                                            "root":"cwd"|"up","index":
                                            0|1|bool}`; `path` is required.
                                            The file is read from the
                                            runner in chunks of at most
                                            8 MiB into the same spool and
                                            store as an upload: over 32 MiB
                                            is 413, empty is 400, a file
                                            that changes mid-read is 409
                                            `terminal-file-changed`, quota
                                            413 `terminal-upload-quota`,
                                            not-a-file 422, outside-root
                                            403, runner down 503. Content
                                            is NOT indexed unless
                                            `index` is on (default off);
                                            then the inlined text is
                                            HTML-escaped and secrets-
                                            scrubbed. Answer `{"name",
                                            "bytes","sha256","kb":{...}}`
                                            with `kb.id` the artifact id.
                                            The kept page records the
                                            session verified in the
                                            terminal, never a guess.
                                            Terminal-tier POST gate.
DELETE /api/terms/{id}/files/{name}         Delete one file that was sent into
                                            a terminal, and its copy in kb.
                                            `name` is the stored name, as
                                            `/ls?root=up` lists it, never a
                                            path (400). Runner op
                                            `upload_remove`: only a terminal
                                            that runs and only its own upload
                                            folder; a paused or ended terminal,
                                            and a file that is not there, are
                                            404 and nothing changes. Answer
                                            `{"name","kb"}`; `kb` is `removed`,
                                            `none` (there was no copy),
                                            `needed` (a link, a reading list, a
                                            comment file, or another file of
                                            this terminal with the same bytes
                                            needs it, so it stays) or `failed`
                                            (it could not be deleted, or it
                                            could not be known whether
                                            something needs it, so it stays).
                                            Another terminal's copy is never
                                            touched. No undo, no event. 422 not
                                            a regular file, 501
                                            `terminal-runner-too-old`, 503
                                            runner down.
                                            `Cache-Control: no-store`.
                                            Terminal-tier gate, as a POST.
POST   /api/terms/files/keep                Keep a document a session made and
                                            left in its folder (the card's
                                            `files.left`), also when the session
                                            has ended. JSON body (at most 4 KiB,
                                            unknown fields refused)
                                            `{"session_id","path"}`; `path` must be
                                            on that list, else 404. The folder
                                            comes from the capture, never from the
                                            caller. The runner reads the file
                                            (op `fs_doc`: `.md`, `.markdown`,
                                            `.html`, `.htm`, at most 8 MiB) with
                                            the containment and hard denies of
                                            `/file`. Stored as it is, as a
                                            document that reads and is searched,
                                            at `kept/<session>/<name>-<hash>.md`
                                            or `.html`; keeping it again replaces
                                            it, and its versions show the change.
                                            422 `terminal-keep-secret` when the
                                            secrets scrub finds anything (nothing
                                            is written); 404 when it is gone; 409
                                            `terminal-files-not-configured`; 413
                                            too large or `terminal-upload-quota`;
                                            501 `terminal-runner-too-old`. Answer
                                            `{"kb","source_relative","at"}`.
                                            Terminal-tier POST gate.
GET    /api/terms/files/kept                List the files kept in the files
                                            corpus, newest first. Query
                                            `?limit=` (1-200, default 50)
                                            and an opaque `?cursor=`.
                                            `?term=<id>`: only the files of
                                            that terminal, running or not,
                                            looked for among the newest
                                            100,000 rows; 400 for what is no
                                            terminal id.
                                            `gate_read`. Answer `{"items":
                                            [{"id","name","size","kept_at",
                                            "term_id","session_id","mime",
                                            "sha256","stub_rel",
                                            "indexed"}],
                                            "next_cursor","kb"}`
                                            plus `"truncated": true` (absent
                                            otherwise) on every page when
                                            only the newest 1000 rows (with
                                            `term` 100,000) were walked
                                            (`next_cursor` is `null` on
                                            the last page; `term_id` and
                                            `mime` may be `null`;
                                            `session_id` is absent when no
                                            session was verified at the
                                            time or the file is older than
                                            this field). Rows
                                            are the files corpus's
                                            `upload` stubs, ordered by
                                            the stub's mtime (`kept_at`)
                                            then id; a stub that is not
                                            a well-formed kb file stub
                                            is skipped, never a 500, and
                                            so is one whose original
                                            `.kbblob` is gone or
                                            ambiguous. The same bytes kept
                                            under another ending make two
                                            originals for one stub: the one
                                            with the ending of the stub's
                                            own name is
                                            taken, here and by the
                                            download; if neither fits it is
                                            ambiguous. No
                                            blob byte is read or hashed
                                            for the list. A `limit`
                                            outside 1-200 or an invalid
                                            `cursor` is 400. No files
                                            corpus: 409
                                            `urn:kb:errors:terminal-files-not-configured`
                                            (the runner is not dialled);
                                            a corpus that cannot be
                                            listed or read: 500
                                            `urn:kb:errors:terminal-kept-list-failed`.
                                            `Cache-Control: no-store`.
GET    /api/terms/{id}/kept/{artifact_id}   Download the verbatim original
                                            of a file kept in the files
                                            corpus. `gate_read`. The path
                                            is derived only from the
                                            artifact id (a file stub of the
                                            configured files corpus whose
                                            blob matches its recorded
                                            sha-256); anything else is one
                                            identical 404. Always
                                            `application/octet-stream`,
                                            `Content-Disposition:
                                            attachment`, nosniff, no-store.
GET    /api/terms/{id}/ls                   List one directory of the
                                            terminal's working area.
                                            Query `?path=` (relative to the
                                            root, or absolute and then under
                                            it; default the root itself) and
                                            `&root=cwd|up|browse:<n>`
                                            (default `cwd`:
                                            the directory the session was
                                            LAUNCHED in, as recorded at
                                            launch; `up`: the session's
                                            upload area; `browse:<n>`: the
                                            n-th operator-configured
                                            `[terminal.files] browse_roots`
                                            entry, an index past the list is
                                            404 `urn:kb:errors:terminal-unknown-root`
                                            with the runner not dialled; a
                                            path on the runner's hard deny
                                            list, namely `.env*` and `*.env`
                                            files, key material and
                                            `objects` below `.git`, is
                                            403 `urn:kb:errors:terminal-denied`
                                            on every root but `up`, and so is
                                            a browse root whose real path
                                            has a `.ssh` or `.git` component;
                                            a runner too old to know the key
                                            answers a browse request 501
                                            `urn:kb:errors:terminal-runner-too-old`,
                                            only for the old runner's own
                                            two messages, any other
                                            runner `bad-request` stays 400).
                                            Answers
                                            `{"root","dir","entries":[{
                                            "name","kind":"file"|"dir",
                                            "bytes","mtime_unix","hidden"}],
                                            "truncated","skipped"}` plus,
                                            only when extra roots are
                                            configured, `"browse_roots":[{
                                            "index","label"}]` (the basename
                                            of each root, never its path):
                                            directories first, then files,
                                            each bytewise by name; at most
                                            500 entries and `truncated:true`
                                            when more existed; `skipped`
                                            counts what is left out
                                            (symlinks, fifos, sockets,
                                            devices, names that are not
                                            valid UTF-8 or carry control
                                            characters). Regular files and
                                            directories only. Containment
                                            is the kernel's (`openat2` with
                                            `RESOLVE_BENEATH`, no symlink
                                            ever followed, inside the root
                                            either): a path that climbs out
                                            or names another root is 403
                                            `urn:kb:errors:terminal-outside-root`,
                                            a symlink/fifo/socket/device or a
                                            file where a directory was
                                            wanted is 422
                                            `urn:kb:errors:terminal-not-a-file`,
                                            a missing path 404, a file the
                                            kernel keeps answering "try again"
                                            for (another process holds a lease
                                            on it) is 409
                                            `urn:kb:errors:terminal-conflict`.
                                            `path` over 4096 bytes, with a
                                            NUL, or a `root` other than
                                            `cwd`/`up`/
                                            `browse:<n>` is
                                            400 and the runner is not
                                            dialled. Terminal-tier read gate
                                            (`gate_read`: the
                                            `X-Kb-Intent: terminal` header
                                            is REQUIRED, exact Origin when
                                            present, no token callers, no
                                            loopback bypass). Runner down
                                            503. `Cache-Control: no-store`.
                                            `&recent=1` (FILERECENT) swaps
                                            the listing for the files the
                                            agent wrote: a depth-3 walk of
                                            the launch directory, newest
                                            first, only regular files with
                                            an mtime at or after the
                                            terminal's start, skipping
                                            `.git`, `node_modules` and
                                            `target`, with the same hard
                                            denies and containment, at most
                                            500 entries and `truncated`.
                                            Answers `{"since_unix",
                                            "entries":[{"path","name",
                                            "bytes","mtime_unix"}],
                                            "truncated","skipped"}`. `recent`
                                            must be exactly `1` and takes no
                                            `path` and no root other than
                                            `cwd`, else 400 with the runner
                                            not dialled. A runner that
                                            predates the op answers 501
                                            `urn:kb:errors:terminal-runner-too-old`.
GET    /api/terms/{id}/file                 Download one regular file of the
                                            working area. Same query and
                                            gate as `/ls` (`path` is
                                            required). The answer is ALWAYS
                                            `Content-Type:
                                            application/octet-stream`,
                                            `Content-Disposition: attachment;
                                            filename="<ascii>";
                                            filename*=UTF-8''<pct>` (the
                                            final path component, with
                                            separators, controls, quotes
                                            and backslashes removed, at most
                                            120 bytes, `download` when
                                            nothing is left),
                                            `X-Content-Type-Options:
                                            nosniff`, `Cache-Control:
                                            no-store` and `Content-Length`:
                                            never inline, never a sniffed or
                                            sender-chosen type, so a
                                            downloaded `.html` cannot render
                                            on the kb origin. Per-file cap
                                            32 MiB (the same as an upload):
                                            a larger file is 413 before any
                                            byte. The body is streamed from
                                            the runner one chunk of at most
                                            8 MiB at a time (never buffered
                                            whole); if a chunk fails or the
                                            file changes mid-transfer the
                                            body ends short of its
                                            `Content-Length`. The browser
                                            cannot send the intent header
                                            on a plain `<a download>`
                                            navigation: the SPA calls
                                            `fetch(url, {headers:
                                            {"X-Kb-Intent":"terminal"}})`,
                                            takes `await r.blob()` and saves
                                            it through an object-URL anchor
                                            with `download`. Errors as for
                                            `/ls`; a directory is
                                            422 not-a-file.
GET    /api/terms/{id}/changes              The files that changed in the
                                            terminal's launch directory,
                                            without their text (Review
                                            changes). Query
                                            `?base=head|branch` and `?copy=`:
                                            `head` (the default) is the
                                            work tree and the index
                                            against HEAD; `branch` is the
                                            same against the merge base
                                            with the default branch
                                            (`origin/HEAD`, else `main`,
                                            else `master`). Untracked
                                            files count, ignored ones do
                                            not. Gate, git rules, deadline
                                            and deny list are those of
                                            `/diff` below (runner op
                                            `fs_changes`). Answer: 200
                                            `{"state","base_label","files",
                                            "more","unnamed","truncated"}`
                                            with `state` one of `listed`,
                                            `not-a-repo`, `no-git`,
                                            `no-base` (`branch`: no
                                            default branch, or nothing in
                                            common with it), `on-base`
                                            (`branch`: HEAD is on the
                                            default branch) and
                                            `runner-too-old`. A file is
                                            `{"path","status","added",
                                            "removed","binary","count"?,
                                            "stamp"}`: `path` relative to
                                            the launch directory; `status`
                                            `added`, `modified`, `deleted`
                                            or `untracked` (a renamed file
                                            is one deleted and one added);
                                            the counts are null where
                                            there are none; `stamp` is
                                            another text once the file was
                                            written again. A new folder
                                            with more than 50 files is one
                                            entry whose `path` ends in `/`
                                            and whose `count` says how
                                            many; `count` 0 is a git
                                            repository of its own. At most
                                            500 entries: `more` counts the
                                            rest. `unnamed` counts the
                                            changed files that are not
                                            named: those of the deny list
                                            and names that are not plain
                                            text. `truncated`: git listed
                                            more than is read, so the
                                            counts are too low.
                                            `copy` is the `id` of a copy from
                                            `/copies` below: its folder is read
                                            instead, under the same rules. 404
                                            when git does not list it (any
                                            more) or its folder is none of this
                                            repository; any other shape is 400.
                                            `place`? says which folder was read:
                                            `{"folder","name","main","branch",
                                            "commits","default_branch",
                                            "compare_with"?,"own_copy"?}`, where
                                            `commits` are those of the branch
                                            that no default branch has (local or
                                            the remote's), and for the default
                                            branch itself those the remote's
                                            does not have; null when that is not
                                            known and for a default branch
                                            without a remote. `compare_with` is
                                            there for another branch when
                                            `commits` is above 0: the default
                                            branch to compare it with, `main` or
                                            the remote's (`origin/main`),
                                            whichever is nearer. `own_copy`,
                                            `{"main_branch"?,"remote"}`, is there
                                            for the terminal's own folder when that
                                            is a copy in the place where kb makes
                                            them: the branch the main folder is on
                                            and whether there is a remote.
                                            `place` is
                                            absent outside git, when git did not
                                            say, and from an older runner.
                                            `Cache-Control: no-store`.
GET    /api/terms/{id}/copies               The copies (git worktrees) of the
                                            repository the terminal's launch
                                            directory is in, its main folder
                                            among them; no query. 200
                                            `{"state","copies","more","sub"?}`
                                            with `state` one of `listed`,
                                            `not-a-repo`, `no-git` and
                                            `runner-too-old`. A copy is
                                            `{"id","name","folder","main",
                                            "own","branch","committed_at"}`:
                                            `id` is opaque and is what
                                            `/changes` and `/diff` take, `own`
                                            is the one the terminal started in,
                                            `branch` is null when it is on none,
                                            `committed_at` (unix seconds of its
                                            last commit) is null when not known.
                                            Its own comes first, then the main
                                            folder, then the newest commit. At
                                            most 500, `more` counts the rest. A
                                            folder that was deleted by hand is
                                            left out. `sub`: where in its copy
                                            the terminal started. It does not
                                            say which copy a session worked in:
                                            that is not known. Same gate, git
                                            rules and deadline as `/changes`
                                            (runner op `fs_copies`).
                                            `Cache-Control: no-store`.
GET    /api/terms/{id}/diff                 The working-tree diff of ONE
                                            file of the terminal's launch
                                            directory against HEAD (the
                                            Changes tab's per-file view).
                                            Query `?path=` (required,
                                            relative to the launch
                                            directory or absolute under it,
                                            at most 4096 bytes, no NUL)
                                            and optionally
                                            `?base=head|branch` and `?copy=`, as
                                            in `/changes` above. Without a
                                            `base` an untracked file is
                                            the state `untracked`; with
                                            one its whole text is the
                                            diff. `base=branch` can also
                                            answer `no-base`.
                                            There is no `root` and any
                                            other parameter is 400, so
                                            only the launch directory, or the
                                            copy that was named, is
                                            diffed. `gate_read` is the
                                            first statement (tier enabled
                                            else a bodiless 404, the
                                            `X-Kb-Intent: terminal` header,
                                            exact-if-present Origin,
                                            `Sec-Fetch-Site` same-origin/
                                            none, no token callers, no
                                            loopback bypass); a refused or
                                            malformed request never dials
                                            the runner. Relays the runner
                                            op `fs_diff`. Expected states
                                            are 200 `{"state","diff"?,
                                            "bytes","truncated"}` with
                                            `state` one of `diff` (`diff`
                                            is the unified text), `clean`
                                            (tracked, unchanged),
                                            `untracked`, `binary`,
                                            `too-large` (the diff exceeds
                                            256 KiB: no body, `truncated:
                                            true`), `not-a-repo`, `no-git`
                                            (git is not on the runner's
                                            PATH), `path-not-found` and
                                            `runner-too-old` (see below).
                                            A deleted tracked file is a
                                            `diff`; a repo with no commit
                                            yet diffs the staged state.
                                            Refusals, all before git runs:
                                            403 `urn:kb:errors:terminal-outside-root`
                                            (a `..` component or a path
                                            outside the launch directory),
                                            403 `urn:kb:errors:terminal-denied`
                                            (the runner's hard deny list:
                                            `.env*` and `*.env` files, key
                                            material, `objects` below
                                            `.git`; see
                                            docs/configuration.md
                                            `[terminal.files]`; it also
                                            wins when the name covers a
                                            set that includes a denied
                                            file), 422
                                            `urn:kb:errors:terminal-not-a-file`
                                            (a directory, a symlink or
                                            other special file, or a name
                                            that covers any set of files
                                            other than exactly that one,
                                            such as a deleted or replaced
                                            directory or a type change:
                                            a diff describes exactly one
                                            path; symlinks are never
                                            followed), 404
                                            unknown terminal, 400 bad
                                            request, runner down 503.
                                            Version skew: the runner
                                            deploys separately; a runner
                                            that predates `fs_diff`
                                            answers a `bad-request`
                                            naming the unknown variant
                                            `fs_diff` (one that predates
                                            `base` names the unknown field
                                            `base`), which the relay
                                            turns into a 200
                                            `{"state":"runner-too-old"}`
                                            (any other `bad-request`
                                            stays 400; this matcher is
                                            separate from the browse one): update the host
                                            `kb-termd`. The runner is
                                            read-only here and runs git
                                            from a fixed argv with a
                                            cleared environment, no
                                            user/system config, one 10 s
                                            deadline per request shared by
                                            every git call (the process
                                            group is killed) and no external
                                            diff, textconv or pager.
                                            Residual exposure: a
                                            `filter.<name>.clean` command
                                            in the repository's own
                                            `.git/config`, selected by a
                                            `.gitattributes` line, is run
                                            by git itself when it hashes a
                                            work-tree file and git has no
                                            switch to disable it; writing
                                            `.git/config` already implies
                                            code execution as the runner's
                                            user, so this is recorded, not
                                            defended. `Cache-Control:
                                            no-store`; nothing persisted,
                                            no SSE event.
GET    /api/terms/{id}/browser              The hidden browser of the
                                            terminal's agent, watched and
                                            taken over. With `POST
                                            .../browser/{take,give,input,
                                            keep,forget,ticket}` and the
                                            WebSocket `.../browser/ws`.
                                            Bodies, frames, close codes,
                                            limits and refusals: kb-term.md
                                            "The shared browser".
                                            Order of checks: the terminal
                                            gate (`gate`; the read gate for
                                            this GET), then `[terminal]
                                            browser`, which when off
                                            answers 404
                                            `urn:kb:errors:terminal-browser-disabled`,
                                            then the id, the size and the
                                            shape of the body; only then
                                            the runner. A runner without
                                            the browser is a 409
                                            `terminal-runner-too-old`.
                                            `Cache-Control: no-store`;
                                            nothing persisted, no SSE
                                            event, and no picture, address
                                            or typed text in a log line or
                                            an error.
GET    /api/terms/{id}/runs                 The small terminals in which the
                                            person runs the commands of an
                                            answer (RUNS), the oldest first.
                                            Off unless `[terminal] exec =
                                            true`. Answer: `TermRuns`. This
                                            and the nine routes below are
                                            described in docs/kb-term.md,
                                            "Running the commands of an
                                            answer". Order of checks: the
                                            terminal gate first (`gate` on
                                            every POST, `gate_read` on the
                                            list and the text;
                                            the socket as the terminal
                                            socket), then the switch (404
                                            `urn:kb:errors:terminal-exec-disabled`),
                                            the ids, the size (413) and the
                                            shape of the body (400, unknown
                                            fields included). A refused or
                                            malformed request never dials
                                            the runner. The refusals of the
                                            runner are 409
                                            `urn:kb:errors:terminal-run-*`
                                            with one plain sentence; a
                                            runner from before the runs is a
                                            409 `terminal-runner-too-old`.
                                            `Cache-Control: no-store`;
                                            nothing persisted, no SSE event,
                                            and no command, output or typed
                                            text in a log line or an error.
POST   /api/terms/{id}/runs                 Run commands in ONE shell, in
                                            the launch directory of the
                                            terminal, up to the first that
                                            fails. Body `TermRunStart`
                                            `{block, shell, script, steps,
                                            cols, rows, look?}`: `block` is
                                            a key of the page (1 to 120 of
                                            `A-Za-z0-9._:-`), `shell` is
                                            `sh`, `bash` or `zsh`, `steps`
                                            are 1 to 20 lines under the rule
                                            of `exec`, or with `script:
                                            true` one text of at most 32 KiB
                                            that may have line breaks. 80
                                            KiB at most. Answer: `TermRun`.
POST   /api/terms/{id}/runs/programs        `{"names":["a","b"]}`: whether
                                            programs of these names are on
                                            the PATH of a run. 1 to 64 names
                                            of at most 64 characters, no
                                            paths, 8 KiB at most. It changes
                                            nothing; the names are words of
                                            an answer, so they stand in no
                                            address that a proxy logs.
                                            Answer: `{"found":[bool]}`, one
                                            for each name in its order, and
                                            nothing else about them.
POST   /api/terms/{id}/runs/{run}/go        Go on in the shell of a run
                                            whose command failed. Body
                                            `{from, steps}`: the number of
                                            the first command to run and the
                                            texts of that one and of all
                                            after it; other texts than those
                                            of the run are a 409
                                            `terminal-run-changed`. Answer:
                                            `TermRun`.
POST   /api/terms/{id}/runs/{run}/stop      Ctrl-C into its terminal, then
                                            signals. Its output stays.
                                            Answer: `TermRun`;
                                            `still_running` is true when a
                                            program would not end. The relay
                                            waits up to 60 s.
POST   /api/terms/{id}/runs/{run}/close     Stop it if it is at work, and
                                            forget it with its output.
                                            Answer: `{"closed":bool}`; false
                                            when a program would not end: it
                                            stays in the list.
POST   /api/terms/{id}/runs/{run}/size      `{cols, rows}`, 20 to 500 and 5
                                            to 200. Answer: `{}`.
GET    /api/terms/{id}/runs/{run}/text      The end of the output for a
                                            message to the agent: at most
                                            200 lines and 7 KiB, without the
                                            secrets that can be told by
                                            their form. Answer:
                                            `{"text","cut"}`.
POST   /api/terms/{id}/runs/{run}/ticket    A single-use ticket for the
                                            socket below, and for nothing
                                            else.
GET    /api/terms/{id}/runs/{run}/ws        The terminal of a run: query,
                                            frames and close codes of `GET
                                            /api/terms/{id}/ws`. No event is
                                            emitted for it. At most 12 for
                                            the daemon (503).
POST   /api/terms/{id}/exec                 Run ONE command line on the
                                            terminal's host, in the
                                            terminal's launch directory,
                                            outside the agent. Off unless
                                            `[terminal] exec = true`. Body
                                            `{command, shell,
                                            timeout_secs?}`: `command` is
                                            one line, not empty after
                                            trimming, at most 2000 bytes,
                                            with no newline, carriage
                                            return, NUL or other control
                                            character except tab, and
                                            none of the characters that
                                            change how a line reads
                                            without being seen (U+2028,
                                            U+2029, the direction marks
                                            and overrides U+200E, U+200F,
                                            U+061C, U+202A..U+202E and
                                            U+2066..U+206F, what has no
                                            width: U+00AD, U+034F, U+17B4,
                                            U+17B5, U+180B..U+180F,
                                            U+200B..U+200D,
                                            U+2060..U+2065, U+FEFF,
                                            U+FFF0..U+FFFB,
                                            U+1BCA0..U+1BCA3 and
                                            U+1D173..U+1D17A, what looks
                                            like a space and is none to a
                                            shell: U+00A0, U+115F, U+1160,
                                            U+1680, U+2000..U+200A, U+202F,
                                            U+205F, U+2800, U+3000, U+3164
                                            and U+FFA0, and the variation
                                            selectors and tags
                                            U+FE00..U+FE0F and
                                            U+E0000..U+E0FFF);
                                            `shell`
                                            is `sh`, `bash` or `zsh`;
                                            `timeout_secs` is the time
                                            limit in seconds (30 when
                                            absent, clamped to 1..=120).
                                            Order of checks: the terminal
                                            mutation gate first (tier
                                            enabled else a bodiless 404,
                                            exact Origin, the
                                            `X-Kb-Intent: terminal`
                                            header, no token callers, no
                                            loopback bypass), so a refused
                                            caller learns nothing about
                                            this route; then `[terminal]
                                            exec`, which when off answers
                                            404
                                            `urn:kb:errors:terminal-exec-disabled`;
                                            then the id, the body size
                                            (over 8 KiB is 413), the body
                                            shape, the command rule and
                                            the shell (400, unknown fields
                                            included). A refused or
                                            malformed request never dials
                                            the runner. Relays the runner
                                            op `exec`: the runner starts
                                            `<shell> -c <command>` with no
                                            terminal and no stdin, and the
                                            relay waits for the command's
                                            own limit plus 15 s. The pane
                                            is not touched, so no viewer
                                            is opened and this is not
                                            operator input. The answer is
                                            200 `{"state","exit_code",
                                            "signal","output","truncated",
                                            "duration_ms"}` with `state`
                                            one of `exited` (`exit_code`
                                            is the status, non-zero
                                            included), `signaled`
                                            (`signal` is the number),
                                            `timed-out` (the limit passed
                                            and the runner ended the
                                            command; `signal` is the one
                                            it took), `shell-not-found`
                                            (the shell is not on the
                                            runner's PATH; nothing ran),
                                            `busy` (two commands are
                                            already running on this
                                            runner; nothing ran) and
                                            `runner-too-old` (see below).
                                            `exit_code` and `signal` are
                                            `null` when they do not
                                            apply. `output` is standard
                                            output and standard error
                                            together, cut at 256 KiB with
                                            `truncated: true`.
                                            `duration_ms` is the wall
                                            time (0 when nothing ran).
                                            Errors: 404 unknown terminal,
                                            runner down 503. Version
                                            skew: a runner that predates
                                            `exec` answers a `bad-request`
                                            naming the unknown variant
                                            `exec`, which the relay turns
                                            into a 200
                                            `{"state":"runner-too-old"}`
                                            with empty output (any other
                                            `bad-request` stays 400):
                                            update the host `kb-termd`.
                                            The command and its output
                                            are never logged, never put
                                            on an event or SSE frame and
                                            never stored; one log line
                                            carries the terminal id, the
                                            command's byte length, the
                                            state and the duration.
                                            `Cache-Control: no-store`.
GET    /api/terms/{id}/agents               What the agents of this terminal's session do: the
                                            agents of its workflow runs and those the session
                                            started itself. Claude and omp. Query `?run=<run
                                            id>` only; any other parameter, or a run id that is
                                            not a plain token, is 400.
                                            `gate_read` is the first statement and the session
                                            is the terminal's verified binding, both as for the
                                            live tail below: no token callers, no loopback
                                            bypass, no CLI verb, no session id from the client,
                                            and a refused or malformed request never dials the
                                            runner.
                                            Answers `kb-agents/1`, always 200 with
                                            `Cache-Control: no-store` for an expected state:
                                            `{schema, available, reason?, as_of_unix,
                                            session_id?, open, partial, more, runs, direct}`.
                                            Times are unix seconds. A field marked `?` is ABSENT
                                            when it is not known; it is never 0 or a guess
                                            instead, so say nothing about it.
                                            `available:false` carries a closed `reason`, no
                                            agents, and zeros: `unbound` (no verified binding),
                                            `unsupported-harness` (neither Claude nor omp),
                                            `not-found` (the host holds no transcript for the
                                            session), `runner-too-old` (update the host
                                            `kb-termd`), `unavailable` (the runner is
                                            unreachable or answered something unexpected). A
                                            session without agents is `available:true` with two
                                            empty lists.
                                            `open` is how many agents run now, over all runs and
                                            `direct`. `partial:true`: a poll reads a bounded
                                            number of bytes and some files are still to be read,
                                            so figures are missing that a later poll fills in.
                                            `more` is how many of the oldest files were left out
                                            of the list (at most 64 runs and 400 files are
                                            looked at): say so, the list is then not complete.
                                            Agents past the first 1,000 of one run count in it
                                            too.
                                            `as_of_unix` is when the files were read; count
                                            every age from it and not from the browser's clock.
                                            `runs`, newest first: `{id, name?, task_id?, status,
                                            phases, started_unix?, ended_unix?, duration_ms?,
                                            counts?, agents_omitted, agents, said?}`. `said` is
                                            one sentence of the run's own error, only when its
                                            `status` is `failed`. `name` is the
                                            workflow's. `task_id` is known once the run has
                                            ended, and equals the `task_id` of the
                                            `WorkflowCard` item in the conversation: that joins
                                            a finished run to its card. `phases` are the titles
                                            in order: the planned ones once the run has ended,
                                            before that those seen so far.
                                            `status` is closed: `open` (no end recorded),
                                            `completed`, `failed` and `killed` (the harness's
                                            own word), `ended` (an end is recorded, but it is
                                            not read yet or its word is not known here),
                                            `no-end` (no end recorded and nothing written for 60
                                            minutes: say "no end recorded", never "running"). A
                                            `completed` run can hold failed agents: look at
                                            `counts`.
                                            `counts` `{open, finished, failed, stopped, no_end}`
                                            counts the run's agents by state, one tried again
                                            once, and `limit?`: how many of `failed` stopped on
                                            a usage limit, absent when none did. `stopped` can
                                            be higher than the rows: an agent that never got an
                                            id is counted and not listed.
                                            `agents` holds the rows of every open run,
                                            of the newest run and of the one asked for with
                                            `?run=`; any other run has `agents_omitted:true` and
                                            an empty list. So has an open run that would bring
                                            the answer over 2,000 rows. A `?run=` that is not in the list
                                            changes nothing.
                                            `direct` holds the agents the session started
                                            itself, each with its `parent` when another agent
                                            started it. omp has no runs: all its agents are
                                            here.
                                            An agent is `{id, label, phase?, agent_type?,
                                            model?, parent?, tries, earlier_ids, state, why?,
                                            readable, started_unix?, ended_unix?, duration_ms?,
                                            last_write_unix?, tools?, errors?, output_tokens?,
                                            context_tokens?, pending?, last_tool?, said?}`.
                                            `label` is
                                            the name it was given, else its type, else its id.
                                            `model` is the harness's name for it, short (`opus`)
                                            until the agent's first answer is read. Texts are
                                            cut to 120 characters, without control or invisible
                                            characters.
                                            `state` is closed: `open` (no end recorded, which is
                                            all that is known: show it as running), `finished`,
                                            `failed`, `stopped` (its run was killed, or it was
                                            aborted, before it had a result), `no-end` (as for a
                                            run: no end recorded, nothing written for 60
                                            minutes, not counted as running). There is no state
                                            for thinking, waiting or stuck, and no total or
                                            percentage: none of them is on disk.
                                            `why` is there for `failed` and only then: `limit`
                                            (a usage limit) or `error` (anything else).
                                            `said` is one sentence, at most 160 characters: of
                                            the answer of a `finished` agent (the same as
                                            `gave.first` below), or of the error of a `failed`
                                            one. It is absent in every other state, and when no
                                            such text was found.
                                            An agent that was tried again is ONE row under its
                                            newest `id`: `tries` counts the tries, 1 being the
                                            first, and `earlier_ids` are the ids it had before,
                                            so an open row can be found again. `tries` can be
                                            higher than the ids say.
                                            `last_write_unix` is when its file last changed. A
                                            long silence is a figure to show ("no news for 5
                                            min") and never an end: a long command writes
                                            nothing. `tools` counts its tool calls and `errors`
                                            those that came back as an error, which is ordinary
                                            work and no failure.
                                            `output_tokens` is what it wrote, counted from its
                                            transcript. `context_tokens` is the harness's own
                                            figure from the file of an ended run: about the size
                                            of its context at the end, not what it wrote. An
                                            agent of an ended run has as a rule only the second.
                                            Never add the two up, or label one as the other.
                                            `duration_ms` is the harness's own when it recorded
                                            one, and then covers earlier tries; else it is the
                                            end minus the start.
                                            `pending` `{count, name, target?, since_unix?}` is
                                            there while tool calls have no result: how many, and
                                            the oldest of them. `last_tool` `{name, target?,
                                            at_unix?}` is the call started last, with or without
                                            a result. `target` is a file's name without its
                                            folder, a search pattern, a host, or for a command
                                            its description or omp's short intent, else the
                                            first line of the command. An omp edit names the
                                            first file it opens.
                                            Secrets are removed; paths inside a command are not.
                                            The table of a finished workflow needs only this
                                            route: the run with the card's `task_id` (asked for
                                            again with `?run=` when `agents_omitted`), its
                                            `name`, `status`, `duration_ms` and `phases`, and
                                            per agent `label`, `phase`, `state`, `why`, `tries`,
                                            `model`, `context_tokens` and `duration_ms`.
                                            `readable:true`: the agent has a transcript, and the
                                            route below gives its turns.
                                            Polling: every 3 s while the list is on screen,
                                            every 10 s for a summary line, 60 s after an
                                            `available:false`; only while the page is visible,
                                            and only while the session works or `open` is above
                                            0 (the session itself is idle while a workflow runs
                                            in the background). The files are read at most once
                                            in 2 s per terminal, so asking faster gains nothing.
                                            Derived per request, facts kept in memory only, no
                                            SSE event, no history row. No request, answer or
                                            error is on this route; one sentence of an answer or
                                            an error is (`said`). The rest is at `/about`.
GET    /api/terms/{id}/agents/{agent}/about
                                            One agent at a glance: what it was asked, did and
                                            gave back. `{agent}`, `run`, the gate, the binding,
                                            the check of the pair (404), `no-store` and the 400s
                                            are as for `/tail`. Query `?run=<run id>&rev=<rev>`
                                            only.
                                            Answers `kb-agent-about/1`: `{schema, available,
                                            reason?, as_of_unix, rev?, unchanged?, partial,
                                            asked?, did?, gave?, words?, trouble?}`. An expected
                                            state is 200 with `available:false` and the list's
                                            `reason`. A field marked `?` is ABSENT when it is
                                            not known. All of it is taken from the agent's log
                                            by rule: a sentence is copied, never written, and no
                                            model reads it. Texts are scrubbed of secrets as a
                                            whole and then cut; `cut:true` says so. The rest of
                                            a path, a request or an answer is sent as it is:
                                            this is private text, behind the terminal gate.
                                            `rev` is opaque. Send the last one back: when
                                            nothing changed the answer is `{schema, available,
                                            as_of_unix, rev, unchanged:true, partial:false}` and
                                            what is held stays. `partial:true`: a long log is
                                            read in parts (at most 8 MiB or 1.5 s per request)
                                            and a later poll knows more; such an answer is never
                                            `unchanged`. The request stands at the start of the
                                            log, so it is there at once.
                                            `asked` `{first, text, cut, chars, operator?,
                                            context?, later, later_more, after}`. `first`: the
                                            first plain sentences (at most 400 characters).
                                            `text`: the start of the request (at most 8,000),
                                            `chars` the length of all of it; `/asked` gives the
                                            rest. `operator` `{text, cut}`: the operator's words
                                            that a workflow puts before a task. `context`
                                            `{text, cut}`: what omp shares with all agents of a
                                            batch. `later`: the newest 8 messages that came
                                            while it worked, `{at_unix?, from?, text, cut}`,
                                            oldest first, `from` only when another agent sent
                                            it; `later_more` counts the older ones. `after`
                                            `[{id, label}]`: agents of the same run whose result
                                            stands in the request word for word and was there
                                            before this agent was started, at most 12. One that
                                            got a result in other words is not in it, and omp
                                            has none.
                                            `did` `{steps, groups}`: `steps` counts the tool
                                            calls, the handing over of the answer left out. A
                                            group is `{kind, count, calls, failed}`, in this
                                            order and only when it has calls: `changed` (files),
                                            `check` (tests, builds, linters), `commit`, `pull`
                                            (pull requests opened), `read` (files), `look`
                                            (searches and commands that only read), `web`,
                                            `agent`, `command`, `other`. `count` is different
                                            files for `changed` and `read`, commits, or pull
                                            requests; else it is `calls`. One command can be in
                                            several groups and one edit can change several
                                            files, so the groups do not add up. A file that a
                                            command changes is not in `changed`. A `failed` step
                                            is ordinary work.
                                            `gave` `{at_unix?, times, worked_on, first, text?,
                                            fields?, cut}`: the last answer. `text`, or `fields`
                                            for a structured one: `{name, label, value}` with
                                            `value.kind` `text` `{text}`, `flag` `{on}`,
                                            `number` `{text}`, `list` `{items, more}`, `records`
                                            `{records, more}`, `record` `{fields}` or `empty`.
                                            `times`: how often it answered. `worked_on:true`: it
                                            went on after that.
                                            `words` `{at_unix?, text}`: its newest words that
                                            are not the answer. `trouble` `{why, at_unix?,
                                            text?}`: the error that is the last thing in its
                                            log, `why` as in the list.
                                            Poll every 3 s while the agent's page is on screen
                                            and it is `open` or the answer `partial`; once more
                                            when its state leaves `open`, then not again; 10 s
                                            after a read that failed. The log is read at most
                                            once in 2 s per agent, and once more when a newer
                                            listing says that it grew. Kept in memory only: no
                                            SSE event, no history row, no CLI verb, never served
                                            to a guest or a reader.
GET    /api/terms/{id}/agents/{agent}/asked
                                            The whole request of that agent, `kb-agent-asked/1`:
                                            `{schema, available, reason?, as_of_unix, text?,
                                            cut}`, at most 200,000 characters. Query `?run=`
                                            only. No `text` in an available answer: no request
                                            was found in what is read so far. Ask once, when it
                                            is opened. The rest as for `/about`.
GET    /api/terms/{id}/agents/{agent}/steps
                                            The steps of one group, `kb-agent-steps/1`:
                                            `{schema, available, reason?, as_of_unix, partial,
                                            kind?, total, more, steps}`. Query `?run=&kind=`
                                            only; `kind` is one of the ten above and is
                                            required, anything else is 400. The newest 200,
                                            oldest first; `total` is the group's `calls` and
                                            `more` how many older ones were left out.
                                            A step is `{n, at_unix?, tool, target?, result,
                                            note?}`: `n` its number in the agent's own work,
                                            `target` the file as it was written, the pattern,
                                            the host, or what the command is for, `result` `ok`,
                                            `failed`, `open` (no result yet) or `unclear` (none
                                            ever came, or a check whose output does not say).
                                            `note` is the line that says what failed, or the
                                            commit, or the pull request.
                                            Ask when a group is opened, and again when `rev`
                                            changes while it is open. The rest as for `/about`.
GET    /api/terms/{id}/agents/{agent}/tail  The turns of one agent, read-only, while it works
                                            and after. `{agent}` is an `id` (or one of the
                                            `earlier_ids`) of the list above. Query `?run=<run
                                            id>&cursor=<cursor>` only: `run` is the run the
                                            agent is listed under, and is left out for an agent
                                            of `direct`; any other parameter or a malformed name
                                            is 400.
                                            Same gate and same binding as the list. The agent
                                            and run come from the client, so they are accepted
                                            only as a pair that the list of THIS terminal's
                                            session holds, read at most 2 s ago. Any other pair
                                            is 404, whether or not such a file exists, and
                                            nothing is read for it.
                                            Answers the live tail's `kb-conv-tail/1` (next
                                            entry), read by the same rules: `cursor`,
                                            `unchanged`, `delta`, `provisional` and `stable`
                                            mean the same, and an answer with neither flag
                                            replaces what is held. What differs: there is no
                                            `writing`; no capture is joined, so there is no
                                            `after`, `capture_newest_turn_id` is null and `gap`
                                            is false; the turns are the agent's own and may
                                            carry `sidechain:true` and its `agent_id`, which is
                                            no reason to hide them here. A long transcript
                                            starts at its newest turns.
                                            `available:false` carries the live tail's reasons:
                                            `unbound`, `unsupported-harness`, `not-found` (the
                                            file is gone), `tail-unavailable` (which includes a
                                            runner that predates it; the list says
                                            `runner-too-old`).
                                            Poll every 3 s while the turns are on screen and the
                                            agent's `state` is `open`; ask once more when it
                                            leaves `open`, then stop. No SSE event, nothing
                                            stored, never served to a guest.
GET    /api/terms/{id}/conversation/tail    The terminal tier's live tail of the
                                            Conversation view: what the bound session's
                                            transcript holds beyond the last capture,
                                            including the turn in progress.
                                            Query `?after=<turn id>&from=<offset>
                                            &cursor=<cursor>` only (`after` is `t-`
                                            plus 12 lowercase hex; `from` an unsigned
                                            integer; `cursor` the value a previous
                                            answer carried); any other parameter,
                                            `?raw` and `?scrub` included, is 400: the
                                            live lane's raw and scrub variants do not
                                            exist here.
                                            `gate_read` is the first statement (tier
                                            enabled else a bodiless 404, the
                                            `X-Kb-Intent: terminal` header,
                                            exact-if-present Origin,
                                            `Sec-Fetch-Site` same-origin/none, no
                                            token callers, no loopback bypass; there
                                            is no CLI verb); a refused or malformed
                                            request never dials the runner. The
                                            session comes ONLY from the live
                                            registry's verified binding of this
                                            terminal (a beat whose pid is the pane's
                                            pid); the cwd `session_hint` is never
                                            consulted and no session id is read from
                                            the client. Answers `kb-conv-tail/1`,
                                            always 200 with `Cache-Control:
                                            no-store` for an expected state:
                                            `{schema, available, reason?,
                                            session_id?, turns, rewound_turns?,
                                            judged_from?, capture_newest_turn_id,
                                            next_from, size, gap, cursor?, unchanged?,
                                            delta?, as_of_unix, last_entry_unix?,
                                            last_answer_unix?, writing?}`.
                                            `rewound_turns` names the turns of the window
                                            that the conversation went back from, on every
                                            answer, sent turns or not; absent when there
                                            is none. `judged_from` is the oldest turn it
                                            speaks for: from there on a turn it does not
                                            name is part of the conversation, whatever an
                                            older capture said. Absent when the transcript
                                            does not tell, as in a window of more than
                                            20,000 records. In omp a go-back shows at once
                                            when kb's extension reports it (`POST
                                            /api/sessions/went-back`), in Claude Code with
                                            the next message.
                                            `last_entry_unix` and `last_answer_unix`
                                            say when the newest entry of the
                                            transcript, and the newest one of the
                                            agent, were written.
                                            `writing` `{secs, blocks: [{kind:
                                            "text"|"thinking", text}], cut?}` is the
                                            message an omp session is writing now
                                            (`POST /api/sessions/writing`): in no
                                            transcript yet, never a turn, `secs` since
                                            it began, `cut` when it is longer than
                                            what is kept. It also comes with
                                            `not-found`, since omp makes the
                                            transcript with the first answer, and
                                            never beside a turn that holds the same
                                            message. A guest is never given it.
                                            `cursor` is opaque and names what the
                                            caller now holds. A poll that sends it
                                            back is answered `unchanged:true` with
                                            `turns: []` when no turn changed, or
                                            `delta:true` with only the turns closed
                                            since and the turn still being written:
                                            drop the `provisional` turns held, then
                                            append. The other fields are always
                                            current. An answer with neither flag is
                                            complete and replaces what is held: the
                                            caller sent no cursor, or one that is
                                            malformed, for another `after`, or from
                                            before a rewritten transcript, a daemon
                                            restart or an evicted cache slot. Send a
                                            `cursor` only when the last answer
                                            carried one: a daemon that predates it
                                            answers the parameter with 400.
                                            `available:false` carries a closed
                                            `reason`: `unbound` (no verified
                                            binding), `unsupported-harness` (a
                                            bound session that is neither Claude
                                            nor omp),
                                            `not-found` (the host holds no
                                            transcript for it) and `tail-unavailable`
                                            (the runner predates the op, serves
                                            Claude only and was asked for an omp
                                            session, answers anything unexpected,
                                            or is unreachable: update the host
                                            `kb-termd`).
                                            `turns` are the `/view` turn JSON without
                                            a tool call's `input_view`, every result
                                            body whole, plus
                                            `provisional` (the turn is still being
                                            written; the same id, now closed, comes
                                            back on a later poll) and `stable` (the
                                            id is derived from a record uuid, so it
                                            equals the id the turn has in a capture;
                                            an unstable id, minted from an ordinal
                                            that restarts at each window, is never to
                                            be matched against a capture and is
                                            dropped by the client once a capture
                                            passes its `ts`). `ordinal` is local to
                                            the window and `raw_lines` is empty.
                                            The tail contributes
                                            only turns strictly after `after` (default:
                                            the newest turn of the last capture when
                                            the daemon already holds that capture's
                                            view, echoed as `capture_newest_turn_id`,
                                            else null), except a turn still being
                                            written, which is re-sent: the capture holds
                                            only an earlier part of it. `gap:true`
                                            means `after` is not in the window the
                                            daemon could read (up to 16 MiB), so turns
                                            between the capture and the first returned
                                            turn are missing; the returned turns are
                                            real, never filled in. Secrets are scrubbed
                                            from every delta before it is interpreted;
                                            paths, prompts, reasoning and tool output
                                            are not (see invariant #11). The runner
                                            reads the host's transcript (op `fs_tail`,
                                            Claude and omp, contained beneath the
                                            harness's own transcript folder, bounded
                                            bytes per call); the daemon translates an
                                            omp transcript into the capture's line
                                            shape, each line's `uuid` being the session
                                            id with its first 8-hex group replaced by
                                            the omp entry id, the same value the
                                            capture writes;
                                            the daemon keeps one small cache per
                                            terminal (16 slots), single-flight, with at
                                            most one runner read per second; `from` is
                                            advisory and an idle poll is answered from
                                            the answer already held. Derived per
                                            request, persisted nowhere, no SSE event.
POST   /api/terms/{id}/paste                Body `{text, enter?, viewer?, if_free?}`; decoded
                                            text over 32 KiB is 413
                                            (the cap counts bytes, so
                                            multibyte characters count
                                            by their byte length).
                                            Relayed verbatim, unless
                                            `enter: true` (the composer's
                                            Send): then the same request
                                            also presses Enter, under the
                                            `…/enter` guards (blocked
                                            session, paste-only paste,
                                            400 ms quiet, 5 s cap), and
                                            the answer adds `entered`
                                            (bool) and, when false,
                                            `enter_error {status, type,
                                            detail}`. When the pane is
                                            not quiet within 5 s and the
                                            bound session is working or
                                            stalled, the Enter goes as a
                                            named key instead, unless the
                                            session is blocked by then.
                                            A refused Enter is
                                            still a 200 (the text is in
                                            the pane: "pasted, not
                                            sent"); a failed paste is an
                                            error status and wrote
                                            nothing. `enter` absent =
                                            false, answer unchanged.
                                            `if_free: true` is for a
                                            terminal nobody looks at
                                            (Send to several): in this
                                            request, right before the
                                            paste, the relay refuses with
                                            409 and writes nothing when
                                            no session is bound
                                            (`urn:kb:errors:term-unbound`),
                                            when the bound one is blocked
                                            (`urn:kb:errors:term-blocked`)
                                            and when somebody typed there
                                            in the last 20 s and this
                                            route has pressed no Enter
                                            since
                                            (`urn:kb:errors:term-just-typed`).
                                            An older text in the input
                                            line is not known to the
                                            daemon. The Enter then differs
                                            twice: it goes after a `/`
                                            command too (the caller
                                            vouches that it opens no
                                            menu), and it goes as a named
                                            key after a pane that is not
                                            quiet within 5 s whatever the
                                            session does, unless it is
                                            blocked by then.
                                            `viewer` (the id the panel's
                                            WebSocket `hello` frame
                                            gave it, `[a-z0-9:_-]{1,64}`,
                                            else 400) tells the tap which
                                            device typed, so an OSC 52
                                            clipboard write reaches only
                                            that device; it is passed on
                                            after a SUCCESSFUL call and
                                            never persisted. Same field
                                            on `enter`, `keys` and
                                            `take-size`.
POST   /api/terms/{id}/enter                Body `{viewer?}`. While the
                                            session bound to this
                                            terminal (see the beat's
                                            optional `term`) is
                                            blocked on the operator the
                                            relay answers 409
                                            `urn:kb:errors:term-blocked`
                                            before the runner is
                                            reached; an unbound terminal
                                            is treated as not blocked
                                            and its reply carries
                                            `x-kb-term-state: unbound`.
                                            A Claude session that asks is
                                            looked at first: when its
                                            screen proves that the
                                            question has its answer, the
                                            Enter goes. The same holds
                                            for `paste` with `enter` or
                                            `if_free`.
                                            The runner then waits for
                                            the pane to be quiet (400 ms
                                            by default) and answers
                                            `busy` (409) if it never
                                            is within 5 s.
                                            The relay always sends
                                            `from_composer: true`, so a
                                            composer Enter after a
                                            paste-only paste (`/` or
                                            `@`) is refused with
                                            `paste-only` (409) and
                                            nothing is written. The
                                            relay also opens its hidden
                                            `spa` viewer idempotently
                                            (same for paste/keys) so
                                            input works without an
                                            explicit viewer-open call.
POST   /api/terms/{id}/keys                 Body `{keys:[...], viewer?,
                                            prompt?}` —
                                            1..=32 entries from a CLOSED
                                            vocabulary (the runner's key
                                            table): `Esc Tab S-Tab Enter
                                            Up Down Right Left C-c C-d
                                            C-u BSpace Slash 1 2 3 4 5
                                            6 7 8 9 y n`. Any other
                                            name is 400
                                            `urn:kb:errors:bad-key`;
                                            more than 32 entries is
                                            400. `prompt` is for keys that
                                            answer a question: the `token` that
                                            `GET /api/terms/{id}/read` gave with
                                            the prompt. In this request, and
                                            under one lock per terminal (which
                                            `POST /api/dispatch/keys-answer`
                                            takes too), the relay reads the
                                            screen, makes the token again and
                                            writes the keys only if they are
                                            equal; else 409
                                            `urn:kb:errors:term-prompt-changed`.
                                            A screen that cannot be read is 409
                                            `urn:kb:errors:term-screen-unread`;
                                            a prompt that got its answer in the
                                            last 30 s and that no read since has
                                            seen gone, or in whose place Claude's
                                            input box is back, is 409
                                            `urn:kb:errors:term-prompt-answered`;
                                            a prompt whose program shows only a part
                                            of what it asks about takes `Esc` alone,
                                            any other key is 409
                                            `urn:kb:errors:term-prompt-abridged`;
                                            and within 1 s of a key or a text that
                                            somebody typed there an answer is 409
                                            `urn:kb:errors:term-just-typed`.
                                            No refusal writes a key or repeats
                                            the screen. Without `prompt` the
                                            keys go to whatever is there, as
                                            those of the key bar do.
                                            `paste`, `enter` and
                                            `keys` for one terminal go
                                            to the runner one after the
                                            other, in the order the
                                            daemon got them. An Enter
                                            that waits for a quiet pane
                                            holds nobody up, so a later
                                            key can arrive before it. A
                                            request that waits 10 s for
                                            the ones before it is a 503
                                            and nothing is written.
POST   /api/terms/{id}/kill                 Kill the terminal. A
                                            successful kill also closes
                                            the relay's `spa` viewer
                                            best-effort. An id whose
                                            holder no longer answers
                                            (the tmux server is gone)
                                            is not a 404: the runner
                                            removes that session's
                                            leftover socket and
                                            directory and the reply is
                                            200 `{exit_code: null,
                                            forced: false,
                                            stale_removed: true}`
                                            (the key is absent on a
                                            live kill). An ended row
                                            only the pause ledger still
                                            has is removed there, 200
                                            `{}`. A holder that
                                            answers with any other
                                            tmux error, or not at all
                                            in time, removes nothing
                                            and fails. `?only=stale`
                                            (BPH-A4) makes it a
                                            reap-only removal: the
                                            runner `reap` op removes
                                            the leftovers only when no
                                            holder answers, and a
                                            holder that answers is 409
                                            `urn:kb:errors:terminal-not-stale`
                                            with nothing removed (no
                                            key sent, no unit
                                            stopped). A runner that
                                            predates the op is 409
                                            `urn:kb:errors:terminal-reap-unsupported`;
                                            the route never falls back
                                            to a kill. Any other
                                            `only` value is 400. The
                                            SPA sends it for every
                                            row listed `stale`.
PATCH  /api/terms/{id}                      Write the terminal's label
                                            and pin: body `{label?,
                                            pinned?}`, at least one of
                                            them (else 400, as for any
                                            other key). An absent key
                                            is left as it is; `label`
                                            `null` or empty clears it.
                                            Runner op `set_meta`: both
                                            are options of the
                                            terminal's own tmux holder,
                                            so they live as long as it
                                            does and every device sees
                                            them; the daemon stores
                                            nothing. The runner removes
                                            control, zero-width and
                                            text-direction characters,
                                            trims the label and cuts it
                                            at 40 characters, so the
                                            answer is what was kept:
                                            200 `{"label": string|null,
                                            "pinned": bool}`. With
                                            `name_session: true` a person
                                            renames it, and the session it is
                                            bound to (verified, silence
                                            ignored; the last one of a paused
                                            terminal) gets the name too, see
                                            `PUT /api/sessions/{session_id}/name`:
                                            the answer then has
                                            `session_named`, `false` when the
                                            name could not be kept. In the
                                            list, `label` is the given name of
                                            that session when it has one.
                                            Emits one
                                            `term.state` (`{id,
                                            state}`, no label in it).
                                            404 unknown terminal or one
                                            whose holder is dead (a
                                            holder that hangs is 502,
                                            the runner's 5 s tmux
                                            limit, or 503 when the
                                            daemon's own limit comes
                                            first); 409
                                            `urn:kb:errors:terminal-runner-too-old`
                                            from a runner that predates
                                            the op (matched on its
                                            unknown-variant message
                                            only; any other
                                            `bad-request` stays 400).
POST   /api/terms/search                    Look for one text in the
                                            screens and the scroll-back
                                            of every terminal. Body
                                            `{text}` (8 KiB at most, 413):
                                            2 to 200 characters, no
                                            control character (else 400,
                                            which never repeats the
                                            text); plain, compared
                                            without regard to case. The
                                            text is in the body because
                                            it is content: never in a
                                            URL, a log line or an event.
                                            Runner op `search`; 200
                                            `{"terms": [{"id", "hits":
                                            [{"text", "from_end"}],
                                            "more"}], "searched",
                                            "skipped"}`: the terminals
                                            with a hit; at most five
                                            lines each, newest first, cut
                                            to 240 characters around the
                                            match; `from_end` 0 is the
                                            last line with text; `more`
                                            when older lines hold it too;
                                            `skipped` counts terminals
                                            that did not answer or were
                                            not reached in the runner's
                                            2 s. Searched are at most the
                                            last 5000 lines of the screen
                                            and its scroll-back; the
                                            alternate screen counts as the
                                            newest lines, before it the
                                            screen it hides. 409
                                            `urn:kb:errors:terminal-conflict`
                                            while another search runs;
                                            409
                                            `urn:kb:errors:terminal-runner-too-old`
                                            from a runner that predates
                                            the op.
POST   /api/terms/search/past               Look for one text in the captured
                                            conversations, also when their
                                            terminal is long gone. The same
                                            body, gate and rule for the text
                                            as `terms/search`; it needs no
                                            runner and any number run at
                                            once. The search is that of `POST
                                            /api/sessions/find` ("One search,
                                            three questions" below), so the
                                            same words name the same
                                            conversations in the same order.
                                            The text is noted nowhere, the
                                            recent queries (`kb queries`)
                                            included. 200
                                            `kb-term-search-past/1`:
                                            `{"schema", "sessions":
                                            [{"session_id", "kb", "title",
                                            "project", "harness",
                                            "ended_unix", "open_term", "by_name"?,
                                            "lines": [{"turn", "session_id"?,
                                            "helper_agent"?, "helper"?,
                                            "role", "text",
                                            "left_behind"}], "run"?,
                                            "started_by"?}], "runs",
                                            "more", "partial"}`. At most 12
                                            conversations, those that were
                                            not read in time last, without
                                            `lines`. `by_name`: a person gave
                                            it a name with these words, and
                                            it can have no `lines`. `runs`,
                                            `run` and `started_by` are as
                                            there. `role` is `user`,
                                            `assistant`, `brief`, `helper`,
                                            `kb` (a
                                            prompt that kb handed over) or
                                            `tool`. `turn` is the stable turn
                                            id (`/sessions/{id}#t-...`), of
                                            the page of the line's own
                                            `session_id` when it has one: a
                                            later part of the conversation, or
                                            a helper with a session of its
                                            own. `helper_agent` names a helper
                                            that is only in the capture of its
                                            conversation:
                                            `/sessions/{id}?agent=...#t-...`
                                            shows its turn (with the line's
                                            `session_id` when it has one: a
                                            helper that this one worked for).
                                            `helper` is the
                                            helper's name. `left_behind`: the
                                            conversation went back from this
                                            message. `project` and
                                            `open_term` (the terminal it runs
                                            in now) can be null. `partial`:
                                            something was not read in time,
                                            or a corpus did not answer.
                                            `more`: others matched and were
                                            not read. 500 when no corpus
                                            answered.
                                            The ways of one conversation are one of
                                            the 12, at the place of the best: what
                                            they share is told once, and `ways`
                                            (absent when none) has the others that
                                            hold the text in a part of their own,
                                            each a row like this one; then a row has
                                            `origin` too, where it came from another.
GET    /api/terms/turns                     The host's queue of heavy jobs
                                            (`kb-term turn`). Runner op
                                            `turns`; 200 `{"turns": [{"id",
                                            "name", "folder", "term_id":
                                            string|null, "state":
                                            "running"|"waiting",
                                            "since_unix", "stopping"}]}`:
                                            those that run, then those that
                                            wait, the next one first. `id`
                                            is the job's; `folder` is the
                                            last part of its folder;
                                            `since_unix` is when it got into
                                            its state; `stopping` when
                                            somebody asked to end it. Never
                                            the command line. 409
                                            `urn:kb:errors:terminal-runner-too-old`
                                            from a runner without the queue.
                                            [terminal]
POST   /api/terms/turns/{id}                Body `{"act": "first"|"stop"}`
                                            (1 KiB at most, 413). `first`:
                                            before all others that wait,
                                            nothing for a job that runs.
                                            `stop`: the job's own process
                                            sends TERM to the whole command
                                            and KILL after 10 seconds; one
                                            that waits leaves the queue. 200
                                            with the queue as it is then;
                                            404 when the job is over; 409 as
                                            above. [terminal]
GET    /api/terms/move/{sid}                How a session that runs outside kb stands for
                                            "Move here": 200 `{state, no?, why?,
                                            seen?, last?}`. `state` `ready` (idle;
                                            `seen` goes back with the press), `busy`
                                            (it works, asks, was typed in a moment
                                            ago, or something it started runs), `no`
                                            (with `why`), `moving` (with its number
                                            `no`). `why`: `in_use`, `not_found`,
                                            `not_sure`, `no_room`, `no_folder`,
                                            `not_saved`. `last`, for two minutes: how
                                            the last move went, `{no, end, why?,
                                            term?}`, `end` one of `moved` (into
                                            `term`), `nothing` (nothing was stopped,
                                            `why`), `stopped` (it ended there and did
                                            not start here), `still_there` (asked to
                                            end, still there), `unsure`. Runner op
                                            `outside_check`; a runner that is down or
                                            too old is `no`. 404
                                            `urn:kb:errors:terminal-move-disabled`
                                            while `[terminal] move_in` is off.
                                            Claude Code and omp only. [terminal]
POST   /api/terms/move/{sid}                Body `{seen, look?, own_theme?}` (1 KiB at
                                            most, 413; an unknown key 400). Begins
                                            the move: checks again, asks the program
                                            once to end (`outside_end`), and after it
                                            is gone starts the session in a new
                                            terminal. 202 with `state: "moving"` and
                                            its `no` at once; `GET` says how it goes.
                                            While one runs, and after one that moved
                                            it, the answer is that one's `no`. 200
                                            `state: "no"` for a session that an agent
                                            started. 404 as above. [terminal]
POST   /api/terms/{id}/pause                Pause the terminal now (BPH-S2, operator intent):
                                            the plan is recorded, then the harness
                                            is stopped through its own exit steps
                                            in the background. 202 `{id, phase:
                                            "pausing", deadline_unix}`; the result
                                            arrives as a `term.pause` event
                                            (`phase` `paused` or `pause_failed`).
                                            Body `{confirm_working?: bool,
                                            confirm_unsaved?: bool}`; a session
                                            that works or is blocked answers 409
                                            `confirm-working`, and one that is not
                                            saved 409 `confirm-unsaved` (what was
                                            said since is lost), until the caller
                                            repeats with `true`.
                                            After a reload `GET /api/terms` still
                                            carries `ended`, `pausing`, `memory`,
                                            `keep_running` and a `resume` object
                                            for a paused terminal, including a
                                            ledger-only row after a host reboot.
                                            A terminal that RAN when the machine
                                            restarted, or when its user logged out
                                            and the user manager went, is such a
                                            row too: `ended`
                                            with `reason` `host_restart`, its label
                                            and pin, and `resume` when its session
                                            is known.
                                            Refusals carry a machine `reason`
                                            (`shell_terminal`, `no_session`,
                                            `no_resume`, `already_ended`).
                                            404 `terminal-not-found`; 409
                                            `not-pausable` (no verified session,
                                            already paused), `pause-in-progress`
                                            (one pause or resume per terminal at a
                                            time), `pause-aborted` (the runner saw
                                            activity: it keeps running),
                                            `runner-too-old`. [terminal]
POST   /api/terms/{id}/resume               Start a paused or ended terminal again
                                            under the SAME id with the harness's
                                            own resume of its session. Optional
                                            body `{look?, own_theme?}`, as at
                                            launch; without a `look` it comes
                                            back with the one it had.
                                            Idempotent:
                                            a running terminal answers 200
                                            `already_running: true`; that is only
                                            ever said when the runner's own list has
                                            it, never because its end was not seen
                                            yet. 200 `{id,
                                            already_running, advisory?}` with
                                            `advisory: "memory-tight"` when the
                                            host is short on memory (a resume
                                            never refuses for memory, and never
                                            counts toward `[terminal] max_terms`).
                                            409 `resume-unavailable` with a
                                            `reason` (`no_sid`: kb does not know
                                            which session ran in it;
                                            `harness_unsupported`: a shell;
                                            `already_open`: its session runs in
                                            another terminal since, or outside
                                            kb; the runner is asked anew who holds
                                            it, and `detail` then says where, to be
                                            shown as it is), 409
                                            `resume-cwd-missing`, 409
                                            `pause-in-progress`, 409
                                            `runner-too-old`. Nothing resumes by
                                            itself, including after a reboot
                                            (`/api/terms/restart`). [terminal]
PUT    /api/terms/{id}/keep                 Pin: the policy never pauses this
                                            terminal. 204. [terminal]
DELETE /api/terms/{id}/keep                 Unpin. 204. [terminal]
PUT    /api/terms/{id}/go-on                Go on by itself: after a turn that failed
                                            on a limit or an error of the service
                                            the daemon writes "Continue where you
                                            stopped." and Enter. Again under a turn
                                            that failed: the tries start anew. 204;
                                            500 `go-on-io`. The row's `go_on` says
                                            how it stands. [terminal]
DELETE /api/terms/{id}/go-on                Not by itself. 204. [terminal]
PUT    /api/terms/{id}/look                 Tell a running terminal whether it is
                                            shown light or dark: body `{look}`,
                                            `"light"` or `"dark"` (400 otherwise).
                                            A program that asked to be told hears of
                                            it once. Answers `{look, changed}`;
                                            `changed: false` when it had that look
                                            already, and then nothing is sent and no
                                            event fires. A change fires one
                                            `term.state`. 404 unknown terminal,
                                            409 `terminal-runner-too-old`. When the
                                            program could not be told: 502
                                            `terminal-bad-reply`, the look stays as
                                            it was, and a new try does it all again.
                                            [terminal]
GET    /api/terms/typed?ids=a,b             Whether each named terminal's input box
                                            holds text: `{available, terms[{id,
                                            typed}]}`, `typed` true, false or null
                                            (the screen is not one that is known).
                                            One runner `memory` call with those ids
                                            (at most 64). No text is sent.
                                            `available: false`: the runner is too
                                            old. 400 any other query. [terminal]

GET    /api/terms/restart                   What the last restart of the machine, or a
                                            log out, closed: `{rev, auto, alone,
                                            round?}`. `round` is absent when there is
                                            none or it was put away: `{started_unix?,
                                            stopped_unix?, logout, seen_unix, mem_bytes?,
                                            hold?, low, run?, rows[]}`. Without
                                            `stopped_unix` the machine stopped without
                                            warning, shortly after `seen_unix`; `logout`:
                                            it ran on, and the login ended. A row:
                                            `{id, step, why?, was?, since_unix?, told?,
                                            went_on, go_on, line?}`. `step` is
                                            `closed|queued|opening|open|failed`, `why`
                                            of a failed one
                                            `folder|session|program|elsewhere|ended|other`;
                                            `was`
                                            (how the agent stood)
                                            `asked|working|command|finished`, absent
                                            when kb cannot tell; `line` the one thing it
                                            says, scrubbed. `run` is `{n, of}` while
                                            they are opened; `low`: stopped because
                                            memory is short; `hold`
                                            (`unfinished|crashed`): the last reopening
                                            did not end well. Read again when
                                            `restart_rev` of `GET /api/terms` is another
                                            number. [terminal]
GET    /api/terms/restart/{id}              One of them in full, for the opened row:
                                            the open questions, the last message and the
                                            last answer, the tool, the command, the
                                            helpers that ran, how many files, the branch
                                            and what is not committed. Read up to the
                                            stop, scrubbed, kept nowhere on the disk.
                                            404 when it is not in the round. [terminal]
POST   /api/terms/restart/reopen            Body `{ids?, look?, own_theme?, auto?}`
                                            (32 KiB, at most 512 ids; unknown fields are
                                            400): open these again in this order, or all
                                            that are left. One after the other, in the
                                            daemon; what is in line or open is passed
                                            over, so a second press starts nothing
                                            twice. `auto: true` is a page that asks by
                                            itself: it does nothing unless the switch is
                                            on and the round has not begun so once. 200
                                            with the body of the GET, as for every press
                                            here. [terminal]
POST   /api/terms/restart/go-on             Body `{ids?}`: tell those that stopped in
                                            the middle to go on, once each, only into an
                                            empty input line. Those that had finished or
                                            were asking are passed over. [terminal]
PUT    /api/terms/restart/auto              Body `{on}`: after the next restart a page
                                            he looks at asks by itself. Off at first;
                                            it never touches the round that stands. 500
                                            `term-restart-io` when it was not saved.
                                            [terminal]
POST   /api/terms/restart/done              Put the round away. Opens and closes
                                            nothing; what is in line stays closed.
                                            [terminal]
GET    /api/terms/memory                    The pause policy's view: `{mode,
                                            notify, state
                                            (calm|rising|tight), brake,
                                            nothing_idle, psi_full_avg10,
                                            swap_pct, mem_available_bytes,
                                            sessions, candidates[{id, harness,
                                            idle_secs, anon_bytes, eligible,
                                            veto}], last_acts[], would_pause_7d}`.
                                            Answers when `mode` is `off` too
                                            (figures only, nothing decided).
                                            `load` says who loads the machine:
                                            `{cpu_avg10, io_avg10, cpu_busy,
                                            io_busy, terms[{id, cpu_cores,
                                            read_bps, write_bps, io_full_avg10}],
                                            others[{kind
                                            (container|service|own), name,
                                            cpu_cores, read_bps, write_bps}]}`.
                                            A rate is null until the runner has
                                            read twice; `load` is absent when the
                                            runner does not report it.
                                            [terminal]
POST   /api/terms/{id}/take-size            Body `{cols,rows,viewer?}`. Takes
                                            (or reports) the grid.
                                            Sent with `force: false`:
                                            a local attach owner
                                            (`local:<pid>`) is taken
                                            over (the web outranks
                                            it); any other foreign
                                            owner surfaces `grid-owned`
                                            (409) instead of being
                                            stomped.
GET    /api/terms/{id}/read                 Relay the runner read.
                                            While the bound session reports that
                                            it asks, `prompt` is what its screen
                                            asks: `{lines, token, abridged}`, the
                                            lines from the question to the last option
                                            without the box around them (no
                                            clock, no status line) and the token
                                            that names exactly these lines, for
                                            `POST …/keys`. `abridged`: the program
                                            itself left a part of the command out.
                                            `null` when nobody asks or no whole
                                            prompt is found on the screen (only the
                                            prompts of claude and omp are known).
                                            omp's form with several questions is
                                            one prompt per step: its lines keep
                                            the title `Ask · 1 of 2 answered`, so
                                            each step has its own token (the seconds
                                            of a time limit are left out of it).
                                            `prompt_cut` is true when one is there
                                            and not all of it: its top border or its
                                            first options are off the screen, a form
                                            of omp's is scrolled past the question
                                            that was reported, or it
                                            has more than 40 lines, or more than 500
                                            characters in one.
GET    /api/terms/{id}/history              Relay the runner history.
GET    /api/terms/{id}/grid                 Relay the runner grid
                                            report (`cols`, `rows`,
                                            `owner`).
POST   /api/terms/{id}/release-size         Body `{}`. Releases the
                                            grid held by the relay's
                                            `kb-term` owner (the same
                                            owner `take-size` uses).
POST   /api/terms/{id}/resize               Body `{cols,rows}`.
                                            Resizes the session grid.
POST   /api/terms/{id}/viewer-close         Body `{}`. Closes the
                                            relay's hidden `spa` viewer.
GET    /api/terms/{id}/ws                    SPA-only terminal byte
                                            stream upgrade (T12).
                                            `?ticket=<t>&from=<offset>
                                            &epoch=<e>&mseq=<n>
                                            &history=<lines>
                                            &profile=<p>` (all
                                            optional except ticket). A
                                            resume carries the tap
                                            epoch the client's last
                                            `hello` announced (`epoch`:
                                            1..=64 of `[A-Za-z0-9_-]`)
                                            and the newest marker seq it
                                            applied (`mseq`: decimal, at
                                            most 2^53-1; 0/absent =
                                            none). `history` is the most
                                            history lines a full join
                                            sends (decimal, below 2^32;
                                            absent = all of them), with
                                            or without `from`; a seed
                                            that left lines out carries
                                            `partial: true`. The relay
                                            forwards them to the runner's
                                            `stream` request (`{id, from,
                                            epoch?, mseq?, history?,
                                            profile?}`, the last four
                                            omitted when absent; a
                                            runner that does not know
                                            `history` or `profile` is
                                            asked again without it) and
                                            the runner
                                            puts them into the tap's
                                            `ResumeFrom`: the tap
                                            resumes from its ring only
                                            when the epoch is its own
                                            and the offset is still in
                                            range, else it full-joins
                                            (seed). `epoch`/`mseq`
                                            without `from` are
                                            validated but dropped (a
                                            full join). `profile` is
                                            `phone` (a full join sends
                                            at most 20,000 history
                                            lines) or `desktop` (50,000,
                                            the default, not forwarded),
                                            and any other value is a
                                            400. Handler-side
                                            gate
                                            order: enabled (bodiless
                                            404 for ANY request) -> id
                                            shape
                                            (`^[a-z0-9]{1,32}$`, 400;
                                            an id in that grammar the
                                            runner does not know is a
                                            404 at the stream open) ->
                                            exact Origin (absent fails
                                            closed) -> caller class
                                            (403) -> missing ticket /
                                            non-upgrade request (the
                                            extractor's 4xx) -> `from`/
                                            `epoch`/`mseq`/`history`/
                                            `profile`
                                            parse (400)
                                            -> socket cap 48 (503) ->
                                            single-use ticket (bound
                                            to `{id}` and the caller;
                                            every failure is the same
                                            403) -> upstream stream
                                            (404 no such terminal, 409
                                            `terminal-conflict` naming
                                            `too-many-viewers` when the
                                            session is at its viewer
                                            cap, 502 runner
                                            unreachable/bad reply) ->
                                            upgrade. Neither
                                            a cap rejection nor a bad
                                            `from` consumes the ticket
                                            (both run before the
                                            consume); a stream-open
                                            failure does (auth runs
                                            before any upstream dial).
                                            The ticket is never logged,
                                            and the loopback bypass does
                                            NOT apply. The socket
                                            relays the tap's frames
                                            byte-for-byte (binary frames
                                            keep their 8-byte BE offset
                                            header; text frames pass
                                            through verbatim, in order).
                                            With `&deflate=1` (any other
                                            value counts as absent) a
                                            binary frame of 16 KiB or
                                            more that shrinks is sent
                                            as `[offset, top bit
                                            set][4-byte big-endian
                                            payload length][payload as
                                            raw deflate]`; order and
                                            offsets do not change. And
                                            a join the tap defers with
                                            `error{busy}` before the
                                            first `hello`, `seed` or binary
                                            frame of the join is retried by
                                            the relay (up to 4 upstream
                                            opens, 150 ms doubling backoff,
                                            150/300/600 ms, a deadline
                                            fixed when the busy frame is
                                            seen, so browser input cannot
                                            postpone it; same `from`) and
                                            the busy frame is not
                                            forwarded; when the retries
                                            are spent that frame is
                                            forwarded once and the socket
                                            closes 1011. Worst-case silence
                                            before that surfaced busy is
                                            about 13 s (4 tap join waits
                                            of 3 s plus 1.05 s of backoff,
                                            plus each re-open round trip).
                                            A busy after the join's first
                                            `hello`/`seed`/binary frame
                                            passes through (an empty seed
                                            sends no binary frame, so
                                            `hello` is what ends the
                                            retry window). Browser frames
                                            sent while a retry is
                                            re-opening are queued (64 at
                                            most, in order, the rest
                                            dropped) and replayed on the
                                            new stream; a frame the old
                                            stream had already accepted
                                            before its busy close is lost,
                                            which is harmless since the tap
                                            drops a joining viewer's input.
                                            The `epoch` grammar is one
                                            table shared by this relay, the
                                            runner and the tap; the tap
                                            alone also accepts the empty
                                            epoch, the runner's bare-resume
                                            sentinel (a client cannot send
                                            it: the relay refuses an empty
                                            `epoch` with a 400).
                                            Frames: binary frames are
                                            `[8-byte big-endian
                                            offset][bytes]`; text
                                            frames are JSON with a `t`
                                            tag. Server to client:
                                            `hello`, `profile`,
                                            `imagedef`, `seed`,
                                            `resize`, `sizechanged`,
                                            `gfxreset`, `exit`,
                                            `clipboard`, `error`, `pong`
                                            (the tap's reply to a client
                                            `ping`, to that viewer only;
                                            `hello` may carry `pong: true`
                                            as the capability bit).
                                            Client to server (unknown
                                            fields rejected):
                                            `resumefrom`, `takesize`,
                                            `input`, `ping`. The golden
                                            JSON under crates/kb-term/
                                            tests/golden is the
                                            contract.
                                            Browser frames go upstream on the
                                            same socket: a client `input`
                                            frame `{"t":"input","data":...}`
                                            is NOT sent to the tap (the tap
                                            is read-only and has no input
                                            path). The runner's stream
                                            splice writes its `data`, whole,
                                            byte-exact and in send order, to
                                            THIS stream's own hidden tmux
                                            client (the per-viewer client the
                                            host CLI types through; opened on
                                            the first input and closed when
                                            the stream ends, never shared
                                            with another stream or viewer),
                                            then tells the tap the viewer
                                            typed. Every other client frame
                                            is forwarded to the tap
                                            unchanged. If the runner cannot
                                            deliver input (session gone,
                                            client pty closed or stuck for
                                            2 s) the socket closes 1011
                                            rather than silently dropping
                                            keys.
                                            It closes 1012 on daemon
                                            restart (reason `service
                                            restart`), 1013 for a slow
                                            consumer (`slow consumer`:
                                            one frame not taken for
                                            30 s, or the tap's
                                            `too-far-behind` error,
                                            which is forwarded first),
                                            1011 when the
                                            upstream ends (1000 after
                                            an `exit` frame), and 1001
                                            after 75 s of browser
                                            silence (reason `idle`).
                                            SSE (low rate, never per
                                            data frame): `term.created`
                                            `{id, harness, cols, rows}`
                                            on a confirmed launch;
                                            `term.ended` `{id, exit_code?,
                                            reason?, by?}` exactly once
                                            per id (kill, an `exit`
                                            frame through the relay, or
                                            a runner exit record; `reason`
                                            `exited|paused_memory|
                                            paused_manual|oom_kill|signal|
                                            failed|host_restart|unknown`,
                                            `by`
                                            `policy|operator|host|self|
                                            unknown` ride it when the
                                            why is known); `term.pause`
                                            `{id, phase (planned|
                                            cancelled|paused|failed|
                                            would), by?, deadline_unix?,
                                            why?}` and `term.memory`
                                            `{state, mode, brake,
                                            nothing_idle}`, both on
                                            change only; `term.state`
                                            `{id, state, cols?, rows?,
                                            grid_owner?}` with `state`
                                            `"live" | "ended"` only on
                                            a `sizechanged` frame, on
                                            ended, on a written label
                                            or pin, or when another
                                            session is bound to the
                                            terminal (never per
                                            beat).
                                            Eight more kinds, all
                                            payload-minimal and one per
                                            durable mutation:
                                            `term.prompts`
                                            `{project, rev}` (the
                                            prompt queue changed, or a
                                            marked item waits for another
                                            reason, `rev` unchanged),
                                            `term.commands` `{rev}` (the
                                            command catalogue overlay
                                            changed),
                                            `term.launches` `{rev}` (the
                                            saved launches changed),
                                            `term.looked` `{rev}` (a
                                            session was looked at on some
                                            device),
                                            `ideas.changed` `{rev}` (the
                                            ideas for a project changed),
                                            `groups.changed` `{rev}` (a
                                            named group, or who stands
                                            in one, changed),
                                            `term.order` `{rev}` (the
                                            operator's own order of the
                                            terminals changed, or one took
                                            the place of the one before it),
                                            `session.link` `{rev}` (which session came
                                            from which changed),
                                            `session.named` `{session_id}` (a
                                            person gave a session a name or
                                            took it back),
                                            `memory.verdict` `{kb, id}` (the
                                            owner said something of a memory,
                                            or took it back),
                                            `session.memory_served`
                                            `{session_id, n}` (a live turn got
                                            n memories; after they are
                                            recorded)
                                            and `term.quiet` `{rev}` (the
                                            quiet hours of the push
                                            devices changed; read them
                                            with `GET /api/term-push`).
                                            None carries prompt,
                                            catalogue or launch text;
                                            clients refetch.
                                            Error table: unreachable or
                                            timed-out runner → 503
                                            `terminal-runner-unavailable`
                                            (the socket path never
                                            leaks); the runner's dash
                                            codes map as follows:
                                            `not-found`/`no-session`/
                                            `no-viewer` → 404;
                                            `blocked`/`grid-owned`/
                                            `paste-only`/`busy`/
                                            `busy-pty`/
                                            `too-many-viewers` → 409
                                            (with the runner's message);
                                            `multi-line-refused` → 422;
                                            `invalid-id`/
                                            `invalid-harness`/
                                            `bad-request`/`bad-viewer`/
                                            `bad-input`/`bad-key`/
                                            `bad-text`/`bad-size` →
                                            400; `too-large` → 413;
                                            `tap-timeout`/`tmux-version`
                                            → 503; `tmux-failed`/
                                            `internal`/anything else →
                                            502. Budgets: one request
                                            line up to 128 KiB (a 32 KiB
                                            paste with JSON escaping
                                            fits); one runner reply up
                                            to 17 MiB (the runner
                                            truncates read/history at
                                            16 MiB). Relay deadlines
                                            are per-op: the configured
                                            `runner_timeout_secs` is the
                                            floor for input ops; launch,
                                            kill, read and history get
                                            60 s, enter 15 s, list 30 s,
                                            so a successful long op is
                                            never raced by a 5 s
                                            client timeout.
GET    /api/terms/media/{sha256}            A stored terminal picture
                                            (the browser draws it over the
                                            kitty placeholder cells).
                                            `sha256` is 64 lowercase hex
                                            characters (else 400, before
                                            the runner is reached). A GET
                                            variant of the gate (the one shared GET gate): the tier
                                            must be enabled (else a
                                            bodiless 404) and the request
                                            must carry `X-Kb-Intent:
                                            terminal`; a same-origin
                                            `fetch` GET sends no `Origin`,
                                            so an absent `Origin` is
                                            admitted but a present one
                                            must be exact, and a present
                                            `Sec-Fetch-Site` must be
                                            `same-origin` or `none`.
                                            Loopback does not bypass and
                                            token callers are refused.
                                            The runner reads the picture
                                            from its session store; the
                                            served type comes from magic
                                            bytes only (PNG, JPEG, GIF,
                                            WebP; anything else, SVG
                                            included, is 415).
                                            `nosniff`, `Cache-Control:
                                            private, max-age=31536000,
                                            immutable`, `Content-Security-
                                            Policy: default-src 'none';
                                            sandbox`. Unknown hash 404;
                                            runner down or unreadable 502.
                                            Also serves omp blobs the
                                            runner finds by content hash;
                                            the response carries `ETag:
                                            "<sha256>"` and a matching
                                            `If-None-Match` is a 304 once
                                            the gate and the hash check
                                            have passed.
GET  /api/sessions/by-artifact/{kb}/{aid}   W2/R11 — the canonical
                                            artifact→session join
                                            (`SessionsGetByArtifactIds`, #11):
                                            `{session, newest}` where `newest`
                                            is whether `{aid}` IS the session's
                                            newest capture. Single-kb (no
                                            fan-out); 404 when the artifact
                                            isn't a session capture at all.
                                            Replaces the SPA's old filename-
                                            regex `SessionSelfLink`.
POST /api/sessions/find                     search in past conversations.
                                            Body `{text, project?, folder?,
                                            tool?, since_unix?, until_unix?,
                                            limit?}`, 200
                                            `kb-sessions-find/1`; see "Past
                                            conversations" under "One search,
                                            three questions" below.
POST /api/sessions/other-end                PEERMSG — the session at the other end of a
                                            message. Body `{msg_id, sent, at_unix,
                                            name?}` as the item `PeerMessage` has them
                                            (`at_unix`: when it stands there), 200
                                            `{session: {session_id, title} | null}`.
                                            Only the newest capture of a session whose
                                            own record has the same `msg_id` counts; a
                                            copy leads to the conversation it is a copy
                                            of. `null`: not saved yet, or not here.
                                            Looks at sessions of that time, those of
                                            that name first, at most 40 captures or
                                            256 MiB. Keeps nothing. 400 for any other
                                            body.
GET  /api/sessions/recollect?q=…            R3 — episodic "has this been done?"
     [&folder=&project=&since=day|week|      semantic search over session
      month|year&harness=&limit=N&tree=]     DIGESTS (not raw JSONL), re-ranked
                                            relevance × recency; each hit
                                            surfaces staleness/errors/commits
                                            + (V0029) `outcome`/`harness`/
                                            `project_key` and `project`.
                                            Pull-only. Cross-kb.
                                            `project=` (W3.A/C, P5's "deep
                                            search" lane) composes (AND) with
                                            `folder=`. CLI: `kb recollect <q>
                                            [--folder] [--project] [--since]
                                            [--raw]` (`--raw` prints the
                                            digest excerpt that matched —
                                            `RecollectSessionOut.summary`,
                                            the R1 rank surface).
                                            `tree=collapsed` (default) shows a
                                            matching sub-agent session as its
                                            root's row, at the place and score
                                            of the best hit, with
                                            `helper_session_id`/`helper_name`;
                                            a hit whose root is unknown stays.
                                            Filters apply to what matched, and
                                            before the captures are counted, so
                                            better matches elsewhere hide
                                            nothing. `since=` keeps a session
                                            whose last activity is in that time,
                                            whenever it began; `harness=` is the
                                            csv of the sessions list. Each kb is
                                            read 60, then 240, then 960 captures
                                            deep, until it gave 30
                                            conversations, helpers counted as
                                            their root and the ways of one as one;
                                            the second and third
                                            reading get 3 s together, or half of
                                            what is left of `deadline_ms`, and
                                            a late one takes nothing back.
                                            `more_not_read: true`
                                            (else absent): it stopped with
                                            fewer, at that depth or out of time,
                                            so others may match. No total.
                                            The sessions of one conversation (V0055)
                                            are one row too, put together AFTER the
                                            ranking: the best hit keeps its place
                                            and score, and `ways: [{session_id,
                                            display_name, summary?, origin?}]` names the
                                            others that matched, each with its own
                                            text; then the row has `origin` too. No score changes, and other
                                            rows keep their order.
                                            `tree=flat` keeps every session.
POST /api/sessions/backfill-project-key     v0.44 X3 — fill NULL
     [?apply=true]                          `sessions.project_key` from the row's
                                            `repo_root`/`cwd`, every kb, through
                                            each kb's storage actor (the daemon
                                            stays the single writer; a run that
                                            changed rows bumps the index
                                            generation). Dry-run unless
                                            `apply=true`. Returns {apply,
                                            would_change, changed, kbs[{kb,
                                            would_change, changed}],
                                            degraded[]}. CLI: `kb sessions
                                            backfill-project-key [--apply]`
                                            (direct index.db open only when no
                                            daemon answers).
POST /api/sessions/backfill-tree             V0047 — fill NULL
     [?apply=true]                          `sessions.parent_session_id` /
                                            `root_session_id` /
                                            `project_slug` on omp rows, from
                                            the CLI's host-side tree walk
                                            (`kb sessions backfill-tree`).
                                            Cap 500 items/request; unsafe
                                            tokens 400. Dry-run unless
                                            `apply=true`. Returns {apply,
                                            would_change, changed,
                                            unmatched, kbs[{kb,
                                            would_change, changed,
                                            unmatched}], degraded[]}:
                                            the counts are rows (would_change/
                                            changed) and items (unmatched).
POST /api/sessions/links                    an agent's command says which session it
                                            opens from which, before it does and how
                                            it went: `{request, kind:
                                            way|handover|started|question, state:
                                            planned|opened|failed, term, session?,
                                            from:{harness, session_id},
                                            child:{harness, session_id}}`. Ordinary
                                            login; always written as `by: agent`, and
                                            only for the verified session of the
                                            terminal `term`, else 409
                                            `urn:kb:errors:link-not-confirmed`. The
                                            same `request` twice is one link. It
                                            starts and types nothing. Returns
                                            `{changed}`; 400 for any other body, 500
                                            `urn:kb:errors:links-not-kept` when the
                                            ledger cannot be written or is of a newer
                                            kb (it is left untouched). Sent by `kb
                                            sessions handoff --transplant` and `kb
                                            dispatch ask`
POST /api/sessions/backfill-links
     [?apply=&kb=&after=&limit=]
                                            read the saved sessions once for which one
                                            each came from, a page at a time (`limit`
                                            default 20, at most 100). Body, optional:
                                            `{omp:[{session_id, kind, from}]}`, what
                                            the headers of the omp files on the host
                                            say. A dry run unless `apply=true`; a
                                            second run changes nothing. Returns
                                            {apply, read, links:[{session_id, from,
                                            kind, proof, n?}], next?:{kb, after}};
                                            `next` is absent at the end. CLI: `kb
                                            sessions backfill-tree --links`
POST /api/sessions/relink-files              recompute where every stored session
     [?apply=true]                          file leads, from its recorded path
                                            with this daemon's corpora and
                                            `[host_paths]`. Run it once after
                                            either changed. Dry-run unless
                                            `apply=true`; a second run changes
                                            nothing. Returns {apply, scanned,
                                            would_change, changed, kbs[{kb,
                                            would_change, changed}] (by where
                                            the sessions are stored),
                                            targets[{kb, linked, on_disk,
                                            unlinked, rows}] (by where the files
                                            lie; a low `on_disk` beside `linked`
                                            means a wrong line in the table),
                                            without_files[], degraded[]}. Counts
                                            are rows; no path is in the answer.
                                            CLI: `kb sessions relink-files
                                            [--apply]`.
GET  /api/why?path=<file>                   R2 — the WHY assembler: the past
                                            sessions that touched a file + their
                                            prompt/decisions/commits. Basename-
                                            matched, exact/fuzzy labelled.
                                            Cross-kb. A session that only copied
                                            the message in which an older one
                                            changed the file is left out. CLI:
                                            `kb why <file>`.
GET  /api/artifacts/{kb}/{id}/sessions      AS — the sessions that worked with
                                            THIS artifact, newest-first. Matched
                                            EXACTLY on the corpus-resolved
                                            `session_files.target_artifact_id`
                                            (no same-name false positives). Each
                                            session reports the DISTINCT actions
                                            it took (`read`/`wrote`/`edited` —
                                            not collapsed to one), an `authored`
                                            flag for the artifact's origin
                                            session (lance `kb_session`, unioned
                                            in even with no file row), its
                                            `first_user_prompt`, and — for the
                                            top mutating/authoring sessions —
                                            `decisions`+`commits`. Powers the
                                            reader rail's filterable Sessions
                                            panel. Cross-kb. CLI: `kb sessions
                                            of <artifact-id-or-path> [--kb]`
                                            (W4 — previously unreachable from
                                            the CLI at all).
                                            `written_by` is the ONE session that
                                            stands for the document:
                                            {session_id, kb, display_name,
                                            harness, at, how: wrote|edited|kept,
                                            others}. A copy kept from the folder of
                                            a session is `kept`, with that session
                                            and `at` = when it was kept. Else it is
                                            the session the
                                            document's own `kb-session` tag
                                            names, else the earliest that wrote
                                            it, else the earliest that edited
                                            it; a session that changed more than
                                            20 documents of the corpus is not
                                            named, and a helper session is shown
                                            as the one the person started.
                                            `others` counts the other sessions
                                            that wrote or edited it. Absent when
                                            none is known, and on a session
                                            capture. Surfaced, never scored.
                                            A session that only copied the message
                                            in which an older one wrote the document
                                            is not among its writers.
                                            Rows are matched on corpus AND id
                                            (the same path in two corpora is one
                                            id). A moved document keeps the
                                            sessions of its earlier ids, each for
                                            the time it had that id, and an old
                                            id answers for where the document is
                                            now. An unknown kb is a 404.
GET  /api/sessions/by-commit?sha=<sha>      kb-code Wave 0 (W0.6) — the
                                            sha→session reverse lookup: every
                                            session_commits row (newest
                                            capture only, #11) whose `sha` OR
                                            `sha_full` (V0025) starts with the
                                            given full/short sha (>=7 hex
                                            chars — shorter is 400). Cross-kb.
                                            v0.46 SEG-A — each match names
                                            `segment_of` (the chain's raw id)
                                            when the commit sits in a
                                            continuation part, and `?session=
                                            <id>` keeps only matches whose
                                            `session_id` OR `segment_of` is
                                            that id (a `Kb-Session:` trailer
                                            carries the RAW id).
                                            A copy of the conversation that made the
                                            commit is no match while the one it was
                                            copied from is.
                                            CLI: `kb sessions by-commit <sha>`.
GET  /api/sessions/commit-map               kb-code Wave 0 (W0.6) — the flat,
     [?since=<unix>&limit=N&offset=N]        offset-paginated bulk feed of
                                            every session_commits row (newest
                                            capture only, #11), across every
                                            corpus. Default limit 500, cap
                                            5000. Feeds kb-code's wave-3
                                            sha→session join precomputation —
                                            no per-row title/lance resolution.
                                            It is a feed of rows, not a sum: a
                                            copied commit is in it for each session
                                            that has it, so that `offset` stays
                                            exact.
                                            CLI: `kb sessions commit-map`.
GET  /api/sessions/by-job/{ulid}            W4/memo R8/ADD-2 — the grokclaude
                                            job join: every session whose
                                            transcript recorded a
                                            `session_research` row
                                            `kind="grok_job"` for this job
                                            ulid, tagged `driver` (a Claude
                                            Code session that INVOKED the job
                                            via a `grokclaude research|
                                            session|build|panel|fleet` Bash
                                            call) or `child` (the grokclaude
                                            job's own capture, W5). Cross-kb.
                                            CLI: `kb sessions by-job <ulid>`.
GET  /api/sessions/by-terminal/{term}       The sessions that ran in one kb terminal,
                                            last active first and one-shot runs last:
                                            `{term, sessions:
                                            [{session_id, kb, artifact_id, display_name,
                                            harness, started_at, ended_at,
                                            parent_session_id?, one_shot?}], degraded?}`.
                                            `one_shot` marks a run of `claude -p`,
                                            `codex exec` or `omp -p`, read from the
                                            stored transcript. It reads
                                            the terminal id in the head of each session's
                                            newest capture, found by the full-text index.
                                            The id is what the session's own environment
                                            said (`KB_TERM_ID`): a hint to find a session
                                            by, never a proof. A long session is listed
                                            once, as its newest part. No session is an
                                            empty list, also for a terminal that does not
                                            exist: the runner is never asked. `degraded`
                                            names corpora that could not be searched. An
                                            id that is not 1 to 32 of `a-z0-9` is 400.
                                            Ordinary auth, not the terminal tier's gate.
                                            CLI: `kb sessions handoff|read|show|brief`
                                            with a terminal id or address.
GET  /api/sessions/ledger                   W6/moonshots M4 — one project's
     [?project=<key>&days=N]                sessions/commits/decisions/
                                            research grouped by UTC calendar
                                            day over a trailing window
                                            (default 7 days, max 31). A pure
                                            VIEW over existing primitives
                                            (the daycard precedent) — no new
                                            tables, newest-capture-scoped
                                            (#11), federated (#28). `project`
                                            absent = every project in the
                                            window. Every calendar day in the
                                            window is present in the response
                                            even when empty. Segmented
                                            sessions (v0.46): `totals.sessions`
                                            is a LOGICAL count (a chain counts
                                            once) while each day's `sessions`
                                            array lists every PART, so summing
                                            the day arrays can exceed the total
                                            by design (context-pack, daycard,
                                            timeline and echoes likewise count
                                            parts). CLI:
                                            `kb sessions ledger [--project]
                                            [--days]`.
GET  /api/sessions/work [?project=&since=&limit=] A6 — kb-session-work/1: sessions grouped into pieces of work by a FIXED ladder of named terms, in ladder order: `tree` (children under their V0047 root), `segment` (V0045 parts folded into one logical session), `link` (one conversation: a handover, or another way of it; not a side question, nor a way in which nothing was said yet), `job` (a shared grok_job ulid), `slate_take` (a slate takeover edge, structure only), `cwd_time` (weak: singletons in the same folder within 1800 s). A group with two or more ways of one conversation has their number in `ways`. A ulid on more than 50 sessions is not joined (reported in `skipped` as `fanout_cap`); members are capped at 25 (`members_total` is the full count); the scan covers the newest 2000 rows per kb. Derived per request, nothing persisted, recency order only, no score. Newest-capture-scoped (#11), federated (#28). `since` defaults to 7 days back, clamped to 90; `limit` defaults to 50, clamped to [1,200]. The group `key` is not a permalink: a wider window can change it. No CLI verb yet.
GET  /api/sessions/folders                                              W3.A/P4 — the per-folder activity list (one row per folder; what a session copied of an older one is in the totals once). Powers the session gallery filter. CLI: `kb sessions folders`.
GET  /api/sessions/funnel                                               R9 — the activity funnel: searched → opened → edited → committed → commented. CLI: `kb sessions funnel`.
GET  /api/sessions/research-rollup                                      R9 — top research queries per project. CLI: `kb sessions rollup`.
POST /api/sessions/threads/save                                         P8 — save a folder's most-recent thread as an editable reading list. CLI: `kb sessions save-thread`. Body `{kb,title,artifact_ids[,narrative]}`; `narrative:true` (CT-E5) makes the list NARRATIVE-ordered — per session, four lanes: capture → artifacts touched (edits before reads) → memories produced (`kb_session`) → memories recalled (`memory_recalls`), each entry noting its lane, duplicates told once at their earliest lane. Only artifacts that resolve in the list's own corpus become entries (lists are single-corpus); anything else is COUNTED in the description, never listed as a tombstone. The description carries the ordering contract, each session's id + capture date, and the kb-code session-diff link when `[kb.*] code_url` is configured (a rendered link — kb never calls kb-code). Absent/false keeps the flat one-entry-per-session shape.


# slate — kb-slate/1, the per-project blackboard (SL2). DAEMON-WIDE, not
# {kb}-scoped: a slate keys on a PROJECT slug and a project maps to several
# kbs or none (D2), so the store is <state>/slates/<slug>/{ledger.jsonl,
# meta.json} — an append-only JSONL ledger under its own per-slug lock
# (invariant #6's SLATE amendment), never sqlite, never the storage actor,
# never a generation bump. Design: docs/research/kb-slate-design-2026-09.html.
#
# Posture (§8), the SAME graduation `/sessions/beat` + `/sessions/live-status`
# took and for the same reason: every route below rides `auth_bearer` and is
# deliberately NOT loopback-only, so the SPA board behind an identity-aware
# reverse proxy works. A non-loopback caller gets the SAME
# posts through a forced-scrub floor — `cwd` collapsed to its basename and
# NOTHING else (re-capping lines/bodies at OUTCOME_WIRE_MAX_CHARS would
# truncate every body and every sketch at kb.example.com; they already carry
# their own 200/2,000 caps). The ONE exception
# is the purge below, loopback-only HARD and checked inside the handler like
# `/sessions/presence`. Every response is `Cache-Control: no-store`. One trust
# tier: any identity may done/take-over/close; the two frictions (`anyway`,
# and pin reserved to `origin: human`) are the human-vs-agent role split kb
# already has, NOT an ACL. Reads never lock and never write — the cursor is
# client-side and `?since=` only drives the `seen` header.
GET  /api/slates                            every slate: {slug, head_seq, generation, updated_unix, closed, topics[], counts{now,warn,hand_unack,ask_open,take_live,take_stale,take_contested,found,idea,tried}, ask_for_you, sessions_served, generation_posts, live_takes?[{seq, subject?, line, session_id, age_secs}]}. `live_takes` = up to 20 takes that are still held (the ones `take_live` and `take_stale` count; a session silent for over 8 hours holds none), newest first, only those whose post carries a session id (join it to a live session by that exact id); the key is absent when there are none. `ask_for_you` = the asks that carry `waits_for_you` on the board: `to == "you"`, not closed, not answered by a person (since 2026-12-31 an agent's answer no longer takes one from the operator). `generation_posts` = posts written in the CURRENT generation, those a rotation carried over not counted (drops to 0 on `rotate`; `head_seq` never resets). The per-row "waiting" number = hand_unack + ask_open + take_contested + take_stale, summed CLIENT-side — the daemon never sums an attention number for you; the nav badge is the sum of `ask_for_you` over the slates that are not closed (absent counts 0).
GET  /api/slates/{slug}                     the digest (THE projection, `kb_core::slate::project`). `text` is byte-identical to what `kb slate open` prints. `?mode=full|hybrid` (hybrid = the session-start injection block), `?budget=` CHARACTERS not tokens (default 6,000 full / 2,000 hybrid — the daemon links no tokenizer, so a token budget would be a character budget in costume), `?topic=`, `?all=1` (no truncation), `?session=` (marks "your own asks with new answers"; NEVER written), `?since=` (the client-side cursor; drives the `seen #a → #b` header only). Response = SlateDigest + {generation, closed, carry_left_out?} (`carry_left_out`: posts still in play that did not fit in the last rotation and are in its archive only; absent at 0).
GET  /api/slates/{slug}?view=board[&topic=][&all=1] the SPA board projection: every shown post as a BoardCard = Projected + {body, marks_by[], has_sketch}. NEVER budget-truncated — the board scrolls. SLATE2: found/idea posts older than 14 days (unpinned, unmarked) are folded out of `sections.found_idea` and counted in `folded_found_idea`; `all=1` lists them. The digest read carries the same fold as `found_idea_folded` (off under `?all=1`). `has_sketch` is a ```mermaid fence in the body (D21: there is no `sketch` kind).
FOLDS (read time, nothing written; off under `?all=1`, in the delta and in an append's `displaced`): beside aged found/idea, a `now` posted 48 hours ago or more (its own time, not the chain root's; the newest one stays and carries `Projected.may_be_over`), an `ask` 7 days old or more whose asker's session is not live (never one addressed to `you`, nor the reading `?session=`'s own) and a `hand` unacknowledged for 14 days or more leave their section and its total. Pinned posts and warns never fold. Counted as `now_folded` / `ask_folded` / `hand_folded` on the digest and `folded_now` / `folded_ask` / `folded_hand` on the board. The counts `now`, `ask_open` and `hand_unack` of `GET /api/slates` and the append caps (20 asks, 10 hands) leave them out; `ask_for_you`, take conflicts, answer, done and accept do not change. `mode=hybrid` lists up to 6 live takes, contested first, then newest activity, one line of at most 120 characters each; `echo` is empty for three or more NOW lines (except under `?all=1`).
ASK ADDRESSING (AW): an `ask` may carry `to` (`you` · a harness from the closed six · `any`); `Projected.to` (ask/hand) and `Projected.last_answer {seq, line, who, age_secs}` (newest undropped answer over the edit chain; `answers` is counted over the chain too) ride the digest and board reads. `Projected.waits_for_you` (true or absent) marks an ask that still waits for the operator: to `you`, its newest version, no `done`, and no undropped answer of `origin: human`; absent from an older daemon, where a reader falls back to "to `you` with no answer". An UNACKNOWLEDGED hand that a later post of another session names (`re`, a `post:#n` ref, or `#n` in its line or body; marks, dropped posts and replaced versions do not count) carries `Projected.mentioned_by {seq, who, age_secs}` and renders `mentioned by claude/4b7e, 14 min ago`; `acknowledged` stays false, only `take #n` accepts. Read-only `kb slate wait` is a CLI loop over the slate SSE stream (`/api/events?filter=slug:<slug>`) plus the ledger read (`…/posts`). `ask_for_you` is 0 on a closed slate and counts a logical ask once (edit chain); a `done` on any version of an ask closes every version. The per-prompt delta carries new answers and dones on the reading session's OWN asks in full. every `who` object (a post's author, `last_answer`) carries an additive `session_id` — the author's full session id, present only when the post's provenance carries one; the digest `text`, the author tag and the ledger are unchanged.
GET  /api/slates/{slug}/posts[?since=&limit=]   RAW Post[] after a sequence number — the watch loop's refetch, the one read that hands back the ledger as written (minus the scrub floor).
GET  /api/slates/{slug}/posts/{id-or-seq}   one post unfolded: the body, its refs as display strings, and the thread beneath it (answers, done, drops, the edit that replaced it). `post:#n` resolves to that post's line, `kb:<kb>/<id>` and `mem:<id>` to a title, `session:<sid>` to the newest capture's title; `path:`/`job:`/`commit:`/`plan:` render verbatim with `resolved:false` — the daemon has no tree and never guesses.
GET  /api/slates/{slug}/delta[?since=&session=&budget=&limit=&kinds=]   the per-prompt lane: `{posts, hides:[{hide,by,reason,who,why}], text, truncated, filtered}`. `?kinds=` (D26) is a csv over the twelve kind words that narrows the posts AND the hides (a hide passes when its TARGET carries one of the kinds) and renders `text` from the narrowed set — the push adapters ask for `now,warn,hand,ask,answer` and leave found/idea/tried pull-only; an unknown word is a 400 `bad-kind`, never a silently empty delta, and an absent/empty `?kinds=` is `filtered:false`. `hides` is what makes a delta consumer's fold agree with a full projection (a later post can hide an earlier one). NO echo line and no digest header (the full digest's job); a non-empty `text` opens with the two-line untrusted-data frame — the digest's own sentence without its legend, counted inside `budget` — and an empty delta is still `""`. With `?session=`, new answers and other sessions' non-abandoned dones on that session's OWN asks (resolved over the edit chain) render in full right after the frame as `ANSWER #n → your ask #m · [who age · operator's answer|input to weigh]: <line>` (body capped at 600 chars) and `DONE #n closed your ask #m · [who age]: <line>`; the session's own posts are excluded and `?kinds=` narrows them too. Hooks and `kb slate delta` read this, never `…/posts`.
GET  /api/slates/{slug}/history[?since=&limit=] dropped and SUPERSEDED posts only, newest first, each naming the hiding post, its author and its reason. A `done` closes an item, it does not tombstone it, so it is never here. Current generation only; only `slates-search` and distill read the archives.
POST /api/slates-search                      search in the posts of every board. Body `{text, board?, tool?, since_unix?, until_unix?, limit?}`; answers `{posts, some, more, boards, unreadable, late, ms}`; see "One search, three questions" and "What a search on boards answers" below.
POST /api/slates/{slug}/posts               append any of the twelve kinds (now·warn·take·done·hand·ask·answer·found·idea·tried·drop·mark). Creates the slate on first post — there is no create verb. UNDER THE PER-SLUG LOCK: read meta → mint seq → validate → conflict + live-author checks against the #11 live registry → O_APPEND + fsync → atomic meta → project before/after at the DEFAULT budget → 201 `{post, displaced[≤5], displaced_total, nudge, head_seq}`. `displaced` is the poster's only feedback loop with the finite surface and never blocks the write (D18: room is never a reason to refuse a post); NOW, WARN, unacknowledged HAND and pinned posts are never displaced. Refusals are problem+json carrying `code` as an RFC 7807 extension member AND as `detail`'s `<code>: <text>` prefix: 409 slate-taken (with `holder{seq,line,harness,session_short,age_secs,liveness}`) · 409 slate-live-author (also for a drop, an edit or a closing `done` by an agent on a `now`/`warn` the operator wrote on the page, `origin: human` with no `session_id`, live or not; `anyway` passes) · 409 slate-closed · 413 for the size/count caps (open warns: 5, and beside them 3 of the operator's page) · 429 slate-rate · 400 bad-to (an `ask` whose `to` is not `you`, a harness or `any`; `hand --to` is not validated) / pin-is-human / no-ascii-art / already-done / kind-mismatch / bad-ref / ask-needs-question / found-needs-ref / self-mark / unknown-harness / control-char (a line break, a tab or another control character in any text field but `body`, which may hold line breaks and tabs only). The size caps, in characters: `line` 200, `body` 2,000, `topic`, `to` and `prov.harness` 40, `subject` 200, each ref 512, `failed` and `abandoned` 500, `prov.session_id`, `prov.model` and `prov.job_id` 200, `prov.cwd` 1,024 (413 line-too-long / body-too-long / field-too-long). A FULL SLATE REFUSES NOBODY: when an accepted post would take the ledger past 2,000 posts or 2 MiB, the daemon rotates first, inside the same request and lock (see `rotate`), then appends; the answer is the ordinary 201, and `slate.updated` tells `rotate` before the post (413 `slate-full` comes only from an older daemon). `re`, `supersedes` and `over` may name an older version of a post that a rotation carried over: they are stored as its current number. A duplicate plain `mark` by the same session returns 200 with the EXISTING post and writes nothing. A post with no session id is stamped `origin: unattributed`, never refused; `prov.user` comes from the resolved Identity (attribution, not authorization).
POST /api/slates/{slug}/asks/close         v0.44 F10: body `{ref, line, prov}` — append a `done` for EVERY open ask carrying the typed `ref` (a distill ask is `session:<sid>`), the open set decided INSIDE the per-slug lock (an ask is closed by a `done` that is not `--abandoned`, by an `answer`, or by a drop; a dropped closer closes nothing). Answers `{closed:[{ask_seq,done_seq}], head_seq}`; nothing open, or no such slate, is `closed:[]` with 200 — never an error, so concurrent callers all succeed and exactly one `done` lands. One `slate.updated` per appended done. CLI: `kb sessions distilled`. 409 slate-closed only when something WOULD be closed; 400 bad-ref. If a later `done` fails after earlier ones committed, the earlier ones are still announced and answered: the error status carries `{closed:[…committed…], head_seq, error}` and re-running the call closes the rest.
POST /api/slates/{slug}/close               append a terminal `now` (topic null) with `{line, prov}` and set `closed_unix` — appends refuse 409 slate-closed until reopen.
POST /api/slates/{slug}/reopen              clear `closed_unix`; appends NOTHING.
POST /api/slates/{slug}/cursor              D27 — a session REPORTS the newest seq it has been SERVED: `{session_id, seq, harness?}` → 201 `{session_id, seq, head_seq}`. Under the per-slug lock, `meta.json` `cursors` only; MONOTONIC (a lower report is ignored and rewrites nothing), bounded by `head_seq` (a higher one is 400 `bad-cursor`), and it EMITS NOTHING — `slate.updated` fires once per append (#24). Fire-and-forget from the CLI after a successful `open`/`delta`; NO read ever writes it. The projection derives `Projected.seen_by` (session_short of every other session whose cursor reached the post) and renders `seen by N` on whole-tier NOW/HAND/ASK lines; `GET /api/slates` reports `sessions_served`. A cursor is attribution, not acknowledgement of reading. A marker not advanced for 30 days is dropped the next time any marker is written (under the same lock; a read never drops one), so `seen_by` and `sessions_served` count the last 30 days; `rotate` keeps the markers of those 30 days. Temporary files left by an interrupted `meta.json` write are removed when the daemon starts.
POST /api/slates/{slug}/rotate              archive `ledger.jsonl` as `ledger.<gen>.jsonl` (every line, as written), start a new one with what is still in play, `generation+1`, `rotated_from`. Carried over, with the same `seq`, `id`, `at`, author and text: the current `now` of each topic, open warns, unacknowledged hands, open asks with their answers, live takes (with the hand they accepted), pinned posts, and the found/idea posts the digest still lists (14 days, or marked), with their marks. An edited post goes as its newest version. Dropped, done, displaced and expired posts stay in the archive, and so do plain `tried` posts. A carried line has `carried {from, root?, root_at?, versions?, author_at?}`: `from` is the generation whose archive holds the original line, so a reader of several generations skips carried lines. At most half of each cap is carried (coordination first, then answers, then finds, the newest of each); answers the lifecycle body + `{carried, left_out?}`. A rotation cut off by a crash is finished or undone at the next start or write; no post is lost. A number given to a post is never given again, also when the daemon was killed before `meta.json` was written. ONE directory per slug, always (never a `<slug>@2`, which the slug grammar refuses). `head_seq` does NOT reset — seqs stay unique across generations so a parked cursor still advances — and rotating neither closes nor reopens. Read markers stay. The daemon does the same by itself when a slate is full.
DELETE /api/slates/{slug}?purge=true        LOOPBACK-ONLY hard delete of the whole slate (checked inside the handler, like `/sessions/presence`); emits `slate.deleted`. `?purge=true` is required: an unqualified DELETE is a 400. There is no soft delete — the remedies for "too much" are drop, close and rotate.
                                            # SSE: slate.updated {slug, seq, kind, id, topic, re, hide, pin}
                                            # fires ONCE PER APPEND, never per read (#24); `kind` is the
                                            # post's kind or the lifecycle verb (close|reopen|rotate), and
                                            # `hide` is the seq this post removed from the shown set (a drop
                                            # or a supersede) or null. slate.deleted {slug} on purge.
                                            # Filter server-side with `?filter=slug:<slug>` on /api/events.

# dispatch — kb-dispatch/1, the read surface (kbt2 DISP12), `kind=start`
# (DISP22), `kind=send|stop|reply` (DISP23) and `kind=interrupt` (DISP33). The ledger is <state>/dispatch/ledger.jsonl (append-only, one row
# per act or outcome; see kb_core::dispatch). Every route rides `auth_bearer`
# and is an EMPTY 404 (like an unknown route, checked per request before the
# body is parsed and the ledger is opened) unless `[dispatch] enabled = true`.
# The two GETs write nothing and emit nothing; the POST writes the ledger.
# Who may act without a tap. Every POST under /api/dispatch, and the hook
# polls, refuse a request whose `Origin` is not the app's own: 403
# `terminal-origin-refused` (or the router's `origin-refused`), nothing
# recorded. A request with no `Origin` (hooks, extensions, the CLI) passes. An
# agent's `start`, `send`, `reply` or `resume` is free only when ALL of these
# hold: the verb's own chain rule; the session it names holds a kb-term
# terminal that the runner vouched for (a silent session keeps it, an ended one
# does not, and a beat alone proves nothing); and the request does not come
# from another address with a token or with no credential. `[dispatch]
# token_agents_free = true` lifts the last rule for token callers. Everything
# else is `pending-operator`, and the answer says which rule held it.
# Sessions the runner has not vouched for share ONE rate budget (6 acts a
# minute) and ONE children budget (3 open terminals), so a new session id
# buys nothing. At most 8 acts of one session, and 64 in all, may wait for the
# operator at a time: one more is a 429 `pending-cap`, recorded without its
# text. A text with a line that starts with `[kb-dispatch` is a 400: only the
# daemon writes that line. An act that the pause, a rate cap, the depth cap or
# a switched-off terminal tier refuses is recorded without its text too.
#
# The ledger starts a new file when it has grown by 8 MiB. The old file stays
# as an archive. The operator's policy goes on: the pause, the hands-off
# sessions, the standing rules and the stopped chains are copied into the new
# file with their own ids. So is every act that waits for the operator or for
# its delivery, so it can still be answered. Settled acts stay in the archive,
# and these reads no longer list them. A rule's `use_count` starts again at 0.
GET  /api/dispatch[?session=&state=&root=&kind=&limit=&cursor=]
                                            acts, NEWEST first: `{items:[act…], next_cursor}`. Each act carries `at` (when it was recorded) and `state_at` (unix seconds, always present: when its derived `state` was reached, else `at`). Acts are the kinds start|send|answer|ask|stop|resume|reply|rule|policy; approve, deny and outcome rows are NOT items, they feed an act's derived `state` and its `thread`. Filters AND together and an unknown value or parameter is a 400 `bad-filter`, never ignored: `session` = a CLAIMED sender (`from.id` of a session actor) or the target `to.session_id`, plus every act whose parent chain passes through one; `state` = csv of pending-operator|queued|delivered|seen|replied|refused|refused:<reason>|expired|cancelled|ended (`refused` matches every `refused:*`); `root` = `d-<n>`; `kind` = csv of the act kinds. `limit` default 50, clamped to 200; `cursor` = a seq, exclusive; `next_cursor` is null at the end. Each item carries the stored row plus `actor {label, kind, id, harness, strength}` (`label` is `operator` or `claimed`, from the STORED strength only; there is no `verified`), `root`, derived `state`, `unconfirmed` (a `seen` resting on an unconfirmed outcome) and `text`: ONE line the daemon renders (actor label, harness, session id, target, kind, state, parent/root) that the CLI prints verbatim. Off loopback the stored free text (`body.scrubbed`, `answers.*`, reasons) is re-scrubbed with the secrets floor before it leaves; `body.len` and `sha256` stay the stored values. CLI: `kb dispatch ls`.
                                            A waiting `start` also carries `cwd`, the full directory it would start in, but only on a read that passes the terminal tier's read gate (`X-Kb-Intent: terminal`, no token caller), here and on `GET /api/dispatch/{id}`. It is kept in memory only, never in the ledger, and is gone once the act is answered. Everyone else sees `to.cwd_basename`.
                                            A waiting permission request (PERMCARD) carries three more fields under the same gate: `cwd`, the folder its session works in as its beats report it; `shown_text`, the whole argument as the scrub left it (at most 64 KiB, in memory only, gone with a daemon restart or an answer), where `answers.args_scrubbed` is the capped line of the ledger; and `shown_cut: true` when that is not all of it, because the hook or the daemon cut it. Everyone else sees the capped line, as before. No event, log or push has any of the three.
                                            A waiting act carries `text_redacted: true` when the secrets scrub changed its text, so the text you read is not all of what would run or be sent, and a waiting permission request carries `target_unclear: true` when a file tool's input names more than one place. Both are absent otherwise. `consent_note` says the same in plain words.
GET  /api/dispatch/{id}                     one act (`d-<seq>`): the same fields plus `children` (id, kind, state, text, in seq order), `thread` (every row whose `of` is this act: approve|deny|stop|outcome, each with `at`, `actor`, `state`, `reason`) and `text` (the act line, then the thread and children). 404 `dispatch-unknown` for an absent id, a malformed id or a row that is not an act. CLI: `kb dispatch show|wait`.
POST /api/dispatch                          `{kind:"start", harness:"claude"|"omp", cwd, prompt, session_id?, parent_session?}` (unknown fields refused): start a NEW session. Same `auth_bearer` as the reads, plus `[terminal] enabled` (else the act is recorded and refused `terminal-disabled`, 409). The caller is classified by the terminal-tier gate: a request that passes it (SPA Origin + `X-Kb-Intent: terminal`, no token) is the OPERATOR (`strength: operator`); anything else is a claimed agent (`session_id` as sender, none = `kind: unknown`; always `claimed`, never `verified`). The ledger row is appended FIRST (scrubbed body, `to{harness, cwd_basename}`, `parent`/`depth`/`root`); a failed append launches nothing (500). Consent: the operator is free; an agent is free only for a NEW child terminal of its own chain (`parent_session` is absent or equal to its `session_id`, and the rules of "Who may act without a tap" above hold); anything else is `pending-operator`: recorded, 202, nothing launched. Caps, all derived from the ledger under one lock shared with `POST /api/terms` (start lock first, then the launch lock): depth 3 (a child of `d-N` is at `depth(d-N)+1`, a new agent root at 1) -> 429 `depth-cap`; 3 concurrent children per root -> 429 `children-cap` (an agent that is not itself a dispatched child has no root, so its own open starts are counted instead); 6 acts per minute per sender, refused ones counted -> 429 `rate-cap`; `[terminal] max_terms` with the same count as the launch route -> 429 `terminal-cap`; a global pause -> 503 `dispatch-paused`. The operator is exempt from depth, children and rate, never from `max_terms`. The operator label rests on the terminal-tier gate (Origin plus intent header), which a local process of the same user can forge: such a caller is labelled `operator` and is exempt from those three caps, so they bound honest agents, not a hostile local process. A refusal appends `outcome{refused, <reason>}` after the act. The terminal is created through the runner (the daemon spawns no process); the first prompt is pasted ONLY after the child's `start` beat has bound a session to the terminal, the session is not `blocked` and has been quiet for 3 s (no beat in that time; the `working` state itself is not a condition, because a start beat holds a session `working` for its whole stall window). It is never typed into a trust dialog or any blocked state: a blocked target ends `refused:target-blocked` (409 for a synchronous refusal); a child that never bound a session and went quiet within 60 s of the launch ends `refused:not-ready` (a refusal detail and the CLI line add a fixed hint chosen by the reason alone, no terminal byte read: the harness may be waiting at its folder-trust prompt for a directory it has not trusted; nothing was blocked; the ledger outcome row records the terminal id, the read routes do not expose it, and the CLI says the terminal was left open in kb-term) and the terminal is left running for the operator. The new terminal is made known to the daemon's binding directory at launch (the runner's pane pid, else a runner list), so the child's `start` beat binds without any browser listing terminals. The pasted text is `[kb-dispatch d-N from <harness> session <id> (claimed)]` (or `from operator`) on line 1, then the prompt. `session_id`/`parent_session` must be plain tokens (no space, control or shell metacharacter, at most 128 bytes) and the prompt 1..=31.5 KiB, with no control character other than tab and newline (CR and ESC included) else 400 `bad-request`. A text whose very first character is `/` is a slash command (operator ruling 2026-12-13): it must be a single line (a multi-line text starting with `/` is 400 `bad-request`) and for `kind=start` it is pasted ALONE, with no marker line, because the harness reads a slash command only when it is the first thing in the input; the attribution stays in the ledger row (sender, target, scrubbed text) and on the board. A text with leading whitespace before the `/`, or a `/` later on, is ordinary text and keeps the marker line. A slash text takes the same consent tiers, caps and refusals as any other text. A text starting with `@` is accepted like any other text (operator ruling 2026-12-14): the daemon passes it through verbatim after the marker line and says nothing about what the harness does with it. A start that fails after its act row is written (not launchable, ledger error) closes the row with `outcome{refused, invalid-request|not-launchable|ledger-error}`; a 500 detail never carries an internal error string. `202 {id, state, text}`: `text` is rendered by the daemon (the act line and `wait: kb dispatch wait d-N`). One audit log line per act (id, kind, sender, harness, cwd basename, final reason), never the prompt. CLI: `kb dispatch new`.
POST /api/dispatch                          `{kind:"send", to, text, session_id?}` · `{kind:"stop", of, session_id?}` · `{kind:"reply", of, text, session_id?}` (unknown fields refused; `kind=start` is unchanged). `to` is a session id or the start act `d-N` that made it (its bound child); `of` is an act id `d-N`; `text` is 1..=31.5 KiB under the start prompt's character rules (no control character but tab and newline: 400 `bad-request`, nothing written). A text whose very first character is `/` is a slash command (operator ruling 2026-12-13): it must be a single line (a multi-line text starting with `/` is 400 `bad-request`) and it is pasted ALONE, with no marker line, because the harness reads a slash command only when it is the first thing in the input; the attribution stays in the ledger row (sender, target, scrubbed text) and on the board. A text with leading whitespace before the `/`, or a `/` later on, is ordinary text and keeps the marker line. A slash text takes the same consent tiers, caps and refusals as any other text. A text starting with `@` is accepted (operator ruling 2026-12-14) and passed through verbatim after the marker line; the daemon does not interpret it. Same `auth_bearer`, same empty 404 when `[dispatch]` is off, same caller classification (the terminal-tier gate passing = operator, anything else a CLAIMED agent), same per-sender rate cap and start lock. The act row is appended FIRST; every refusal appends `outcome{refused, <reason>}` after it. Own chain only (`send` and `reply` also need the rules of "Who may act without a tap" above; `stop` needs only a session the live registry knows): an agent is free to `send` to a DESCENDANT (a child it started, bound by the delivered row's `to.session_id`, and theirs, three levels at most), to `reply` as the recipient of the act it answers (the text goes to that act's sender; an act the operator sent has no session to answer: 409 `no-reply-target`), and to `stop` an act it sent while it is still `queued` or a start whose bound child descends from it; the operator is free for any session. Everything else is recorded `pending-operator`: 202, nothing delivered, nothing cancelled (the tap that releases it is not part of this release; approving such an act appends the row and delivers nothing). A stop that waits for the operator is written without `of` (the act it names is in `parent`), so it cannot cancel anything. A free `send`/`reply` is pasted through the delivery service into the target's kb-term terminal, `[kb-dispatch d-N from <harness> session <id> (claimed)]` (or `from operator`) on line 1; a busy target holds the act `queued` and it is typed at the target's next `turn_end` beat within 15 minutes, else it expires. After a daemon restart the registry is empty and an idle child never beats, so a `send`, `interrupt` or `ask` (and an operator approve of one) first re-derives the target's binding from the RUNNER's attestation (op `term_sessions`: the harness's own per-process record matched to the pane pid, cwd and start time; claude and omp; never the ledger or the cwd hint; nothing persisted): a session the runner does not attest, a terminal it no longer lists or an old runner leaves `unknown-target` as before; a `reply` re-derives the answered act's sender the same way. The CLAIMED sender (a `session_id` the live registry has no terminal for) is re-derived through the same call, for every verb except `answer` and for `kind=start`, so an agent that was mid-turn across the restart still counts as a session the registry knows: it stays `claimed` strength, its act line names the attested harness, an unattested sender keeps `pending-operator`, and an operator caller makes no sender call. A request the global pause or the rate cap refuses makes no runner call. Refusals, in order, each with its own problem type: global pause 503 `dispatch-paused` (`send` and `reply` only: a `stop` is admitted during a pause, operator ruling 2026-12-13, because it types nothing and only takes work away); rate cap 429 `rate-cap`; sending to yourself 409 `self-direction`; an unknown session or unknown `d-N` 404 `unknown-target` (a start not yet bound to a session: 409 `unknown-target`); a registry-known session that is not running in kb-term 409 `not-in-kb-term`; a stopped chain 409 `target-stopped`; the same sender, target and body within 60 s (refused, cancelled and expired acts ignored) 409 `duplicate`; an open send/ask path from the target back to the sender (A to B to A, A to B to C to A, replies are never edges) 409 `cycle`; a blocked target 409 `target-blocked`; a hands-off session 409 `hands-off`; a terminal whose input line still holds text an earlier delivery left there and could not clear 409 `input-dirty`. The daemon submits every text it composed (start, send, reply, resume, ask, interrupt) with the explicit key path, so a slash or `@` text is submitted like any other. Before every paste of dispatch text the daemon sends ONE Ctrl-U on the hidden viewer, so an operator's unsent draft in that terminal is discarded (it is never submitted glued in front of the text); a failed Ctrl-U pastes nothing, marks the terminal dirty in memory and refuses `input-dirty`, and the next delivery's Ctrl-U clears the mark when it succeeds; a blocked target gets no Ctrl-U (it is refused `target-blocked` first), and answer keys for a permission or question dialog send none. If the Enter is refused after the paste (anything but `busy`), the daemon sends ONE more Ctrl-U to clear the line it filled and records `refused:<reason>`; when that cleanup fails too the terminal is marked dirty in memory and each later delivery to it is refused `input-dirty` until its Ctrl-U succeeds. A `busy` Enter keeps the paste and retries only the Enter, with no cleanup. `stop`: a queued act is cancelled now and its held text dropped (including your own start while it is still `queued`, its terminal left running); a RUNNING own child is not interrupted and no key is sent and no terminal is killed, the stop is recorded and no further act is delivered to that child or its descendants; a final act is 409 `not-stoppable` and its detail names the act's final state (`d-N already ended: refused:not-ready`); an unknown `of` is 404 `dispatch-unknown` with no row. A delivered `send` becomes `seen` with `unconfirmed` at the target's next `prompt` or `turn_end` beat (the beat carries no prompt text, so our message cannot be told from the operator typing; the pending list is memory only and a restart drops it), and an act becomes `replied` when a live `reply` row names it. `202 {id, state, text}` like start. CLI: `kb dispatch send|stop|reply|wait --until`.
POST /api/dispatch                          `{kind:"ask", to, text, session_id?}` (DISP36, a side question by linked fork; unknown fields refused). `to` is a registry-known session id or the start act `d-N` that made it (its bound child), running claude or omp (another harness: 409 `ask-unsupported`, the act closes); NO kb-term terminal is needed because nothing is ever pasted. Consent is `send`'s: the operator is free; an agent is free only to a DESCENDANT of its own chain; anything else is `pending-operator` (202, nothing runs until the operator's `approve`, which appends its row and delivers nothing). Same refusals, in order, as `send`: global pause 503 `dispatch-paused`, rate cap 429 `rate-cap` (asks count), `self-direction`, `unknown-target`, `ask-unsupported`, `target-stopped`, `duplicate`, `cycle`. The daemon spawns NOTHING and runs no model: the asking CLI runs the harness's own fork locally (`kb dispatch ask`). The act line and the 202 `text` carry `side-question of <session>`, and an ask act (and its answer) carries `side_question {of_session, fork_session_id?}`; this is a ledger label only, the fork session itself is an ordinary session and is never hidden or filtered in the sessions lists. `202 {id, state, text}` like send.
POST /api/dispatch                          `{kind:"answer", of, options:[label,..], session_id?}` (DISP41, unknown fields refused): answer a Claude `AskUserQuestion` the ask hook recorded (`of` is the question act `d-N`). One `options` label per recorded question, in order, matched EXACTLY against the recorded set: a label that was not offered (free text, "Type something"), a wrong count or a case difference is 400 `option-not-offered`; multi-select questions are never recorded (400 `question-unsupported`). Nothing is written for a 400/404. Consent: the operator's tap (SPA gate) is `free`; ANY agent caller is recorded `pending-operator` (202, the consent card names the agent and the chosen option) and only `POST /api/dispatch/{id}/approve` releases it. Refusals after the answer row is written, each closing it with `outcome{refused, reason}`: global pause 503 `dispatch-paused`, rate cap 429, `self-direction` and `hands-off` (agents), and 409 `stale-block` when the question is no longer pending (already answered, expired, replaced by a newer question of the same session, or older than the hook's wait plus 10 s). When a question closes (answered, given up, expired or replaced), every answer still waiting on it is refused `stale-block`, so a late Approve finds a refused act. `202 {id, state, text}`. A bodiless 404 unless `[dispatch] enabled` and `[dispatch] ask_hook` are on. The `kb dispatch answer` verb posts this.
POST /api/dispatch                          `{kind:"resume", to|of, text, session_id?}` (exactly one of `to`/`of`, a session id; unknown fields refused): launch a FINISHED session again and paste `text` into it (DISP32). The daemon starts the harness through the runner with the session's own resume id in the session's recorded working directory, then pastes the text exactly like `kind=start` (the same readiness gate: the child must bind and be quiet for 3 s, never into a blocked terminal; same marker line, a `/` text pasted alone; same `text` rules, an `@` text passed through verbatim). ANY chain member id of a long (segmented) session resolves to the same session: the raw harness id of the chain's TAIL part (an omp child resolves to its root session, an unsegmented session to itself); harness and cwd come from the tail part's capture. Same `auth_bearer`, caller classification, rate cap, start lock and `[terminal] max_terms` as `kind=start`; a resume holds a children slot like a start. The ledger row is `kind: resume` with `to{session_id: <raw id>, harness, cwd_basename}` and the scrubbed body; the raw text and the raw cwd stay in memory only. Refusals, in order: global pause 503 `dispatch-paused`, terminal tier off 409 `terminal-disabled`, depth 429 `depth-cap`, rate 429 `rate-cap`, resuming yourself 409 `self-direction`, no kb holds a capture of that id 404 `unknown-target`, the session is running (a live registry row, a bound kb-term terminal, or an earlier resume still launching) 409 `target-live` (use `send`; right before the launch the runner is asked who holds the session, and one that still runs, however silent, is `target-live` too, with where it runs in `detail`), not claude or omp or no known absolute cwd 409 `resume-unsupported`, a transcript the daemon knows is too large (the live registry's capture note says `over_cap`, or reports more than 48 MiB; an unknown size is allowed) 409 `resume-over-cap`, the session (any id of its chain) is hands-off 409 `hands-off` or its chain was stopped 409 `target-stopped` (both re-checked when the operator approves), the session already reaches the sender through open acts 409 `cycle`, the same sender, session and body within 60 s 409 `duplicate`, then consent, then the caps (`terminal-cap`, `children-cap`). Consent: the operator, or an agent resuming a session that descends from its own chain, is free; anything else is `pending-operator` (202, nothing launched) and the approve route re-resolves the session and its cwd NOW, re-checks liveness and the caps, then launches (an edited `text` may be approved after a restart: the cwd is re-derived, so a lost raw text is not `text-lost` for a resume with an edited text). While a resume is `pending-operator` its act carries `resume_cost {bytes?, segments}`: the chain length and, only when the live registry knows it, the transcript size; computed at read time, never stored, never scored, no dollar figure. DISPFIX2 (operator rulings 2026-12-14): a STOPPED session is resumable by the OPERATOR. The operator's own resume, or the operator's approve of an agent's resume, first appends an operator `policy` row with reason `stop-lifted` (naming the session, `of` = the resume act; the board shows `stop lifted by operator` in the act's thread) and then launches; the lift clears that session and its sub-sessions until a NEWER stop is written. When that launch is not accepted (a cap or the runner refused it, or the service refused the act) the daemon appends an operator `policy` row with reason `stop-lift-undone` (same session, `of` = the resume act) and the session reads stopped again; a launch that is held or delivered keeps the lift. An agent's own free resume of a stopped session stays 409 `target-stopped`; an agent's resume of a stopped session that is not its own chain waits as `pending-operator` and its act carries `consent_note` saying plainly that approving lifts the stop. A binding whose terminal the runner no longer lists (killed with no `end` beat) does not count: the resume route re-lists the runner and treats that session as unbound, while a directory that was never refreshed keeps the binding. A session the registry has gone silent on (`presumed_ended` after hours of quiet) is NOT finished while a kb-term terminal is still bound to it: a `send` or `interrupt` reaches it and a resume is 409 `target-live` (the detail names `send`); with no terminal to consult (it runs outside kb-term) the registry's word stands, and the `consent_note` of a pending resume and the `target-finished` detail say to close the old window first if it is still open: the start itself is refused when the runner sees the program, and it does not see every one (another machine's, or with an older runner). A resume of a session the registry shows running that no kb holds a capture of yet is 409 `target-live`, not `unknown-target`. An open interrupt counts as an edge of the `cycle` check, and a pending resume's cycle check is re-run when it is approved. `consent_note` (additive, only on a `pending-operator` act, derived at read time, never stored) also carries, on a pending `ask`, that approving runs a fork that costs tokens on the operator's account. Under the default `[dispatch] draft_guard = "clear"` a message is pasted after the readiness gate regardless of what the operator is typing; with `draft_guard = "hold"` it is held while the operator types into that terminal (DRAFTQ, see the row below). A `send` to a session whose terminal is paused (409 `target-paused`), being paused (`target-pausing`) or being resumed (`target-resuming`) is refused with those words (BPH-S2; `resume` there is the terminal-tier route, not the dispatch verb). A `send` to a session that has ended (the registry says finished or presumed ended, or only a capture of it is known) is 409 `target-finished` with a hint naming `resume`, never held for an extension that is gone. `202 {id, state, text}` like start. The `text` is sorted like any slash text (see the DISPSLASH row): a panel opener is refused for every caller, and an unknown slash command waits for the operator even for a session of the sender's own chain. CLI: `kb dispatch resume`.
POST /api/dispatch                          `{kind:"interrupt", to, text, session_id?}` (DISP33; unknown fields refused): ask to STOP the target's current turn and then deliver `text`. `to` and `text` follow `send` (a session id or the start act `d-N`; text 1..=31.5 KiB under the same character rules, a leading `/` slash command allowed and pasted alone, a leading `@` allowed and passed through verbatim after the marker line). An interrupt is NEVER free and is never granted by a standing rule: every caller, the operator's own SPA gesture and an agent's own child included, is recorded `pending-operator` (202, `{id, state, text}`); nothing is sent and no key reaches any runner until the operator approves it (`POST /api/dispatch/{id}/approve`, operator-only, as for any act; the ledger itself refuses to write an interrupt row with `consent: free`). Same `auth_bearer`, empty 404 when `[dispatch]` is off, caller classification, start lock and ledger-first order as `send`; the same refusals in the same order (pause 503, rate cap 429, self-direction, unknown target, not in kb-term, stopped chain, duplicate within 60 s, cycle) plus 409 `interrupt-unsupported` (the target's harness is not claude or omp: an interrupt was only observed on those two) and 409 `target-finished` (the session is over; the detail names `resume`, the verb that continues a finished session). On approve the target is re-resolved and every refusal is re-checked (pause, hands-off, stopped chain, blocked, finished): a WORKING claude or omp target in kb-term gets exactly one `Esc` key, then one Ctrl-U (the line is cleared before every paste, so a draft is discarded), then the usual paste and Enter, in that order; a blocked target is refused `target-blocked` with no key; a target that is not working (waiting, cold, stalled) gets one Ctrl-U then the plain paste, no Esc, and the act's `delivered` row says `not-working-plain-send`; after an Esc the `delivered` row says `unconfirmed` (no Interrupt beat is wired, so the act later reads `seen` (unconfirmed) at the target's next `prompt` or `turn_end` beat like any send). DISPINT: the `Esc` goes out once and the paste once; a busy Enter after them is retried every second by the delivery pass (not only at a `turn_end`, which may have fired mid-attempt), and a `prompt` beat for the target after the paste ends it `delivered` (`unconfirmed`) without another Enter. An interrupt whose text still was not submitted 60 s after the `Esc` (`INTERRUPT_SETTLE_SECS`) ends `refused` with reason `interrupt-not-confirmed` after one Ctrl-U cleanup of the input line; the 15-minute queue TTL still ends it `expired` (`ttl`) with the same cleanup. A busy answer from the runner holds the act like a send and the retry never sends a second Esc, and clears the line again only when the paste itself had not landed. An omp session OUTSIDE kb-term is held for its own extension (the act stays `queued` once approved) and its claim answer carries `interrupt: true`; the extension aborts the turn before it injects the text, or reports `failed` with reason `interrupt-unsupported` or `not-idle`. Approve may carry `{"text": ...}` to rewrite the message as for a send (`text-lost` after a daemon restart). CLI: `kb dispatch interrupt`; there is no approve verb.
POST /api/dispatch                          DISPSLASH, slash commands in `send`, `reply`, `interrupt`, the `start` first prompt, the `resume` text and the operator's approve (edit or not): a text whose first character is `/` is sorted by ONE pure, table-driven function on its first token (lowercased; arguments never change the class; a name outside `[a-z0-9_-]`, such as `/a:b` or `//x`, is unknown) against the TARGET's harness into three closed classes. (1) FREE: `/compact` and `/clear` for claude, plus a catalogue command (`GET /api/terms/commands`) the operator authored in the overlay or a shipped `kb` group item (omp skills); shipped default `slash` items never count; omp has no built-in free name. A bare free command follows the consent rules of the verb unchanged. An agent's free command WITH words after it (`/compact keep the plan`) is always `pending-operator`, because it is pasted alone and the words would reach the session with no line that names their sender; its `consent_note` says "The words after this command reach the session with no line that names their sender.". (2) PANEL: a closed claude list of built-ins that open an interactive panel that only Esc closes (`/cost /config /model /help /resume /permissions /mcp /plugin /ide /export /tasks /bashes /sandbox`). Panel is checked FIRST and wins over the catalogue; a target whose harness is not known is checked against the claude panel names too (nothing is Free for it). It is refused for EVERY caller, the operator included: the act row is written, then `outcome{refused, slash-panel}`, 409 `urn:kb:errors:slash-panel` (`{id} refused: slash-panel; /name opens a panel in the terminal that only Esc closes, so it is not pasted`); nothing is pasted and no text is held; an approve re-classifies at approve time, because the catalogue may have changed, and refuses the same way. (3) UNKNOWN: everything else. An agent's act is `pending-operator` even for a child of its own chain (202, raw text held in memory), and its `consent_note` (derived at read time from the scrubbed body, the target harness and one catalogue snapshot per read) says "This command is not known to kb and may open a panel that only Esc closes."; approving it delivers it. The operator's own send, start, reply or resume delivers with no second tap. HOLD AFTER A SLASH: the daemon cannot see whether a delivered slash command left a panel open, so after ANY delivered slash text the NEXT paste to that terminal is held (the act stays `queued`) until a `prompt` or `turn_end` beat of the bound session strictly after the delivery shows the target took input, or until 20 s have passed (`SLASH_SETTLE_SECS`); past the window the later act is delivered anyway and its `delivered` row says `unconfirmed-after-slash`, so the board says it may not have landed. That reason wins over `not-working-plain-send` on an interrupt that was a plain send and was released after the window. The mark is memory only (a restart or a ended session drops it); the queue TTL still ends a hold `expired`; an interrupt that already sent its Esc is not held; the daemon never sends Esc on its own initiative. DISPSLASH2: a `working` target that stays `working` after a delivered slash command with no beat of any kind (tool, status, prompt or turn) for 20 s since the delivery and since its last beat is delivered anyway and flagged `unconfirmed-after-slash`, within the window plus one 1 s tick (a command that ran no turn sends no `turn_end`); a `turn_end` releases it at once with no flag, a recent beat keeps it held, a `blocked` target still refuses `target-blocked`, and the queue TTL still ends the hold `expired`. The record of the slash delivery lasts only for its aftermath: it is dropped when any later non-slash text is delivered to that terminal, when a `turn_end` arrives, and is ignored once older than the queue TTL. Because `/clear` and `/compact` post no `prompt` beat from the hook and `/clear` sends no `turn_end`, the settle window is always the release path after `/clear`: the next send waits the full 20 s and is flagged `unconfirmed-after-slash`.
POST /api/dispatch                          DRAFTQ, the draft guard for a `send`, `reply`, `interrupt`, `start` first prompt or `resume` text (`[dispatch] draft_guard`, default `clear`: the one Ctrl-U before every paste, unchanged). With `hold`, while the daemon's own relay saw operator input for the target terminal in the last 20 seconds (a browser keystroke frame on the terminal WebSocket, or the composer's paste, Enter or keys route; pane text is never read) the daemon sends nothing to it, no Esc, no Ctrl-U, no paste, no Enter: the act stays `queued`, the delivery service appends ONE `outcome{queued, reason:"held:operator-typing"}` row for it (never one per retry), and every act read (`GET /api/dispatch`, `GET /api/dispatch/{id}`, `kb dispatch show`) carries `hold_reason:"held:operator-typing"` on that queued act and the same words in its `text`. The hold is retried every second and at the target's `turn_end`, is released the moment the terminal has been quiet for 20 seconds (the held act is then delivered with its one Ctrl-U as usual, so a draft is lost once the operator stops typing), and ends `expired` at the 15 minute queue TTL. It never applies to an Enter-only retry, an answer key, a kill or a launch. Typing from a client that does not go through kb (an ssh tmux attach) is not seen.
                                            # SSE: dispatch.updated {seq, id, kind, of?, root, state, from_session?, to_session?, act_from_session?, act_to_session?}
                                            # is emitted by the WRITE path ONCE PER APPEND, never per read (#24).
                                            # ids and the derived state of the affected act ONLY: never body,
                                            # args, question or reason text. Filter server-side with
                                            # `?filter=session:<sid>` (matches from_session, to_session, act_from_session or act_to_session:
                                            # the last two are the AFFECTED act's sender and target, so an outcome for an act the
                                            # session sent matches too).

# dispatch — the OPERATOR-ONLY mutations (kbt2 DISP14) and the policy read. Each
# mutation is gated IN THE HANDLER by the terminal-tier gate, unchanged: an exact
# Origin (absent fails closed), `X-Kb-Intent: terminal`, token callers refused,
# the loopback bypass does NOT apply; `[terminal] enabled` is therefore needed
# too. `[dispatch] enabled = false` answers an EMPTY 404 first, before the
# ledger is opened. Each appends operator-strength rows (`from.kind` operator)
# and fires `dispatch.updated` once per row (that one event covers every
# consent change: a pending act appearing, being approved, denied or expiring;
# there is no `dispatch.pending` event and no stream of its own). Only `approve`
# delivers anything (below). Errors are problem+json: `dispatch-unknown` 404
# (absent id, malformed id or a row that is not an act), `dispatch-not-pending`
# 409, `dispatch-bad-request` 400, `expired` 409, `text-lost` 409,
# `text-redacted` 409, `payload-too-large` 413. 200 body: `{ids:[<new row ids>], state?}`; a
# no-op (already paused, already hands-off, nothing left to stop) is a 200
# with `ids: []`, no row and no event.
POST /api/dispatch/{id}/approve             the operator's tap RELEASES a `pending-operator` act (any other state is a 409 `dispatch-not-pending`; an `expired` one is 409 `expired`). When the act carries `text_redacted`, an approve without an edited text is 409 `text-redacted` and writes nothing: the card hides a part of what would be sent. An approve with your own `text`, or a deny, works. Optional body `{"text": "..."}` edits the text first (send, reply, interrupt, start and resume only; the same character rules as the original, a 400 `dispatch-bad-request` before anything is written; `text` on a stop is a 400). The approve row is appended (an edit rides it as the scrubbed new text with `reason: "edited"`), then the act goes through the SAME path as a free act of its kind: a send/reply re-resolves its target NOW and the delivery service re-checks pause, hands-off, blocked, stopped and busy (a busy target holds it `queued` until its next turn end; the pasted marker line still names the ORIGINAL sender and, after an edit, adds `edited by operator`); a start re-runs the launch block with the terminal and children caps; a stop writes a NEW operator stop row that carries `of` (the only row that cancels; the stranger's pending stop row never carries it), cancels the act if it was not delivered, or closes the running child's chain. 200 `{ids:[approve row id, (the new stop row id)], state}` where `state` is the FINAL derived state, which may be `refused:<reason>` (the approve row stays: an honest audit). The raw text of a pending act is held in the delivery service's memory only (the ledger keeps the scrubbed copy and `body.sha256` hashes THAT, so it cannot show the raw text equals the stored one); after a daemon restart the text is gone and an approve answers 409 `text-lost`, writes nothing and never delivers the scrubbed copy: deny the act, or approve it with an edited `text` (a start also lost its raw cwd, so it is always `text-lost`). A pending act expires 5 minutes after it was recorded: the daemon's 1 s loop writes `outcome{expired, reason: "pending-expired"}` and drops the held text; an approve past the window writes that row itself and answers 409 `expired`. Each act carries `expires_at` (unix seconds, only while `pending-operator`) and, after an edit, `edited {at, body}`. The ONLY writer of an approve row. CLI: none (`kb dispatch ls --pending` only lists).
POST /api/dispatch/{id}/deny                deny a `pending-operator` or `queued` act; appends one `deny` row (the act reads `refused:denied`) and drops any held text.
POST /api/dispatch/{id}/claim               the omp extension seam (DISP35), LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon; the answer carries the act's raw text, which no ledger read holds, so only the named session's caller gets it): body `{session_id}` (unknown fields refused). The target session's own extension takes the text of an act held for it, ONCE: `200 {id, text}` where `text` is the daemon-composed injection (the `[kb-dispatch d-N from ...]` marker line, then the raw text; a slash command alone, no marker). The text leaves the daemon's memory before the answer returns and never touches disk or a log; the ledger gets one `outcome{queued, reason: claimed}` row from the claiming session (claimed strength, never `operator`, whatever the request carries) and the act stays `queued`. An act is held only when a FREE act (the operator's, or an agent's on its own chain) is sent to a registry-known omp session that is not bound to a kb-term terminal; for 15 minutes, then `expired`. A session still in kb-term's bind window is held too; once its terminal binds, the sweeper closes the act `refused:bound-to-kb-term` (within seconds). 403 `not-target` (not addressed to that session), 403 `loopback-only` (a non-loopback client without the daemon token, XFF walked; the hold is untouched), 404 `dispatch-unknown`, 409 `claim-refused` (`already-claimed`, `not-queued`, `not-held`, `expired`), 409 `bound-to-kb-term` (the session runs in kb-term; the runner paste is its only path, no double delivery), 409 `hands-off` / `target-stopped` (the act is closed), 429 `rate-cap` (claim and report attempts, refused ones included: `2 x 6` a minute per session, except a 403 `not-target` or `not-claimer`, which is refunded so a caller naming another session's id cannot burn that session's budget), 503 `dispatch-paused`, 400 on a bad body. Same `auth_bearer`; an EMPTY 404 when `[dispatch]` is off.
POST /api/dispatch/{id}/report              the omp extension seam (DISP35), LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon): body `{session_id, outcome: "delivered"|"failed", reason?}` (unknown fields refused). Only the session that claimed the act, once. `delivered` appends `outcome{delivered}` (the act derives `delivered`); `failed` appends `outcome{refused, reason}` with a reason from the closed set `extension-failed` (default) | `not-idle` | `send-error` | `unsupported` (the act derives `refused:<reason>`); `delivered` takes no reason, anything else is a 400. `200 {id, state}`. 403 `not-claimer`, 403 `loopback-only`, 404 `dispatch-unknown`, 409 `claim-refused` (never claimed, already reported, no longer queued), 429 `rate-cap`. Admitted during a global pause (it types nothing and records what already happened). A claim with no report stays `queued` until the 15-minute limit, then `expired`.
POST /api/dispatch/{id}/fork                 DISP36, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon; the answer carries the act's raw text / the target's resume id and cwd, which no ledger read holds, so only the named session's caller gets it), once: body `{session_id?}` (unknown fields refused). The asking CLI begins the fork of a RELEASED ask (derived `queued`: free, or approved). The caller must be the act's sender (a session sender names its own `session_id`; an ask made without a session is begun without one; an operator-made act is nobody's to begin: 403 `not-sender`). Under the start lock the daemon re-checks pause (503 `dispatch-paused`), hands-off and a stopped chain (409, the ask closes), appends `outcome{delivered, reason: "fork-started"}` and answers `200 {id, harness, resume_id, cwd, to_session}`: `resume_id` is the target's harness session id (what `claude --resume` / `omp --fork` takes) and `cwd` its working directory, in THIS answer only and never in any ledger read. 409 `not-released` (still pending, denied, expired, already delivered), 409 `already-started`, 403 `loopback-only`, 404 `dispatch-unknown`, 429 `rate-cap` (shared with claim and report), 409 `no-cwd`. Same `auth_bearer`; an EMPTY 404 when `[dispatch]` is off.
POST /api/dispatch/{id}/fork-report          DISP36, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon), once, only after `fork`: body `{session_id?, outcome: "answered"|"failed", fork_session_id?, answer?, reason?}` (unknown fields refused; `answered` takes no reason, `failed` takes no answer). `answered` appends a `reply` row (`of` = the ask, reason `fork-answer`, from the fork session when named else the asker, consent free) holding the answer scrubbed with the secrets floor and capped at 16 KiB with a visible `[answer truncated]` marker (control characters dropped; a leading `@` gets an `answer: ` prefix), then closes it `delivered` (recorded, not delivered anywhere) so the ask derives `replied`; an empty answer is a failure `fork-no-answer`. `failed` appends `outcome{ended, reason}` with a reason from `fork-failed` (default) | `fork-timeout` | `fork-max-turns` | `fork-no-answer` | `fork-error`. `200 {id, state}`. 409 `not-started`, 409 `already-reported`, 403 `not-sender`, 403 `loopback-only`, 404 `dispatch-unknown`, 429 `rate-cap`, 400 on a bad body. Admitted during a global pause (it records what already happened). The raw answer never reaches the ledger, a log line or an event.
POST /api/dispatch/{id}/claim               the omp extension seam (DISP35), LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon; the answer carries the act's raw text, which no ledger read holds, so only the named session's caller gets it): body `{session_id}` (unknown fields refused). The target session's own extension takes the text of an act held for it, ONCE: `200 {id, text}` where `text` is the daemon-composed injection (the `[kb-dispatch d-N from ...]` marker line, then the raw text; a slash command alone, no marker). For an approved INTERRUPT (DISP33) the answer is `{id, text, interrupt: true}`: the extension aborts the target's current turn before it injects the text (the key is absent for every other act). The text leaves the daemon's memory before the answer returns and never touches disk or a log; the ledger gets one `outcome{queued, reason: claimed}` row from the claiming session (claimed strength, never `operator`, whatever the request carries) and the act stays `queued`. An act is held when a FREE act (the operator's, or an agent's on its own chain) is sent to a registry-known omp session that is not bound to a kb-term terminal, and when the operator APPROVES a pending send, reply or interrupt to such a session (DISP32: ONE path for all of them; the approve re-resolves the target and re-checks pause, stopped chain and an ended session, and an edited text claims with `edited by operator` in the marker); for 15 minutes counted from the hold (from the approve, for an approved act), then `expired`. A pending act that was never approved is never claimable. A session still in kb-term's bind window is held too; once its terminal binds, the sweeper closes the act `refused:bound-to-kb-term` (within seconds). 403 `not-target` (not addressed to that session), 403 `loopback-only` (a non-loopback client without the daemon token, XFF walked; the hold is untouched), 404 `dispatch-unknown`, 409 `claim-refused` (`already-claimed`, `not-queued`, `not-held`, `expired`), 409 `bound-to-kb-term` (the session runs in kb-term; the runner paste is its only path, no double delivery), 409 `hands-off` / `target-stopped` (the act is closed), 429 `rate-cap` (claim and report attempts, refused ones included: `2 x 6` a minute per session, except a 403 `not-target` or `not-claimer`, which is refunded so a caller naming another session's id cannot burn that session's budget), 503 `dispatch-paused`, 400 on a bad body. Same `auth_bearer`; an EMPTY 404 when `[dispatch]` is off.
POST /api/dispatch/{id}/report              the omp extension seam (DISP35), LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon): body `{session_id, outcome: "delivered"|"failed", reason?}` (unknown fields refused). Only the session that claimed the act, once. `delivered` appends `outcome{delivered}` (the act derives `delivered`); `failed` appends `outcome{refused, reason}` with a reason from the closed set `extension-failed` (default) | `not-idle` | `send-error` | `unsupported` | `interrupt-unsupported` (the act derives `refused:<reason>`); `delivered` takes no reason, anything else is a 400. `200 {id, state}`. 403 `not-claimer`, 403 `loopback-only`, 404 `dispatch-unknown`, 409 `claim-refused` (never claimed, already reported, no longer queued), 429 `rate-cap`. Admitted during a global pause (it types nothing and records what already happened). A claim with no report stays `queued` until the 15-minute limit, then `expired`.
POST /api/dispatch/pause                    pause all dispatch (a `policy` row, reason `pause`); `state` is `paused`.
POST /api/dispatch/resume                   lift the pause (reason `unpause`); `state` is `running`.
POST /api/dispatch/hands-off                body `{session_id, on}` (`session_id` a plain token: letters, digits, `-` `_` `.`, at most 128; anything else is a 400): mark one session hands-off or lift it (a `policy` row, reason `hands-off`/`hands-on`, `to.session_id`).
POST /api/dispatch/perm                     DISP42, the Claude permission hook (`plugins/kb-memory/hooks/kb-perm.sh`), LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon): body `{session_id, tool_name, tool_input, wait_secs?}` (unknown fields refused; `wait_secs` is the wait the hook will use, clamped to 5..300, default 120). An optional query `?asked_by=<name>` names the subagent that asks (scrubbed, at most 64 characters, kept in memory only); the waiting act then carries `asked_by`. An optional `?call=<name>` (1..200 of `[A-Za-z0-9_.:-]`) names the call that asks, as the `blocked` beat of the same question does, so the decision ends that question and no other. Both are query parameters and not body fields so that an older daemon, which refuses unknown body fields, ignores them. A bodiless 404 (before the body is read) unless `[dispatch] enabled` AND `[dispatch] permission_hook` are on. The caller is always a CLAIMED agent session, never the operator. Refusals in order: 403 `loopback-only` (XFF walked), 400 on a bad body (session id and tool name must be plain tokens), 503 `dispatch-paused`, 409 `hands-off`, 429 `rate-cap` (shared with claim and report; a permission request counts once, so twelve a minute pass and the thirteenth is refused), then the standing rules are consulted (DISP43, see `POST /api/dispatch/rules`), then 503 `queue-full`, and ONE `answer` row is appended: `consent: operator`, `from` the session, `to` that session, `reason: permission`, `answers{tool, args_scrubbed, args_sha}` and no text body. `args` is the Bash `command`, the path of a file tool, else a one-line summary of the input's keys and string values. The path is read from the key the harness reads: `file_path` for the Claude names (Write, Edit, Read, MultiEdit; `notebook_path` for NotebookEdit), `path` for omp's lower-case names. When a file tool's input names another place too (the other key, a rename target, a list of paths, or omp's text `input`), kb cannot tell which file the call acts on: the card shows every place as `key=value` lines, the act carries `target_unclear: true`, and no standing rule answers it. Invisible characters (zero-width, bidirectional overrides and the like) are shown as `\u{202E}`, and no allow rule answers a call that holds one. When the scrub changed the text the act carries `text_redacted: true` and cannot be allowed here (see `perm-decision`). The text is scrubbed with the secrets floor FIRST and then capped (2000 bytes, 200 for a summary, a visible `...[truncated]` marker). Raw `tool_input` is never stored. The scrubbed argument is also held whole in memory, up to 64 KiB, for the operator's card (`shown_text` on the act reads). The shipped hooks send a `command` of up to 16000 characters; other values are cut at 4000 (Claude) or 2000 (omp), and a value that was cut ends in the marker. A Bash call that carries `dangerouslyDisableSandbox: true` (the JSON boolean, nothing else) is NEVER answered by an allow rule (a deny rule still applies, and a matching allow rule leaves the request `pending-operator`): the stored argument ends with ` [sandbox off]` and the card carries a fixed `consent_note` saying the call asks to run outside the sandbox. `run_in_background: true` does not change the verdict (the rule answers the same command); the stored argument ends with ` [background]` so the board and `kb dispatch show` name it. Both words are appended after the cap and are not part of the argument rules match on. `202 {id, state: "pending-operator"}`; when a standing rule answers it, `202 {id, state: "allow"|"deny", rule_id}` and no card is ever queued (see the rules below). A second identical command is a NEW request; a newer request of the same session closes an older one still waiting `ended` with `outcome{ended, answered-natively}`, unless the question of the older one is open still (subagents ask side by side). When the hook has its answer, or a rule gave it, the question of the request ends on `live-status` at once. A daemon restart ends every request still waiting at BOOT (`outcome{expired, restart}`, so no card outlives it; a poll answers `gone`). The daemon also closes a request itself 10 s after the `wait_secs` the hook announced (`outcome{expired, hook-lost}`), so a killed hook cannot leave a live card. The consent window is five minutes. DISP44 adds an optional body field `harness` (`claude` or `omp`, anything else 400): it labels the card's target only when the live registry knows no harness for the session (the registry wins), so an omp extension that posts before its first beat shows as omp; omp's lower-case `bash` (`command`) and file tools (`path`) show their argument like the Claude ones. DISP44 also adds an optional `truncated` boolean (default false): the caller sets it whenever it cut or dropped any part of the input before posting, and the daemon then treats the argument as incomplete whatever its length (no standing rule can answer it, and the card shows the `...[truncated]` marker). The omp extension (`kb-omp.ts`) posts from `tool_approval_requested`, which fires only when a native omp prompt exists, and applies the operator's Allow once or Deny to that prompt with `resolveToolApproval` (one call, never a session grant; the deny message cannot be delivered that way and the omp card does not offer one). The human answering in the terminal first wins and closes the card `answered-natively`.
GET  /api/dispatch/perm/{id}?session_id=    DISP42, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon), same 404 rule: the hook's poll, `{state: "pending"|"allow"|"deny"|"gone", message?}`. `allow` covers ONE call (the first read of it appends `outcome{delivered}` once); `deny` carries the operator's one-line message (scrubbed, 200 chars, in memory only, never written to the ledger) when there is one; `gone` means nothing can answer it here any more: the act was closed, replaced by a newer request, expired, or the session's registry row went from blocked to not blocked (the human answered at the native dialog; the daemon then appends `outcome{ended, answered-natively}` once). A request is only judged answered natively after its row was seen blocked at least once, so a blocked beat that arrives late cannot close it. A global pause does NOT turn a waiting request `gone`: the operator may still tap. A session id that does not match the request is a 404.
POST /api/dispatch/perm/{id}/giveup         DISP42, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon), same 404 rule: body `{session_id}`. The hook is leaving without an answer (its deadline, its parent gone, a signal, a poll error). It is a FINAL POLL, so a decision tapped in the last second is returned (`{state: "allow"|"deny", message?}`) instead of lost; a request still waiting is closed `outcome{expired, hook-timeout}` and answers `gone`, so its card leaves Needs you and a later tap is refused 409 `stale-block`. A request already answered natively is closed `answered-natively` as for a poll. A request that is already closed answers `gone` and writes nothing more; another session's id is a 404.
POST /api/dispatch/{id}/perm-decision       DISP42, OPERATOR ONLY (the terminal-tier gate, like approve and deny: token callers refused, no loopback bypass): body `{decision: "allow"|"deny", tool, args_sha, message?}` (a message goes with a deny only). `{id}` is the permission request, or an agent's proposal on it (then the decision applies to the request). `allow` on a request that carries `text_redacted` is 409 `text-redacted` with nothing written: the card hides a part of the call, so answer in the terminal or deny it here. Compare-and-set under the start lock: the act must still be `pending-operator` and `{id, tool, args_sha}` must equal the stored row, else 409 `stale-block` with nothing written (also for a request answered natively, replaced, or lost to a restart); an expired one is 409 `expired`. `allow` appends the operator's `approve` row, `deny` the `deny` row. A generic `POST /api/dispatch/{id}/approve` on a permission request is 409 `perm-needs-decision` (it has no compare-and-set); a generic deny still closes it. `200 {ids, state}`.
POST /api/dispatch/{id}/permit              DISP42: an AGENT proposes a decision on a permission request: body `{decision: "allow"|"deny", session_id}` (unknown fields refused). Same `auth_bearer` as send, a bodiless 404 when `[dispatch]` is off, claimed strength always. The body names the proposing session: `session_id` is REQUIRED (an anonymous proposal is 400 `session-required`; the CLI maps it to exit 3). It NEVER decides: it appends a second `answer` row (`parent` = the request, `reason: proposed-allow|proposed-deny`, `consent: operator`, `from` the named agent) that waits for the operator, who resolves it with `perm-decision` on the proposal id. Refusals in order: 400 on a bad body (an oversize or malformed body, a decision that is not allow or deny, a missing session id (`session-required`) or a non-token one), 404 `dispatch-unknown` (a malformed id), 503 `dispatch-paused`, 429 `rate-cap`, 404 `dispatch-unknown` (no such request), 409 `self-direction` (a session cannot propose on its own request), 409 `dispatch-not-pending`, 409 `duplicate` (that agent already has a proposal waiting on it), 409 `stale-block` (the daemon restarted since the request: it can no longer be answered here). The proposal's `answers.args_sha` is computed from the same text the request's row was, so the operator's decision on the proposal compares against one hash. A proposal is cancelled when its request closes. `202 {id, state, text}`. CLI: `kb dispatch permit <d-N> --allow|--deny`.
GET  /api/dispatch/keys-offer?session_id=   DISP45, OPERATOR ONLY (the terminal tier's read gate: intent header, token callers refused, no loopback bypass), a bodiless 404 unless `[dispatch] enabled` AND `[dispatch] keys_fallback` are on. What the board may offer for a session blocked on a PERMISSION dialog while NO hook request is pending for it: `200 {keys_offer: null | {session_id, tool, args_sha, blocked_since_unix, allow_label?, deny_label?, deny_note?, text_redacted?, consent_note?, why?}}`. `text_redacted: true` = the secrets scrub changed the summary the card shows, so Allow once is refused (`keys-answer`) and Deny works; `consent_note` says so in plain words. `null` = no card (not blocked, not a permission, not in a kb-term terminal, or a hook request is waiting: the normal permission card answers then). `tool`, `args_sha` (SHA-256 of the scrubbed request summary, computed by the daemon) and `blocked_since_unix` come from the live registry's blocked request and are what the card sends back verbatim. `allow_label`/`deny_label` are present exactly when a key may be sent; `why` exactly when none may (`no key map for claude 2.2`, `harness version unknown (claude)`, `no key map for the Edit tool`, `already answered`). The key map is a closed table in code: Claude Code 2.1, Bash only; the harness version is read from the session's transcript under `[sessions] live_transcripts_dir`, and without it no key is sent. No CLI verb.
POST /api/dispatch/keys-answer              DISP45, OPERATOR ONLY (`operator_gate`, like `perm-decision`: token callers refused, no loopback bypass, never an agent; an agent's proposal stays pending-operator on `permit` and sends no key), a bodiless 404 unless `[dispatch] enabled` AND `[dispatch] keys_fallback` are on. Body `{session_id, decision: "allow"|"deny", tool, args_sha, blocked_since_unix}` (unknown fields refused, 8 KiB cap), the values `keys-offer` returned. The daemon writes ONE single-use key into the session's terminal: `1` (the plain Yes) for allow, Esc for deny (Esc also interrupts the turn); never an always-allow, don't-ask-again or auto-mode option. The dialog has to be on the terminal's screen, and for allow it has to show the command of the block, whole (else 409 `stale-dialog`; a screen that cannot be read, a dialog that does not fit on it, or a key that somebody typed there within the last second is 409 `keys-refused`), and a prompt that was just answered from the Terminals page or the phone is 409 `already-answered`. Refusals, none of which sends a key: 400 (bad body), 409 `already-answered` (a block gets one key sequence, even after a failed write; a daemon restart empties the memory and the registry compare is the backstop), 409 `stale-dialog` (the session is not live or no longer blocked, the tool, hash or block instant differ from the registry now, the registry changed between the tap and the write, or the terminal is gone), 409 `hook-pending` (a hook request for the session is waiting: the hook path wins), 409 `text-redacted` (an allow when the secrets scrub changed the summary: answer in the terminal, or deny; the block's one key is not spent), 422 `no-key-map` (a question or plan dialog, no terminal, a harness, version family or tool outside the table, or an unreadable version; the reason is in `detail`), 409 `keys-refused` (the runner refused the key), 502 `runner-unavailable`. The compare runs at tap time and again immediately before the write; the terminal is the verified binding only (a session whose pane a newer session took gets no key). A hook request that arrives in the instant between the hook check and the write is not re-read (the re-read is the registry's), a narrow window stated rather than closed. A terminal the delivery service marked dirty is not refused (the key is not text). `200 {state: "sent", decision}`. One audit log line per answer (`keys-allowed`, `keys-denied`, `keys-refused:<why>`: session, terminal and tool, never an argument); no ledger row. No CLI verb.
POST /api/dispatch/rules                    DISP43, OPERATOR ONLY (the terminal-tier gate, like `perm-decision`: token callers refused, no loopback bypass, so an agent can never create a rule): a bodiless 404 unless `[dispatch] enabled` AND `[dispatch] permission_hook` are on. Body `{scope: {kind: "session"|"harness"|"project", value}, tool, arg_field, match: "exact"|"prefix", effect: "allow"|"deny", pattern, expires_in_secs, note?}` (unknown fields refused). A rule has ONE scope because a permission request's sender and target are the same session (`project` is the working directory's basename). `tool` is Bash (`arg_field: command`) or Write|Edit|Read|MultiEdit|NotebookEdit (`arg_field: file_path`). `exact` matches the whole RAW argument byte for byte. `prefix` on a Bash command matches when the argument starts with the pattern at a token boundary AND the remainder holds none of `; & | ` backtick `$ ( ) < >`, a newline or a carriage return (so `npm test && rm -rf /` never matches a rule for `npm test`; a prefix pattern that itself holds one of those is refused); `prefix` on a file path matches on a path-component boundary after lexical normalisation and never across `..` (the root alone is not a usable pattern; symlinks are not resolved). Glob is NOT built. For a Bash `command`, runs of spaces and tabs count as one space in both the argument and the pattern, for `exact` and `prefix` and for allow and deny alike (a newline or carriage return is never collapsed); a quoted (`'rm' -rf x`), env-prefixed (`FOO=1 rm -rf x`), path or aliased variant of a command is a different string and is NOT matched, so a deny rule is a convenience for the operator, not a guard. Matching runs on the raw argument held in memory, never on the scrubbed text, and no rule matches when the request's argument was cut by the 2000-byte cap or when a file tool's input names more than one place. No allow rule matches an argument that holds an invisible character; a deny rule still does. A matching deny wins over any allow; an expired (`now >= expires_at`), revoked or malformed rule never matches. `expires_in_secs` is required and 1..=86400 (24 h). Refusals, nothing appended: 400 `rule-invalid` (shape, enum, glob, unsafe prefix, note over 200 chars or not one line), 400 `rule-ttl`, 400 `rule-secret` (a pattern, note or scope the secrets floor would change; the message never echoes it), 409 `rule-duplicate` (an identical ACTIVE rule exists, same scope, tool, field, match, effect and pattern; the detail names its id, nothing appended; expiry and note are not compared, an expired or revoked twin does not block; checked after validation and before the cap), 409 `rule-limit` (50 active). `200 {id, expires_at}`: the id is the create row's id (`d-N`). Storage is the ledger, no new kind: a `rule` row, `from` the operator, `consent: free`, `reason: rule-create`, the rule's JSON as its body; the active set is derived on every request. A rule never leaves the daemon: kb writes no Claude or omp settings.
POST /api/dispatch/rules/{id}/revoke        DISP43, OPERATOR ONLY, same gate and same 404 rule: appends a `rule` row (`of` the rule, `reason: rule-revoke`), `200 {ids, state: "revoked"}`; revoking a rule already revoked answers `200 {ids: []}` and writes nothing, an unknown id is 404 `dispatch-unknown`. Effective on the very next permission request (the active set is re-derived under the lock requests take).
GET  /api/dispatch/rules                    DISP43, the plain bearer (like every dispatch read, so `kb dispatch rules` works), same 404 rule: `{rules: [{id, scope, tool, arg_field, match, effect, pattern, note, created_at, created_by, expires_at, remaining_secs, state: "active"|"expired"|"revoked", use_count}]}`, newest first, active rules plus the expired or revoked of the last day; `use_count` counts the approve/deny rows that name the rule. Every text was checked scrub-stable at creation and is scrubbed again on the way out. A decision a rule made is an `approve`/`deny` row from the creating operator (`claimed` strength: standing consent, not a live gesture) with `rule_id` and `reason: rule`; `GET /api/dispatch` carries it on the act as `decided_by_rule {rule_id, decision}` and the thread text reads "d-N allowed by rule d-M".
POST /api/dispatch/{root}/stop-chain        one `stop` row per undelivered (`pending-operator` or `queued`) act in the root's thread, deepest first, each firing its own event. A delivered act is NOT stopped and no live terminal is killed.
POST /api/dispatch/question               DISP41, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon) (the `kb-ask.sh` PreToolUse hook, Claude only): body `{session_id, questions:[{header?, question, options:[label,..], multi_select?}]}` (unknown fields refused; at most 4 questions, 8 options each, a question 2 KiB, a header or label 128 bytes; over a cap, an empty text or `multi_select: true` is 400, `question-unsupported` for the last). Records ONE `ask` row from and to the asking session (a CLAIMED label, never the operator), no body, `answers{tool: "AskUserQuestion", args_scrubbed: <the questions as JSON>}`, consent `free`: it sits `queued` for the board, is never delivered anywhere, and a newer question of the same session cancels it (`superseded`). The text is scrubbed with the secrets floor. `200 {id, wait_secs, enabled}`: the longest the hook may wait (`[dispatch] ask_wait_secs`). 503 `dispatch-paused` and 409 `hands-off` record nothing (the native dialog decides); 429 `rate-cap`; 403 `loopback-only`. A bodiless 404 unless `[dispatch] enabled` and `[dispatch] ask_hook` are on. A daemon timer expires an unanswered question `wait_secs + 10` seconds after it was recorded.
GET  /api/dispatch/question/{id}?session_id= DISP41, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon), polled by the hook (the caller must be the asker, else 404): `{id, state, answers?}`. `pending`; `answered` with `answers:[{question, label}]` (ONCE: the daemon writes `outcome{delivered, reason: question-answered}` on the question and on the answer, so the next poll reads `stale`); `stale` (answered, replaced); `expired`. An answer is an operator tap, or an agent's answer the operator approved. No rate cap (it is read-mostly and polled each second).
POST /api/dispatch/question/{id}/giveup      DISP41, LOOPBACK OR THE DAEMON TOKEN (a host caller of a containerised daemon), best effort from the hook on its timeout: body `{session_id}`. A final poll: an answer that landed in the last second is returned (`state: answered`), otherwise the question closes `outcome{expired, reason: hook-timeout}` and the answers waiting on it are refused `stale-block`. `200 {id, state, answers?}`.
GET  /api/dispatch/policy                   `{paused, hands_off:[session ids]}` folded from the policy rows with the delivery service's own reader; a plain read (not gated beyond `auth_bearer`), 404 when `[dispatch]` is off.

# v0.2 — comments + graph
GET  /api/kb/{kb}/review/{id}[?visibility=public|all]
                                            kb-comments/1 JSON + ETag (read).
                                            v0.40 TN2: `?visibility=all`
                                            is the ONLY way this read can
                                            surface a private note, and an
                                            ABSENT param means `public`,
                                            never "everything" — that
                                            default is the security
                                            property, and it is why the
                                            CLI's `kb comments list`
                                            (which never sends it) can
                                            never see one. An unknown
                                            value is a 400, not a fallback.
                                            The ETag describes the file ON
                                            DISK, not the bytes served, so a
                                            client's cache key must carry
                                            the visibility it asked for.
                                            R8: the whole-doc write POST is
                                            retired; mutate via the fine-grained
                                            endpoints below (each runs load →
                                            mutate → save under review_lock +
                                            emits comments.updated, no If-Match).
POST   /api/kb/{kb}/review/{id}/comments              add a comment → 201.
                                            Body also takes `tags[]` and
                                            `private` (v0.40 TN1/TN2), the
                                            same two fields `/meta` sets
                                            later; `private:true` creates a
                                            private NOTE. 404 when the id has
                                            neither a document nor a comment
                                            file; `/apply`, `/verdict` and
                                            `/attachments` answer the same.
PATCH  /api/kb/{kb}/review/{id}/comments/{cid}        edit a comment body
DELETE /api/kb/{kb}/review/{id}/comments/{cid}        delete a comment
POST   /api/kb/{kb}/review/{id}/comments/{cid}/replies        add a reply → 201
PATCH  /api/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}  edit a reply body
PATCH  /api/kb/{kb}/review/{id}/comments/{cid}/anchor         re-point the anchor (R9)
PATCH  /api/kb/{kb}/review/{id}/comments/{cid}/meta           v0.40 TN1/TN2: set
                                            this comment's tags and/or make
                                            it a private NOTE. Body
                                            {tags?, add_tags?,
                                            remove_tags?, private?} — each
                                            field is tri-state: absent =
                                            don't touch, `tags:[]` clears
                                            the set (full replace),
                                            `add_tags` / `remove_tags` are
                                            DELTAS applied server-side to
                                            the CURRENT set (no client
                                            read-modify-write to race),
                                            `private:false` un-privates.
                                            Setting NONE is a 400, not a
                                            silent no-op.
                                            Tags are slug-normalised,
                                            deduped and sorted server-side
                                            (same `slugify_tag` the
                                            artifact tags use; 8 tags × 48
                                            chars max, over is a 400, never
                                            truncated), and the response is
                                            the EFFECTIVE
                                            {ok,changed,tags,private} read
                                            back off the file just written
                                            — `["A","a"]` stores `["a"]`
                                            and a client re-deriving the
                                            normalisation would drift.
                                            `changed:false` skips the save
                                            and the `comments.updated` SSE
                                            (G8), so a chip click or lock
                                            toggle can re-fire for free.
                                            Owner-only, same 403 as body
                                            edit (`urn:kb:errors:not-owner`,
                                            as on batch `set_meta`):
                                            `private:false` is a
                                            disclosure — it hands the whole
                                            thread back to every
                                            agent-facing surface, so on an
                                            existing note it also needs the
                                            operator-intent header. Reports
                                            `kept_as_memory:{id}` when the
                                            comment was kept as a memory.
                                            (See "Comment visibility" below.)
DELETE /api/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}  delete a reply
POST   /api/kb/{kb}/review/{id}/comments/{cid}/resolve        resolve one
POST   /api/kb/{kb}/review/{id}/comments/{cid}/unresolve      reopen one
POST   /api/kb/{kb}/review/{id}/comments/{cid}/keep   copy one comment into the proposal
                                            queue (`kb-proposal/1`, source
                                            comment). Does not approve, ingest or
                                            delete the comment; a private note is
                                            409.
POST   /api/kb/{kb}/comments/{id}/keep      keep one comment as a memory (one
                                            insert per comment id; a second call
                                            adds nothing). 404 when the comment is
                                            missing.
POST   /api/kb/{kb}/review/{id}/resolve-all                   bulk resolve
POST   /api/kb/{kb}/review/{id}/unresolve-all                 bulk reopen
POST   /api/kb/{kb}/review/{id}/apply                         v0.19: atomic batch of
                                            ordered comment mutations (add/reply/edit/
                                            set_anchor/resolve/…/delete) under ONE
                                            review_lock + one save + one comments.updated
                                            SSE. All-or-nothing — any failing op rolls
                                            the whole batch back. Body {ops:[{op,…}]};
                                            creates the file when the first op adds.
POST   /api/kb/{kb}/review/{id}/import[?force=]               v0.19: write a whole
                                            kb-comments/1 doc to the sidecar (inverse of
                                            `kb comments export --embed`), preserving
                                            ids/statuses/replies/timestamps. Refuses to
                                            overwrite existing non-empty comments unless
                                            force=true; re-pins the artifact ref.
                                            400 when a comment, reply or attachment
                                            id is malformed; nothing is written.
                                            Never removes a private note (even with
                                            force); `imported` counts the PUBLIC
                                            comments after the merge.
POST   /api/kb/{kb}/review/{id}/attachments                   stage upload(s) (multipart) → 201 [Attachment+url]
GET    /api/kb/{kb}/review/{id}/attachments/{aid}[?visibility=all]  serve a blob (sniffed CT + nosniff; raster inline, else download; `Cache-Control: private, no-cache`; 404 for a private note's blob unless `?visibility=all`)
POST   /api/kb/{kb}/review/{id}/comments/{cid}/attachments            upload + adopt → comment
POST   /api/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}/attachments  upload + adopt → reply
DELETE /api/kb/{kb}/review/{id}/comments/{cid}/attachments/{aid}            detach (comment)
DELETE /api/kb/{kb}/review/{id}/comments/{cid}/replies/{rid}/attachments/{aid}  detach (reply)
                                            Y-track: file/image attachments.
                                            add/reply gain attachment_ids[] to
                                            adopt staged blobs; body markdown
                                            embeds them with ![](attachment:aid).
                                            An id is adopted once: 400 when it
                                            already belongs to a comment. A blob
                                            whose comment is gone is a 404.
GET  /api/kb/{kb}/reviews[?folder=&status=open|resolved|all&author=you|claude&stale=&visibility=public|all]
                                            list/query comments across a kb.
                                            v0.40 TN2: second and last
                                            `?visibility=` read; ABSENT
                                            MEANS `public` (same rule, same
                                            400 on an unknown value). Every
                                            returned row carries `tags[]` and
                                            `private`, and `private` can only
                                            be `true` on a call that passed
                                            `?visibility=all` — the default
                                            public read cannot produce one.
                                            One row PER comment, not a
                                            rollup: a note is absent from
                                            the public read rather than
                                            counted out of it, so this
                                            route reports no number an
                                            agent could subtract from.
GET  /api/inbox[?kb=NAME&limit=N]           Z4: fleet-wide inbox of OPEN comments
                                            across EVERY kb (fanned out, #28),
                                            newest activity first. {items,total_open}
                                            — each item carries kb, artifact id +
                                            source-rel + title, comment id, excerpt,
                                            reply_count, anchor scope + stale,
                                            created_at/updated_at, and `user`
                                            (only when stored; `...@reader`
                                            marks a reader-link comment).
GET  /api/review-notes[?kb=NAME&tag=T&tag=T&q=S&status=open|resolved
   |all&bodies=false]           v0.40 TN1/TN2: the operator's PRIVATE NOTES,
                                            fleet-wide like /inbox and listed
                                            PRIVATE ONLY — there is no
                                            `visibility` param on this route
                                            and there must never be one: a
                                            notes browser with a public mode
                                            is a second /reviews with a
                                            different sort, and every extra
                                            default is another place to get
                                            the hide-rule wrong. `tag` is
                                            REPEATABLE and ANDs (the note
                                            must carry every listed tag; a
                                            lone `?tag=a` works as well as
                                            `?tag=a&tag=b`, and a value with
                                            nothing sluggable in it is a 400
                                            — a silently ignored filter is
                                            worse than none), `q` is a
                                            case-insensitive substring of
                                            the BODY, `status` DEFAULTS TO
                                            `all` (deliberately the opposite
                                            of /reviews, whose default is
                                            `open`: a note browser wants the
                                            notes you already closed).
                                            `bodies=false` drops the per-row
                                            `body` key — a PROJECTION for
                                            id resolution, never a visibility
                                            switch; the row set is identical
                                            to the default call's. Facet
                                            `tags[]` counts are computed
                                            PRE-`?tag=`/PRE-`?q=`, so a
                                            second tag narrows the rows
                                            instead of emptying them.
                                            {notes,tags,total,truncated,
                                            tags_truncated}, 500-row cap with
                                            an honest `truncated`; rows carry
                                            kb, artifact id + source-rel +
                                            title, comment id, status, author,
                                            body?, anchor, tags, private
                                            (always true), reply_count,
                                            stale, created_at/updated_at.
                                            CLI: `kb comments notes`,
                                            `kb comments tags`. SPA:
                                            /review-notes.
POST /api/kb/{kb}/review/{id}/export?format=claude|json|md
                                            v0.5 P3: server-side render via
                                            kb_core::review::export. Chunked
                                            streaming, 32 MB cap (v0.7.1 H7).
GET  /api/kb/{kb}/graph/{id}[?depth=N]      v0.2: heading hierarchy.
                                            v0.3: ?depth=1..3 adds
                                            cross-artifact `link` edges from
                                            sqlite edges table (F1).
GET  /api/kb/{kb}/graph/report[?top=N]      GS-track: the deterministic corpus
                                            graph report — hubs, orphans (never
                                            linked AND never opened), dead-edge
                                            link-rot, and dangling/ambiguous
                                            wikilinks re-resolved over the
                                            Markdown sources. Pure read; never
                                            bumps the index generation. The
                                            Markdown re-parse reads source bytes
                                            from disk, so cost scales with the
                                            corpus's Markdown footprint — an
                                            explicit operator verb (`kb graph
                                            report`), not a hot-path dependency.
GET  /api/kb/{kb}/tags                      distinct tag → doc-count rollup
                                            (drives gallery facet chips).
GET  /api/kb/{kb}/facets                    {categories,statuses,severities}
                                            distinct value → doc-count rollups
                                            (search rail meta facets).
GET  /api/kb/{kb}/resurface?limit=          {items,now_unix} deterministic
                                            pull-only resurfacing queue (open
                                            comments + unfinished reads),
                                            reasons on every item.
GET  /api/kb/{kb}/folders                   distinct folder → doc-count rollup
                                            (gallery folder picker).
GET  /api/kb/{kb}/edges                     {edges:[{src,dst}]} for atlas
                                            cross-artifact link layer.

GET  /api/events[?types=glob,glob&filter=run:ID,kb:NAME,artifact:ID,slug:SLUG]
                                            SSE firehose. Last-Event-ID resume;
                                            ?types= globs (e.g. comment.*,
                                            index.*); ?filter= payload tokens,
                                            ANDed (kb:/artifact: v0.24 T1,
                                            slug: SL2 for the slate family —
                                            for CLI consumers; the SPA worker
                                            stays on the unfiltered stream,
                                            inv #24); synthetic lag/gap
                                            frames. Frame data is enveloped:
                                            {payload:{…}, ts, v}.
GET  /api/events.schema.json                event-type registry (the
                                            authoritative list of every event
                                            type; this page names only the ones
                                            with their own section, and
                                            `[webhooks] types` draws on that list)
GET  /api/events/schema/{kind}/{version}    per-type payload schema
                                            # history.recorded — v0.6+ H, fires
                                            # on every history INSERT (open's
                                            # 30-min bumps + scroll updates
                                            # are silent); payload carries
                                            # {kb, kind, id, artifact_id?,
                                            # query?, comment_id?}. A page turn
                                            # or a mark on the reader fires it
                                            # too, as {kb, kind: "open",
                                            # artifact_id, user} without an id:
                                            # no new visit, but what the user
                                            # has read moved.

# v0.44 F6 — the per-prompt turn block
GET  /api/turn?q=…|prompt=…[&session=SID&cwd=PATH&deadline_ms=N
                    &project=CORPUS[,CORPUS…]&visible_to=CSV&here=SLUG
                    &lanes=recall,context,slate&slate=SLUG&slate_since=SEQ
                    &dedup_session=1&served_after=UNIX]
                                            SG-Q3: `dedup_session=1` (with
                                            `session=`) excludes recall hits
                                            already served to that logical
                                            session since `served_after`
                                            (default 0), applied after
                                            scoring, before the 5-hit cut;
                                            `dedup_removed` (omitted at 0)
                                            counts them. Same semantics as on
                                            /api/memory/recall below.
                                            recall + the turn-1 context scent
                                            composed in-process under ONE
                                            shared deadline. Returns
                                            {text, recalled[{kb,id,pos,title}],
                                            head_seq?,
                                            degraded[{kb,lane,error_class}]}.
                                            `text` is the hook's v2 recall
                                            block (golden-pinned against
                                            kb-recall.sh) plus the scent
                                            wrapper. Titles (at most 200 chars)
                                            and summaries are printed as one
                                            cleaned line, and a hit whose
                                            `source` is fetched-web or
                                            agent-inference carries that label;
                                            `recalled[].title` is the stored
                                            title. project/visible_to narrow
                                            recall like `kb recall --scope
                                            auto` (scope=all + both fields);
                                            project is a csv of CANDIDATES
                                            (`kb turn` sends the alias and
                                            memory-<slug>), checked against the
                                            daemon's own [kb.*] config (no
                                            storage): the first configured one
                                            wins. When none is, the first name
                                            stays, so the global memories
                                            answer alone, without those linked
                                            to other projects only; where no
                                            corpus is global, recall is
                                            unscoped. The resulting pair scopes
                                            the scent too, as memory_project /
                                            memory_visible_to on /api/context:
                                            it counts this project's memories
                                            and names its slate items in play.
                                            lanes= is a csv of
                                            recall|context|slate (absent =
                                            recall + context, plus slate when
                                            slate= is given); any other token
                                            is 400. The slate lane serves the
                                            hook's slate step in-process: with
                                            slate_since=SEQ the delta since it
                                            (`kb slate delta --since`), without
                                            the hybrid seed (`kb slate open
                                            --hybrid`), appended after the
                                            other lanes with a blank line, and
                                            `head_seq` is what the CLIENT
                                            advances its own cursor to (this
                                            route writes no cursor; `kb turn`
                                            reports it through POST
                                            /api/slates/{slug}/cursor). slate=
                                            is the slug (cwd -> slug lives in
                                            the CLI); an unknown slate is
                                            empty text, no head_seq; lanes=slate
                                            without slate= is named in
                                            degraded[].
                                            A lane that misses the deadline or
                                            fails is named in degraded[]
                                            (error_class timeout|storage|
                                            embed|reembed|index_fragment|other); a
                                            corpus that answered keyword-only is
                                            named with its vector lane
                                            (`recall.vector`, `recollect.vector`,
                                            `artifacts.vector`): `embed` when the
                                            query embedder is down, `timeout`
                                            when it was too slow, `reembed` when the
                                            model was changed and `kb reindex` has not
                                            made the vectors again. The embed (one
                                            per embedding model) gets half of
                                            what is left of the deadline, at most
                                            2.5 s, and one that was too slow is
                                            not started again for the context
                                            lane, so the lanes behind it still
                                            answer. No re-ranking.

# OL IDEA5 — "since you left", the PROJECT axis
GET  /api/changes?since=<unix>[&until=<unix>&detail=day&fold=short
                    &project=ID_OR_LABEL&session=SID]
                                            what happened across PROJECTS
                                            since a time: the sessions that
                                            ran (and how they closed), the
                                            commits they recorded, and what
                                            was posted on each project's
                                            slate. The CORPUS axis (artifacts,
                                            memory notes, comments raised) is
                                            NOT rebuilt here: it stays
                                            GET /api/kb/{kb}/daycard?since=
                                            (corpus axis = daycard?since), and
                                            the Front Page strip links to
                                            /ambient for it. `since` is
                                            REQUIRED unix seconds (absent or
                                            unparseable = 400 problem+json). A
                                            `since` more than 300s in the
                                            future is a 400; up to 300s ahead
                                            (client clock skew) is clamped to
                                            now and answers an empty 200.
                                            Older than 31 days is clamped to
                                            31 days with `window_clamped:
                                            true`. `since_unix` echoes the
                                            APPLIED bound and `to_unix` is
                                            now: the window is wall-clock and
                                            not reproducible across requests.
                                            Lanes, each labelled "activity
                                            since", never "events since":
                                            sessions are keyed on ACTIVITY
                                            (MAX(ended_at, started_at)), so a
                                            session that began before `since`
                                            and kept working after it is
                                            listed (`started_before_since`);
                                            newest capture only (#11), at most
                                            500 per corpus (`sessions_scan_
                                            capped`), the caller's own
                                            `session` and its continuation
                                            parts excluded, trivial sessions
                                            counted in `trivial_sessions_
                                            hidden` but not listed, and every
                                            session COUNT is of LOGICAL
                                            sessions (parts are listed, a
                                            chain counts once). Commits are
                                            listed under the session that
                                            recorded them (newest first, 5
                                            per session, `commits_total`);
                                            kb stores no commit time, so a
                                            session with `started_before_
                                            since` may list commits made
                                            before the watermark. The slate
                                            lane reads the append-only ledger
                                            by `at` (daemon receipt clock)
                                            through the SAME projection's
                                            hidden map `kb slate` uses, never
                                            the board-membership delta, so a
                                            `done` and a take posted and done
                                            inside the window both count:
                                            take/idea/tried/mark/drop posts
                                            count in `other_total`, posts
                                            dropped or superseded in
                                            `retracted_total` (neither is
                                            listed), the rest are listed (8
                                            max, `closed` where a `done`
                                            closed them), and a slate rotated
                                            inside the window sets
                                            `archived_in_window` (archived
                                            posts are named, not read).
                                            Groups: one per project, using the
                                            SAME identity as
                                            /api/sessions/projects (registry
                                            id, else the repository's slug, else
                                            the derived `project_key`), so a group
                                            id is accepted by
                                            /sessions?project=; a slate joins
                                            the group whose id, else label,
                                            equals its slug, else is its own
                                            `source: "slate"` group; rows with
                                            no project go to one
                                            "(unattributed)" group. Ordered by
                                            `latest_unix` (time, never a
                                            score), at most 20 groups
                                            (`projects_total`/`projects_
                                            truncated`). `project=` keeps
                                            groups whose id or label equals
                                            the value; a raw `project_key` keeps
                                            the sessions of that one folder, under
                                            that id. It filters ONLY `projects[]`: `trivial_sessions_hidden`,
                                            `sessions_scan_capped` and
                                            `degraded[]` stay fleet-wide.
                                            A failing corpus is
                                            named in `degraded[]` and an
                                            unreadable slate in
                                            `slates_skipped[]`; neither 500s.
                                            The wire NEVER carries cwd,
                                            repo_root, transcript text, or a
                                            slate post's body/refs/prov (the
                                            slate read always uses the
                                            strictest scrub floor), so the
                                            route is bearer-visible on the
                                            plain /api tree like /context —
                                            it narrows /api/sessions* and
                                            /api/slates*, never widens them.
                                            Responses are `Cache-Control:
                                            no-store`. CLI: `kb changes`.
                                            `until` (unix seconds, exclusive)
                                            ends the window: a session that
                                            started at or after it, or a slate
                                            post of then, is left out.
                                            `until_unix` echoes it, `to_unix`
                                            is it once it has passed, and the
                                            31 days are counted back from it,
                                            so a day of last year can be asked
                                            for. Unparseable, or not after
                                            `since`, is a 400.
                                            `detail=day` (the only value;
                                            another is a 400) is one day,
                                            project by project; the caller
                                            works out both ends, the daemon has
                                            no time zone. `since` is then
                                            inclusive, so days follow each
                                            other without a gap. `sessions[]`
                                            holds whole CONVERSATIONS: the
                                            parts of a chain, a session's
                                            subagents and a copy in a second
                                            corpus are one entry, up to 40 a
                                            project (`sessions_total` counts
                                            all). `commits[]` holds kind
                                            `commit` only, each sha once,
                                            newest first, up to 60 a project
                                            (`commit_count` and each
                                            `commits_total` count all). Per
                                            conversation also: `active_secs`
                                            (time at work in the window;
                                            `active_is_most` when it also
                                            worked outside it, for a capture
                                            has one figure for the whole
                                            session), `went_on` (at work again
                                            after `until`; its closing line and
                                            commits are then its latest),
                                            `checks` {passed, failed, unknown}
                                            (each check of the window once, by
                                            how its last run ended, from the 16
                                            newest runs a capture keeps), and,
                                            as of now and absent when it is not
                                            open: `live` (the state of
                                            `live-status`), `blocked`, `term`.
                                            `worktree` is the name of the folder
                                            it ran in, a name and never a path,
                                            where that is not called like the
                                            project: a working copy. Absent
                                            otherwise.
                                            Per project: `active_secs`,
                                            `checks`, `written` {memories,
                                            documents, items[5]} (what its
                                            sessions wrote: memories by
                                            creation, documents by last change;
                                            transcripts and forgotten memories
                                            left out) and, only while the day
                                            is not over, `waiting` {asks,
                                            asks_total, sessions}: open slate
                                            asks to `you` (20 listed) and
                                            sessions blocked now, longest
                                            first. `totals` {projects,
                                            conversations, commits, checks,
                                            active_secs, active_is_most,
                                            waiting} sums every project, the
                                            unlisted ones too. Order: time,
                                            then name. A lane that fails is
                                            named in `degraded[]` (`sessions`,
                                            `commits`, `written`) and leaves
                                            the others. Comments are not read,
                                            so private notes cannot show. What
                                            the day used of a plan is terminal
                                            tier and not here: GET
                                            /api/usage-by-session?window=day.
                                            `fold=short` (the only value, and only
                                            with `detail=day`; anything else is a
                                            400) is for a window of many days. A
                                            conversation then also has `requests`,
                                            what was asked in it over its own parts
                                            of the window, without its subagents,
                                            and `conversation`, the id it is known
                                            by while it runs, when that is not
                                            `session_id` (a later part). A session that
                                            is one of several of a conversation has
                                            `family`, `way_count` and `origin`, as in
                                            the list; one that is `aside` there is no
                                            row here, and its time and commits count.
                                            One with at most one request that is not
                                            open now, or that runs as a helper
                                            inside one of kb's terminals, leaves
                                            `sessions[]` before the cut at 40 and
                                            stands in `short_runs` {total, commits,
                                            sessions[40]}, latest first, with
                                            `commits_total` and an empty
                                            `commits[]`. `talks_total` counts the
                                            others and `sessions_truncated` is about
                                            them. A conversation of which only later
                                            parts are in the window is never short:
                                            what was asked before is not counted; `sessions_total`, `commit_count`
                                            and `totals` still count all. Slates and
                                            `waiting` are left out, and a project
                                            with neither a conversation nor
                                            something written is not a group. The
                                            fold is for the eye: it orders nothing
                                            and reaches no search and no recall.
                                            Without `until` and `detail` the
                                            body is what it was, and without `fold`
                                            a day is. CLI: `kb changes --day`; page:
                                            `/sessions` (Worklog).

# v0.38 CT-D1 — the ONE context pack
GET  /api/context?q=…[&cwd=PATH&budget=N&session=SID&no_floor=true
                    &memory_project=SLUG&memory_visible_to=CSV&here=SLUG]
                                            the deterministic, budgeted,
                                            provenance-annotated context pack
                                            for a task. COMPOSES existing
                                            reads in-process — it is not a
                                            fifth assembler and adds no new
                                            storage, no LLM, no kb-code call:
                                            `memories` = /api/memory/recall
                                            with its full invariant-#10 score
                                            decomposition (+ flagged / warns /
                                            drift_open / linked_kbs). The
                                            memories lane was hardcoded
                                            `scope=all`; MS threads
                                            `memory_project=SLUG` and
                                            `memory_visible_to=CSV` straight
                                            into that recall call (project
                                            narrows the corpus set the same
                                            way `kb recall --scope project`
                                            does, visible_to is the same
                                            per-id link filter documented on
                                            /api/memory/recall above) — both
                                            absent ⇒ byte-identical to
                                            pre-MS, `here` is the one of
                                            /api/memory/recall,
                                            `sessions` = /api/sessions/
                                            recollect narrowed to POINTERS
                                            (id, name, ONE-line digest
                                            excerpt, and R3's surfaced
                                            stale / error_count / commit_count
                                            signals — never a transcript, so
                                            #11's R0/R1/R3 are untouched),
                                            `comments` = the /api/inbox
                                            collect_open walk SCOPED to the
                                            artifacts this query matched
                                            (`[kb-flag]`/`[kb-drift]` bodies
                                            excluded — already surfaced on
                                            their memory row; each row
                                            carries the inbox's `user` key),
                                            `code_hints` =
                                            the kb-LOCAL code_refs summary
                                            (invariant #2 HINTS, never a trust
                                            class). Fanned out per corpus
                                            (#28). `scent` is a COUNTS-ONLY
                                            line ("3 prior sessions · 2 open
                                            comments · 5 memories") — the only
                                            thing kb-recall.sh injects on a
                                            session's FIRST turn, so the agent
                                            PULLS substance rather than having
                                            it auto-injected. `budget` (chars,
                                            default 4000, clamped 200..=32000)
                                            is HARD and split into fixed
                                            per-lane shares; every drop is
                                            EXPLICIT — `<lane>_total` is the
                                            pre-cap count, `<lane>_truncated`
                                            flags a short list, and
                                            budget_exceeded says the char
                                            budget (not an item cap) caused
                                            it. `cwd` is not a filter: it
                                            stably floats same-cwd sessions
                                            and sets `same_cwd`. `session` is
                                            YOUR session id, excluded so the
                                            pack can't report you to yourself
                                            (#11 multi-capture). `no_floor`
                                            passes through to recall's floor
                                            bypass (dedup-oracle use only,
                                            ranking math unchanged) and is
                                            echoed on the response. A memory the
                                            owner set aside is there only then,
                                            with `set_aside: true`. CLI:
                                            `kb context <query> [--cwd]
                                            [--budget] [--session]
                                            [--no-floor] [--json]`.

# v0.9+ M — agent memory (Claude Code's persistent memory)
GET    /api/memory/recall?q=…[&scope=global|project|all&for_kb=NAME&visible_to=CSV&here=SLUG&limit=N
                       &with_set_aside=true&session=SID&dedup_session=1&served_after=UNIX]
                                            SG-Q3: with `session=SID`,
                                            `dedup_session=1` EXCLUDES hits
                                            already served to that logical
                                            session (capture rows of its
                                            newest capture + live serves, over
                                            the segment chain) with
                                            recalled_at >= `served_after`
                                            (unix; default 0 = all; with a
                                            cutoff a NULL-recalled_at capture
                                            row is judged by its session's
                                            ended_at). Limitation: an id
                                            colliding across two memory
                                            corpora is collapsed by the
                                            scorer first, so an unserved
                                            twin of a served copy is not
                                            offered. An
                                            exclusion after scoring and before
                                            the `limit` cut, never a score
                                            term: each surviving hit's
                                            score/rel/decay is byte-identical
                                            to the same request without it, and
                                            the next-ranked hit replaces an
                                            excluded one. The response gains
                                            `dedup_removed` (omitted when 0).
                                            No sessions ledger, or a failed
                                            read: nothing is excluded and
                                            degraded[] names lane
                                            `recall.dedup`. Absent parameter =
                                            byte-identical response.
                                            cross-corpus recall ranked on
                                            rank-position × salience × decay
                                            (supersede/forget drops applied at
                                            recall time). The sessions corpora
                                            (`default_search_category =
                                            "memory-session"`, or the one named
                                            `sessions` when none has it) are
                                            never read, whatever their
                                            memory_scope. A `project` that is
                                            no corpus leaves the global ones.
                                            With `[memory] min_similarity` set
                                            and a query, a hit that is no text
                                            match and less similar than that is
                                            dropped (`no_floor=true` skips it):
                                            zero hits is a valid answer. Each
                                            hit of a query says why it was
                                            found: `text_match` (bool, the text
                                            search returned it) and
                                            `vector_distance` (squared
                                            Euclidean; cosine similarity =
                                            1 - distance/2; omitted when the
                                            vector search did not return it).
                                            SURFACED, NEVER SCORED.
                                            HTML by default;
                                            {hits:[…]} when Accept=json. RP: each
                                            json hit also carries read_pct /
                                            last_read_at / stopped_at (the
                                            human's reading state) when
                                            recorded; MI-W1.3 adds recall_count
                                            / last_recalled_at per hit — a
                                            DISPLAY-only enrichment applied
                                            strictly AFTER ranking, from the
                                            memory-recall ledger fanned out
                                            across every kb (invariant #28).
                                            MI-W2.1/2.2, split MI-W5.R — with
                                            `[memory] scoring_v2_relevance`
                                            (daemon-wide, default TRUE —
                                            measured on the live corpus) each
                                            hit ALSO carries relevance_factor
                                            (a per-corpus min-max normalized
                                            search-engine relevance term);
                                            with `scoring_v2_stability`
                                            (default false — unmeasured,
                                            pending a bench over the sessions
                                            corpus) each hit ALSO carries
                                            stability (an FSRS-inspired
                                            ledger-derived decay multiplier,
                                            capped, never immortal). Each
                                            factor is folded into score and
                                            surfaced (never silently
                                            absorbed) independently, iff its
                                            own flag is on, for `kb recall
                                            --explain`. Both flags off ⇒
                                            byte-identical to pre-W2; the
                                            deprecated single `scoring_v2`
                                            key still works as an alias that
                                            sets both. MI-W4.1 adds decay_k
                                            (the per-day rate
                                            `decay`'s exponent used — lets a
                                            client project the decay curve
                                            forward without duplicating the
                                            slow/fast constants). MI-W4.2a
                                            adds an opt-in
                                            `&with_weekly=true` param
                                            populating recall_weekly (an
                                            8-bucket per-week injection-count
                                            histogram per hit, `[]` when not
                                            requested) — the ONE caller that
                                            sets it is the /memory SPA row
                                            sparkline; the hot per-turn
                                            kb-recall hook path leaves it off.
                                            CT-C1 adds `flagged` (bool,
                                            omitted when false): true when
                                            the memory has an OPEN `[kb-flag]`
                                            comment (`kb memory flag`).
                                            Computed strictly AFTER ranking,
                                            bounded to the returned page (one
                                            `.review/<id>.json` read per hit)
                                            — SURFACED, NEVER SCORED.
                                            CT-C3 adds `warns` (bool, omitted
                                            when false): true when the memory
                                            records a FAILED approach
                                            (`kb remember --failed`, the
                                            outcome:failed tag). Zero extra
                                            IO (the tag rides the projected
                                            tags column), applied strictly
                                            AFTER ranking — SURFACED, NEVER
                                            SCORED; the recall hook renders
                                            such hits as "✗ didn't work:"
                                            (composed after "⚠ disputed:"
                                            when a hit is both).
                                            CT-C4 adds `code_hints` (string
                                            list, omitted when empty) +
                                            `code_hints_total` (u32, omitted
                                            when 0): the hit's own extracted
                                            code-ref PATH hints from the
                                            kb-LOCAL code_refs table —
                                            kb-side extraction only, HINTS
                                            not verdicts (invariant #2; no
                                            kb-code call anywhere on this
                                            route), capped at 5 per hit with
                                            the pre-cap distinct total kept
                                            explicit (total > list length ⇒
                                            truncated, never silent) — and
                                            `drift_open` (u32, omitted when
                                            0): count of OPEN `[kb-drift]`
                                            comments filed by the /kb-verify
                                            sweep, read in the SAME single
                                            per-hit .review read as
                                            `flagged` (one read, both
                                            marks). Honesty caveats: hints
                                            are what the memory CITES, not
                                            what exists in any checkout;
                                            drift is at most one /kb-verify
                                            sweep stale (sweep-then-flag —
                                            recall never live-verifies);
                                            neither is ever a score input
                                            (SURFACED, NEVER SCORED). The
                                            recall hook renders drift as a
                                            " [⚠ N drift-flagged
                                            citation(s)]" suffix and never
                                            renders code_hints (json
                                            consumers only).
                                            MS adds `visible_to` (csv of
                                            names, e.g. a project slug):
                                            a per-id link FILTER at the
                                            SAME L7 stage as `for_kb` but
                                            with INVERSE semantics —
                                            unlinked memories and `*`-linked
                                            (global) memories always pass;
                                            a memory linked to specific kbs
                                            passes only when that link set
                                            intersects `visible_to`. Where
                                            `for_kb` answers "what is
                                            visible to kb X's /memory page"
                                            (strict allowlist, unlinked =
                                            invisible), `visible_to`
                                            answers "what should leak into
                                            project X's session" (opt-out,
                                            unlinked = visible) — the two
                                            are deliberately asymmetric, not
                                            a bug. SURFACED-FILTER only,
                                            never a score term (same footing
                                            as the forget/supersede drops).
                                            With `visible_to` and a query, a
                                            memory of a global corpus that is
                                            linked to no project is taken only
                                            when it is pinned, its first tag
                                            says it is for every project (`kb_
                                            core::memory::EVERYWHERE_TAGS`),
                                            its tags or title name the
                                            project, or a word of its tags is
                                            in the query (`Asked`). It is a
                                            filter before scoring: nothing
                                            takes a new rank, and `left_out`
                                            (omitted when 0; also on
                                            /api/turn) counts what was found
                                            and not taken. `no_floor=true`
                                            skips it.
                                            `kb recall`'s new default
                                            `--scope auto` (CT-MS, see the
                                            CLI entry below) is what
                                            actually sets this param day to
                                            day; the route's own default is
                                            UNCHANGED (`scope=all`, no
                                            `visible_to`) for compatibility
                                            with every existing caller.
                                            KNOW2 adds `here=SLUG`, the project that
                                            asks. What the owner set aside is left out
                                            before scoring: `wrong` for everybody,
                                            `not_here` for that project alone, also
                                            with `scope=all`. Absent, the first name
                                            of `visible_to` counts. It goes before a
                                            pin. `with_set_aside=true` (a person who
                                            looks for a memory) and `no_floor=true` (a
                                            check for doubles) return such rows with
                                            `set_aside: true`; every hit carries
                                            `verdicts` when there are any. SURFACED,
                                            NEVER SCORED: `useful` reaches no rank and
                                            no filter. When the verdicts of a corpus
                                            cannot be read nothing is filtered there
                                            and `degraded` names it as
                                            `recall.verdicts`.
GET    /api/memory/recall?sort=ORDER[&cursor=…&limit=N&scope=…&project=…&for_kb=…&visible_to=…]
                                            every memory recall may return, one
                                            page at a time (the /memory page's
                                            list). `sort` or `cursor` asks for
                                            it; without them the route answers
                                            as above, byte for byte.
                                            `sort`: `strongest` (salience ×
                                            decay; also what a bare `cursor=`
                                            starts), `newest`,
                                            `last-recalled`,
                                            `least-recalled`, `unverified`
                                            (recalled by agents and never
                                            opened by this user first, as in
                                            the census). The position in a
                                            corpus, which recall multiplies in,
                                            is left out: every hit has rank 0.
                                            Answer: `{hits, total,
                                            next_cursor?, ms, degraded?}`;
                                            `hits` are recall's, `total` counts
                                            the whole list, `limit` is 50 at
                                            most and by default. Send
                                            `next_cursor` back as `cursor`,
                                            with the same scope and link
                                            filters; it is opaque, and absent
                                            on the last page. It carries the
                                            instant of the first page: decay
                                            and recalls are read as they were
                                            then, so a memory added or recalled
                                            meanwhile moves no other row across
                                            a page break. A salience edited
                                            meanwhile can bring its own row
                                            twice. A corpus that fails leaves
                                            the page standing and is named in
                                            `degraded`. 400 for a `q`, an
                                            unknown `sort`, an unreadable
                                            cursor or one of another `sort`.
                                            `group=NAME` asks for the list too, and
                                            leaves only one group of
                                            `/api/memory/groups` (`*` = the memories
                                            every project gets).
GET    /api/memory/groups[?sort=ORDER&each=N&scope=…&project=…&for_kb=…]
                                            the same memories by project (what the
                                            /memory page opens with):
                                            {groups:[{name, total, hits}], total,
                                            ms, degraded?}. `*` (the memories every
                                            project gets) comes first, then the
                                            projects, the one with the newest memory
                                            first; a memory of two projects stands
                                            in both and counts once in `total`.
                                            `each` (3, at most 10) rows come along,
                                            in the order of `sort` (`newest` when
                                            absent). A listing: nothing in it
                                            touches recall.
GET    /api/memory/census?kb=NAME[&offset=N&limit=N&type=TYPE&sort=unverified]
                                            MI-W1.2 — single-kb, uncapped-total
                                            paginated scan of ONE memory
                                            corpus's artifacts: salience, decay
                                            bucket, age, pin/link/supersede
                                            state (+ a corpus-local supersedes
                                            reverse lookup), tags, origin
                                            session, plus recall_count /
                                            last_recalled_at (same ledger
                                            fan-out as /recall above). MI-W2.3
                                            adds forgotten (true when
                                            kb-status=forgotten) — a census
                                            row DELIBERATELY still lists a
                                            soft-forgotten memory (the whole
                                            point of a tombstone: visible,
                                            not vanished) even though recall
                                            drops it. MI-W3.3a adds memory_type
                                            + `?type=` (episodic | semantic |
                                            procedural), an exact facet filter
                                            applied BEFORE pagination (total
                                            reflects the filtered count).
                                            MI-W3.4 adds source (the write-time
                                            trust tag), display-only.
                                            CT-A1 (U3 parse-back) adds author /
                                            source_kb / source_artifact /
                                            source_anchor — the highlight-
                                            provenance metas a "highlight →
                                            save as memory" write records,
                                            parsed back and surfaced (display
                                            only, never a scoring input) on
                                            both /recall and /census rows.
                                            Each row also has verdicts, what
                                            the owner said of it (an empty
                                            list: nothing; absent: they could
                                            not be read).
                                            CT-C3 adds failed (bool, omitted
                                            when false): true when the row
                                            carries the outcome:failed tag
                                            (`kb remember --failed` — a
                                            recorded tried-and-did-NOT-work
                                            approach; recall surfaces the
                                            same rows as `warns`). Display
                                            only.
                                            CT-E4 adds ?sort=unverified —
                                            agent-hot-human-cold rows first:
                                            the (recall_count > 0 AND never
                                            opened by this request's user —
                                            read_pct absent/0, the same
                                            CT-B6 condition the SPA tension
                                            badge uses) bucket leads,
                                            recall_count DESC within/after
                                            it, id ASC ties. Absent sort
                                            keeps the default id-ASC order
                                            byte-identical; any other value
                                            is a 400. Ordering only — never
                                            a scoring input.
                                            {rows:[…], total} — total is the
                                            TRUE uncapped corpus count, not
                                            just this page's length.
GET    /api/kb/{kb}/docs/{id}/memories-from
                                            CT-A1 — every memory highlighted
                                            FROM this artifact (the reverse of
                                            the author/source_kb/
                                            source_artifact/source_anchor
                                            provenance above). Fans out across
                                            every memory-scoped corpus on the
                                            daemon (invariant #28); one
                                            corpus's storage error is logged
                                            and dropped, never a 500 for the
                                            whole response. {rows:[{id, kb,
                                            title, summary, author, anchor,
                                            created_unix}, …]}.
                                            v0.46 SEG-A — asked from the HEAD
                                            artifact of a segmented session
                                            (part 1), it also lists memories
                                            highlighted from the later parts'
                                            artifacts; a part's own artifact
                                            lists only its own.
GET    /api/kb/{kb}/memories/{id}/lineage  MI-W2.4a — `kb memory log`'s data
                                            source: walks one supersede chain
                                            both directions (what {id}
                                            supersedes, forward; what
                                            superseded it, reverse), each
                                            node carrying id/title/created/
                                            forgotten. {id, start, 
                                            supersedes_chain, 
                                            superseded_by_chain}. MI-W4.3
                                            adds salience/decay_k/age_days/
                                            pinned per node — the SPA
                                            lineage viewer's per-node inline
                                            decay sparkline reuses the SAME
                                            projection ingredients /recall
                                            carries, never a third
                                            implementation.
GET    /api/kb/{kb}/memories/{id}/recalled-by
                                            CT-B2 — the memory-side reverse
                                            of the memory_recalls ledger (the
                                            session-side view is GET …/sessions/
                                            {sid}/recalls): every session that
                                            recalled this memory, newest-first
                                            (`kb memory recalled-by`'s data
                                            source). Fans out across every kb
                                            on the daemon (invariant #28 — the
                                            ledger lives with the RECALLING
                                            session's kb, not necessarily this
                                            memory's own {kb}); {id} need not
                                            still exist there (a forgotten/
                                            deleted memory's history stays
                                            readable, matching lineage's and
                                            memories-from's own posture).
                                            Capped at 200 rows total, newest-
                                            recalled-first. Labelled "recalls
                                            the capture pipeline saw"
                                            everywhere it's rendered — a
                                            best-effort census, never a
                                            complete injection log.
                                            {rows:[{session_kb, session_id,
                                            session_title?, turn_id?,
                                            recalled_at?}]}.
GET    /api/kb/{kb}/memories/{id}/commits   CT-F1 — the memory↔commit EXACT-ID
                                            join: every commit whose OWN
                                            message named this memory's id in
                                            a `Kb-Memory:` trailer, parsed
                                            back out of the capture envelope's
                                            already-resolved commits block
                                            into `memory_commits` (V0038).
                                            Distinct from the session→commits
                                            heuristic hop (`kb why-memory`'s
                                            chain): that says "the session
                                            that produced this memory also
                                            produced these commits", this says
                                            "this commit cited this memory".
                                            Fans out across every kb (#28 —
                                            the rows live with the RECORDING
                                            session's kb); {kb} is validated
                                            but not a filter (the trailer
                                            carries no kb name), and {id} need
                                            not still exist there. Capped at
                                            50 rows, newest-recorded-first,
                                            deduped by sha across corpora.
                                            **An empty list is a NON-SIGNAL**
                                            — the trailer is opt-in per repo
                                            (`git config --local
                                            kb.memoryTrailers true`) and OFF
                                            by default, so "no rows" almost
                                            always means "that repo never
                                            opted in". `recorded_at` is when
                                            the row was DERIVED, never a
                                            commit date (the envelope carries
                                            none and CT-F1 refuses a second
                                            git read). {rows:[{session_kb,
                                            session_id, sha_full, sha?,
                                            subject?, repo_root?,
                                            recorded_at}]}.
GET    /api/memory/triage[?kb=NAME&limit=N&reasons=CSV]
                                            MI-W4.4 — the bounded, DERIVED
                                            hygiene queue (`kb memory
                                            triage`'s data source). Gathers
                                            candidates from the SAME reads
                                            census/dupes/lineage already use
                                            (the shared document rows + pinned
                                            set per corpus, the corpus-local reverse
                                            kb-supersedes map, the MI-W3.1
                                            duplicate scan at its own 0.90
                                            default threshold, and the
                                            recall-usage ledger fan-out),
                                            scores with
                                            kb_core::triage::build_queue, and
                                            returns AT MOST `limit` items
                                            (default ~10). Pinned and
                                            forgotten memories never appear;
                                            a candidate with more than one
                                            applicable reason keeps only its
                                            MOST URGENT one. Never mutates.
                                            `recalled_never_used` (30+ days old,
                                            20+ captured recalls in the last
                                            90 days, no explicit reference; a
                                            floor) ranks last and holds at
                                            most 3 items; it adds
                                            `recall_count` (those recalls),
                                            `salience` and `floor`, and never
                                            touches recall scoring.
                                            `flags` (absent without any)
                                            counts the public `[kb-flag]`
                                            comments on stored memories, open
                                            or closed: {opened, confirmed,
                                            kept, waiting, by_tool:[{tool,
                                            opened, confirmed}]}. Confirmed =
                                            the memory was forgotten,
                                            superseded or set aside as wrong;
                                            `tool` comes from the
                                            comment tag `tool-<harness>`,
                                            `you` for the operator, `unknown`
                                            when not recorded.
                                            KNOW2-C: a memory with a verdict
                                            `wrong` or `not_here` is in no item
                                            and no pair; a `useful` one has no
                                            `high_salience_dormant` and no
                                            `recalled_never_used`. `verdicts`
                                            (absent without any) counts them:
                                            {useful, wrong, not_here}.
                                            {items:[{kb, id, title,
                                            source_relative, reason_kind,
                                            reason, urgency, …the ranking
                                            terms behind reason, copy?, other?,
                                            lost?, other_links?,
                                            flag_comment_id?}], total, scanned}.
                                            `reasons` (the names of `reason_kind`)
                                            leaves only items with one of them; it
                                            is read before the most urgent reason is
                                            picked, so a stronger one hides nothing;
                                            an unknown name is a 400. `total` counts
                                            the items before `limit` cuts.
                                            A pair of double memories is ONE item,
                                            on the copy to give up: the older one,
                                            unless only that way a project would
                                            lose the memory; never a pinned one.
                                            `copy` is that memory and `other` the
                                            one that stays (for
                                            `superseded_not_forgotten`: the newer
                                            one), each {kb, id, title, summary?,
                                            source_relative, created_unix?,
                                            reach:{every_project, projects}}.
                                            `other_links` are the links to PUT on
                                            `other` BEFORE `copy` is forgotten, and
                                            `lost` (a reach) is who still would no
                                            longer get the memory; both are absent
                                            when there is nothing to say. A pair
                                            waits while one side is flagged, and is
                                            no question when one side is superseded.
                                            A corpus whose pins or links could not
                                            be read has no pairs in the answer.
                                            `flag_comment_id` is the open
                                            `[kb-flag]` comment: resolving it says
                                            the memory is right.
GET    /api/memory/tombstone-era           MI-W2.4c — EPOCH HONESTY marker:
                                            {started_unix} — the moment this
                                            daemon became able to soft-forget
                                            (MI-W2.3) rather than hard-delete.
                                            `kb memory log` / `kb diff
                                            --between` caveat a window that
                                            starts before it.
POST   /api/kb/{kb}/artifacts               write a memory artifact (write-only;
                                            the watcher indexes it once). Returns
                                            {id, path}. v0.44 X3: optional
                                            `client_ref` (8-64 of [A-Za-z0-9_-],
                                            else 400) is an IDEMPOTENCY KEY — it
                                            names the file (<slug>-<ref>.html), so
                                            a second POST with the same key answers
                                            200 {id, path, replayed:true} and
                                            writes nothing (a lost response, or
                                            `kb remember`'s outbox replay). The
                                            file records its key in a
                                            `<meta name="kb-client-ref">` (v0.44
                                            X10), which the owner probe trusts;
                                            files without it fall back to the
                                            name shape. Absent
                                            => the timestamp name, 201, as before.
                                            A PAUSED corpus still gets the file
                                            (refusing would lose the text) and
                                            the answer, new or replayed, carries
                                            `paused: true` (omitted when false):
                                            nothing finds it until resume.
                                            KNOW2: with `supersedes` naming a memory
                                            of the same corpus, what the body leaves
                                            out comes from that one: who gets it
                                            (`global`, `linked_kbs`), tags, salience,
                                            decay and pin. `by_default` (a list of
                                            `reach`, `tags`) names what the caller
                                            filled in without being told to; it counts
                                            as left out. `source: fetched-web` takes
                                            over neither the pin nor "every project".
                                            Verdicts stay with the old memory.
                                            U3: four ADDITIVE optional
                                            provenance fields — author ("you" |
                                            "claude", the ROLE split, not an
                                            identity), source_kb, source_artifact,
                                            source_anchor (a review::Anchor). The
                                            SPA's highlight → save-as-memory sets
                                            them; every other caller omits them and
                                            gets byte-identical output. Recorded as
                                            kb-author / kb-source-* metas in the
                                            artifact source — SURFACED provenance,
                                            never a recall score term. MI-W3.3a adds
                                            an optional memory_type (episodic |
                                            semantic | procedural, validated closed
                                            set, 400 on an unknown value) — absent
                                            (untyped) by default, never inferred.
                                            MI-W3.4 adds an optional source
                                            (fetched-web | user-dictated |
                                            agent-inference, same closed-set
                                            validation) — the write-time TRUST tag,
                                            recorded as kb-source, SURFACED (census/
                                            recall), NEVER a score term.
                                            v0.44 X8: optional `created_at` (unix
                                            seconds) replaces the write time as
                                            the memory's `kb-created` — the recall
                                            DECAY BASIS (the filename keeps the
                                            write time). Must be > 0 (else 400);
                                            a future value is clamped to now.
                                            Any caller can set it — it is not
                                            reserved to proposal approval — so
                                            it is a self-declared age, not a
                                            verified one. Absent => now.
GET    /api/memory/dupes[?threshold=0.90&limit=50&kb=NAME]
                                            MI-W3.1 — ON-DEMAND cross-corpus
                                            duplicate report: likely-redundant
                                            memory PAIRS (high embedding
                                            similarity, not already linked by
                                            kb-supersedes in either direction,
                                            neither forgotten), fanned out across
                                            every memory corpus (invariant #28).
                                            NOT a contradiction detector — see
                                            `kb_core::memory::find_duplicate_pairs`'s
                                            doc comment. Flags cross_corpus pairs
                                            distinctly (the high-value case a
                                            same-corpus search can't see). `?kb=`
                                            restricts to one corpus (disables
                                            cross-corpus comparison). NEVER
                                            mutates anything. {pairs:[…],
                                            threshold, scanned}.
PATCH  /api/kb/{kb}/memories/{id}/salience  MI-W3.2b — edit ONLY a memory's
                                            salience (the one mutable memory meta
                                            via the API; patch_meta stays scoped to
                                            tags/category). Body {salience}, clamped
                                            to [0,1]. Splices kb-salience into the
                                            source via the same generic byte-
                                            preserving editors soft-forget uses.
                                            {id, salience}.
DELETE /api/kb/{kb}/artifacts/{id}[?purge=true]
                                            MI-W2.3 — forget a memory.
                                            Default: SOFT forget — splices
                                            kb-status=forgotten +
                                            kb-forgotten-at into the source
                                            (still on disk, still `kb search`-
                                            able, still listed by census
                                            flagged, dropped from recall).
                                            ?purge=true: the pre-W2.3 HARD
                                            delete (file + row gone, no
                                            trace). {id, purged}.
GET    /api/kb/{kb}/memories/{id}           KNOW2: one memory with its whole text:
                                            {kb, id, title, source_relative, text,
                                            about}. `about` says what a person needs
                                            to judge it: {sentence, created_unix?,
                                            reach {every_project, projects},
                                            only_when_named?, pinned?, below_floor?,
                                            forgotten?, replaced_by?, reports?
                                            [{comment_id, reason, by, at}],
                                            verdicts?}. Writes no history: a look is
                                            no visit.
PUT    /api/kb/{kb}/memories/{id}/verdict   KNOW2: what the owner says about a memory.
                                            Body {verdict, project?, note?}. `useful`
                                            is a mark and moves nothing. `wrong` keeps
                                            it from every agent. `not_here` keeps it
                                            from the agents of ONE project and needs
                                            `project`, the slug (`memory-x` is `x` and
                                            `My_App` is `my-app`, as agents ask; no
                                            kb has to exist); the others take none
                                            (400). `note` is at most 280 characters,
                                            longer is 400; absent keeps the one that
                                            is there, empty removes it. Agents may
                                            read it. Idempotent; the verdicts stand
                                            beside each other. Answers {verdicts}.
                                            Emits `memory.verdict` {kb, id} on a
                                            change only.
GET    /api/kb/{kb}/memories/{id}/verdict   What stands on one memory now,
                                            `{verdicts}`. Changes nothing.
DELETE /api/kb/{kb}/memories/{id}/verdict?verdict=V[&project=P]
                                            the Undo of one press. Idempotent; the
                                            memory is given again at its old rank.
GET    /api/memory/verdicts[?project=P&limit=N&cursor=…]
                                            KNOW2: the memories that are set aside,
                                            the newest press first: {memories [{kb,
                                            id, title, source_relative, verdict,
                                            about}], total, next_cursor?, degraded?}.
                                            With `project`: its `not_here` ones, and
                                            the `wrong` ones it would have got.
                                            `limit` is 50, at most 200.
DELETE /api/kb/{kb}/memories/{id}/replaces  KNOW2: the Undo of a correction, on the
                                            NEW memory: in one write of its file it is
                                            forgotten and replaces nothing, so the old
                                            one stands again as it was before (still
                                            set aside, if it was). {id, restored?}; a
                                            second call has no `restored`. 409 when it
                                            was replaced itself, or replaces nothing.
                                            Forgetting a correction (DELETE
                                            …/artifacts/{id}) is NOT this: the old one
                                            stays away.
POST   /api/kb/{kb}/memories/{id}/pin       M2: pin a memory above the decay floor
DELETE /api/kb/{kb}/memories/{id}/pin       unpin
POST   /api/kb/{kb}/memories/{id}/promote   promote a project memory to global
GET    /api/kb/{kb}/memories/{id}/links     L6: kbs a memory is linked-visible to
PUT    /api/kb/{kb}/memories/{id}/links     replace the whole link set
POST   /api/kb/{kb}/memories/{id}/links/{target_kb}    add a single link
DELETE /api/kb/{kb}/memories/{id}/links/{target_kb}    remove one
GET    /api/memory/policy                   daemon-wide decay policy. MI-W4.1
                                            adds drop_threshold (the active
                                            policy's salience floor; absent
                                            for loose — never a non-finite
                                            JSON number) so a client's decay-
                                            sparkline reference line never
                                            duplicates the strict/balanced/
                                            loose → threshold mapping.
PUT    /api/memory/policy                   set it (strict|balanced|loose)

# v0.10 K — anchor corkboard
GET    /api/anchors                         cross-kb pinned anchors
POST   /api/kb/{kb}/anchors/{artifact_id}   pin an anchor
DELETE /api/kb/{kb}/anchors/{artifact_id}   unpin

# RL-track (v0.18) — reading lists (ordered, section-aware, derived read state)
GET    /api/lists[?include_archived=true]   cross-kb list index (counts + minutes)
POST   /api/kb/{kb}/lists                   create {title, description?, pinned?}
GET    /api/kb/{kb}/lists/{id}              detail: ordered enriched entries
PATCH  /api/kb/{kb}/lists/{id}              {title?, description?|null, pinned?, archived?}
DELETE /api/kb/{kb}/lists/{id}              delete (entries cascade)
POST   /api/kb/{kb}/lists/{id}/entries      add {artifact_id|path, anchor?, note?, before?|after?|position?}
PATCH  /api/kb/{kb}/lists/{id}/entries/{eid} {note?|null, anchor?|null, read_override?: read|unread|clear, before?|after?|position?}
DELETE /api/kb/{kb}/lists/{id}/entries/{eid} remove (idempotent)
POST   /api/kb/{kb}/lists/{id}/prune         remove every tombstoned entry (artifact no
                                             longer resolves) in one tx → {removed}; one
                                             list.updated when removed > 0 (v0.33)
GET    /api/kb/{kb}/lists/{id}/export        ?format=json|md — portable kb-list/1 doc
POST   /api/kb/{kb}/lists/{id}/import        ?format=md|json&mode=replace|append (body = the doc)

# N-track — notes / todo-lists (Markdown artifacts, kb-category=note;
# excluded from the gallery grid but searchable + commentable)
GET    /api/notes[?folder=&status=]         cross-kb notes fan-out
GET    /api/kb/{kb}/notes[?folder=&status=] per-kb notes list
GET    /api/kb/{kb}/notes/{id}              one note (raw body_md + counts)
POST   /api/kb/{kb}/notes                   create {folder?,title?,body_md?,tags?,status?,notepad?,scrub?};
                                            400 when a part of `folder` starts with a dot
                                            or the folder leads outside the corpus;
                                            `scrub: true` puts title and text through the
                                            secrets scrub first, and the answer then carries
                                            `redactions` (how many secrets were hidden)
PATCH  /api/kb/{kb}/notes/{id}              update {title?,body_md?,status?,tags?}
POST   /api/kb/{kb}/notes/{id}/toggle       flip Nth checklist item {index,on}
POST   /api/kb/{kb}/notes/{id}/tasks        append a task {text}
DELETE /api/kb/{kb}/notes/{id}              delete (file + row)

# Wikilinks / backlinks — a note's [[target]] resolves to a corpus artifact;
# edges ride the existing graph (kind="link"). NoteDetail also carries `links`.
GET    /api/kb/{kb}/notes/{id}/links        outgoing [[…]] (resolved) + backlinks
GET    /api/kb/{kb}/backlinks/{id}          inbound refs to any artifact
GET    /api/kb/{kb}/wikilinks/suggest?q=    [[ autocomplete (title/basename)

# CT-F3 — unlinked mentions ("the graph you wrote is half the graph you
# meant"): docs whose PROSE names another artifact's exact title or unique
# basename with no kind="link" edge to show for it. DERIVED per request,
# never persisted (the dupes/triage posture); a human applies one row at a
# time. Code spans/fences, existing [[…]], Markdown link labels, self-
# mentions, names under 12 chars, ambiguous names and memory-session
# transcripts are all excluded. A memory (or any HTML artifact) may be a
# link TARGET but never a link SOURCE — invariant #29 — so its rows are
# reported with an honest `note` and refused by apply.
GET    /api/kb/{kb}/links/suggest[?limit=]  { suggestions[{src,dst,matched,
                                            match_kind,target,applicable,
                                            note?}], scanned, min_length,
                                            limit }. limit clamps to 1..=200
                                            (default 50); applicable rows sort
                                            first.
POST   /api/kb/{kb}/links/apply             {src,dst} artifact ids — splices
                                            [[target]] (or [[target|matched]])
                                            into src's Markdown source. The
                                            mention is RE-DERIVED first, so a
                                            stale row can't misfire: 404 = no
                                            unlinked mention (already linked /
                                            text changed), 400 = the source is
                                            HTML or a memory body (detail =
                                            the #29 note), 409 = the text is
                                            no longer spliceable. Every
                                            refusal leaves the file untouched.

# DCB — code references extracted from a doc's own bytes (coderef/1). HINTS
# ONLY: kb has no working tree and never resolves them (invariant #2/#4); the
# code daemon's /api/doc-lens turns these into resolved, trust-labelled links.
# A group's `key` (= its `kb-h-<slug>` anchor) is what kb-code stores as a
# claim's `group_anchor` and appends to the permalink as `?sec=<anchor>` (the
# `doc_section_href` on its `GET /api/doc-refs` claims, docs/kb-code.md).
GET    /api/kb/{kb}/docs/{id}/code-refs      one doc's refs + heading groups
GET    /api/kb/{kb}/code-refs?cursor=&limit=&refs=0
                                            corpus cursor feed (ASC keyset on
                                            extracted_at, artifact_id; cursor is
                                            ONE opaque string). `limit` clamps to
                                            1..=100 server-side. `refs=0` returns
                                            headers only — EVERY doc's `refs: []`
                                            AND `groups: []` (groups are
                                            reconstructed from ref rows; headers-
                                            only mode fetches none), counts
                                            (ref_count/group_count/…) stay intact.
                                            Any other numeric `refs=` value, or the
                                            param absent, returns full bodies;
                                            non-numeric `refs=`/`limit=` 400s.
                                            `?by_target=<path>` (CT-B3) flips to a
                                            reverse lookup instead — every doc whose
                                            extracted refs cite that EXACT path
                                            (`path_hint` match): "every doc citing
                                            config/importmap.rb" resolves to an
                                            artifact-id set in one request. Bypasses
                                            `cursor`/`limit` entirely (a complete
                                            resolution, not a page) and the response
                                            never carries `next_cursor`. `kb refs
                                            --by-target <path>` is the CLI verb;
                                            `--gallery` on either mode prints a ready
                                            `/?kb=&ids=` gallery deep-link over the
                                            resolved doc-id set (invariant #35).

# v0.13 Q4 — daemon-wide saved-queries store (DSL query persistence). CLI
# parity (W3 C-c): `kb queries list|save|rm`. A "scene" (the reflection
# canvas's named brush) is just a row here with path=/ — no separate store.
GET    /api/saved-queries                   list
POST   /api/saved-queries                   upsert (case-insensitive name)
DELETE /api/saved-queries/{name}            delete (case-insensitive, idempotent)

# U-track (v0.25) — quick capture: real files, staged-by-convention, into a
# per-kb capture/ folder, provenance-stamped at write time (kb-category=
# capture; kb-tags source:upload, from:<cli|spa|share>). The watcher indexes
# a capture like any other artifact — nothing new downstream (gallery,
# search, versions, share); `?category=capture` finds them in the gallery.
POST   /api/kb/{kb}/capture                 multipart: files[] (0..n) +
                                            title?, tags? (CSV), sanitize?
                                            (bool, default OFF), from?
                                            (defaults from the X-Requested-By
                                            header, kb-cli/kb-spa → cli/spa),
                                            url?, text?. Files present → each
                                            captured, gated on the kb's
                                            resolved extension→pipeline map
                                            (415 on an unmapped extension);
                                            no files but url/text → a small
                                            .md stub (kind:url-stub).
                                            Returns 201 {items:[{kb, id,
                                            source_relative, title, url?}]}.
                                            400 empty (no files/url/text);
                                            413 over the configured per-file
                                            cap ([server.capture]
                                            max_file_bytes, default 10 MiB)
                                            OR over the combined-request cap
                                            ([server.capture]
                                            max_request_bytes, default 64
                                            MiB — a multi-file batch's total
                                            size, checked up front against
                                            Content-Length); 400 on more
                                            than 50 files in one request (a
                                            fixed cap) or when the capture
                                            folder is a link that leads
                                            outside the corpus; 409 on a
                                            read-only corpus.
POST   /capture                             the Web Share Target action
                                            (`manifest.webmanifest`'s
                                            `share_target` — Android's share
                                            sheet POSTs here directly, no
                                            `/api` prefix). Same handler core
                                            as above; destination kb =
                                            `[server.capture].default_kb`
                                            else the first configured kb.
                                            Shared `.html` FILES default
                                            sanitize=ON here (untrusted saved
                                            pages) — everywhere else it's
                                            opt-in. Success → `303 See Other`
                                            to `/?captured=<kb>:
                                            <source_relative>` (percent-
                                            encoded) rather than the artifact
                                            detail, since indexing is async
                                            (the SPA shows a toast; no
                                            manual SSE event — the watcher's
                                            `artifact.indexed` is the
                                            authoritative confirm). **Lives
                                            OUTSIDE the /api nest** but
                                            carries the SAME bearer-auth +
                                            loopback bypass via an explicit
                                            `route_layer` — invariant #4's
                                            fail-closed guarantee still
                                            applies on a public bind.
                                            A batch with ANY file the kb
                                            cannot index (an image, a pdf)
                                            is a FILE share instead: no
                                            capture write; with the terminal
                                            tier on, `[terminal.files]` set
                                            and an admitted caller (exact
                                            present Origin, no token caller,
                                            no intent header: a navigation
                                            cannot send one) each file is
                                            kept in the files corpus (32 MiB
                                            per file, `index=false`), and the
                                            answer is `303` to
                                            `/send-file?shared=ok&n=<count>
                                            &k=<artifact id>...`; otherwise
                                            nothing is written and the `303`
                                            is `/send-file?shared=refused&
                                            reason=not-admitted|
                                            not-configured|too-large|quota|
                                            failed`. Only ids and codes ride
                                            the URL.
POST   /api/kb/{kb}/desk                    ephemeral LLM↔human handoff.
                                            Multipart: name (required stable
                                            slug) + one file (or `text`) +
                                            title?, tags?, session?,
                                            ttl_secs? (u64; 400 if 0 or
                                            > 10 years), sanitize?. Writes
                                            `handoff/<slug>.<ext>` (overwrite
                                            keeps the path-derived id).
                                            Stamps kb-category: handoff,
                                            tag `draft`, optional kb-session
                                            / kb-expires-at (display-only). An
                                            overwrite without ttl_secs keeps the
                                            expiry of the draft. Tags of the
                                            document stay, in the same list. 400
                                            when the file is not valid UTF-8.
                                            Returns {kb, id, source_relative,
                                            title, url?, created} (201 create
                                            / 200 overwrite). 415 unmapped
                                            ext; 409 read-only corpus. Inside
                                            `/api` (inherits auth_bearer).
GET    /api/desk[?kb=]                      federated handoff aggregate: every
                                            indexed `handoff/` doc across kbs
                                            (#28 fan-out; `?kb=` restricts,
                                            404 unknown). {items, attention} —
                                            items carry kb/id/source_relative/
                                            title/updated_unix/comments_open/
                                            comments_total/read_state (per-user
                                            rollup)/last_opened_unix?/
                                            changed_since_read + expires_at?/
                                            session_id?; attention = never-
                                            opened + changed-since-read count.
                                            READ3: read_state/last_opened_unix/
                                            changed_since_read use browser
                                            visits only (agent reads never
                                            count).
                                            Backs the SPA desk pill + the
                                            changed-since-read reader banner.

GET    /api/terms                           SPA-only terminal list [terminal]
POST   /api/terms                           SPA-only terminal launch [terminal]
POST   /api/terms/{id}/ticket               mint single-use WS ticket [terminal]
POST   /api/terms/{id}/upload               store a picture, answer its path [terminal]
POST   /api/terms/{id}/files                upload any file, answer its path + kb id [terminal]
POST   /api/terms/{id}/files/keep           keep a working-area file in the files corpus [terminal]
DELETE /api/terms/{id}/files/{name}         delete a file that was sent, and its kb copy [terminal]
POST   /api/terms/{id}/paste                paste text [terminal]
POST   /api/terms/{id}/enter                mark entered [terminal]
POST   /api/terms/{id}/keys                 send keys [terminal]
POST   /api/terms/{id}/kill                 kill terminal [terminal]
POST   /api/terms/{id}/pause                pause terminal (BPH-S2) [terminal]
POST   /api/terms/{id}/resume               resume a paused terminal, same id [terminal]
GET    /api/terms/restart                   what a restart of the machine closed [terminal]
GET    /api/terms/restart/{id}              one of them in full [terminal]
POST   /api/terms/restart/reopen            open them again, all or these [terminal]
POST   /api/terms/restart/go-on             tell those that stopped in the middle [terminal]
PUT    /api/terms/restart/auto              after the next one, by itself or not [terminal]
POST   /api/terms/restart/done              put that round away [terminal]
PUT    /api/terms/{id}/keep                 pin against the policy [terminal]
DELETE /api/terms/{id}/keep                 unpin [terminal]
PUT    /api/terms/{id}/look                 light or dark, told to the program [terminal]
PUT    /api/terms/{id}/go-on                go on by itself after a failed turn [terminal]
DELETE /api/terms/{id}/go-on                not by itself [terminal]
GET    /api/terms/memory                    pause policy view [terminal]
GET    /api/terms/typed                     whether input boxes hold text [terminal]
PATCH  /api/terms/{id}                      write the label and the pin [terminal]
POST   /api/terms/search                    one text in every terminal, in the body [terminal]
POST   /api/terms/search/past               the same text in the captured conversations [terminal]
GET    /api/terms/turns                     the host's queue of heavy jobs [terminal]
POST   /api/terms/turns/{id}                let a waiting job go first, or end a job [terminal]
GET    /api/terms/move/{sid}                whether a session outside kb can be moved here [terminal]
POST   /api/terms/move/{sid}                end it there and go on with it here [terminal]
POST   /api/terms/{id}/take-size            take grid [terminal]
GET    /api/terms/{id}/read                 relay read [terminal]
GET    /api/terms/{id}/history              relay history [terminal]
GET    /api/terms/{id}/grid                 relay grid report [terminal]
GET    /api/terms/{id}/ls                   list the working area [terminal]
GET    /api/terms/{id}/file                 download one file, attachment only [terminal]
GET    /api/terms/{id}/changes              the changed files of the launch cwd, or of a copy of its repository, vs HEAD or the branch's start, typed states [terminal]
GET    /api/terms/{id}/copies               the copies (git worktrees) of the launch cwd's repository, newest commit first, typed states [terminal]
GET    /api/terms/{id}/diff                 one file's diff vs HEAD (or the branch's start) in the launch cwd, typed states [terminal]
GET    /api/terms/{id}/browser              who has the agent's browser, off unless `[terminal] browser` [terminal]
POST   /api/terms/{id}/browser/take         the person takes it over [terminal]
POST   /api/terms/{id}/browser/give         and gives it back [terminal]
POST   /api/terms/{id}/browser/input        what the person does in it, numbered [terminal]
POST   /api/terms/{id}/browser/keep         keep its logins for the project, or not [terminal]
POST   /api/terms/{id}/browser/forget       close it and delete its logins [terminal]
POST   /api/terms/{id}/browser/ticket       single-use ticket of its socket, and of no other [terminal]
GET    /api/terms/{id}/browser/ws           the live view: states and pictures [terminal]
GET    /api/terms/{id}/runs                 the small terminals of an answer's commands, off unless `[terminal] exec` [terminal]
POST   /api/terms/{id}/runs                 run the confirmed commands in one, up to the first that fails [terminal]
POST   /api/terms/{id}/runs/programs        whether programs of these names are there, yes or no [terminal]
POST   /api/terms/{id}/runs/{run}/go        go on in its shell after a failure [terminal]
POST   /api/terms/{id}/runs/{run}/stop      stop what is at work, keep the output [terminal]
POST   /api/terms/{id}/runs/{run}/close     stop it and forget it [terminal]
POST   /api/terms/{id}/runs/{run}/size      give it another size [terminal]
GET    /api/terms/{id}/runs/{run}/text      the end of its output without secrets, for a message [terminal]
POST   /api/terms/{id}/runs/{run}/ticket    single-use ticket of its socket, and of no other [terminal]
GET    /api/terms/{id}/runs/{run}/ws        its terminal, the frames of `/api/terms/{id}/ws` [terminal]
POST   /api/terms/{id}/exec                 run one command line on the host, off unless `[terminal] exec`, typed states [terminal]
GET    /api/terms/{id}/agents               the agents of the session: state, open tool call, figures, kb-agents/1 [terminal]
GET    /api/terms/{id}/agents/{agent}/about  one agent at a glance: asked, did, gave, kb-agent-about/1 [terminal]
GET    /api/terms/{id}/agents/{agent}/asked  one agent's whole request, kb-agent-asked/1 [terminal]
GET    /api/terms/{id}/agents/{agent}/steps  the steps of one kind of one agent, kb-agent-steps/1 [terminal]
GET    /api/terms/{id}/agents/{agent}/tail  one agent's turns, live and read-only, kb-conv-tail/1 [terminal]
GET    /api/terms/{id}/conversation/tail    live tail beyond the last capture, provisional open turn, the message being written, kb-conv-tail/1 [terminal]
POST   /api/terms/files/keep                keep a document a session left in its folder [terminal]
GET    /api/terms/files/kept                list kept files, newest first [terminal]
GET    /api/terms/{id}/kept/{artifact_id}   download a kept original, attachment only [terminal]
POST   /api/terms/{id}/release-size         release grid [terminal]
POST   /api/terms/{id}/resize               resize grid [terminal]
POST   /api/terms/{id}/viewer-close         close spa viewer [terminal]
GET    /api/terms/media/{sha256}            stored terminal picture [terminal]
                                            Prompt queue (PQSTORE): the
                                            operator's per-project saved
                                            to-do prompts, kept by the
                                            daemon so every device sees
                                            one list (ledger schema
                                            `kb-term-prompts/1`, one
                                            file per project in the
                                            state dir, never indexed,
                                            registered in backup and
                                            reset). `{project}` is a
                                            project slug (the slate
                                            slug grammar). GET uses `gate_read`;
                                            POST/PATCH/DELETE use
                                            `gate`; token callers are
                                            refused and the loopback
                                            bypass does not apply (as
                                            for every terminal route).
                                            Bodies are capped at 16 KiB
                                            (413). `rev` is the ETag and
                                            moves on every mutation. The daemon
                                            never sends a queued prompt to a
                                            terminal, except one the operator
                                            marked `when_done` (below): once, at
                                            the end of a turn, into the same
                                            terminal and session. It never logs,
                                            events or indexes its text; the
                                            SPA's Send pastes it with no Enter.
                                            Typed errors: `bad-text`
                                            400, `queue-full` 409 (100
                                            items, done ones included),
                                            `too-many-projects` 409,
                                            `prompt-not-found` 404,
                                            `prompts-stale` 412,
                                            `prompt-going-out` 409 (it is
                                            being sent now),
                                            `prompt-not-marked` 409,
                                            `prompt-line-taken` 409,
                                            `precondition-required` 428,
                                            `prompts-corrupt` /
                                            `prompts-io` 500 (a ledger
                                            with an unknown schema is
                                            left untouched).
GET    /api/term-prompts                    every item marked `when_done`,
                                            of all projects: {items:[{project,
                                            rev, item}]} [terminal]
POST   /api/term-prompts/{project}/{item}/send
                                            send a marked item now, without
                                            waiting for the end of the turn;
                                            every other check stays. Answers the
                                            queue; the item's `when_done` says
                                            what came of it. `prompt-not-marked`
                                            409; `prompt-line-taken` 409 while a
                                            marked item before it, or a text of
                                            dispatch, may stand in the input line
                                            [terminal]
                                            `when_done` on an item: {term_id,
                                            session_id, armed_at, state, why?}.
                                            Set by `arm:"<term id>"` on POST
                                            (with `text`) or PATCH, taken off by
                                            `disarm:true`, by an edit of the
                                            text and by `done`. The terminal
                                            needs a verified session. `state`:
                                            `armed` (waits; `why` says for what:
                                            `asks`, `just-typed`, `unsent` (a
                                            line was begun), `other-text` (of
                                            dispatch), `helpers` (background
                                            agents work on), `unlinked`,
                                            `no-turn-yet`, `unreachable`,
                                            `earlier`, `stopped` (the turn
                                            failed), `you-stopped` (a person
                                            stopped it); absent: for the end of the
                                            turn), `sending`, `unsure` (may have
                                            been sent; never sent again),
                                            `written` (in the input line, Enter
                                            refused), `ended` (not sent; `why`:
                                            `closed`, `restarted`, `paused`,
                                            `other-session`, `session-ended`,
                                            `too-old`, `refused`). A sent item is a
                                            done one without the mark. A file
                                            with a mark has the schema
                                            `kb-term-prompts/2`.
GET    /api/term-prompts/{project}          a project's saved prompt queue
                                            {project, rev, items:[{id, text,
                                            created_at, done_at, order}]} +
                                            ETag "<rev>"; rev 0 and no items
                                            when it has none [terminal]
POST   /api/term-prompts/{project}          append {text} (1..8192 bytes after
                                            trim, no NUL; 100 items per
                                            project, 64 projects): 201 + the
                                            queue. No If-Match (adds commute)
                                            [terminal]
PATCH  /api/term-prompts/{project}/{item}   {text?, done?, position?} (>=1,
                                            position clamped): If-Match
                                            REQUIRED (428 without, 412
                                            `prompts-stale` + current ETag
                                            and a numeric `rev` in the body
                                            when stale); a no-op (nothing
                                            changed) does not bump,
                                            write or emit [terminal]
DELETE /api/term-prompts/{project}/{item}   remove an item, answer the queue;
                                            If-Match honoured when sent
                                            (412 when stale). Removing the
                                            last item deletes the ledger
                                            file: rev 0 again, and the
                                            project's slot is free [terminal]
GET    /api/term-launches                   the saved launches {rev, items:[{id,
                                            name, harness, cwd, renderer?,
                                            prompt?, model?, timer?,
                                            timer_set_unix?,
                                            last?, next_unix?}]} + ETag "<rev>";
                                            rev 0 and
                                            no items when there are none. One
                                            daemon-wide list (schema
                                            `kb-term-launches/1`, `/2` while an
                                            item has a timer, `/3` while one
                                            has a model; one 0600 file
                                            in the state dir, packed by backup),
                                            gated and stored like the prompt
                                            queue; its text is never logged,
                                            evented or indexed. `timer` {at
                                            "HH:MM", days [1 Monday..7], zone
                                            (IANA)}: the daemon starts it then
                                            and sends its prompt; `next_unix` is
                                            when. `last` {due_unix, outcome,
                                            term?, why?, seen?}: what came of the
                                            last time; outcome `starting`,
                                            `sent`, `unsent` (started, the prompt
                                            did not go), `refused`, `missed`,
                                            `skipped`, `interrupted`; of the last three
                                            `term` is the terminal of the time
                                            before, which the next run looks at
                                            first [terminal]
POST   /api/term-launches                   append {name, harness, cwd,
                                            renderer?, prompt?, model?, timer?}: 201 +
                                            the list.
                                            name 1..60 characters after trim;
                                            harness, cwd and renderer as in
                                            `POST /api/terms` (`classic` is kept
                                            as absent); prompt as a queued
                                            prompt, and one line. A bad field is
                                            400 `bad-launch`, the 51st 409
                                            `launches-full`. The folder is not
                                            looked up and nothing is launched. A
                                            `timer` needs claude or omp and a
                                            prompt that opens no menu. No
                                            If-Match (adds commute) [terminal]
PATCH  /api/term-launches/{id}              {name?, harness?, cwd?, renderer?,
                                            prompt?, model?, timer?, timer_off?,
                                            seen?}
                                            (>=1): If-Match REQUIRED
                                            (428 without, 412 `launches-stale` +
                                            current ETag and a numeric `rev`
                                            when stale); `renderer` `classic` and
                                            an empty `prompt` or `model` clear
                                            theirs, as
                                            `timer_off` true does (not beside
                                            `timer`); `seen` true marks `last` as
                                            read; a
                                            no-op does not bump, write or emit;
                                            404 `launch-not-found` [terminal]
DELETE /api/term-launches/{id}              remove one, answer the list;
                                            If-Match honoured when sent (412
                                            when stale). An emptied list keeps
                                            its file and its `rev`. A file with
                                            an unknown schema is left untouched:
                                            500 `launches-corrupt` (`launches-io`
                                            when it cannot be read or written)
                                            on every route [terminal]
GET    /api/term-starts                     the projects the operator works on, for
                                            the launcher: {projects:[{id, name,
                                            cwd, harness, starts_30d,
                                            last_start_unix, active_unix,
                                            last:{session_id, name, harness,
                                            cwd, active_unix, running}}],
                                            models:{<harness>: <model>},
                                            last_harness?}, most starts in
                                            30 days first, then the newest
                                            start; at most 200. Made from the
                                            newest captures with two user turns
                                            or more, without one-shot and
                                            dispatched sessions and those in
                                            temporary folders and worktrees.
                                            `harness` can be launched: that of
                                            the last two sessions when they
                                            agree, else `last_harness`. `last`
                                            is the session that was active last,
                                            its name scrubbed; `running` when it
                                            has not ended, in a terminal or
                                            elsewhere, or a program still holds
                                            it. `models` is what each
                                            tool ran on last, to be shown. For
                                            launching only: no search or recall
                                            reads it. No question to the runner but
                                            the shared one of `place` (who holds a
                                            session).
                                            500 when no sessions corpus could be
                                            read [terminal]
GET    /api/term-copies?cwd=&name=          what a separate copy of the project
                                            `cwd` is in would be, for a new session:
                                            {state, main?, name?, from?, changed?}.
                                            `state`: "ready", "no-git",
                                            "not-a-repo" (a bare one too),
                                            "no-commit", "submodules", "no-main"
                                            (its `.git` is kept elsewhere) or
                                            "runner-too-old"; only "ready" has the
                                            rest. `name` is the next free name, made
                                            plain from the one that was sent, else
                                            `copy-MM-DD`; the branch has the same.
                                            `from`: the branch the main folder is on,
                                            absent on none. `changed`: files there
                                            that are not committed, absent when they
                                            were not counted within 5 s. Makes
                                            nothing. 404 when `cwd` is not there
                                            [terminal]
POST   /api/term-copies                     {cwd, name?, key}: the runner makes a
                                            copy (a git worktree) of the project in
                                            `<beside its main folder>/.worktrees/
                                            <project>/<name>`, on a new branch of
                                            that name, from the commit the main
                                            folder is on. It only adds, and runs no
                                            hook of the project. `key` (8 to 64
                                            letters, digits, hyphens) stands for ONE
                                            copy: the same body again never makes a
                                            second one. Answers {state, folder?,
                                            cwd?, branch?, from?, local_notes, why?}
                                            within some seconds: 202 "making" (send
                                            the same body again), 201 "made", 200
                                            "failed" with `why`: "not-possible",
                                            "blocked" (a link or a file where the
                                            copies go), "denied", "full", "slow"
                                            (10 minutes), "stopped" (the runner was),
                                            "failed". With "failed", `folder` is what
                                            was left. `cwd` is where to start:
                                            the same folder of the project when the
                                            copy has it. `local_notes`:
                                            `CLAUDE.local.md` went along; no other
                                            ignored file does. It starts no terminal.
                                            409 `terminal-runner-too-old`, 429
                                            `terminal-cap` where `max_terms` is 0.
                                            Not logged with a name or path, on no
                                            event [terminal]
POST   /api/term-clones/look                {address, parent, name?}: what a clone of
                                            this repository would be. {state, label?,
                                            name?, folder?, taken?, there?, branch?,
                                            pull?}. `state`: "ready", "password" (one
                                            stands in the address), "protocol"
                                            (neither https nor ssh), "bad-address",
                                            "no-git"; only "ready" has the rest.
                                            `name`: the one it would get, `taken` the
                                            one asked for when something is there,
                                            `there` a folder in `parent` that is a
                                            clone of it. Asks no network, makes
                                            nothing. A POST, so that no address is in
                                            a URL [terminal]
GET    /api/term-clones/mine                the repositories of whoever `gh` is signed
                                            in as on the host: {state:"ready"|"no-gh"|
                                            "signed-out"|"failed", repos:[{name,
                                            private, kib}]}, at most 100, the last
                                            changed first. No login is read, logged
                                            or sent [terminal]
POST   /api/term-clones                     {key, address, parent, name, latest?,
                                            modules?, launch, message?}: the runner
                                            clones the repository into the new folder
                                            `name` in `parent` (the next free name
                                            when it is taken), then the daemon starts
                                            a session in it by itself. `launch`:
                                            {harness, renderer?, rules?, model?, look?,
                                            own_theme?, group?}, as in `POST
                                            /api/terms`. `latest`: depth 1. `modules`:
                                            its submodules too. `key` (8 to 64
                                            letters, digits, hyphens) stands for ONE
                                            clone. 202 while it runs, 201 when it is
                                            there, 200 with `state: "failed"`: the row
                                            of the list below. Https and ssh only, no
                                            prompt, no hook. 400 for an address with a
                                            password or of no such kind, 409
                                            `terminal-conflict` while three run, 409
                                            `terminal-runner-too-old`, 429
                                            `terminal-cap` where `max_terms` is 0.
                                            Not logged with an address, name or path,
                                            on no event [terminal]
GET    /api/term-clones                     {clones:[{key, state:"making"|"made"|
                                            "failed", label, address, harness, folder?,
                                            branch?, latest, modules, step?, percent?,
                                            bytes?, large, why?, left?, waits, term?,
                                            not_started?, message}]}, the oldest
                                            first, of the last two days, without those
                                            that were put away. `step`: "asking",
                                            "getting", "unpacking", "writing". `why`:
                                            "not-found", "no-key", "unknown-host",
                                            "no-branch", "full", "too-big" (5 GB),
                                            "slow" (60 minutes), "network", "denied",
                                            "no-git", "modules", "stopped",
                                            "interrupted" (the runner was restarted),
                                            "failed". `left`: what is still on the
                                            disk. `waits`: its session is to start;
                                            `term`: the one that did; `not_started`:
                                            why none. `message`: a first message is
                                            kept for a page [terminal]
POST   /api/term-clones/{key}               {do:"stop"} ends it and clears away what it
                                            made; {do:"again", new_key, latest?} clones
                                            once more under a new key, and answers
                                            that row; {do:"start"} starts its session
                                            when that did not go; {do:"seen"} puts it
                                            away with its message. 404 for a key the
                                            runner does not know [terminal]
POST   /api/terms/{id}/first-message        {page, take}: the message that was given
                                            before this terminal could start: {text?}.
                                            `take: false` only shows it. `take: true`
                                            gives it to `page`, a word the page made
                                            for itself, and to no other from then on;
                                            that page writes it. No `text`: another
                                            one has it, or there is none [terminal]
POST   /api/term-folders                    {parent, name, git?}: the runner makes one
                                            new folder `name` in `parent`, for a new
                                            project, with an empty git repository
                                            when `git` is true (no commit, no
                                            remote). `parent` is absolute, or `~` or
                                            `~/...` for the home of the runner's
                                            user; it must be there and be no link.
                                            Answers {path, created, git:"off"|
                                            "made"|"failed"}: 201 for a new folder,
                                            200 with `created: false` for one that
                                            was there, which is not touched. When
                                            git fails the folder stays. 400 for a
                                            name or a path that is not plain, 403
                                            `terminal-denied` without permission,
                                            404 `terminal-not-found` when `parent`
                                            is not there, 409
                                            `terminal-runner-too-old`, 422
                                            `terminal-not-a-file` when the name is
                                            taken by something else, 429
                                            `terminal-cap` where `max_terms` is 0.
                                            Not logged with its name or path, on no
                                            event [terminal]
GET    /api/term-looked                     when each session was last looked at,
                                            on any device: {rev, looks:[{session,
                                            at, turn}]} + ETag "<rev>", oldest
                                            first, the newest 200. `at` is epoch
                                            milliseconds, `turn` the newest turn
                                            the conversation showed (`null`: the
                                            terminal's own screen was looked at).
                                            One 0600 file (`kb-term-looked/1`),
                                            packed by backup [terminal]
POST   /api/term-looked                     {looks?:[{session, at, turn}],
                                            undo?:[{session, at, was}]}, at most
                                            200 of each: the list as it is then.
                                            The newest look of a session wins, in
                                            whatever order they come, so there is
                                            no If-Match; one more than five
                                            minutes in the future counts as now.
                                            `undo` takes a look back: while the
                                            session's look is still the one of
                                            `at`, it is `was` again (`null`: it
                                            had none). A bad id or time refuses
                                            the whole request, 400 `bad-look`; a
                                            write that changes nothing bumps and
                                            emits nothing. A file with an unknown
                                            schema is left untouched: 500
                                            `looked-corrupt` (`looked-io` when it
                                            cannot be read or written) [terminal]
GET    /api/ideas[?project=NAME]            what was proposed for each project:
                                            {rev, ideas:[{id, project, title,
                                            body?, cwd?, by?:{harness?, session?},
                                            created_unix, state, started?:{term,
                                            unix, unsent?, by_line?}, done_unix?}],
                                            queue:{on, at_once, harness, model?,
                                            hours?:{from, to, zone?},
                                            ids}, waits?}, the ideas in the
                                            order they were written down. `state` is
                                            `open`, `started` or `done`; `term` is
                                            empty while kb starts one; `unsent`
                                            says why the line did not reach the
                                            agent. `queue.ids` stand in line, the
                                            next one first; `waits` says why none of
                                            them starts now. One 0600 file
                                            (`kb-ideas/2`, `/3` while `hours` are
                                            set), packed by backup
POST   /api/ideas                           {project, title, body?, cwd?, by?}: 201
                                            and the idea; 200 and the one that is
                                            there when the project has the same title
                                            that is not done. A project is the name
                                            of its folder; title one line of at most
                                            160 characters, body at most 4000 bytes,
                                            cwd absolute: 400 `bad-idea`. With 300
                                            that are not done: 409 `ideas-full`
PATCH  /api/ideas/{id}                      {state}: `done`, or `open` to start it
                                            again. The newest 40 done ones are kept
DELETE /api/ideas/{id}                      take it off the list (204)
PUT    /api/ideas/{id}/line                 {first?}: put it in line, behind the
                                            others or before them. It must be open
                                            and have a folder: 400 `bad-idea`
                                            [terminal]
DELETE /api/ideas/{id}/line                 take it out of the line [terminal]
PUT    /api/ideas/queue                     {on, at_once, harness, model?,
                                            hours?:{from, to, zone?}} (204): all of
                                            it, what is left out is taken off.
                                            With `on`, kb starts what stands in line
                                            by itself: one per project until it is
                                            closed and its last turn is over, at most
                                            `at_once` (1 to 6) agents at work, none
                                            while memory is short or an agent of
                                            `harness` stands on a limit of its plan.
                                            One whose launch is refused goes to the
                                            end of the line; the next is tried five
                                            minutes later. The sessions have "Go on
                                            by itself" on. With `hours` they start
                                            only from `from` to `to`: minutes after
                                            midnight, as for
                                            `PUT /api/term-push/quiet`, on the clock
                                            of `zone` (an IANA name; without it the
                                            daemon's). Bad times or a zone the daemon
                                            does not know: 400 `bad-idea` [terminal]
POST   /api/ideas/{id}/start                {harness, model?, cwd?} starts a session of
                                            Claude or omp in `cwd` or the idea's own
                                            folder, with every check and the cap of
                                            `POST /api/terms`; its line goes once the
                                            agent is ready. {term} gives it to an
                                            agent that runs. The agent gets the title
                                            and how to read and close it. 409
                                            `idea-not-started` with the reason when
                                            it is not `open`, no terminal started or
                                            the agent could not take it. The operator's alone: token
                                            callers are refused [terminal].
                                            Every change emits `ideas.changed`
                                            `{rev}`; a file with an unknown schema is
                                            left untouched: 500 `ideas-corrupt`
                                            (`ideas-io` when it cannot be read or
                                            written)
GET    /api/groups[?term=ID][&session=SID]  the named groups of terminals: {rev,
                                            groups:[{id, name, created_unix,
                                            used_unix, closed_unix?, made_by?: {by,
                                            harness?, session?}, kept, heading}],
                                            here?: {term, place?: {group: id|null,
                                            name?, by: you|command|inherited,
                                            harness?, at_unix, from?}}}. The open
                                            ones by name, then the closed ones.
                                            `made_by` is absent for one the operator
                                            made; `heading` is false for one an
                                            agent made while one terminal stands in
                                            it and the operator did not keep it.
                                            `here` is about the terminal that was
                                            named; no `place`: nobody chose, so it
                                            stands under its project; `group: null`:
                                            somebody chose "by project".
                                            `of_session` is the `place` of the
                                            session that was named (the session
                                            page asks it), absent while nobody
                                            chose. Read from
                                            the file (`kb-groups/1`) and the live
                                            registry, the runner is not asked
POST   /api/groups/join                     {term, session?, name}: an agent puts
                                            its own terminal into an open group,
                                            only while that terminal has no place.
                                            200 {rev, result: joined|already,
                                            group}. `auth_bearer`, not of the
                                            terminal tier, like `POST /api/tell`.
                                            The caller is the session the daemon has
                                            verified in `term`; a `session` that is
                                            another one, or that nothing confirms, is
                                            409 `group-not-confirmed`. A terminal kb
                                            knows that holds no session (a plain
                                            shell) is placed by its id. 404
                                            `group-not-found` with `open`, the names
                                            that are; 409 `group-closed`; 409
                                            `group-placed` with `place`, where it
                                            stands and by whose choice
POST   /api/groups/new                      {term, session?, name, anyway?}: an
                                            agent makes a group and stands in it, in
                                            one step: 201 {rev, result: made, group}.
                                            The same caller and the same empty place
                                            as `join`, but only a verified session.
                                            An open group of that name (without case,
                                            accents, spaces and signs) is joined
                                            instead: 200 `joined`. 409 `group-near`
                                            with `near`, when an open one has almost
                                            that name and `anyway` is not true; 409
                                            `group-made-already`, one per session;
                                            409 `groups-full` when 12 are open. 400
                                            `bad-group-name`: a name is one line of 1
                                            to 40 letters (any script), digits,
                                            spaces and `- & . , / ' + ( )`, not
                                            beginning with a dash. 422 `group-secret`
                                            (the scrub found something); no refusal
                                            repeats the name
POST   /api/groups                          {name, place?: {term|session}}: the
                                            operator makes one: 201, or 200 and the
                                            open one of that name; a closed one is
                                            opened again (201). 409 `groups-full`
                                            when 20 are open [terminal]
POST   /api/groups/place                    {term|session, group: ID|null}: the
                                            operator moves a terminal or a session;
                                            null is "by project". One an agent made
                                            is the operator's once something is moved
                                            into it, and is gone when the last one is
                                            moved out of it. 200 {rev, group?}
                                            [terminal]
PATCH  /api/groups/{id}                     {name?, open?, keep?}: rename it (409
                                            `group-exists`), close it (`open:
                                            false`), open it again, or take over one
                                            an agent made (`keep`; a rename does so
                                            too). A close is 409 `group-busy` with
                                            `busy` while terminals in it run, are
                                            paused, do not answer or wait after a
                                            restart, and 503
                                            `group-runner-unavailable` when the
                                            runner does not say. 200 {rev, group?,
                                            ended?: [ID]}: the terminals in it that
                                            are over and still listed. One that never
                                            had a session is gone then [terminal].
                                            One an agent made and nobody kept is
                                            closed by kb itself when nothing in it
                                            runs or waits any more.
                                            Every change emits `groups.changed`
                                            `{rev}`, never a name. A file that cannot
                                            be read is left untouched: 500
                                            `groups-corrupt` (`groups-io`), and the
                                            list of terminals is by project
GET    /api/windows/{kind}/{key}/{file}     a named group (`g`, its id) or a project
                                            (`p`, its name) as an app of its own on a
                                            phone. `file` is `manifest.webmanifest`
                                            (id and scope `/w/{kind}/{key}/`, the name,
                                            the icons; `no-store`), `icon-192.png` or
                                            `icon-512.png` (kept one day, private). The
                                            browser asks for them itself and cannot
                                            send `X-Kb-Intent`: `Sec-Fetch-Site` must
                                            be there and be `same-origin` or `none`;
                                            the rest is the gate of the other GETs.
                                            404 without a body when the group is not
                                            there; a closed one is. Only a page under
                                            `/w/{kind}/{key}/` links it [terminal]
POST   /api/terms/order                     {term, before|after: ID, rows:[{term,
                                            block}]}: the operator puts a terminal
                                            directly before or after another one.
                                            `rows` is what the page showed, in its
                                            order, both of them in it: 2 to 500. A
                                            `block` is `project:<name>` or
                                            `group:<id>`. The rows without a place
                                            get the one they were shown at, the
                                            others keep theirs, so of two moves at
                                            the same time both are kept. From then
                                            on the block stands still. 200 {rev}
                                            [terminal]. Or {block, before|after:
                                            BLOCK, blocks:[...]}: a whole project or
                                            group goes before or after another one,
                                            by the same rule; `blocks` is what the
                                            page showed, 2 to 500. From then on all
                                            blocks stand still, a new one goes to
                                            the end, and the place of one without a
                                            terminal is kept (at most 1000, those
                                            seen longest ago go first)
POST   /api/terms/order/automatic           {blocks:[...]}: these order themselves
                                            again. With `by_name: true` the blocks
                                            stand by name again (`blocks` may be
                                            empty). 200 {rev} [terminal]. Kept in one
                                            0600 file (`kb-term-order/1`), packed by
                                            backup; the places themselves are the
                                            `order_*` fields of `GET /api/terms`. At
                                            most 2000 sessions are remembered: over
                                            it those without a place go first, then
                                            the ones seen longest ago; a terminal is
                                            forgotten when nothing lists it. A change
                                            emits `term.order` `{rev}`, never a name.
                                            A file that cannot be read is left
                                            untouched: 500 `term-order-corrupt`
                                            (`term-order-io`), and the pages order
                                            the rows by themselves
GET    /api/term-rules[?cwd=/abs/path]      the operator's rules for new sessions:
                                            {rev, everywhere, projects:[{project,
                                            text}], runner_takes?, main?} + ETag
                                            "<rev>".
                                            `everywhere` is "" when there is none;
                                            a project is the name of its folder.
                                            `runner_takes`: whether the runner
                                            hands them to a session, absent when
                                            it did not answer. With `?cwd=`,
                                            `main` is the main folder of the
                                            repository that folder is in, absent
                                            when it is in none or nobody can say:
                                            a copy whose own path has no rules
                                            gets those of `main`. One 0600 file
                                            (`kb-term-rules/1`), packed by backup
                                            [terminal]
PUT    /api/term-rules                      {project, text}: the whole text of one
                                            project, or of every session when
                                            `project` is null; an empty one takes
                                            the rules away. Answers all of them.
                                            `If-Match` is required (428 without,
                                            412 `rules-stale`). At most 4096 bytes
                                            each and 100 projects, no control
                                            characters but newline and tab: 400
                                            `bad-rules`. A file with an unknown
                                            schema is left untouched: 500
                                            `rules-corrupt` (`rules-io` when it
                                            cannot be read or written) [terminal]
GET    /api/term-pulls                      the pull requests the sessions in the
                                            terminals opened: {sessions:[{session,
                                            pulls:[{repo, number, asked?}]}]}, oldest
                                            first, the newest 40 of each. `repo` is
                                            `owner/name` on github.com. Read from
                                            the captures (`gh pr create` and the
                                            address it printed), all parts of a long
                                            session as one; a session without any is
                                            left out. How one stands is not here: kb
                                            asks no forge (kb-code's `/api/pulls`
                                            does). `asked`: its agent was told to
                                            merge it, less than a day ago [terminal]
POST   /api/term-pulls/merge                {session, repo, number}: the page told
                                            the agent of `session` to merge this one.
                                            Merges nothing and types nothing: when a
                                            capture of the session shows that
                                            GitHub says it is merged (`gh pr view
                                            --json state,url`), the operator's devices
                                            get one push message. Forgotten after a
                                            day. 204; 400; 500 `merges-io` [terminal]
GET    /api/term-push                       {public_key, devices:[{id, name,
                                            finished, always, created_unix}],
                                            quiet:{rev, on, from, to,
                                            questions}}: what a
                                            browser subscribes with (made at the
                                            first call), the devices that get
                                            push messages and the quiet hours of
                                            all of them (below; `always`: this
                                            device is left out). A device's address and
                                            keys never leave the daemon. Kept in
                                            one 0600 file (`kb-term-push/1`),
                                            not packed by backup [terminal]
POST   /api/term-push                       {name, endpoint, p256dh, auth,
                                            finished, zone?, always?}: register
                                            this browser's
                                            `PushSubscription`, 200 {id}. The
                                            same endpoint keeps its id, so this
                                            also changes `finished` (messages at
                                            the end of a turn too), `zone` (the
                                            IANA name of its time zone, on whose
                                            clock the quiet hours are read) and
                                            `always`; without these two it keeps
                                            what it had. A zone the daemon does
                                            not know is passed over; a device
                                            without one goes by the daemon's
                                            clock. The endpoint
                                            must be the https address of a push
                                            service: 400 `bad-push-device`; the
                                            21st is 409 `push-devices-full`
                                            [terminal]
PUT    /api/term-push/quiet                 {on, from, to, questions}: the quiet
                                            hours of every device. `from` and
                                            `to` are minutes after midnight, 0 to
                                            1425 in steps of 15, not the same;
                                            `from` later than `to` goes over
                                            midnight. In them a device gets no
                                            message, but questions where
                                            `questions` is true, and one message
                                            at their end. If-Match with the `rev`
                                            is required (428 without, 412
                                            `quiet-hours-stale` when it is old).
                                            200 {rev, on, from, to, questions} +
                                            ETag; the same again changes nothing.
                                            400 `bad-quiet-hours` [terminal]
DELETE /api/term-push/{id}                  forget a device: 204, 404
                                            `push-device-not-found` [terminal]
POST   /api/term-push/{id}/test             send it a test message now, also in
                                            the quiet hours:
                                            {outcome: accepted | gone | refused |
                                            unreachable, status?, quiet}; `quiet`:
                                            other messages to it wait. `gone` also
                                            forgets the device. An unknown schema
                                            is 500 `push-corrupt`, a failed read
                                            or write 500 `push-io`, on every
                                            route [terminal]
POST   /api/tell                            {memories: N}, with nothing else: N (1 to 3)
                                            memories wait for an answer. A number to
                                            every push device, no terminal and no
                                            text; once an hour, asked again the
                                            first answer; the same 200, 400 and 429.
                                            Or {term, text}: one line from an agent to
                                            the operator (`kb tell`), onto the live
                                            row of the terminal (`told` of
                                            `GET /api/sessions/live-status`) and to
                                            every push device. `auth_bearer`, not of
                                            the terminal tier. 200 {sent, waiting,
                                            until_unix?, missed}: the push service
                                            took it for `sent` devices; for `waiting`
                                            it is quiet, they hear at the end of that
                                            (`until_unix`, the first one) that there
                                            is something; `missed` could not be
                                            reached. All 0: no device gets messages.
                                            The same text of the same session within
                                            10 minutes is answered like the first
                                            time and not sent again. 400 `bad-tell`
                                            (not one line of 1 to 160 characters, or
                                            control or hidden characters); 404
                                            `tell-no-session` (no live session in
                                            that terminal, or the terminals are off);
                                            422 `tell-secret` (the scrub found
                                            something); 429 `tell-too-many` with
                                            `again_unix` and `Retry-After` (6 an hour
                                            for a session, 20 in all). No refusal
                                            repeats the text, nothing of it is kept
                                            on disk or logged
GET    /api/usage-by-session                whose tokens the last hours were:
                                            `?window=5h|7d` (required; anything
                                            else is 400) and `?provider=` (omp's
                                            id of a plan; absent: all of them) ->
                                            {window, from, as_of, provider,
                                            tokens:{input, output, cache_read,
                                            cache_write, total}, cost_usd,
                                            providers:[{provider, tokens}],
                                            projects:[{project, label, sessions,
                                            tokens, share_pct, cost_usd}] (as
                                            /api/sessions/projects groups them),
                                            projects_total, sessions:[{session_id,
                                            name, project, harness, models:[{model,
                                            provider, tokens}], tokens, share_pct,
                                            cost_usd, last_at}], sessions_total,
                                            not_covered:{no_figures:[{harness,
                                            sessions}], waiting, running,
                                            older_left_out, unread,
                                            workflow_agents_since,
                                            workflow_agents_waiting}}, most tokens
                                            first, at most 100 of each list, times
                                            in unix seconds. Cut by the time of the
                                            messages, in steps of ten minutes:
                                            `from` is the step the window starts
                                            in. Subagents, and the parts of a
                                            session captured in parts, count to
                                            their session (`session_id` is its
                                            root) once. What a session copied of an
                                            older one counts to the older one. `share_pct` is of
                                            `tokens.total`, the sum of the four
                                            kinds: a guide, for a plan weighs
                                            tokens its own way. `cost_usd` only
                                            where the agent reports a cost per
                                            answer (omp), else null. A `provider`
                                            of null: nobody named the plan.
                                            `no_figures` are sessions whose agent
                                            reports no usage or no time of it,
                                            `waiting` captures not counted yet,
                                            `running` sessions at work now, whose
                                            turn is counted when it ends.
                                            `workflow_agents_since` is set when
                                            agents of workflows are counted only
                                            from a time after `from` on (null
                                            otherwise), and
                                            `workflow_agents_waiting` how many of
                                            them are not counted to their end.
                                            Reads
                                            stored sums (`sessions.usage_json`,
                                            V0053) of at most 3000 captures per kb
                                            (`older_left_out` when there are more),
                                            never a transcript. `gate_read`,
                                            `no-store`, in no log. Shown, never
                                            scored [terminal].
                                            `?window=day&from=<unix>&until=<unix>`
                                            asks the same of one day (both
                                            required, at most 26 hours apart,
                                            refused with the other windows):
                                            the ten-minute steps from the one
                                            `from` falls in up to, not
                                            including, the one `until` falls
                                            in. `running` is 0 once the day is
                                            over, and `waiting` and
                                            `no_figures` name only sessions
                                            last at work before its end.
GET    /api/usage-limits                    how much of each plan signed in on
                                            the host is used, and when it resets:
                                            {checked_at, reason, plans:[{provider,
                                            account, windows:[{window, label,
                                            shared, used_pct, resets_at,
                                            fetched_at, source, status}]}]}, times
                                            in unix seconds. `provider` is omp's id;
                                            `account` is a short mask (`ab*`), null
                                            unless the provider has several; no
                                            address, organisation or error text.
                                            `window` is `5h`, `7d` or with a model
                                            family `7d:opus` (`shared` false);
                                            `used_pct` is 100 only when all is used;
                                            `status` `ok|exhausted`; `source`
                                            `omp|claude-code`. The runner asks omp at
                                            most once in 5 minutes; Claude Code's own
                                            two windows come with its status beats;
                                            the newer reading of a window wins and a
                                            window that has reset is left out.
                                            `reason` (null when omp was read) is
                                            `off|not-installed|timed-out|failed|
                                            unreadable|runner-too-old|
                                            runner-unreachable`: still a 200, with
                                            the plans that are known. `gate_read`,
                                            `no-store`, stored nowhere, not logged.
                                            Shown, never scored [terminal]
GET    /api/terms/commands                  the effective command catalogue
                                            (shipped defaults + the operator
                                            overlay): {rev, harnesses:{<h>:
                                            {groups:[{id, label, origin,
                                            items:[{..., origin}]}]}},
                                            overlay:{harnesses, hidden},
                                            hidden:{<h>:[id]}}, origin
                                            `default|overlay`; `overlay` and
                                            `hidden` are the stored overlay
                                            verbatim (`hidden` repeats
                                            `overlay.hidden`); ETag "<rev>",
                                            rev 0 on a fresh daemon [terminal]
PUT    /api/terms/commands                  replace the overlay {harnesses?,
                                            hidden?} (64 KiB cap, 413 above):
                                            If-Match REQUIRED (428 without,
                                            412 `commands-stale` + current
                                            `rev` when stale); invalid -> 400
                                            `bad-catalogue` + ordered
                                            `errors:[{code,path}]`; a merge
                                            over a cap -> 409
                                            `catalogue-too-large`; an
                                            identical overlay is a no-op (no
                                            bump, no event); emits
                                            `term.commands` `{rev}` [terminal]
DELETE /api/terms/commands                  reset to the defaults (an empty
                                            overlay at rev+1, ETags never
                                            repeat); If-Match honoured when
                                            sent; a no-op when already empty
                                            [terminal]

# guest — the operator's view of the guest tier (GAPI1). `[guest]` absent or off:
# EVERY route below is a bodiless 404 as the terminal tier's (no body, no
# content type naming the feature; an unknown `/api` path is a problem+json 404,
# so the two differ) and nothing is created on disk. Enabled but
# refused at boot: the overview says `state: "unmounted"` with the problems, the
# others answer a 409 problem. Pause NARROWS (plain `auth_bearer`); resume WIDENS
# and is gated in the handler by the guest gate: exact Origin (absent fails
# closed), `X-Kb-Intent: guest`, token callers refused unless
# `[guest] refuse_token_callers = false`; no loopback bypass, and `[terminal]`
# plays no part. Refusals are 403 problem+json (`guest-origin-refused`,
# `guest-intent-required`, `guest-token-refused`). A pause needs none of that
# for a caller with no `Origin` (the CLI, an agent); a request that carries an
# `Origin` is accepted only when it is the app's own (the configured parent
# origin or the request's own Host): an artifact page's origin and any foreign
# site get a 403 (`origin-refused`, from the check every state-changing request
# passes first), so a browser request must come from the app itself to pause.
GET    /api/guest                           the board's one read: `{state: "mounted", problems, hostname,
                                            ceiling, blocked[{kb, why}], drops{enabled, why_not},
                                            store{ok, why}, paused_all, ledger_unreadable,
                                            pending_drops, head_seq{acts, access}, log_floor_at,
                                            preauth{failures, throttled, dead_presentations, since},
                                            edge_warning, budget_built, grants[]}`. A grant: `id, label,
                                            created, expires, state` (live|expired|revoked|not-yet),
                                            `paused{at, by, via, why}` (its own mark),
                                            `effective_paused`, `drop`, `kbs{granted, effective,
                                            blocked}`, `last_call_at`, `stats24h{calls, reads,
                                            searches, lists, refusals, throttled, bytes_out,
                                            distinct_docs}`, `budget{bytes{cap, used}, docs{cap,
                                            used}}`, `networks[{net, first_at, last_at}]`,
                                            `pending_drops`. No guest-authored text anywhere in it.
                                            An unreadable token store is `store.ok = false` with no
                                            grants, never an error (`store.ok` is whether THIS answer's
                                            snapshot was readable). "Last call" is `last_call_at`: the
                                            later of the 24 h aggregate and the persisted last-use time,
                                            so it survives a restart; `networks` is only the 24 h before
                                            the last start. Nothing says "online".
                                            `sessions{enabled, projects[]}` says whether, and in which
                                            projects, a key may follow sessions in progress; a grant's
                                            `sessions` says whether this one may.
GET    /api/guest/log[?kind=access|acts&grant=&verb=&kb=&doc=&status=&cursor=&limit=]
                                            newest first; `limit` 1..200 (default 50); `cursor` = a seq
                                            (exclusive), `next_cursor` is null at the end; `head_seq`
                                            rides every page, `log_floor_at` the access log's. `status`
                                            is a class digit (2-5, access only). A bad value or an
                                            unknown parameter is a 400. An unreadable log is a 503 that
                                            carries the stored reason, never an empty page. Access rows
                                            carry no `q` (the guest's query) unless the request passes
                                            the guest gate's READ rule (`X-Kb-Intent: guest`, exact
                                            Origin when present, same-origin `Sec-Fetch-Site`, non-token
                                            caller); `q_len` is there either way (`text_included`
                                            says which). Acts rows hold no guest text. For `kind=acts`,
                                            `verb` is the act KIND (`paused`, `resumed`, ...; any other
                                            word is a 400) and `doc` the drop id.
POST   /api/guest/pause                     `{grant?: "<8 hex>"|null, reason?}` null or absent is every
                                            grant. Appends `paused` with `why: "manual"`; the
                                            caller's `reason` (one line, up to 200) is stored as the
                                            act's `reason`, never as `why`. `via` is `spa` only when the
                                            request passes the full mutation verdict (Origin, intent,
                                            caller class), else `api`. Already paused: 200,
                                            `changed: false`, nothing written. Unknown grant id: 404.
                                            Unreadable ledger: 503 with the stored reason; unreadable
                                            token store: 503 for a specific id (only "everything" is
                                            accepted). A pause is never a 409.
POST   /api/guest/resume                    same body, GATED. `null` lifts the global pause only: a
                                            grant paused on its own stays paused. Appends `resumed`
                                            (`via: spa`) and rebuilds that grant's budget, so one fresh
                                            budget follows (only a resume that names a grant;
                                            a resume of everything restarts no budget). Not paused:
                                            200, `changed: false`. Unreadable ledger or token store:
                                            503. The ledger kept changing: 409 `guest-conflict`.
                                            Each append emits one `guest.updated`; a GET emits nothing.

# guest drops (GAPI2) — the operator decides on what a guest filed. A drop is a
# Markdown file nothing reads; PROMOTE is the one door through which its text
# becomes corpus text. Same `[guest]`-off / unmounted answers as above.
# `reject` NARROWS (plain `auth_bearer`); `restore` and `promote` WIDEN and are
# gated in the handler exactly like `resume`. Every mutation that carries an
# `Origin` is accepted only when it is the app's own, `reject` included (an
# artifact page can send a no-cors POST); one with no `Origin` (the CLI, an
# agent) is admitted to `reject`. GUEST-AUTHORED TEXT (`title`, `note`, `tags`,
# `body`) is in an answer only when the request passes the gate's READ rule
# (`X-Kb-Intent: guest`, exact Origin when present, same-origin
# `Sec-Fetch-Site`, non-token caller); on any other read the keys are ABSENT
# (ids, states, sizes, hashes and the operator's own words are always there).
# A mutation runs to its end whether or not its client waits, under the drops
# lock, and answers 503 when the daemon is shutting down. Problem codes
# (`type`): `guest-drop-not-found` 404, `guest-drop-state` 409 (the body names
# the current state), `guest-drop-body-gone` 410, `drop-body-changed` 412,
# `drop-body-refused` / `drop-title-changed` 409, `guest-promote-target` 400,
# `guest-promote-partial` 409, `guest-conflict` 409, `guest-unavailable` 503.
GET    /api/guest/drops[?state=pending|promoted|rejected|withdrawn&grant=&cursor=&limit=]
                                            newest first; `limit` 1..100 (default 50); `next_cursor` is
                                            null at the end. `{drops[], next_cursor, head_seq,
                                            text_included}`. A drop: `id, grant, grant_label, state,
                                            created, bytes, sha256, decided{at, by, via, reason?},
                                            promoted{kb, rel, id}, rejected_via_api, grant_state`
                                            (`live|expired|revoked|not-yet|unknown`: a pending drop of
                                            a dead grant is FLAGGED, never auto-rejected) and, gated
                                            only, `title, note, tags`. An unreadable ledger or drop
                                            store is a 503 with a fixed sentence (the error goes to the
                                            daemon log, never into the answer: it can name a path).
GET    /api/guest/drops/{id}                the same record plus `promote_targets[{kb, capture_dir,
                                            readable_by}]` (every corpus that maps `md` to the Markdown
                                            pipeline, except a memory-scope corpus, a `memory*` or
                                            `sessions*` corpus, one whose default search category is a
                                            memory category and the terminal files corpus;
                                            `readable_by` lists `reader` / `guest` for a kb inside
                                            that boundary's ceiling: promoting there republishes the
                                            text to those links) and, gated only, `body`: the stored
                                            Markdown, verbatim. A promoted drop has no `body` (deleted
                                            at promote) and `promoted` says where it went. A PENDING
                                            drop whose promote wrote its file and did not record its
                                            act carries `unfinished_promote{kb, rel}`. Unknown or
                                            malformed id: 404 problem.
POST   /api/guest/drops/{id}/reject         `{reason?}` (one line, up to 200: it is shown TO THE GUEST).
                                            Pending only, else 409 naming the state; 409
                                            `guest-promote-partial` (naming kb and path) while an
                                            unfinished promote's file `guest-drop-<id>.md` is in the
                                            capture directory of ANY configured kb: finish the promote
                                            or delete that file, then reject. Appends
                                            `drop-rejected`; `via` is `spa` only when the request passes
                                            the full mutation verdict, else `api` and the drop is
                                            flagged `rejected_via_api` (a gated Restore undoes it). The
                                            body stays (the daemon purges it 30 days after the
                                            decision). Emits one `guest.updated`.
POST   /api/guest/drops/{id}/restore        GATED. Rejected only (409 otherwise); 410 when the body was
                                            purged. Appends `drop-restored`: the drop is pending again.
POST   /api/guest/drops/{id}/promote        GATED. `{kb, sha256, tags?}`. Under the drops lock: the drop
                                            is pending and `kb` one of its `promote_targets` (400
                                            otherwise); `sha256` equals the record's AND the stored body
                                            hashes to it (412 `drop-body-changed`: look again); the body
                                            is re-judged by the CURRENT drop rules (409
                                            `drop-body-refused`, e.g. a link with no scheme stored
                                            before that rule). The file is `compose_promoted`'s output
                                            (a front matter the daemon wrote holding only `title:`, then
                                            the body verbatim) written by `capture` into the kb's
                                            capture directory as `guest-drop-<id>.md`
                                            (category `capture`, tags `guest-drop`, a provenance tag
                                            from `<label>-<grant id>-guest`, then the operator's own).
                                            Then the act `drop-promoted {kb, rel, id}` and the deletion
                                            of the drop's body (its record stays). 200 `{kb, rel, id}`.
                                            A second promote into the same kb is 200 with the recorded
                                            target and writes nothing; into another kb 409. A promote
                                            that stopped after writing the file leaves it (never
                                            deleted here); retrying the same promote completes it, and
                                            a promote into another kb, a reject and the guest's own
                                            withdraw (`unavailable`: a guest is told nothing of the
                                            corpus) are refused until then. When the ledger's head
                                            keeps moving the act is appended unconditionally once the
                                            drop is re-read as still pending. The drops lock is
                                            released before the indexer is told of the file.

# admin
GET    /api/kb/{kb}/quarantine              parser-quarantined artifacts
POST   /api/kb/{kb}/quarantine/restore      body {path}, the path of an open error
                                            row exactly as listed (404 for any
                                            other path): clear its open errors,
                                            remove its sidecar and ask the indexer
                                            to retry it. Returns {path,
                                            errors_cleared, sidecar_removed};
                                            emits `quarantine.restored`.
POST   /api/kb/{kb}/quarantine/restore-all  the same for every quarantined path of
                                            the kb. Returns {kb, restored[]}.
POST   /api/kb/{kb}/compact                 force a lance compaction (202 + run)
POST   /api/kb/{kb}/history/purge           wipe the history table and every
                                            reading place and mark
DELETE /api/kb/{kb}                         drop a kb's transient data (lance +
                                            sqlite history/reading places/
                                            errors/edges; keeps
                                            shares + .review user state)
POST   /api/shutdown                        graceful daemon shutdown (loopback)

GET  /                                      SPA shell
GET  /a/{kb}/{id}                           SPA permalink (no-cache)
GET  /assets/*                              hashed SPA assets (immutable cache;
                                            brotli or gzip when the request's
                                            Accept-Encoding allows it)

GET  /                                      with Host=<id>.artifacts.localhost
                                            (or the v2-qualified
                                            <kb_enc>--<id>.artifacts.localhost,
                                            disambiguating a same-id artifact
                                            across kbs — invariant #7) sandbox-
                                            isolated artifact serve
GET  /  (with ?cm=on)                       same, plus injected window.__KB_COMMENTS
                                            + /_kb/annotate.js (v0.2 annotator)
GET  /  (with ?at=<unix>)                   OL TIME2, the reader's time
                                            machine: the artifact's ENTRY
                                            body as it stood at that instant,
                                            nearest-prior through the same
                                            `memento_for` as `versions?at=`,
                                            fetched with `VersionCtx::raw_at`
                                            and pushed through TODAY'S
                                            outbound pipeline (kb-prompt strip
                                            on non-loopback, probe/runtime
                                            injection). Response headers:
                                            `Memento-Datetime` (the resolved
                                            version's OWN time),
                                            `X-Kb-As-Of-Relation: exact |
                                            nearest-prior`, `Cache-Control:
                                            private, no-store`. A working-tree
                                            hit (`t >= mtime`) serves today's
                                            file unchanged. 404 problem+json
                                            when nothing is that old (the
                                            note names the oldest version), the
                                            kb has `versions = "off"`, or the
                                            artifact is a session transcript;
                                            400 on a malformed `at`. Never
                                            appends the annotator (`cm=on` is
                                            ignored: anchors belong to the
                                            original DOM) and writes no
                                            history row or reading progress.
                                            Sub-pages and sibling assets are
                                            today's (relative links resolve to
                                            today's siblings).
GET  /_kb/annotate.js                       served on artifact subdomains
                                            from web/dist/annotate.js
GET  /_kb/probe.js                          served on artifact subdomains
                                            (v0.0.1 probe; iframe smoke uses it)
GET  /_kb/runtime.js                        scroll capture/resume runtime
                                            injected into iframed artifacts
                                            (v0.6+ H3; drives history scroll)
GET  /_kb/reading.css                       reading-mode stylesheet, served on
                                            artifact subdomains only; the
                                            runtime fetches it when the parent
                                            posts kb:read (content-hash ETag,
                                            304 on If-None-Match, 1h max-age;
                                            ends with the house @font-face set)
GET  /_kb/fonts/<name>.woff2                the house fonts (Source Serif 4,
                                            JetBrains Mono) from the SPA
                                            bundle's fonts/ directory, artifact
                                            subdomains only; immutable, 1y
```

The Origin allowlist checks every POST, PUT, PATCH and DELETE that carries an `Origin`. It accepts the configured `parent_origin` (default `http://localhost:4000`), an `Origin` equal to the request's own `Host:` (same-origin SPA → daemon), and any `localhost`/`127.0.0.1` port when `KB_DEV_ORIGIN_ANY=1`. An artifact page's origin (any host under `[server] artifact_host_suffix`, default `*.artifacts.localhost`) is always refused, and so is every other origin: `403` `urn:kb:errors:origin-refused`. Errors are RFC 7807 `application/problem+json`.

## One search, three questions

`POST /api/sessions/find`, `POST /api/slates-search` and `POST /api/lookup`,
together with `GET /api/search`, are what the page Search and `kb search` ask.
They are reads. The words travel in the body because a proxy writes whole
addresses to its log, and kb writes them nowhere either: no log line, no event,
no list of recent questions. `POST /api/search/words` is asked after them and
keeps the same rules. They have the posture of the other search routes
(a bearer token, or loopback); the reader Host and the guest Host serve none of
them.

- `text` is one line of 1 to 500 characters (2048 for `lookup`); line breaks
  become spaces. A body over 8 KiB is 413.
- `since_unix` is included, `until_unix` is not. For a conversation they are
  about the time of a message, on a board about the time of a post.
- `project` is a name as it is SHOWN: the id or the label of a project
  (`kb_core::sessions::ProjectRule::asked`). When several projects have it, all of
  them are searched and `projects` names them (`project`, `label`): the `project` of
  one asks for that one alone, unless it is itself the name they share. `projects` is
  empty when no project has the name, and absent when none was asked for. On
  `GET /api/search` a corpus of documents is of a project when it is declared so
  (`[projects.X] kb`), is called like it, has it in `project_slugs`, or lies in its
  folder; a memory when it is in the corpus of that project or linked to it, or when
  a newer one that is has replaced it. A memory for every project is of none in
  particular. What cannot be told is left out.
- `tool` is a harness (`claude`, `codex`, `opencode`, `grok`, `omp`), `limit` is
  1 to 50, `board` is the name of one board.
- A field that the daemon does not know is 400, never ignored: a filter that is
  not applied must not look as if it were. A refusal does not repeat the text.
- 501 `urn:kb:errors:not-here-yet`: this version has the address, but not the
  search behind it. A client names that kind as not searched.

Accents and capitals make no difference in conversations and boards, and a word
is found by its beginning; a word of one or two characters only as a whole word
(`kb_core::find_words`). What counts as a link, id or name, and how a reference
is printed, is in `kb_core::found_ref`. `tests/fixtures/search-asks.json` holds
the page and the command to the same requests.

### Which word finds nothing

`POST /api/search/words` is asked when a search found nothing or almost nothing
(the page and the command: two hits with the words, or fewer). Body `{"text",
"kinds", "kb"}`: `kinds` are those that were searched (`documents`,
`conversations`, `memories`, `boards`; absent, all four; `corpora` stands for
`GET /api/search?scope=all` without `holds`), or `kb` is the one corpus that was
searched. Both is 400, an unknown corpus 404. It answers
`kb-search-words/1`:

- `missing`: the words that find nothing even alone, in lower case. Words that
  nearly every text has, words of one or two characters and filters
  (`tag:rust`) are not looked at, and of a longer question the first eight words
  are.
- `near`: `null`, or `{"text", "changed": [{"asked", "there"}]}`, the question
  with the nearest words that are really there. **It was not searched**: the page
  has a button for it, the command prints a command. There is none when one of
  the missing words has nothing near, or when more than two are missing.
- `each_found`: every word is there, each by itself, so they are only not
  together.
- a conversation or a post that was found has every word, also as the beginning of
  a longer one, which the index does not know. The page and the command then do not
  ask.
- `partial`: a corpus or a board did not answer. Then `missing` is empty, because
  nobody knows.

Near is: other accents, one letter more, less or other, two letters swapped, one
word typed as two or two as one; two of these for a word of eight letters or more,
only a swap for one of four, only an accent for one of three. A word with a digit
is never changed. There is no model in it and no list of words beside the index:
the daemon asks the word index for a few rows with a near word (six at most for each
question), and reads the word as it is written there, in the first 64 KiB of the
title, the text and, of a conversation, the indexed part. Of a row that the index
does not have yet a near word can be missed. The project, the time and the tool of a
search are not part of the question: a word is there when anything of these kinds
has it.

A word is offered only from what the same search looks in, so never from a forgotten
memory, a comment or a private note. A word that stands only in what the secrets
scrub takes out is not offered. The whole answer takes 2.5 s at most.

### Past conversations

`POST /api/sessions/find` answers `kb-sessions-find/1`: `{"schema", "sessions",
"unread", "runs", "about", "more", "partial", "degraded", "projects"?}`. `POST /api/terms/search/past`
shows the same search in the page Terminals, behind the gate of that tier.

`sessions` hold the words, best first, `limit` of them at most (12 when nothing is
asked). Each conversation is there once: by its newest capture, a chain of parts as
one, a helper under the conversation it worked for (`helper_of` names that one when
it was never captured). A part that comes after a missing one is on no other page, so
it is there under its own id. `how` says how it matches, and that is the first order:

1. `name`: a person gave it a name with the text, or with all its words, in it. It
   has `lines` only where a message has them too. An automatic name is not looked at.
2. `phrase`: the text as it was asked, in one message. The signs `*` and `` ` `` that
   Markdown writes around words do not count, unless they were asked for.
3. `message`: all its words, in one message.
4. `conversation`: all its words, but not in one message.

Then whose words they are, `who`: `you` (typed in the main conversation), `agent`,
`brief` (what a run was asked, see below), `helper` (what a helper was asked and what it said, never `you`), `kb` (a prompt that
kb handed over: a dispatch, the brief of a conversation it goes on from), `tool` (what
a tool was told and answered). Then the newest first. The lines of a conversation, at
most three, stand in the same order; each is cut to 240 characters around the words and
has `at_unix`, its `turn`, and for a helper its name (`helper`) and where the turn is:
`helper_session`, or `helper_agent` in the capture of the conversation (`?agent=`).
`part` is the session id of the part that has the turn, when that is a later part of a
chain. So a line opens at `/sessions/{part, helper_session or session_id}#<turn>`, and one
with `helper_agent` at `/sessions/{part or session_id}?agent=<helper_agent>#<turn>`: there
`part` is the helper that started this one, whose capture has its text. `left_behind` is
`true` on a line from a message that the conversation went back from, and absent on every
other. It changes nothing in the order.

**Runs that worked by themselves.** A run of `claude -p`, `codex exec` or `omp -p` had
one request and nobody could go on talking to it; most of them are started by an agent.
They are in `runs`, in the same order, and in no other list, so they take no place of the
other conversations. `runs` holds all that were found, also those not read in time
(without `lines`), so its length is the number a client says and opens. Each has `run`:
`recorded`, and its request is `brief`, never `you`. `started_by` is the session whose
agent started it, when its capture says so. Up to 24 conversations with one request are
read, beside the 24 best others. An older capture of omp does not say how it was started,
and an SDK can say nothing: such a conversation has `run: "guess"` when it has one request
that begins with "You are a", "You are an" or "You are the", has 600 characters or more
and five written lines or more. A guess stays in `sessions`, after all others there, and
its request stays `you`. The rule knows English only
(`kb_core::sessions::looks_like_a_brief`). A run never stands among the `ways` of a conversation
in `sessions`; what both have is told by the conversation.

The ways of one conversation (another way from an earlier message, a step back) are one
entry, in the place of the best of them. The others that hold the words in a part of
their own are its `ways`, each in the same shape with its own lines; what several of
them share is told once, by the oldest one that has it. Then `origin`, there and in
`ways`, is the session each came from (absent for the first). A way without `lines` was
not read in time. `limit` counts conversations. An entry of `about` has `ways` too, with
`session_id`, `display_name`, `summary?` and `origin?`, as `recollect` has them.

`about` are conversations about the same thing, none of them in the other lists, as
`GET /api/sessions/recollect` ranks them, the runs (`run`) last. It has 3 s; when it or its model is late or
fails, the words are answered all the same.

Nothing is silently missing. `unread`: conversations that may hold the words and were
not read in time, without `lines`. `more`: others may match and were not looked at.
`partial`: something was not searched or not read; `degraded` names each corpus with
its lane (`words`, `said`, `recollect`, or `recollect.vector`: words only, no model). 500 only
when neither list was answered.

The keyword index names the conversations (3.5 s), and the 24 best are then read, for
2 s in all. The index has 32 KiB of a long transcript, so a conversation can be missed
that has the words only in its middle. With `[sessions] everything_said` a second index
has all that was said, with its lines: these come from there, whatever the length of the
conversation, and none of them is missing because of the time. Captures are then read only
for what tools were told and answered: as above when nobody said the words together in one
message, for 0.3 s and none of more than 2 MB when somebody did, and not at all when `limit` conversations have the
phrase. What was not read then is not in `unread`; `more` says that there may be others.
While that index does not have every conversation as it is now, `degraded` has its lane
`said`, and captures are read as without it. The keyword index has no word of what was
left behind when a conversation went back, only that there is some: up to 24 more conversations, the newest
that went back, are read after the best ones. When the time is up before one of these was
read, `more` says so and it is not in `unread`. The lines are read after the secrets scrub: a
secret is in no line and is not found. What a program or kb adds to a prompt that
somebody typed, such as recalled memories, is not searched. A conversation found here
never enters the ranked search of documents nor recall. The words are in no log, event
or list of queries, and not in the file that keeps the vectors of other questions.

### What a search on boards answers

`POST /api/slates-search` reads the ledgers and archives when it is asked; there
is no index of posts. It moves no read marker and emits no event.

- `posts` have every word: in the line, the body, `failed`, `abandoned`, the
  subject or the topic. Those with all words in the line come first, then the
  newest. `some` is filled only when `posts` is empty: posts with some of the
  words, a rare word counting more than a common one. A post that has only common
  words, and less than half the weight of the best one, is left out and not
  counted in `more`. At most `limit` (20) rows; `more` says that a higher limit
  gives others.
- An edited post is one row, its newest version; `older` is the number of the
  older version when only that one has the words. The filters go by the newest
  version. A post carried over by a rotation is one row.
- `state`: `open`, `answered`, `closed`, `replaced` (an older `now` of its
  topic), `lapsed` (a take whose session went silent) or `dropped`; `ended` is
  the post that did it. Answers, `done` and `drop` posts are rows too, with
  `about`. `archived`: only an archive has it.
- `open_at` is the number at which the board can be opened. It is absent when no
  board draws the post; `body`, `failed` and `abandoned` are in the row so that
  it can be shown in place.
- `extract` `{part, text}` is where the words are when they are not all in
  `line`; `words` are the found words as they are written there, for marking.
- Secrets are redacted BEFORE the words are compared, so a search cannot confirm
  one. A row carries no folder and no refs.
- `boards` counts the boards searched. `unreadable` names a board, or with
  `archive` one archive of a board that was otherwise searched; `late` names
  those not reached within 4 seconds. A `board` that does not exist is
  `boards: 0`, not an error.

### What a pasted text is

`POST /api/lookup` with `{"text": "notes#968"}` answers with the things the text
can be:

```json
{"asked": "post",
 "hits": [{"kind": "post", "ref": "slate:notes#968", "id": "968",
           "title": "the port is taken", "board": "notes", "tool": "omp",
           "at_unix": 1780272000}],
 "more": false, "not_asked": [], "degraded": []}
```

- `asked` is what the text was read as: `document`, `file`, `conversation`,
  `conversation_start`, `terminal` or `post`. Plain words are no reference: then
  it is absent and nothing was looked up.
- `kind` of a hit is `terminal`, `conversation`, `document`, `memory` or `post`,
  `ref` is the reference as kb prints it, to paste again. A hit also has, where
  they are known, `kb` or `board`, `place` (the section or message the text
  named; nobody looked whether it is there), `project`, `tool`, `at_unix` and
  `parent` (the session that started this one as a helper). `set_aside: true` is a
  memory the owner called wrong: it is opened like any other. A post that a person
  wrote has no `tool`. Secrets are taken out of the titles.
- **Document**: by id, by its page address, by its path in a corpus, or by its
  whole file name, also without the ending. Without a corpus every corpus is
  asked, so one name in two of them gives both. A path is also found when the
  corpus is mounted somewhere else, if at least the folder and the file name
  agree; the file name alone will do when it has three parts or more
  (`2026-08-search-review.md`). Part of a name is a question for the search. At most
  5 hits. A document that moved is found under its old id and path. The capture
  file of a session leads to the session.
- **Conversation**: by its id, or by the beginning of it (8 signs or more). A
  beginning gives at most 3, the sessions a person started before their helpers,
  the last active first; `more` says that more signs are needed. A session that
  was not captured yet is not found.
- **Terminal**: while it is open the terminal comes first, then what ran in it;
  afterwards only the conversations. At most 3 hits. Only the terminal tier may
  ask the runner, so this part needs its gate: `[terminal]` on, the header
  `X-Kb-Intent: terminal`, and no token caller. Any other caller gets the
  conversations and `not_asked: ["terminals"]`.
- **Post**: by board and number, also a closed, dropped or archived one. Nothing
  is marked as seen.
- `degraded` names the parts that failed or did not answer within 5 seconds
  (`kb` is the corpus, the board, or `terminals`). Without them an empty list is
  no "there is none".

The address in a link is never called, and its host is not looked at.

## Guest surface (`/g/v1`)

The guest Host (`[guest] hostname`) is a third trust boundary beside the
operator tier and `[reader]`. It answers four read calls, three drop calls for
a grant that may drop, and two session calls for a grant that may follow
sessions, for an agent holding a `kbg_` token and nothing else;
they are NOT `.route(`s: one outermost layer (`guest_boundary`) diverts the
whole Host before routing, so no operator route can be reached on it. Every call
carries `Authorization: Bearer kbg_...`.

```
GET /g/v1/                       identity: the grant, its corpora, limits, what is left, the calls
GET /g/v1/search?kb=&q=&limit=   keyword search; hits carry id, title, rel, snippet
GET /g/v1/docs?kb=&page=         list, 50 per page (page is 1-based)
GET /g/v1/docs/{kb}/{id}         read: text/plain window of the document
      ?offset=&limit=            byte window (limit capped at [guest] max_read_bytes)
      ?sec=<heading id>          the window of one section (not with offset); the
                                 id comes from ?outline=1: a document's own
                                 id="intro" is served as `r-intro`, and a heading
                                 with no id is given `kb-h-<slug of its text>`
                                 (`-2`, `-3` for a repeat), Markdown included
      ?outline=1                 headings with their byte offsets; answers within
                                 max_read_bytes and carries `omitted: N` when it
                                 had to leave headings out (absent otherwise)
      ?format=json               the same window as JSON
      ?rev=<X-Kb-Rev>            a stale rev is 409 doc-changed
GET /g/v1/sessions               sessions in progress (only with the sessions grant)
GET /g/v1/sessions/{id}          one session's conversation: text/plain, newest part
      ?limit=                    bytes, 1024 to [guest] max_read_bytes, default 16384
      ?before=<cursor>           the part just older than a cursor
      ?after=<cursor>            what is newer than a cursor
```

`kb` may be left out of search and list only when the grant holds exactly one
corpus; otherwise it is required.

`limit` on search defaults to 10 (maximum 20). A read with no `limit` returns
16384 bytes, never more than `[guest] max_read_bytes`. For how to let an
outside agent in, see [guest-agents.md](guest-agents.md).

Search answers only from text the caller may read: a document is a hit only
when EVERY term of the query appears in its title or body as an exact word
(the index's own analysis: case and plurals fold, nothing else; no typo
tolerance, and a term that exists only in a document's kb-prompt matches
nothing) after the corpus's outbound redaction rules were applied, so a term
inside a redacted span does not match. Use two to four specific terms. The
access row stores `q_len` always and the query text `q` only when the query
touched nothing withheld: a query the corpus rules would rewrite, or one
that matched a candidate only through redacted text, leaves its length and
no text. The snippet is the document's excerpt after redaction, cut short of
the stored excerpt's end.

A read answers headers `X-Kb-Doc` (`kb/id`), `X-Kb-Rev`, `X-Kb-Bytes`
(`start-end/total`, end exclusive) and `X-Kb-Next-Offset` while there is more;
the body is only the window.

Before a token validates there are exactly two answers: the uniform empty
404 outside `/g/v1`, and under it one empty `401` (`WWW-Authenticate:
Bearer`) for every credential failure, any method and any sub-path. Only a
well-shaped token that matches nothing live spends the per-network failure
budget and then gets `429` with `Retry-After`. After a token validates,
every refusal is `application/problem+json` (`paused`, `not-in-grant`,
`not-found`, `too-large`, `doc-changed`, `unknown-verb`, `bad-request`,
`rate-limited`, `unavailable`). An answer leaves only after its access row is
written, with exactly two exceptions: `rate-limited` (a throttled client must
not be able to flood the log) and `unavailable` when the log itself is down
(no row can be written). If the row cannot be written the answer is
`unavailable` and carries no document byte. A call that names no verb of this
surface is still a call and leaves a row (verb `unknown`). A grant's calls are
served one at a time, so crossing `bytes_per_day` or `docs_per_day` pauses the
grant once (one `paused` act) with at most one answer past the cap; a
`resumed` act restarts the budget. A refused read (`too-large`, `doc-changed`,
`bad-request`) delivered no document and does not count toward
`docs_per_day`. A revoked token stops at once, also for calls already queued
behind the grant's lock, or that time out waiting for it: they answer the
one `401` with no row.

Event `guest.updated {seq, kind, grant?, drop?}` fires once per acts-ledger
append (never for a read) on `/api/events`.

### Sessions in progress (`/g/v1/sessions`)

Only for a key issued with `--sessions` while `[guest] session_roots` is not
empty. Otherwise both calls are `unknown-verb` and the identity call says
nothing of them.

`GET /g/v1/sessions` answers `{as_of, sessions[], terminals[],
terminals_known, note}`. A session: `id, project, harness, state` (`working`,
`stalled`, `waiting`, `cold`), `since_secs, name, branch?, model?,
in_terminal, last_line?, waiting_for? {kind, tool?, summary?, question?,
options?}, background? {agent, shell, other}`. `waiting_for.kind` is
`permission`, `question`, `plan`, or `unspecified` when the harness only said
that it waits. Those waiting for the operator come first; at most 100.
`project` is the last component of the configured directory, never a path.
`terminals` are kb terminals under a listed directory that no live session
holds (`project, harness, started, ended`), without their ids;
`terminals_known: false` means terminals are off or the runner did not answer.

`GET /g/v1/sessions/{id}` answers `text/plain`: a header (state, name, what it
is waiting for, `source:` says what the text is made of, then `older:` and
`newer:`), then one block per message, command or question, each headed by
who, when (UTC) and its cursor (`t-` plus 12 hex characters, a dot, a number).
Without a cursor it is the newest part that fits. A long message, input or
output is cut and says by how much. A cursor that is gone answers the newest
part and says so. The headers `X-Kb-First` and `X-Kb-Last` carry the two
cursors: poll with `?after=` the last one. It stops before a call that has no
result yet, so the next poll shows that call again with its result; with
nothing new the answer says `nothing new` and gives the same cursor back.

A session is readable only while the live registry holds it as in progress AND
its working directory is one of `session_roots` or below it, AND so is the
directory most of its captured transcript was written in; decided again on
every call. A session that ended, one elsewhere, an unknown id and a malformed
one are the same `not-found`. Every answer passes the secrets, home-path and
entropy scrub. Private reasoning, memory notes given to the session, calls to
kb's own tools, and the results of commands that asked kb or were too long to
check are left out. The interpreter, the capture and the terminal tail
are the ones the operator's own pages use (`/api/sessions/{id}/view`,
`/api/terms/{id}/conversation/tail`); nothing is stored. A session read counts
as a read of one document in the daily allowances; its access row holds the
session id and the project name, never a word of the text.

### Drops (`/g/v1/drops`)

A drop is a Markdown document a guest files for the operator's review. It is
INERT: a file pair under the daemon's state directory that no search, recall,
context, slate, dispatch or index path reads, and it is not in the knowledge
base until the operator promotes it. A grant may drop when its record carries
`drop` AND `[guest] drops = true`; otherwise the three calls answer
`drop-disabled` (403), and identity and `unknown-verb` list four verbs instead
of seven.

```
POST   /g/v1/drops?title=&tags=&note=   file a drop: Content-Type: text/markdown, the raw body
GET    /g/v1/drops                      your own drops, newest first (ETag / If-None-Match)
DELETE /g/v1/drops/{id}                 withdraw one of your own PENDING drops
```

The submit is refused in this order: `drop-disabled`; a `Content-Type` that is
not `text/markdown` (`bad-request`); a declared `Content-Length` over
`[guest] max_drop_bytes` (`drop-too-large`, answered without reading the body);
a body that grows past it while it is read (`drop-too-large`) or does not
arrive within 20 s IN TOTAL, not per chunk (`bad-request`); then the drop rules (`drop-bad-chars`,
`drop-front-matter`, `drop-html`, `drop-no-title`, 422); then `drop-quota`
(429) when the grant already has `max_pending_drops` pending drops or filed
`drops_per_day` in the last 24 h. The body is read by the submit only, after
every other gate; a grant that is paused (or over a budget) is answered
`paused` before a body byte is read, and a pause or a revocation that lands
while the body is arriving is honoured (`paused`, or the one `401` with no
row). A drop's links must be a full `http://` or `https://` address, a
`mailto:` one, or a `#fragment` of the page: a link or autolink with no scheme
(`/path`, `//host/path`, `other.md`, an empty destination) or with `http:` or
`https:` and no `//host` after it (`https:/path`, `https:path`, `https:?q=1`)
is `drop-html`. A body shorter than its declared `Content-Length` (a
connection that closed early) is `bad-request`, never a drop. `201` carries `{id, state: "pending", sha256, bytes,
duplicate: false, quota: {pending_left, today_left}, message}`; the same body
filed twice while the first is still pending answers `200` with the existing
id and `duplicate: true` and writes nothing. A withdrawn drop's body can be
filed again as a new drop.

`GET /g/v1/drops` returns only the caller's drops: `{id, title, state,
created, decided_at?, reason?, promoted?}`, `state` one of `pending`,
`promoted`, `rejected`, `withdrawn`. `reason` is the operator's one line on a
rejection; `promoted {kb, id}` appears only when that corpus is in the caller's
own grant; who decided is never shown. An `If-None-Match` equal to the `ETag`
answers `304` with an empty body. A read also deletes the body (never the
record) of the caller's rejected or withdrawn drops decided more than 30 days
ago. The daemon does this whether or not the guest ever returns, even once its
token has expired or been revoked: a sweep at boot and then hourly deletes the
body (never the record) of every rejected or withdrawn drop decided more than
30 days ago, and removes what can never become a drop once it is more than an
hour old: temp files, a body with no record and a record that does not parse
(an interrupted write leaves such files). The body of a PROMOTED drop that is
still on disk (the promote's own delete failed) goes at the next sweep; a
pending drop is never touched, no record ever is, and neither is a complete drop (a record that parses) the ledger says
nothing about: the sweep keeps it and reports it in one warning. A call
admitted by a daemon that is shutting down or restarting does not act: it
answers `unavailable`.

`DELETE` of a malformed id (one that is not `d-` and eight hex characters),
an unknown id, another grant's drop and a drop that is no longer pending are
one and the same `404 not-found`; the withdrawn body is kept. An EMPTY id
(`DELETE /g/v1/drops/`) or one with a `/` in it names no verb of this surface
and answers `404 unknown-verb`. Every drop call leaves one access row (a `304`
too): the list is verb `drops` and never counts as presence, the submit is
`drop` and the withdraw `withdraw`, both calls and refusals and never reads.
An access row carries the drop id and the byte count; an act carries the drop
id, the sha256 and the byte count; neither carries the title, note, tags or
body.

A call runs to its end when its client hangs up: its work, its access row and
the grant's lock are held until the row is stored. A grant's call waits at most
30 s for the grant's lock and answers `unavailable` (with its row) past it. A
call that waited is decided again from the grant's record as it is after the
wait: a record rewritten meanwhile (the drop right removed, a corpus removed)
applies to it. A submit and a withdraw each write one acts row and fire one
`guest.updated`; the list fires none.

## Instrumentation events

Two event kinds on `/api/events` carry the daemon's own telemetry rather than
corpus state. The reader's Settings → Traffic page, its degraded chip, and
`kb metrics` are all consumers.

- **`metrics.tick`** — emitted at 1 Hz from a dedicated task in the daemon.
  Fields: `requests_total` (cumulative HTTP requests since boot, counted by
  the `count_requests` middleware on the `/api/*` tree), `requests_last_sec`
  (delta since the previous tick), `storage_channel_depth` (max-over-kbs of
  the storage actor's `mpsc::Sender` pending slots),
  `storage_channel_capacity` (the cap — `kb_core::storage::actor::
  CHANNEL_CAPACITY` = 1024 — so a consumer can render a ratio),
  `embedder_degraded` (true when an embedder subprocess is unrecoverable and
  semantic search has fallen back to keyword-only) and
  `embedder_respawn_count` (cumulative subprocess respawns; a climbing value
  flags a crash-looping embedder). The last two come from a proactive 1 Hz
  liveness probe that `try_wait`s each embedder and respawns an idle-dead one
  *before* the next search rather than on the user's request. A model that
  cannot start is tried less and less often by the probe (1 s, doubling to
  5 min); a search or an index pass still tries at once.
- **`spa.error`** — BPH-B2: a browser reported a failure to
  `POST /api/client-errors`. Fires only on a NEW fingerprint or a count step
  (1, 2, 5, 10, 25, 50, then every 100th), never per post. Payload
  `{fingerprint, kind, label, build_sha, count}` only (token-grammar values);
  the message and stack stay in the memory-only ring and never ride SSE.
- **`index.embedding`** — carries an `index.embedding.bytes` field with the
  body byte count about to be embedded; consumers sum it per daemon.

## Comment anchor tunables

The reindex pass re-resolves every open comment's anchor
(`kb_core::review::fuzzy_resolve_anchor`) and emits `comment.anchor_stale` /
`comment.anchor_resolved` on a transition. Two environment variables tune it:
`KB_COMMENT_FUZZY_THRESHOLD` (default `0.85`, the Selection Jaro-Winkler
floor) and `KB_COMMENT_CONTEXT_CHARS` (default `200`, the snippet length an
anchor stores). Detection never rewrites an anchor — the frozen original is
re-evaluated each pass; the only rewrite is the explicit `PATCH
…/comments/{cid}/anchor`. Full workflow:
[`comment-workflow.md`](comment-workflow.md).

## Comment visibility (`private` notes)

A comment with `"private": true` is a **note**: written for the human, never
to be seen by an LLM. The guarantee is structural rather than a filter somebody
has to remember to apply — every renderer, lister, indexer and **counter**
drops private comments and takes no opt-in parameter, so the fail-closed
direction is that a missed call site *undercounts* rather than leaks.

**A count is a leak too.** A note is excluded from every number an agent can
observe: the `comments.updated` payload's open count, `/api/inbox` and its
`total_open`, `kb desk`'s `comments_open`/`comments_total`, `/api/notes`, the
daycard and its `pivot_activity` lane, the memory-recall marks, the session
lanes, the **unauthenticated** `?cm=on` in-iframe annotator payload, and the
**world-readable** static share bundle (a note's attachment blobs go with it).
An agent cannot see a note and cannot observe a figure from which one could be
inferred.

Exactly four things can surface one:

1. `GET /api/kb/{kb}/review/{id}?visibility=all` and
   `GET /api/kb/{kb}/reviews?visibility=all` — the only two reads that take
   the param. **An absent `?visibility=` means `public`**, never "everything";
   that default *is* the security property, which is why the CLI's
   `kb comments list` (it never sends one) can never surface a note, and why
   an unrecognised value is a 400 rather than a permissive fallback. The GET
   `ETag` is a validator for the bytes returned (hashed after the filter),
   so a client caching the review read must key on the visibility it asked
   for. A sidecar holding only notes answers a public read exactly like an
   artifact with no sidecar at all (same bytes, no ETag).
2. `GET /api/review-notes` — the note browser. Private comments only, and no
   `visibility` parameter at all, by design.
3. The operator's own surfaces: the SPA's `/review-notes` page, and
   `kb comments notes` / `kb comments tags`.
4. The two **lossless** transports: `embed_into_html`
   (`kb comments export --embed -o FILE`, whose embedded `kb-comments/1` or
   `/2` block; to stdout the embed is public-only) and
   `POST /api/kb/{kb}/review/{id}/import` (`kb comments import`). Both carry
   notes verbatim and **must not be "fixed"** — filtering them would delete the
   operator's data on every export → import move, a far worse failure than the
   leak it would prevent, and one that needs the operator to hand an HTML
   bundle to an agent to trigger. `kb backup` copies `.review/` verbatim for
   the same reason. Neither transport is agent-reachable by default: `--embed`
   is an operator verb, and an import overwrites no PUBLIC comment without `force=true`.
   An import is a merge for notes: private notes already in the sidecar that
   the payload does not carry are kept (with or without `force`), and a
   payload row that rewrites or un-privates another user's note is refused
   403. Notes can therefore never be removed by import.

**Mutating a note needs explicit operator intent.** Resolving, reopening,
replying to, editing, deleting, attaching to, detaching from, re-anchoring or
making public an existing note answers **409** unless the request carries
`X-Kb-Visibility: all` — the write-side twin of `?visibility=all`. The SPA
sends it on every review mutation; the CLI and every agent surface never do,
so a caller that merely learned a note id (they are enumerable) cannot destroy
or publish the note. The header is an intent marker, not an authorization: kb
has one trust tier. Making a note private, tagging it, and the bulk
`resolve-all` / `unresolve-all` (which skip notes) need no marker. A note-only
write also emits **no** `comments.updated` frame and no `comment.anchor_*`
frame, because a frame is what `kb push` prints to an agent.

A sidecar that holds a note is stamped `"schema": "kb-comments/2"` (a
public-only sidecar stays `kb-comments/1`, byte-identical to older releases),
so a binary from before notes existed refuses it instead of silently
publishing the notes on a rollback.

Two consequences of the same rule, both deliberate. `keep` and `keep_memory`
refuse a note with a **409** before writing any file, because both produce
agent-readable artifacts (a `kb-proposal/1` and a `kb-memory/1`) and
promoting a note into either would publish it. And a note writes **no
`history` ledger row** — that table carries no visibility bit, so a row would
keep proving the note exists to the four surfaces that read it unfiltered: the
daycard's `pivot_activity` comments lane, the history calendar's per-day
count, the `kind='comment'` list, and the timeline.
Flipping an existing comment to private therefore *deletes* the row it wrote;
un-privating does **not** backfill one, because the ledger is an event log
("a comment was authored at T"), not a derived index, and the operator's own
note list is built from the sidecar's `created_at`.

Replies inherit their root's visibility, and the thread model is flat, so
un-privating a note reveals its whole thread at once. Comment `tags` are a
separate namespace from an artifact's `kb-tags` frontmatter and are never
mirrored onto it (a comment tag must not re-key the artifact): the verdict
`status-approved` / `status-changes-requested` shortcut is the only thing a
*comment* ever writes there. Operator workflow, including the note browser and
`kb comments tag`/`untag`: [`comment-workflow.md`](comment-workflow.md).

## What `POST /api/kb/{kb}/atlas/recompute` computes

`kb_core::atlas::compute_layout` tries UMAP first — brute-force KNN with
k = 15, random init, and 200 SGD iterations of attractive/repulsive forces
(closer to LargeVis than canonical UMAP, but visibly better cluster separation
than PCA on noisy embeddings). It falls back to PCA on degenerate output (any
NaN, fewer than three distinct coordinates, or n < 3); the PCA path is power
iteration with Gram-Schmidt deflation for the top two components, 100
iterations. Cluster labels come from k-means (Lloyd's, 50 iterations, at most
12 clusters), with empty clusters reseeded to random unassigned points.
Determinism is a contract: the same inputs and seed produce bit-identical
output across machines. Per-kb `k` and `layout` overrides live in
[`configuration.md`](configuration.md); the reader's view of the result is in
[`web-ui.md`](web-ui.md).

