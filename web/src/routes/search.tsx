import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Link, useLocation } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import type { KbSummary, SearchHit, SearchMode } from "../api/client";
import { fetchTalkProjects } from "../api/found";
import type { FoundAbout } from "../api/generated/FoundAbout";
import type { FoundConversation } from "../api/generated/FoundConversation";
import type { FoundPost } from "../api/generated/FoundPost";
import type { SearchedKind } from "../api/generated/SearchedKind";
import { recordSearch } from "../api/history";
import { OpenTermsProvider } from "../components/ContinueInTerminal";
import Panel from "../components/library/Panel";
import BoardCard from "../components/search/BoardCard";
import ConversationCard, { AboutCard } from "../components/search/ConversationCard";
import FoundChoice from "../components/search/FoundChoice";
import FoundPart, { LatePart } from "../components/search/FoundPart";
import OpenCard from "../components/search/OpenCard";
import SearchChipBar, { type Chip } from "../components/search/SearchChipBar";
import SearchFilter from "../components/search/SearchFilter";
import SearchInput from "../components/search/SearchInput";
import SearchResultCard from "../components/search/SearchResultCard";
import SearchStart from "../components/search/SearchStart";
import ZeroHitRecovery, { WordNowhere } from "../components/search/ZeroHitRecovery";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { useKbs } from "../hooks/useKbs";
import { useNowTick } from "../hooks/useNowTick";
import { useRovingCursor } from "../hooks/useRovingCursor";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import { useSearchResults } from "../hooks/useSearchResults";
import { useSearchWords } from "../hooks/useSearchWords";
import { useSlates } from "../hooks/useSlates";
import { useUrl } from "../hooks/useUrl";
import { FEW_LIMIT, useWideSearch, WIDE_LIMIT, type Part, type Thing } from "../hooks/useWideSearch";
import { defaultKb, kindOf } from "../lib/corpora";
import { followCursor } from "../lib/cursorFocus";
import { pastedKind } from "../lib/foundRef";
import { runsText } from "../lib/foundRuns";
import { docKey, setLastSearchUrl } from "../lib/lastGalleryUrl";
import { isNoEmbeddingModelError, kbHasNoEmbeddingModel, searchMode, wayLabel } from "../lib/searchControls";
import { activeSearchFilters, NO_SEARCH_FILTERS, ofOneCorpus, searchFilters } from "../lib/searchFilters";
import {
  aboutWords,
  byWords,
  documentsElsewhere,
  hitKb,
  LATE_MS,
  lookOf,
  LOOKS,
  looksOf,
  memoryHits,
  SHOWN,
  tooLong,
  whenOf,
  whenRange,
  WHENS,
  type Look,
} from "../lib/searchParts";
import { defaultSearchDir, SEARCH_SORTS, type SearchSort, type SortDir } from "../lib/searchSort";
import "../styles/library.css";

const NO_KBS: KbSummary[] = [];
const NO_HITS: SearchHit[] = [];
const NO_ROWS: Row[] = [];
const NOT_LATE: { page: string; ids: readonly string[] } = { page: "", ids: [] };
const MAX_LIMIT = 200;
/** With more rows than this the words are not asked about. */
const LITTLE = 2;

function clampLimit(raw: string | null): number {
  const n = Number(raw);
  return Number.isFinite(n) && n > 0 ? Math.min(MAX_LIMIT, Math.max(20, Math.round(n))) : WIDE_LIMIT;
}

// The page Search: one field over everything kb holds. The corpus you are in answers first; past conversations, the
// other corpora, the memories and the boards come under it, each a group of its own in one fixed order (a conversation
// is never ranked among documents, #11). A pasted link or id is offered on top, to open.
//
// What is on the screen never moves: a group is shown only when every group above it is complete. One that is not here
// after LATE_MS becomes one line of a fixed height, the groups under it are shown, and its rows come when the person
// asks for them.
//
// The whole question is in the address: `q`, `kb`, `kind`, `limit`; under Documents the filters, `mode` and `sort`;
// under Conversations and Memories `when` and `project`; under Boards `when` and `board`.
export default function SearchRoute() {
  return (
    <OpenTermsProvider>
      <SearchPage />
    </OpenTermsProvider>
  );
}

