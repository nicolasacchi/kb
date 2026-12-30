// TERMSWITCH — the header's terminal switcher: a "Terminals" button (live
// count + needs-you badge) opening an in-place listbox grouped "This project" (or "This group") /
// "Everywhere". Data is the existing `["terms"]` + live-status queries and the
// TERMNOTIFY marks store: no fetch, stream or query key of its own, and no
// terminal bytes. The popover is NOT portalled (a phone panel is a full-bleed
// Sheet; a body-level popover would sit behind it).
//
// TERMUI: every row says what its terminal is doing (the run state's mark and
// word, then the hub row's headline), the desktop popover opens with a tally of
// the live terminals by state, resting on another terminal's row shows the peek
// card, and the connection ticket of the terminal about to open is requested on
// the press, before the page switches.
//
// PHUIHUB: two opt-in props for the phone panel (types in switcherProps.ts, both
// default off and then the markup and CSS are exactly the desktop ones):
// `iconOnly` draws the trigger as the TerminalHub icon with a count badge, and
// `sheet` presents the same listbox in a bottom sheet over the page (an overlay:
// the terminal is not resized and the keyboard state is untouched). The Alt
// chords and the listbox keys work the same in both. Once this tab holds two
// terminals or more, the sheet leads with an "Open" group: links in the order
// they were opened, each with a control that disconnects its terminal. It sits
// above the listbox, not in it: an option cannot hold a button.
//
// Two terminals on the page (`split/`): each pane has a switcher of its own, and what it opens takes that
// pane's place. Shift+Enter, Shift with a click, or a row's mark for the mouse open the terminal BESIDE this
// one; so does every way of choosing while the list asks for it (`askBeside`, the More menu's "Open beside").
// The Alt chords are the active pane's, and a step skips the terminal that is on the page already.

import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
} from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { AttentionMark } from "@kb/ui/AttentionMark";
import { StateMark } from "@kb/ui/StateMark";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useTerms } from "../useTerms";
import { useTermPrefs } from "../hub/useTermPrefs";
import { originWords, rowCount } from "../../lib/sessionWays";
import { RUN_LABEL, countRuns } from "../hub/runState";
import { OPEN_GROUP_MIN, disconnectNames } from "../hub/switchModel";
import { opensHere } from "../hub/railModel";
import { buildHubUrl, switchNavOptions } from "../hub/termHub";
import { disconnectShown, rowBeside } from "../hub/useDisconnect";
import { useHeldIds } from "../hub/useHeldIds";
import { RunTally } from "../charts";
import { usePeekTrigger } from "../peek";
import { useIsActivePane } from "../split/paneContext";
import { otherPane } from "../split/splitModel";
import { openBeside, openTerminal, useSplitPage } from "../split/splitPage";
import { closeOpenTerminal, prepareTerminal } from "../enginePool";
import { askFocus, byTouch, dropFocusIntent, typesInTerminal } from "../focusIntent";
import { focusTerminalPane } from "../commands/palette/sendEntry";
import { focusBack, inDialog } from "../barFocus";
import { useTermAttention } from "../notify/attention";
import { holdPlaces, useHeldPlaces } from "../groups/heldPlaces";
import { HubSheet, type HubSheetApi } from "../hub/HubSheet";
import { offSheetEntry } from "../phone/useSheetHistory";
import { buildSwitcher, type SwitcherGroup, type SwitcherModel, type SwitcherRow } from "./switcherModel";
import { chordOf, nextId, nextNeedsId } from "./switcherKeys";
import type { TermSwitcherProps } from "./switcherProps";
import "./switcher.css";

const markOf = (r: SwitcherRow): "asks" | "finished" | null => (r.asks ? "asks" : r.finished ? "finished" : null);
const MARK_TEXT = { asks: "needs you", finished: "finished" } as const;

/** The trigger's accessible name: what its number and its mark show, in words. */
export function switcherName(live: number, needs: number): string {
  return `Terminals: ${live} live${needs > 0 ? `, ${needs} ${needs === 1 ? "needs" : "need"} you` : ""}`;
}

