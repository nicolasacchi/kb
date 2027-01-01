# kb CLI reference

The complete `kb` verb surface, one block per family. The CLI is the only
supported write path into a running daemon: every plugin hook, skill and
agent workflow shells out to these verbs rather than touching daemon state
directly. `kb tools` prints the same manifest from the binary you have
installed, so it never trails the build; this page is the readable copy.

Verbs that talk to a daemon take `--daemon URL` and read the bearer token
from `~/.config/kb/token`; see [self-host.md](self-host.md) for the token
and [configuration.md](configuration.md) for `kb.toml`.

A reader that closes the pipe early (`kb search x | head -1`) is a normal end
for every verb: the rest of the output is dropped, the verb still finishes its
work and keeps its own exit code. A verb that follows a stream (`kb events
--follow`, `--watch`) stops with exit 0.

Related: [HTTP API](http-api.md) · [kb-code](kb-code.md) ·
[kb-term (host-local terminal tool, not a kb verb)](kb-term.md) ·
[project overview](../README.md).

```
kb daemon [--config kb.toml]        run an axum daemon (foreground)
kb daemon stop                      SIGTERM the daemon holding the state-dir
                                    lock; waits up to 10s for it to exit
kb daemon doctor [--endpoint URL]   green/yellow/red health report
   [--json] [--watch SECS]          (identity, kbs, paused corpora (a yellow
                                    warning for a paused MEMORY corpus; a
                                    paused ordinary one is only listed; an
                                    older daemon: unknown), errors, stats,
                                    embedder/semantic probe, bus, and
                                    share-token: a yellow warning when `[share]`
                                    is configured but the daemon has no API
                                    token in its environment; and
                                    decode-skips, a yellow warning for rows
                                    the storage layer dropped from results:
                                    try `kb reindex`; and browser: `browser
                                    errors since boot: N (latest HH:MM
                                    label)` from `GET /api/client-errors`,
                                    yellow when N > 0, skipped on a daemon
                                    that has no such route)
kb daemon log-level [FILTER]        read (no arg) or set the daemon's FILE
   [--endpoint URL] [--json]        log filter (the ndjson layer) live —
                                    no restart, stderr/RUST_LOG untouched.
                                    FILTER = EnvFilter directives, e.g.
                                    debug or info,kb_core=debug
kb config {show,validate,edit}      inspect / validate / edit the resolved
                                    kb.toml on disk (bare = show).
                                    validate exits non-zero on hard
                                    errors; edit opens $VISUAL/$EDITOR,
                                    then validates. File-direct: applies
                                    after a daemon restart
kb version [--contract] [--json]    this binary's build stamp (`kb 0.43-1-gabc
                                    build <sha> hook-contract 1`; a binary
                                    with no stamp says "stamp missing").
                                    --contract prints only the integer hook
                                    contract the kb-memory hooks compare
                                    against: kb-wake.sh prints ONE line a day
                                    (silence: KB_SKEW_NOTICE=0) when the CLI
                                    reports less, or fails the call because
                                    it predates the verb. Bump it (and
                                    KB_HOOK_CONTRACT in kb-wake.sh) when a
                                    hook starts needing new CLI behaviour.
kb --config F doctor --public-mirror [--json]
                                    v0.45 N9: lint kb.toml against the
                                    public-mirror posture of
                                    docs/public-mirror.md (file-only, no
                                    daemon); one line per finding, exit 1
                                    on any, 0 clean. Excludes --hooks.
kb doctor --hooks [--repo PATH]     v0.38 CT-C6: the provenance-chain
   [--daemon URL] [--json] [--fix]  integrity check, distinct from `kb
   [--gc-only] [--strict]           daemon doctor` above. v0.44 F8:
                                    `cli-skew` (this binary's stamp vs the
                                    daemon's /api/identity build_sha, with
                                    commits behind when git can resolve
                                    both; a missing stamp is a WARN),
                                    one `backup-age:<kb>` check per kb (a
                                    tarball that never reached a configured
                                    off-host target WARNs), and --strict
                                    CAPFIX: one WARN per recently active
                                    session whose capture was refused (over
                                    the 48 MiB cap) or failed, and one when
                                    a turn that finished after its last ok
                                    capture has waited for one (a turn still
                                    running, or interrupted, does not count)
                                    longer than
                                    `KB_DOCTOR_CAPTURE_LAG_SECS`
                                    (default 1800), read from the hook's
                                    host-local markers; a `capture-duration`
                                    line reports the last capture's time for
                                    its size. --strict
                                    exits 1 on any WARN/FAIL (SKIP never
                                    trips it; default exit stays 0). That
                                    INCLUDES `cli-skew` (a CLI pinned on
                                    purpose, or one built from a dirty tree,
                                    WARNs) and the off-host WARN, so a gate
                                    on a deliberately-skewed machine fails
                                    until the skew is fixed — gate on the
                                    JSON `status` of the ids you care about
                                    instead if that is not what you want.
                                    The skew wording names which side is
                                    older (behind: install the daemon's
                                    build; ahead: redeploy the daemon;
                                    diverged / no git: update the older
                                    side). A kb.toml that cannot be read
                                    SKIPs `backup-offhost` (the off-host
                                    half was not verified) rather than
                                    silently assuming none is expected.
                                    `backup-age` reads THIS host's
                                    `<state>/exports` (the state dir of the
                                    daemon named in the config: for a daemon
                                    with its own kb.toml pass --config, as
                                    `recall-outcomes` needs too), so it
                                    first checks
                                    that the daemon it reached uses that
                                    state dir: the daemon's
                                    `state_instance` marker on
                                    /api/identity must equal the marker in
                                    the local state dir. A different marker
                                    (a daemon in a container, another
                                    host) is ONE `backup-age` SKIP naming
                                    where to look (`kb doctor --hooks`
                                    where the daemon runs), never a FAIL
                                    from leftovers. A daemon without the
                                    marker, or an unreachable one, still
                                    reports the local state plus a
                                    `backup-age-origin` SKIP saying it was
                                    not verified. `recall-outcomes` makes
                                    the same comparison and is a SKIP when
                                    the daemon's state is elsewhere.
                                    Read-only,
                                    PASS/WARN/FAIL/SKIP + a one-line fix per
                                    link (FAIL = a configured invariant is
                                    broken, e.g. `backup-age:<kb>` with no
                                    tarball at all; it is a report status:
                                    the process exits 0 unless --strict,
                                    which exits 1 on any WARN/FAIL; for a
                                    finer gate read the --json `status` of
                                    the ids you care about). Also checks
                                    `recall-outcomes` (a harness that
                                    discards prompt-hook output, such as
                                    grok, is reported as expected, not as a
                                    WARN), `harness-memories`,
                                    `doclens-consumer` and
                                    `memory-project-corpus` (see the id
                                    list in --json). Four terminal
                                    status-lane rows, always in this
                                    order, say whether the host pieces
                                    behind the web terminal's status
                                    chips are wired (diagnosis only: no
                                    file is written, nothing executed;
                                    a WARN prints the exact fix):
                                    `status-tee-claude` (Claude Code's
                                    `statusLine.command` — the only
                                    settings field read, from
                                    `$CLAUDE_CONFIG_DIR` else
                                    `~/.claude` — is wrapped by
                                    `kb-status-tee.sh`, the path
                                    resolves (`~`, `$HOME`, `${HOME}`;
                                    an interpreter prefix needs only a
                                    file) and the copy is current),
                                    `status-ext-omp` (`<omp agent
                                    dir>/extensions/kb-memory.ts`
                                    exists, is not a dangling symlink,
                                    and is current; with a current
                                    extension, a plugin skill or command
                                    that is neither under `<omp agent
                                    dir>` nor in `~/.agents` is a WARN
                                    naming it), and
                                    `status-samples-claude` /
                                    `status-samples-omp` (one live
                                    session of that harness carries a
                                    status NOW, read from `GET
                                    /api/sessions/live-status`; only
                                    working, stalled, waiting and cold
                                    rows count, not capture-rebuilt or
                                    finished ones; WARN only when live
                                    sessions exist, the artifact row
                                    PASSed and none carries a status,
                                    since a session started before the
                                    wiring sends none until
                                    restarted). Currency is the same
                                    realpath, else a SHA-256 over at most
                                    4 MiB, against the copy under
                                    `plugins/kb-memory/hooks` of the
                                    checkout found from `--repo`
                                    (git toplevel, else the directory);
                                    with no checkout the row SKIPs as
                                    "currency not checked". A harness
                                    that is not installed, or that was
                                    never opted in (no tee wrapper, no
                                    extension file), is a SKIP carrying
                                    the fix hint, never a WARN, so
                                    `--strict` ignores it; WARN means
                                    installed but broken (missing or
                                    non-executable tee path, stale copy,
                                    dangling symlink). An unreachable,
                                    refusing or malformed daemon
                                    answer SKIPs the samples rows and
                                    names which it was. Three terminal
                                    Files tier rows follow, read-only and
                                    free of any terminal route (those
                                    refuse token callers by design; no
                                    verb is added): `term-enabled` (the
                                    daemon's `[terminal] enabled`, read
                                    from the `terminal` block of `GET
                                    /api/identity`: names and flags only),
                                    `term-files-kb` (`[terminal.files]
                                    kb` is a loaded kb in `GET
                                    /api/kbs`; WARN when it is not) and
                                    `term-runner` (the `kb-termd` on
                                    `PATH` lists `fs_diff` and `fs_recent`
                                    in `kb-termd --ops`, spawned with a
                                    scrubbed environment and a 3 s
                                    deadline, never its socket; WARN when
                                    too old for Recent/Changes, with an
                                    install fix). A disabled terminal, an
                                    unset files corpus, an unreachable
                                    daemon or no runner on this host is
                                    a SKIP, never a WARN, so `--strict`
                                    ignores it. `desk-corpus` names the
                                    corpus of `kb desk` (`desk_kb`): WARN
                                    when it is not there, a reader or guest
                                    link opens it, or it is the upload corpus
                                    of the terminals; SKIP when none is set.
                                    With `KB_TERM_DAEMON_URL`
                                    set, three more: `term-daemon-url` (both
                                    addresses, and whether a token file is
                                    used), `term-daemon-terminals` (it
                                    answers with terminals on, the shared
                                    daemon has them off) and
                                    `term-daemon-sessions` (it reads the
                                    saved sessions). Links: session marker files, the git
                                    Kb-Session trailer hook, the
                                    memory_recalls ledger, the provenance
                                    lint (orphaned origin sessions +
                                    dangling kb-source-artifact highlight
                                    origins, sampled — an unreadable
                                    census or an unserved source kb SKIPs,
                                    never a false WARN), and kb-code's
                                    why-hook. When that hook is wired, three
                                    more rows ask its daemon what the hook
                                    would get: `kb-code-reach` (it answers),
                                    `kb-code-auth` (it accepts the request)
                                    and `kb-code-repo` (it has this repo),
                                    each a WARN with its own fix. They read
                                    the hook's `KB_CODE_DAEMON_URL`,
                                    `KB_CODE_TOKEN`, `KB_CODE_TOKEN_FILE`
                                    and `KB_CODE_REPO_MAP` from the `env`
                                    block of ~/.claude/settings.json, then
                                    from this process's environment, and
                                    never print the token. --repo defaults
                                    to cwd.
                                    v1 checks Claude Code only (the codex
                                    adapter is unchecked). D30 (v0.42)
                                    adds one more, unrelated to provenance:
                                    per-session markers under
                                    `~/.cache/kb` older than 30 days are
                                    flagged (`slate-cursor-*`,
                                    `slate-topic-*`, `context-scent-*`,
                                    `beat-heartbeat-*`, `beat-tool-*`,
                                    `status-*`, `save-*`,
                                    `distill-nudged-*`,
                                    `distill-scan-*`, `distill-keep-*`,
                                    `waked-*`), and
                                    `--fix` removes them.
                                    `capture-spool-tmp`: temporary raw
                                    transcripts a killed capture left in the
                                    private spool more than one hour ago;
                                    `--fix` removes those too.
                                    `capture-locks`: the size of the capture
                                    lock directory. `--fix` removes the lock
                                    sets nobody has used for 30 days (lock
                                    held or intent waiting: left; tables of
                                    landed parts and segment plans: kept)
                                    and empty temporary files older than one
                                    day. `--fix --gc-only` does the removals
                                    and nothing else (no check, no daemon,
                                    no output): `kb-wake.sh` runs it once a
                                    day. Every other check here stays
                                    read-only.
                                    `capture-intent`: turn ends waiting for
                                    their detached capture, left untouched
                                    for more than 15 minutes. The hooks retry
                                    each up to three times; one given up while
                                    its transcript exists becomes a failed
                                    capture (`capture-failed-*`, shown while
                                    the transcript is less than a day old).
                                    `unsaved-<id>`: a session whose agent no
                                    longer saves it to its own file, since
                                    when, and whether kb keeps a copy (omp:
                                    yes; Claude Code: no, listed for a day).
                                    The fix line names the command that
                                    brings it back.
kb slo status [--kb NAME] [--json]  v0.38 CT-F5: corpus-health SLOs — five
   [--daemon URL]                   indicators over EXISTING tables (code-ref
                                    path shape, orphan kb_session docs,
                                    recall-ledger parse-failure rate, capture
                                    freshness, recall injections landed) against optional
                                    [kb.<name>.slo] targets. SURFACED, NEVER
                                    ENFORCED: nothing changes behaviour on a
                                    miss, and this EXITS 0 even on a warn —
                                    deliberately not a check command. An
                                    unmeasurable indicator prints — (never 0)
                                    and reads `unknown`; so does a measured
                                    one with no target.
kb slo snapshot [--kb NAME]         append one reading to the per-kb
   [--json] [--daemon URL]          append-only slo_snapshots log. Every run
                                    lands (no skip-if-unchanged — a flat line
                                    is itself the signal); the daemon never
                                    snapshots on its own.
kb slo log [--kb NAME] [--limit N]  read that log back, newest first
   [--json] [--daemon URL]          (server clamps N to 1..=1000)
kb add <dir> [--kb NAME] [--embedding-model NAME]
                                    write `[kb.NAME]` (default `default`) into
                                    kb.toml; an existing kb only gets its path
                                    (and model, if given) updated. Restart the
                                    daemon to serve it
kb capture [FILE...|-] [--kb NAME] [--title T] [--tags a,b]
   [--url URL] [--text TXT] [--name STEM] [--sanitize]
   [--output json] [--daemon URL]
                                    stage file(s) into a kb's capture/
                                    folder, provenance-stamped (POST
                                    /api/kb/{kb}/capture). `-` reads one
                                    document from stdin (written as .md).
                                    With no FILE, --url/--text write a
                                    url-stub .md; the daemon never
                                    fetches the URL
kb status [--json | --watch SECS] [--daemon URL]
                                    daemon `/api/stats` when reachable, else
                                    each kb's local index.db. `KB_DAEMON_URL`
                                    is the fallback for `--daemon`. --watch
                                    loops with ANSI clear (mutually exclusive
                                    with --json)
kb metrics [--memory | --days N] [--daemon URL] [--json]
                                    print the daemon's request + pipeline
                                    timing tables, with the routes that took
                                    the most time (GET /api/metrics). Detailed
                                    tables need [server] metrics = true.
                                    --memory adds its size, what of it is in use
                                    and what its allocator only keeps.
                                    --days N (1 to 400) prints instead which
                                    routes were called in the last N UTC days,
                                    by whom (web, cli, unknown), which were
                                    not, and which pages of the web app were
                                    opened, on phone or computer
                                    (GET /api/metrics/usage). Each daemon
                                    counts for itself and sends the counts
                                    nowhere. --json also says which address was
                                    asked (`url`). To add up several machines,
                                    save --json of each in a file named after
                                    the machine (`daemon` is `default` unless
                                    [daemon] name is set, and `url` is the same
                                    wherever kb is asked locally), then run:
                                    jq -s '([.[].routes[]] | group_by(.route)
                                    | map({route: .[0].route,
                                    calls: (map(.calls) | add)})) as $r
                                    | {counted_since:
                                    (map(.counted_since) | max),
                                    routes: ($r | sort_by(-.calls)),
                                    unused: ([.[].unused[]] | unique
                                    - [$r[].route])}' *.json
                                    `unused` is then what no machine called,
                                    and `counted_since` the day from which all
                                    of them counted
kb queries --zero-hit [--kb NAME] [--scope one|all] [--min-count N] [--daemon URL] [--json]
                                    GC-B3: zero-hit search queries as a
                                    corpus-gap signal — the daemon's per-kb
                                    queries ring grouped by normalized text,
                                    count + last-seen per group. --scope one
                                    (default) requires --kb and hits
                                    /api/kb/{kb}/queries?zero_hit=true;
                                    --scope all fans out server-side via
                                    GET /api/queries/zero-hit. --zero-hit is
                                    required (the only report today);
                                    --min-count drops groups seen fewer
                                    than N times (default 1).
kb queries list [--daemon URL] [--json]
                                    W3 C-c: CLI parity for the daemon-wide
                                    saved-query store — GET
                                    /api/saved-queries. A distinct surface
                                    from the zero-hit report above (a
                                    different in-memory ring); this is the
                                    same store the SPA's saved-query ribbon
                                    and the reflection canvas's "save as
                                    scene" chip both write.
kb queries save <name> [--path P] [--search S] [--daemon URL] [--json]
                                    Upsert (overwrite by case-insensitive
                                    name) — POST /api/saved-queries. --path
                                    defaults to / (the gallery route);
                                    --search defaults to empty (no filter).
kb queries rm <name> [--daemon URL] [--json]
                                    Delete by case-insensitive name —
                                    DELETE /api/saved-queries/{name}.
                                    Idempotent: succeeds even if the name
                                    isn't there.
kb search <words> [--also WORDS]... [--kind documents|conversations|memories|boards]
   [--project NAME] [--since WHEN] [--tool claude|codex|opencode|grok|omp]
   [--runs] [--limit N] [--daemon URL] [--json]
                                    Looks for the words in documents, past
                                    conversations, memories and boards, and
                                    prints each kind under its name: 3 hits
                                    each, 8 with --kind, 50 at most with
                                    --limit. Every hit prints the `kb show`
                                    command that opens it at that place. What
                                    is only near in meaning stands under a line
                                    that says so. The ways of one
                                    conversation are one hit: `also in another
                                    way:` names each other one that has the
                                    words, with its own command (`ways` in
                                    --json). A pasted id, link or file
                                    name is looked up first ("THIS REFERENCE").
                                    The answer has 4,000 characters at most
                                    (more only when --limit asks for more), and
                                    its last line always says what was
                                    searched, what was late, what failed and
                                    what is not searched.
                                    --also: the same thought in other words,
                                    for example in the other language; both are
                                    searched and joined, and each hit says
                                    which words found it. --project: only what
                                    is of a project, by the name a hit shows or
                                    by its id. A memory: kept in it or linked to
                                    it. A document: in a corpus kb knows to be
                                    its (declared in [projects], called like it,
                                    one of its project_slugs, or in its folder).
                                    A post: on the board with this name. When
                                    several projects have the name, all are
                                    searched, a line says so and names their
                                    ids; an id asks for one alone.
                                    --since: today, yesterday, week, month or
                                    YYYY-MM-DD, and it means when a message or
                                    post was written, a memory was kept, a
                                    document last changed. --tool: conversations
                                    and posts of one tool. What a choice cannot
                                    apply to, and what an older daemon would
                                    not filter, is named as left out or not
                                    searched, never shown unfiltered.
                                    Runs that worked by themselves (`claude
                                    -p`, `codex exec`, `omp -p`) are no hits
                                    among the conversations: one line says how
                                    many match and gives the command that
                                    prints them, with --runs. --runs: only
                                    these; each says "started by an agent" or
                                    "ran by itself". A conversation that only
                                    reads like such a run stays among the
                                    others, last, with "maybe started by an
                                    agent".
                                    --json: `groups` ([{kind, hits, more,
                                    runs?}]; `runs` is how many of them match;
                                    each hit has `match` words | unread (it may
                                    have them, not read in time) | some_words |
                                    meaning, `found_with` and `open`), `opens`
                                    (what a pasted reference is), `searched`,
                                    `late`, `failed`, `not_searched`,
                                    `left_out`, `projects` ([{project, label}],
                                    with --project), `note`, `ms`, `source`. With
                                    words alone also `hits`, as before.
                                    Exit 0 also when nothing is found or one
                                    part is late; 1 when nothing answered, when
                                    the choices do not fit together, or when
                                    --json could not get its `hits`.
                                    With two hits or fewer one line says which
                                    word finds nothing ("x" is the word that
                                    finds nothing), and when a word near it is
                                    really there: Did you mean "y"?, with the
                                    command that searches it. kb does not search
                                    it by itself. --json: `words` {missing,
                                    near {text, changed, command}, each_found,
                                    partial}. Not with --also, for a pasted
                                    reference, or without a daemon.
                                    It never narrows to the current project by
                                    itself, and it reads no open terminal.
                                    The daemon is the one of --daemon, else of
                                    KB_DAEMON_URL, else the default one. One of
                                    the first two is asked or nothing is: the
                                    documents on the disk stand in only for the
                                    default one. An address of KB_DAEMON_URL
                                    that is not on this host gets the token only
                                    when it is the first line of the file
                                    `daemon-url` beside the token, as with the
                                    hooks; else the printed commands do not name
                                    it, because --daemon would send the token. "not reachable" means that nobody
                                    listens there; a daemon that is there and
                                    slow is said to have not answered in N
                                    seconds, and may just have started.
kb search <q> [--mode hybrid|keyword|semantic] [--kb NAME]
   [--scope one|all] [--limit N] [--category C] [--offline] [--daemon URL]
   [--read-from D] [--read-to D] [--json]
                                    One of --kb, --scope, --mode, --category,
                                    --offline, --read-from and --read-to makes
                                    it the search over documents alone, as one
                                    list (20 hits), as it was before the four
                                    kinds. --kind documents may stand beside
                                    them; --also, --project, --since, --tool
                                    and another --kind may not (exit 1, both
                                    flags are named). An empty <q> is this
                                    search too. When no daemon runs, words
                                    alone are looked for in the documents on
                                    the disk (keyword-only). The line about a
                                    word that finds nothing is printed here too,
                                    except with --mode semantic, --category,
                                    --read-from, --read-to and --offline.
                                    With neither --kb nor --scope, this
                                    search on a daemon that serves more than
                                    one kb goes across all of them (one-line stderr
                                    note; hits print [kb/category], --json
                                    hits carry "kb"). The federated path
                                    KEEPS R0's default exclusion of
                                    memory-session transcripts: use
                                    --category memory-session for transcript
                                    hits (the stderr note says so), or --kb
                                    naming the sessions corpus (a kb called
                                    `sessions`, or one whose
                                    default_search_category is
                                    memory-session). --kb pins one
                                    corpus; --scope one keeps the strict
                                    form (400 when ambiguous). Behaviour
                                    change: a script that relied on the old
                                    400 for an ambiguous bare search must
                                    now pass --scope one explicitly.
                                    --scope all needs the daemon (not
                                    --offline). --read-from/--read-to keep
                                    hits you opened in that window (YYYY-MM-DD
                                    or unix seconds; needs the daemon).
                                    hybrid (default) = BM25 + vector, all
                                    corpora in one list (configuration.md,
                                    "Which order"); --offline reads lance directly
                                    (keyword-only); --json for parseable
                                    stdout. --category filters to an exact
                                    kb-category (R0 escape hatch) — e.g.
                                    --category memory-session surfaces
                                    captured session transcripts, excluded
                                    from search by default; --offline
                                    applies it client-side (over-fetches,
                                    since lance carries no R0 filter)
kb show <ref> [--helper ID] [--full] [--daemon URL]
                                    Opens what `kb search` found, at that
                                    place. <ref> is what it prints, or what you
                                    would paste: `notes/3f2a9c01b7de#restore`
                                    (a document or memory at a section), a file
                                    name, a session id with or without
                                    `#t-...` (one message, with the one before
                                    and after it), `slate:notes#968` (a post
                                    with its thread), or the address of one of
                                    these in kb. Put it in quotes: some shells
                                    read a bare # as a pattern. A reference
                                    that fits several things opens none and
                                    lists up to five. --helper: one helper
                                    inside a conversation. About 6,000
                                    characters at most, then the command for
                                    more; --full prints all of this section,
                                    message or post. Secrets are taken out,
                                    and in a conversation the account name in
                                    the paths below a home folder.
                                    Opening a document is recorded like
                                    `kb get`, and marks nothing as read. An
                                    open terminal is not shown here. Exit 1:
                                    not found, several, no daemon.