type Row =
  | { k: "doc"; hit: SearchHit; kb: string }
  | { k: "talk"; talk: FoundConversation }
  | { k: "about"; about: FoundAbout }
  | { k: "post"; post: FoundPost }
  | { k: "thing"; thing: Thing };

type Group = {
  id: "open" | "here" | "elsewhere" | "conversations" | "memories" | "boards";
  title: string;
  /** What the line of a late group calls it. */
  name: string;
  /** false: the answer to this question is still on its way. */
  settled: boolean;
  /** Everything that was found; All shows the first few. */
  rows: Row[];
  /** Near, but without the words. */
  near: Row[];
  failed?: string;
  missing: readonly string[];
  /** It is being asked again. */
  busy?: boolean;
  /** Absent: asking again would answer the same. */
  onRetry?: () => void;
  note?: string;
  foot?: ReactNode;
};

/** What the one closed line under the results is called. */
const NEAR: Readonly<Record<Look, string>> = {
  all: "Close matches",
  documents: "Near in meaning",
  conversations: "About the same thing",
  memories: "Near in meaning",
  boards: "With some of these words",
};
const MORE = "There may be more. Another word narrows the search.";
/** Of a list without rows: "nothing" is true only of what was read. */
const UNREAD = "Not every conversation was read. Another word may find it.";
const LONG = "This text is too long to be looked for here. Try a part of it.";
const MORE_THINGS: Readonly<Record<string, string>> = {
  conversation_start: "More begin like this. Add more signs of the id.",
  terminal: "More conversations ran in it.",
};

/** One name of a project can be that of two, and the list and the address show the name. */
const called = (n: number | undefined) => (n !== undefined && n > 1 ? `${n} projects have this name. All of them are here.` : undefined);

/** No choice under Conversations, Memories or Boards. */
const NO_CHOICES: Record<string, null> = { when: null, project: null, board: null };

const rowKey = (r: Row): string => {
  switch (r.k) {
    case "doc":
      return docKey(r.kb, r.hit.id);
    case "talk":
      return r.talk.session_id;
    case "about":
      return `${r.about.session_id} ${r.about.helper_session ?? r.about.helper ?? ""}`;
    case "post":
      return `${r.post.board}#${r.post.seq}`;
    case "thing":
      return r.thing.thing.ref;
  }
};

/** Those of `lines` that there is a reason for, as one note. */
const notes = (...lines: (string | false | undefined)[]) => lines.filter(Boolean).join(" ") || undefined;

const docRows = (hits: readonly SearchHit[], kb?: string): Row[] => hits.map((hit) => ({ k: "doc", hit, kb: kb ?? hitKb(hit) }));