type SheetGroup = Omit<SwitcherGroup, "key"> & { key: SwitcherGroup["key"] | "needs" };
interface View {
  /** The Open group, above the listbox (the sheet only); empty when there is none. */
  open: SwitcherRow[];
  /** The listbox's groups. */
  groups: SheetGroup[];
  /** The listbox's rows, in order. */
  flat: SwitcherRow[];
}
/**
 * The sheet's own grouping: the terminals this tab holds, then the ones that need you, whichever project they
 * are in, then the rest. Each terminal is listed once.
 */
function sheetView(model: SwitcherModel): View {
  const open = model.held.length >= OPEN_GROUP_MIN ? model.held : [];
  const skip = new Set(open.map((r) => r.id));
  const needs = model.flat.filter((r) => r.asks && !r.current && !skip.has(r.id));
  for (const r of needs) skip.add(r.id);
  const out: SheetGroup[] = [];
  if (needs.length > 0) out.push({ key: "needs", label: "Needs you", rows: needs });
  for (const g of model.groups) {
    const rows = g.rows.filter((r) => !skip.has(r.id));
    if (rows.length > 0) out.push({ ...g, rows });
  }
  return { open, groups: out, flat: out.flatMap((g) => g.rows) };
}

const stateOf = (r: SwitcherRow): SwitcherRow["run"] => (r.asks ? "needs" : r.run);

/** What a row says, in the listbox and in the Open group alike. */
function RowContent({
  row: r,
  inProject,
  sheet,
  onPage = false,
}: {
  row: SwitcherRow;
  inProject: boolean;
  sheet: boolean;
  /** It is the other terminal of the page. */
  onPage?: boolean;
}): ReactElement {
  const mark = markOf(r);
  const state = stateOf(r);
  const word = RUN_LABEL[state];
  // The session it came from, and on the first of several ways how many there are.
  const { origin } = r.hub.term;
  const count = rowCount(r.hub.term);
  // "working · Working" says nothing twice: a headline that is only the state word is dropped.
  const headline = r.headline.trim().toLowerCase() === word ? "" : r.headline;
  // The popover's "needs you" attention mark is the word itself: such a row's line is the headline
  // alone. The sheet's mark is a glyph, so there the line keeps the word.
  const sayWord = sheet || mark !== "asks" || headline === "";
  return (
    <>
      <span className="kb-term-switcher__lead" aria-hidden="true">
        <StateMark state={state} />
      </span>
      {/* dir="auto": a right-to-left name is cut at its end, not at its beginning. */}
      <span className="kb-term-switcher__title" dir="auto">
        {r.title}
      </span>
      <span className="kb-term-switcher__doing" data-testid="kb-term-switcher-doing">
        {sayWord ? <span className="kb-term-switcher__run">{word}</span> : null}
        {sayWord && headline !== "" ? " · " : ""}
        {headline}
        {origin === undefined ? "" : `${sayWord || headline !== "" ? " · " : ""}${originWords(origin)}`}
      </span>
      <span className="kb-term-switcher__meta">
        {r.harness}
        {inProject ? "" : ` · ${r.project}`}
        {r.current ? " · this terminal" : onPage ? " · on this page" : ""}
        {count === null ? "" : ` · ${count}`}
      </span>
      {mark ? (
        sheet ? (
          <span className={`kb-term-switcher__mark kb-term-switcher__mark--${mark}`}>
            <AttentionMark kind={mark} />
          </span>
        ) : (
          <span className={`kb-term-switcher__mark kb-term-switcher__mark--${mark}`}>
            <span className="kb-term-switcher__shape" aria-hidden="true" />
            {MARK_TEXT[mark]}
          </span>
        )
      ) : null}
      {sheet && r.current ? <Icon.Check className="kb-term-switcher__check" aria-hidden="true" /> : null}
    </>
  );
}

/**
 * One terminal of the list. Its own component so each row can be a peek trigger (a hook per row):
 * hovering a row that is not the open terminal shows the preview card. The sheet is a modal over
 * the page, so its rows never ask for one.
 */
