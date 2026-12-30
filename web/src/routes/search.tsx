import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { useUrl } from "../hooks/useUrl";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useSearchResults } from "../hooks/useSearchResults";
import { useReadingProgress } from "../hooks/useReadingProgress";
import { useRovingCursor } from "../hooks/useRovingCursor";
import { type KbSummary, type SearchHit, type SearchMode } from "../api/client";
import { recordSearch } from "../api/history";
import { artifactHref } from "../lib/artifactHref";
import { defaultKb, kindOf, type CorpusRow } from "../lib/corpora";
import { followCursor } from "../lib/cursorFocus";
import { useKbs } from "../hooks/useKbs";
import SearchResultCard, { type SearchResultCardProps } from "../components/search/SearchResultCard";
import SearchRail from "../components/search/SearchRail";
import SearchSortControl from "../components/search/SearchSortControl";
import {
  buildSearchClusters,
  isNoEmbeddingModelError,
  kbHasNoEmbeddingModel,
  searchMode,
} from "../lib/searchControls";
import { groupByKb, hitKb, MEMORIES_KEY, searchSections } from "../lib/searchSections";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import SearchViewBar from "../components/search/SearchViewBar";
import SearchChipBar, { type Chip } from "../components/search/SearchChipBar";
import SearchSavedBar from "../components/search/SearchSavedBar";
import ZeroHitRecovery from "../components/search/ZeroHitRecovery";
import RecentMisses from "../components/search/RecentMisses";
import { formatReadWindow } from "../components/search/temporalRange";
import EmptyState from "../components/EmptyState";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useIsMobile } from "../hooks/useIsMobile";
import { Icon } from "@kb/ui/icons";
import {
  defaultSearchDir,
  SEARCH_SORTS,
  type SearchSort,
  type SortDir,
} from "../lib/searchSort";

const DEFAULT_LIMIT = 50;
const NO_KBS: KbSummary[] = [];

function clampLimit(n: number): number {
  if (!Number.isFinite(n) || n <= 0) return DEFAULT_LIMIT;
  return Math.min(200, Math.max(20, Math.round(n)));
}

