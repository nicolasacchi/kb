// TERMSWITCH — the header's terminal switcher: a "Terminals" button (live
// count + needs-you badge) opening an in-place listbox grouped "This project" /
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
// chords and the listbox keys work the same in both.

import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { AttentionMark } from "@kb/ui/AttentionMark";
import { StateMark } from "@kb/ui/StateMark";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useTerms } from "../useTerms";
import { useTermPrefs } from "../hub/useTermPrefs";
import { RUN_LABEL, countRuns } from "../hub/runState";
import { buildHubUrl, switchNavOptions } from "../hub/termHub";
import { RunTally } from "../charts";
import { usePeekTrigger } from "../peek";
import { premintTicket } from "../ticketStash";
import { focusTerminalPane } from "../commands/palette/sendEntry";
import { focusBack } from "../barFocus";
import { useTermAttention } from "../notify/attention";
import { HubSheet, type HubSheetApi } from "../hub/HubSheet";
import { buildSwitcher, type SwitcherGroup, type SwitcherRow } from "./switcherModel";
import { chordOf, nextId, nextNeedsId } from "./switcherKeys";
import type { TermSwitcherProps } from "./switcherProps";
import "./switcher.css";

const markOf = (r: SwitcherRow): "asks" | "finished" | null => (r.asks ? "asks" : r.finished ? "finished" : null);
const MARK_TEXT = { asks: "needs you", finished: "finished" } as const;

/** The trigger's accessible name: what its number and its mark show, in words. */
export function switcherName(live: number, needs: number): string {
  return `Terminals: ${live} live${needs > 0 ? `, ${needs} ${needs === 1 ? "needs" : "need"} you` : ""}`;
}

/** The sheet's own grouping: terminals that need you come first, whichever project they are in. */
type SheetGroup = Omit<SwitcherGroup, "key"> & { key: SwitcherGroup["key"] | "needs" };
function sheetView(groups: readonly SwitcherGroup[]): { groups: SheetGroup[]; flat: SwitcherRow[] } {
  const needs = groups.flatMap((g) => g.rows).filter((r) => r.asks && !r.current);
  const skip = new Set(needs.map((r) => r.id));
  const out: SheetGroup[] = [];
  if (needs.length > 0) out.push({ key: "needs", label: "Needs you", rows: needs });
  for (const g of groups) {
    const rows = g.rows.filter((r) => !skip.has(r.id));
    if (rows.length > 0) out.push({ ...g, rows });
  }
  return { groups: out, flat: out.flatMap((g) => g.rows) };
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
  onGo,
}: {
  row: SwitcherRow;
  domId: string;
  /** The row sits under "This project": its meta does not repeat the project. */
  inProject: boolean;
  sheet: boolean;
  active: boolean;
  onGo: (id: string) => void;
}): ReactElement {
  const peek = usePeekTrigger(r.id, { disabled: r.current || sheet, side: "left" });
  const mark = markOf(r);
  const state = r.asks ? "needs" : r.run;
  const word = RUN_LABEL[state];
  // "working · Working" says nothing twice: a headline that is only the state word is dropped.
  const headline = r.headline.trim().toLowerCase() === word ? "" : r.headline;
  // The popover's "needs you" attention mark is the word itself: such a row's line is the headline
  // alone. The sheet's mark is a glyph, so there the line keeps the word.
  const sayWord = sheet || mark !== "asks" || headline === "";
  return (
    <div
      id={domId}
      role="option"
      aria-selected={r.current}
      aria-current={r.current ? "true" : undefined}
      className="kb-term-switcher__row"
      data-testid="kb-term-switcher-row"
      data-term={r.id}
      data-run={state}
      data-mark={mark ?? undefined}
      data-active={active ? "true" : undefined}
      {...peek}
      // A mouse or pen press already tells which terminal opens next: its ticket is in flight before
      // the click lands. A touch press is also how every scroll over the list starts, so it asks for
      // nothing; the activation itself does (`go`).
      onPointerDown={
        r.current
          ? undefined
          : (e) => {
              if (e.pointerType !== "touch") premintTicket(r.id);
            }
      }
      onClick={() => onGo(r.id)}
    >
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
      </span>
      <span className="kb-term-switcher__meta">
        {r.harness}
        {inProject ? "" : ` · ${r.project}`}
        {r.current ? " · this terminal" : ""}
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
    </div>
  );
}