kb get <id-or-path> --kb NAME [--format json|md|html|text] [--no-record] [--daemon URL]
                                    v0.4 D2: single-artifact lookup;
                                    --format html via the new
                                    /api/kb/{kb}/artifact/{id} route;
                                    --format text = the body as plain text
kb download [<id-or-path>] [--folder DIR | --all] [--kb NAME] [-o FILE] [--daemon URL]
                                    download an artifact's raw source, or a
                                    folder / whole kb as a .zip. Streams to
                                    stdout (pipe-friendly:
                                    `kb download --folder x | bsdtar -xf -`,
                                    `… > out.zip`) unless -o FILE; refuses to
                                    write a .zip to a terminal. Single via
                                    /artifact/{id}; folder via
                                    /api/kb/{kb}/download?folder=DIR
kb ebook <target> [-o FILE | --folio [--kindle [--kindle-days N]] | --manifest]
         [--keep | --no-keep] [--kb NAME] [--json] [--daemon URL]
kb ebook --list TITLE | --new DAYS [--all] [-o FILE | --folio [--kindle [--kindle-days N]]]
         [--keep | --no-keep] [--kb NAME[,NAME]] [--json] [--daemon URL]
kb ebook --sent [--json] [--daemon URL]
                                    a document or a folder as an ebook (EPUB).
                                    Target: id, source-relative path or unique
                                    file name, or a folder (a trailing / always
                                    means the folder). No flag shows what the
                                    book would hold: title, author, language,
                                    words, cover, chapters, notes. -o FILE
                                    writes it, a file of that name is replaced
                                    (-o DIR = into the folder, called like the
                                    book; -o - = stdout, refused on a
                                    terminal); --folio sends it to the
                                    configured Folio; --kindle sends it there
                                    and on to the Kindle (implies --folio).
                                    --kindle-days N (1-365) takes it off the
                                    Kindle again after N days; a --new book has
                                    [ebook] new_kindle_days without it.
                                    Sending again after an edit replaces the
                                    book. --manifest prints an ebook.toml to
                                    start from: put it in the folder, or beside
                                    the document as NAME.ebook.toml.
                                    --list makes the book of a reading list, by
                                    its title or id; without --kb, of the lists
                                    with this title in all kbs together. --new
                                    7d makes one of what kb saw first in the
                                    last days, today included; --kb a,b names
                                    the kbs. [ebook] new_skip and new_only
                                    choose what goes in, --all leaves them aside
                                    this once; a document tagged no-book never
                                    goes in. Exit code 3 = nothing new, or
                                    nothing left of it, and nothing is made or
                                    sent. --keep lets kb send
                                    the book again by itself when its documents
                                    change, --no-keep ends that: with a send, or
                                    alone for a book that was sent before (then
                                    its title in Folio is enough too). --sent
                                    lists the books that were sent: kept or not,
                                    last time, what is wrong, notes that came
                                    back. Settings: [ebook] in
                                    docs/configuration.md; guide:
                                    docs/ebooks.md.
                                    /api/kb/{kb}/ebook[/plan|/manifest|/send],
                                    /api/ebook[/plan|/send], /api/ebooks[/{key}]
kb share [<target>] [--host cloudflare-pages|github-pages] [--gate RULE]...
         [--public] [--links warn|absolute] [--update] [--no-scrub] [--open]
         [--local PATH | --page PATH] [--list ID_OR_TITLE] [--with-comments]
         [--kb NAME] [--json] [--daemon URL]
kb share list [--kb NAME] [--json] [--daemon URL]
kb share revoke <name> [--kb NAME] [--json] [--daemon URL]
                                    publish a source-relative file/folder to a
                                    gated (Cloudflare Pages + Access) or public
                                    (GitHub Pages, --public) static URL; list +
                                    revoke manage them. --gate is repeatable
                                    (email:DOMAIN | email:a@x,b@y | google |
                                    github). The engine runs daemon-side; the
                                    host API tokens come from the daemon's env
                                    (not the CLI). --with-comments also
                                    publishes each artifact's comment threads
                                    and attachments: otherwise-private review
                                    state. In-share cross-artifact links
                                    are rewritten to relative paths so the export
                                    is self-contained; --links governs only
                                    out-of-share danglers. --local PATH writes an
                                    OFFLINE bundle instead of publishing (PATH.zip
                                    → a zip; any other PATH → a directory it
                                    extracts into). --page PATH writes a single
                                    UNCOMPRESSED artifact in its native format
                                    (scrubbed standalone .html, or .md source
                                    without its kb-prompt)
                                    to PATH — one file, no asset closure/zip
                                    (mutually exclusive with --local). Sharing one
                                    file adds only the page assets it loads, never
                                    another document or a hidden file; a folder
                                    leaves out hidden files and .kbblob originals.
                                    --list
                                    ID_OR_TITLE exports a whole READING LIST as
                                    the offline bundle (requires --local;
                                    mutually exclusive with a path target;
                                    publish flags ignored): ordered entries +
                                    a generated index.html TOC as the entry
                                    page; skipped tombstones + danglers are
                                    printed. POST/GET/
                                    DELETE /api/kb/{kb}/share[s], POST
                                    .../share/export[/page], POST
                                    .../lists/{id}/share/export.
kb mv <target> <new-path> [--kb NAME] [--json] [--daemon URL]
                                    move/rename an artifact — or a whole folder
                                    (trailing / forces folder mode) — WITHOUT
                                    losing comments/history/lists/edges/session
                                    joins: drives the daemon relocate engine
                                    (id changes with the path; old permalinks
                                    301 via the moves log). Target resolves like
                                    kb find (id, source-rel path, unique
                                    filename). A folder takes its other files
                                    (images, data) along; one that exists at the
                                    new path refuses the whole move. Dot files,
                                    links and excluded files stay and are listed,
                                    and so does a file that skip_patterns hide
                                    now but would not hide in the new folder.
                                    A single page moves alone, with a warning for
                                    each relative link that breaks.
                                    POST .../docs/{id}/move,
                                    .../folders/rename. A plain mv or git mv
                                    keeps everything too: the daemon follows it
                                    when it sees the rename or finds the same
                                    content under one new path. kb mv does not
                                    depend on that, and it refuses a target that
                                    exists or has comments, or that has another
                                    file type (.html to .md)
kb related <id|path> [--kb NAME] [--depth N] [--json] [--daemon URL]
                                    v0.4 D2: cross-artifact link graph
                                    (uses v0.3 F2 graph endpoint)
kb versions <target> [--at DATE] [--kb NAME] [--json] [--daemon URL]
                                    Track V: an artifact's version timeline
                                    (git commits + kb index snapshots +
                                    working tree, per the kb's versions
                                    mode). GET .../artifacts/{id}/versions.
                                    CT-F6: --at resolves the timeline AT an
                                    instant (RFC 7089 Memento) — which
                                    version of THIS artifact stood then.
                                    Same date grammar as `kb diff --between`
                                    (YYYY-MM-DD = end of that day UTC; RFC
                                    3339 is exact). Prints what it resolved
                                    to, says whether the hit was exact or
                                    the nearest prior, and marks the row `→`.
                                    A date older than the oldest known
                                    version says so and names that floor —
                                    never a silent fall back to the oldest.
                                    Per-artifact only (not a corpus
                                    timeline, and not `recall --as-of`,
                                    which stays rejected).
(no CLI verb) GET /api/kb/{kb}/docs/as-of?at=&ids=
                                    OL TIME1: a batched per-artifact
                                    as-of read. Parity exemption: a
                                    browser-only affordance over a page of
                                    visible rows; the per-artifact answer
                                    is already `kb versions --at`, which
                                    it equals. The reader's `?at=` body
                                    (OL TIME2) is likewise browser-only;
                                    its text form is `kb diff --between`.
kb diff <target> [--from REF] [--to REF] [--raw] [--kb NAME] [--json] [--daemon URL]
   | diff <target> --between <D1> <D2> [--raw] [--kb NAME] [--json] [--daemon URL]
                                    what changed between two versions.
                                    Defaults to "most recent prior version →
                                    working tree". MI-W2.4b: --between
                                    resolves BOTH sides from calendar dates
                                    (YYYY-MM-DD = end of that day, UTC) or
                                    RFC 3339 instants via a pure nearest-
                                    version-at-or-before resolver over the
                                    SAME timeline `kb versions` lists (zero
                                    server delta); echoes what each date
                                    resolved to; a date older than the
                                    oldest known version is a hard error
                                    naming it, never a silent empty diff.
                                    Conflicts with --from/--to. MI-W2.4c:
                                    prints an EPOCH HONESTY caveat when the
                                    window starts before this daemon's
                                    tombstone era (see `kb memory log`).
kb diff <target> --since-visit [--kb NAME] [--json] [--daemon URL]
                                    OL IDEA2: what changed since the
                                    operator's last WEB visit (agent reads
                                    never count): state, baseline, the
                                    version it compared with (nearest
                                    prior), changed sections with +/-
                                    counts, then the hunks; the floor when
                                    the version is no longer kept. --json
                                    prints `GET …/since-visit` verbatim.
                                    Conflicts with --from/--to/--between/
                                    --raw. Answers for the identity the
                                    request resolves to (loopback: the
                                    operator).
kb memory log <id> [--kb NAME] [--daemon URL] [--json]
                                    Without --kb the one memory kb that holds
                                    the id is used, as in `flag` and
                                    `recalled-by`; an id that is in several is
                                    refused with their names.
                                    MI-W2.4a: walk one supersede chain, both
                                    directions (what {id} supersedes; what
                                    superseded it), with timestamps and
                                    forgotten-state. The endorsed salvage
                                    from the 2026-07 temporal-query design
                                    in place of a rejected `recall --as-of`
                                    (kb forget's pre-W2.3 hard delete made
                                    that answer undetectably incomplete).
                                    MI-W2.4c: prints the same EPOCH HONESTY
                                    caveat as `kb diff --between` when the
                                    chain reaches back before the tombstone
                                    era. GET .../memories/{id}/lineage.
kb memory dupes [--threshold F32] [--limit N] [--kb NAME] [--daemon URL] [--json]
                                    MI-W3.1: ON-DEMAND cross-corpus duplicate
                                    report (NOT a contradiction detector — see
                                    the route doc). Likely-redundant memory
                                    PAIRS, flagging cross-corpus ones
                                    distinctly. --threshold defaults to 0.90
                                    (documented reasoning inline). NEVER
                                    mutates — resolve with `kb remember
                                    --supersedes` or `kb forget`. GET
                                    /api/memory/dupes.
kb memory dupes --exact [--apply] [--kb NAME] [--daemon URL] [--json]
                                    Exact copies: same title and same body.
                                    Without --apply it only prints what it
                                    would do. With --apply it soft-forgets
                                    (never purges) the extra copies, only
                                    inside one corpus, and only when
                                    summary, trust tag, origin, category,
                                    memory type, global flag, linked kbs,
                                    tags, failed mark, decay and salience are
                                    equal too. Each set keeps
                                    one: first a pinned or openly commented
                                    (or flagged) copy, then the one with the
                                    most verdicts of the owner (`kb memory
                                    verdict`), then a superseding
                                    one, most recalls, latest recall,
                                    newest, smallest id. A copy with a
                                    verdict, or words of his, that no kept
                                    copy has is not forgotten; so of a judged
                                    and an unjudged copy the judged one stays
                                    (if it says `wrong` or `not-here`, the
                                    text then stays away from those agents).
                                    No pinned or
                                    commented copy is ever forgotten, a
                                    superseding one only when a kept copy
                                    supersedes the same memory, and
                                    superseded memories are left alone.
                                    A 429 from the daemon is waited out
                                    (Retry-After, at most 300 s in a run,
                                    said once on stderr). --apply reads the
                                    review of each memory right before it
                                    forgets it, so a large run may not finish:
                                    it says what it forgot, and running again
                                    goes on from there.
                                    Copies across corpora are only listed.
                                    --kb limits what is touched. A memory the
                                    daemon redacts for this caller is not
                                    compared, and an older daemon that cannot
                                    say so is refused.
kb memory verdict <id> useful|wrong|not-here [--project P] [--note T]
             [--undo] [--kb NAME] [--daemon URL] [--json]
                                    KNOW2-C: the OWNER's press from a shell.
                                    `useful` is a mark, `wrong` (wrong or
                                    old) takes the memory from every agent,
                                    `not-here` from the agents of one project
                                    (--project, default: this folder's).
                                    --undo takes back the verdict it names.
                                    In the session of an agent (KB_SESSION_ID,
                                    KB_HARNESS, CLAUDECODE,
                                    CLAUDE_CODE_SESSION_ID, GROK_SESSION_ID
                                    or CODEX_THREAD_ID set) it writes nothing
                                    and names `kb memory flag`. A guard against
                                    mistakes, not security. PUT|DELETE
                                    .../memories/{id}/verdict.
kb memory triage [--kb NAME] [--limit N] [--reasons A,B] [--daemon URL] [--json]
                                    MI-W4.4: the bounded, DERIVED hygiene
                                    queue — the memories most worth 90
                                    seconds right now, each with a one-line
                                    justification ("salience 0.10 is
                                    at/below the 0.15 floor — excluded from
                                    recall now" / "salience 0.90 but never
                                    recalled" / "looks like a duplicate of <id>"
                                    / "superseded by <id> — not yet
                                    forgotten" / "flagged: <reason excerpt>"
                                    — CT-C1, `kb memory flag`; an
                                    operator-action item that ranks ABOVE
                                    every heuristic reason, incl. duplicates).
                                    With a flag on record, the second line
                                    counts them: how many reports of a wrong
                                    memory there are, from which tool, and
                                    how many were confirmed (the memory was
                                    forgotten, replaced or set aside as
                                    wrong), kept (closed, memory still in
                                    use) or wait. KNOW2-C: a memory the
                                    owner set aside (`wrong`, or `not_here`
                                    of any project) is in no item and no
                                    pair; one he marked `useful` is not asked
                                    about as dormant or never used (a double,
                                    a report and the floor still are). His
                                    verdicts are counted on a line of their
                                    own (`verdicts` in --json). Flags from
                                    before the tool was noted say so. `flags`
                                    in --json.
                                    Decay never lowers the
                                    value the floor tests (raw salience is
                                    constant), so "below the floor" is
                                    always a CURRENT state, never a
                                    predicted future date. Pinned and forgotten
                                    memories never appear. Also lists, at
                                    the lowest urgency and at most 3 per
                                    queue, a memory 30+ days old with 20+
                                    recalls in captured sessions in the last
                                    90 days, whose id or title no later turn
                                    named ("used" counts explicit references
                                    only, so it is a floor; a serve with no
                                    capture was never checked and does not
                                    count). Scoping it or lowering its
                                    salience does not clear the item at once;
                                    pin does.
                                    Two copies of one memory are one item, on
                                    the copy to give up; the lines under it
                                    name the copy that stays, the links it
                                    needs first (PUT .../memories/{id}/links,
                                    or "Who gets it" on /memory), and who would
                                    no longer get the memory.
                                    NEVER mutates — act on an item with
                                    `remember --supersedes`/`forget`, or pin,
                                    scope or re-weigh it on /memory. GET
                                    /api/memory/triage.
kb why-memory <id> [--kb NAME] [--daemon URL] [--json]
                                    CT-B1: the fact → origin session →
                                    commits → files-changed-since chain as
                                    ONE verb. ZERO new server surface — pure
                                    composition of GET .../docs/{id},
                                    /api/memory/census (the origin
                                    session-id fallback), and GET
                                    /api/sessions/{sid}[/commits[/…/files]].
                                    The CLI's terminal twin of the SPA's
                                    ProvenanceThread (MI-W4.6). Degrades
                                    honestly at every hop: "no origin
                                    session recorded" when the memory
                                    carries no kb_session, "purged" when
                                    the session capture is no longer
                                    indexed, per-file "changed since:
                                    yes/no/unverifiable" — the footer is
                                    explicit that these labels mean "commit
                                    still in history / files changed since",
                                    never "fact still true".
                                    CT-F1 adds a "committed in (exact-id
                                    citations)" section above the chain, from
                                    GET .../memories/{id}/commits: commits
                                    whose OWN message named this memory's id
                                    (a `Kb-Memory:` trailer) — a strictly
                                    stronger claim than the session hop
                                    below it, and rendered even when the
                                    origin session is absent or purged. The
                                    section is SILENT when empty (unlike
                                    every other hop here, which prints an
                                    explicit absence): the trailer is opt-in
                                    per repo and off by default, so an empty
                                    list is a configuration fact, not a
                                    finding. `--json` still always carries
                                    `exact_commits` (possibly `[]`) plus
                                    `exact_commits_note`.
