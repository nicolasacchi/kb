// TERMSWITCH — the header's terminal switcher: a "Terminals" button (live
// count + needs-you badge) opening an in-place listbox in the blocks and the
// order of the column (`hub/columnOrder.ts`), which the Alt chords walk too.
// Data is the existing `["terms"]` + live-status queries and the TERMNOTIFY marks store: no fetch, stream or query key of its own, and no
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
// `sheet` presents the listbox, grouped "This project" (or "This group") /
// "Everywhere", in a bottom sheet over the page (an overlay:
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
//
// KEYJUMP: one key (`jumpChord.ts`, Alt+J unless changed) opens this same list from wherever the keyboard is on the
// page of a terminal or on the Terminals page, and closes it again; the keyboard then goes back exactly where it was.
// The popover's content is `JumpList.tsx`: the search field, the numbers, the actions. Where there is no title bar
// to hold the button the list is there for its key alone (`keyOnly`).
//
// SIDEARROWS: Alt+Right and Alt+Left (`sideArrows.ts`), on every page of a terminal, also with no title bar.
// In a window of one project or group (`hub/scope.ts`) the list, its numbers and the chords are of that one's terminals.
// When none of them needs the operator, Alt+N opens the list at "Elsewhere", with those that wait there; choosing one
// opens it in this window, whose choice stays. The sheet has every terminal, in any window.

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
import { RUN_LABEL } from "../hub/runState";
import { OPEN_GROUP_MIN, disconnectNames } from "../hub/switchModel";
import { opensHere } from "../hub/railModel";
import { FROM_HUB_STATE, buildHubUrl, switchNavOptions } from "../hub/termHub";
import { disconnectShown, rowBeside } from "../hub/useDisconnect";
import { useHeldIds } from "../hub/useHeldIds";
import { usePeekTrigger } from "../peek";
import { useIsActivePane } from "../split/paneContext";
import { elsewhereNeeds, scopeRows } from "../hub/scope";
import { useScope } from "../hub/scopeHere";
import { otherPane } from "../split/splitModel";
import { besideAnchor, openBeside, openTerminal, useSplitPage } from "../split/splitPage";
import { closeOpenTerminal, prepareTerminal } from "../enginePool";
import { askFocus, awaitsKeyboard, byTouch, dropFocusIntent, dropHeldKey, focusFrame, typesInTerminal } from "../focusIntent";
import { focusTerminalPane } from "../commands/palette/sendEntry";
import { focusBack, inDialog, inOtherDialog } from "../barFocus";
import { useTermAttention } from "../notify/attention";
import { holdPlaces, useHeldPlaces } from "../groups/heldPlaces";
import { HubSheet, type HubSheetApi } from "../hub/HubSheet";
import { offSheetEntry } from "../phone/useSheetHistory";
import { isFixed } from "../order/ownOrder";
import { matchesChord } from "../commands/palette/paletteChord";
import { getJumpChord, jumpChordText, useJumpChord } from "./jumpChord";
import { onOpenElsewhere } from "./elsewhereSignal";
import { ELSEWHERE, openingChoice } from "./jumpRows";
import { JumpList, type JumpRow } from "./JumpList";
import { visitedBefore } from "./visits";
import { buildSwitcher, type SwitcherGroup, type SwitcherModel, type SwitcherRow } from "./switcherModel";
import { chordOf, nextId, nextNeedsId } from "./switcherKeys";
import { sideArrowOf, useSideArrows } from "./sideArrows";
import { sayNowhere } from "./sideArrowsPage";
import type { TermSwitcherProps } from "./switcherProps";
import "./switcher.css";

const markOf = (r: SwitcherRow): "asks" | "finished" | null => (r.asks ? "asks" : r.finished ? "finished" : null);
const MARK_TEXT = { asks: "needs you", finished: "finished" } as const;

/** The trigger's accessible name: what its number and its mark show, in words. */
export function switcherName(live: number, needs: number): string {
  return `Terminals: ${live} live${needs > 0 ? `, ${needs} ${needs === 1 ? "needs" : "need"} you` : ""}`;
}