export default function TermSwitcher({ currentId, iconOnly = false, sheet = false }: TermSwitcherProps): ReactElement | null {
  const identity = useIdentity();
  if (identity?.terminal_admitted !== true) return null;
  return <Switcher currentId={currentId} iconOnly={iconOnly} sheet={sheet} />;
}

function Switcher({
  currentId,
  iconOnly,
  sheet,
}: {
  currentId: string;
  iconOnly: boolean;
  sheet: boolean;
}): ReactElement {
  const navigate = useNavigate();
  const loc = useLocation();
  const { terms, isLoading, isError } = useTerms();
  const { rows: live } = useLiveSessions();
  const marks = useTermAttention();
  // Live prefs: a rename, a pin or a newly remembered program title shows without a list change.
  const prefs = useTermPrefs();
  const model = useMemo(
    () => buildSwitcher(terms, live, prefs, marks, currentId),
    [terms, live, prefs, marks, currentId],
  );
  const [open, setOpen] = useState(false);
  const [activeId, setActiveId] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const uid = useId();
  const optId = (id: string): string => `${uid}-opt-${id}`;

  // The open sheet's way out (set while it renders): a switch closes it first, so the navigation
  // never lands on top of the sheet's own history entry.
  const dismissRef = useRef<HubSheetApi["dismiss"] | null>(null);
  const latest = useRef<{ model: typeof model; currentId: string; go: (id: string) => void }>({
    model,
    currentId,
    go: () => {},
  });
  latest.current = {
    model,
    currentId,
    go: (id) => {
      // Every way of switching (a row, Enter or Space on the active row, an Alt chord) asks for the next
      // terminal's ticket just before it navigates; a press on a row asked already (the call is idempotent).
      if (id !== currentId) premintTicket(id);
      const nav = (): void => void navigate(buildHubUrl({ id }), switchNavOptions(loc.state));
      if (sheet && open && dismissRef.current) {
        dismissRef.current(nav);
        return;
      }
      setOpen(false);
      nav();
    },
  };

  // Alt chords: capture phase on window so a focused xterm never sees a match.
  // Registered only while this component is mounted.
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent): void => {
      const chord = chordOf(e);
      if (chord === null) return;
      const { model: m, currentId: cur, go } = latest.current;
      const to = chord === "needs" ? nextNeedsId(m.flat, cur) : nextId(m.flat, cur, chord === "next" ? 1 : -1);
      // No target: the chord is not ours to steal from the pane.
      if (to === null) return;
      e.preventDefault();
      e.stopPropagation();
      // Key-repeat must not navigate (and remount terminals) at repeat rate.
      if (!e.repeat) go(to);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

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

  const view = useMemo(
    () => (sheet ? sheetView(model.groups) : { groups: model.groups as SheetGroup[], flat: model.flat }),
    [sheet, model],
  );
  const flat = view.flat;
  // The tally counts the live terminals by what they are doing (the list never holds an ended one).
  const tally = useMemo(() => countRuns(model.flat.map((r) => r.run)), [model]);
  const go = useCallback((id: string): void => latest.current.go(id), []);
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
  const toggle = (): void => {
    if (!open) {
      const first =
        flat.find((r) => r.tier === "needs" && !r.current) ?? flat.find((r) => !r.current) ?? flat[0];
      setActiveId(first?.id ?? null);
      scrollAsked.current = true;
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
        if (activeRow) latest.current.go(activeRow.id);
        break;
      case "Escape":
        e.preventDefault();
        e.stopPropagation();
        close(true);
        break;
      case "Tab":
        setOpen(false);
        break;
    }
  };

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
      {!loadingCaption && !errorCaption && flat.length === 0 ? (
        <p className="kb-term-switcher__cap" role="status">
          No running terminals.
        </p>
      ) : null}
      {flat.length > 0 ? (
        <div
          ref={list}
          role="listbox"
          tabIndex={-1}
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
                  sheet={sheet}
                  active={activeRow?.id === r.id}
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
        aria-keyshortcuts="Alt+ArrowDown Alt+ArrowUp Alt+N"
        title="Terminals (Alt+Up / Alt+Down switch, Alt+N next that needs you)"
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
          {flat.length > 0 ? (
            <div className="kb-term-switcher__tally" data-testid="kb-term-switcher-tally">
              <RunTally counts={tally} label="Live terminals by state" />
            </div>
          ) : null}
          {body}
        </div>
      ) : null}
    </div>
  );
}