// Track F — the full search page. A deeper, URL-driven companion to the
// Cmd+K popup: every axis (query, mode, scope, kb, filters, limit) lives in
// the URL so a search is shareable / bookmarkable / saveable. The popup
// stays the fast path; this page is for digging — cross-corpus search,
// filters (F5), and rich result cards. F4 renders the rich cards + corpus
// grouping.
export default function SearchRoute() {
  const { params, set, setMany } = useUrl();
  const loc = useLocation();
  // X1 — restore the page's scroll per search URL (query/mode/scope/filters), so
  // returning from a result lands back where you were in the result list.
  useScrollRestoration(loc.pathname + loc.search);

  const q = params.get("q") || "";
  const askedMode = params.get("mode");
  const scope = params.get("scope") === "all" ? "all" : "one";
  const category = params.get("category") || "";
  const folder = params.get("folder") || "";
  const limit = clampLimit(Number(params.get("limit")) || DEFAULT_LIMIT);
  // FS3 — faceted filters. Multi-value axes are csv in the URL.
  const csv = (k: string): string[] => {
    const v = params.get(k);
    return v ? v.split(",").filter(Boolean) : [];
  };
  const read = csv("read");
  const tags = csv("tags");
  const excludeTags = csv("exclude_tags");
  const status = csv("status");
  const severity = csv("severity");
  const caps = csv("caps");
  const since = params.get("since") || "";
  const sinceField: "created" | "modified" =
    params.get("since_field") === "created" ? "created" : "modified";
  // FS7 — single-kb membership facets.
  const session = params.get("session") || "";
  const list = params.get("list") || "";
  // W1.search — "read during" temporal scrubber (unix seconds, a
  // history-opens window; distinct from `since`/`since_field`'s
  // mtime/created recency, and from #35's docs-list `from`/`to` mtime
  // axis — same-shaped names, different tables, kept as separate URL
  // params so the two never collide).
  const parseUnixParam = (raw: string | null): number | null => {
    if (raw == null || raw === "") return null;
    const n = Number(raw);
    return Number.isFinite(n) ? n : null;
  };
  const readFrom = parseUnixParam(params.get("read_from"));
  const readTo = parseUnixParam(params.get("read_to"));
  // FS4 — sort menu. Server-side; default `relevance` stays out of the URL.
  const rawSort = params.get("sort");
  const sort: SearchSort = SEARCH_SORTS.some((s) => s.key === rawSort)
    ? (rawSort as SearchSort)
    : "relevance";
  const dir: SortDir =
    params.get("dir") === "asc"
      ? "asc"
      : params.get("dir") === "desc"
        ? "desc"
        : defaultSearchDir(sort);

  // kb resolution: explicit ?kb wins; else the first document corpus.
  // `scope=all` ignores kb on the wire (federated fan-out). K1 — the shared
  // ["kbs"] query (not a private fetch) so the default matches the
  // header pill's resolution and never shifts on a racing fetch order (#23).
  const { data: kbs = NO_KBS, isPending: kbsPending } = useKbs();
  const activeKb = params.get("kb") || defaultKb(kbs) || undefined;
  const mode: SearchMode = searchMode(askedMode, kbHasNoEmbeddingModel(kbs, scope, activeKb));
  // Which mode is the default depends on the kb's model: with no mode in the
  // address the search waits for the kb list instead of asking twice.
  const wireKb = scope === "all" || (kbsPending && !askedMode) ? undefined : activeKb;
  // R0-opt-in (architecture invariant #11) — looked up so the rail's
  // "only session transcripts" toggle can reflect the server's silent
  // default for the active kb, not just the literal `category` param.
  const activeKbMeta = kbs.find((k) => k.name === activeKb);

  useDocumentTitle(q ? `Search · ${q}` : "Search");

  const res = useSearchResults({
    q,
    mode,
    scope,
    kb: wireKb,
    category: category || undefined,
    folder: folder || undefined,
    read: read.length ? read : undefined,
    tags: tags.length ? tags : undefined,
    excludeTags: excludeTags.length ? excludeTags : undefined,
    status: status.length ? status : undefined,
    severity: severity.length ? severity : undefined,
    caps: caps.length ? caps : undefined,
    since: since || undefined,
    sinceField: since ? sinceField : undefined,
    session: session || undefined,
    list: list || undefined,
    readFrom: readFrom ?? undefined,
    readTo: readTo ?? undefined,
    sort: sort !== "relevance" ? sort : undefined,
    dir: sort !== "relevance" && dir !== defaultSearchDir(sort) ? dir : undefined,
    limit,
  });

  // Reading chips are single-kb only (per-kb history); federated trades the
  // chip for breadth. The hook is disabled (empty map) when kb is undefined.
  const progress = useReadingProgress(scope === "one" ? activeKb : undefined);

  const hitCount = res.hits.length;
  const scopeLabel = scope === "all" ? "all corpora" : (activeKb ?? "this kb");
  // Normalize the per-card score bar against the result set's strongest hit
  // (scores are mode-relative: RRF-fused, BM25, or vector-similarity).
  const scoreMax = useMemo(
    () =>
      res.hits.reduce(
        (m, h) => (h.score != null && h.score > m ? h.score : m),
        0,
      ),
    [res.hits],
  );
  // The sections of a search in all corpora: documents by corpus, then the
  // memories together (lib/searchSections.ts). What a corpus holds is known only
  // once the kb list is here; until then the hits are grouped by corpus alone,
  // and rows the reader already moved into (`held`) keep that order.
  const [held, setHeld] = useState<SearchHit[] | null>(null);
  const split = kbs !== NO_KBS && held !== res.hits;
  const transcripts = category === "memory-session";
  const groups = useMemo(() => {
    if (scope !== "all") return null;
    return split ? searchSections(res.hits, kbs, transcripts) : groupByKb(res.hits);
  }, [scope, split, res.hits, kbs, transcripts]);

  // W2.6a — the roving cursor over the flat results list. `groups` (the
  // federated scope=all view) renders sections, so the cursor's flat
  // index needs a running per-group offset; ungrouped is just `res.hits`
  // directly. Both branches mirror exactly what's rendered below (a card
  // only counts here if it's actually on screen).
  const flatResults = useMemo(() => {
    if (groups) return groups.flatMap((g) => g.hits.map((hit) => ({ hit, kb: hitKb(hit) })));
    return activeKb ? res.hits.map((hit) => ({ hit, kb: activeKb })) : [];
  }, [groups, res.hits, activeKb]);
  const groupOffsets = useMemo(() => {
    if (!groups) return null;
    const offsets = new Map<string, number>();
    let acc = 0;
    for (const g of groups) {
      offsets.set(g.key, acc);
      acc += g.hits.length;
    }
    return offsets;
  }, [groups]);

  const navigate = useNavigate();
  // Plain (non-virtualized) result list — no imperative scrollToIndex
  // handle to reach into, so this keeps its own small ref map and calls the
  // DOM directly, same spirit as VirtualGrid/VirtualList's handle but
  // scoped to what a flat, un-virtualized list actually needs.
  const cardEls = useRef<Map<number, HTMLElement>>(new Map());
  const registerCardEl = useCallback((index: number, el: HTMLElement | null) => {
    if (el) cardEls.current.set(index, el);
    else cardEls.current.delete(index);
  }, []);
  const scrollCursorIntoView = useCallback((index: number) => {
    cardEls.current.get(index)?.scrollIntoView({ block: "nearest" });
  }, []);
  const activateFocused = useCallback(
    (index: number) => {
      const r = flatResults[index];
      if (!r) return;
      void recordSearch(r.kb, q);
      navigate(artifactHref(r.kb, r.hit.source_relative));
    },
    [flatResults, navigate, q],
  );
  const cursor = useRovingCursor({
    rows: flatResults.length,
    onActivate: activateFocused,
    scrollToIndex: scrollCursorIntoView,
    enabled: flatResults.length > 0,
  });
  const movedIn = cursor.focusedIndex >= 0;
  useEffect(() => {
    if (movedIn && kbs === NO_KBS) setHeld(res.hits);
  }, [movedIn, kbs, res.hits]);
  // The results are one tab stop, and the focus follows the cursor inside them.
  const resultsRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    followCursor(resultsRef.current);
  }, [cursor.focusedIndex]);
  const { setFocusedIndex } = cursor;
  const enterResults = useCallback(() => {
    const first = resultsRef.current?.querySelector<HTMLElement>(".kb-search-card__link");
    if (!first) return;
    setFocusedIndex(0);
    first.focus();
  }, [setFocusedIndex]);
  const stop = Math.max(0, cursor.focusedIndex);
  const card = (hit: SearchHit, kb: string, index: number, rest: Pick<SearchResultCardProps, "progress" | "showCorpus" | "rank" | "total">) => {
    const isFocused = cursor.focusedIndex === index;
    return (
      <div
        key={`${kb}:${hit.id}`}
        ref={(el) => {
          registerCardEl(index, el);
        }}
        className={isFocused ? "kb-search-card--focused" : undefined}
        role="listitem"
        data-kb-index={index}
        data-kb-cursor={isFocused ? "true" : undefined}
      >
        <SearchResultCard
          hit={hit}
          kb={kb}
          query={q}
          scoreMax={scoreMax}
          mode={mode}
          tabStop={index === stop}
          {...rest}
        />
      </div>
    );
  };

  // FS5 — active-filter chips, derived from the same URL the rail reads.
  // Each chip's remove is the inverse of its rail setter; clear-all nulls
  // every filter axis but keeps q/mode/scope/kb/sort/limit.
  const removeFromCsv = (key: string, current: string[], value: string) => {
    const next = current.filter((v) => v !== value);
    set(key, next.length ? next.join(",") : null);
  };
  const chips: Chip[] = [];
  for (const r of read)
    chips.push({
      key: `read:${r}`,
      label: r.replace("_", " "),
      onRemove: () => removeFromCsv("read", read, r),
    });
  for (const t of tags)
    chips.push({
      key: `tag:${t}`,
      label: `tag: ${t}`,
      onRemove: () => removeFromCsv("tags", tags, t),
    });
  for (const t of excludeTags)
    chips.push({
      key: `xtag:${t}`,
      label: `−tag: ${t}`,
      onRemove: () => removeFromCsv("exclude_tags", excludeTags, t),
    });
  for (const s of status)
    chips.push({
      key: `status:${s}`,
      label: `status: ${s}`,
      onRemove: () => removeFromCsv("status", status, s),
    });
  for (const s of severity)
    chips.push({
      key: `sev:${s}`,
      label: `severity: ${s}`,
      onRemove: () => removeFromCsv("severity", severity, s),
    });
  for (const c of caps)
    chips.push({
      key: `cap:${c}`,
      label: c,
      onRemove: () => removeFromCsv("caps", caps, c),
    });
  if (category)
    chips.push({
      key: "category",
      label: `category: ${category}`,
      onRemove: () => set("category", null),
    });
  if (folder)
    chips.push({
      key: "folder",
      label: `folder: ${folder}`,
      onRemove: () => set("folder", null),
    });
  if (since)
    chips.push({
      key: "since",
      label: `${sinceField} ≤ ${since}`,
      onRemove: () => setMany({ since: null, since_field: null }),
    });
  if (session)
    chips.push({
      key: "session",
      label: "session",
      onRemove: () => set("session", null),
    });
  if (list)
    chips.push({
      key: "list",
      label: "list",
      onRemove: () => set("list", null),
    });
  // W1.search item 1.b/4 — the "read during" window is a removable chip
  // like every other facet (this is its only render location: the rail's
  // TemporalScrubber owns the inputs, not a second chip affordance).
  if (readFrom != null || readTo != null)
    chips.push({
      key: "read_during",
      label: formatReadWindow(readFrom, readTo),
      onRemove: () => setMany({ read_from: null, read_to: null }),
    });
  const clearAll = () =>
    setMany({
      read: null,
      tags: null,
      exclude_tags: null,
      status: null,
      severity: null,
      caps: null,
      category: null,
      folder: null,
      since: null,
      since_field: null,
      session: null,
      list: null,
      read_from: null,
      read_to: null,
    });

  // FS6 — browse mode. With no query, any active filter / non-relevance
  // sort runs an empty-query browse (the daemon lists + filters + sorts);
  // the empty state only shows when there's truly nothing to do. `chips`
  // already enumerates every active filter, so its length is `hasFilters`.
  const hasFilters = chips.length > 0;
  const hasSort = sort !== "relevance";
  const browse = !q.trim() && (hasFilters || hasSort);
  const showResults = q.trim().length > 0 || browse;
  const unit = browse ? "artifact" : "result";

  // FS10 — on mobile the rail moves into a drawer; the same prop-driven
  // SearchRail element renders either inline (desktop) or in the sheet.
  const isMobile = useIsMobile();
  const [filtersOpen, setFiltersOpen] = useState(false);
  // PHUI2 LIB: the Saved sheet and the filters sheet are both modal, so at most one is open.
  const [savedOpen, setSavedOpen] = useState(false);
  const [filtersDetent, setFiltersDetent] = useState<Detent>("full");
  const rail = (
    <SearchRail
      scope={scope}
        category={category}
        folder={folder}
        read={read}
        tags={tags}
        excludeTags={excludeTags}
        status={status}
        severity={severity}
        caps={caps}
        since={since}
        sinceField={sinceField}
        session={session}
        list={list}
        readFrom={readFrom}
        readTo={readTo}
        activeKb={activeKb}
        defaultSearchCategory={activeKbMeta?.default_search_category}
        set={set}
        setMany={setMany}
      />
  );

  // OL R5 — mode/scope/results/sort as one ViewBar. KbSummary.embedding_model
  // says up front whether the kb(s) can run a model-backed mode; the daemon's
  // own refusal stays the fallback (federated scope with mixed kbs, or a
  // listing that has not loaded): once a model-backed mode fails with it, that
  // kb (or the federated scope) keeps hybrid/semantic disabled with the reason.
  const noModelKey = scope === "all" ? "*" : (activeKb ?? "");
  const [noModelKeys, setNoModelKeys] = useState<ReadonlySet<string>>(new Set());
  const refusedNow = mode !== "keyword" && isNoEmbeddingModelError(res.error);
  useEffect(() => {
    if (refusedNow) setNoModelKeys((prev) => new Set(prev).add(noModelKey));
  }, [refusedNow, noModelKey]);
  const noModel =
    refusedNow || noModelKeys.has(noModelKey) || kbHasNoEmbeddingModel(kbs, scope, activeKb);
  const clusters = buildSearchClusters({
    mode,
    scope,
    limit,
    sort,
    noModel,
    onMode: (m) => set("mode", m === "hybrid" ? null : m),
    // Switching scope clears the single-kb-only facets in one navigate
    // (folder/tags/session/list are per-corpus; category may not exist
    // cross-kb).
    onScope: (sc) =>
      setMany({
        scope: sc === "one" ? null : "all",
        category: null,
        folder: null,
        tags: null,
        exclude_tags: null,
        session: null,
        list: null,
      }),
    onLimit: (n) => set("limit", n === DEFAULT_LIMIT ? null : String(n)),
    onSort: (sk) =>
      setMany({
        sort: sk === "relevance" ? null : sk,
        dir: null,
      }),
    ...(isMobile
      ? {
          dirToggle: {
            dir,
            onToggle: () => {
              const flipped: SortDir = dir === "desc" ? "asc" : "desc";
              setMany({ dir: flipped !== defaultSearchDir(sort) ? flipped : null });
            },
          },
        }
      : {}),
  });
  const countText = res.pending
    ? browse
      ? "looking…"
      : "searching…"
    : `${hitCount} ${unit}${hitCount === 1 ? "" : "s"}`;
  // A daemon with no knowledge base answers no search.
  const noKb = scope === "one" && !activeKb && !kbsPending;

  return (
    <div className="kb-search">
      {!isMobile && rail}
      <div className="kb-search__main">
        <h1 className="gallery-sr">Search</h1>
        <div className="kb-search__topbar">
          {isMobile && (
            <button
              type="button"
              className="kb-search__filters-btn"
              onClick={() => {
                setSavedOpen(false);
                setFiltersOpen(true);
              }}
              aria-label="open filters"
              title={chips.length > 0 ? `Filters · ${chips.length}` : "Filters"}
            >
              <Icon.Filter aria-hidden="true" />
              {chips.length > 0 && (
                <span className="kb-search__filters-badge" aria-hidden="true">
                  {chips.length}
                </span>
              )}
            </button>
          )}
          <SearchInput
            value={q}
            onChange={(next) => set("q", next || null)}
            onDown={enterResults}
            phone={isMobile}
          />
          <SearchSavedBar
            {...(isMobile
              ? {
                  sheetOpen: savedOpen,
                  onSheetOpenChange: (o: boolean) => {
                    if (o) setFiltersOpen(false);
                    setSavedOpen(o);
                  },
                }
              : {})}
            kb={activeKb}
            onApplyQuery={(qq, m) =>
              setMany({
                q: qq || null,
                mode: m && m !== "hybrid" ? m : null,
              })
            }
          />
        </div>
        <SearchViewBar
          clusters={clusters}
          noModel={noModel}
          lead={
            !showResults ? undefined : isMobile ? (
              <span className="kb-search__meta" role="status">
                <span className="kb-search__count">{countText}</span>
                {!res.pending && res.cacheHit && <span className="kb-search__cache">cached</span>}
              </span>
            ) : (
              // DKLIBB: the desktop meta line lives in the bar's lead (the page's one `.kb-search__meta`).
              <span className="kb-search__meta" role="status">
                <span className="kb-search__count">{countText}</span>
                {!browse && (
                  <>
                    <span className="kb-search__dot">·</span>
                    <span>{mode}</span>
                  </>
                )}
                <span className="kb-search__dot">·</span>
                <span>{scopeLabel}</span>
                {!res.pending && res.ms != null && (
                  <>
                    <span className="kb-search__dot">·</span>
                    <span>{res.ms}ms</span>
                  </>
                )}
                {!res.pending && res.cacheHit && <span className="kb-search__cache">cached</span>}
              </span>
            )
          }
          renderSort={() => (
            <SearchSortControl
              sort={sort}
              dir={dir}
              hideDir={isMobile}
              onSort={(sk, d) =>
                setMany({
                  sort: sk === "relevance" ? null : sk,
                  dir: sk !== "relevance" && d !== defaultSearchDir(sk) ? d : null,
                })
              }
            />
          )}
        />
        <SearchChipBar chips={chips} onClearAll={clearAll} />

        {!showResults ? (
          <>
            <EmptyState
              icon={<Icon.Search />}
              title="Search the knowledge base"
              hint={
                isMobile
                  ? "Type what you are looking for, or open the filters to browse."
                  : "Type what you are looking for, or pick a filter to browse. For a quick jump from any page, press Ctrl+K."
              }
            />
            {/* item 1.d — zero-hit memory: quiet retry chips for past
                queries that came back empty, only on this true landing
                state (not the zero-HITS state below, which gets the
                fuller ZeroHitRecovery treatment). */}
            <RecentMisses kb={activeKb} onRetry={(qq) => set("q", qq)} />
          </>
        ) : (
          <div className="kb-search__results" ref={resultsRef} aria-busy={res.pending}>
            {noKb ? (
              <StateCard
                kind="degraded"
                title="There is nothing to search"
                reason="The list of knowledge bases is empty or could not be read."
                actions={[{ key: "retry", label: "Try again", onClick: () => window.location.reload() }]}
              />
            ) : res.error ? (
              refusedNow ? (
                <StateCard
                  kind="refused"
                  title="Hybrid and semantic search are not available"
                  reason={`${activeKb ? `Kb ${activeKb}` : "A corpus in this search"} has no embedding model, so ${mode} mode cannot run. Keyword search needs no model.`}
                  cli={`kb model set <model> --kb ${activeKb ?? "<kb>"}`}
                  actions={[
                    {
                      key: "use-keyword",
                      label: "Use keyword search",
                      onClick: () => set("mode", "keyword"),
                    },
                  ]}
                />
              ) : (
                <StateCard
                  kind="degraded"
                  title="Search failed"
                  reason={res.error}
                  actions={[{ key: "retry", label: "Try again", onClick: res.retry }]}
                />
              )
            ) : hitCount === 0 && res.pending ? (
              <LoadingRows rows={6} rowHeight="118px" label="Searching" />
            ) : hitCount === 0 ? (
              <>
                <StateCard
                  kind="empty"
                  title="No matches"
                  reason={
                    browse
                      ? "Nothing here matches all these filters. Clear one, or look at the ideas below."
                      : hasFilters
                        ? "Try other words or clear a filter, or look at the ideas below."
                        : "Try other words, or look at the ideas below."
                  }
                />
                {/* item 1 — never-empty search: bounded probe chips for
                    nearby escapes (mode/scope/filters) plus the museum
                    delta (top facet examples + a deterministic sample
                    deck), so a zero-hit page is never a dead end. */}
                <ZeroHitRecovery
                  q={q}
                  mode={mode}
                  scope={scope}
                  kb={wireKb}
                  activeKb={activeKb}
                  filters={{
                    category: category || undefined,
                    folder: folder || undefined,
                    tags: tags.length ? tags : undefined,
                    excludeTags: excludeTags.length ? excludeTags : undefined,
                    status: status.length ? status : undefined,
                    severity: severity.length ? severity : undefined,
                    caps: caps.length ? caps : undefined,
                    since: since || undefined,
                    sinceField: since ? sinceField : undefined,
                    session: session || undefined,
                    list: list || undefined,
                    readFrom: readFrom ?? undefined,
                    readTo: readTo ?? undefined,
                  }}
                  hasFilters={hasFilters}
                  noModel={noModel}
                  set={set}
                  setMany={setMany}
                />
              </>
            ) : groups ? (
              groups.map((g) => {
                const base = groupOffsets?.get(g.key) ?? 0;
                return (
                  <section key={g.key} className="kb-search-group">
                    <header className="kb-search-group__h">
                      <h2 className="kb-search-group__name">{g.title}</h2>
                      <span className="kb-search-group__ct">{g.hits.length}</span>
                    </header>
                    <div className="kb-search__cards" role="list" aria-label={`Results in ${g.title}`}>
                      {g.hits.map((h, i) =>
                        card(h, hitKb(h), base + i, { showCorpus: true, rank: i + 1, total: g.hits.length }),
                      )}
                    </div>
                  </section>
                );
              })
            ) : activeKb ? (
              <>
                <h2 className="gallery-sr">Results</h2>
                <div className="kb-search__cards" role="list" aria-label="Results">
                  {res.hits.map((h, i) =>
                    card(h, activeKb, i, {
                      progress: progress.get(h.id),
                      rank: i + 1,
                      total: res.hits.length,
                    }),
                  )}
                </div>
              </>
            ) : null}

            {/* lance search has no offset — "show more" re-queries at a
                higher limit (not an append), capped at the server's 200. */}
            {!res.error && hitCount >= limit && limit < 200 && (
              <button
                type="button"
                className="kb-search__more"
                onClick={() => set("limit", String(clampLimit(limit * 2)))}
              >
                Show more (up to {clampLimit(limit * 2)})
              </button>
            )}
          </div>
        )}
        {q.trim() !== "" && !res.pending && (
          <SearchElsewhere q={q.trim()} kbs={kbs} memoriesShown={groups?.some((g) => g.key === MEMORIES_KEY) ?? false} />
        )}
      </div>
      {isMobile && (
        <Sheet
          open={filtersOpen}
          detent={filtersDetent}
          onDetentChange={setFiltersDetent}
          onClose={() => setFiltersOpen(false)}
          title="search filters"
          titleHidden
          peek="50dvh"
          full="92dvh"
          id="kb-search-filters"
        >
          {rail}
        </Sheet>
      )}
    </div>
  );
}