interface View {
  /** The Open group, above the listbox (the sheet only); empty when there is none. */
  open: SwitcherRow[];
  /** The listbox's groups. */
  groups: SwitcherGroup[];
  /** The listbox's rows, in order. */
  flat: SwitcherRow[];
  /** What a text finds besides them, in the popover. */
  more: SwitcherGroup[];
}
const elsewhereGroup = (rows: SwitcherRow[]): SwitcherGroup[] => (rows.length === 0 ? [] : [{ key: ELSEWHERE, label: "Elsewhere", rows }]);

/**
 * The sheet's own grouping: the terminals this tab holds, then the ones that need you, whichever project they
 * are in, then the rest. Each terminal is listed once.
 */
function sheetView(model: SwitcherModel): View {
  const { groups, held } = model.sheet;
  const open = held.length >= OPEN_GROUP_MIN ? held : [];
  const skip = new Set(open.map((r) => r.id));
  // One in an order of the operator's stays where it is: its mark says it, and Alt+N goes to it.
  const needs = groups.flatMap((g) => g.rows).filter((r) => r.asks && !r.current && !skip.has(r.id) && !isFixed(r.hub));
  for (const r of needs) skip.add(r.id);
  const out: SwitcherGroup[] = [];
  if (needs.length > 0) out.push({ key: "needs", label: "Needs you", rows: needs });
  for (const g of groups) {
    const rows = g.rows.filter((r) => !skip.has(r.id));
    if (rows.length > 0) out.push({ ...g, rows });
  }
  return { open, groups: out, flat: out.flatMap((g) => g.rows), more: [] };
}

const stateOf = (r: SwitcherRow): SwitcherRow["run"] => (r.asks ? "needs" : r.run);