function SearchPage() {
  const { params, set, setMany } = useUrl();
  const loc = useLocation();
  // Coming back from a result lands where the list was left; the address is the key (#31).
  useScrollRestoration(loc.pathname + loc.search);
  const phone = useIsMobile();
  const nowMs = useNowTick(60_000);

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
  const narrowed = filtered || sort !== "relevance";
  const limit = clampLimit(params.get("limit"));

  // The corpus you are in: the address, else the first one with documents, as the header says (#33). What each corpus
  // holds decides who is asked, so nothing is asked before the list is here.
  const { data: kbs = NO_KBS, isPending: listing } = useKbs();
  const activeKb = params.get("kb") || defaultKb(kbs) || undefined;
  const activeRow = kbs.find((k) => k.name === activeKb);
  const holdsDocuments = !activeRow || kindOf(activeRow) === "documents" || kindOf(activeRow) === "files";
  const noKb = !listing && kbs.length === 0 && !activeKb;

  // The list the header reads too. When it cannot be read the boards are offered all the same: their search may work.
  const slates = useSlates();
  const offered = looksOf(kbs, slates.loading ? null : slates.error !== null || slates.slates.length > 0);
  // An old address asked for the session transcripts with a category; they are the conversations now. Filters are about
  // documents, so an old address with one opens these.
  const transcripts = params.get("category") === "memory-session" && words !== "";
  const named = lookOf(params.get("kind"));
  const wanted: Look = named !== "all" ? named : transcripts ? "conversations" : narrowed ? "documents" : "all";
  const look: Look = offered.length === 1 ? "documents" : offered.includes(wanted) ? wanted : "all";
  const ofDocuments = look === "all" || look === "documents";
  // All is a few of each, so every kind is in sight; one kind is the whole answer.
  const few = look === "all";
  const browse = words === "" && narrowed && look === "documents";
  const asked = words !== "" || browse;
  const ready = !listing && !noKb && asked;
  const here = params.get("scope") !== "all" && (holdsDocuments || narrowed) ? activeKb : undefined;
  const others = kbs.length === 0 || kbs.some((k) => k.name !== here && ["documents", "files"].includes(kindOf(k)));

  const askHere = ready && ofDocuments && here !== undefined;
  const askElsewhere = ready && ofDocuments && others && (here === undefined || (words !== "" && !ofOneCorpus(filters)));
  const askKind = (kind: Look) => ready && words !== "" && offered.includes(kind) && (look === kind || few);
  const askConversations = askKind("conversations");
  const askMemories = askKind("memories");
  const askBoards = askKind("boards");
  // Conversations and boards refuse a text of this length, so they are not asked and it is said.
  const long = tooLong(words);
  const pasted = useMemo(() => pastedKind(words), [words]);
  const askReference = ready && pasted !== null;

  const when = whenOf(params.get("when"));
  const project = params.get("project") || null;
  const board = params.get("board") || null;
  const ofProject = look === "conversations" || look === "memories";
  const chosen = ((ofProject || look === "boards") && when !== null) || (ofProject ? project !== null : look === "boards" && board !== null);
  const range = whenRange(when, nowMs);

  const askedMode = params.get("mode");
  const mode: SearchMode = searchMode(askedMode, kbHasNoEmbeddingModel(kbs, here ? "one" : "all", here));
  const wideMode: SearchMode = searchMode(askedMode, kbHasNoEmbeddingModel(kbs, "all", undefined));
  const res = useSearchResults({ q, mode, scope: "one", kb: askHere ? here : undefined, ...filters, ...order, limit });
  const terminals = useIdentity()?.terminal_admitted === true;
  const wide = useWideSearch({
    q: words,
    entered,
    reference: askReference,
    documents: askElsewhere,
    conversations: askConversations && !long,
    memories: askMemories,
    boards: askBoards && !long,
    terminals,
    except: here,
    mode: wideMode,
    filters: { ...filters, ...order, limit },
    talks: look === "conversations" ? { project: project ?? undefined, ...range } : undefined,
    kept: look === "memories" ? { project: project ?? undefined, ...range } : undefined,
    posts: look === "boards" ? { board: board ?? undefined, ...range } : undefined,
  });
  const projects = useQuery({
    queryKey: ["search-wide", "projects"] as const,
    enabled: ofProject,
    staleTime: 5 * 60_000,
    queryFn: ({ signal }) => fetchTalkProjects(signal),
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
    // A failure is no answer: while it is asked again, the corpus is late and not empty.
    answered.current = res.error === null ? question : null;
    rowsOf.current = here;
  }, [askHere, res.pending, res.error, question, here]);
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

  // Another kind is another page of the same words: what narrowed this one stays behind, or it would work unseen.
  const show = (kind: Look) =>
    setMany({
      ...NO_CHOICES,
      ...(kind === "documents" ? {} : { ...NO_SEARCH_FILTERS, sort: null, dir: null, mode: null }),
      kind: kind === "all" ? null : kind,
      limit: null,
    });
  // An old address with a filter has no kind in it. When its last filter goes, the page stays on the documents.
  const setDocuments = (patch: Record<string, string | null>) =>
    setMany(look === "documents" && offered.length > 1 ? { kind: "documents", ...patch } : patch);

  const more = (label: string, kind: Look, rows: readonly Row[]) =>
    few && rows.length > SHOWN ? (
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
  const wideGroup = <T, N>(
    part: Part<T, N>,
    g: Pick<Group, "id" | "title" | "rows" | "near" | "foot"> & { name?: string; failed: string; refused?: string; note?: string },
  ): Group => ({
    ...g,
    name: g.name ?? g.title,
    settled: part.state !== "waiting",
    failed: g.refused ?? (part.state === "failed" ? g.failed : undefined),
    // That the search for what is near did not answer matters where that is a part of the answer.
    missing: part.nearLate && (!few || g.rows.length === 0) ? [...part.missing, "the search by meaning"] : part.missing,
    busy: part.busy,
    onRetry: g.refused === undefined ? part.retry : undefined,
  });

  // The groups that were late, for this very question.
  const page = JSON.stringify([question, look, when, project, board]);
  const [late, setLate] = useState<{ page: string; ids: readonly string[] }>(NOT_LATE);
  const isLate = (g: Pick<Group, "id">) => late.page === page && late.ids.includes(g.id);
  // A late corpus that fails stays its line: the card that says so at length would push the others down.
  const hereFailed = hereError !== null && !isLate({ id: "here" });

  const groups: Group[] = [];
  if (askReference && pasted !== null) {
    groups.push(
      wideGroup(wide.reference, {
        id: "open",
        title: "Open",
        name: "What you pasted",
        rows: wide.reference.rows.map((thing): Row => ({ k: "thing", thing })),
        near: [],
        failed: "What you pasted could not be looked up.",
        note: wide.reference.more ? (MORE_THINGS[pasted] ?? "More have this name. Add the folder.") : undefined,
      }),
    );
  }
  if (askHere && here && !hereFailed) {
    const { found, near } = byWords(hereHits, mode === "semantic");
    const rows = docRows(found, here);
    groups.push({
      id: "here",
      title: `In ${here}`,
      name: here,
      settled: hereSettled,
      rows,
      near: docRows(near, here),
      failed: hereError ? `${here} did not answer.` : undefined,
      missing: [],
      onRetry: res.retry,
      note: !few && hereHits.length >= MAX_LIMIT ? MORE : undefined,
      foot: more(`More in ${here}`, "documents", rows) ?? longer(hereHits.length),
    });
  }
  const talks = wide.conversations.rows.map((talk): Row => ({ k: "talk", talk }));
  const conversations = askConversations
    ? wideGroup(wide.conversations, {
        id: "conversations",
        title: "Conversations",
        rows: talks,
        near: wide.conversations.near.map((about): Row => ({ k: "about", about })),
        failed: "The search in conversations did not answer.",
        refused: long ? LONG : undefined,
        note:
          wide.conversations.more && talks.length === 0
            ? UNREAD
            : few
              ? undefined
              : notes(talks.length > 0 && called(wide.conversations.called), wide.conversations.more && MORE),
        foot: more("More conversations", "conversations", talks),
      })
    : null;
  // Conversations stand before the documents of other corpora, and after those of the first group.
  if (conversations && here !== undefined) groups.push(conversations);
  if (askElsewhere) {
    // One "Show more" is enough: the one under the first group makes both answers longer.
    const above = askHere && hereHits.length >= limit;
    const hits = documentsElsewhere(wide.documents.rows, kbs, here);
    const { found, near } = byWords(hits, wideMode === "semantic");
    const rows = docRows(found);
    groups.push(
      wideGroup(wide.documents, {
        id: "elsewhere",
        title: here ? "In other corpora" : "Documents",
        name: here ? "Other corpora" : "Documents",
        rows,
        near: docRows(near),
        note: !few && hits.length >= MAX_LIMIT ? MORE : undefined,
        failed: here ? "The other corpora did not answer." : "The corpora did not answer.",
        foot: more(here ? "More in other corpora" : "More documents", "documents", rows) ?? (above ? undefined : longer(hits.length)),
      }),
    );
  }
  if (conversations && here === undefined) groups.push(conversations);
  if (askMemories) {
    const { found, near } = byWords(memoryHits(wide.memories.rows, kbs), wideMode === "semantic");
    const rows = docRows(found);
    groups.push(
      wideGroup(wide.memories, {
        id: "memories",
        title: "Memories",
        rows,
        near: docRows(near),
        failed: "The memories did not answer.",
        note: few ? undefined : notes(rows.length > 0 && called(wide.memories.called), wide.memories.rows.length >= FEW_LIMIT && MORE),
        foot:
          more("More memories", "memories", rows) ??
          (look === "memories" ? <Onward to="/memory" words={words} label="Look on the page Memory" /> : undefined),
      }),
    );
  }
  if (askBoards) {
    const rows = wide.boards.rows.map((post): Row => ({ k: "post", post }));
    groups.push(
      wideGroup(wide.boards, {
        id: "boards",
        title: "Boards",
        rows,
        near: wide.boards.near.map((post): Row => ({ k: "post", post })),
        failed: "The search on boards did not answer.",
        refused: long ? LONG : undefined,
        note: !few && wide.boards.more && rows.length > 0 ? MORE : undefined,
        foot: more("More on boards", "boards", rows),
      }),
    );
  }

  // Who is not here in time becomes a line. The last group has nothing under it to hold back, so it is only waited for.
  const missed = useRef<readonly string[]>([]);
  useEffect(() => {
    missed.current = groups.slice(0, -1).flatMap((g) => (g.settled ? [] : [g.id]));
  });
  useEffect(() => {
    setLate(NOT_LATE);
    if (!ready) return;
    const t = setTimeout(() => setLate((l) => ({ page, ids: [...new Set([...(l.page === page ? l.ids : []), ...missed.current])] })), LATE_MS);
    return () => clearTimeout(t);
  }, [ready, page]);
  // The button goes away with the press; the keyboard goes on at the first row that comes in its place.
  const shown = useRef<string | null>(null);
  const showLate = (id: string) => {
    shown.current = id;
    setLate((l) => ({ ...l, ids: l.ids.filter((x) => x !== id) }));
  };
  // Asked again after its card, the corpus you are in is a line like any late one: the groups under it stay.
  const retryHere = () => {
    setLate((l) => ({ page, ids: [...(l.page === page ? l.ids : []), "here"] }));
    res.retry();
  };

  // The groups in sight: all that are complete up to the first that is not. That one keeps the rows it had.
  const at = groups.findIndex((g) => !g.settled && !isLate(g));
  const waiting = at >= 0 || (asked && listing);
  const seen = at < 0 ? groups : groups.slice(0, at + 1);
  const rowsIn = (g: Group) => (isLate(g) ? NO_ROWS : few && g.id !== "open" ? g.rows.slice(0, SHOWN) : g.rows);
  const found = seen.flatMap(rowsIn);
  // "Nothing" is said when it is true: a late answer that holds something is no nothing.
  // Nor are runs that hold the words: they are one closed line after the groups, so that they bury no conversation.
  const runs =
    waiting || conversations === null || (isLate(conversations) && talks.length > 0)
      ? NO_ROWS
      : (wide.conversations.runs ?? []).map((talk): Row => ({ k: "talk", talk }));
  const nothing = ready && !waiting && !hereFailed && found.length === 0 && runs.length === 0 && !groups.some((g) => isLate(g) && g.rows.length > 0);
  const emptyHere = (g: Group) => g.id === "here" && g.settled && g.failed === undefined && g.rows.length === 0 && !isLate(g) && !nothing;
  const drawn = seen.filter(
    (g) =>
      isLate(g) ||
      rowsIn(g).length > 0 ||
      emptyHere(g) ||
      (g.settled && (g.failed !== undefined || g.missing.length > 0 || (g.note !== undefined && (nothing || !few)))),
  );

  // What is near, without the words: one closed line at the very end. It opens by itself where the person chose the
  // kind and nothing better was found.
  const near = waiting ? NO_ROWS : groups.filter((g) => !isLate(g) || g.rows.length === 0).flatMap((g) => (few ? g.near.slice(0, SHOWN) : g.near));
  const [fold, setFold] = useState<{ page: string; open: boolean }>({ page: "", open: false });
  const nearOpen =
    fold.page === page ? fold.open : found.length === 0 && runs.length === 0 && (look === "conversations" || look === "boards");
  const [runsFold, setRunsFold] = useState<{ page: string; open: boolean }>({ page: "", open: false });
  const runsOpen = runs.length > 0 && (runsFold.page === page ? runsFold.open : found.length === 0);
  const before = runsOpen ? [...found, ...runs] : found;
  const rows = nearOpen ? [...before, ...near] : before;

  // The back arrow of a document leads to these results (lib/lastGalleryUrl.ts). Rows of the question before are not
  // of this address, and are left out.
  const current = at < 0 ? rows : seen.slice(0, at).flatMap(rowsIn);
  const answeredKeys = current
    .flatMap((r) => {
      if (r.k !== "doc") return [];
      const by = r.hit.replaced_by;
      return [docKey(r.kb, r.hit.id), ...(by ? [docKey(by.kb, by.id)] : [])];
    })
    .join("\n");
  useEffect(() => {
    if (answeredKeys === "") return;
    setLastSearchUrl(loc.pathname + loc.search, activeKb ?? null, new Set(answeredKeys.split("\n")));
  }, [answeredKeys, loc.pathname, loc.search, activeKb]);

  // The words are remembered where the person looked for them, wherever the answer was: the page offers them again there
  // (components/search/SearchStart.tsx). Words that were asked of conversations alone are private talk and are not kept.
  const kept = look !== "conversations";
  const remember = useCallback(() => {
    if (activeKb && kept) void recordSearch(activeKb, q);
  }, [activeKb, kept, q]);

  // One cursor over every group. A group that arrives comes after the others, so a row keeps its number.
  const items = useRef<Map<number, HTMLElement>>(new Map());
  // One and the same function: the cursor scrolls to its row again whenever this one is new, and the page would jump
  // back at every answer.
  const toRow = useCallback((index: number) => items.current.get(index)?.scrollIntoView({ block: "nearest" }), []);
  const cursor = useRovingCursor({
    rows: rows.length,
    // What a press on the row does, whatever kind it is: open its page, or unfold it.
    onActivate: (index) => items.current.get(index)?.querySelector<HTMLElement>(".kb-search-card__link")?.click(),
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
  useEffect(() => {
    if (shown.current === null) return;
    resultsRef.current?.querySelector<HTMLElement>(`[data-part="${shown.current}"] .kb-search-card__link`)?.focus({ preventScroll: true });
    shown.current = null;
  }, [late]);
  const stop = Math.max(0, focusedIndex);

  const files = useMemo(() => new Set(kbs.filter((k) => kindOf(k) === "files").map((k) => k.name)), [kbs]);
  const card = (r: Row, tabStop: boolean, inHere: boolean) => {
    const own = { query: q, nowMs, tabStop };
    switch (r.k) {
      case "talk":
        return <ConversationCard talk={r.talk} lines={few ? "one" : phone ? "folded" : "all"} {...own} onOpen={remember} />;
      case "about":
        return <AboutCard about={r.about} {...own} onOpen={remember} />;
      case "post":
        return <BoardCard post={r.post} {...own} onOpen={remember} />;
      case "thing":
        return <OpenCard thing={r.thing} {...own} />;
      case "doc":
        return (
          <SearchResultCard
            hit={r.hit}
            kb={r.kb}
            file={r.hit.kind === "files" || files.has(r.kb)}
            showCorpus={!inHere}
            {...own}
            onOpen={remember}
          />
        );
    }
  };
  const item = (r: Row, index: number, inHere: boolean) => {
    const on = focusedIndex === index;
    return (
      <div
        key={rowKey(r)}
        ref={(el) => {
          if (el) items.current.set(index, el);
          else items.current.delete(index);
        }}
        className={on ? "kb-search-card--focused" : undefined}
        role="listitem"
        data-kb-index={index}
        data-kb-cursor={on ? "true" : undefined}
      >
        {card(r, index === stop, inHere)}
      </div>
    );
  };

  // The order and the way of searching stand in the row of filters too when they are not the usual ones: the panel
  // is closed, and an answer that is ordered by title without a word is a riddle.
  const chips: Chip[] = active.map((f) => ({ key: f.key, label: f.label, onRemove: () => setDocuments(f.off) }));
  if (sort !== "relevance") {
    const label = SEARCH_SORTS.find((s) => s.key === sort)?.label ?? sort;
    chips.push({ key: "sort", label: `Order: ${label}${order.dir ? ", the other way round" : ""}`, onRemove: () => setDocuments({ sort: null, dir: null }) });
  }
  if (askedMode && mode !== searchMode(null, noModel)) {
    chips.push({ key: "mode", label: wayLabel(mode), onRemove: () => setDocuments({ mode: null }) });
  }
  const clearAll = () => setDocuments({ ...NO_SEARCH_FILTERS, sort: null, dir: null, mode: null });

  const [filterOpen, setFilterOpen] = useState(false);
  const filter = look === "documents" && (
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
      <SearchFilter
        kb={here}
        params={params}
        mode={mode}
        noModel={noModel}
        sort={sort}
        set={(key, value) => setDocuments({ [key]: value })}
        setMany={setDocuments}
      />
    </Panel>
  );

  const whenChoice = <FoundChoice name="When" any="Any time" value={when} options={WHENS} onPick={(v) => set("when", v)} phone={phone} />;
  // Two projects with one name are told apart by their ids.
  const labels = (projects.data ?? []).map((p) => p.label);
  const twice = new Set(labels.filter((label, i) => labels.indexOf(label) !== i));
  const choices = ofProject ? (
    <div className="kb-search__choices">
      {whenChoice}
      <FoundChoice
        name="Project"
        any="Any project"
        value={project}
        options={(projects.data ?? []).map((p) => ({
          value: p.project,
          label: twice.has(p.label) && p.project !== p.label ? `${p.label} (${p.project})` : p.label,
        }))}
        onPick={(v) => set("project", v)}
        phone={phone}
        note={projects.isError ? "The list of projects could not be read." : undefined}
      />
    </div>
  ) : look === "boards" ? (
    <div className="kb-search__choices">
      {whenChoice}
      <FoundChoice
        name="Board"
        any="All boards"
        value={board}
        options={[...slates.slates].sort((a, b) => b.updated_unix - a.updated_unix).map((s) => ({ value: s.slug, label: s.slug }))}
        onPick={(v) => set("board", v)}
        phone={phone}
        note={slates.error !== null ? "The list of boards could not be read." : undefined}
      />
    </div>
  ) : null;
  const undo =
    look === "documents" && chips.length > 0
      ? { label: "Clear filter", onClear: clearAll }
      : chosen
        ? { label: look === "boards" && when === null ? "Search all boards" : "Take off the choices", onClear: () => setMany(NO_CHOICES) }
        : undefined;

  // Nothing or almost nothing: which word is nowhere, and what could be meant. It is asked of the kinds that were
  // searched, and only when no more rows can come between; the other words are searched when the person presses them.
  const searched: SearchedKind[] = [];
  if (askHere || askElsewhere) searched.push("documents");
  if (askConversations) searched.push("conversations");
  if (askMemories) searched.push("memories");
  if (askBoards) searched.push("boards");
  const meaning = look === "documents" && mode === "semantic";
  // A filter can be about a corpus that is not one of documents; what is in it is asked for by no kind.
  const known = here === undefined || holdsDocuments;
  // A conversation or a post is found only with every word, also with one that is the beginning of a longer one. The
  // index does not know such a beginning and would call it a word that finds nothing.
  const everyWord = runs.length > 0 || groups.some((g) => (g.id === "conversations" || g.id === "boards") && g.rows.length > 0);
  const little = !waiting && !hereFailed && !everyWord && groups.reduce((n, g) => n + g.rows.length, 0) <= LITTLE;
  const aboutThem = useSearchWords({
    q: words,
    entered,
    on: ready && words !== "" && pasted === null && !long && !meaning && known && little,
    kinds: searched,
    // Where only this corpus can answer, a word of another one is no way out.
    kb: askHere && !askElsewhere && searched.length === 1 ? here : undefined,
  });
  const told = aboutWords(words, aboutThem.answer, nothing);
  // Documents need only one of the words, so without the choices the other words would find something.
  const undoFirst = undo !== undefined && (look === "documents" || !aboutThem.answer?.missing.length);
  const searchNear = (next: string) => {
    setEntered(next.trim());
    set("q", next);
  };

  const further = others || offered.length > 1;
  const meta =
    listing || noKb ? "\u00a0" : !ofDocuments ? "everywhere" : here ? (further ? `${here} first, then the rest` : here) : "every corpus";

  return (
    <div className="kb-search">
      <div className="kb-lib__head">
        <PageHeader size="title" title="Search" meta={meta} actions={phone && filter ? filter : undefined} />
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
            {choices}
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
          {refused && hereFailed ? (
            <StateCard
              kind="refused"
              title="This corpus cannot be searched by meaning"
              reason={`${here} has no model for the meaning. Its exact words can be searched.`}
              cli={`kb model set <model> --kb ${here}`}
              actions={[{ key: "use-keyword", label: "Search the exact words", onClick: () => set("mode", "keyword") }]}
            />
          ) : hereFailed ? (
            <StateCard
              kind="degraded"
              title={`${here} did not answer`}
              reason={hereError}
              actions={[{ key: "retry", label: "Try again", onClick: retryHere }]}
            />
          ) : null}

          {nothing && (
            <ZeroHitRecovery
              partial={groups.some((g) => !g.settled || g.failed !== undefined || g.missing.length > 0)}
              browse={browse}
              choices={undo}
              waiting={aboutThem.waiting}
              near={told.near}
              say={undoFirst ? null : told.say}
              onNear={searchNear}
            />
          )}

          {drawn.map((g) => {
            if (isLate(g)) {
              return (
                <LatePart
                  key={g.id}
                  id={g.id}
                  title={g.name}
                  settled={g.settled}
                  found={g.rows.length}
                  none={g === conversations && runs.length > 0 ? "only runs that worked by themselves" : g.note === undefined ? "nothing with these words" : "nothing in what was read"}
                  trouble={g.failed !== undefined ? "no answer" : g.missing.length > 0 ? `no answer from ${g.missing.join(", ")}` : ""}
                  busy={g.busy}
                  onShow={() => showLate(g.id)}
                  onRetry={g.onRetry}
                />
              );
            }
            if (emptyHere(g)) {
              return (
                <p key={g.id} className="kb-search__quiet">
                  {browse ? `Nothing in ${here} matches.` : `Nothing in ${here} with these words.`}
                </p>
              );
            }
            const own = rowsIn(g);
            const first = found.indexOf(own[0]);
            return (
              <FoundPart
                key={g.id}
                id={g.id}
                title={g.title}
                bare={g.id === "open"}
                count={own.length}
                failed={g.failed}
                missing={g.missing}
                busy={g.busy}
                onRetry={g.onRetry}
                note={g.note}
                foot={g.foot}
              >
                {own.map((r, i) => item(r, first + i, g.id === "here"))}
              </FoundPart>
            );
          })}

          {runs.length > 0 && (
            <section className="kb-search-group" data-part="runs">
              <h2 className="kb-search-group__name">
                <button
                  type="button"
                  className="kb-search__fold"
                  aria-expanded={runsOpen}
                  onClick={() => setRunsFold({ page, open: !runsOpen })}
                >
                  <Icon.Chevron aria-hidden />
                  {runsText(runs.length)}
                </button>
              </h2>
              {runsOpen && (
                <div className="kb-search__cards" role="list" aria-label={runsText(runs.length)}>
                  {runs.map((r, i) => item(r, found.length + i, false))}
                </div>
              )}
            </section>
          )}

          {near.length > 0 && (
            <section className="kb-search-group" data-part="near">
              <h2 className="kb-search-group__name">
                <button
                  type="button"
                  className="kb-search__fold"
                  aria-expanded={nearOpen}
                  onClick={() => setFold({ page, open: !nearOpen })}
                >
                  <Icon.Chevron aria-hidden />
                  {NEAR[look]}
                </button>
              </h2>
              {nearOpen && (
                <div className="kb-search__cards" role="list" aria-label={NEAR[look]}>
                  {near.map((r, i) => item(r, before.length + i, false))}
                </div>
              )}
            </section>
          )}

          {waiting &&
            (drawn.length === 0 && !hereFailed ? (
              <LoadingRows rows={6} rowHeight="76px" label="Searching" />
            ) : at > 0 || hereFailed ? (
              <p className="kb-search__wait" role="status">
                Looking in the other places
              </p>
            ) : null)}

          {/* Under everything else, so it pushes nothing away. */}
          {!waiting && !nothing && <WordNowhere say={told.say} near={told.near} onNear={searchNear} />}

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
