import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import type { KbSummary, SearchHit, SearchMode } from "../api/client";
import type { RecollectSessionOut } from "../api/generated/RecollectSessionOut";
import { recordSearch } from "../api/history";
import { OpenTermsProvider } from "../components/ContinueInTerminal";
import Panel from "../components/library/Panel";
import ConversationCard, { conversationHref } from "../components/search/ConversationCard";
import FoundPart from "../components/search/FoundPart";
import SearchChipBar, { type Chip } from "../components/search/SearchChipBar";
import SearchFilter from "../components/search/SearchFilter";
import SearchInput from "../components/search/SearchInput";
import SearchResultCard from "../components/search/SearchResultCard";
import SearchStart from "../components/search/SearchStart";
import ZeroHitRecovery from "../components/search/ZeroHitRecovery";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { useKbs } from "../hooks/useKbs";
import { useRovingCursor } from "../hooks/useRovingCursor";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import { useSearchResults } from "../hooks/useSearchResults";
import { useUrl } from "../hooks/useUrl";
import { useWideSearch, WIDE_LIMIT, type Part } from "../hooks/useWideSearch";
import { artifactHref } from "../lib/artifactHref";
import { defaultKb, kindOf } from "../lib/corpora";
import { followCursor } from "../lib/cursorFocus";
import { docKey, setLastSearchUrl } from "../lib/lastGalleryUrl";
import { isNoEmbeddingModelError, kbHasNoEmbeddingModel, searchMode, wayLabel } from "../lib/searchControls";
import { activeSearchFilters, NO_SEARCH_FILTERS, ofOneCorpus, searchFilters } from "../lib/searchFilters";
import {
  documentsElsewhere,
  hitKb,
  lookOf,
  LOOKS,
  looksOf,
  memoryHits,
  SHOWN,
  type Look,
} from "../lib/searchParts";
import { defaultSearchDir, SEARCH_SORTS, type SearchSort, type SortDir } from "../lib/searchSort";
import "../styles/library.css";

const NO_KBS: KbSummary[] = [];
const NO_HITS: SearchHit[] = [];
const MAX_LIMIT = 200;

function clampLimit(raw: string | null): number {
  const n = Number(raw);
  return Number.isFinite(n) && n > 0 ? Math.min(MAX_LIMIT, Math.max(20, Math.round(n))) : WIDE_LIMIT;
}

// The page Search: one field over everything kb holds. The corpus you are in answers first; the other corpora, the
// conversations and the memories come under it, each a group of its own in one fixed order (a conversation is never
// ranked among documents, #11). A group is shown only when every group above it is complete, so what is on the screen
// never moves. The whole question is in the address: `q`, `kb`, `kind`, the filters, `mode`, `sort`, `limit`.
export default function SearchRoute() {
  return (
    <OpenTermsProvider>
      <SearchPage />
    </OpenTermsProvider>
  );
}

type Row = { hit: SearchHit; kb: string; talk?: undefined } | { talk: RecollectSessionOut; hit?: undefined; kb?: undefined };

type Group = {
  id: "here" | "elsewhere" | "conversations" | "memories";
  title: string;
  /** false: the answer to this question is still on its way. */
  settled: boolean;
  /** How many the answer holds; `rows` is what is shown of it. */
  found: number;
  rows: Row[];
  failed?: string;
  missing: readonly string[];
  /** It is being asked again. */
  busy?: boolean;
  onRetry: () => void;
  foot?: ReactNode;
};

const docRows = (hits: readonly SearchHit[], kb?: string): Row[] => hits.map((hit) => ({ hit, kb: kb ?? hitKb(hit) }));