function SwitcherOption({
  row: r,
  domId,
  inProject,
  sheet,
  active,
  onPage,
  canBeside,
  onGo,
}: {
  row: SwitcherRow;
  domId: string;
  /** The row sits under "This project": its meta does not repeat the project. */
  inProject: boolean;
  sheet: boolean;
  active: boolean;
  /** It is the other terminal of the page. */
  onPage: boolean;
  /** The row has the pointer's own way to open its terminal beside this one. */
  canBeside: boolean;
  /** `keyboard`: the terminal gets the keyboard too (never after a finger's press). `beside`: next to this one. */
  onGo: (id: string, keyboard: boolean, beside?: boolean) => void;
}): ReactElement {
  const besideMark = canBeside && !r.current && !onPage;
  const peek = usePeekTrigger(r.id, { disabled: r.current || sheet, side: "left" });
  return (
    <div
      id={domId}
      role="option"
      aria-selected={r.current}
      aria-current={r.current ? "true" : undefined}
      className={`kb-term-switcher__row${besideMark ? " kb-term-switcher__row--beside" : ""}`}
      data-testid="kb-term-switcher-row"
      data-term={r.id}
      data-run={stateOf(r)}
      data-mark={markOf(r) ?? undefined}
      data-active={active ? "true" : undefined}
      {...peek}
      // A mouse or pen press already tells which terminal opens next: its ticket is in flight before
      // the click lands. A touch press is also how every scroll over the list starts, so it asks for
      // nothing; the activation itself does (`go`).
      onPointerDown={
        r.current
          ? undefined
          : (e) => {
              if (e.pointerType !== "touch") prepareTerminal(r.id);
            }
      }
      onClick={(e) => onGo(r.id, !byTouch(e), !sheet && e.shiftKey)}
    >
      <RowContent row={r} inProject={inProject} sheet={sheet} onPage={onPage} />
      {/* For the pointer only: an option holds no button, and the keyboard has Shift+Enter (the line under the list). */}
      {besideMark ? (
        <span
          className="kb-term-switcher__beside"
          data-testid="kb-term-switcher-beside"
          aria-hidden="true"
          title="Open beside"
          onClick={(e) => {
            e.stopPropagation();
            onGo(r.id, !byTouch(e), true);
          }}
        >
          <Icon.SplitView />
        </span>
      ) : null}
    </div>
  );
}

/** One terminal of the sheet's Open group: a link to it, and beside the link the control that lets go of it. */
function OpenRow({
  row: r,
  disconnectName,
  onGo,
  onDisconnect,
}: {
  row: SwitcherRow;
  /** What its control is called: no two rows of the group share it. */
  disconnectName: string | undefined;
  onGo: (id: string, keyboard: boolean) => void;
  onDisconnect: (id: string) => void;
}): ReactElement {
  return (
    <li className="kb-term-switcher__openitem">
      <Link
        to={buildHubUrl({ id: r.id })}
        className="kb-term-switcher__row"
        data-testid="kb-term-switcher-row"
        data-term={r.id}
        data-run={stateOf(r)}
        data-mark={markOf(r) ?? undefined}
        aria-current={r.current ? "page" : undefined}
        // As in the listbox: a touch press may be the start of a scroll, so it prepares nothing.
        onPointerDown={
          r.current
            ? undefined
            : (e) => {
                if (e.pointerType !== "touch" && opensHere(e)) prepareTerminal(r.id);
              }
        }
        onClick={(e) => {
          if (!opensHere(e)) return;
          // The sheet closes first, then the page switches (`go`), so the link does not navigate by itself.
          e.preventDefault();
          onGo(r.id, false);
        }}
      >
        <RowContent row={r} inProject={false} sheet />
      </Link>
      <button
        type="button"
        className="kb-term-switcher__close"
        data-testid="kb-term-switcher-disconnect"
        aria-label={disconnectName}
        title="Disconnect. The terminal keeps running."
        onClick={() => onDisconnect(r.id)}
      >
        <Icon.X aria-hidden="true" />
      </button>
    </li>
  );
}