kb memory expand <id> [--kb NAME] [--daemon URL] [--json]
                                    CT-B4: from a highlight-born memory's
                                    one-liner back to the origin passage it
                                    was lifted from. Reads the origin
                                    (kb/artifact/anchor) off the memory's OWN
                                    `kb-source-*` meta tags (written at
                                    highlight time; also surfaced on
                                    census/recall since CT-A1), fetches the origin
                                    artifact's CURRENT source the same way
                                    `kb cat` does, and re-resolves the stored
                                    anchor through kb-comments/1's EXISTING
                                    ladder (`fuzzy_resolve_anchor` — never a
                                    second heuristic). Prints the surrounding
                                    passage on a resolve; an honest "anchor no
                                    longer resolves" line (never a guessed
                                    passage) plus the origin's title on a
                                    miss; "no origin recorded" for an
                                    ordinary (non-highlight-born) memory.
kb memory recalled-by <id> [--kb K] [--daemon URL] [--json]
                                    every session that recalled this memory
                                    (the reverse of the recall ledger, fanned
                                    out across the daemon; read-only)
kb memory flag <id> --reason TEXT [--kb NAME] [--daemon URL] [--json]
                                    CT-C1: the missing in-session correction
                                    verb — an agent that discovers a
                                    recalled memory is WRONG posts an
                                    ordinary `[kb-flag] <reason>` comment
                                    (author claude) through the EXISTING
                                    kb-comments/1 `add` route (no new
                                    storage). --kb omitted searches every
                                    memory-scoped kb for the id, and refuses
                                    when more than one holds it. The comment
                                    gets the tag `tool-<harness>` when the
                                    session says which tool runs it; `kb
                                    memory triage` counts by it. Refuses when
                                    an OPEN flag already exists on this
                                    memory. Surfaces on `kb recall` as
                                    `flagged: true` (display only, never
                                    scored) and on `kb memory triage` as the
                                    TOP-ranked `reason_kind: "flagged"` item.
                                    Resolve via the ordinary comment workflow
                                    (`kb comments resolve`/`reply`) — see
                                    docs/comment-workflow.md. POST
                                    .../review/{id}/comments.
kb model {list,download,set,rm}     manage embedding models
                                    `download <name> [--from TARBALL]`;
                                    `rm <name> [--force]`
kb model set <name> --kb NAME [--in-place]
                                    write the model of one kb to kb.toml. An
                                    indexed kb then needs `kb reindex` (another
                                    width: a new index, docs/self-host.md).
                                    --in-place, daemon stopped, same width:
                                    also takes out all old vectors, wherever
                                    the old model was set, so the next start
                                    embeds everything
kb comments {list,inbox,notes,tags,show,export,resolve,unresolve,add,reply,edit,reanchor,delete,watch,apply,import,verdict,tag,untag,keep,upload,attach}
                                    show, export, apply, import, resolve,
                                    unresolve and add take <kb> <id>
                                    positionally OR --path <file> (resolved
                                    via /lookup). reply, edit, delete,
                                    reanchor, tag, untag, keep and attach take
                                    the comment id first and name the artifact
                                    with --path, or --artifact-id plus --kb;
                                    verdict and upload use the same flags.
                                    list and watch take --path; inbox, notes
                                    and tags are fleet-wide. All talk to the
                                    daemon over HTTP (R6: no .review/ disk
                                    reads). see docs/comment-workflow.md.
                                    list [--all] [--json] [--author] [--user NAME]
                                    [--stale] [--folder]: rows via GET /reviews
                                    inbox [--kb NAME] [--limit N] [--json]:
                                    fleet-wide OPEN comments across every kb,
                                    newest activity first, via GET /api/inbox (Z4)
                                    notes [--kb K] [--tag T]... [--q S]
                                    [--status open|resolved|all] [--json]: your
                                    PRIVATE notes, fleet-wide (GET
                                    /api/review-notes); with `tags`, the only
                                    CLI reads that show a note. Default
                                    --status is all
                                    tags [--json]: the comment-tag index, heaviest
                                    first
                                    show <kb> <id>: full thread (replies+choices)
                                    export <kb> <id> [--format claude|json|md]
                                    [--out-dir DIR] [--embed -o FILE]: v0.19 --embed bakes the
                                    review state into a standalone HTML copy
                                    import <file.html> [--path|--artifact-id]
                                    [--force]: v0.19 read an embedded copy back
                                    into the sidecar (ids/replies preserved)
                                    apply [--path] (--ops-file F | --ops-json S):
                                    v0.19 atomic batch of comment ops in one call
                                    resolve|unresolve <kb> <id> <comment> | --all
                                    add <kb> <id> --body --anchor [--author]
                                    [--page] [--choice-json] [--attach FILE]
                                    [--tag T] [--note]: Claude-Code write path;
                                    --note makes it a private note
                                    reply <comment> --path F --body
                                    [--choice-json] [--attach FILE]: append a
                                    Claude reply (renders live in the SPA)
                                    edit <comment> [--reply R] --body: amend body
                                    reanchor <comment> --anchor SPEC: re-point a
                                    comment's anchor after its target moved (R9)
                                    delete <comment> [--reply R] --yes: remove
                                    verdict <comment|approve|request-changes>
                                    [--note T] | --clear (--path, or
                                    --artifact-id + --kb): the artifact-level
                                    review verdict
                                    tag|untag <comment> --tag T...: add or drop
                                    labels
                                    keep <comment>: queue a memory proposal from
                                    a comment (409 on a private note)
                                    upload <file>... [--json]: stage files and
                                    print their attachment tokens
                                    attach <comment> <file>... [--reply R]
                                    [--json]: attach files to a comment or reply
                                    watch --path <artifact|folder> [--json]
                                    [--once] [--timeout S] [--backlog]:
                                    SSE monitor for new `you` comments,
                                    scoped client-side; drives a /loop
                                    note: a write with no answer before the client
                                    timeout exits 1 saying it may have
                                    landed: check with `show <kb> <id>`
                                    before sending it again (a connect
                                    failure says nothing was sent).
kb atlas recompute --kb NAME        v0.3: UMAP (PCA fallback) + k-means atlas; tails SSE
                                    for atlas.recompute.complete
kb atlas labels|points --kb K [--json]
                                    cluster terms; the full point set
kb atlas field [--kb K] [--json] | field set --file <path|->
   | field diff [--limit 20] [--json]
                                    the operator's hand-placed layout (a JSON
                                    Canvas overlay), replace it from a file or
                                    stdin, and the artifacts where it disagrees
                                    most with the machine layout
kb atlas recluster --kb NAME [--k N] Q5: fast path that re-runs only
                                    k-means on existing coords (no UMAP).
                                    Use to retune cluster count without
                                    paying the O(n²) KNN cost.
kb atlas history|show|prune|backfill W3: the corpus time-lapse. history
   --kb NAME [--frames N]           lists frames (newest first, each
                                    labelled recorded|reconstructed); show
                                    <id> [--align-to ID] prints one frame
                                    Procrustes-aligned against another
                                    (default: the newest); prune --keep N tightens
                                    retention; backfill reconstructs up to
                                    N (<=12) back-dated frames from TODAY's
                                    embeddings over each mtime cut point's
                                    docs — printing the plan first, and
                                    saying "reconstructed", because that is
                                    not recorded history.
kb token {generate,rotate,show,path}
                                    v0.4 A3: bearer-token lifecycle for
                                    self-host. Writes ~/.config/kb/token
                                    mode 0600. `show` prints to stderr;
                                    `show --print` echoes to stdout for shell
                                    capture.
kb token issue <user> [--force] / kb token revoke <user>
                                    v0.34: per-user API tokens. `issue`
                                    appends <user>:sha256:<hex> to
                                    ~/.config/kb/tokens (0600) and prints
                                    the plaintext ONCE; `revoke` removes
                                    the user's lines. Daemon restart to
                                    load. Attribution only — every token
                                    carries the same full authority.
kb whoami [--output json]           v0.34: the caller's resolved identity
                                    + how it resolved (header|token|
                                    legacy|loopback|unauthenticated).
kb users [--output json]            v0.34: configured ∪ observed roster.
kb history [--user NAME] [--kb KB] [--kind open|search|comment|all]
   [--limit N] [--json]             v0.34: recent activity, optionally
                                    filtered to one user's rows.
kb idea add "TITLE" [--body TEXT] [--project NAME]
kb idea list [--project NAME|--all] [--done] [--json]
kb idea show|done|reopen|drop ID
                                    (`kb idea`, `kb tell`, `kb group` and
                                    `kb dispatch` go to `KB_TERM_DAEMON_URL` when
                                    it is set and `--daemon` is not; loopback
                                    only.)
                                    What was proposed for a project and nobody
                                    started yet. `add` writes one down for the
                                    project you are in (its main checkout, also
                                    from a worktree); the same title twice is one
                                    idea. The operator sees them on the Terminals
                                    page under Ideas and starts one with a press;
                                    the agent that gets it reads it with `show`
                                    and closes it with `done`; the next one in line
                                    then has its turn. There is no verb to start one
                                    or to put it in line: the daemon refuses that to
                                    a token.
kb tell "ONE LINE" [--term ID] [--json]
                                    One line to the operator's phone, from an
                                    agent in a kb terminal: for when he asked to
                                    be told, or what he waits for is ready. Once
                                    for each thing, never for progress. It goes to
                                    every device with push messages and onto the
                                    row of the terminal until he has looked there.
                                    The terminal is `KB_TERM_ID` or `--term`; a
                                    session has to run in it. The answer says what
                                    became of it: sent to so many devices, waits
                                    for the end of the quiet hours, or no device
                                    gets messages (it stands on the Terminals page
                                    all the same). Exit 0 in all three; 1 the
                                    daemon was not reached, failed or is too old;
                                    2 usage, no terminal; 3 refused, with the
                                    reason: over 160 characters, more than one
                                    line, looks like a secret, no session there,
                                    more than 6 an hour from one session or 20 in
                                    all. The same line again within 10 minutes is
                                    answered like the first and not sent twice.
kb tell --memories N [--json]       For a timed run, which is in no terminal: so
                                    many memories (1 to 3) wait for an answer on
                                    the Memory page. The daemon has the words; once
                                    an hour at most, and asked again it says what
                                    became of the first. The weekly care uses it
                                    (`plugins/kb-memory/care/`).
kb group [list] [--json]
kb group join "NAME" [--session-id ID] [--json]
kb group new "NAME" [--anyway] [--session-id ID] [--json]
                                    The named groups of terminals on the Terminals
                                    page. A group crosses projects and folders; a
                                    terminal stands in one, or under its project.
                                    `kb group` prints the open ones and, in a kb
                                    terminal, where that one stands and who put it
                                    there. `join` puts the terminal you run in into
                                    an open group; `new` makes one and puts the
                                    terminal in it. An agent does one of the two at
                                    most, only for its own terminal and only while
                                    that has no place; the operator can undo it on
                                    the page, and only the operator moves, renames
                                    and closes. `new` with the name of an open group
                                    joins that one; with almost the name of one it
                                    makes nothing and says which, unless `--anyway`.
                                    One new group for each session, none while 12
                                    are open. A name is one line of 1 to 40 letters,
                                    digits, spaces and `- & . , / ' + ( )`. The
                                    terminal is `KB_TERM_ID`; the session id is sent
                                    only from the flag or the environment, and the
                                    daemon refuses one that is not the session it has
                                    confirmed in that terminal. Exit 0 done, also
                                    when it stood there already; 1 the daemon was not
                                    reached, failed or is too old; 2 usage, no
                                    terminal; 3 refused, with the reason. `--json`
                                    prints the daemon's answer or refusal as it is.