function SearchPage() {
  const { params, set, setMany, navigate } = useUrl();
  const loc = useLocation();
  // Coming back from a result lands where the list was left; the address is the key (#31).
  useScrollRestoration(loc.pathname + loc.search);
  const phone = useIsMobile();
  const [nowMs] = useState(() => Date.now());

  const q = params.get("q") || "";
  const words = q.trim();
  useDocumentTitle(q ? `Search · ${q}` : "Search");
  // What was in the field when Enter was pressed: the wide search does not wait for more letters then.
  const [entered, setEntered] = useState<string | null>(null);

  const filters = searchFilters(params);
  const active = activeSearchFilters(params);
  const filtered = active.length > 0;
  const rawSort = params.get("sort");
  const sort: SearchSort = SEARCH_SORTS.some((s) => s.key === rawSort) ? (rawSort as SearchSort) : "relevance";
  const rawDir = params.get("dir");
  const dir: SortDir = rawDir === "asc" || rawDir === "desc" ? rawDir : defaultSearchDir(sort);
  const order = {
    sort: sort !== "relevance" ? sort : undefined,
    dir: sort !== "relevance" && dir !== defaultSearchDir(sort) ? dir : undefined,
  };
  const limit = clampLimit(params.get("limit"));
  const browse = words === "" && (filtered || sort !== "relevance");
  const asked = words !== "" || browse;

  // The corpus you are in: the address, else the first one with documents, as the header says (#33). What each corpus
  // holds decides who is asked, so nothing is asked before the list is here.
  const { data: kbs = NO_KBS, isPending: listing } = useKbs();
  const activeKb = params.get("kb") || defaultKb(kbs) || undefined;
  const activeRow = kbs.find((k) => k.name === activeKb);
  const holdsDocuments = !activeRow || kindOf(activeRow) === "documents" || kindOf(activeRow) === "files";
  const here = params.get("scope") !== "all" && (holdsDocuments || filtered || browse) ? activeKb : undefined;
  const noKb = !listing && kbs.length === 0 && !activeKb;
  const ready = !listing && !noKb && asked;

  const offered = looksOf(kbs);
  // An old address asked for the session transcripts with a category; they are the conversations now.
  const transcripts = params.get("category") === "memory-session";
  const wanted = params.get("kind") === null && transcripts && words !== "" ? "conversations" : lookOf(params.get("kind"));
  const look: Look = offered.length === 1 ? "documents" : offered.includes(wanted) ? wanted : "all";
  const ofDocuments = look === "all" || look === "documents";
  const others = kbs.length === 0 || kbs.some((k) => k.name !== here && ["documents", "files"].includes(kindOf(k)));

  const askHere = ready && ofDocuments && here !== undefined;
  const askElsewhere = ready && ofDocuments && others && (here === undefined || (words !== "" && !ofOneCorpus(filters)));
  // A filter is about documents. With one in force All holds nothing else, or the filter would seem not to work.
  const askKind = (kind: Look) => ready && words !== "" && offered.includes(kind) && (look === kind || (look === "all" && !filtered));
  const askConversations = askKind("conversations");
  const askMemories = askKind("memories");

  const askedMode = params.get("mode");
  const mode: SearchMode = searchMode(askedMode, kbHasNoEmbeddingModel(kbs, here ? "one" : "all", here));
  const res = useSearchResults({ q, mode, scope: "one", kb: askHere ? here : undefined, ...filters, ...order, limit });
  const wide = useWideSearch({
    q: words,
    entered,
    documents: askElsewhere,
    conversations: askConversations,
    memories: askMemories,
    except: here,
    mode: searchMode(askedMode, kbHasNoEmbeddingModel(kbs, "all", undefined)),
    filters: { ...filters, ...order, limit },
  });

  // "Show more" asks the same question for a longer answer: the rows stay, and so does everything under them.
  const question = JSON.stringify([words, mode, here, filters, order]);
  const answered = useRef<string | null>(null);
  // While the corpus is being changed the rows at hand are of the one before: under the new name each would lead to
  // a document that is not there.
  const rowsOf = useRef<string | undefined>(undefined);
  const hereSettled = !res.pending || answered.current === question;
  useEffect(() => {
    if (!askHere || res.pending) return;
    answered.current = question;
    rowsOf.current = here;
  }, [askHere, res.pending, question, here]);
  const hereHits = res.pending && rowsOf.current !== undefined && rowsOf.current !== here ? NO_HITS : res.hits;

  // A corpus without a model refuses to search by meaning. The list of corpora says so beforehand; when it did not,
  // the refusal does, and the corpus is remembered.
  const refused = askHere && mode !== "keyword" && isNoEmbeddingModelError(res.error);
  const [refusals, setRefusals] = useState<ReadonlySet<string>>(new Set());
  useEffect(() => {
    if (refused && here) setRefusals((prev) => new Set(prev).add(here));
  }, [refused, here]);
  const noModel = (here !== undefined && refusals.has(here)) || kbHasNoEmbeddingModel(kbs, here ? "one" : "all", here);
  const hereError = askHere && !res.pending ? res.error : null;

  const show = (kind: Look) =>
    setMany({ kind: kind === "all" ? null : kind, limit: null, ...(transcripts ? { category: null } : {}) });

  // All is a few of each, so every kind is in sight; one kind, or a filter, is the whole answer.
  const few = look === "all" && !filtered && !browse;
  const cut = (rows: Row[], n: number) => (few ? rows.slice(0, n) : rows);
  const more = (label: string, kind: Look, found: number, n: number) =>
    few && found > n ? (
      <button type="button" className="kb-lib__all" onClick={() => show(kind)}>
        {label}
      </button>
    ) : undefined;
  const longer = (found: number) =>
    !few && found >= limit && limit < MAX_LIMIT ? (
      <button
        type="button"
        className="kb-lib__older kb-search__more"
        onClick={() => set("limit", String(Math.min(MAX_LIMIT, limit * 2)))}
      >
        Show more
      </button>
    ) : undefined;
  const wideGroup = <T,>(
    id: Group["id"],
    title: string,
    part: Part<T>,
    rows: Row[],
    n: number,
    failed: string,
    foot: ReactNode,
  ): Group => ({
    id,
    title,
    settled: part.state !== "waiting",
    found: rows.length,
    rows: cut(rows, n),
    failed: part.state === "failed" ? failed : undefined,
    missing: part.missing,
    busy: part.busy,
    onRetry: part.retry,
    foot,
  });

  const groups: Group[] = [];
  if (askHere && here && !hereError) {
    groups.push({
      id: "here",
      title: `In ${here}`,
      settled: hereSettled,
      found: hereHits.length,
      rows: cut(docRows(hereHits, here), SHOWN.here),
      missing: [],
      onRetry: res.retry,
      foot: more(`More in ${here}`, "documents", hereHits.length, SHOWN.here) ?? longer(hereHits.length),
    });
  }
  if (askElsewhere) {
    // One "Show more" is enough: the one under the first group makes both answers longer.
    const above = askHere && hereHits.length >= limit;
    const rows = docRows(documentsElsewhere(wide.documents.rows, kbs, here));
    groups.push(
      wideGroup(
        "elsewhere",
        here ? "In other corpora" : "Documents",
        wide.documents,
        rows,
        here ? SHOWN.elsewhere : SHOWN.here,
        here ? "The other corpora did not answer." : "The corpora did not answer.",
        more(here ? "More in other corpora" : "More documents", "documents", rows.length, here ? SHOWN.elsewhere : SHOWN.here) ??
          (above ? undefined : longer(rows.length)),
      ),
    );
  }
  if (askConversations) {
    const rows = wide.conversations.rows.map((talk): Row => ({ talk }));
    groups.push(
      wideGroup(
        "conversations",
        "Conversations",
        wide.conversations,
        rows,
        SHOWN.conversations,
        "The search in conversations did not answer.",
        more("More conversations", "conversations", rows.length, SHOWN.conversations) ??
          (look === "conversations" ? <Onward to="/sessions" words={words} label="Look on the page Sessions" /> : undefined),
      ),
    );
  }
  if (askMemories) {
    const rows = docRows(memoryHits(wide.memories.rows, kbs));
    groups.push(
      wideGroup(
        "memories",
        "Memories",
        wide.memories,
        rows,
        SHOWN.memories,
        "The memories did not answer.",
        more("More memories", "memories", rows.length, SHOWN.memories) ??
          (look === "memories" ? <Onward to="/memory" words={words} label="Look on the page Memory" /> : undefined),
      ),
    );
  }

  // The groups in sight: all that are complete up to the first that is not. That one keeps the rows it had.
  const at = groups.findIndex((g) => !g.settled);
  const waiting = at >= 0 || (asked && listing);
  const complete = at < 0 ? groups : groups.slice(0, at);
  const seen = at < 0 ? groups : groups.slice(0, at + 1);
  const drawn = seen.filter((g) => g.rows.length > 0 || (g.settled && (g.failed !== undefined || g.missing.length > 0)));
  const hereEmpty = complete.some((g) => g.id === "here" && g.found === 0);
  const nothing = ready && !waiting && !hereError && drawn.length === 0;
  const rows = drawn.flatMap((g) => g.rows);

  // The back arrow of a document leads to these results (lib/lastGalleryUrl.ts). Rows of the question before are not
  // of this address, and are left out.
  const answeredKeys = complete.flatMap((g) => g.rows.flatMap((r) => (r.hit ? [docKey(r.kb, r.hit.id)] : []))).join("\n");
  useEffect(() => {
    if (answeredKeys === "") return;
    setLastSearchUrl(loc.pathname + loc.search, activeKb ?? null, new Set(answeredKeys.split("\n")));
  }, [answeredKeys, loc.pathname, loc.search, activeKb]);

  // The words are remembered where the person looked for them, wherever the answer was: the page offers them again there
  // (components/search/SearchStart.tsx).
  const remember = useCallback(() => {
    if (activeKb) void recordSearch(activeKb, q);
  }, [activeKb, q]);

  // One cursor over every group. A group that arrives comes after the others, so a row keeps its number.
  const items = useRef<Map<number, HTMLElement>>(new Map());
  // One and the same function: the cursor scrolls to its row again whenever this one is new, and the page would jump
  // back at every answer.
  const toRow = useCallback((index: number) => items.current.get(index)?.scrollIntoView({ block: "nearest" }), []);
  const cursor = useRovingCursor({
    rows: rows.length,
    onActivate: (index) => {
      const r = rows[index];
      if (!r) return;
      remember();
      if (r.talk) {
        navigate(conversationHref(r.talk));
        return;
      }
      navigate(artifactHref(r.kb, r.hit.source_relative));
    },
    scrollToIndex: toRow,
    enabled: rows.length > 0,
  });
  const { focusedIndex, setFocusedIndex } = cursor;
  // The results are one tab stop, and the focus follows the cursor inside them.
  const resultsRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    followCursor(resultsRef.current);
  }, [focusedIndex]);
  const enterResults = useCallback(() => {
    const first = resultsRef.current?.querySelector<HTMLElement>(".kb-search-card__link");
    if (!first) return;
    setFocusedIndex(0);
    first.focus();
  }, [setFocusedIndex]);
  const stop = Math.max(0, focusedIndex);

  const item = (r: Row, index: number, group: Group) => {
    const on = focusedIndex === index;
    const tabStop = index === stop;
    return (
      <div
        key={r.talk ? r.talk.session_id : docKey(r.kb, r.hit.id)}
        ref={(el) => {
          if (el) items.current.set(index, el);
          else items.current.delete(index);
        }}
        className={on ? "kb-search-card--focused" : undefined}
        role="listitem"
        data-kb-index={index}
        data-kb-cursor={on ? "true" : undefined}
      >
        {r.talk ? (
          <ConversationCard session={r.talk} query={q} nowMs={nowMs} tabStop={tabStop} onOpen={remember} />
        ) : (
          <SearchResultCard
            hit={r.hit}
            kb={r.kb}
            query={q}
            nowMs={nowMs}
            showCorpus={group.id === "elsewhere"}
            brief={few && group.id === "memories"}
            tabStop={tabStop}
            onOpen={remember}
          />
        )}
      </div>
    );
  };

  // The order and the way of searching stand in the row of filters too when they are not the usual ones: the panel
  // is closed, and an answer that is ordered by title without a word is a riddle.
  const chips: Chip[] = active.map((f) => ({ key: f.key, label: f.label, onRemove: () => setMany(f.off) }));
  if (sort !== "relevance") {
    const label = SEARCH_SORTS.find((s) => s.key === sort)?.label ?? sort;
    chips.push({ key: "sort", label: `Order: ${label}${order.dir ? ", the other way round" : ""}`, onRemove: () => setMany({ sort: null, dir: null }) });
  }
  if (askedMode && mode !== searchMode(null, noModel)) {
    chips.push({ key: "mode", label: wayLabel(mode), onRemove: () => set("mode", null) });
  }
  const clearAll = () => setMany({ ...NO_SEARCH_FILTERS, sort: null, dir: null, mode: null });

  const [filterOpen, setFilterOpen] = useState(false);
  const filter = ofDocuments && (
    <Panel
      id="kb-search-filter"
      title="Filter"
      open={filterOpen}
      onClose={() => setFilterOpen(false)}
      phone={phone}
      wide
      trigger={
        phone ? (
          <IconBtn
            className="kb-lib__icon"
            label="Filter"
            badge={chips.length || undefined}
            icon={<Icon.Filter aria-hidden />}
            aria-haspopup="dialog"
            aria-expanded={filterOpen}
            onClick={() => setFilterOpen(!filterOpen)}
          />
        ) : (
          <button
            type="button"
            className="kb-lib__btn"
            aria-label={chips.length > 0 ? `Filter, ${chips.length} in force` : "Filter"}
            aria-haspopup="dialog"
            aria-expanded={filterOpen}
            onClick={() => setFilterOpen(!filterOpen)}
          >
            <Icon.Filter aria-hidden />
            Filter{chips.length > 0 ? ` (${chips.length})` : ""}
          </button>
        )
      }
    >
      <SearchFilter kb={here} params={params} mode={mode} noModel={noModel} sort={sort} set={set} setMany={setMany} />
    </Panel>
  );

  const further = others || offered.length > 1;
  const meta = listing || noKb ? "\u00a0" : here ? (further ? `${here} first, then the rest` : here) : "every corpus";

  return (
    <div className="kb-search">
      <div className="kb-lib__head">
        <PageHeader size="title" title="Search" meta={meta} actions={phone ? filter : undefined} />
        <SearchInput
          value={q}
          onChange={(next) => set("q", next || null)}
          onEnter={(typed) => setEntered(typed.trim())}
          onDown={enterResults}
          phone={phone}
        />
        {(!phone || listing || offered.length > 1) && (
          <div className="kb-lib__tools">
            <div className="kb-lib__where" role="group" aria-label="What to look for">
              {offered.length > 1 &&
                LOOKS.filter((l) => offered.includes(l.value)).map((l) => (
                  <button
                    key={l.value}
                    type="button"
                    className={`kb-lib__chip${look === l.value ? " is-on" : ""}`}
                    aria-pressed={look === l.value}
                    onClick={() => show(l.value)}
                  >
                    {l.label}
                  </button>
                ))}
            </div>
            {!phone && filter}
          </div>
        )}
        {ofDocuments && <SearchChipBar chips={chips} onClearAll={clearAll} />}
      </div>

      {noKb ? (
        <StateCard
          kind="degraded"
          title="There is nothing to search"
          reason="The list of corpora is empty or could not be read."
          actions={[{ key: "retry", label: "Try again", onClick: () => window.location.reload() }]}
        />
      ) : !asked ? (
        listing ? null : <SearchStart kb={activeKb} />
      ) : (
        <div className="kb-search__main" ref={resultsRef} aria-busy={waiting}>
          {refused ? (
            <StateCard
              kind="refused"
              title="This corpus cannot be searched by meaning"
              reason={`${here} has no model for the meaning. Its exact words can be searched.`}
              cli={`kb model set <model> --kb ${here}`}
              actions={[{ key: "use-keyword", label: "Search the exact words", onClick: () => set("mode", "keyword") }]}
            />
          ) : hereError ? (
            <StateCard
              kind="degraded"
              title={`${here} did not answer`}
              reason={hereError}
              actions={[{ key: "retry", label: "Try again", onClick: res.retry }]}
            />
          ) : hereEmpty && !nothing ? (
            <p className="kb-search__quiet">{browse ? `Nothing in ${here} matches.` : `Nothing in ${here} with these words.`}</p>
          ) : null}

          {look === "all" && filtered && words !== "" && offered.length > 1 && (
            <p className="kb-search__quiet">With a filter, only documents are shown.</p>
          )}

          {drawn.map((g) => {
            const first = rows.indexOf(g.rows[0]);
            return (
              <FoundPart
                key={g.id}
                id={g.id}
                title={g.title}
                count={g.rows.length}
                failed={g.failed}
                missing={g.missing}
                busy={g.busy}
                onRetry={g.onRetry}
                foot={g.foot}
              >
                {g.rows.map((r, i) => item(r, first + i, g))}
              </FoundPart>
            );
          })}

          {waiting &&
            (rows.length === 0 && !hereEmpty && !hereError ? (
              <LoadingRows rows={6} rowHeight="76px" label="Searching" />
            ) : at > 0 || hereError ? (
              <p className="kb-search__wait" role="status">
                Looking in the other places
              </p>
            ) : null)}

          {nothing && (
            <>
              <StateCard
                kind="empty"
                title="No matches"
                reason={browse ? "Nothing here has all these filters." : filtered ? "Try other words, or take a filter away." : "Try other words."}
              />
              {ofDocuments && (
                <ZeroHitRecovery
                  q={q}
                  mode={mode}
                  kb={here}
                  filters={filters}
                  hasFilters={filtered}
                  noModel={noModel}
                  set={set}
                  setMany={setMany}
                />
              )}
            </>
          )}
          {!waiting && rows.length > 0 && (
            <p className="gallery-sr" role="status">
              {rows.length} shown
            </p>
          )}
        </div>
      )}
    </div>
  );
}

/** The page that has all of a kind, with the same words. */
function Onward({ to, words, label }: { to: string; words: string; label: string }) {
  return (
    <Link className="kb-lib__all" to={`${to}?q=${encodeURIComponent(words)}`}>
      {label}
    </Link>
  );
}