/// The way on from the documents: memories and sessions have their own pages, and
/// the words go along. One quiet line without counts, so nothing more is asked.
/// A page this install has nothing for is left out, and so is Memory when its
/// hits are already on this page.
export function SearchElsewhere({
  q,
  kbs,
  memoriesShown,
}: {
  q: string;
  kbs: readonly CorpusRow[];
  memoriesShown: boolean;
}) {
  const words = encodeURIComponent(q);
  const links = [
    { kind: "memory", label: "Memory", to: `/memory?q=${words}`, show: !memoriesShown },
    { kind: "sessions", label: "Sessions", to: `/sessions?q=${words}`, show: true },
  ].filter((l) => l.show && kbs.some((k) => kindOf(k) === l.kind));
  if (links.length === 0) return null;
  return (
    <p className="kb-search__elsewhere" data-testid="search-elsewhere">
      Search this in:{" "}
      {links.map((l, i) => (
        <span key={l.kind}>
          {i > 0 ? ", " : ""}
          <Link to={l.to}>{l.label}</Link>
        </span>
      ))}
    </p>
  );
}

// Local controlled input that buffers keystrokes and flushes to the URL on
// a short debounce, so the address bar (and the query key) don't thrash per
// keystroke — mirrors useDocs' "debounce the key" pattern. Adopts external
// URL changes (back button, popup escalation, saved-query restore) while
// ignoring the echo of its own debounced write.
export function SearchInput({
  value,
  onChange,
  onDown,
  phone = false,
}: {
  value: string;
  onChange: (next: string) => void;
  /** Arrow down: the keyboard goes on to the results. */
  onDown?: () => void;
  /** Phone only: no autofocus over an existing query (it would raise the keyboard on a results page), and the
   *  keyboard's action key reads "search". Desktop takes the focus over a query too and keeps its exact markup. */
  phone?: boolean;
}) {
  const [draft, setDraft] = useState(value);
  const inputRef = useRef<HTMLInputElement>(null);
  const onChangeRef = useRef(onChange);
  const lastWrittenRef = useRef(value);
  onChangeRef.current = onChange;

  useEffect(() => {
    if (value !== lastWrittenRef.current) {
      lastWrittenRef.current = value;
      setDraft(value);
    }
  }, [value]);

  useEffect(() => {
    if (phone && value) return;
    // A menu opened while this page was loading keeps the focus: without it, it would close.
    if (document.activeElement?.closest("[data-kb-menu-item], .kb-picker")) return;
    inputRef.current?.focus();
    // Mount only: a later query change must never steal focus.
  }, []);

  useEffect(() => {
    if (draft === value) return;
    const t = setTimeout(() => {
      lastWrittenRef.current = draft;
      onChangeRef.current(draft);
    }, 110);
    return () => clearTimeout(t);
  }, [draft, value]);

  return (
    <div className="kb-search__box">
      {!phone && <Icon.Search />}
      <input
        ref={inputRef}
        type="search"
        className="kb-search__input"
        placeholder="Search the knowledge base…"
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
          if (e.key === "ArrowDown") {
            e.preventDefault();
            onDown?.();
          } else if (e.key === "Enter" && draft !== value) {
            // Enter asks now, without waiting out the debounce.
            lastWrittenRef.current = draft;
            onChangeRef.current(draft);
          }
        }}
        aria-label="search query"
        {...(phone ? { enterKeyHint: "search" as const } : {})}
      />
      {!phone && draft !== "" && (
        <button
          type="button"
          className="kb-search__clear"
          aria-label="clear search"
          title="clear search"
          onClick={() => {
            // Clear is a deliberate action, not typing: write the empty query now (no debounce) and keep focus.
            lastWrittenRef.current = "";
            setDraft("");
            onChangeRef.current("");
            inputRef.current?.focus();
          }}
        >
          <Icon.X aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