export default function TermSwitcher({ currentId, iconOnly = false, sheet = false, askBeside = 0 }: TermSwitcherProps): ReactElement | null {
  const identity = useIdentity();
  if (identity?.terminal_admitted !== true) return null;
  return <Switcher currentId={currentId} iconOnly={iconOnly} sheet={sheet} askBeside={askBeside} />;
}

function Switcher({
  currentId,
  iconOnly,
  sheet,
  askBeside,
}: {
  currentId: string;
  iconOnly: boolean;
  sheet: boolean;
  askBeside: number;
}): ReactElement {
  const navigate = useNavigate();
  const loc = useLocation();
  const { terms, isLoading, isError } = useTerms();
  const { rows: live } = useLiveSessions();
  const marks = useTermAttention();
  // Live prefs: a rename, a pin or a newly remembered program title shows without a list change.
  const prefs = useTermPrefs();
  const held = useHeldIds();
  const places = useHeldPlaces();
  const model = useMemo(
    () => buildSwitcher(terms, live, prefs, marks, currentId, held, holdPlaces),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `places` says that `holdPlaces` may answer differently
    [terms, live, prefs, marks, currentId, held, places],
  );
  const page = useSplitPage();
  /** The other terminal of the page. */
  const otherId = page === null ? null : otherPane(page.ids, currentId);
  const activePane = useIsActivePane();
  const [open, setOpen] = useState(false);
  // The list is open to ask which terminal opens beside this one.
  const [asking, setAsking] = useState(false);
  const [activeId, setActiveId] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const uid = useId();
  const optId = (id: string): string => `${uid}-opt-${id}`;

  // The open sheet's way out (set while it renders): a switch closes it first. `offSheetEntry` then keeps the
  // navigation off the history entry of the terminal's sheet.
  const dismissRef = useRef<HubSheetApi["dismiss"] | null>(null);
  const latest = useRef<{ model: typeof model; currentId: string; otherId: string | null; go: (id: string, keyboard: boolean, beside?: boolean) => void }>({
    model,
    currentId,
    otherId,
    go: () => {},
  });
  latest.current = {
    model,
    currentId,
    otherId,
    go: (id, keyboard, beside = false) => {
      // The sheet is the phone layout's: no terminal is given the keyboard there.
      if (keyboard && !sheet) askFocus(id);
      else dropFocusIntent();
      // Every way of switching (a row, Enter or Space on the active row, an Alt chord) prepares the next
      // terminal just before it navigates; a press on a row did already (the call is idempotent).
      if (id !== currentId) prepareTerminal(id);
      // The terminal on screen: choosing it only closes the list. A second history entry for the same page
      // would make the next Back do nothing.
      const nav = (): void => {
        if (id === currentId) return;
        offSheetEntry(() => {
          if (beside || asking) openBeside(navigate, currentId, id, switchNavOptions(loc.state));
          else openTerminal(navigate, id, switchNavOptions(loc.state), currentId);
        });
      };
      if (sheet && open && dismissRef.current) {
        dismissRef.current(nav);
        return;
      }
      setOpen(false);
      nav();
    },
  };

  // Alt chords: capture phase on window so a focused xterm never sees a match.
  // Registered only while this component is mounted, in the active pane.
  useEffect(() => {
    if (!activePane) return;
    const onKey = (e: globalThis.KeyboardEvent): void => {
      const chord = chordOf(e);
      if (chord === null || inDialog(e.target)) return;
      const { model: m, currentId: cur, otherId: other, go } = latest.current;
      const step = (rows: readonly SwitcherRow[], dir: 1 | -1): string | null => nextId(rows.filter((r) => r.id !== other), cur, dir);
      let to: string | null;
      if (chord === "needs") to = nextNeedsId(m.flat, cur);
      else if (chord === "nextOpen" || chord === "prevOpen") to = step(m.held, chord === "nextOpen" ? 1 : -1);
      else to = step(m.flat, chord === "next" ? 1 : -1);
      // No target: the chord is not ours to steal from the pane.
      if (to === null) return;
      e.preventDefault();
      e.stopPropagation();
      // Key-repeat must not navigate (and remount terminals) at repeat rate.
      // Typed in a terminal, the chord keeps the keyboard in the terminal that opens; anywhere else the focus stays.
      if (!e.repeat) go(to, typesInTerminal());
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [activePane]);

  const close = (refocus: boolean): void => {
    setOpen(false);
    if (!refocus) return;
    button.current?.focus();
    // A trigger the narrow title bar has folded into More cannot take focus: More, where its row is, gets it;
    // a bar with no More hands it to the terminal instead of nothing.
    if (document.activeElement !== button.current && !focusBack(root.current?.closest(".kb-term__bar") ?? null, null)) focusTerminalPane();
  };

  useEffect(() => {
    // The sheet has its own scrim; the outside-press rule is the popover's.
    if (!open || sheet) return;
    // Outside pointerdown closes WITHOUT refocusing the button: the user just
    // pointed somewhere else (often the terminal) and focus must follow that.
    const onDown = (e: PointerEvent): void => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown, true);
    return () => document.removeEventListener("pointerdown", onDown, true);
  }, [open, sheet]);

  // Focusing the listbox must not scroll: the browser would bring the whole (tall) list's box
  // into view and scroll the tally above it away. What has to be in view is the active row, below.
  useEffect(() => {
    if (open) list.current?.focus({ preventScroll: true });
  }, [open]);

  const view = useMemo((): View => {
    if (sheet) return sheetView(model);
    if (!asking) return { open: [], groups: model.groups, flat: model.flat };
    // Asked for a second terminal: the ones on the page are no answer.
    const groups = model.groups
      .map((g) => ({ ...g, rows: g.rows.filter((r) => !r.current && r.id !== otherId) }))
      .filter((g) => g.rows.length > 0);
    return { open: [], groups, flat: groups.flatMap((g) => g.rows) };
  }, [sheet, model, asking, otherId]);
  const closeNames = useMemo(() => disconnectNames(view.open.map((r) => r.hub)), [view]);
  const flat = view.flat;
  // The tally counts the live terminals by what they are doing (the list never holds an ended one).
  const tally = useMemo(() => countRuns(model.flat.map((r) => r.run)), [model]);
  const go = useCallback((id: string, keyboard: boolean, beside?: boolean): void => latest.current.go(id, keyboard, beside), []);
  // The active row is keyed by terminal id and its index derived per render, so a
  // live re-sort (beats, marks) can never move Enter onto another terminal.
  const activeRow: SwitcherRow | undefined = flat.find((r) => r.id === activeId) ?? flat[0];
  const activeIdx = activeRow ? flat.indexOf(activeRow) : -1;
  // The active row is brought into view by the smallest scroll that shows it (none when it already
  // is, so an opening list keeps its tally), and ONLY when the reader asked: on open and on a step of
  // the arrow keys. Never because the active row changed by data: when its terminal ends while the
  // reader has wheeled down the list, the active row falls back to the first one and a scroll would
  // jump the list to the top under the pointer.
  const scrollAsked = useRef(false);
  const activeDomId = open && activeRow ? optId(activeRow.id) : null;
  useEffect(() => {
    if (!scrollAsked.current) return;
    scrollAsked.current = false;
    if (activeDomId !== null) document.getElementById(activeDomId)?.scrollIntoView?.({ block: "nearest" });
  });
  const askedLast = useRef(askBeside);
  useEffect(() => {
    if (askedLast.current === askBeside) return;
    askedLast.current = askBeside;
    setAsking(true);
    setActiveId(null);
    scrollAsked.current = true;
    setOpen(true);
  }, [askBeside]);
  useEffect(() => {
    if (!open) setAsking(false);
  }, [open]);
  const toggle = (): void => {
    if (!open) {
      const first =
        flat.find((r) => r.tier === "needs" && !r.current) ?? flat.find((r) => !r.current) ?? flat[0];
      setActiveId(first?.id ?? null);
      // An Open group leads the sheet: the list opens at its top, not scrolled down to the active row.
      scrollAsked.current = view.open.length === 0;
    }
    setOpen(!open);
  };
  const step = (to: number): void => {
    const r = flat[to];
    if (!r) return;
    // Asked only when the step renders (a step onto the row already held renders nothing, and a
    // request left standing would be spent by the next data change).
    if (r.id !== activeId) scrollAsked.current = true;
    setActiveId(r.id);
  };

  const onListKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const n = flat.length;
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        if (n > 0) step((activeIdx + 1) % n);
        break;
      case "ArrowUp":
        e.preventDefault();
        if (n > 0) step((activeIdx - 1 + n) % n);
        break;
      case "Home":
        e.preventDefault();
        step(0);
        break;
      case "End":
        e.preventDefault();
        step(Math.max(0, n - 1));
        break;
      case "Enter":
      case " ":
        e.preventDefault();
        if (activeRow) latest.current.go(activeRow.id, true, !sheet && e.shiftKey);
        break;
      case "Escape":
        e.preventDefault();
        e.stopPropagation();
        close(true);
        break;
      case "Tab":
        // With an Open group above the list, Tab moves inside the sheet (which keeps it there).
        if (view.open.length === 0) setOpen(false);
        break;
    }
  };

  // Let go of an open terminal. The one on screen: the sheet closes, then its page is left. Another one: the
  // sheet stays, and focus moves from the control that goes to the row beside it (or, when that leaves one
  // terminal and so no group, to the list with that terminal active).
  const openList = useRef<HTMLUListElement>(null);
  const refocus = useRef<string | null>(null);
  const disconnect = (id: string): void => {
    if (id === currentId) {
      const leave = (): void => offSheetEntry(() => void disconnectShown(id, navigate, loc.state));
      if (dismissRef.current) {
        dismissRef.current(leave);
        return;
      }
      setOpen(false);
      leave();
      return;
    }
    const beside = rowBeside(
      view.open.map((r) => r.id),
      id,
    );
    if (openList.current?.contains(document.activeElement)) refocus.current = beside;
    if (beside !== null) setActiveId(beside);
    closeOpenTerminal(id);
  };
  useLayoutEffect(() => {
    const id = refocus.current;
    if (id === null) return;
    refocus.current = null;
    const links = [...(openList.current?.querySelectorAll<HTMLElement>("a[data-term]") ?? [])];
    const to =
      links.find((el) => el.dataset.term === id) ??
      list.current ??
      root.current?.querySelector<HTMLElement>("[data-kb-sheet]");
    to?.focus({ preventScroll: true });
  }, [view]);

  const loadingCaption = isLoading && terms.length === 0;
  const errorCaption = isError && terms.length === 0;

  const body = (
    <>
      {loadingCaption ? (
        <p className="kb-term-switcher__cap" role="status">
          Loading terminals…
        </p>
      ) : null}
      {errorCaption ? (
        <p className="kb-term-switcher__cap" role="status">
          Cannot read the terminal list.
        </p>
      ) : null}
      {!loadingCaption && !errorCaption && flat.length === 0 && view.open.length === 0 ? (
        <p className="kb-term-switcher__cap" role="status">
          {asking ? "No other terminal to open beside this one." : "No running terminals."}
        </p>
      ) : null}
      {view.open.length > 0 ? (
        <div role="group" aria-labelledby={`${uid}-g-open`} data-testid="kb-term-switcher-open">
          <div id={`${uid}-g-open`} className="kb-term-switcher__group">
            Open
          </div>
          <ul className="kb-term-switcher__openlist" ref={openList}>
            {view.open.map((r) => (
              <OpenRow
                key={r.id}
                row={r}
                disconnectName={closeNames.get(r.id)}
                onGo={go}
                onDisconnect={disconnect}
              />
            ))}
          </ul>
        </div>
      ) : null}
      {flat.length > 0 ? (
        <div
          ref={list}
          role="listbox"
          // A tab stop only beside an Open group, so Tab can come back from it.
          tabIndex={view.open.length > 0 ? 0 : -1}
          aria-label={asking ? "Open beside this terminal" : "Terminals"}
          aria-activedescendant={activeRow ? optId(activeRow.id) : undefined}
          className="kb-term-switcher__list"
          data-testid="kb-term-switcher-list"
          onKeyDown={onListKey}
        >
          {view.groups.map((g) => (
            <div role="group" aria-labelledby={`${uid}-g-${g.key}`} key={g.key}>
              <div id={`${uid}-g-${g.key}`} role="presentation" className="kb-term-switcher__group">
                {g.label}
              </div>
              {g.rows.map((r) => (
                <SwitcherOption
                  key={r.id}
                  row={r}
                  domId={optId(r.id)}
                  inProject={g.key === "project"}
                  sheet={sheet}
                  active={activeRow?.id === r.id}
                  onPage={r.id === otherId}
                  canBeside={!sheet && !asking}
                  onGo={go}
                />
              ))}
            </div>
          ))}
        </div>
      ) : null}
      {flat.length === 1 && flat[0].current ? (
        <p className="kb-term-switcher__cap" role="status">
          No other terminals.
        </p>
      ) : null}
    </>
  );

  return (
    <div
      className={`kb-term-switcher${sheet ? " kb-term-switcher--sheet" : ""}${iconOnly ? " kb-term-switcher--icon" : ""}`}
      ref={root}
      data-testid="kb-term-switcher"
    >
      <button
        type="button"
        ref={button}
        className={`kb-term__btn kb-term-switcher__btn${iconOnly ? " kb-term-switcher__btn--icon" : ""}`}
        data-testid="kb-term-switcher-btn"
        // The title bar folds this button into More by this mark when it runs out of room (TermHeader).
        data-bar-verb="terminals"
        aria-haspopup={sheet ? "dialog" : "listbox"}
        aria-expanded={open}
        aria-keyshortcuts="Alt+ArrowDown Alt+ArrowUp Alt+Shift+ArrowDown Alt+Shift+ArrowUp Alt+N"
        title="Terminals (Alt+Up / Alt+Down switch, with Shift only the open ones, Alt+N next that needs you)"
        // The name says what the number and the mark show: how many are live, how many need you.
        aria-label={switcherName(model.count, model.needs)}
        aria-controls={open ? (sheet ? "kb-term-switcher-sheet" : `${uid}-pop`) : undefined}
        onClick={toggle}
      >
        {iconOnly ? (
          <>
            <Icon.TerminalHub aria-hidden="true" />
            <span
              className={`kb-term-switcher__count kb-term-switcher__count--badge${model.needs > 0 ? " is-needs" : ""}`}
              data-testid="kb-term-switcher-count"
              aria-hidden="true"
            >
              {model.count}
            </span>
          </>
        ) : (
          <>
            <span>Terminals</span>{" "}
            <span className="kb-term-switcher__count" data-testid="kb-term-switcher-count">
              {model.count}
            </span>
          </>
        )}
        {model.needs > 0 ? (
          <span
            className={`kb-term-switcher__badge${iconOnly ? " kb-term-switcher__badge--sr" : ""}`}
            data-testid="kb-term-switcher-needs"
            aria-hidden="true"
          >
            {model.needs}
          </span>
        ) : null}
      </button>
      {open && sheet ? (
        <HubSheet title="Terminals" id="kb-term-switcher-sheet" onClose={() => setOpen(false)}>
          {({ dismiss }) => {
            dismissRef.current = dismiss;
            return (
              <div className="kb-term-switcher__sheetbody" data-testid="kb-term-switcher-pop">
                {body}
              </div>
            );
          }}
        </HubSheet>
      ) : null}
      {open && !sheet ? (
        <div className="kb-term-switcher__pop" data-testid="kb-term-switcher-pop" id={`${uid}-pop`}>
          {asking ? (
            <p className="kb-term-switcher__cap" data-testid="kb-term-switcher-asking">
              Which terminal opens beside this one?
            </p>
          ) : null}
          {flat.length > 0 && !asking ? (
            <div className="kb-term-switcher__tally" data-testid="kb-term-switcher-tally">
              <RunTally counts={tally} label="Live terminals by state" />
            </div>
          ) : null}
          {body}
          {!asking && flat.some((r) => !r.current && r.id !== otherId) ? (
            <p className="kb-term-switcher__cap kb-term-switcher__keys">Shift+Enter opens it beside this one.</p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
