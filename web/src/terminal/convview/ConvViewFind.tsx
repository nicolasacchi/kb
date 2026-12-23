// CVFIND - find in the Conversation view: ONE toolbar input, two result groups that
// are never merged or de-duplicated.
//   Group 1 "Prompts, answers, asks (whole session)": the server find over the full
//     prompt/answer/ask text of every turn. Instant; no turns=all.
//   Group 2 "Tool output and other text": only after the explicit button. One turns=all
//     load, then a client scan over every item the view can show (tool headline, result
//     preview, raw result and the agent's thinking included), with the coverage stated
//     (N of M turns loaded). A thinking hit says so on its row.
// The highlight reaches the list only through `onHighlight`; the query is never stored,
// logged or put in a URL.

import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";
import type { ConvMatch } from "../../api/generated/ConvMatch";
import type { Turn } from "../../api/generated/Turn";
import { useConvFind, FIND_MIN_CHARS, normalizeFindQuery } from "../../hooks/useConvFind";
import { useConvTurns } from "../../hooks/useConvTurns";
import { heldCount } from "./mergeTurns";
import { liveCoverage } from "./leanTurn";
import { keepFocus, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { typingInput } from "../barFocus";
import { buildIndex, coverageCaption, hitKeyFor, scan, step, SCAN_CAP, type ScanHit } from "./convFind";
import "./convFind.css";

export interface ConvViewFindProps {
  sid: string | undefined;
  /** Set the highlight the list renders (query and the active hit). */
  onHighlight(h: ConvHighlight): void;
  /** Scroll a turn into view; false when it is not loaded yet. */
  jumpTo(turnId: string): boolean;
  /**
   * PHUICONV: the phone's find is a real icon button that opens the same field over the toolbar, with a
   * close button; absent = the desktop slot, unchanged.
   */
  phone?: boolean;
  /**
   * TAILSPA: the live tail's turns (those beyond the last capture, plus the in-progress turn's fresher
   * version). They join the loaded set that is searched; absent = capture-only.
   */
  liveTurns?: readonly Turn[];
}

const NO_TURNS: readonly Turn[] = [];
/** A match in the live tail: found in the browser, over turns the daemon's whole-session find cannot know. */
type LiveMatch = ConvMatch & { live: true };

const SCAN_DEBOUNCE_MS = 250;
const SETTLE_MS = 50;
const SETTLE_TRIES = 12;
const MARK_SCROLL_MS = 80;
const MARK_SCROLL_TRIES = 6;
const GAP_LEAD_TURNS = 5;
const NOT_SHOWN = "Turn not shown in this view";

type Group = 1 | 2;
interface Sel {
  group: Group;
  i: number;
}
type Load = { kind: "idle" } | { kind: "earlier"; done: number; total: number } | { kind: "all" };

const sleep = (ms: number): Promise<void> => new Promise((r) => window.setTimeout(r, ms));
const isAbort = (e: unknown): boolean => e instanceof DOMException && e.name === "AbortError";

/**
 * Where the keyboard goes when find lets it go. On the desktop the turn list: it stays inside the
 * reader, so the next Esc closes the reader and never reaches the agent, and a printable key still goes
 * to the prompt. On the phone the terminal's input that can type (the direct-typing proxy, never
 * xterm's read-only textarea); where nothing can type, the turn list as well.
 */
function leaveFind(from: HTMLElement | null, phone: boolean): void {
  const list = from?.closest("[data-kb-convview]")?.querySelector<HTMLElement>('[data-testid="convview-scroll"]') ?? null;
  const target = phone ? (typingInput(from?.closest('[data-testid="kb-terminal"]') ?? null) ?? list) : list;
  target?.focus({ preventScroll: true });
}

/** Bring the active mark near the top of the list's own scroller. True when it was there already, or as near as the list goes. */
function scrollToActiveMark(from: HTMLElement | null): boolean {
  const view = from?.closest("[data-kb-convview]");
  const sc = view?.querySelector<HTMLElement>('[data-testid="convview-scroll"]');
  const mark = sc?.querySelector<HTMLElement>('mark[data-active="true"]');
  if (!sc || !mark) return false;
  const by = mark.getBoundingClientRect().top - sc.getBoundingClientRect().top - sc.clientHeight / 4;
  if (Math.abs(by) < 1) return true;
  const before = sc.scrollTop;
  sc.scrollTop += by;
  return sc.scrollTop === before;
}

/**
 * Put the active mark in its place after a jump, and again until it is found there: the list lands a jump by
 * estimated row heights and measures the rows a frame or two later, which moves them under the mark.
 */
export function placeActiveMark(from: () => HTMLElement | null, tries = MARK_SCROLL_TRIES): void {
  window.setTimeout(() => {
    if (!scrollToActiveMark(from()) && tries > 1) placeActiveMark(from, tries - 1);
  }, MARK_SCROLL_MS);
}

function FindBody(props: ConvViewFindProps): ReactElement {
  const { sid } = props;
  const [query, setQuery] = useState("");
  const [panelOpen, setPanelOpen] = useState(false);
  const [sel, setSel] = useState<Sel | null>(null);
  const [lastGroup, setLastGroup] = useState<Group>(1);
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const [load, setLoad] = useState<Load>({ kind: "idle" });
  const [toolsOn, setToolsOn] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [notes, setNotes] = useState<Readonly<Record<string, string>>>({});
  const rootRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const abortRef = useRef<AbortController | null>(null); // the group 1 gap load
  const allRef = useRef<AbortController | null>(null); // the turns=all load (survives typing)

  const normQ = normalizeFindQuery(query);
  const asked = normQ.length >= FIND_MIN_CHARS;

  // Group 1: the server find (its own 250 ms debounce; a superseded answer is never shown).
  const find = useConvFind(sid, query, false, true);
  const g1Server: ConvMatch[] = find.status === "ok" && find.result?.kind === "ok" ? find.result.find.matches : [];
  const g1Truncated = find.status === "ok" && find.result?.kind === "ok" ? find.result.find.truncated : false;

  // The held turns share the view's cache key, so a window loaded here lands in the view too.
  const turns = useConvTurns(sid, { enabled: true });
  const heldList = useMemo(() => turns.value?.windows.flatMap((w) => w.turns) ?? [], [turns.value]);
  const liveTurns = props.liveTurns ?? NO_TURNS;
  // The live tail joins the loaded set (a fresher in-progress turn replaces the captured one).
  const turnList = useMemo(() => {
    if (liveTurns.length === 0) return heldList;
    const ids = new Set(liveTurns.map((t) => t.id));
    return [...heldList.filter((t) => !ids.has(t.id)), ...liveTurns];
  }, [heldList, liveTurns]);
  const held = heldCount(turns.value);
  // TURNSLIM: a captured turn that arrived after the turns=all load (a capture refresh) may hold a
  // stubbed tool result. It is not searchable until read whole, so it is not counted as loaded and
  // is filled in while tool-output find is on. Live tail turns are never stubbed or filled; a stub that a live turn
  // replaces is searched through the live copy (counted in `searchable`, not read whole).
  const { stubs, searchable, liveExtra } = useMemo(() => liveCoverage(heldList, liveTurns, held), [heldList, liveTurns, held]);
  const fillTried = useRef(new Set<string>());

  // Group 2: a debounced scan over an index built once per held value and opt-in.
  const [scanQ, setScanQ] = useState("");
  useEffect(() => {
    if (!asked) {
      setScanQ("");
      return;
    }
    const t = window.setTimeout(() => setScanQ(normQ), SCAN_DEBOUNCE_MS);
    return () => window.clearTimeout(t);
  }, [normQ, asked]);
  useEffect(() => {
    if (!toolsOn) return;
    const gen = turns.value?.captureGen ?? "";
    for (const o of stubs) {
      const k = `${gen}:${o}`;
      if (fillTried.current.has(k)) continue;
      fillTried.current.add(k);
      void turns.loadFull(o).catch(() => undefined);
    }
  }, [toolsOn, stubs, turns]);
  const dq = asked ? scanQ : "";
  // Prompts and answers of the live turns, found in the browser and listed after the daemon's matches.
  const liveHits = useMemo((): LiveMatch[] => {
    if (liveTurns.length === 0 || dq === "") return [];
    const seen = new Set(g1Server.map((m) => m.id));
    return scan(buildIndex(liveTurns, { includeTools: false }), dq)
      .hits.filter((h, i, all) => !seen.has(h.turnId) && all.findIndex((x) => x.turnId === h.turnId) === i)
      .map((h) => ({ n: h.ordinal, id: h.turnId, field: h.field, excerpt: h.excerpt, live: true }));
  }, [liveTurns, dq, g1Server]);
  const g1: Array<ConvMatch | LiveMatch> = useMemo(() => (liveHits.length === 0 ? g1Server : [...g1Server, ...liveHits]), [g1Server, liveHits]);
  const index = useMemo(() => (toolsOn ? buildIndex(turnList, { includeTools: true }) : []), [turnList, toolsOn]);
  const g2 = useMemo(() => (toolsOn && dq !== "" ? scan(index, dq) : { hits: [] as ScanHit[], capped: false }), [index, dq, toolsOn]);
  const g2Fresh = dq === normQ;

  const latest = useRef({ g1, g2, turns, props, normQ });
  latest.current = { g1, g2, turns, props, normQ };

  // A new query starts from scratch: nothing selected, nothing loading, no row notes.
  useEffect(() => {
    abortRef.current?.abort();
    setSel(null);
    setActiveKey(null);
    setNotes({});
    setLoad((l) => (l.kind === "all" ? l : { kind: "idle" }));
    setLoadError(null);
  }, [normQ]);

  // Highlight only through onHighlight; clearing the query or unmounting clears it.
  const sentRef = useRef(false);
  useEffect(() => {
    if (dq === "") {
      if (sentRef.current) {
        sentRef.current = false;
        latest.current.props.onHighlight(NO_HIGHLIGHT);
      }
      return;
    }
    sentRef.current = true;
    latest.current.props.onHighlight({ query: dq, activeKey });
  }, [dq, activeKey]);
  useEffect(
    () => () => {
      abortRef.current?.abort();
      allRef.current?.abort();
      latest.current.props.onHighlight(NO_HIGHLIGHT);
    },
    [],
  );

  // The shell engaged this body from a focus: keep the keyboard in the input.
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const setNote = useCallback((key: string, text: string | null): void => {
    setNotes((n) => {
      if (text === null) {
        if (!(key in n)) return n;
        const next = { ...n };
        delete next[key];
        return next;
      }
      return { ...n, [key]: text };
    });
  }, []);

  const finishJump = useCallback(
    (ok: boolean, noteKey: string): void => {
      if (!ok) {
        setNote(noteKey, NOT_SHOWN);
        return;
      }
      setPanelOpen(false);
      placeActiveMark(() => rootRef.current);
    },
    [setNote],
  );

  const activate = useCallback(
    async (group: Group, i: number): Promise<void> => {
      const cur = latest.current;
      setSel({ group, i });
      setLastGroup(group);
      abortRef.current?.abort();
      const ac = new AbortController();
      abortRef.current = ac;
      const noteKey = `g${group}:${i}`;
      setNote(noteKey, null);
      if (group === 2) {
        const hit = cur.g2.hits[i];
        if (!hit) return;
        setActiveKey(hit.key);
        finishJump(latest.current.props.jumpTo(hit.turnId), noteKey);
        return;
      }
      const m = cur.g1[i];
      if (!m) return;
      if ("live" in m) {
        // A live turn is always in the list; its ordinal is the view's own, so nothing is loaded for it.
        const live = latest.current.props.liveTurns?.find((t) => t.id === m.id);
        setActiveKey(live ? hitKeyFor(live, latest.current.normQ) : null);
        finishJump(latest.current.props.jumpTo(m.id), noteKey);
        return;
      }
      let loaded = false;
      const from = cur.turns.loadedFrom;
      if (from !== undefined && m.n < from) {
        loaded = true;
        setLoad({ kind: "earlier", done: 0, total: 0 });
        try {
          await cur.turns.loadThrough(Math.max(0, m.n - GAP_LEAD_TURNS), {
            signal: ac.signal,
            onProgress: (done, total) => setLoad({ kind: "earlier", done, total }),
          });
        } catch (e) {
          if (!ac.signal.aborted && !isAbort(e)) setNote(noteKey, "Could not load earlier turns");
          if (abortRef.current === ac) setLoad({ kind: "idle" });
          return;
        }
        if (abortRef.current === ac) setLoad({ kind: "idle" });
      }
      // The committed window reaches this component one render later.
      for (let k = 0; k < SETTLE_TRIES && !ac.signal.aborted; k += 1) {
        if (latest.current.turns.turnsByOrdinal.has(m.n) || !loaded) break;
        await sleep(SETTLE_MS);
      }
      if (ac.signal.aborted) return;
      const turn = latest.current.turns.turnsByOrdinal.get(m.n);
      setActiveKey(turn ? hitKeyFor(turn, latest.current.normQ) : null);
      finishJump(latest.current.props.jumpTo(m.id), noteKey);
    },
    [finishJump, setNote],
  );

  const searchTools = useCallback(async (): Promise<void> => {
    allRef.current?.abort();
    const ac = new AbortController();
    allRef.current = ac;
    setLoadError(null);
    setLoad({ kind: "all" });
    try {
      await latest.current.turns.loadAll({ signal: ac.signal });
    } catch (e) {
      if (allRef.current === ac) setLoad({ kind: "idle" });
      if (!ac.signal.aborted && !isAbort(e)) setLoadError("Could not load every turn");
      return;
    }
    if (ac.signal.aborted) return;
    setLoad({ kind: "idle" });
    setToolsOn(true);
  }, []);

  const cancel = (): void => {
    abortRef.current?.abort();
    allRef.current?.abort();
    setLoad({ kind: "idle" });
  };

  const clear = (): void => {
    abortRef.current?.abort();
    allRef.current?.abort();
    setQuery("");
    setScanQ("");
    setPanelOpen(false);
    setToolsOn(false);
    setSel(null);
    setActiveKey(null);
    setLoad({ kind: "idle" });
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>): void => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (query !== "") clear();
      e.currentTarget.blur();
      leaveFind(rootRef.current, props.phone === true);
      return;
    }
    if (e.key !== "Enter") return;
    e.preventDefault();
    const counts: Record<Group, number> = { 1: g1.length, 2: g2Fresh ? g2.hits.length : 0 };
    const other: Group = lastGroup === 1 ? 2 : 1;
    const group: Group = counts[lastGroup] > 0 ? lastGroup : counts[other] > 0 ? other : lastGroup;
    const next = step(counts[group], sel && sel.group === group ? sel.i : -1, e.shiftKey ? -1 : 1);
    if (next >= 0) void activate(group, next);
  };

  const selCount = sel ? (sel.group === 1 ? g1.length : g2.hits.length) : 0;
  const showPanel = asked && panelOpen;

  return (
    <div className="kb-convfind" ref={rootRef} data-testid="convview-find">
      {props.phone ? null : <Icon.Search className="kb-convfind__glyph" aria-hidden="true" focusable={false} />}
      <input
        ref={inputRef}
        type="text"
        className="kb-convfind__input"
        data-testid="convview-find-input"
        aria-label="Find in conversation"
        placeholder="Find (/)"
        autoComplete="off"
        spellCheck={false}
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setPanelOpen(true);
        }}
        onFocus={() => setPanelOpen(true)}
        onKeyDown={onKeyDown}
      />
      {sel ? (
        <span className="kb-convfind__count" data-testid="convview-find-count">
          {`${sel.i + 1} of ${selCount}`}
        </span>
      ) : null}
      {load.kind !== "idle" ? (
        <span className="kb-convfind__status" role="status" data-testid="convview-find-progress">
          {load.kind === "earlier"
            ? load.total > 0
              ? `Loading earlier turns ${load.done}/${load.total}`
              : "Loading earlier turns"
            : "Loading every turn"}
          <button type="button" className="kb-convview__btn" data-testid="convview-find-cancel" onMouseDown={keepFocus} onClick={cancel}>
            Cancel
          </button>
        </span>
      ) : null}
      {showPanel ? (
        <div className="kb-convfind__panel" data-testid="convview-find-panel" data-kb-wheel-own="">
          <section className="kb-convfind__group" data-testid="convview-find-g1" aria-label="Prompts, answers, asks">
            <h3 className="kb-convfind__head">{`Prompts, answers, asks (whole session)${find.status === "ok" ? ` - ${g1.length}` : ""}`}</h3>
            {find.status === "pending" ? <p className="kb-convfind__note">Searching...</p> : null}
            {find.status === "error" ? <p className="kb-convfind__note">The search failed</p> : null}
            {find.status === "ok" && g1.length === 0 ? <p className="kb-convfind__note">No matches</p> : null}
            <ul className="kb-convfind__list">
              {g1.map((m, i) => (
                <li key={`${m.id}:${i}`}>
                  <button
                    type="button"
                    className="kb-convfind__row"
                    data-testid="convview-find-g1-hit"
                    aria-current={sel?.group === 1 && sel.i === i ? "true" : undefined}
                    onMouseDown={keepFocus}
                    onClick={() => void activate(1, i)}
                  >
                    <span className="kb-convfind__ord">{"live" in m ? "live" : `#${m.n}`}</span>
                    <span className="kb-convfind__excerpt">{m.excerpt}</span>
                  </button>
                  {notes[`g1:${i}`] ? <span className="kb-convfind__rownote">{notes[`g1:${i}`]}</span> : null}
                </li>
              ))}
            </ul>
            {g1Truncated ? <p className="kb-convfind__note">more matches than shown</p> : null}
          </section>
          <section className="kb-convfind__group" data-testid="convview-find-g2" aria-label="Tool output and other text">
            {toolsOn ? (
              <>
                <h3 className="kb-convfind__head" data-testid="convview-find-g2-head">
                  {`${coverageCaption(searchable, turns.total, liveExtra)}${g2Fresh ? ` - ${g2.hits.length}${g2.capped ? "+" : ""}` : ""}`}
                </h3>
                {searchable < turns.total ? <p className="kb-convfind__note">{`Only ${searchable} of ${turns.total} turns could be searched.`}</p> : null}
                {!g2Fresh ? <p className="kb-convfind__note">Searching...</p> : null}
                {g2Fresh && g2.hits.length === 0 ? <p className="kb-convfind__note">No matches</p> : null}
                <ul className="kb-convfind__list">
                  {(g2Fresh ? g2.hits : []).map((h, i) => (
                    <li key={`${h.key}:${i}`}>
                      <button
                        type="button"
                        className="kb-convfind__row"
                        data-testid="convview-find-g2-hit"
                        data-field={h.field}
                        aria-current={sel?.group === 2 && sel.i === i ? "true" : undefined}
                        onMouseDown={keepFocus}
                        onClick={() => void activate(2, i)}
                      >
                        <span className="kb-convfind__ord">{h.field === "thinking" ? `#${h.ordinal} thinking` : `#${h.ordinal}`}</span>
                        <span className="kb-convfind__excerpt">{h.excerpt}</span>
                      </button>
                      {notes[`g2:${i}`] ? <span className="kb-convfind__rownote">{notes[`g2:${i}`]}</span> : null}
                    </li>
                  ))}
                </ul>
                {g2.capped ? <p className="kb-convfind__note">{`showing first ${SCAN_CAP}`}</p> : null}
              </>
            ) : (
              <>
                <button
                  type="button"
                  className="kb-convview__btn"
                  data-testid="convview-find-tools"
                  disabled={load.kind === "all"}
                  onMouseDown={keepFocus}
                  onClick={() => void searchTools()}
                >
                  Also search tool output
                </button>
                {loadError ? <p className="kb-convfind__note">{loadError}</p> : null}
              </>
            )}
          </section>
        </div>
      ) : null}
    </div>
  );
}

