import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Link, useLocation, useSearchParams } from "react-router-dom";
import { defaultRangeExtractor, type Range as RowRange } from "@tanstack/react-virtual";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { rovingIndex } from "@kb/ui/rowKeys";
import { StateCard } from "@kb/ui/StateCard";
import { useIsMobile } from "../hooks/useIsMobile";
import { useListPlace } from "../hooks/useListPlace";
import { usePageVirtualizer } from "../hooks/usePageVirtualizer";
import { artifactHref } from "../lib/artifactHref";
import { pageScroller } from "../lib/pageScroller";
import { useMemories } from "../hooks/useMemories";
import { useMemoryPolicy } from "../hooks/useMemoryPolicy";
import { useMemoryTriage } from "../hooks/useMemoryTriage";
import MemoryActions, { useForgetMemory } from "../components/MemoryActions";
import MemoryLinkChips from "../components/MemoryLinkChips";
import MemoryPromoteModal from "../components/MemoryPromoteModal";
import DecaySparkline from "../components/DecaySparkline";
import { isCapped, memoryBasisText, memoryCountText, type MemoryCount } from "../lib/memoryCount";
import { anyHealth } from "../lib/memoryHealth";
import { MEMORY_SORTS, memorySortOf, orderLoaded, type MemorySort } from "../lib/memorySort";
import InjectionHistogram from "../components/InjectionHistogram";
import LineageViewer from "../components/LineageViewer";
import ProvenanceThread from "../components/ProvenanceThread";
import ProvenanceChip from "../components/ProvenanceChip";
import AgentEyeSimulator from "../components/AgentEyeSimulator";
import HygieneQueue from "../components/HygieneQueue";
import RecallQuadrantScatter from "../components/RecallQuadrantScatter";
import ScopeOverlapUpset from "../components/ScopeOverlapUpset";
import {
  patchMemorySalience,
  pinMemory,
  unpinMemory,
  type DecayPolicy,
  type MemoryScope,
  type RecallHit,
} from "../api/client";
import {
  decayHalfLifeDays,
  decayHalfLifeLabel,
  decayHalfLifeSummary,
  modalDecayK,
  floorState,
  floorStateLabel,
} from "../lib/decayProjection";
import { isAgentHotHumanCold, tensionLabel } from "../lib/attention";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useKbs } from "../hooks/useKbs";
import { kindOf, type CorpusRow } from "../lib/corpora";
import { groupedNumber } from "../lib/numberText";
import { toast } from "../lib/toast";
import { Icon } from "@kb/ui/icons";
import CitationText from "../components/CitationText";
import { useCodeUrlForKb } from "../hooks/useCodeUrlForKb";

const SCOPES: MemoryScope[] = ["all", "global", "project"];
const POLICIES: DecayPolicy[] = ["strict", "balanced", "loose"];
/// MI-W4.1(revision) — how many rows the DecayRail's "fastest-decaying
/// scores" rollup shows.
const ROLLUP_SIZE = 5;
/// At or under this width the statistics column starts closed: 280 px of it
/// would squeeze the memories.
const RAIL_NARROW_PX = 1199;
const RAIL_PREF = "kb:mem:rail.";
/// The next page is asked for when this many rows or fewer are left below the
/// window: about one and a half screens.
const NEAR_END_ROWS = 15;
/// What an undrawn row is taken to measure; the same as `--mem-row-h`.
const ROW_PX = { desktop: 120, phone: 150 };

/// What the reader chose for the statistics column in a window this wide. A
/// wide and a narrow window keep their own answer; null = never asked.
function readRailPref(width: "wide" | "narrow"): boolean | null {
  try {
    const v = localStorage.getItem(RAIL_PREF + width);
    return v === null ? null : v === "open";
  } catch {
    return null;
  }
}

/// The tools under the list. Scrolling there means loading every memory on the
/// way, so the statistics column (on a phone, a button in the bar) jumps to them.
const TOOLS = [
  { id: "mem-hygiene", label: "Hygiene queue" },
  { id: "mem-quadrant", label: "Salience \u00d7 recall quadrant" },
  { id: "mem-simulator", label: "Agent\u2019s-eye simulator" },
  { id: "mem-scope", label: "Scope overlap" },
] as const;

function jumpTo(id: string) {
  const el = document.getElementById(id);
  el?.scrollIntoView?.({ block: "start" });
  el?.focus({ preventScroll: true });
}

/// Everything a row can ask for. One object for all rows, so a row re-renders
/// only when its own memory changes.
type RowActions = {
  togglePin: (h: RecallHit) => void;
  setSalience: (h: RecallHit, next: number) => void;
  promote: (h: RecallHit) => void;
  lineage: (h: RecallHit) => void;
  provenance: (h: RecallHit) => void;
  changed: () => void;
};