kb secret run ENV=NAME[/FIELD] [ENV=NAME…] -- COMMAND [ARGS]
kb secret new NAME [--replace]
kb secret save NAME [--replace]         (the key on stdin)
kb secret ls
                                    Keys and passwords without showing them
                                    ([secrets.md](secrets.md)). The agent says the
                                    name of an entry in the password manager.
                                    `run` puts the value (FIELD, else `password`)
                                    into the environment of that one program and
                                    shows `[hidden]` where the program prints it;
                                    stdin, exit code and signals are the
                                    program's own. `new` makes 40 random letters
                                    and digits and saves them, `save` takes a key
                                    from stdin; both print only the name, read the
                                    key back to compare it, and leave an entry that
                                    is there alone unless `--replace`. `ls` prints
                                    names and fields. Nothing prints a value, and no
                                    flag does. Set up in `secret.toml`
                                    ([configuration.md](configuration.md#secrettoml-keys-and-passwords));
                                    no daemon is involved. Exit 115 not set up, 116
                                    the login is over, 117 no answer, 118 no such
                                    entry or field (or two of a name), 119 there
                                    already, 125 anything else, 126/127 the program
                                    cannot be started or found.
kb push [--filter EVENTKIND] [--daemon URL]
                                    v0.4 C2: tail /api/events as Claude-
                                    prompt-formatted blocks. Reconnects
                                    with Last-Event-ID + exponential
                                    backoff. Pipe to `claude code -- ...`.
kb pull --from URL --kb NAME --into DIR [--update]
   [--oidc-token-url URL --oidc-client-id ID] [--scope S]
                                    one-shot fetch of every artifact a
                                    remote kb has that DIR lacks, written
                                    as <id>.html for the local watcher.
                                    A file that is there is not compared
                                    (the count says so). --update downloads
                                    those too and rewrites the ones that
                                    differ, local edits included.
                                    Behind an OIDC gate: the two --oidc-*
                                    flags + KB_OIDC_CLIENT_SECRET in the
                                    env; otherwise the local kb token.
                                    A remote list with an id that is not 12
                                    lowercase hex digits refuses the whole
                                    pull; nothing is written
kb events --follow [--types GLOB]…  v0.24 T1: operator tail of /api/events,
   [--kb NAME] [--artifact ID]      one line per event (NDJSON with --json).
   [--json] [--daemon URL]          Same reconnect loop as kb push; --types/
                                    --kb/--artifact filter SERVER-SIDE.
kb tools [--core]                   Emit Claude-prompt-friendly markdown
                                    manifest of every CLI verb. Drop into a
                                    system prompt to teach Claude how to
                                    drive kb. --core prints only the ten
                                    core verbs (daemon, add, search, show,
                                    read, remember, recall, why, comments,
                                    slate), 8 KB or less, for
                                    foreign-harness instruction files.
kb validate <file> [--schema ID]    Check a file against the versioned
   [--json] | --list                protocol registry (schemas/): review
                                    sidecars, kb-list headers, slate ledgers,
                                    proposals, recall markers, kb-code wire
                                    docs. Schema auto-detected. Offline, never
                                    edits. Exit 0 conforms, 1 does not (JSON
                                    pointers listed), 2 unknown schema or
                                    unreadable file. See protocols.md.
kb reader issue --label L --kb a,b [--expires 90d|12w] [--comments]
   [--reads-as USER] [--tokens-dir DIR] [--json]
                                    mint a reader link (offline, edits the token
                                    directory); prints https://<host>/r/<token>/
                                    ONCE - only its SHA-256 is stored. --comments
                                    also lets the holder read and add comments
                                    and replies in
                                    the corpora `[reader] comment_corpora` allows
                                    (refused, exit 2, when none of the token's do).
                                    --reads-as lets the holder see and change what
                                    USER has read (refused, exit 2, when USER is
                                    not in `[reader] reading_users`, or none of
                                    the token's corpora has `reading_progress` on)
kb reader set ID [--comments on|off] [--reads-as USER|off] [--tokens-dir DIR]
                                    change the grants of an issued token
                                    without re-issuing (id or unique prefix; the
                                    daemon applies it within ~5 seconds). Give at
                                    least one; the other stays as it is. Refused
                                    like issue when a grant would have no effect,
                                    and for a revoked or expired token
kb reader list [--json] [--tokens-dir DIR]
                                    id, label, state, expiry, last used, COMMENTS
                                    (write|-), READS AS (user|-),
                                    corpora; never a secret
kb reader revoke ID [--tokens-dir DIR]
                                    revoke by id or unique prefix (idempotent);
                                    the daemon notices within ~5 seconds
kb guest issue --label L --kb a,b [--drop] [--sessions] [--expires 30d|4w] [--tokens-dir DIR] [--json]
                                    mint a guest key (offline, edits the guest
                                    token directory). The key is printed ONCE, on
                                    a line of its own after a setup block that
                                    holds no secret; only its SHA-256 is stored.
                                    Refused (exit 2): a corpus not in
                                    `[guest] corpora`; a memory-scope, session
                                    or terminal-files corpus (no config waives
                                    that); the `/capture` destination unless
                                    `[guest] acknowledge_capture_corpora` lists
                                    it; --drop with `[guest] drops = false`;
                                    --sessions (the key may read the conversation
                                    of the sessions in progress in the projects
                                    of `[guest] session_roots`) with that list
                                    empty;
                                    --expires above `[guest] max_expiry_days`
                                    (hard limit 90); a token directory that is
                                    the reader's, or that holds a record the
                                    daemon would refuse. Notes on stderr: each
                                    hard `[guest]` problem that keeps the
                                    surface from starting, a relative token
                                    directory. `kb reader issue` likewise
                                    refuses the guest's directory.
kb guest list [--json]              id, label, state (live|expired|revoked|
                                    not-yet-valid: a `created` in the future,
                                    which the daemon refuses), expiry, last
                                    used, DROP and SESSIONS (yes|-), corpora;
                                    never a secret. A directory that cannot be read is
                                    an error, a missing one an empty list
kb guest revoke ID                  revoke by id or unique prefix (idempotent);
                                    the daemon notices within ~5 seconds and
                                    stops calls already waiting
kb guest connector [--url U]        print the provider documentation for an
                                    agent platform (base URL: --url, else
                                    `https://<[guest] hostname>`); never a key
kb guest status [--json] [--daemon URL]
                                    what the guest surface is doing, from the
                                    running daemon (`GET /api/guest`): the Host,
                                    the ceiling, each corpus no key can reach
                                    and why, drops on or off, then a warning
                                    only when it is true (an operator
                                    credential reached the guest Host, the key
                                    store is unreadable, the daily allowances
                                    are not built, everything is paused, refused
                                    traffic since the daemon started), then one
                                    block per key, live first: state, expiry,
                                    what it can and cannot reach, last call
                                    ("3m ago", or "no calls since <date>"; never
                                    "online"), the last 24 hours, allowances as
                                    used / cap, networks, pending drops. Exit 0
                                    serving, or off (the daemon answers a
                                    bodiless 404); 1 configured but not serving
                                    (the problems are listed) or the daemon is
                                    unreachable
kb guest log [--acts] [--grant ID] [--verb V] [--status N] [--limit N]
             [--before SEQ] [--json] [--daemon URL]
                                    what guests did, newest first, from
                                    `GET /api/guest/log`: one line per call
                                    (time, key, verb, `kb/doc`, status and code,
                                    size), or with `--acts` per decision (pause,
                                    drop, key change). `--status` is a class
                                    digit 2-5 (calls only); with `--acts`,
                                    `--verb` is the kind of decision. A page
                                    that is not the last ends with the exact
                                    command for the next one (`--before SEQ`);
                                    the log's floor is stated once. A bad
                                    filter is the daemon's 400: its detail,
                                    exit 2. THIS VERB NEVER PRINTS A GUEST'S
                                    QUERY and never sends the `X-Kb-Intent`
                                    header that would make the daemon return it
                                    (a search row says "query: N characters");
                                    there is no flag for it, and `--json` prints
                                    the daemon's answer with every `q` field
                                    removed. The text a guest typed is written
                                    by an outside agent and this command's
                                    output is read by your own agents: read it
                                    on the Guests page
kb guest pause [ID | --all] [--reason TEXT] [--json] [--daemon URL]
                                    stop new calls from one key (the 8-character
                                    id `kb guest list` shows) or every key
                                    (`POST /api/guest/pause`); nothing already
                                    read is recalled. One of ID or `--all` is
                                    required. Prints one line (paused, or
                                    "Already paused.") and the way back:
                                    resuming is on the Guests page. Exit 0
                                    paused or already paused; 1 the daemon
                                    refused it (surface off or not serving,
                                    ledger unreadable) or is unreachable; 2
                                    usage or an unknown key. There is NO
                                    `resume`, `promote` or `restore` verb and no
                                    way to print a drop's text here: widening
                                    access, and reading what a guest wrote,
                                    need the browser session (a recorded parity
                                    exemption)
kb guest drops [--state pending|promoted|rejected|withdrawn] [--grant ID]
               [--limit N] [--before CURSOR] [--json] [--daemon URL]
                                    what guests filed, from
                                    `GET /api/guest/drops`: one line per drop
                                    (id, key name and id, time, size, state;
                                    a promoted one names its corpus and path; a
                                    rejected one shows the operator's reason
                                    and "through the API" when so; a pending
                                    drop of a revoked, expired or not yet
                                    valid key says it). Default `pending`.
                                    When there is more, the exact command for
                                    the next page. It ends with the one way to
                                    act: read and promote on the Guests page.
                                    NEVER sends `X-Kb-Intent` and NEVER prints
                                    a drop's title, note, tags or text: that
                                    is written by an outside agent and this
                                    output is read by your own agents; there
                                    is no flag for it. `--json` is the
                                    daemon's answer with those four keys
                                    removed. Exit 0; 1 the daemon refused it
                                    or is unreachable; 2 a bad filter
kb guest reject ID [--reason TEXT] [--json] [--daemon URL]
                                    reject a pending drop
                                    (`POST /api/guest/drops/{id}/reject`); the
                                    agent can read the reason. Restoring it is
                                    on the Guests page, until its text is
                                    deleted (30 days). Exit 0 rejected; 1 the
                                    drop is not pending, an unfinished promote
                                    left its text in a corpus (the daemon's
                                    message names the file), or the daemon
                                    refused it or is unreachable; 2 usage or
                                    an unknown drop. There is no `promote`,
                                    `restore`, `show` or `body` verb
kb lint [--kb NAME] [--path DIR] [--class C[,C]] [--json] [--limit N]
   [--max-findings N] [--advisory] [--include-skipped]
                                    deterministic structural check of one kb's
                                    source folder; offline (kb.toml + files,
                                    no daemon, no index, no LLM). Classes:
                                    dead-link (relative href/src/poster and
                                    srcset candidates in HTML, link and image
                                    targets in Markdown that do not
                                    exist; schemes, //, /abs, #frag, ?query
                                    and template placeholders ignored,
                                    #frag/?query stripped), not-indexed (the
                                    target exists but skip_patterns exclude
                                    it, or it is an indexable file outside the
                                    source root), missing-meta (HTML without
                                    kb-category or kb-tags), duplicate-id
                                    (one finding per extra use in one HTML
                                    file). Lints only files the kb indexes
                                    unless --include-skipped. Human summary =
                                    count per class + first --limit (10)
                                    findings; --json lists every finding
                                    (class, file, line, target). HTML lines
                                    are best effort, Markdown exact. Not
                                    checked: `data`, `action`, CSS url(), and
                                    cells beyond a table's header width
                                    (GFM drops them). CI recipe: `--class
                                    dead-link,duplicate-id`, since not-indexed
                                    also counts intentional links into
                                    skipped folders. Per-file
                                    `kb exclude` state lives in the daemon's
                                    sqlite and is not seen. Exit 0 clean or
                                    total <= --max-findings (default 0) or
                                    --advisory, 1 findings over the ceiling,
                                    2 usage or run error (unknown kb/class,
                                    bad --path, unreadable config, missing
                                    source folder).
kb fleet status [--json]            v0.24 T1: health sweep across every
                                    daemons.toml entry — identity (version/
                                    build/uptime) + per-kb docs and open
                                    errors. Unreachable daemons are report
                                    rows, not failures.
kb fleet init --daemon NAME=URL... [--force]
                                    write the address book
                                    `~/.config/kb/daemons.toml` (or
                                    `$KB_DAEMONS_FILE`); refuses to overwrite
                                    unless --force
kb fleet doctor                     probe each daemon's `/healthz`; prints `ok`
                                    or `fail` per name
kb fleet replicate --kb NAME        Q4: cross-daemon coverage report.
   [--src NAME] [--copy-to DIR]     Reads daemons.toml, diffs each
                                    daemon's artifact ids. --copy-to
                                    downloads missing-anywhere artifacts
                                    into a local dir (rsync-friendly).
                                    A daemon that lists an id that is not
                                    12 lowercase hex digits stops the run

— Artifact access & authoring —
kb find <input> [--kb NAME] [--json] resolve a 12-hex id, source-relative
                                    path, or unique filename to an id via
                                    /lookup. Exit 1 (ambiguous) / 2 (none).
                                    Composes: `kb find atlas.html | xargs kb cat`
kb get <id-or-path> --kb NAME [--format json|md|html|text] [--no-record] [--daemon URL]
                                    v0.4 D2: single-artifact lookup;
                                    --format html via /api/kb/{kb}/artifact/{id};
                                    --format text = the body as readable plain
                                    text, HTML and Markdown sources alike
                                    (headings, lists, table cells, link labels
                                    kept; script, style and the kb-prompt
                                    template dropped; images and inline SVG
                                    become a marker: [image omitted], [figure
                                    omitted]; --format md is metadata
                                    only). Takes an id, a source-relative path
                                    or a unique filename, like kb download
kb cat <id-or-path> [--kb NAME] [--offline] [--no-record | --record]
                                    dump artifact HTML to stdout; same targets
                                    as kb get (--offline: id or full
                                    source-relative path). A daemon-served
                                    read adds a `history` row; --no-record
                                    skips it, --record also records an
                                    offline read (errors when no daemon is
                                    reachable)
kb prompt <id|path> [--kb NAME] [--raw | --json] [--daemon URL]
                                    an artifact's stored generation prompt
                                    (its kb-prompt template bundle,
                                    8 KiB-capped at index time). --raw
                                    prints only the text; a remote daemon
                                    whose kb strips it says `stripped`
kb read <id> [--kb NAME] [--offline] [--no-record | --record]
                                    open the artifact in $BROWSER; the
                                    history flags are `kb cat`'s
kb related <id|path> [--kb NAME] [--depth N] [--json] [--daemon URL]
                                    v0.4 D2: cross-artifact link graph
                                    (uses v0.3 F2 graph endpoint)
kb similar <id|path> [--kb NAME] [--limit N] [--json] [--daemon URL]
                                    embedding-space nearest neighbours
                                    (default 8, max 24), unlike kb
                                    related's link graph
kb new --template <path|name> --title T [--out PATH] [--var k=v ...] [--kb NAME]
                                    scaffold an HTML artifact from a
                                    template; substitutes {{title}} {{date}}
                                    {{slug}} {{key}}. Name resolves against
                                    [kb.<name>.templates] in kb.toml
kb index-page --kb NAME [--filter k=v] [--group-by FIELD] [--out PATH]
   [--template PATH] [--limit N] [--title T] [--daemon URL]
                                    generate a self-contained HTML index of
                                    a kb (replaces hand-maintained INDEX.md);
                                    group by kb-status|kb-category|kb-severity

— Index maintenance & ops —
kb reindex [--kb NAME] [--daemon URL] [--json] [--re-embed] [--accept-deletes]
                                    force a re-walk + re-emit watch.modify
                                    for every HTML file (bypasses hash dedup).
                                    Stored vectors are REUSED when the file's
                                    bytes hash (or, for a changed file, the
                                    part of its parsed body the model reads,
                                    and each unchanged passage) and the embedder
                                    model/dim match: unchanged bytes keep
                                    their vectors even if the embed-input
                                    text would now differ, so after a
                                    parser / digest / embed-recipe change a
                                    plain reindex rebuilds the BM25 columns
                                    but keeps the old vectors. After such a
                                    change run with --re-embed (sends
                                    re_embed=true; costs one embed per doc).
                                    After a change of model a plain reindex is
                                    enough: it embeds what is not from the
                                    model in use, and goes on where it was
                                    when it is run again.
                                    Also removes the documents of deleted
                                    files. When the source folder is empty, or
                                    more files are missing at once than are
                                    left (more than 10, or at least 3 if no
                                    indexed document has its file left), they
                                    are kept until the files are back or you
                                    confirm with --accept-deletes (sends
                                    accept_deletes=true): one run that deletes
                                    them with their comments, attachments and
                                    reading history. A missing folder is an
                                    error
kb compact [--kb NAME] [--json] [--daemon URL]
                                    lance maintenance: merge small
                                    fragments, rebuild indices, prune old
                                    manifest versions. Synchronous. The
                                    daemon also runs it by itself on a
                                    fragmented kb; after a pass that merged
                                    nothing it waits an hour, or until the
                                    fragment count has moved by 32
kb exclude <target> [--kb NAME] [--rm] [--list] [--note TEXT] [--json]
                                    v0.24 X3: per-file index exclusion.
                                    Excluded = dropped from the index but
                                    comments + reading history survive;
                                    --rm re-includes (immediate reindex,
                                    comments re-anchor); --list shows the
                                    table. Path-shaped unindexed targets
                                    are excluded verbatim (pre-emptive)
kb pause [--kb NAME] [--json]       stop a source's ingest until `kb resume`
kb resume [--kb NAME] [--json]      (v0.24 D6: paused is now enforced at
                                    the ingest gate — stale by design). A
                                    write into a paused corpus is saved but not
                                    searchable until resume, and says so
kb backup <kb> [--out PATH]         consistent tar.gz snapshot of a kb's state
                                    (sqlite via VACUUM INTO + validated lance +
                                    .review + .attachments + .proposals);
                                    → <state>/exports/<kb>-<ts>.tar.gz,
                                    readable by its owner only (0600). The
                                    tarball also carries the daemon-wide state
                                    (`slates/`, `term-prompts/`,
                                    `term-commands.json`,
                                    `term-launches.json`, `term-looked.json`,
                                    `term-rules.json`, `ideas.json`,
                                    `groups.json`, `term-order.json`, `session-links.jsonl`, `session-names.json`,
                                    `ebooks.json`, `dispatch/`,
                                    `saved-queries.json`, `memory-policy.json`,
                                    `tombstone-era.json`); `--all` packs it
                                    once, in one kb's tarball. Reader links are
                                    not in a backup
kb backup --all                     one tarball per kb (loopback daemon only);
                                    {dest} becomes remote_dest/<tarball name>
kb restore <tarball> --kb NAME [--force]
                                    unpack a backup into the kb's state dir;
                                    stop the daemon first; --force replaces a
                                    non-empty state, only after the whole
                                    tarball was checked and unpacked. A tarball
                                    with a link, a path outside the kb or a
                                    wrong checksum is refused and changes nothing.
                                    A daemon-wide member is put back only when
                                    the destination lacks it; --force never
                                    replaces one
kb reset --kb NAME [--yes] [--all] [--force]
                                    wipe a kb's index state (Lance + SQLite);
                                    keeps .review/ unless --all; refuses while
                                    the daemon is up unless --force

— Testing & evaluation —
kb synth --out DIR [--docs N] [--seed S]
                                    generate a deterministic synthetic corpus
                                    for stress-testing (same seed = same bytes)
kb bench {init,discover,run}        retrieval-quality bake-off: scaffold a
                                    queries.jsonl, discover relevant ids, then
                                    compute Recall@k / MRR / nDCG per (kb × mode)
                                    init --corpus DIR --output F [--n 40] [--seed S]
                                    (refuses an existing F); discover --kb K
                                    -q Q [--limit 20] [--mode hybrid]
                                    [--daemon URL]; run --queries F --kbs a,b
                                    [--modes hybrid,semantic] [--k 1 --k 5
                                    --k 10] [--output F] [--json F]
                                    [--baseline F]
kb bench recall --fixture F --daemon URL --clock T [--project SLUG]
                                    memory-recall POLICY bench (internal policy
                                    validation, not a leaderboard). For each
                                    JSONL row (id, query, optional chronological
                                    `context` [{role human|assistant, text}],
                                    `labels` {memory id or kb:id -> 0|1|2,
                                    unlisted = 0}, class legacy|real|null|
                                    trivial, language tag, split dev|heldout;
                                    strict, errors name the line) it calls the
                                    daemon's recall route twice, for the bare
                                    prompt and for the SG-Q2 composed query:
                                    the SHIPPED request (what the hook's `kb
                                    recall` sends: --inject-k limit, floor ON,
                                    the auto scope params) and the POOL request
                                    (no_floor, limit 50, same scope params).
                                    Scope params come from the CLI's own
                                    auto-scope resolution for --project SLUG
                                    (or a row's optional `project`; absent =
                                    no repo); the report header names both
                                    requests' parameters. --daemon is required
                                    and is meant to be a THROWAWAY daemon over a
                                    frozen copy of the memory corpora. Arms:
                                    `shipped` (the shipped request's own
                                    order), `shipped-pool` (route order over
                                    the pool; NOT the deployed policy, kept to
                                    show drift), then computed locally from the
                                    pool: `content` (retrieval rank),
                                    `ce` (cross-encoder logit on title + full
                                    body, x bounded salience/decay multipliers,
                                    logit floor; --ce-salience-coef,
                                    --ce-decay-coef, --ce-floor,
                                    --reranker-model, --body-chars),
                                    `cosine-floor` (route order without the
                                    memories that are no text match and whose
                                    cosine similarity is below
                                    --similarity-floor, default 0.5: what
                                    `[memory] min_similarity` would drop) and
                                    `arm-agreement` (route order, only what the
                                    text and the vector search both found). The
                                    last two need `vector_distance` and
                                    `text_match` on the hits; an older daemon
                                    sends neither and they are reported as
                                    skipped. --clock
                                    (unix or RFC 3339) pins the decay clock. ce
                                    spawns the kb-embedder sidecar (kb links no
                                    ONNX); a missing binary reports ce as
                                    skipped, not failed (--skip-ce forces it).
                                    Per arm and per all/class/language stratum:
                                    recall@5, MRR (rows with a grade-2 label),
                                    pool recall@50, injected and off-topic
                                    injections per prompt (--inject-k, default
                                    5), false-injection rate on null+trivial
                                    with a Wilson 95% upper bound, a paired
                                    win/loss/tie table vs shipped, and rerank
                                    p50/p95 plus sidecar cold start. --split
                                    dev|heldout restricts scoring; --sweep
                                    prints the ce floor operating curve on the
                                    dev split (--sweep-from/-to/-step,
                                    --sweep-form); the curve of `cosine-floor`
                                    over eight values from 0.3 to 0.8, on the
                                    dev rows too, is always in the report.
                                    Output: Markdown (--output,
                                    else stdout) and JSON (--json), AGGREGATES
                                    BY CONSTRUCTION: the report types hold no
                                    per-row data (no row id, query, memory id
                                    or title; strata are class=/lang= only).
                                    As a sanity net the writer runs a
                                    verbatim-run check over prompts, context
                                    turns, memory titles/bodies and memory ids
                                    and refuses (writing nothing) on a hit; it
                                    is not a semantic scrubber. The report records the daemon
                                    build sha, fixture hash, clock, pool cap and
                                    reranker model.
kb bench run --federated            also score a federated cell per mode (report kb
                                    label `*`): `scope=all`, no `kb=`. `relevant`
                                    entries may be `kb:id` (exact (kb,id) match;
                                    ids collide across corpora) or a bare id (id
                                    alone, any kb; a stderr note flags this in
                                    the federated cell). A `kb:id` label also
                                    works in a single-kb cell (the cell's kb
                                    stands in for the hit's). Old queries.jsonl and old
                                    `--baseline` reports load unchanged
                                    A/B recipe for a cross-corpus ranking change:
                                    run the pre-change binary with
                                    `--federated --json base.json`, then the new
                                    binary with `--federated --baseline base.json`; the
                                    `*` rows carry the signed Δ. Rule: ship if the
                                    federated MRR Δ is >= 0 on a multi-corpus set
kb sessions capture --transcript FILE [--session-id ID] [--cwd DIR] [--out DIR] [--json] [--allow-oversized]
                                       Build a session capture artifact from a transcript file — the Rust engine `kb-capture.sh` shells out to (W0.4). Resolves each detected git commit sha before writing. Counts the agents of the session's workflows, without their text; a file that did not change is not read again (`workflow_agents`, `workflow_agents_waiting` and `workflow_agents_read` in `--json`). `--replay-spool` (v0.44 X6) lands the transcripts a failed hook capture parked in the private spool (`$KB_CAPTURE_SPOOL`, else `$XDG_CACHE_HOME/kb/capture-spool`) through this same scrubbed path and deletes them. Each lands in the corpus its failed capture was for; `--out` is only for items that record none. `--stamp YYYYMMDDTHHMMSSZ` (v0.45) names a NEW capture with the session's true start time (ignored when an existing capture is reused). Every harness adapter (codex, opencode, omp, grok) now captures through this verb and spools on failure. `--transcript` is required unless `--replay-spool`; `--cwd` defaults to the transcript's own modal cwd; a transcript over 48 MiB is refused unless `--allow-oversized`. Filesystem-only: never talks to the daemon. A new capture is readable by its owner only (0600); set `KB_CAPTURE_MODE` (octal, such as `0640`) when the daemon runs as another user. A background-task output named in the transcript is included only when the file belongs to that session
kb sessions scrub                      v0.44 F7b — secrets-only scrub filter, JSONL stdin → stdout (the floor `capture` and `import claude-history` apply). (Until v0.45 the codex/opencode adapters piped their translated transcript through it; they now hand it to `kb sessions capture`, which applies the same floor.)
kb sessions segment-plan --source <omp.jsonl> --state <file> [--target-bytes N] [--adapter-ver S] [--emit K] [--print-chain] [--no-write] [--keep-left] [--harness omp|claude]
                                    v0.46 SEG-B — the planner for segmented capture of a long omp session (the omp capture adapter's segmented mode reads it: `plugins/kb-memory/hooks/README.md`, off by default behind `KB_CAPTURE_SEGMENTS=1` or the `kb/capture-segments` flag file). Streams the source once (one line at a time, no slurp), resolves the leaf chain with the omp adapter's own TRANSLATE rules (non-title entries; first backward match wins; a null cursor stops the walk; the last `reset_boundary` cuts everything at or before it) and cuts it into ordered parts of `--target-bytes` raw bytes (default 16 MiB, or `$KB_CAPTURE_SEGMENT_BYTES`). A cut is legal only before a user message TRANSLATE would emit (the exact jq predicate: the text parts joined with `\n` are non-empty, so two empty text parts count and one does not); a tool call never straddles a cut because omp records no user message between a call and its result, and a call still unanswered at a user message (interrupt/abort) was abandoned and blocks nothing; inside the `[target/2, target]` window a cut that follows a compaction is preferred, else the last legal one; else the first legal cut within `2*target`; past `2*target` a hard cut at any entry boundary. A cut is only DECIDED once the lines it needs have been seen, so a frozen part never changes while the leaf only grows; the open remainder is the live tail. `--state` is a derived checkpoint (the compact per-line index plus the frozen parts), validated on every run (file size, index checksum, sha of the 4 KiB window before `indexed_bytes`, first-line hash, `--adapter-ver`) and rebuilt by re-streaming the source when any check fails; deleting it costs only a rebuild. Prints one `segment-plan/1` JSON document: `session_id`, `cwd`, `title` (the freshest title slot), `dmodel` (the last live `model_change`, else `"omp"`), `target_bytes`, `source{size,indexed_bytes,lines_indexed}`, `checkpoint{status: absent|valid|rebuilt, reason, scanned_bytes}`, `chain{entries,bytes}`, `parts[{idx (1-based), state: frozen|live, reused, first_id, last_id, n_entries, start_offset, end_offset, bytes, cut: compaction|user|user-late|hard|tail, dmodel (the last `model_change` at or before the part's first entry, else `"omp"`: the value to translate THAT part with, stable under appends)}]`, `divergence` (null, or `{first_mismatch_part, reason, stored_last_id}` when a stored frozen part no longer matches the chain: a rewind behind a frozen boundary, `/clear`, or a changed target; `reused` is false from the first mismatch on), `orphans` (part indexes the previous plan had beyond the new count, for the adapter to delete through kb's own delete path) and, with `--print-chain`, `chain_ids`. `--emit K` prints instead the raw source lines of part K: the session header and title slot first, then the part's chain lines in file order, ready to pipe into TRANSLATE. A final line with no newline that still parses is planned over but never persisted. `--keep-left` (omp only; what the capture adapter asks for) plans over every entry after the last on-chain `/clear` in FILE order, the ones off the leaf chain included, so a go-back across a frozen part leaves that part as it is; `chain` gains `left_behind`, and `--emit K` starts with one line `{"type":"kb-left-behind","left":{"<n>":"<parted after>"|null},"earlier":[ids]}`: `left` counts the emitted non-title lines from 0, `earlier` (the last part only, when a message of the session is left behind) names the messages left behind in the parts before it. When the chain does not reach the first entry nothing beside it is kept. Filesystem-only; never talks to the daemon. `--harness claude` (CAPSEG, default `omp`) plans a Claude Code transcript instead: BYTE-CONTIGUOUS slices of the file (they concatenate back to it exactly), cut only before a human prompt on the live `parentUuid` chain, never between a tool call and its result (a result closes its call also when it is off the chain, as those of parallel calls are) and never by a hard cut: with no legal cut within `2*target` it takes the next one if the part stays under three targets (`cut: user-far`), else the last one below `target/2` (`user-early`), else the next one at any size. A frozen part of the checkpoint of at most three targets is kept while the cut behind it is still legal and the target is the same, even where these rules would cut elsewhere, so deleting the checkpoint of a Claude session can move its cuts; the same `segment-plan/1` envelope plus `"harness":"claude"`, `--emit K` prints slice K verbatim (no header), and each part carries `first_ts` so the adapter can place subagent sidecars. The Claude adapter is `kb-capture.sh` (`KB_CAPTURE_CLAUDE_SEGMENTS`).
kb sessions drop-part --session-id <raw>-p<NN> --segment-of <raw> [--out DIR] [--json]
                                    v0.46 SEG-PR2 — remove ONE continuation part (NN >= 2) of a segmented omp session from the sessions corpus, so the daemon's own delete cascade (the watcher sees the file leave) clears its index rows, sidecars and comments. Finds the capture the way the writer does and removes it only when it is VERIFIED to be that part (its embedded `sessionId` is `--session-id` and its `segmentOf` is `--segment-of`); part 1, a plain session or any unverified file is refused (non-zero exit, file kept). Idempotent: nothing found is success. The omp adapter calls it when a rewind/fork or `/clear` behind a frozen boundary orphans parts; the adapter itself never removes corpus files. `--json` prints `{session_id, dropped, refused}`. Filesystem-only
kb sessions rescrub [--dir D] [--apply|--dry-run] [--json]  v0.44 F7b — re-scrub captures already on disk across every lane (transcript, structured digest blocks incl. the commits block, sidecar text). Dry run by default (per-lane counts, writes nothing; `--dry-run` spells that out and conflicts with `--apply`); `--apply` atomically rewrites only the affected captures, keeping each file's permission bits; idempotent (a second run, dry or `--apply`, reports and rewrites 0 captures; v0.49 RI fixed v0.48 re-matching its own `[masked]` marker); re-run it (dry run, then `--apply`) after a scrubber upgrade such as v0.48 SCR, which added secrets split by JSON-escaped newlines (`password:\n  value`, `Bearer\n<token>`, `KEY=\<nl> value`) and multi-line PEM private keys, or the later one that added cloud secret keys (`aws_secret_access_key = …`, `"SecretAccessKey"`, `AccountKey=`), `ASIA…` key ids, URL passwords (`scheme://user:password@host`), `Basic` and `Cookie` headers, `.netrc` logins, quoted passwords with punctuation, and the prefixed tokens of GitLab, npm, Hugging Face, Stripe, SendGrid, DigitalOcean, Slack apps and webhooks, and Google OAuth, or the later one that added passwords as people write them (`la password è …`, `the password is …`, a short `password: …`, `chiave: …`, `--password …`, `curl -u user:…`, `?key=…` in a URL; a password that is a plain word, as in `the password is swordfish`, is not found). A kb daemon token on its own is 64 hex characters, which nothing tells apart from a SHA-256, so it is only redacted behind a label, a `Bearer` or an env name. `kb doctor --hooks` (check `capture-scrub`) prints the same per-harness, per-lane data-at-rest table for `$KB_SESSIONS_DIR`, but audits only the newest 500 captures by mtime (it reads and regex-scrubs every lane of each one, so an unbounded walk is minutes of IO on a large corpus); the line names the sample (`500 newest of N`), `KB_DOCTOR_SCRUB_LIMIT=<n>` changes the cap and `0` audits all, and `rescrub` (dry run) is always the exact full count. FXDOCTOR: the audit is also bounded to a 5 s wall budget (`KB_DOCTOR_SCRUB_BUDGET_SECS`, `0` = none) and skips captures over 2 MiB (`KB_DOCTOR_SCRUB_MAX_FILE_MB`, `0` = none); whatever those leave out is counted on the line as `[PARTIAL: …]`, never silent
kb sessions list [--limit N] [--json] List captured sessions newest-first. Filters: --project, --substance (trivial|routine|substantive), --harness (claude|codex|opencode|grok|omp), --folder, --since (unix|YYYY-MM-DD|<N>d|<N>h), v0.46 `--collapse logical` (one row per segmented session: its last part; default lists every part with a `[part k/N]` chip). A run that says which session started it is marked `[started by an agent]`, any other session with at most one request `[short, 1 request]`, the rule of the Worklog's short runs. v0.44 F10 `--undistilled` is the distill-debt queue (committed, no memory, not trivial; `/kb-distill --pending` works through it)
kb sessions coverage [--days N] [--json]  v0.44 F10 — recall-hook coverage per harness, over main sessions (subagent captures are counted apart, in their own column; `kb doctor --hooks` does the same): user turns vs turns where a memory injection landed vs serves that never landed (GET /api/sessions/recall-coverage). A floor, not a target
kb sessions distilled <sid> [--note TEXT] [--slate SLUG]  v0.44 F10 — idempotently close the session's slate distill ask (`Distill session <sid>?`, ref `session:<sid>`) with `done` (the daemon decides what is open under its per-slate lock, so concurrent runs post exactly one); no open ask is a no-op
kb inbox [--limit N] [--json] [--daemon URL]
                                    what needs you right now, one lane each, in a
                                    fixed order: blocked live sessions, dispatch
                                    cards waiting for your tap, comments for you,
                                    slate asks to you, memory proposals, pending
                                    guest drops. Inside a lane the oldest wait
                                    comes first and every line ends with a
                                    command or link; nothing is ranked across
                                    lanes. A comment is for you when the agent
                                    wrote it and nobody has replied, or when it
                                    came through a reader link; the other open
                                    comments are one count line. A slate ask
                                    links to its board: an agent reading this
                                    relays it and does not answer as you. A
                                    proposal and a guest drop link to their page
                                    too: approving or rejecting is yours. With
                                    --daemon, the printed commands carry it. --limit is per lane
                                    (default 5), the rest are counted as
                                    "N more". A lane that is off, refused or
                                    failed is named as "not checked", never
                                    shown as empty; where the daemon serves only
                                    part of a list, the lane says so. A drop's
                                    title, note and tags are never printed.
                                    Reads only, no terminal-tier route; exit 0
                                    once the daemon is reached. GET /api/inbox,
                                    /api/sessions/live-status?blocked=1,
                                    /api/dispatch, /api/slates, /api/proposals,
                                    /api/guest/drops. For one day in review
                                    rather than now, see `kb changes`.
kb chores [--json] [--line]            v0.44 F10 — one derived agenda of due agent-layer upkeep (distill queue, slate tidy/rotate/hand, memory triage, resurface, a paused memory corpus (`paused-memory`, named with its `kb resume`; never resumed for you), hook state files `kb doctor --hooks --fix` would remove (`--line` leaves the capture lock directory out of that count), an aged `weekly-review` note, CLI/daemon build skew), one `chore → skill (why)` line each. `--line` prints a single counts-only line, at most once per UTC day, and prints nothing (exit 0) when nothing is due or the daemon is down; `kb-wake.sh` appends it to the SessionStart context. The line reads its own stamps first: after a shown line it asks the daemon nothing until the next UTC day, and after a "nothing is due" answer nothing for an hour in the same directory. It skips the whole-fleet notes read (no weekly-note chore there) and names a lane that has not answered within about 2 seconds, or that failed (a 5xx, a cut connection), as `not checked` instead of hiding it; such an answer never counts as "nothing is due". A lane that is off for good is not named: a route or permission the daemon does not have (a 4xx), or `resurface` without exactly one kb. A daemon that stops answering altogether is silent, like one that is down. It names `cli-skew` (CLI build vs daemon build) unless `KB_SKEW_SHOWN=1` is set, which `kb-wake.sh` does when it just printed its own, different, CLI-older-than-hooks notice. Pull-only; schedules and stores nothing
kb sessions folders                    List the folders (working directories) sessions ran in, with counts
kb sessions backfill-project-key [--apply] [--daemon URL]
                                    fill NULL `project_key` from the row's
                                    repo_root or cwd; a dry run unless --apply
kb sessions backfill-tree [--apply] [--links] [--sessions-dir DIR] [--batch N]
                                    V0047 — walk the host omp sessions tree (`~/.omp/agent/sessions`) and fill NULL lineage columns (`parent_session_id`, `root_session_id`, `project_slug`) on omp rows through the daemon (`POST /api/sessions/backfill-tree`). Dry-run by default (prints `would_change=<n> changed=<n> unmatched=<n>` — rows; rows; items); `--apply` writes. Never overwrites a non-NULL value. Requires a running daemon (no offline path).
                                    `--links` does something else: it reads every saved session once for which session it came from (another way, a step back, a copy of a side question), by what the tools wrote in the files and by the messages two of them share, and prints one line for each. Two that only began alike are not linked. Dry-run by default; `--apply` writes, a second run changes nothing
kb sessions relink-files [--apply] [--daemon URL]
                                    recompute which document every stored session file leads to; run it once after `[host_paths]` or the folder of a corpus changed (new captures are linked by themselves). Dry-run by default: prints `would_change=<n> changed=<n> scanned=<n>`, then per corpus how many rows are newly linked, how many of those files exist on disk and how many lose their link, then the corpora no session file leads to. `--apply` writes; a second run changes nothing. Requires a running daemon (no offline path)
kb sessions rollup [--folder] [--project] [--substance] [--limit N]
                                       R9 — top research queries per project folder (or overall)
kb sessions funnel [--folder] [--project] [--substance]
                                       R9 — the activity funnel: searched → opened → edited → committed → commented
kb sessions ledger [--project] [--days]
                                    W6 — one project's sessions/commits/decisions/research grouped by UTC day (default 7, max 31)
kb sessions search <q> [--limit N] [--folder] [--project] [--substance] [--harness] [--json]
                                    Search sessions by keyword (title / first prompt / folder)
kb sessions of <id|path> [--kb NAME]   Who wrote this artifact (first line), then every session that touched it, and how
kb sessions commit-map [--since UNIX] [--offset] [--limit]
                                    Flat bulk commit↔session feed, offset-paginated
kb sessions by-job <ulid>              W4/R8 — the grokclaude job join: every Claude Code session whose transcript invoked this job. Scopes: driver (invoked) or child (job's own capture)
kb sessions by-commit <sha> [--json]   W0.6 — the sha→session reverse lookup (>= 7 hex chars)
kb sessions recover <id> [--chain | --saved-copy] [--out FILE]
                                    v0.46 — the decoded transcript JSONL (`GET /{id}/raw`); `--chain` concatenates every part of a segmented session in order (continuation parts drop only their own adapter-meta header line). `--saved-copy` writes the copy kb keeps on this machine of a session omp stopped saving to its own file, in omp's own format: quit that omp, then `omp --resume FILE` opens it with everything in it. It needs no daemon and never writes over an existing file (`kb doctor --hooks` lists the sessions; "When omp stops saving a session" in the hooks README says what happened)
kb sessions read <id> [--json] [--live] [--follow]
                                    [--full|--tail N] [--turn A..B] [--grep PAT]
                                    Interpreted terminal transcript reader (header + turns + footer). Also [--context N] [--raw] [--width N] [--no-color]. `--live`/`--follow` read the harness's transcript file directly (`[sessions] live_transcripts_dir`), no daemon needed; `--follow` polls it every 750 ms and implies `--live`; exit 2 when the session is not live
                                    INSTEAD OF AN ID, `read`, `show`, `brief` and `handoff` take the id or the address of a kb terminal the session ran in (`https://kb.example.com/terminals/<id>`). The daemon the command talks to is asked, never the host in the address. The last active session of that terminal is taken, one-shot runs (`claude -p`, `codex exec`, `omp -p`) only when there is no other; stderr names it and lists the others. A session that has the id itself wins. Known only for sessions whose hooks saved the terminal with a capture: not before the first capture, not for one captured by an older kb, not for grok; a session resumed in another terminal is found by that one from its next capture on
kb sessions card <id> [--json] [--daemon URL]
                                    A3 — the daemon-rendered session card (`kb-session-card/1`). Prints the daemon's `text` verbatim; the CLI NEVER renders card lanes of its own (the slate-digest precedent). `--json` prints the whole card object. No daemon → a clear error; a missing session → the not-found error other `kb sessions` verbs use. A session heard only from live beats (no capture yet) prints a short live-only card whose `text` says `capture: pending`, never empty lanes as facts (`--json` carries `capture_pending: true`)
kb sessions brief <id|prefix> [--budget N] [--json] [--daemon URL]
                                    BRIEF13 — the daemon-rendered session brief (`kb-session-brief/1`): a deterministic, budgeted (default 4000 chars, clamped 500..32000), quote-only summary — did / decided / open / closed / lineage / live / pointers — scoped to the newest capture and chain-aware. Prints the daemon's `text` verbatim; the CLI NEVER renders a brief of its own. `--json` prints the whole object (every list carries `<lane>_total` / `<lane>_truncated`, plus `budget_exceeded`). The id may be a unique prefix of at least 6 chars, resolved by the daemon; an ambiguous prefix prints the candidates and exits non-zero; a missing session → the not-found error other `kb sessions` verbs use. Derived per request, surfaced, never scored
kb sessions status [--local] [--json] [--no-color]
                                    [--state S,…] [--project P] [--harness H]
                                    [--limit N] [--root DIR] [--daemon URL]
                                    LSC-1/2/5 — live-sessions cockpit snapshot: who holds the ball,
                                    right now, grouped into IN PROGRESS / WAITING ON YOU /
                                    RESUMING ON THEIR OWN (waiting rows whose harness reported
                                    background agents still running; AH7) / FINISHED·COLD. Default = daemon-backed (`GET
                                    /api/sessions/live-status`); `--local` is the direct-disk twin,
                                    zero daemon, fanned out across
                                    claude/codex/opencode/grok (omp sessions appear only in the
                                    daemon-backed view; `--root` overrides only the Claude Code
                                    root). `--state` is csv over
                                    working/stalled/waiting/cold/finished/presumed_ended. No
                                    `--watch`: pipe `kb events --follow --types session.state --json`
                                    for a live stream instead. A row blocked on a permission prompt or a question
                                    reads `needs you: permission: <tool>` (else `needs you:
                                    <reason>`, else `needs you`) in the why column. A quiet
                                    agent-held row also names the last tool it started
                                    (`stalled? · last: Bash 38m`; started, not running; Claude only).
                                    GLANCE1 — prints the daemon's NAME (its one ladder: native title, kb title,
                                    first prompt, `<project> · <id8>`) and, for a blocked row, the pending request
                                    on an indented `request:` line (kind, question or summary, options). `--json`
                                    includes `name`, `name_source`, `request`.
                                    See docs/live-sessions.md.
kb sessions needs [--projects] [--groups] [--follow] [--json] [--daemon URL]
                                    One status line for a bar or a script: how
                                    many sessions wait for you (they ask
                                    something), how many work, and since when the
                                    longest one waits. --json prints one line of
                                    `kb-needs/1`, --projects adds the names of the
                                    projects where somebody waits, --groups the
                                    named groups (id and name) where somebody
                                    waits in a kb terminal, --follow stays
                                    and prints a new line only on a change, also
                                    through a restart of kb. Never a title, a
                                    question or a path. Exit 0 nobody waits, 3
                                    somebody waits, 1 nobody can say (no answer, or
                                    kb has just started and cannot know it yet:
                                    `not_known`), 2 usage.
                                    Counted from live-status, no route of its own.
                                    Recipes for a desktop: docs/desktop.md
kb sessions show <id> [--json] [--section a,b,..]
                                    Single session detail + memories + artifacts + decisions + effort. OL IDEA3 — a
                                    `checked   <phrase>` line (and `$ <command>`) after `closed`, a `not named` line
                                    (edits the closing text never names), a `commit    none detected in this session`
                                    line, and a `checks (N of total)` block (each check before/after the last edit).
                                    `--section checks` prints only those lines; with `--json` it returns
                                    `{evidence, checks, unnamed_edits, unnamed_edits_total}` (no extra fetch).
                                    A capture that predates V0046 prints `checked   not extracted for this capture
                                    (predates it; kb reindex <kb> fills it)`. Surfaced, never scored
kb sessions replay <id> [--artifact ID] [--from-seq N] [--limit N] [--json]
                                       Replay beat by beat on the transcript's clock: prompts, reads/edits/writes, searches, commits, decisions
kb sessions resume <id> [--json]       Resume-context block (goal + branch + edited files + decisions); OL IDEA3 adds `Checks: <phrase>` + `  $ <command>` and `Not committed: no commit detected in this session` before `Resume:`
kb sessions export <id> [--from DIR] [--out FILE] [--scrub] [--scrub-paths] [--scrub-entropy] [--yes] [--json]
                                    Offline: bundle a session as a portable `<sid>.kbsession.zip` (0600); DIR defaults to `KB_SESSIONS_DIR`. `--scrub*` redact before bundling; `--yes` is needed for a non-interactive redacted bundle
kb sessions rehydrate <bundle> [--cwd DIR] [--dry-run] [--force]
                                       Place a bundle's transcript under `~/.claude/projects/` so `claude -r <id>` finds it.
                                    A bundle whose session id is not a plain id (letters, digits, `.` `_` `:` `-`)
                                    is refused and nothing is written
kb sessions handoff <id> [--to claude|omp] [--transplant] [--budget CHARS] [--tail TURNS]
   [--cwd DIR] [--from-capture] [--from DIR] [--daemon URL] [--claude-config-dir DIR]
   [--out FILE] [--print] [--launch] [--dry-run] [--json]
                                    Continue a session of ANY harness in omp or Claude Code (`--to`; default: the
                                    other one of the two, `claude` for a session of neither). SOURCE: the
                                    harness's own session file first (`~/.omp/agent/sessions`,
                                    `$CLAUDE_CONFIG_DIR`/`~/.claude`/`~/.claude-accounts/*` projects dirs; `<id>`
                                    may be a unique prefix, several matches is an error listing them, and the
                                    newest file wins when a full id has more than one; it may also name a kb
                                    terminal, see `kb sessions read`), else kb's capture of it:
                                    claude, omp, codex, opencode, grok, and stored kimi sessions. The capture is
                                    found by FILE NAME in `--from`, else in `KB_SESSIONS_DIR` (only when no name
                                    fits are the 200 newest files looked into), else fetched from the daemon
                                    (`--daemon URL`, default `$KB_DAEMON_URL`, else `http://127.0.0.1:4000`); with
                                    `--from` no capture is taken from anywhere else. When kb's copy (the daemon's
                                    capture, or the one kept on this machine of a session omp stopped saving) goes
                                    more than two minutes further than the session's own file, that copy is the
                                    source, for the brief too, and the reason is given. An id of one part of a long
                                    session (`<id>-pNN`) means the whole session, joined as `recover --chain` joins it. A
                                    capture is lossy for every harness but Claude Code (omp: leaf chain only, tool
                                    results capped at 16384 chars); stderr says so. `--from-capture` skips the raw
                                    files. BRIEF (default): deterministic, LLM-free text —
                                    goal/prompts, files touched, decisions, the last turns — that is the NEW
                                    session's first prompt. Written (0600) to `--out` or
                                    `$XDG_CACHE_HOME/kb/handoff/<sid>-to-<target>.md` (fallback
                                    `~/.cache/kb/handoff/`), then the command is printed:
                                    `cd <cwd> && claude "$(cat <file>)"`. `--budget` caps its characters
                                    (default 8000), `--tail` the verbatim recent turns (default 8).
                                    `--print` writes only the brief to stdout; `--launch` replaces the process
                                    with `claude`/`omp` in the cwd, brief as the positional prompt (argv, no
                                    shell; needs an existing cwd — `--cwd DIR` overrides the session's; a missing
                                    folder is an error, never created).
                                    TRANSPLANT (`--transplant`): places a NEW native session file (never
                                    overwrites; `--dry-run` writes nothing) — `<projects>/<slug(cwd)>/<id>.jsonl`
                                    for Claude, `~/.omp/agent/sessions/<bucket>/` for omp — holding a summary
                                    preamble plus the most recent turns verbatim (`--budget` = tail size, default
                                    200000 chars); shell/read/write tool calls stay real tool calls, all other
                                    tools are flattened to text. Prints `cd <cwd> && claude -r <id>` / `omp -r <id>`;
                                    an explicit `--claude-config-dir D` (made absolute) is carried into the printed
                                    claude command as `CLAUDE_CONFIG_DIR=D` and into `--launch` (brief and transplant);
                                    a `$CLAUDE_CONFIG_DIR` from the environment is simply inherited. A relative
                                    `--out` is resolved against the invocation dir, so the printed command works after the `cd`;
                                    `--launch` runs it. NO COPY: `--transplant --launch` into the harness the
                                    session came from resumes the session itself (`-r` with the ORIGINAL id,
                                    nothing written) when its own file is here, the cwd is the folder it was
                                    started in, that harness would find the file from there, no `--budget` was
                                    given and the session is not running anywhere (Claude Code's
                                    `~/.claude/sessions/<pid>.json`, `omp session lease` from omp 19; without an
                                    answer, a file written in the last two minutes counts as running). A "no" of
                                    the harness is checked against the files its processes have open and, when the
                                    daemon has heard from the session, against its kb terminal (or, without one,
                                    its folder): it runs only while the harness still runs there. Anything
                                    else makes the copy. LINEAGE: every brief and transplant preamble opens with
                                    `[kb-handoff from <harness> session <id>]`; kb reads that marker from the new
                                    session's first prompt as `continued_from` (surfaced as `continued_in` on the
                                    source session, never scored). With `--transplant` in a kb terminal it also tells kb
                                    which session the new one is from, once its file is there (`POST
                                    /api/sessions/links`); when kb does not answer or cannot confirm it, the handoff
                                    goes on. A brief has the `kb-handoff` marker instead: the id of the session that
                                    reads it is not known. `--json` prints one `kb-handoff/1` object
                                    (`mode`, `source`, `target`, `cwd`, `notes`, `command`, `dry_run`, plus
                                    `chars`/`truncated`/`brief_path` or `transcript_path`/`new_session_id`/
                                    `omitted_turns`/`launch: {way: "resume"|"transplant", why, command}`, which
                                    says what adding `--launch` does and why); it cannot be combined with
                                    `--print`/`--launch`. A failure is one sentence on stderr and exit code 1;
                                    with `--launch` in a terminal it waits for Enter, so a pane can be read.
                                    e.g. `kb sessions handoff 01a1e4a1 --launch` (omp -> Claude Code, brief),
                                    `kb sessions handoff 08cb5496 --to omp --transplant --dry-run`
kb sessions pull <id> --from URL [--out FILE] [--rehydrate [--cwd DIR] [--force]] [--json]
                                       Fetch a session bundle from a remote kb daemon, optionally rehydrate
kb sessions provenance-report --repo PATH
                                    W0.6 — wedge instrument: classify every commit (trailer / recorded / pre-capture / non-session / orphan)
kb sessions why-line <file>:<line> --repo PATH
                                    W0.6 — thin probe: git blame → Kb-Session trailer → by-commit lookup.
                                    Clean filters such as git-lfs are not run, so a line of a file that
                                    uses one can read as not committed yet
kb sessions threads                    Narrative threads — sessions clustered by folder + time
kb sessions save-thread <project> [--title T] [--narrative]
                                    Save a folder's most-recent thread as an editable reading list.
                                    --narrative (CT-E5) orders it as each session's STORY — capture,
                                    artifacts touched (edits before reads), memories produced, memories
                                    recalled — oldest session first, and writes the session ids, capture
                                    dates and (with `[kb.*] code_url`) kb-code session-diff links into
                                    the list description
kb import claude-memory [--dir PATH] [--limit N] [--apply] [--link KBS]
   [--kb NAME] [--json]
                                    bring Claude Code's native auto-memory
                                    (<dir>/<project>/memory/*.md) into the
                                    HUMAN-GATED proposal inbox. Dry-run by
                                    default (prints status/title/tags/target
                                    corpus/dedupe key; writes nothing, and only
                                    READS a reachable daemon to mark duplicates
                                    — `unknown` when none answers; --limit
                                    shows as `over-limit`); --apply
                                    queues via the `kb propose` route, a human
                                    approves with `kb proposals approve`. The
                                    source file's mtime becomes the memory's
                                    created date (recall decay), and the
                                    provenance footer names the decoded project
                                    slug, never the encoded home-path dir.
                                    MEMORY.md is skipped; idempotent via a
                                    cm-<hash> tag (--apply refuses when the
                                    proposal queue exceeds the daemon's 200-item
                                    listing cap; the target corpus is part of
                                    the hash, so identical content in two
                                    projects is two candidates). Transition
                                    read: a queue/corpus entry carrying the
                                    pre-target key shape (the same hash without
                                    the target corpus) also counts as a
                                    duplicate, so a re-run after upgrading does
                                    not re-queue facts already imported or
                                    approved; the target corpus is a
                                    best-effort guess from the lossy project dir
                                    name (--link a,b overrides; an unconfigured
                                    --link is an error).
kb import claude-history [--dir PATH] [--into DIR] [--dry-run]
   [--limit N] [--json] [--quiet] [--refresh-subagents]
   [--transcripts-root DIR] [--allow-oversized]
                                    Z5: retroactive backfill — wrap every
                                    historical Claude Code transcript under
                                    --dir (default ~/.claude/projects) in the
                                    live capture hook's envelope and drop it in
                                    --into (default $KB_SESSIONS_DIR; should be a
                                    sessions corpus's source dir) so the daemon
                                    indexes months of past sessions as episodic
                                    memory. Canonical id is recovered from each
                                    transcript's own JSONL sessionId; deduped +
                                    idempotent (re-run imports 0). Filesystem-only
                                    (the watcher indexes); --dry-run reports plan.
                                    Every stored lane (transcript + sidecar
                                    text) gets the same secrets-only scrub as
                                    a live capture; the summary and --json
                                    carry secrets_redacted (under --dry-run,
                                    what WOULD be redacted). A transcript over
                                    48 MiB is skipped with a warning unless
                                    --allow-oversized. --refresh-subagents
                                    re-reads the sidecar text blocks of
                                    existing captures from the sidecar
                                    directories under --transcripts-root
                                    (default ~/.claude/projects), leaving the
                                    transcript untouched.
kb remember <text> [--title T] [--summary S]
   [--kb NAME | --scope global|project] [--category C]
   [--tags T,T] [--salience 0..1] [--decay slow|fast]
   [--supersedes ID] [--type episodic|semantic|procedural]
   [--source fetched-web|user-dictated|agent-inference]
   [--failed] [--session-id ID] [--no-session]
   [--global | --link KB,KB] [--daemon URL] [--wait] [--json]
                                    v0.9 M5: store an agent-explicit memory —
                                    renders an HTML artifact and POSTs it to
                                    a memory corpus. Without --kb, --scope
                                    defaults to `project`: the corpus this
                                    repo's `project_slugs` alias names, else
                                    `memory-<repo>`, else the global memory
                                    corpus. Without --global/--link the memory
                                    is global, except when it fell back to the
                                    global corpus and a kb named after the
                                    repo exists: then it is linked to that kb
                                    only. --global forces global; --link KB,KB
                                    scopes it explicitly. A repo with neither
                                    corpus nor kb gets its name added as the
                                    last tag, so that its own sessions still
                                    find the memory. A global memory reaches a
                                    project only where it fits (see `kb
                                    recall`); `preference` as the FIRST tag
                                    says it is for every project. The session id is
                                    resolved by the ladder in "Session and
                                    harness identity for CLI writes" below,
                                    unless --no-session is passed. MI-W3.3a: --type
                                    is an OPTIONAL CoALA-minimal
                                    classification (absent = untyped, never
                                    inferred/backfilled). MI-W3.4: --source
                                    records where the CONTENT came from —
                                    SURFACED, NEVER a recall score term.
                                    Threat model: a memory written from
                                    untrusted fetched content
                                    (--source fetched-web) persists
                                    indefinitely and, once global, is
                                    recallable from every project on this
                                    daemon by default; passing --source
                                    fetched-web WITHOUT an explicit --global
                                    flips the default to non-global (a
                                    one-line stderr notice marks it whenever
                                    the flip fires) — narrowing the blast
                                    radius without adding a new trust tier.
                                    --global always wins when passed
                                    explicitly. CT-C3: --failed records an
                                    approach that was tried and did NOT
                                    work — it will surface on recall with
                                    an explicit warning ("✗ didn't work:"
                                    in the recall hook). Writes the
                                    kb-outcome: failed meta (the durable
                                    declaration; absent = ok, never an
                                    "outcome: ok" noise meta) paired with
                                    the outcome:failed tag (the indexed
                                    carrier, stored/filterable as
                                    ?tags=outcome-failed). SURFACED, NEVER
                                    SCORED — a failed memory ranks exactly
                                    like an ordinary one. v0.44 X3: every
                                    write carries a client_ref (an
                                    idempotency key the daemon turns into
                                    the file name). A slow, down or 5xx
                                    daemon does not lose the write: it is
                                    SPOOLED under
                                    ${XDG_CACHE_HOME:-~/.cache}/kb/outbox
                                    (exit 0, `queued: true` in --json) and
                                    replayed with the SAME client_ref by the
                                    next successful `kb remember` or `kb
                                    outbox flush`; the daemon answers a
                                    replay of a write that already landed
                                    with 200 and the original id, so nothing
                                    is written twice. A 4xx is never spooled.
                                    A `queued` result carries NO id (exit 0 only
                                    means "accepted for delivery"): scripts that
                                    need the id pass `--wait`, which spools
                                    nothing and exits non-zero unless the daemon
                                    accepted the write. v0.44 X6: a client_ref
                                    reused with DIFFERENT content is a 409, not
                                    a silent drop of the new text. A write into
                                    a paused corpus keeps the `remembered <id>`
                                    line, exits 0 and warns on stderr (`saved,
                                    but the corpus <kb> is paused, ... until:
                                    kb resume --kb <kb>`); --json carries
                                    `paused` and `kb`. The outbox replay and
                                    `kb slate promote --to memory` warn too.
                                    KNOW2: with --supersedes, what you do not
                                    name stays as it was on the old memory: who
                                    gets it, its tags, salience, decay and pin.
                                    So a correction reaches the same projects.
                                    --global or --link, and --tags, still win.
                                    Text with --source fetched-web takes over
                                    neither the pin nor "every project".
kb outbox flush [--daemon URL] [--json]
kb outbox list [--json]
                                    v0.44 X3: replay / show the `kb remember`
                                    spool. An entry the daemon refuses for
                                    good (4xx) is parked as <ref>.rejected so
                                    it cannot block the queue.
kb propose --title T --body TEXT|-
   [--kb NAME] [--tags T,T]
   [--global | --link KB,KB]
   [--salience 0..1] [--session-id ID] [--note WHY]
   [--daemon URL] [--json]
                                    W2.15b: queue a memory candidate for
                                    human review instead of writing it
                                    (`kb remember` still writes now).
                                    Approve via `kb proposals approve`.
                                    --body - reads stdin. Neither --global
                                    nor --link (the default) makes the
                                    eventual memory recallable from every
                                    kb, mirroring `kb remember`; --link
                                    scopes it and conflicts with --global.
                                    POST /api/kb/{kb}/proposals.
kb proposals [list] [--kb NAME]
   [--json] [--daemon URL]
                                    the proposal inbox. Bare `kb proposals`
                                    defaults to list — fleet-wide unless
                                    --kb narrows it. GET /api/proposals.
kb proposals approve <id>
   [--kb NAME] [--json] [--daemon URL]
                                    write the memory (the exact `kb remember`
                                    path) and drop the candidate. Warns on
                                    stderr when the corpus is paused.
kb proposals reject <id> [--kb NAME]
   [--daemon URL]
                                    discard the candidate; writes nothing.
kb recall <query> [--scope auto|all|global|project] [--project NAME]
   [--cwd PATH] [--limit N] [--for-kb NAME] [--no-floor] [--explain]
   [--transcript PATH] [--turns N] [--dedup-session] [--served-after UNIX]
   [--timeout SECS] [--daemon URL] [--json]
                                    --timeout is the client timeout (default
                                    30).
                                    SG-Q3: --dedup-session drops memories
                                    already served to this session (the
                                    session id from KB_RECALL_SESSION or the
                                    current-session marker), --served-after
                                    only counts serves at/after that unix
                                    time (a compact starts over). The
                                    daemon excludes after scoring; survivors
                                    keep their score decomposition.
                                    SG-Q2: --transcript composes the query
                                    CLIENT-side from the prompt plus the last
                                    --turns (default 4) turns of a live Claude
                                    Code transcript (prompt first, prior turns
                                    newest first, 1200-char cap) and sends it
                                    as the ordinary query; no server change,
                                    absent = byte-identical. Loopback daemons
                                    only: the daemon URL must be http(s) and
                                    its PARSED host 127.0.0.0/8, ::1 or
                                    localhost, with no userinfo and no
                                    backslash; otherwise ignored with one
                                    stderr line. On a loopback URL the request
                                    ignores HTTP_PROXY/ALL_PROXY and follows no
                                    redirect, so the composed query can only
                                    reach that address (same for `kb turn` and
                                    `kb bench recall`).
                                    v0.9 M5: recall memories relevant to a
                                    query, ranked across in-scope memory
                                    corpora by recency × salience × decay.
                                    --no-floor bypasses the salience/decay
                                    floor (a dedup oracle for /kb-reflect); a
                                    memory the owner set aside is there too,
                                    with "set aside by the owner" before its
                                    title (`kb context --no-floor` the same).
                                    --explain prints the per-hit arithmetic
                                    (rel × salience × decay[, MI-W2.1/2.2's
                                    × relevance when scoring_v2_relevance is
                                    on (default) and/or × stability when
                                    scoring_v2_stability is on (off by
                                    default)] → score). MS: the DEFAULT
                                    scope is now `auto` (was `all`) — it
                                    resolves to `scope=all` PLUS
                                    `project=memory-<slug>` and
                                    `visible_to=<slug>,memory-<slug>`,
                                    where `slug` is the git MAIN-checkout
                                    root's basename (worktree-safe via
                                    `--git-common-dir`, so a linked
                                    worktree still resolves to the same
                                    project as its main tree); outside a
                                    repo it falls back to today's
                                    fleet-wide behaviour (plain
                                    `scope=all`, byte-identical to pre-MS).
                                    --cwd overrides the directory the slug
                                    is derived from (default: the CLI's own
                                    process cwd) — a caller like the
                                    kb-recall hook, whose process cwd may
                                    not be the project directory, passes
                                    the real one through explicitly.
                                    KNOW2: the slug also goes along as `here=`,
                                    with every --scope and also when the list of
                                    the corpora could not be read (`kb turn` and
                                    `kb context` do the same): what the owner
                                    set aside for this project stays away.
                                    Explicit --scope all|global|project is
                                    UNCHANGED and always wins over auto's
                                    derivation. A `project_slugs` alias for
                                    the repo wins over `memory-<slug>`. If
                                    neither corpus is served, recall reads the
                                    global memories only, without those linked
                                    to other projects only, and one stderr line
                                    says so; where no corpus is global, no
                                    project filter is sent. `kb context` and
                                    `kb turn` resolve their memories the same
                                    way.
                                    A shared memory (in a global corpus,
                                    linked to no project) is shown to a
                                    project only when it is for every project,
                                    about this project, or about what the
                                    query names. For every project = pinned,
                                    or its FIRST tag is one of `preference`,
                                    `preferences`, `pref`, `user-preference`,
                                    `preferenza`, `preferenze`, `workflow`,
                                    `workstation`, `environment`, `feedback`.
                                    The last line says how many were not shown
                                    (`left_out` in --json); --scope all and
                                    --no-floor show them.
kb context <query> [--cwd PATH] [--budget N] [--session SID] [--no-floor]
   [--timeout SECS] [--daemon URL] [--json]
                                    --timeout is the client timeout (default
                                    30). 80% of it goes to the daemon as
                                    `deadline_ms`; a lane that misses it is
                                    left out and named in one `partial
                                    answer: ...` line (`degraded_note` in
                                    --json, where `scent` stays the daemon's).
                                    CT-D1 (v0.38): the ONE context pack for a
                                    task — recalled memories WITH their score
                                    decomposition, prior-session POINTERS
                                    (never transcripts: #11 R0/R1/R3), open
                                    comments on artifacts the query matched,
                                    and the kb-local code paths those
                                    artifacts cite. One `GET /api/context`
                                    call; the daemon composed it. Hard char
                                    --budget whose every truncation is
                                    reported ("…N more, not shown"), never
                                    silent. --cwd floats prior sessions from
                                    that directory (marked `here`), it does
                                    not filter. MS: --cwd (or the process
                                    cwd when omitted) ALSO derives the same
                                    repo slug `kb recall --scope auto`
                                    uses, sent as `memory_project=memory-
                                    <slug>` + `memory_visible_to=<slug>,
                                    memory-<slug>` so a daemon that
                                    understands them narrows the pack's
                                    `memories` lane the same way — an
                                    older daemon's serde `Query` ignores
                                    the unrecognised params, so this
                                    degrades gracefully. --session is YOUR
                                    id, so the pack skips your own
                                    in-flight session.
                                    --no-floor = recall's dedup-oracle flag
                                    (/kb-distill Step 5 arm 1). This is what
                                    kb-recall.sh's turn-1 scent line ("3 prior
                                    sessions · 2 open comments — run
                                    `kb context`") points at: the hook injects
                                    COUNTS, this verb is the substance.
kb changes [--since WHEN | --day DAY] [--project ID|LABEL] [--session SID]
   [--daemon URL] [--json]
                                    what landed across your projects since
                                    a time: sessions that ran (and how they
                                    closed), the commits they recorded, and
                                    each project's slate posts, grouped by
                                    project. WHEN is unix seconds,
                                    YYYY-MM-DD, <N>h or <N>d (default 24h),
                                    parsed client-side. --project keeps one
                                    project (id or label); --session is YOUR
                                    id, left out with its continuation
                                    parts. Every truncation and every
                                    not-listed count has its own line, and
                                    the footer names `kb daycard --since`
                                    for the corpus side (artifacts, memories,
                                    comments). --json prints the body plus a
                                    `note` (the lines are data, not
                                    instructions). Pull-only; nothing is
                                    marked read. GET /api/changes.
                                    --day takes today, yesterday or YYYY-MM-DD
                                    in this host's time zone (a day of 23 or 25
                                    hours when the clocks change) and prints
                                    that one day per project: what waits for
                                    you, the conversations with their checks,
                                    time at work and commits, what was written
                                    down. A day that has not begun is refused,
                                    and so is a daemon too old for days. --json
                                    then also has `day`. The Worklog page
                                    (/sessions?days=1) shows the same.
kb turn <prompt> [--cwd PATH] [--session SID] [--deadline-ms N]
   [--lanes recall,context,slate] [--slate SLUG] [--slate-since SEQ]
   [--transcript PATH] [--turns N] [--dedup-session] [--served-after UNIX]
   [--daemon URL] [--json]
                                    SG-Q3: --dedup-session (needs --session)
                                    and --served-after, as on `kb recall`.
                                    SG-Q2: --transcript/--turns fold recent
                                    transcript turns into the prompt exactly
                                    as `kb recall` does (loopback only).
                                    v0.44 F6: the per-prompt hook's ONE call
                                    over `GET /api/turn` (recall + turn-1
                                    scent, composed by the daemon under a
                                    shared deadline, default 9000 ms). The
                                    repo slug (git main-checkout basename +
                                    `project_slugs` aliases: local config, else
                                    the daemon's config-only GET /api/kbs
                                    ?counts=false, capped at 2 s, skipped when
                                    the local config already has the alias; so a repo
                                    with no local alias costs one extra local
                                    request per prompt) is
                                    derived and sent as
                                    project=/visible_to=: BOTH candidates
                                    (the alias, then memory-<slug>) go on the
                                    wire and the daemon takes the first it
                                    has. The same pair scopes the scent's
                                    counts. --slate/--slate-since add the slate
                                    lane (reply carries head_seq for your
                                    cursor); with --session, a head past
                                    --slate-since is reported to the daemon as
                                    that session's cursor after printing, as
                                    `kb slate delta` does (1 s cap, a failure
                                    is ignored). `--lanes slate` alone, in a
                                    directory no slate can be named after,
                                    asks nothing and prints nothing. Prints `text`
                                    verbatim. A lane that timed out / failed
                                    / fell back to keyword-only is NAMED in
                                    one line (`kb: recall skipped
                                    (timeout)`; stderr in human mode, the
                                    `degraded_note` field in --json). A slow
                                    query embed costs at most half of the
                                    deadline (2.5 s at most): recall then
                                    answers from keywords and the line says
                                    `recall.vector skipped (timeout)`. Any
                                    non-zero exit (old daemon without the
                                    route, unreachable, slow) means the turn
                                    was not answered; wording
                                    separates `daemon slow` from `daemon not
                                    reachable`, and an error status reads
                                    `turn failed: HTTP <status>`.
                                    kb-recall.sh calls it on every prompt
                                    unless KB_TURN=0, and tells these apart
                                    to pick its fallback (hooks README,
                                    "KB_TURN and the shared deadline").
kb slate open [--topic T] [--budget N] [--all|--hybrid] [--json]
   [--slate SLUG] [--cwd PATH] [--session-id SID] [--daemon URL]
                                    SL3 (v0.41): this project's shared
                                    WORKING state — who is on what, open
                                    questions, hypotheses, dead ends. NOT
                                    memory: mutable through later posts,
                                    per-project (the slug is the git MAIN
                                    checkout's basename, so linked
                                    worktrees share one slate), and read by
                                    sessions of every harness. `open` is
                                    the digest — read it first and again
                                    after /compact. Budgets are CHARACTERS
                                    (6000 default, 2000 `--hybrid`), never
                                    tokens. Prints the daemon's rendered
                                    text verbatim. SLATE2: without `--all`
                                    a found/idea older than 14 days that is
                                    unpinned and unmarked folds into one
                                    "N older found posts folded" line (read
                                    time only; `--all` lists them); so do
                                    NOW lines of 48 h (never the newest),
                                    asks of 7 days whose asker ended (never
                                    `--to you`) and hands of 14 days.
                                    `--hybrid` lists up to six live takes,
                                    one line each. A
                                    `now` carrying `--ref plan:<file>#<a>`
                                    renders `→ plan <file>#<a>`.
kb slate show <n> | delta [--since SEQ] [--limit N] [--budget N] [--kinds a,b]
   | history [--since SEQ] | cursor [--seq N]
                                    unfold one post + its thread · what
                                    changed since your cursor (the
                                    per-prompt hook lane; the cursor lives
                                    at ~/.cache/kb/slate-cursor-<sid> and
                                    only `open`/an unfiltered `delta` write
                                    it; a `--kinds` delta keeps its own
                                    slate-push-cursor-<sid> and reports no
                                    cursor — `--kinds`,
                                    D26, is a csv over the twelve kind words
                                    forwarded verbatim as `?kinds=`, an
                                    unknown word is the server's 400
                                    `bad-kind`) · what was dropped or
                                    edited away, by whom · `cursor` is D27's
                                    explicit report for adapters that don't
                                    route through `open`/`delta`, defaulting
                                    `--seq` to the local cursor marker's
                                    value. Every SUCCESSFUL `open`/`delta`
                                    also fires this report itself,
                                    fire-and-forget (1s timeout, silent on
                                    any failure, never touching the exit
                                    code or the printed output, skipped with
                                    no session id resolved) — `cursor` is
                                    for callers that need to report on
                                    their own schedule instead.
kb slate now "…" | warn "…" | ask "…?" [--to you|<harness>|any] | answer <n> "…"
kb slate found "…" --ref R | idea "…" | tried "…" --failed "…" [--was <n>]
kb slate take <subject|'#n'> "…" [--anyway|--over <n>]
kb slate done <n> "…" [--abandoned "…"] | hand <subject> "…" [--to H]
kb slate drop <n> "…" [--anyway] | edit <n> "…" [--body -|MD] [--anyway]
kb slate mark <n> [--pin|--unpin] | pin <n> | unpin <n>
                                    A `now` posted with `--re` prints a hint:
                                    it is not a reply (use `answer`, `warn`
                                    or `take '#n'`). An unaccepted hand that
                                    another session's later post names shows
                                    `mentioned by X, 14 min ago`; only `take`
                                    accepts it. A freeze or order for all is
                                    `warn`; a shared number is reserved with
                                    `take <name>`.
                                    The twelve kinds. `drop` removes the
                                    WHOLE post: every version of an edit
                                    chain goes (history keeps them); undo
                                    an edit with `edit` back. `drop`,
                                    `done` and `mark` are exempt from the
                                    per-session post rate limit. Only
                                    `--body` may hold line breaks; one in
                                    `--topic`, `--ref`, `--failed`,
                                    `--abandoned` or a subject is refused
                                    (`control-char`), and so is a field over
                                    its length cap (`field-too-long`). The
                                    Stop-hook distill nudge posts no ask;
                                    `kb sessions distilled` closes only
                                    pre-existing ones. A refused `take`
                                    means a live session holds an
                                    overlapping subject: read their line,
                                    ask, `--anyway` to contest, or
                                    `--over <n>` to reclaim one that is
                                    `stale?` (silent 45 min; a bare number,
                                    `#n` is refused). To accept a hand,
                                    quote the number: `kb slate take '#59'
                                    "…"`; unquoted, the shell reads `#59` as
                                    a comment, and a bare `59` is taken as a
                                    task label. Every other post argument
                                    (`show`, `done`, `answer`, `drop`,
                                    `edit`, `mark`, `pin`, `wait`) also
                                    accepts the bare number. Every
                                    mutating verb prints what its post
                                    pushed off the finite board
                                    ("pushed off the board: #41 idea …")
                                    plus a nudge once a session is past
                                    eight undropped found/idea posts.
                                    Exit codes: 0 ok · 1 error · 2 not
                                    found · 3 refused (`slate-taken` or
                                    `slate-live-author`), so a loop caller
                                    branches without parsing stderr.
                                    A request with no answer before the
                                    client timeout still exits 1 but says
                                    the write may have landed: run `kb slate
                                    delta` before posting it again. A
                                    connect failure says nothing was sent.
kb slate promote <n> --to memory|note|plan [--plan PATH] [--kb K] [--note N]
kb slate close ["…"] | reopen | rotate
                                    `rotate` archives the ledger and keeps
                                    what is still in play on the board; a full
                                    slate does it by itself, so no post is
                                    refused for it ([slate.md](slate.md),
                                    "Rotation").
kb slate watch [--once] [--timeout S] | stats | ls | doctor
                                    `promote` composes the existing write
                                    (`kb remember` / `kb notes append` / a
                                    dated plan-file line) and then posts
                                    `done #n "promoted → …"`. `watch`
                                    follows `slate.updated` over
                                    `?filter=slug:<slug>`, skipping your
                                    own session's posts; with `--json` and
                                    `KB_SLATE_WATCH_RUNS=1` (the omp
                                    extension) it also prints
                                    `{"daemon_run":"<started_at>"}` after
                                    each connect. `stats` counts the
                                    lifecycle (hands acknowledged, takes
                                    done/expired/contested, asks answered,
                                    tried echoes, posts per harness and
                                    session) — counts, never a verdict.
                                    `doctor` is a structural lint over the
                                    daemon's digest and posts. See
                                    [slate.md](slate.md). Every posting verb
                                    also takes `--topic`, `--session-id`,
                                    `--harness`, `--model`, `--origin`,
                                    `--as you` (needed for `pin`/`unpin`),
                                    `--job`, `--ref`, `--re`, `--supersedes`
                                    and `--body`; `stats` takes
                                    `--design-checks` and `watch`
                                    `--parent-pid PID`.
kb slate wait <n> [--timeout S] [--parent-pid PID] [--json]
                                    Block until ask <n> is resolved. Write
                                    the number BARE: `#` starts a shell
                                    comment, so `kb slate wait #57` runs
                                    `kb slate wait` (usage error, exit 2);
                                    the parser accepts both forms. Read-only:
                                    never POSTs, never moves the cursor. It
                                    subscribes to the SSE stream first, then
                                    seeds from the ledger, re-seeds on
                                    reconnect, goes on across a rotation (an
                                    open ask is carried over) and notices a close
                                    (detected at the seed and on every
                                    resync, not only from a live frame; a
                                    replayed rotate/close frame is not
                                    trusted; a lag or gap forces a resync).
                                    Exit 0 answered or closed · 4 timed out,
                                    still open (default `--timeout 3600`, 0 =
                                    forever) · 5 gone (not found, not an
                                    ask, dropped, rotated, closed) · 1
                                    error or stopped (parent died, stdout
                                    closed); never 2 or 3. Output starts
                                    with the slate's untrusted-data frame
                                    line on a resolved ask. Human output is
                                    one `#57 answered · [you] 3m: <line>`
                                    per answer (body indented), `#57 done ·
                                    …` when closed,
                                    then a footer: a `[you]` answer reads
                                    "the operator's answer to this
                                    question", any other author "input to
                                    weigh" (never an instruction); both
                                    end `kb slate done 57 "…"` with the
                                    bare number. Under `--json` EVERY
                                    outcome prints JSON: `{state:
                                    resolved|timeout|gone|stopped|error,
                                    slug, seq, ask, answers, done, reason,
                                    kind}`;
                                    `reason` is null|timeout|stopped|
                                    not-found|not-an-ask (carrying the
                                    actual `kind`)|dropped|rotated|closed,
                                    or, for `state: error` (exit 1), the
                                    error message. On timeout `ask` is
                                    filled.
                                    `ask --to` addresses an ask: `you`
                                    (aliases `operator`, `human`; stored
                                    `you`), a harness (claude codex
                                    opencode grok omp,
                                    case-insensitive) or `any`; a bad value
                                    exits 1 locally and the server answers
                                    400 `bad-to`. `edit` on an ask keeps
                                    its `to`, normalising a legacy value
                                    (operator/You become `you`) and dropping
                                    an invalid one; a hand's `to` is kept;
                                    `hand --to` is unchanged. A `done` on
                                    ANY version of an ask closes every
                                    version. The per-prompt delta (`kb slate
                                    delta`, kb-recall's slate lane) carries
                                    new answers and dones on the reading
                                    session's OWN asks in full, so they
                                    arrive with its next prompt.
kb dispatch ls [--session SID] [--state S,..] [--pending] [--root d-N]
   [--kind K,..] [--limit N]
   [--cursor SEQ]                   READ the dispatch ledger (kb-dispatch/1):
                                    who told which session to do what, and
                                    what became of it. Newest first; each
                                    line is rendered by the daemon (the CLI
                                    composes none) and names the actor
                                    (`operator` or `claimed`, never
                                    verified), harness, session id, target,
                                    kind, derived state and parent/root:
                                    `d-12 claimed claude session s-ab12 ->
                                    omp session s-cd34 (repo) send queued
                                    parent d-9`. Acts only (start, send,
                                    answer, ask, stop, resume, reply,
                                    interrupt, rule, policy); approve/deny/outcome rows feed
                                    an act's state and its `show` thread.
                                    `--state refused` matches every
                                    `refused:<reason>`; an unknown filter
                                    value is a 400 (exit 1), never ignored.
                                    `--session` matches a CLAIMED sender or
                                    the target, plus acts whose parent chain
                                    passes through one. A next page prints
                                    its `--cursor` on stderr. `--pending` is
                                    `--state pending-operator` (the acts
                                    waiting for the operator's tap; it
                                    conflicts with `--state`). There is NO
                                    verb that approves, denies or edits: the
                                    tap is the operator's, in the board.
kb dispatch show <d-N>              one act: derived state, parent, root,
                                    children and the outcome rows that acted
                                    on it. Exit 2 on an unknown id.
kb dispatch rules [--json]          LIST the operator's standing permission
                                    rules (DISP43; needs `[dispatch]
                                    permission_hook`): id, state, effect,
                                    tool, exact|prefix, the pattern, scope,
                                    minutes left and how often each decided.
                                    Read-only: NO verb creates, edits or
                                    revokes a rule; that is the operator's
                                    gesture on the Dispatch board. A Bash
                                    rule counts runs of spaces and tabs as
                                    one; a quoted, env-prefixed or path
                                    variant of a command is NOT matched, so
                                    a deny rule is a convenience, not a
                                    guard.
kb dispatch wait <d-N> [--until delivered|seen|replied|terminal] [--timeout S] [--json]
                                    block until the act is replied to or can
                                    never be (read-only; subscribes to
                                    `dispatch.updated` first, then seeds,
                                    then re-reads on a frame for the act or
                                    its thread). Exit 0 replied (the only
                                    positive terminal state) · 1 error
                                    (including a daemon with `[dispatch]`
                                    off) · 2 unknown id · 4 still open at
                                    the timeout (default 3600, 0 = forever;
                                    the state is named) · 5 gone: refused:*,
                                    expired, cancelled or ended without a
                                    reply · 3 unused here (`new` uses it for a
                                    refusal). `--until` stops at a state
                                    instead: `delivered`, `seen` or
                                    `replied` (each also satisfied by a later
                                    state) or `terminal` (any final state);
                                    then exit 0 reached · 3 `refused:*` · 4
                                    timeout · 5 expired, cancelled or ended ·
                                    2 unknown id. `--json` prints
                                    `{id,state,reason,exit}`.
kb dispatch send <SESSION|d-N> <TEXT...|->
                                    SEND a message to a session of your OWN
                                    chain: a child you started with `new`
                                    (by session id, or by the start act
                                    `d-N`) or a child of theirs. The sender
                                    is the claimed `KB_SESSION_ID` (never
                                    verified; `-` reads the text from stdin,
                                    CRLF becomes LF). The text is pasted
                                    into the target's terminal behind a
                                    `[kb-dispatch d-N from ... (claimed)]`
                                    line, held while the target works and
                                    typed at its next turn end (a text
                                    starting with `/` is a single-line
                                    slash command, pasted alone without
                                    that line; `@` text is passed through verbatim after it). Any other
                                    target is recorded `pending-operator` and
                                    nothing is delivered. Refused (exit 3): a
                                    pause, the rate cap, a blocked or
                                    hands-off target, a stopped chain, a
                                    duplicate within 60 s, a cycle, an
                                    unknown target, one outside kb-term, or one that
                                    has ended (`target-finished`: use `resume`).
                                    A send types without a tap only from a
                                    session in a kb-term terminal on the
                                    daemon's own host; any other session's
                                    send waits for the operator, and the
                                    answer says why. The same holds for
                                    `reply`, `resume` and `new`.
                                    A slash command is sorted by the daemon:
                                    `/compact` and `/clear` (and a command
                                    you added to the terminal catalogue)
                                    follow the rules above when they stand
                                    alone, and wait for the operator when
                                    words follow them; a built-in that
                                    opens a panel (`/cost`, `/model`,
                                    `/config`, ...) is refused
                                    `slash-panel` for every caller, because
                                    only Esc closes the panel; any other
                                    `/name` always waits for the operator
                                    (`pending-operator`, with a card note),
                                    even on your own chain. After a slash
                                    delivery the next one to that terminal
                                    is held up to 20 s until the target
                                    beats, then delivered
                                    `unconfirmed-after-slash`.
                                    With `[dispatch] draft_guard = "hold"`
                                    a send to a terminal the operator typed
                                    in within 20 s stays `queued` with the
                                    reason `held:operator-typing` (shown by
                                    `show`) until the terminal is quiet or
                                    the queue TTL expires it.
                                    Exit 0 accepted (delivered, queued or
                                    pending-operator) · 1 error.
kb dispatch resume <SESSION> <TEXT...|->
                                    LAUNCH a FINISHED session again and send
                                    it a message: the daemon starts the
                                    harness with that session's own resume id
                                    in its recorded directory, then pastes
                                    the text once the session is ready (the
                                    same readiness gate and marker line as
                                    `new`). Any member id of a long
                                    (segmented) session resolves to the same
                                    session. A session of your own chain is
                                    resumed at once; any other is recorded
                                    `pending-operator` and shows a cost line
                                    (segments, size when known) on the
                                    operator's consent card. Refused (exit
                                    3): still running (use `send`), never
                                    captured, not claude or omp, no known
                                    directory, a transcript too large, a
                                    cap, a pause, a duplicate. The daemon
                                    does not hold a message while the
                                    operator is typing into that terminal (no
                                    signal exists for it). Same exits as
                                    `send`: 0 accepted · 1 error · 3 refused.
                                    A text starting with `/` follows the
                                    slash-command rules of `send`.
kb dispatch stop <d-N>              STOP an act: a queued act of yours is
                                    cancelled and its text dropped; a running
                                    child you started is not interrupted and
                                    no terminal is killed, but nothing more
                                    is delivered to it or its descendants.
                                    An act that is not yours is recorded
                                    `pending-operator` and nothing changes.
                                    A stop is accepted during a global pause.
                                    An act that already ended (a start that
                                    went `refused:not-ready` after 60 s) is
                                    final: refused, and the answer names its
                                    final state.
                                    Exit 0 accepted · 1 error · 2 unknown act
                                    · 3 refused (a final act, the rate cap).
kb dispatch reply <d-N> <TEXT...|->
                                    ANSWER an act that was addressed to you;
                                    the text goes to that act's sender and
                                    the act becomes `replied`. A reply from a
                                    session that is not the recipient is
                                    recorded `pending-operator`. Exit 0
                                    accepted · 1 error · 2 unknown act · 3
                                    refused.
kb dispatch ask <SESSION|d-N> [--max-turns N] [--timeout S] <QUESTION...|->
                                    a SIDE QUESTION by linked fork (DISP36):
                                    ask a live claude or omp session
                                    something without typing into it or
                                    touching its transcript. The act is
                                    recorded like a `send` (a child of your
                                    own chain is free; any other target
                                    waits for the operator's tap and this
                                    verb waits with it, up to 5 minutes).
                                    Once released, THIS command runs the
                                    harness's own fork on this machine (the
                                    daemon spawns nothing and runs no
                                    model), as an argv vector in the
                                    target's working directory: `claude -p
                                    <prompt> --resume <id> --fork-session
                                    --session-id <new id> --output-format json
                                    --permission-mode dontAsk --max-turns N`,
                                    or `omp -p --fork <id> --session-id
                                    <new id> <prompt>`. The new id is chosen
                                    by this command, so kb knows which
                                    session the side question is also when
                                    the child says nothing. The prompt is
                                    always the fixed sentence "Side question
                                    about this session (answer briefly,
                                    change nothing): " plus the question, so
                                    a question can never be taken for a
                                    flag. The fork's session id and the
                                    scrubbed answer are recorded as a
                                    `reply` linked to the act (the board
                                    reads `side-question of <session>`); the
                                    fork session is an ordinary, visible
                                    session. The answer is printed on stdout
                                    (`--json`: `{id, fork_session_id,
                                    outcome, answer, reason, exit}`).
                                    `--max-turns` default 3 (1 to 10);
                                    `--timeout` default 300 s (10 to 1800),
                                    (if this command is killed after the
                                    fork began, the act stays `delivered`
                                    with no answer; begin is once-only, so
                                    ask again),
                                    the child is killed at the limit. There
                                    is no spend cap beyond those and the rate
                                    cap: a fork loads the target's working
                                    context (about 190k input tokens for a
                                    large session, roughly $0.19 on a small
                                    model), billed to you. Needs `[dispatch]`
                                    and a daemon on this machine, or one
                                    reached with the daemon token (the
                                    working directory must exist here); the target
                                    must be a registry-known session. Env
                                    `KB_DISPATCH_CLAUDE_BIN` / `KB_DISPATCH_OMP_BIN`
                                    override the program. Exit 0 answered ·
                                    1 error · 2 unknown act or target · 3
                                    refused (denied, expired, a pause, a cap,
                                    an unsupported harness, `[dispatch]`
                                    off) · 4 the fork timed out · 5 the fork
                                    failed.
kb dispatch interrupt <SESSION|d-N> <TEXT...|->
                                    ask to STOP a session's current turn and
                                    then deliver a message (Esc, then the
                                    text). It ALWAYS waits for the operator's
                                    tap, even for a child you started and
                                    even from the operator's own CLI: nothing
                                    is sent until they approve it in the
                                    Dispatch board, and no verb approves.
                                    A target that is not working at approve
                                    time just gets the message; a blocked
                                    one is refused; a finished one is
                                    refused with the hint `resume`. Only
                                    claude and omp targets are supported.
                                    Same sender, stdin and CRLF rules as
                                    `send`. Exit 0 accepted (pending the
                                    operator) · 1 error · 3 refused (a
                                    pause, the rate cap, a finished or
                                    unsupported target, a stopped chain, a
                                    duplicate, a cycle, an unknown target).
                                    A text starting with `/` follows the
                                    slash-command rules of `send`.
kb dispatch permit <d-N> --allow|--deny
                                    PROPOSE a decision on a Claude permission
                                    request (a card in Needs you, raised by
                                    the permission hook when `[dispatch]
                                    permission_hook` is on). It never
                                    decides: the proposal is a second card
                                    that names you (the claimed
                                    `KB_SESSION_ID`) and waits for the
                                    operator's tap, and the request itself
                                    stays pending. A session cannot propose
                                    on its own request. Exit 0 accepted
                                    (pending the operator) · 1 error · 2
                                    unknown act · 3 refused (a pause, the
                                    rate cap, your own request, not waiting,
                                    a proposal of yours already waiting, no
                                    `KB_SESSION_ID`: a proposal has to name
                                    the agent that makes it).
kb dispatch answer <d-N> --option <LABEL> [--option <LABEL> ...]
                                    answer a question a Claude session asked
                                    (`AskUserQuestion`) that the ask hook
                                    recorded (DISP41; needs `[dispatch]
                                    ask_hook = true`). One `--option` per
                                    question, in order, each EXACTLY one of
                                    the offered labels: free text and
                                    multi-select are not supported. The
                                    sender is the claimed `KB_SESSION_ID`
                                    and an agent's answer is ALWAYS
                                    recorded `pending-operator`: only the
                                    operator's tap on the Dispatch board
                                    releases it, and the question closes
                                    soon after it was asked (the hook's
                                    wait plus 10 s), after which the answer
                                    is refused `stale-block`. Exit 0
                                    accepted (queued, or pending the
                                    operator) · 1 error · 2 unknown question
                                    · 3 refused (stale, a label that was not
                                    offered, a pause, a cap, answering off).
kb dispatch claim <d-N> --session SID
                                    the omp EXTENSION's seam, not a human
                                    verb: the target session takes the text
                                    of an act held for it (a free act sent to
                                    an omp session outside kb-term), ONCE.
                                    Prints only the daemon-composed text
                                    (the marker line, then the text; a slash
                                    command alone); `--json` prints
                                    `{id, text}` (plus `interrupt: true` for
                                    an approved interrupt). A loopback caller or the daemon
                                    token (a host caller of a containerised
                                    daemon). Exit 0
                                    claimed · 1 error · 2 unknown act · 3
                                    refused (not the target, already
                                    claimed, not queued, expired, a pause,
                                    hands-off, bound to kb-term, not
                                    loopback or token, the rate cap).
kb dispatch report <d-N> --session SID --outcome delivered|failed [--reason R]
                                    the extension's second half: the session
                                    that claimed the act says what happened.
                                    `delivered` makes the act `delivered`;
                                    `failed` makes it `refused:<reason>`
                                    (R: extension-failed (default),
                                    not-idle, send-error, unsupported,
                                    interrupt-unsupported). Once,
                                    and only by the claimer. Exit 0
                                    reported · 1 error · 2 unknown act · 3
                                    refused (not the claimer, already
                                    reported, a pause, the rate cap). Like
                                    `claim`, it is answered to a loopback
                                    caller OR the daemon token (a host
                                    caller of a containerised daemon).
kb dispatch new --cwd DIR --harness claude|omp [--parent-session SID] <PROMPT...|->
                                    START a new session in DIR with a first
                                    prompt (`-` reads it from stdin; CRLF
                                    becomes LF; a relative `--cwd` is
                                    refused when `--daemon` is not local). The
                                    sender is the claimed `KB_SESSION_ID`
                                    of the calling session (never verified;
                                    none = an unknown sender, which needs
                                    the operator's tap). The daemon records
                                    the act first, enforces the caps (depth
                                    3, 3 children per root, 6 per minute,
                                    `[terminal] max_terms`), creates the
                                    terminal through its runner and pastes
                                    the prompt, behind a `[kb-dispatch d-N
                                    from ...]` marker line, only when the
                                    child is ready; a trust dialog or any
                                    blocked state ends `refused:target-
                                    blocked` and is left to the operator.
                                    A prompt whose first character is `/`
                                    is a slash command: single line only,
                                    pasted alone with no marker line (the
                                    harness reads it only as the first
                                    thing typed); `@` text is passed through verbatim after the marker line.
                                    The same slash-command rules as `send`
                                    apply: a panel-opening built-in is
                                    refused `slash-panel`, an unknown
                                    `/name`, or a known one with words after
                                    it, waits for the operator.
                                    Prints the daemon's text: the act id, its
                                    state and `kb dispatch wait d-N`. Exit 0
                                    accepted (queued or pending-operator) ·
                                    1 error (including `[dispatch]` off) ·
                                    3 refused (cap, pause, blocked: HTTP
                                    409/429/503). `--json` prints the body.
kb dispatch watch [--session SID] [--timeout S] [--json]
                                    follow `dispatch.updated`: seed the seen
                                    set silently, then print only NEW acts
                                    and state changes (the connect-time
                                    event replay prints nothing). Runs until
                                    interrupted, or `--timeout` seconds.
                                    Every `kb dispatch` verb takes `--json`
                                    (the daemon's response verbatim) and
                                    `--daemon URL`.
kb desk {offer,update,where,ls,wait,expire,promote}
                                    ephemeral LLM↔human handoff. Offer a
                                    draft, wait for comments, re-push, or
                                    graduate it out of handoff/. A draft
                                    offered from a kb terminal appears in
                                    that terminal's Files tab.
                                    Without --kb, offer, update, ls and wait
                                    use the corpus that `desk_kb` under
                                    `[server.capture]` names, else the only
                                    one. With several and no key they refuse
                                    and say how to set it.
                                    offer <FILE|-> --as SLUG [--kb NAME]
                                    [--title T] [--tags T,T] [--ttl DUR]
                                    [--sanitize] [--open] [--json]
                                    [--daemon URL]: POST .../desk to
                                    handoff/<slug>.<ext> (stable name,
                                    overwrites; `draft` always added).
                                    `-` reads Markdown from stdin. --ttl is
                                    Nm/Nh/Nd (`45m`, `24h`, `7d`), stamped
                                    as display-only kb-expires-at.
                                    --sanitize opts into HTML sanitize
                                    (default off). --open best-effort
                                    xdg-opens the permalink.
                                    One line of the answer says where the
                                    person finds the draft, and whether
                                    `kb tell` can announce it from here.
                                    An overwrite without --ttl keeps the
                                    expiry of the draft. A file that is not
                                    valid UTF-8 is refused, here and by
                                    update.
                                    update <id|path> <FILE> [--kb NAME]
                                    [--ttl DUR] [--json] [--daemon URL]:
                                    replace the text of a draft and keep its
                                    category, tags, session and expiry (--ttl
                                    renews it). Only under handoff/.
                                    where [--json] [--daemon URL]: print the
                                    corpus `desk_kb` names. Exit 1 with the
                                    reason when none is set.
                                    ls [--kb NAME | --all] [--json]
                                    [--daemon URL]: GET /api/desk. --all is
                                    fleet-wide and conflicts with --kb.
                                    wait [--path P] [--once] [--timeout S]
                                    [--json] [--kb NAME] [--daemon URL]:
                                    you-authored comments (delegates to
                                    `kb comments watch`; default path
                                    handoff).
                                    expire <id|path> [--force] [--yes]
                                    [--kb NAME] [--json] [--daemon URL]:
                                    hard-delete. Refuses open comments
                                    unless --force; --yes skips confirm.
                                    Only a draft under handoff/: a promoted
                                    one is refused under its old path or id
                                    too, --force or not.
                                    promote <id|path> --to DEST
                                    [--category C] [--keep-draft-tag]
                                    [--kb NAME] [--json] [--daemon URL]:
                                    relocate out of handoff/ and drop
                                    `draft`, the handoff category and
                                    kb-expires-at (--keep-draft-tag keeps
                                    the tag only). --to must not be under
                                    handoff/ and must keep the file type.
kb forget <id> [--kb NAME] [--purge] [--daemon URL]
                                    v0.9 M5, MI-W2.3: forget a memory by id.
                                    Default SOFT-forgets (tombstones —
                                    kb-status=forgotten in the source; still
                                    on disk, still `kb search`-able, still
                                    listed by census flagged, dropped from
                                    recall). --purge HARD-deletes instead
                                    (the pre-W2.3 behavior, irreversible).
kb why <path> [--daemon URL] [--json]
                                    R2: why is a file the way it is? Pulls
                                    the past sessions that touched it
                                    (episodic memory) and inlines the
                                    prompt/decisions/commits that produced
                                    it. GET /api/why?path=.
kb recollect [<query>] [--similar-to SESSION_ID] [--folder NAME]
   [--project P] [--since day|week|month|year] [--limit N] [--raw]
   [--tree collapsed|flat] [--daemon URL] [--json]
                                    R3: "has something like this been done?"
                                    — semantic search over past-session
                                    DIGESTS, surfacing recency/staleness,
                                    errors, and commits per hit. Pull-only;
                                    never asserted as truth (unlike recall).
                                    A matching sub-agent session is shown as
                                    its parent session, naming the helper;
                                    two ways of one conversation are one
                                    result, `also in` naming the other;
                                    --tree flat shows every session. The
                                    filters come before the search counts, so
                                    a better match in another project hides
                                    nothing. --project takes the name a list
                                    shows or the id; projects with one name are
                                    all searched. --since keeps a session whose
                                    last activity is in that time, whenever it
                                    began. The last lines say when the search
                                    stopped before it had read everything, and
                                    name a corpus that did not answer.
kb resurface [--kb NAME] [--limit N]
   [--explain] [--json] [--daemon URL]
                                    pull-only queue: open comments +
                                    unfinished reads, scored, reasons on
                                    every item. --limit defaults to 8
                                    (daemon clamps 1-50). --explain prints
                                    the scoring arithmetic. Nothing pushes;
                                    acting on an item clears it. GET
                                    /api/kb/{kb}/resurface.
kb daycard [--kb NAME]
   [--day DATE | --since WHEN]
   [--html] [--json] [--daemon URL]
                                    day-at-a-glance: worth picking back up
                                    + today's activity + recent and
                                    never-opened artifacts. --day is
                                    YYYY-MM-DD UTC (default today). --since
                                    is unix seconds or YYYY-MM-DD ("while I
                                    was away"); mutually exclusive with
                                    --day. No relative forms (`3d`/`12h`).
                                    --html prints the e-ink panel's bytes
                                    (--html wins over --json). No streak, no
                                    goal, no --watch. GET
                                    /api/kb/{kb}/daycard.
kb timeline [--kb NAME] [--from D] [--to D]
   [--tracks created,read,session,comment] [--ids] [--json] [--daemon URL]
                                    four day-bucketed lanes on one UTC
                                    axis. --from/--to: YYYY-MM-DD or unix
                                    seconds (default: last 365 days); --ids
                                    prints the resolved artifact ids. No
                                    streak, no goal, no --follow
kb reading <id|path>                RP-track: reading-progress for an artifact —
  [--kb N] [--json] [--lite]        how far it was read ("N% reached": the
                                    furthest point by words, in the web app or
                                    through a reader link), per-section read vs
                                    skimmed vs unseen, where the reader stopped,
                                    and which sections held their attention.
                                    `--json` adds `state` and the `mark` set by
                                    hand.
                                    `--lite` = whole-page only; `--json` for
                                    Claude Code (consult before revising a doc).
kb list {create,ls,show,add,rm,     RL-track (v0.18): reading lists — named,
         update,move,rename,edit,   ordered, per-kb; entries target a whole
         delete,reanchor,prune,     artifact or a §section (`add <list>
         import,export}             <target> [--section ID]`). Read state is
                                    DERIVED from reading progress (override
                                    with `update --read/--unread/--clear-read`).
                                    `<list>` = l_… id or unique title;
                                    `<entry>` = le_… id or 1-based index.
                                    Flags: `create <title> [--description D]
                                    [--pin]`; `ls [--archived]`; `add <list>
                                    <target> [--section ID] [--note N]
                                    [--before E | --after E]`; `move <list>
                                    <entry> --before E | --after E | --to N`;
                                    `edit <list> [--description D |
                                    --clear-description] [--pin | --unpin]
                                    [--archive | --unarchive]`; `delete` and
                                    `prune` need `--yes`; `export -o FILE`.
                                    `import <file|-> [--into L] [--mode
                                    replace|append] [--dry-run]` /
                                    `export <list> [--format md|json]` speak
                                    the portable kb-list/1 document — one
                                    heredoc materializes a curated list.
                                    See docs/reading-lists.md.
kb board <list> [--kb NAME] [--json] [--daemon URL]
kb board set <list> --file <path|-> [--kb NAME] [--daemon URL]
                                    a reading list's JSON Canvas geometry
                                    sidecar. Bare prints it; set replaces
                                    it wholesale. Never touches list
                                    membership; kb list import/export
                                    never touch it
kb notes {list,show,new,edit,       N-track: free-standing notes / todo-lists
          check,uncheck,append,     attached to a kb or a folder within it. A
          done,archive,rm,links}    note is a Markdown artifact (`kb-category=
                                    note`), so it's searchable + commentable
                                    like any artifact. `new [--folder D]
                                    [--title T] [--body TXT|--stdin] [--notepad]
                                    [--tag T] [--status S] [--no-session]`
                                    creates an ad-hoc note (or the scope's
                                    canonical `_notepad.md`); `edit` takes
                                    `--tag` and `--status` too, `list` takes
                                    `--status`, and `rm` needs `--yes`; `check <note>
                                    --item N` / `uncheck` toggle GFM checklist
                                    items; `append <note> --item TEXT` adds one.
                                    `<note>` is an id / source-relative path /
                                    unique filename. (Comment on a note with the
                                    ordinary `kb comments` verbs.) Write
                                    `[[title]]` in a body to link any artifact;
                                    `links <note>` shows outgoing + backlinks.
kb backlinks <target>               What references this artifact — notes that
                                    `[[wikilink]]` it (or artifacts that link
                                    it). Works on any artifact; `--json`.
kb graph <kb> [--top N] [--json] [--daemon URL]
                                    corpus graph report: hubs by
                                    in-degree, orphans (never linked AND
                                    never opened), dead edges, dangling or
                                    ambiguous wikilinks. --top default 10
kb links {suggest,apply}            CT-F3 unlinked mentions: the graph you
                                    wrote is half the graph you meant.
                                    `suggest [--kb K] [--limit N] [--json]`
                                    lists docs whose prose names another
                                    artifact's exact title or unique basename
                                    with no link edge for it — derived per
                                    request, nothing stored, nothing rewritten
                                    (code spans/fences, existing `[[…]]`,
                                    link labels, self-mentions, names under 12
                                    chars and ambiguous names are all
                                    excluded). `apply <src> <dst> [--kb K]`
                                    authors ONE of them as a real
                                    `[[wikilink]]` in `<src>`'s Markdown
                                    source (both are ids / paths / unique
                                    filenames). An HTML artifact or a memory
                                    body can be a link TARGET but never a
                                    SOURCE (invariant #29): those rows are
                                    listed with the reason and refused by
                                    `apply`, file untouched.
kb refs [<target>] [--limit N]    Code references a doc cites — paths,
                                    path:line, Namespace::Class, Class#method,
                                    gem paths, GitHub issues. Hints only (kb
                                    has no checkout). No <target> walks the
                                    corpus. `--by-target <path>` flips to the
                                    reverse lookup — every doc citing that
                                    exact path. `--lint` reports inferred refs
                                    with the `data-kb-ref` you'd paste to
                                    declare them. `--gallery` prints a ready
                                    `/?kb=&ids=` gallery link over the
                                    resolved doc-id set (invariant #35).
                                    `--json`.
```

Verbs that talk to the daemon accept `--daemon URL` (default
`http://127.0.0.1:4000`) and pick up the bearer token from
`~/.config/kb/token` automatically. `--config PATH` is global (default
`~/.config/kb/kb.toml`). For the full Claude-prompt manifest of every
verb and flag, run `kb tools`.

`kb events --follow --json` prints each SSE event from the daemon as one
JSON line, useful for `| grep` / `| jq` pipelines; without `--json` it
prints `id  type  payload` (server-side `--types` / `--kb` / `--artifact`
filters; Last-Event-ID reconnect + backoff).

## Session and harness identity for CLI writes

`kb remember`, `kb notes new`, `kb desk offer` and every `kb slate` verb decide
"which session is this?" through ONE ladder (`kb_cli::session_identity`),
first non-blank wins:

1. `--session-id` (where the verb has the flag)
2. `$KB_SESSION_ID`
3. `$CLAUDE_CODE_SESSION_ID` (harness `claude`)
4. `$GROK_SESSION_ID` (harness `grok`)
5. the repo-keyed marker `current-session-repo-<slug>`, only while fresh (the
   same 40-minute rule the git trailer hook uses)
6. the legacy global `current-session` file, as a flagged fallback: it is
   last-writer-wins across concurrent sessions, so using it prints a stderr
   note
7. none: slate posts are stamped `unattributed` by the daemon, and
   `remember`/`notes new` write no `kb-session`

The slate harness is `--harness` > `$KB_HARNESS` > the harness of the env var
that supplied the session > a last-resort guess of `claude`. This changes
provenance on NEW rows only; the slate and memory ledgers are append-only and
keep what they recorded. A shell with no session env var now produces
`unattributed` slate posts instead of posts attributed to whichever session last
sent a prompt, so `kb slate stats` may show more unattributed posts than before.
`kb doctor --hooks` warns when `$CLAUDE_CODE_SESSION_ID` disagrees with the
global marker. Attribution only: kb still authenticates nobody.