/**
 * The find slot. Until the operator focuses the input (click, or `/` from inside the view)
 * it is a bare field: no query hook is mounted, so an idle view costs nothing. The first
 * focus swaps in the engine, which takes the keyboard back.
 */
export function ConvViewFind(props: ConvViewFindProps): ReactElement {
  const [engaged, setEngaged] = useState(false);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const engagedRef = useRef(false);
  engagedRef.current = engaged;
  const phone = props.phone === true;

  // `/` focuses the input from inside the view (never from another text field).
  useEffect(() => {
    const view = wrapRef.current?.closest("[data-kb-convview]");
    if (!view) return;
    const onKey = (e: Event): void => {
      const ev = e as globalThis.KeyboardEvent;
      if (ev.key !== "/" || ev.ctrlKey || ev.metaKey || ev.altKey) return;
      const t = ev.target as HTMLElement | null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)) return;
      // With text selected a typed character belongs to the prompt (`keyGoesToPrompt`).
      if (!phone && document.getSelection()?.isCollapsed === false) return;
      ev.preventDefault();
      if (engagedRef.current) wrapRef.current?.querySelector("input")?.focus();
      else setEngaged(true);
    };
    view.addEventListener("keydown", onKey);
    return () => view.removeEventListener("keydown", onKey);
  }, [phone]);

  const lp = useLongPressLabel();
  if (phone) {
    return (
      <div className="kb-convfind-slot" ref={wrapRef} data-find-phone="" {...(engaged ? { "data-open": "" } : {})}>
        {engaged ? (
          <>
            <FindBody {...props} />
            <button
              type="button"
              className="kb-convview__btn kb-convview__btn--icon"
              data-testid="convview-find-close"
              aria-label="Close find"
              title="Close find"
              onMouseDown={keepFocus}
              onClick={() => {
                leaveFind(wrapRef.current, true);
                setEngaged(false);
              }}
              {...lp.bind}
            >
              <Icon.X width={20} height={20} aria-hidden="true" focusable={false} />
            </button>
          </>
        ) : (
          <>
            {/* The bare field stays in the tree, out of sight and out of the accessibility tree, so the
                view's input contract (one find input, same ids) does not depend on the button. */}
            <div className="kb-convfind" style={{ display: "none" }}>
              <input
                type="text"
                className="kb-convfind__input"
                data-testid="convview-find-input"
                aria-label="Find in conversation"
                placeholder="Find (/)"
                autoComplete="off"
                spellCheck={false}
                value=""
                readOnly
                tabIndex={-1}
              />
            </div>
            <button
              type="button"
              className="kb-convview__btn kb-convview__btn--icon"
              data-testid="convview-find-open"
              aria-label="Find in conversation"
              title="Find in conversation"
              onMouseDown={keepFocus}
              onClick={() => setEngaged(true)}
              {...lp.bind}
            >
              <Icon.Search width={20} height={20} aria-hidden="true" focusable={false} />
            </button>
          </>
        )}
        <LongPressLabelView label={lp.label} />
      </div>
    );
  }

  return (
    <div className="kb-convfind-slot" ref={wrapRef}>
      {engaged ? (
        <FindBody {...props} />
      ) : (
        <div className="kb-convfind">
          <Icon.Search className="kb-convfind__glyph" aria-hidden="true" focusable={false} />
          <input
            type="text"
            className="kb-convfind__input"
            data-testid="convview-find-input"
            aria-label="Find in conversation"
            placeholder="Find (/)"
            autoComplete="off"
            spellCheck={false}
            value=""
            readOnly
            onFocus={() => setEngaged(true)}
          />
        </div>
      )}
    </div>
  );
}