// v0.10 M3 — refined-cartographic /memory view.
//
// Two columns: the ranked rows with the tools under them, and a statistics
// column (counts, salience distribution, decay policy) that can be closed.
//
// The scope, the filter and the lenses live in the URL, so opening a memory
// and coming back finds the same list at the same place.
export default function Memory() {
  const isMobile = useIsMobile();
  const [params, setParams] = useSearchParams();
  const patchParams = (edit: (next: URLSearchParams) => void) =>
    setParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        edit(next);
        return next;
      },
      { replace: true },
    );
  const scope = SCOPES.find((s) => s === params.get("scope")) ?? "all";
  const setScope = (s: MemoryScope) =>
    patchParams((next) => {
      if (s === "all") next.delete("scope");
      else next.set("scope", s);
      if (s !== "project") next.delete("project");
    });
  // One project's memories: `?scope=project&project=<memory corpus>`. Not the
  // `?kb=` lens below, which asks what a corpus of documents may SEE. A name
  // that is no project's memory corpus counts as "every project"; before the
  // list is here a name cannot be judged and is sent as it is.
  const { data: kbs } = useKbs();
  const projects = useMemo(() => projectMemories(kbs ?? []), [kbs]);
  const askedProject = scope === "project" ? params.get("project") : null;
  const project = askedProject && (!kbs || projects.includes(askedProject)) ? askedProject : null;
  const setProject = (name: string) =>
    patchParams((next) => {
      if (name) next.set("project", name);
      else next.delete("project");
    });
  const projectSelect =
    scope === "project" && projects.length > 1 ? (
      <select
        className="kb-mem__project"
        aria-label="project"
        data-testid="memory-project"
        value={project ?? ""}
        onChange={(e) => setProject(e.target.value)}
      >
        <option value="">Every project</option>
        {projects.map((name) => (
          <option key={name} value={name}>
            {name.replace(/^memory-(?=.)/, "")}
          </option>
        ))}
      </select>
    ) : null;
  // `q` is what is typed; the URL (and the recall) follow 250 ms after the
  // last key, so a word is one request and not one per letter.
  const urlQ = params.get("q") ?? "";
  const [q, setQ] = useState(urlQ);
  // PH2-TRIAGE-A - phone only: the filter input expands from a Search icon. A non-empty filter keeps it shown.
  const [searchOpen, setSearchOpen] = useState(false);
  const filterShown = searchOpen || q !== "";
  const writtenQ = useRef(urlQ);
  const patchRef = useRef(patchParams);
  patchRef.current = patchParams;
  // A change that did not come from the field (Back, a link) replaces the text.
  useEffect(() => {
    if (urlQ === writtenQ.current) return;
    writtenQ.current = urlQ;
    setQ(urlQ);
  }, [urlQ]);
  useEffect(() => {
    const text = q.trim();
    if (text === urlQ) return;
    const t = setTimeout(() => {
      writtenQ.current = text;
      patchRef.current((next) => {
        if (text) next.set("q", text);
        else next.delete("q");
      });
    }, 250);
    return () => clearTimeout(t);
  }, [q, urlQ]);
  // v0.14 S6 — session lens. `?session=<sid>` switches the data
  // source to /api/sessions/{sid}/memories so the view shows only
  // memories produced during that Claude Code conversation. Clearing
  // the chip drops the query param + falls back to default recall.
  const sessionId = params.get("session");
  // L9 — per-kb lens via `?kb=<name>` URL param. Filters recall to
  // memories visible to that kb (global or explicitly linked). The
  // session lens takes precedence: if both are set the session view
  // wins (its data source is a different endpoint that doesn't honor
  // for_kb).
  const forKb = params.get("kb");
  const clearSession = () => patchParams((next) => next.delete("session"));
  const clearKbLens = () => patchParams((next) => next.delete("kb"));
  // MI-W4.7 — the scope-overlap UpSet's row click reuses this SAME `?kb=`
  // lens (never a new filter axis).
  const pivotToKb = (kbName: string) => patchParams((next) => next.set("kb", kbName));
  const clearFilters = () => {
    setQ("");
    setSearchOpen(false);
    writtenQ.current = "";
    patchParams((next) => {
      for (const p of ["q", "scope", "project", "session", "kb"]) next.delete(p);
    });
  };
  const sort = memorySortOf(params.get("sort"));
  const setSort = (next: MemorySort) =>
    patchParams((p) => {
      if (next === "strongest") p.delete("sort");
      else p.set("sort", next);
    });
  const {
    hits,
    total,
    loading,
    refreshing,
    error,
    refresh,
    hasMore,
    loadingMore,
    moreError,
    loadMore,
    missing,
  } = useMemories(scope, urlQ, sessionId, forKb, sort, project);
  const { pathname, search } = useLocation();
  const address = pathname + search;
  // A phone scrolls the page, a desktop the list's own column. State and not a
  // ref: the rows are drawn once it is known what they scroll in.
  const [main, setMain] = useState<HTMLDivElement | null>(null);
  const scroller = useCallback(() => (isMobile ? pageScroller() : main), [isMobile, main]);
  // The daemon orders the list. A search and a session come whole and in an
  // order of their own, so those are sorted here. The aggregations (histogram,
  // quadrant scatter, scope overlap) read `hits`: order means nothing to them.
  const listed = !urlQ && !sessionId;
  const orderedHits = useMemo(
    () => (listed ? hits : orderLoaded(hits, sort)),
    [hits, listed, sort],
  );
  // After a jump to the tools under the list, reaching its end must not load
  // more: the rows would push away what the reader jumped to. The button under
  // the list, or another address, turns it on again.
  const [restingAt, setRestingAt] = useState<string | null>(null);
  const jump = (id: string) => {
    setRestingAt(address);
    jumpTo(id);
  };
  useDocumentTitle("Memory");

  // Local pin overlay so the toggle reflects immediately while the
  // SSE/refetch reconciles.
  const [pinOverlay, setPinOverlay] = useState<Record<string, boolean>>({});
  // MI-W3.2b — same optimistic-overlay shape as pin, for the editable
  // salience control below.
  const [salienceOverlay, setSalienceOverlay] = useState<Record<string, number>>(
    {},
  );
  const [salienceError, setSalienceError] = useState<{ key: string; text: string } | null>(null);
  // v0.13 D7 — promote modal target. null = closed.
  const [promoting, setPromoting] = useState<RecallHit | null>(null);
  // MI-W4.3 — lineage viewer target. null = closed.
  const [lineageTarget, setLineageTarget] = useState<{ kb: string; id: string } | null>(
    null,
  );
  // MI-W4.6 → CT-B6 → CT-E4 — provenance-dossier target: the WHOLE recall
  // row (the dossier's Origin/Currency/Attention sections read origin
  // metas, recall receipts, read state and the flagged bit straight off it
  // — no second fetch). CT-E4 widened the old session-only gate: the
  // dossier opens for ANY row — a session-less memory renders the
  // hand-written origin class + currency + attention, and the why-chain
  // shows its honest absence. null = closed. One dialog at a time, same
  // shape as `lineageTarget` above (invariant #30: one home per action).
  const [provenanceTarget, setProvenanceTarget] = useState<RecallHit | null>(null);
  // MI-W4.2b — the quadrant scatter's clock, memoised so it doesn't drift
  // (and re-trigger the scatter's own memo) on every unrelated re-render.
  const nowUnix = useMemo(() => Math.floor(Date.now() / 1000), []);
  // FIX2 — the quadrant's classification thresholds are wire-supplied
  // (kb_core::triage::HIGH_SALIENCE_THRESHOLD/DORMANT_DAYS via
  // GET /api/memory/triage), never a hand-duplicated TS constant. This is
  // the SAME query `HygieneQueue` below already fires unconditionally on
  // this route, so sharing the hook costs no extra round-trip.
  const triage = useMemoryTriage();

  // Read through a ref: the row actions below must not change with every pin.
  const overlays = useRef({ pinOverlay, salienceOverlay });
  overlays.current = { pinOverlay, salienceOverlay };

  const togglePin = async (h: RecallHit) => {
    const key = `${h.kb}:${h.id}`;
    const currentlyPinned = overlays.current.pinOverlay[key] ?? !!h.pinned;
    setPinOverlay((p) => ({ ...p, [key]: !currentlyPinned }));
    try {
      if (currentlyPinned) await unpinMemory(h.kb, h.id);
      else await pinMemory(h.kb, h.id);
    } catch (e) {
      // Roll back the overlay on failure.
      setPinOverlay((p) => ({ ...p, [key]: currentlyPinned }));
      toast.err(`Could not ${currentlyPinned ? "unpin" : "pin"} \u201c${h.title}\u201d: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const updateSalience = async (h: RecallHit, next: number) => {
    const key = `${h.kb}:${h.id}`;
    const prev = overlays.current.salienceOverlay[key] ?? h.salience;
    setSalienceError(null);
    setSalienceOverlay((s) => ({ ...s, [key]: next }));
    try {
      await patchMemorySalience(h.kb, h.id, next);
    } catch (e) {
      setSalienceOverlay((s) => ({ ...s, [key]: prev }));
      setSalienceError({ key, text: String(e) });
    }
  };

  const actions = useMemo<RowActions>(
    () => ({
      togglePin: (h) => void togglePin(h),
      setSalience: (h, next) => void updateSalience(h, next),
      promote: setPromoting,
      lineage: (h) => setLineageTarget({ kb: h.kb, id: h.id }),
      provenance: setProvenanceTarget,
      changed: refresh,
    }),
    // The two writers read the overlays through a ref, so only `refresh` matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [refresh],
  );

  // The statistics column: beside the list in a wide window, closed at first in
  // a narrow one, always under the list on a phone.
  const railWidth = useIsMobile(RAIL_NARROW_PX) ? "narrow" : "wide";
  const [railPrefs, setRailPrefs] = useState(() => ({
    wide: readRailPref("wide"),
    narrow: readRailPref("narrow"),
  }));
  const railOpen = isMobile || (railPrefs[railWidth] ?? railWidth === "wide");
  const toggleRail = () => {
    const next = !railOpen;
    setRailPrefs((p) => ({ ...p, [railWidth]: next }));
    try {
      localStorage.setItem(RAIL_PREF + railWidth, next ? "open" : "closed");
    } catch {
      // Private mode: the choice lasts until the page goes away.
    }
  };

  // Histogram bins (10 buckets over 0..1).
  const bins = useMemo(() => {
    const out = Array.from({ length: 10 }, () => 0);
    for (const h of hits) {
      const i = Math.min(9, Math.max(0, Math.floor(h.salience * 10)));
      out[i] += 1;
    }
    return out;
  }, [hits]);
  const maxBin = Math.max(1, ...bins);
  // The HEALTH column (decay projection + injection histogram) only has
  // content for a memory that has been recalled at least once. When no row on
  // the page qualifies, drop the column instead of showing an empty one.
  const showHealth = anyHealth(hits);

  const pinnedCount = useMemo(
    () => hits.filter((h) => pinOverlay[`${h.kb}:${h.id}`] ?? !!h.pinned).length,
    [hits, pinOverlay],
  );
  // The hygiene scan counts every memory on disk, also the ones no agent can
  // get any more; the list holds only what recall may return.
  const everyMemory = triage.data?.scanned ?? null;
  const narrowed = scope !== "all" || !!urlQ || !!sessionId || !!forKb;
  const count: MemoryCount = { shown: hits.length, total, query: urlQ, fromSession: !!sessionId };
  const countText = memoryCountText(count);
  const basis = memoryBasisText(count);
  // Until the first answer the tools under the list wait, or the rows would
  // push them out of the reader's sight.
  const settled = !loading;

  // The decay policy is said ONCE, here, instead of on every row.
  const { policy: decayPolicy } = useMemoryPolicy();
  const halfLifeCaption = useMemo(
    () =>
      decayHalfLifeSummary(
        hits.map((h) => h.decay_k).filter((k): k is number => typeof k === "number"),
      ),
    [hits],
  );
  const commonDecayK = useMemo(() => modalDecayK(hits.map((h) => h.decay_k)), [hits]);

  return (
    <div className={`kb-mem ${railOpen ? "" : "kb-mem--norail"}`} data-testid="memory-view">
      {/* Not `<main>`: the app shell already is the page's one main landmark. */}
      <div className="kb-mem__main" ref={setMain}>
        <div className="kb-mem__head">
          <h1>Memory</h1>
          <div className="kb-mem__head-meta">
            <span role="status" data-testid="memory-count">
              {loading || (error && hits.length === 0) ? "" : refreshing ? "searching\u2026" : countText}
            </span>
            {/* A phone has no room for it beside the count; the policy is said under the list. */}
            {halfLifeCaption && !isMobile && (
              <span className="kb-mem__halflife" data-testid="memory-halflife">
                {decayPolicy} decay · {halfLifeCaption}
              </span>
            )}
          </div>
        </div>

        {sessionId && (
          <div
            className="kb-mem__lens"
            data-testid="memory-session-lens"
            role="status"
          >
            <span className="kb-mem__lens-label">session:</span>
            <code className="kb-mem__lens-id">{sessionId}</code>
            <button
              type="button"
              className="kb-mem__lens-clear"
              onClick={clearSession}
              aria-label="clear session filter"
              title="clear session filter"
            >
              <Icon.X />
            </button>
          </div>
        )}

        {forKb && (
          <div
            className="kb-mem__lens"
            data-testid="memory-kb-lens"
            role="status"
          >
            <span className="kb-mem__lens-label">Only memories for</span>
            <code className="kb-mem__lens-id">{forKb}</code>
            <button
              type="button"
              className="kb-mem__lens-clear"
              onClick={clearKbLens}
              aria-label="clear kb filter"
              title="show all memories"
            >
              <Icon.X />
            </button>
          </div>
        )}

        {isMobile ? (
          <>
            <div className="kb-mem__bar">
              <ScopeButtons scope={scope} onPick={setScope} />
              <IconBtn
                label={filterShown ? "close filter" : "filter memories"}
                icon={filterShown ? <Icon.X aria-hidden="true" /> : <Icon.Search aria-hidden="true" />}
                testId="memory-filter-toggle"
                className="kb-triage-ibtn"
                aria-expanded={filterShown}
                onClick={() => {
                  if (filterShown) {
                    setQ("");
                    setSearchOpen(false);
                  } else setSearchOpen(true);
                }}
              />
              <SortMenu sort={sort} onSort={setSort} phone />
              <IconBtn
                label="tools and statistics under the list"
                icon={<Icon.Panel aria-hidden="true" />}
                testId="memory-tools-jump"
                className="kb-triage-ibtn"
                onClick={() => jump(document.getElementById("mem-quadrant") ? "mem-quadrant" : "mem-hygiene")}
              />
            </div>
            {/* On its own line: the bar has no room for it at 390 px. */}
            {projectSelect}
            {filterShown && (
              <input
                className="kb-mem__search"
                placeholder="filter memories…"
                value={q}
                aria-label="filter memories"
                autoFocus
                onChange={(e) => setQ(e.target.value)}
              />
            )}
          </>
        ) : (
          <div className="kb-mem__controls">
            <ScopeButtons scope={scope} onPick={setScope} />
            {projectSelect}
            <input
              className="kb-mem__search"
              placeholder="filter memories…"
              value={q}
              aria-label="filter memories"
              onChange={(e) => setQ(e.target.value)}
            />
            <SortMenu sort={sort} onSort={setSort} />
            <button
              type="button"
              className="kb-mem__sortbtn kb-mem__railbtn"
              data-testid="memory-rail-toggle"
              aria-expanded={railOpen}
              aria-controls="kb-mem-rail"
              onClick={toggleRail}
            >
              <Icon.Panel aria-hidden="true" />
              {railOpen ? "hide statistics" : "show statistics"}
            </button>
          </div>
        )}

        {error && (
          <StateCard
            kind="degraded"
            title="The memories could not be loaded"
            reason={error}
            actions={[{ label: "Try again", onClick: refresh }]}
          />
        )}
        {missing.length > 0 && (
          <p className="kb-mem__rest" role="status" data-testid="memory-missing">
            Some memories are missing here: {missing.join(", ")} did not answer.{" "}
            <button type="button" className="kb-mem__next" onClick={refresh}>
              Try again
            </button>
          </p>
        )}
        {!error && loading && (
          <LoadingRows rows={8} rowHeight="var(--mem-row-h)" label="Loading memories" />
        )}
        {!error && !loading && !refreshing && hits.length === 0 && (
          // D6 — the salience histogram + table header used to render
          // unconditionally here, so a zero-result scope/filter combo showed
          // a flatlined chart and an empty table header above the "No
          // memories yet" line. Show ONLY the empty state instead.
          <div data-testid="memory-empty">
            <StateCard
              kind="empty"
              icon={<Icon.Brain />}
              title={narrowed ? "No memory matches" : "No memories yet"}
              reason={
                narrowed
                  ? "The filter, the scope or the lens above leaves nothing to show."
                  : "Agents write memories while they work, and /kb-remember adds one by hand."
              }
              actions={narrowed ? [{ label: "Show all memories", onClick: clearFilters }] : undefined}
            />
          </div>
        )}

        {hits.length > 0 && (
          <>
            {showHealth && (
              <div className="kb-mem__thead" aria-hidden="true">
                <span>memory</span>
                <span>health</span>
                <span />
              </div>
            )}
            {(isMobile || main) && (
              <MemoryList
                rows={orderedHits}
                address={address}
                phone={isMobile}
                scroller={scroller}
                refreshing={refreshing}
                hasMore={hasMore && !moreError}
                autoLoad={restingAt !== address}
                loadMore={loadMore}
                drawRow={(h, key, isStop) => (
                  <MemoryRow
                    h={h}
                    pinned={pinOverlay[key] ?? !!h.pinned}
                    salience={salienceOverlay[key] ?? h.salience}
                    salienceError={salienceError?.key === key ? salienceError.text : null}
                    commonDecayK={commonDecayK}
                    showHealth={showHealth}
                    isStop={isStop}
                    actions={actions}
                  />
                )}
              />
            )}
            {!refreshing && hasMore && (
              <p className="kb-mem__rest">
                {moreError && (
                  <span role="alert">The next memories could not be loaded: {moreError} </span>
                )}
                <button
                  type="button"
                  className="kb-mem__next"
                  data-testid="memory-more-rows"
                  aria-disabled={loadingMore}
                  onClick={() => {
                    setRestingAt(null);
                    loadMore();
                  }}
                >
                  {loadingMore ? "Loading more memories\u2026" : moreError ? "Try again" : "Show more memories"}
                </button>
              </p>
            )}
            {!refreshing && isCapped(count) && (
              <p className="kb-mem__rest" data-testid="memory-rest">
                These are the {hits.length} best matches. The filter looks through all memories: one more word
                narrows it.
              </p>
            )}
          </>
        )}

        {/* MI-W4.2b — the salience × recall quadrant scatter reflects
            whatever's currently in scope/filtered (the SAME `hits` the
            table above renders: the loaded rows, which `basis` says), so a
            filtered view's scatter matches the filtered table. Renders its
            own empty state when `hits` is empty — no extra conditional
            needed here.
            FIX2 — gated on `triage.data` because its classification
            thresholds are wire-supplied (no hardcoded TS fallback to fall
            back to); this is the SAME fetch `HygieneQueue` fires below, so
            in practice this resolves on the very first render pass. */}
        {settled && triage.data && (
          <RecallQuadrantScatter
            rows={hits.map((h) => ({
              kb: h.kb,
              id: h.id,
              title: h.title,
              sourceRelative: h.source_relative,
              salience: h.salience,
              recallCount: h.recall_count,
              lastRecalledAt: h.last_recalled_at ?? null,
            }))}
            basis={basis}
            nowUnix={nowUnix}
            highSalienceThreshold={triage.data.high_salience_threshold}
            dormantDays={triage.data.dormant_days}
          />
        )}

        {/* MI-W4.4 — the bounded hygiene queue is corpus-wide (its own
            `/api/memory/triage` fetch), independent of the current
            scope/filter above. */}
        {settled && <HygieneQueue />}

        {/* MI-W4.2d — the agent's-eye simulator, independent of the
            filter above (it drives its OWN recall call from the draft
            prompt). */}
        {settled && <AgentEyeSimulator />}

        {/* MI-W4.7 — cross-kb scope overlap, aggregated client-side over
            the SAME `hits` the table above renders (no new route) — a
            filtered view's overlay matches the filtered table, same
            posture as the quadrant scatter above. */}
        {settled && <ScopeOverlapUpset hits={hits} basis={basis} onPivotKb={pivotToKb} />}
      </div>

      {promoting && (
        <MemoryPromoteModal
          srcKb={promoting.kb}
          artifactId={promoting.id}
          title={promoting.title}
          onClose={() => setPromoting(null)}
          onPromoted={() => {
            // Refresh so the source memory's view re-renders (no state
            // changes on its row — the daemon left it in place — but
            // the user expects feedback). The new artifact in the dest
            // kb will surface via the daemon's watcher → reindex →
            // artifact.indexed SSE that the gallery already subscribes to.
            refresh();
          }}
        />
      )}

      {lineageTarget && (
        <LineageViewer
          kb={lineageTarget.kb}
          id={lineageTarget.id}
          onClose={() => setLineageTarget(null)}
        />
      )}

      {provenanceTarget && (
        <ProvenanceThread
          sessionId={provenanceTarget.session_id ?? null}
          memoryKb={provenanceTarget.kb}
          memoryId={provenanceTarget.id}
          hit={provenanceTarget}
          onClose={() => setProvenanceTarget(null)}
        />
      )}

      {railOpen && (
        <DecayRail
          everyMemory={everyMemory}
          listed={total ?? hits.length}
          basis={basis}
          loading={loading}
          pinned={pinnedCount}
          bins={bins}
          maxBin={maxBin}
          hits={hits}
          queued={triage.data?.items.length ?? null}
          showTools={!isMobile}
          onJump={jump}
        />
      )}
    </div>
  );
}

/// The rows. Only those near the window are in the page; the list is as tall as
/// if all of them were. Its next page is asked for a little before the end.
function MemoryList({
  rows,
  address,
  phone,
  scroller,
  refreshing,
  hasMore,
  autoLoad,
  loadMore,
  drawRow,
}: {
  rows: RecallHit[];
  address: string;
  phone: boolean;
  scroller: () => HTMLElement | null;
  /** The rows are those of the filter before this one. */
  refreshing: boolean;
  hasMore: boolean;
  autoLoad: boolean;
  loadMore: () => void;
  drawRow: (h: RecallHit, key: string, isStop: boolean) => ReactNode;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const rowKeys = useMemo(() => rows.map((h) => `${h.kb}:${h.id}`), [rows]);
  // The list is one tab stop: arrows move between the memories, Tab goes on
  // through the controls of the one that has the focus.
  const [focusKey, setFocusKey] = useState<string | null>(null);
  const focusAt = useMemo(() => (focusKey === null ? -1 : rowKeys.indexOf(focusKey)), [rowKeys, focusKey]);
  // The row with the focus stays in the page wherever the reader scrolls, or
  // the keyboard would lose its place.
  const rangeExtractor = useCallback(
    (range: RowRange) => {
      const drawn = defaultRangeExtractor(range);
      return focusAt < 0 || drawn.includes(focusAt) ? drawn : [...drawn, focusAt].sort((a, b) => a - b);
    },
    [focusAt],
  );
  const getItemKey = useCallback((index: number) => rowKeys[index], [rowKeys]);
  const { virtualizer, scrollMargin } = usePageVirtualizer({
    count: rows.length,
    estimateSize: () => (phone ? ROW_PX.phone : ROW_PX.desktop),
    overscan: 6,
    listRef,
    scroller,
    getItemKey,
    rangeExtractor,
  });
  useListPlace({
    slot: address,
    ready: !refreshing,
    rowKeys,
    virtualizer,
    listRef,
    scroller,
    hasMore,
    loadMore,
  });

  const items = virtualizer.getVirtualItems();
  const inView = virtualizer.range;
  const stopAt = focusAt >= 0 ? focusAt : (inView?.startIndex ?? 0);
  const nearEnd = inView !== null && rows.length - 1 - inView.endIndex <= NEAR_END_ROWS;
  useEffect(() => {
    if (nearEnd && hasMore && autoLoad) loadMore();
  }, [nearEnd, hasMore, autoLoad, loadMore]);

  // An arrow may lead to a row that is not in the page yet: it is drawn first,
  // because it has the focus, and takes the keyboard then.
  const goTo = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (goTo.current === null || goTo.current !== focusKey) return;
    goTo.current = null;
    listRef.current?.querySelector<HTMLElement>(`[data-index="${focusAt}"] .kb-mem__title`)?.focus();
  }, [focusKey, focusAt]);
  const onFocus = (e: FocusEvent<HTMLElement>) => {
    const key = (e.target as HTMLElement).closest<HTMLElement>("[data-row-key]")?.dataset.rowKey;
    if (key) setFocusKey(key);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const target = e.target as HTMLElement;
    if (!target.classList.contains("kb-mem__title")) return;
    const at = rowKeys.indexOf(target.closest<HTMLElement>("[data-row-key]")?.dataset.rowKey ?? "");
    const next = rovingIndex(e.key, at, rows.length);
    if (next === null) return;
    e.preventDefault();
    goTo.current = rowKeys[next];
    setFocusKey(rowKeys[next]);
  };

  return (
    <div
      ref={listRef}
      className="kb-mem__rows"
      role="list"
      aria-label="memories"
      aria-busy={refreshing}
      style={{ height: virtualizer.getTotalSize() }}
      onFocus={onFocus}
      onKeyDown={onKeyDown}
    >
      {items.map((item) => (
        // Placed with `top`, not a transform: that would put a row's open menu
        // under the rows after it.
        <div
          key={rowKeys[item.index]}
          ref={virtualizer.measureElement}
          className="kb-mem__vrow"
          data-index={item.index}
          role="listitem"
          aria-posinset={item.index + 1}
          aria-setsize={hasMore ? -1 : rows.length}
          style={{ top: item.start - scrollMargin }}
        >
          {drawRow(rows[item.index], rowKeys[item.index], item.index === stopAt)}
        </div>
      ))}
    </div>
  );
}

function SortMenu({
  sort,
  onSort,
  phone = false,
}: {
  sort: MemorySort;
  onSort: (next: MemorySort) => void;
  phone?: boolean;
}) {
  const label = MEMORY_SORTS.find((s) => s.id === sort)?.label ?? sort;
  const items: MenuItem[] = MEMORY_SORTS.map((s) => {
    const attrs: Record<string, string> = {
      role: "menuitemradio",
      "aria-checked": String(s.id === sort),
      "data-testid": `memory-sort-${s.id}`,
    };
    if (s.id === "unverified") attrs.title = "first the memories agents keep getting and you have never opened";
    return {
      id: s.id,
      label: s.label,
      icon: <span className="kb-mem__tick">{s.id === sort && <Icon.Check aria-hidden="true" />}</span>,
      attrs,
      onSelect: () => onSort(s.id),
    };
  });
  return (
    <Menu
      fixed
      align="end"
      surfaceLabel="order of the memories"
      items={items}
      trigger={
        phone
          ? {
              label: `order: ${label}`,
              icon: <Icon.Sort aria-hidden="true" />,
              testId: "memory-sort",
              className: `kb-triage-ibtn ${sort === "strongest" ? "" : "is-on"}`,
            }
          : ({ toggle, ref, triggerId, aria }) => (
              <button
                ref={ref}
                id={triggerId}
                type="button"
                className={`kb-mem__sortbtn kb-mem__orderbtn ${sort === "strongest" ? "" : "is-on"}`}
                data-testid="memory-sort"
                title="order of the memories"
                onClick={toggle}
                {...aria}
              >
                <Icon.Sort aria-hidden="true" />
                {label}
              </button>
            )
      }
    />
  );
}

/** The memory corpora that belong to one project each, in the server's order. */
function projectMemories(kbs: readonly CorpusRow[]): string[] {
  return kbs.filter((k) => kindOf(k) === "memory" && k.memory_scope === "project").map((k) => k.name);
}

function ScopeButtons({ scope, onPick }: { scope: MemoryScope; onPick: (s: MemoryScope) => void }) {
  return (
    <div className="kb-mem__scope" role="group" aria-label="memory scope">
      {SCOPES.map((s) => (
        <button
          key={s}
          type="button"
          aria-pressed={scope === s}
          className={scope === s ? "is-on" : ""}
          data-testid={`memory-scope-${s}`}
          onClick={() => onPick(s)}
        >
          {s}
        </button>
      ))}
    </div>
  );
}

const MemoryRow = memo(function MemoryRow({
  h,
  pinned,
  salience,
  salienceError,
  commonDecayK,
  showHealth,
  isStop,
  actions,
}: {
  h: RecallHit;
  pinned: boolean;
  salience: number;
  /** Why the last salience change of THIS memory was not saved. */
  salienceError: string | null;
  /** The page's most common decay rate; a row only names its own bucket when it differs. */
  commonDecayK: number | null;
  /** False when no row on the page has health data: the column is dropped. */
  showHealth: boolean;
  /** The one row of the list whose controls are in the Tab order. */
  isStop: boolean;
  actions: RowActions;
}) {
  const { dropThreshold } = useMemoryPolicy();
  // CT-B5 — a memory's summary is free-text prose that may cite a commit
  // sha or a `path/to/file.rs:401`; linkify it into kb-code when this
  // memory's OWN kb has a code_url configured (a cross-kb `scope=all`
  // recall can mix kbs, so this must be per-row, not a page-level value).
  const codeUrl = useCodeUrlForKb(h.kb);
  // Actions show on hover; the ⋯ button pins the strip open and puts the
  // keyboard in it, so it is reachable without a mouse.
  const [menuOpen, setMenuOpen] = useState(false);
  const stripRef = useRef<HTMLSpanElement | null>(null);
  const moreRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (menuOpen) stripRef.current?.querySelector("button")?.focus();
  }, [menuOpen]);
  const tab = isStop ? 0 : -1;
  const stripTab = menuOpen ? 0 : -1;
  // PH2-TRIAGE-A - phone: no hover strip. Pin + More are two 44 px icons; More opens a sheet holding the rare verbs.
  const isMobile = useIsMobile();
  const [sheetOpen, setSheetOpen] = useState(false);
  const oddBucket =
    typeof h.decay_k === "number" && commonDecayK != null && h.decay_k !== commonDecayK;
  return (
    <div
      className={`kb-mem__row ${pinned ? "pinned" : ""} ${showHealth ? "" : "kb-mem__row--nohealth"}`}
      data-testid="memory-item"
      data-id={h.id}
      data-row-key={`${h.kb}:${h.id}`}
    >
      <span className="kb-mem__titlecell">
        <Link
          className="kb-mem__title"
          to={artifactHref(h.kb, h.source_relative)}
          title={h.title}
          tabIndex={tab}
        >
          {h.title}
        </Link>
        {h.summary && (
          <span className="kb-mem__summary">
            <CitationText text={h.summary} codeUrl={codeUrl} />
          </span>
        )}
        <span
          className="kb-mem__meta"
          data-testid="memory-meta"
          title={`score ${h.score.toFixed(4)}`}
        >
          {pinned && (
            <span className="kb-mem__pinned">
              <Icon.Pin aria-hidden="true" /> pinned
            </span>
          )}
          <span className="kb-mem__scope-tag">{h.kb}</span>
          <MemoryLinkChips hit={h} onChanged={actions.changed} tabIndex={tab} />
          <span className="kb-mem__metaitem">
            salience
            <span className="kb-mem__salbar" aria-hidden>
              <i style={{ width: `${(salience * 100).toFixed(0)}%` }} />
            </span>
            {isMobile ? (
              <span className="kb-mem__salnum" data-testid="memory-salience-value">
                {salience.toFixed(2)}
              </span>
            ) : (
              <SalienceEdit value={salience} onCommit={(next) => actions.setSalience(h, next)} tabIndex={tab} />
            )}
          </span>
          {oddBucket && (
            <span>{decayHalfLifeLabel(h.decay_k as number).replace("score halves", "halves")}</span>
          )}
          {h.session_id && !isMobile && (
            <Link
              className="kb-mem__from-session"
              to={`/sessions?focus=${encodeURIComponent(h.session_id)}`}
              title={`the session that wrote it: ${h.session_id}`}
              tabIndex={tab}
            >
              origin session
            </Link>
          )}
          <ProvenanceChip h={h} tabIndex={tab} />
        </span>
        {isAgentHotHumanCold(h) && (
          <span
            className="kb-mem__tension"
            data-testid="memory-tension"
            title="agents keep getting this memory injected while you have never opened it — open it once to verify (the same condition the provenance dossier's Attention section shows)"
          >
            {tensionLabel(h.recall_count)}
          </span>
        )}
        {salienceError && (
          <span className="kb-mem__salience-err" role="alert">
            The salience was not saved: {salienceError}
          </span>
        )}
      </span>
      {showHealth && (
      <span className="kb-mem__healthcell">
        {h.recall_count >= 1 && (
          <>
            <DecaySparkline
              compact
              salience={salience}
              ageDays={h.age_days}
              decayK={h.decay_k}
              stability={h.stability}
              floor={dropThreshold}
              pinned={pinned}
            />
            <InjectionHistogram weekly={h.recall_weekly} usedCount={h.recall_used_count} />
          </>
        )}
      </span>
      )}
      {isMobile ? (
        <span className="kb-mem__actions kb-mem__actions--phone">
          <IconBtn
            label={pinned ? "unpin" : "pin"}
            icon={<Icon.Pin aria-hidden="true" />}
            testId="memory-pin"
            className={`kb-triage-ibtn ${pinned ? "is-on" : ""}`}
            aria-pressed={pinned}
            onClick={() => actions.togglePin(h)}
          />
          <IconBtn
            label="more actions"
            icon={<Icon.More aria-hidden="true" />}
            testId="memory-more"
            className="kb-triage-ibtn"
            aria-haspopup="dialog"
            aria-expanded={sheetOpen}
            onClick={() => setSheetOpen(true)}
          />
          <PhoneMemorySheet
            open={sheetOpen}
            onClose={() => setSheetOpen(false)}
            h={h}
            salience={salience}
            onSalienceChange={(next) => actions.setSalience(h, next)}
            onForgotten={actions.changed}
            onPromote={() => actions.promote(h)}
            onOpenLineage={() => actions.lineage(h)}
            onOpenProvenance={() => actions.provenance(h)}
          />
        </span>
      ) : (
        <span
          className={`kb-mem__actions ${menuOpen ? "is-open" : ""}`}
          onKeyDown={(e) => {
            if (e.key !== "Escape" || !menuOpen) return;
            e.stopPropagation();
            setMenuOpen(false);
            moreRef.current?.focus();
          }}
          onBlur={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget)) setMenuOpen(false);
          }}
        >
          <span className="kb-mem__strip" id={`kb-mem-strip-${h.id}`} ref={stripRef}>
            <button
              type="button"
              className={`kb-mem__act ${pinned ? "is-on" : ""}`}
              onClick={() => actions.togglePin(h)}
              aria-pressed={pinned}
              tabIndex={stripTab}
            >
              <Icon.Pin aria-hidden="true" /> pin
            </button>
            <button
              type="button"
              className="kb-mem__act"
              onClick={() => actions.lineage(h)}
              title="view supersede lineage"
              tabIndex={stripTab}
            >
              lineage
            </button>
            <button
              type="button"
              className="kb-mem__act"
              onClick={() => actions.provenance(h)}
              title="open this memory's provenance dossier — origin, currency, attention, and the session chain when one exists"
              tabIndex={stripTab}
            >
              provenance
            </button>
            <button
              type="button"
              className="kb-mem__act"
              onClick={() => actions.promote(h)}
              title="promote to a regular kb"
              tabIndex={stripTab}
            >
              ↗ promote
            </button>
            <MemoryActions
              kb={h.kb}
              id={h.id}
              title={h.title}
              onForgotten={actions.changed}
              tabIndex={stripTab}
            />
          </span>
          <button
            ref={moreRef}
            type="button"
            className="kb-mem__act kb-mem__more"
            tabIndex={tab}
            data-testid="memory-more"
            aria-label="more actions"
            aria-haspopup="true"
            aria-expanded={menuOpen}
            aria-controls={`kb-mem-strip-${h.id}`}
            title="actions"
            onClick={() => setMenuOpen((v) => !v)}
          >
            <Icon.More />
          </button>
        </span>
      )}
    </div>
  );
});

// A router link drawn as a sheet row (ui/ imports no router): closes the sheet through `onNavigate`.
const sheetLink = (href: string, children: ReactNode, className: string, onNavigate: () => void): ReactNode => (
  <Link to={href} className={className} onClick={onNavigate}>
    {children}
  </Link>
);

// Run a row's action after the sheet has closed: the sheet hands focus back to its opener on close, which would
// otherwise land on top of the dialog or confirm the action opens.
const afterSheet = (fn: () => void) => () => {
  setTimeout(fn, 0);
};

const SALIENCE_STEP = 0.05;
const clampSalience = (v: number) => Math.min(1, Math.max(0, Math.round(v * 100) / 100));

/** PH2-TRIAGE-A - the phone's row menu: the verbs the hover strip carries on a desktop. One phone home each. */
function PhoneMemorySheet({
  open,
  onClose,
  h,
  salience,
  onSalienceChange,
  onForgotten,
  onPromote,
  onOpenLineage,
  onOpenProvenance,
}: {
  open: boolean;
  onClose: () => void;
  h: RecallHit;
  salience: number;
  onSalienceChange: (next: number) => void;
  onForgotten: () => void;
  onPromote: () => void;
  onOpenLineage: () => void;
  onOpenProvenance: () => void;
}) {
  const forget = useForgetMemory(h.kb, h.id, h.title, onForgotten);
  const rows: MoreRow[] = [
    {
      kind: "stepper",
      label: "Salience",
      value: salience.toFixed(2),
      testId: "memory-salience-step",
      decreaseLabel: "lower salience",
      increaseLabel: "raise salience",
      canDecrease: salience > 0,
      canIncrease: salience < 1,
      onDecrease: () => onSalienceChange(clampSalience(salience - SALIENCE_STEP)),
      onIncrease: () => onSalienceChange(clampSalience(salience + SALIENCE_STEP)),
    },
    {
      icon: <Icon.Branch />,
      label: "Lineage",
      caption: "supersede chain",
      testId: "memory-act-lineage",
      onSelect: afterSheet(onOpenLineage),
    },
    {
      icon: <Icon.Anchor />,
      label: "Provenance",
      caption: "origin, currency, attention",
      testId: "memory-act-provenance",
      onSelect: afterSheet(onOpenProvenance),
    },
    {
      icon: <Icon.Arrow />,
      label: "Promote",
      caption: "to a regular kb",
      testId: "memory-act-promote",
      onSelect: afterSheet(onPromote),
    },
    ...(h.session_id
      ? [
          {
            icon: <Icon.History />,
            label: "Origin session",
            testId: "memory-act-session",
            href: `/sessions?focus=${encodeURIComponent(h.session_id)}`,
          } satisfies MoreRow,
        ]
      : []),
    {
      icon: <Icon.Trash />,
      label: "Forget",
      danger: true,
      testId: "memory-act-forget",
      onSelect: afterSheet(() => void forget()),
    },
  ];
  return <MoreSheet open={open} onClose={onClose} title="memory actions" rows={rows} renderLink={sheetLink} />;
}

// MI-W3.2b — a minimal editable salience control: renders the number as a
// plain button; a click swaps it for a bounded `<input type=number>` that
// commits on Enter/blur and cancels on Escape. Local-only edit buffer (the
// parent owns the optimistic overlay + the actual PATCH call), so a failed
// write's rollback is visible immediately.
function SalienceEdit({
  value,
  onCommit,
  tabIndex,
}: {
  value: number;
  onCommit: (next: number) => void;
  tabIndex: number;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(() => value.toFixed(2));
  // Enter and Escape hand the keyboard back to the number; a click elsewhere
  // has already moved it.
  const backRef = useRef(false);
  const btnRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (editing || !backRef.current) return;
    backRef.current = false;
    btnRef.current?.focus();
  }, [editing]);

  if (!editing) {
    return (
      <button
        ref={btnRef}
        type="button"
        tabIndex={tabIndex}
        aria-label={`salience ${value.toFixed(2)}, edit`}
        className="kb-mem__salnum kb-mem__salnum--edit"
        data-testid="memory-salience-value"
        title="click to edit salience"
        onClick={() => {
          setDraft(value.toFixed(2));
          setEditing(true);
        }}
      >
        {value.toFixed(2)}
      </button>
    );
  }

  const commit = () => {
    const parsed = Math.min(1, Math.max(0, Number(draft)));
    setEditing(false);
    if (Number.isFinite(parsed) && parsed.toFixed(2) !== value.toFixed(2)) onCommit(parsed);
  };

  return (
    <input
      type="number"
      className="kb-mem__salinput"
      data-testid="memory-salience-input"
      aria-label="salience, 0 to 1"
      min={0}
      max={1}
      step={0.05}
      value={draft}
      autoFocus
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          // The number takes the focus before the key is over: the same Enter would press it.
          e.preventDefault();
          backRef.current = true;
          e.currentTarget.blur();
        } else if (e.key === "Escape") {
          backRef.current = true;
          setEditing(false);
        }
      }}
    />
  );
}

function DecayRail({
  everyMemory,
  listed,
  basis,
  loading,
  pinned,
  bins,
  maxBin,
  hits,
  queued,
  showTools,
  onJump,
}: {
  /** Every memory in every corpus; null until the hygiene scan has answered. */
  everyMemory: number | null;
  /** How many the whole list holds, loaded or not. */
  listed: number;
  /** Which rows the panels below were worked out from. */
  basis: string;
  loading: boolean;
  pinned: number;
  bins: number[];
  maxBin: number;
  hits: RecallHit[];
  /** How many memories wait in the hygiene queue; null until known. */
  queued: number | null;
  showTools: boolean;
  onJump: (id: string) => void;
}) {
  // MI-W4.1 — hoisted from a component-local fetch to the shared
  // `useMemoryPolicy` hook so every `DecaySparkline`'s floor line reads
  // the SAME cached value instead of each re-fetching (invariant #23).
  const { policy, dropThreshold, error: policyError, flip } = useMemoryPolicy();
  const [flipError, setFlipError] = useState<string | null>(null);

  const flipPolicy = async (next: DecayPolicy) => {
    setFlipError(null);
    try {
      await flip(next);
    } catch (e) {
      setFlipError(String(e));
    }
  };

  // MI-W4.1(revision) — the "fastest-decaying scores" rollup: every
  // currently-listed hit, ranked by its TRUE score half-life ascending
  // (fastest-losing-rank first) — a real ranking-signal fact, unlike the
  // deleted "soonest to drop" rollup, which projected a floor-crossing date
  // that the actual filter (raw salience vs. floor) can never produce for
  // an above-floor memory. A hit that's ALSO below the floor right now
  // (only possible here for a pinned hit — `recall` already excludes
  // unpinned below-floor memories) shows that fact instead, since it's
  // more urgent/actionable than the half-life stat. A list where every score
  // fades alike has no fastest five: one line says so.
  const { rollup, sameRate } = useMemo(() => {
    const rows = hits.map((h) => ({
      h,
      halfLife: decayHalfLifeDays(h.decay_k ?? 0.01),
      state: floorState(h.salience, dropThreshold, h.pinned),
    }));
    const slowest = Math.max(...rows.map((r) => r.halfLife));
    const fast = rows.filter((r) => r.halfLife < slowest || r.state.kind === "below");
    return {
      rollup: fast.sort((a, b) => a.halfLife - b.halfLife).slice(0, ROLLUP_SIZE),
      sameRate: fast.length === 0 && rows[0] ? decayHalfLifeLabel(rows[0].h.decay_k ?? 0.01) : null,
    };
  }, [hits, dropThreshold]);

  return (
    <aside className="kb-mem__rail" id="kb-mem-rail" aria-label="memory stats">
      <section className="kb-mem__panel">
        <h2>How many</h2>
        <KV label="in total">{everyMemory === null ? "\u2026" : groupedNumber(everyMemory)}</KV>
        <KV label="in this list">{loading ? "\u2026" : groupedNumber(listed)}</KV>
        <KV label="loaded so far">{loading ? "\u2026" : groupedNumber(hits.length)}</KV>
        <KV label="pinned, of the loaded">{loading ? "\u2026" : groupedNumber(pinned)}</KV>
        <p className="kb-mem__basis">
          The total counts forgotten, replaced and faint memories too. Agents do not get those, and this list leaves
          them out.
        </p>
      </section>

      {showTools && (
        <nav className="kb-mem__panel" aria-label="tools under the list">
          <h2>Under the list</h2>
          <ul className="kb-mem__tools">
            {TOOLS.map((t) => (
              <li key={t.id}>
                <button type="button" onClick={() => onJump(t.id)}>
                  {t.label}
                  {t.id === "mem-hygiene" && !!queued && <b>{queued}</b>}
                </button>
              </li>
            ))}
          </ul>
        </nav>
      )}

      <section className="kb-mem__panel">
        <h2>Salience</h2>
        {!loading && <p className="kb-mem__basis">{basis}</p>}
        <div className="kb-mem__distro">
          {bins.map((c, i) => (
            <span
              key={i}
              className={`b ${i >= 7 ? "high" : ""}`}
              style={{ height: `${6 + (c / maxBin) * 42}px` }}
            />
          ))}
        </div>
        <div className="kb-mem__distroaxis">
          <span>0.0</span>
          <span>0.5</span>
          <span>1.0</span>
        </div>
      </section>

      <section className="kb-mem__decay">
        <h2>Decay policy</h2>
        <p>
          Memories below the policy threshold drop from recall on the
          next pass. Pinned memories never decay regardless of policy.
        </p>
        <div className="kb-mem__decay-ctl">
          {POLICIES.map((p) => (
            <button
              key={p}
              type="button"
              className={policy === p ? "on" : ""}
              onClick={() => flipPolicy(p)}
              aria-pressed={policy === p}
            >
              {p}
            </button>
          ))}
        </div>
        {(policyError || flipError) && (
          <div className="kb-mem__decay-err" role="alert">
            {flipError ?? policyError}
          </div>
        )}
      </section>

      {/* Last: the only panel whose height depends on the answer, so nothing moves when it comes. */}
      <section className="kb-mem__panel" data-testid="decay-rollup">
        <h2>Fastest-decaying scores</h2>
        {rollup.length > 0 && <p className="kb-mem__basis">{basis}</p>}
        {rollup.length === 0 ? (
          <p className="kb-mem__rollup-empty">
            {sameRate ? `None stands out: every ${sameRate}.` : loading ? "" : "no memories in view."}
          </p>
        ) : (
          <ul className="kb-mem__rollup">
            {rollup.map(({ h, state }) => (
              <li key={`${h.kb}:${h.id}`}>
                <Link to={artifactHref(h.kb, h.source_relative)}>{h.title}</Link>
                <span className="kb-mem__rollup-label">
                  {state.kind === "below"
                    ? floorStateLabel(state)
                    : decayHalfLifeLabel(h.decay_k ?? 0.01)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </aside>
  );
}

function KV({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="kb-mem__kv">
      <span>{label}</span>
      <b>{children}</b>
    </div>
  );
}