/** What a row says, in the listbox and in the Open group alike. */
function RowContent({
  row: r,
  inProject,
  sheet,
  onPage = false,
  before = false,
}: {
  row: SwitcherRow;
  inProject: boolean;
  sheet: boolean;
  /** It is the other terminal of the page. */
  onPage?: boolean;
  /** It was open before this one. */
  before?: boolean;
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
        {r.current ? " · this terminal" : onPage ? " · on this page" : before ? " · last visited" : ""}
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
  number,
  before,
  onGo,
}: {
  row: SwitcherRow;
  domId: string;
  /** The row sits under its project: its meta does not repeat it. */
  inProject: boolean;
  sheet: boolean;
  active: boolean;
  /** It is the other terminal of the page. */
  onPage: boolean;
  /** The row has the pointer's own way to open its terminal beside this one. */
  canBeside: boolean;
  /** The digit that opens it, in the popover's first rows. */
  number?: number | undefined;
  /** It was open before this one. */
  before?: boolean;
  /** `keyboard`: the terminal gets the keyboard too (never after a finger's press). `beside`: next to this one. */
  onGo: (id: string, keyboard: boolean, beside?: boolean) => void;
}): ReactElement {
  // It ended while the list is open: the row keeps its place, and opens nothing.
  const gone = r.run === "ended";
  const besideMark = canBeside && !r.current && !onPage && !gone;
  const peek = usePeekTrigger(r.id, { disabled: r.current || sheet || gone, side: "left" });
  return (
    <div
      id={domId}
      role="option"
      // In the popover the keyboard is in the search field, and the selected option is the one Enter opens.
      aria-selected={sheet ? r.current : active}
      aria-keyshortcuts={number === undefined ? undefined : String(number)}
      aria-disabled={gone ? "true" : undefined}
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
        r.current || gone
          ? undefined
          : (e) => {
              if (e.pointerType !== "touch") prepareTerminal(r.id);
            }
      }
      onClick={gone ? undefined : (e) => onGo(r.id, !byTouch(e), !sheet && e.shiftKey)}
    >
      {number === undefined ? null : (
        <span className="kb-term-switcher__num" data-testid="kb-term-switcher-num" aria-hidden="true">
          {number}
        </span>
      )}
      <RowContent row={r} inProject={inProject} sheet={sheet} onPage={onPage} before={before} />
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

export default function TermSwitcher({ currentId, iconOnly = false, sheet = false, askBeside = 0, keyOnly = false }: TermSwitcherProps): ReactElement | null {
  const identity = useIdentity();
  if (identity?.terminal_admitted !== true) return null;
  return <Switcher currentId={currentId} iconOnly={iconOnly} sheet={sheet} askBeside={askBeside} keyOnly={keyOnly} />;
}

/** The keyboard goes back to `el`, which had it when the list was opened by its key. */
function giveBack(el: Element | null): void {
  // Nothing had it: the field that goes leaves it with nothing again.
  if (el === null || el === document.body) return;
  // The frame of a pane whose terminal is not ready.
  if (el instanceof HTMLElement && el.dataset.kbPane !== undefined && el.isConnected && focusFrame(el)) return;
  if (el instanceof HTMLElement && el.isConnected) {
    el.focus({ preventScroll: true });
    if (document.activeElement === el) return;
  }
  // Something that has gone meanwhile.
  focusTerminalPane();
}

const NO_MODEL: SwitcherModel = { groups: [], flat: [], open: [], elsewhere: [], sheet: { groups: [], held: [], count: 0, needs: 0 }, count: 0, needs: 0 };

function Switcher({
  currentId,
  iconOnly,
  sheet,
  askBeside,
  keyOnly,
}: {
  currentId: string | null;
  iconOnly: boolean;
  sheet: boolean;
  askBeside: number;
  keyOnly: boolean;
}): ReactElement {
  const navigate = useNavigate();
  const loc = useLocation();
  const { terms, isLoading, isError } = useTerms();
  const { rows: live, snoozed } = useLiveSessions();
  const scope = useScope();
  const marks = useTermAttention();
  // Live prefs: a rename, a pin or a newly remembered program title shows without a list change.
  const prefs = useTermPrefs();
  const held = useHeldIds();
  const places = useHeldPlaces();
  const [open, setOpen] = useState(false);
  // With no button to count for, the rows are read only while the list is open.
  const idle = keyOnly && !open;
  const build = (): SwitcherModel => buildSwitcher(terms, live, prefs, marks, currentId, held, holdPlaces, (rows) => scopeRows(rows, scope));
  const model = useMemo(
    () => (idle ? NO_MODEL : build()),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `places` says that `holdPlaces` may answer differently
    [idle, terms, live, prefs, marks, currentId, held, places, scope],
  );
  const page = useSplitPage();
  /** The other terminal of the page. */
  const otherId = page === null || currentId === null ? null : otherPane(page.ids, currentId);
  const activePane = useIsActivePane();
  const jumpKey = jumpChordText(useJumpChord());
  const sideKeys = useSideArrows();
  /** The list was opened by its key, and what had the keyboard then. */
  const [byKey, setByKey] = useState(false);
  const from = useRef<Element | null>(null);
  /** The terminal of the page was about to get the keyboard then. */
  const waited = useRef(false);
  // The list is open to ask which terminal opens beside this one.
  const [asking, setAsking] = useState(false);
  // The list is open to say who waits outside this window.
  const [atElsewhere, setAtElsewhere] = useState(false);
  /** Outside this window and not on the page: the ones that need the operator, then those that finished unseen. */
  const waiting = useMemo((): { needs: SwitcherRow[]; finished: SwitcherRow[] } => {
    const onPage = [currentId, otherId];
    const ids = new Set(elsewhereNeeds(model.elsewhere.map((r) => r.hub), snoozed, onPage).map((r) => r.term.id));
    return {
      needs: model.elsewhere.filter((r) => ids.has(r.id)),
      finished: model.elsewhere.filter((r) => r.finished && !ids.has(r.id) && !onPage.includes(r.id)),
    };
  }, [model.elsewhere, snoozed, currentId, otherId]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const uid = useId();
  const optId = (id: string): string => `${uid}-opt-${id}`;

  // The open sheet's way out (set while it renders): a switch closes it first. `offSheetEntry` then keeps the
  // navigation off the history entry of the terminal's sheet.
  const dismissRef = useRef<HubSheetApi["dismiss"] | null>(null);
  const latest = useRef<{ model: typeof model; currentId: string | null; otherId: string | null; othersWait: boolean; go: (id: string, keyboard: boolean, beside?: boolean) => void }>({
    model,
    currentId,
    otherId,
    othersWait: false,
    go: () => {},
  });
  latest.current = {
    model,
    currentId,
    otherId,
    othersWait: waiting.needs.length > 0,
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
          // From the Terminals page: Back is the way to it, and "beside" is beside the terminal seen last.
          const opts = currentId === null ? { state: FROM_HUB_STATE } : switchNavOptions(loc.state);
          const anchor = currentId ?? besideAnchor(id);
          if ((beside || asking) && anchor !== null) openBeside(navigate, anchor, id, opts);
          else openTerminal(navigate, id, opts, currentId ?? undefined);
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
    if (!activePane || keyOnly) return;
    const onKey = (e: globalThis.KeyboardEvent): void => {
      const chord = chordOf(e);
      if (chord === null || inDialog(e.target)) return;
      const { model: m, currentId: cur, otherId: other, go } = latest.current;
      const step = (rows: readonly SwitcherRow[], dir: 1 | -1): string | null => nextId(rows.filter((r) => r.id !== other), cur, dir);
      let to: string | null;
      if (chord === "needs") to = nextNeedsId(m.flat, cur);
      else if (chord === "nextOpen" || chord === "prevOpen") to = step(m.open, chord === "nextOpen" ? 1 : -1);
      else to = step(m.flat, chord === "next" ? 1 : -1);
      // No target: the chord is not ours to steal from the pane.
      if (to === null) {
        // Nobody here needs him, somebody elsewhere does: the list says who.
        if (chord !== "needs" || !latest.current.othersWait) return;
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat) showElsewhere.current();
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      // Key-repeat must not navigate (and remount terminals) at repeat rate.
      // Typed in a terminal, the chord keeps the keyboard in the terminal that opens; anywhere else the focus stays.
      if (!e.repeat) go(to, typesInTerminal());
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [activePane, keyOnly]);

  // Alt+Right and Alt+Left. They are never the program's while they are on, so with nowhere to go they say it. The one
  // who presses them goes there to type: the terminal gets the keyboard wherever it was on the page.
  const side = useRef((_to: "needs" | "back") => {});
  side.current = (to) => {
    if (terms.length === 0 && (isLoading || isError)) return sayNowhere("unread");
    const { flat: rows, elsewhere } = idle ? build() : model;
    const last = visitedBefore(currentId);
    // The one seen before may be of another window's project: it was on this page all the same.
    const id = to === "needs" ? nextNeedsId(rows, currentId) : ([...rows, ...elsewhere].find((r) => r.id === last)?.id ?? null);
    if (id !== null) latest.current.go(id, true);
    // As with Alt+N: nobody in this window needs him, somebody elsewhere does, and the list says who.
    else if (to === "needs" && elsewhereNeeds(elsewhere.map((r) => r.hub), snoozed, [currentId, otherId]).length > 0) showElsewhere.current();
    else sayNowhere(to);
  };
  useEffect(() => {
    if (!activePane || currentId === null) return;
    const onKey = (e: globalThis.KeyboardEvent): void => {
      const to = sideArrowOf(e);
      if (to === null || inDialog(e.target)) return;
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) side.current(to);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [activePane, currentId]);

  // The list's own key, the same way: open, and closed again. A dialog keeps it for itself, unless it is the one this
  // list is in (the phone's sheets).
  const jump = useRef(() => {});
  jump.current = () => {
    if (open) {
      if (sheet && dismissRef.current) dismissRef.current();
      else close(true);
      return;
    }
    openByKey();
  };
  const openByKey = (): void => {
    from.current = document.activeElement;
    waited.current = currentId !== null && awaitsKeyboard(currentId);
    setByKey(true);
    setActiveId(null);
    setOpen(true);
  };
  // The sheet has everyone, who needs him first: there it only opens.
  const showElsewhere = useRef(() => {});
  showElsewhere.current = () => {
    if (!sheet) {
      setAsking(false);
      setAtElsewhere(true);
    }
    if (!open) openByKey();
  };
  useEffect(() => (activePane ? onOpenElsewhere(() => showElsewhere.current()) : undefined), [activePane]);
  useEffect(() => {
    if (!activePane || jumpKey === null) return;
    const onKey = (e: globalThis.KeyboardEvent): void => {
      if (!matchesChord(e, getJumpChord()) || inOtherDialog(e.target, root.current)) return;
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) jump.current();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [activePane, jumpKey]);

  const close = (refocus: boolean): void => {
    // The key that closes the list may still be down: an Escape held too long would stop the agent.
    if (refocus) dropHeldKey();
    // Before the field goes: what has the keyboard then has not lost it in between.
    if (refocus && byKey) {
      if (waited.current && currentId !== null) askFocus(currentId);
      else giveBack(from.current);
    }
    setOpen(false);
    if (!refocus || byKey) return;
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
  // into view. What has to be in view is the active row, below. The popover's focus is `JumpList`'s.
  const before = visitedBefore(currentId);
  useEffect(() => {
    if (!open || !sheet) return;
    // By its key the list opens on the terminal that was open before this one; the Open group may hold it.
    const link = byKey && before !== null ? openList.current?.querySelector<HTMLElement>(`a[data-term="${before}"]`) : null;
    (link ?? list.current)?.focus({ preventScroll: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, when it opens
  }, [open]);

  const view = useMemo((): View => {
    if (sheet) return sheetView(model);
    if (atElsewhere) {
      const groups = elsewhereGroup([...waiting.needs, ...waiting.finished]);
      return { open: [], groups, flat: groups.flatMap((g) => g.rows), more: [...model.groups, ...elsewhereGroup(model.elsewhere)] };
    }
    if (!asking) return { open: [], groups: model.groups, flat: model.flat, more: elsewhereGroup(model.elsewhere) };
    // Asked for a second terminal: the ones on the page are no answer.
    const free = (r: SwitcherRow): boolean => !r.current && r.id !== otherId;
    const groups = model.groups.map((g) => ({ ...g, rows: g.rows.filter(free) })).filter((g) => g.rows.length > 0);
    return { open: [], groups, flat: groups.flatMap((g) => g.rows), more: elsewhereGroup(model.elsewhere.filter(free)) };
  }, [sheet, model, asking, atElsewhere, waiting, otherId]);
  const closeNames = useMemo(() => disconnectNames(view.open.map((r) => r.hub)), [view]);
  const flat = view.flat;
  const go = useCallback((id: string, keyboard: boolean, beside?: boolean): void => latest.current.go(id, keyboard, beside), []);
  // The active row is keyed by terminal id and its index derived per render, so a
  // live re-sort (beats, marks) can never move Enter onto another terminal.
  const activeRow: SwitcherRow | undefined =
    flat.find((r) => r.id === activeId) ?? (byKey && activeId === null ? openingChoice(flat, before) : undefined) ?? flat[0];
  const activeIdx = activeRow ? flat.indexOf(activeRow) : -1;
  // The active row is brought into view by the smallest scroll that shows it (none when it already
  // is, so an opening list keeps its tally), and ONLY when the reader asked: on open and on a step of
  // the arrow keys. Never because the active row changed by data: when its terminal ends while the
  // reader has wheeled down the list, the active row falls back to the first one and a scroll would
  // jump the list to the top under the pointer.
  const scrollAsked = useRef(false);
  const activeDomId = open && sheet && activeRow ? optId(activeRow.id) : null;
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
    setAtElsewhere(false);
    setByKey(false);
    setOpen(true);
  }, [askBeside]);
  useEffect(() => {
    if (open) return;
    setAsking(false);
    setAtElsewhere(false);
  }, [open]);
  const toggle = (): void => {
    if (!open) {
      const first =
        flat.find((r) => r.tier === "needs" && !r.current) ?? flat.find((r) => !r.current) ?? flat[0];
      setActiveId(first?.id ?? null);
      setByKey(false);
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
        if (activeRow) latest.current.go(activeRow.id, true);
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
  const inside = (id: string): boolean => scope === null || !model.elsewhere.some((r) => r.id === id);
  const disconnect = (id: string): void => {
    if (id === currentId) {
      const leave = (): void => offSheetEntry(() => void disconnectShown(id, navigate, loc.state, inside));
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

  /** The sheet's content. */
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
          No running terminals.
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
          aria-label="Terminals"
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
                  sheet
                  active={activeRow?.id === r.id}
                  onPage={r.id === otherId}
                  canBeside={false}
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

  const drawRow = (o: JumpRow): ReactElement => (
    <SwitcherOption
      key={o.row.id}
      row={o.row}
      domId={o.domId}
      inProject={o.inProject}
      sheet={false}
      active={o.active}
      onPage={o.row.id === otherId}
      canBeside={!asking && (currentId ?? besideAnchor(o.row.id)) !== null}
      number={o.number}
      before={o.before}
      onGo={go}
    />
  );
  // The button counts what its list has: the sheet has every terminal, in any window.
  const total = sheet ? model.sheet : model;
  const trigger = (
    <button
      type="button"
      ref={button}
      className={`kb-term__btn kb-term-switcher__btn${iconOnly ? " kb-term-switcher__btn--icon" : ""}`}
      data-testid="kb-term-switcher-btn"
      // The title bar folds this button into More by this mark when it runs out of room (TermHeader).
      data-bar-verb="terminals"
      aria-haspopup={sheet ? "dialog" : "listbox"}
      aria-expanded={open}
      aria-keyshortcuts={`${jumpKey === null ? "" : `${jumpKey} `}Alt+ArrowDown Alt+ArrowUp Alt+Shift+ArrowDown Alt+Shift+ArrowUp Alt+N${sideKeys ? " Alt+ArrowRight Alt+ArrowLeft" : ""}`}
      title={`Terminals (${jumpKey === null ? "" : `${jumpKey} opens the list, `}Alt+Up / Alt+Down switch, with Shift only the open ones, Alt+N${sideKeys ? " or Alt+Right" : ""} next that needs you${sideKeys ? ", Alt+Left the one you saw before" : ""})`}
      // The name says what the number and the mark show: how many are live, how many need you.
      aria-label={switcherName(total.count, total.needs)}
      aria-controls={open ? (sheet ? "kb-term-switcher-sheet" : `${uid}-pop`) : undefined}
      onClick={toggle}
    >
      {iconOnly ? (
        <>
          <Icon.TerminalHub aria-hidden="true" />
          <span
            className={`kb-term-switcher__count kb-term-switcher__count--badge${total.needs > 0 ? " is-needs" : ""}`}
            data-testid="kb-term-switcher-count"
            aria-hidden="true"
          >
            {total.count}
          </span>
        </>
      ) : (
        <>
          <span>Terminals</span>{" "}
          <span className="kb-term-switcher__count" data-testid="kb-term-switcher-count">
            {total.count}
          </span>
        </>
      )}
      {total.needs > 0 ? (
        <span
          className={`kb-term-switcher__badge${iconOnly ? " kb-term-switcher__badge--sr" : ""}`}
          data-testid="kb-term-switcher-needs"
          aria-hidden="true"
        >
          {total.needs}
        </span>
      ) : null}
    </button>
  );

  return (
    <div
      className={`kb-term-switcher${sheet ? " kb-term-switcher--sheet" : ""}${iconOnly ? " kb-term-switcher--icon" : ""}${keyOnly ? " kb-term-switcher--key" : ""}`}
      ref={root}
      data-testid="kb-term-switcher"
      // The keyboard went somewhere else by itself (Shift+F6, the terminal of the other pane): the list closes.
      onBlur={
        sheet
          ? undefined
          : (e) => {
              if (e.relatedTarget instanceof Node && !e.currentTarget.contains(e.relatedTarget)) setOpen(false);
            }
      }
    >
      {keyOnly ? null : trigger}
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
        <JumpList
          // Another question is another list.
          key={asking ? "beside" : atElsewhere ? "elsewhere" : "list"}
          id={`${uid}-pop`}
          model={model}
          groups={view.groups}
          more={view.more}
          elsewhere={atElsewhere}
          currentId={currentId}
          before={before}
          otherId={otherId}
          asking={asking}
          byKey={byKey}
          loading={loadingCaption}
          failed={errorCaption}
          drawRow={drawRow}
          onGo={go}
          onClose={close}
        />
      ) : null}
    </div>
  );
}
