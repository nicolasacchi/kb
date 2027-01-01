// BSHELL — the one host layout for a terminal at /term/:id.
//
// The shell is about ONE terminal, the one the page follows: with two side by side (`split/SplitPanes.tsx`,
// its child) the active one. It stays mounted when that changes; what belongs to a terminal (the right
// panel's tab, the banners) is keyed by its id and starts over.
//
// A pure layout host: no fetching, no TanStack (the rail's open tab and its
// mode are local state mirrored to localStorage; terminal bytes never enter a
// query cache, #23). Slots render in order header, pane, rail.
//
//   desktop  grid `1fr minmax(var(--term-rail-w), 340px)`: the pane, and a
//            right rail in one of three modes: open (the registered tabs and
//            the active tab's panel), mini (a 44 px strip of facts and tab
//            icons, no tab body mounted) or closed.
//   phone    the pane child renders unchanged (the panel brings its own
//            full-bleed sheet); the shell adds ONE non-modal bottom layer with
//            the same tabs. It is not `ui/Sheet`: a second focus trap would
//            fight the panel's. Tab content mounts only while it is expanded.
//
// The phone branch predicate is `usePhonePanel()` (the panel's own), never
// `useIsMobile()`, so shell and panel always agree. No global key binding here.

import {
  Fragment,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from "react";
import { Icon } from "@kb/ui/icons";
import { PanelBody, PanelHandle, PanelTabs, type PanelTab } from "@kb/ui/SidePanel";
import { useKeyboardInset } from "@kb/ui/useKeyboardOpen";
import { usePhonePanel } from "../hooks/useIsMobile";
import { isRailTabId, railTabs, showPanelsLabel, useClosedPanelQuestions, type RailTabId } from "./rail/registry";
import { TermRailContext, type TermRailContextValue } from "./rail/context";
import { MiniRail } from "./rail/mini/MiniRail";
import { JustAttachedCard } from "./files/JustAttached";
import { ControlBanner } from "../components/dispatch/ControlBanner";
import { NeedsYouBanner } from "./needs/NeedsYouBanner";
import { askFocus } from "./focusIntent";
import { requestPendingJump } from "./needs/pendingJump";
import { useNeedsTop } from "./needs/useNeedsTop";
import "./rail/registerTabs";
import { announceLayout } from "./layoutSignal";
import type { SideMode } from "./paneRoom";
import { RAIL_MINI_KEY, RAIL_OPEN_KEY, readRail, writeChoice } from "./sideChoice";
import { chooseSide, usePanelRoom } from "./usePaneRoom";
import { useTerminalScrollLock } from "./useScrollPin";
import { useDropGuard } from "./attach/useDropGuard";
import "./termShell.css";
import "./scrollpin.css";
import "./phone/sheetTouch.css";
import { useTermLayer } from "./phone/useSheetHistory";

export interface TermShellProps {
  termId: string;
  harness: string;
  sid?: string;
  /** BINDFIX: `sid` is the server's cwd guess, not a verified binding. */
  presumed?: boolean;
  /** BINDFIX: the terminal's own cwd (the rail's project source when nothing is verified). */
  cwd?: string;
  /** The project the server names by that cwd. */
  project?: string;
  header?: ReactNode;
  /**
   * DK-TERM-A: the desktop title bar hosts the rail toggle (through `TermRailContext.railToggle`) and the
   * shell draws no bar of its own. Ignored on a phone panel, which never had a toggle. Default false: the
   * shell renders exactly the bar it always did (tablet and narrow desktops).
   */
  toolbarInHeader?: boolean;
  /**
   * Two terminals share the page, and the right panel is this one's (its name, said at the panel's head).
   * Each pane then draws its own banners, so the shell draws none.
   */
  panelsOf?: string;
  /** Opens Review changes; the page has the address. It keeps its identity. */
  openReview?: (termId: string, copy?: string) => void;
  /** The pane, or the two of them. */
  children: ReactNode;
  /** BPHONE's key row: always a sibling of the pane (never inside the fixed grip layer). */
  keyRow?: ReactNode;
}

export const RAIL_TAB_KEY = "kb-term-rail-tab";

/** The stored tab. What the Board tab had is in Now; one that is no tab, or is none any more ("commands"), is the first choice again. */
function readTab(): RailTabId {
  try {
    const v = window.localStorage.getItem(RAIL_TAB_KEY);
    if (v === "board") return "now";
    return isRailTabId(v) ? v : "conversation";
  } catch {
    return "conversation";
  }
}

/** VIS2: one glyph per rail tab (the whole map lives here; unknown ids never occur, RailTabId is closed). */
const TAB_ICON: Record<RailTabId, (p: { "aria-hidden": true }) => ReactElement> = {
  now: (p) => <Icon.Clock {...p} />,
  conversation: (p) => <Icon.Comment {...p} />,
  agents: (p) => <Icon.Agents {...p} />,
  changes: (p) => <Icon.Branch {...p} />,
  files: (p) => <Icon.Folder {...p} />,
  knowledge: (p) => <Icon.Facts {...p} />,
};

/** The registered tabs as the side panel's; `node` stays with the shell. A count of what runs is calm: nobody waits. */
type Tab = PanelTab<RailTabId> & { node: ReactNode };
const panelTabs = (): Tab[] =>
  railTabs().map(({ badgeKind = "pending", ...t }) => ({
    ...t,
    icon: TAB_ICON[t.id]({ "aria-hidden": true }),
    badgeWord: badgeKind,
    badgeTone: badgeKind === "running" ? "ok" : "warn",
    attrs: { "data-testid": `term-tab-${t.id}` },
  }));

/** The phone's handle. While the panels are closed it says how many questions wait. */
function Handle({ open, name, controls, onToggle }: { open: boolean; name: string | undefined; controls: string; onToggle: () => void }): ReactElement {
  const questions = useClosedPanelQuestions();
  return (
    <PanelHandle
      open={open}
      onToggle={onToggle}
      label={open ? `Hide panels, ${name ?? ""}` : showPanelsLabel(questions)}
      controls={controls}
      name={open ? name : undefined}
      badge={open ? undefined : questions}
      className="kb-termshell__handle"
      attrs={{ "data-testid": "term-sheet-handle" }}
    />
  );
}

/** The shell's own bar's button, where no title bar has it. */
function PanelsToggle({ open, controls, onToggle }: { open: boolean; controls: string; onToggle: () => void }): ReactElement {
  const questions = useClosedPanelQuestions();
  return (
    <button
      type="button"
      className="kb-termshell__toggle"
      data-testid="term-rail-toggle"
      aria-expanded={open}
      aria-controls={controls}
      aria-label={!open && questions > 0 ? showPanelsLabel(questions) : undefined}
      onClick={onToggle}
    >
      {open ? "Hide panels" : "Show panels"}
      {!open && questions > 0 ? <span className="kb-panel__badge kb-panel__badge--inline">{questions}</span> : null}
    </button>
  );
}

/** Where focus lands after a rail control replaced itself (the control it was on is gone). */
type RailFocus = "expand" | "shrink" | "tab" | "toggle";

function railFocusTarget(root: HTMLElement, want: RailFocus, railId: string): HTMLElement | null {
  if (want === "toggle") {
    // The shell's own toggle or the title bar's: whichever names the rail. Of two title bars, the active pane's.
    const named = [...root.querySelectorAll<HTMLElement>("button[aria-expanded]")].filter((b) => b.getAttribute("aria-controls") === railId);
    return named.find((b) => b.closest("[data-kb-pane][data-active]") !== null) ?? named[0] ?? null;
  }
  if (want === "tab") {
    const rail = root.querySelector<HTMLElement>(".kb-termshell__rail");
    // A tab body that already took focus for itself (the pending request's row) keeps it.
    if (!rail || rail.contains(document.activeElement)) return null;
    return rail.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
  }
  return root.querySelector<HTMLElement>(`[data-testid="term-rail-${want}"]`);
}

export function TermShell(props: TermShellProps): ReactElement {
  const phone = usePhonePanel();
  const idBase = useId();
  const [tab, setTab] = useState<RailTabId>(readTab);
  // Two stored facts, three modes: `open` is "the rail is visible", `mini` is which visible mode the reader
  // chose (kept while closed, so reopening returns to it). `mode` is what is SHOWN: a rail chosen open is
  // the mini strip while the terminal needs its room (`paneRoom.ts`), and that is never stored.
  const [open, setOpen] = useState<boolean>(() => readRail().open);
  const [mini, setMini] = useState<boolean>(() => readRail().mini);
  const chosen: SideMode = !open ? "closed" : mini ? "mini" : "open";
  const railId = `${idBase}-rail`;
  // A rail control that replaces itself hands focus to its counterpart (see the effect below).
  const focusNext = useRef<RailFocus | null>(null);
  const mode = usePanelRoom(chosen, {
    phone,
    element: () => document.getElementById(railId),
    onOwnChange: (shrunk) => {
      if (document.getElementById(railId)?.contains(document.activeElement)) focusNext.current = shrunk ? "expand" : "shrink";
    },
  });
  // The phone's panels sheet is open for one terminal: another one starts with it closed.
  const { termId } = props;
  const [sheetFor, setSheetFor] = useState<string | null>(null);
  const sheetOpen = sheetFor === termId;
  const setSheetOpen = useCallback((on: boolean) => setSheetFor(on ? termId : null), [termId]);
  const layerRef = useRef<HTMLDivElement | null>(null);
  const needsSlotRef = useRef<HTMLDivElement | null>(null);
  useNeedsTop(needsSlotRef, phone);
  useKeyboardInset(layerRef, phone);
  const tabs = panelTabs();
  const current = tabs.find((t) => t.id === tab) ?? tabs[0];
  const selectTab = useCallback((id: RailTabId) => {
    setTab(id);
    writeChoice(RAIL_TAB_KEY, id);
  }, []);
  // PHONEMIN: a successful paste from inside the phone sheet drops it to its grip so the result shows.
  // Desktop provides no callback at all (the field stays undefined).
  const onPasted = useCallback(() => setSheetOpen(false), [setSheetOpen]);
  const opener = useRef<HTMLElement | null>(null);
  const openPanels = useCallback((from: HTMLElement | null) => {
    opener.current = from;
    setSheetOpen(true);
  }, [setSheetOpen]);
  // Opened from More, the panels take the focus only when no input kept it (the soft keyboard stays up),
  // and closing them gives it back.
  useEffect(() => {
    const from = opener.current;
    if (!from) return;
    const lost = document.activeElement === document.body;
    if (sheetOpen) {
      if (lost) layerRef.current?.querySelector("button")?.focus();
      return;
    }
    opener.current = null;
    if (lost || layerRef.current?.contains(document.activeElement)) from.focus({ preventScroll: true });
  }, [sheetOpen]);
  const jump = useRef<(termId?: string) => void>(() => {});
  // Shown from elsewhere on the page. The keyboard goes along only when it was on the control that was pressed: a
  // click leaves it in the terminal.
  const showTab = useRef<(id: RailTabId, from: HTMLElement | null) => void>(() => {});
  const openTab = useCallback((id: RailTabId, from: HTMLElement | null) => showTab.current(id, from), []);
  const [shows, setShows] = useState(0);
  const railCtx = useMemo<TermRailContextValue>(
    () => ({
      termId: props.termId,
      harness: props.harness,
      sid: props.sid,
      presumed: props.presumed,
      cwd: props.cwd,
      project: props.project,
      selectTab,
      openTab,
      openReview: props.openReview,
      jumpToPending: (id) => jump.current(id),
      ...(phone ? { onPasted, openPanels } : {}),
    }),
    [props.termId, props.harness, props.sid, props.presumed, props.cwd, props.project, props.openReview, selectTab, openTab, phone, onPasted, openPanels],
  );
  const toggleRail = useCallback(() => {
    announceLayout("right-panel");
    chooseSide("right", open ? "closed" : mini ? "mini" : "open");
    setOpen(!open);
    writeChoice(RAIL_OPEN_KEY, open ? "0" : "1");
  }, [open, mini]);
  const showRail = useCallback((asMini: boolean) => {
    announceLayout("right-panel");
    chooseSide("right", asMini ? "mini" : "open");
    setOpen(true);
    setMini(asMini);
    writeChoice(RAIL_OPEN_KEY, "1");
    writeChoice(RAIL_MINI_KEY, asMini ? "1" : "0");
  }, []);
  const shrinkRail = useCallback(() => {
    focusNext.current = "expand";
    showRail(true);
  }, [showRail]);
  const expandRail = useCallback(() => {
    focusNext.current = "shrink";
    showRail(false);
  }, [showRail]);
  const hideRail = useCallback(() => {
    focusNext.current = "toggle";
    announceLayout("right-panel");
    chooseSide("right", "closed");
    setOpen(false);
    writeChoice(RAIL_OPEN_KEY, "0");
  }, []);
  const openTabFull = useCallback(
    (id: RailTabId) => {
      focusNext.current = "tab";
      selectTab(id);
      showRail(false);
    },
    [selectTab, showRail],
  );
  // ONE predicate: the shell bar is gone exactly when the title bar carries the toggle, so a desktop panel
  // never has two toggles and never none. A phone panel has neither.
  const inHeader = props.toolbarInHeader === true && !phone;
  const railCtxFull = useMemo<TermRailContextValue>(
    () => (inHeader ? { ...railCtx, railToggle: { open, toggle: toggleRail, controlsId: railId } } : railCtx),
    [railCtx, inHeader, open, toggleRail, railId],
  );
  const collapseSheet = useCallback(() => setSheetOpen(false), [setSheetOpen]);
  // CONVNEED: open the Conversation tab (rail or sheet) and ask it to focus the turn that asks, in terminal `id`
  // (a pane's bar names its own). ASKBAR: when that tab has no such turn, what was opened is put back, unless the
  // operator chose another panel meanwhile, and the keyboard goes to the terminal, which has the question.
  const shownNow = useRef({ tab, open, mini, sheetOpen });
  shownNow.current = { tab, open, mini, sheetOpen };
  const jumpToPending = useCallback(
    (id: string = termId) => {
      const was = shownNow.current;
      selectTab("conversation");
      if (phone) setSheetOpen(true);
      else showRail(false);
      requestPendingJump(Date.now(), id, () => {
        if (shownNow.current.tab !== "conversation") return;
        selectTab(was.tab);
        if (phone) return setSheetOpen(was.sheetOpen);
        if (!was.open) {
          hideRail();
          setMini(was.mini);
          writeChoice(RAIL_MINI_KEY, was.mini ? "1" : "0");
        } else if (was.mini) showRail(true);
        focusNext.current = null;
        askFocus(id);
      });
    },
    [termId, phone, selectTab, showRail, hideRail, setSheetOpen],
  );
  jump.current = jumpToPending;
  showTab.current = (id, from) => {
    selectTab(id);
    if (phone) {
      if (!sheetOpen) openPanels(from);
      return;
    }
    if (from !== null && document.activeElement === from) focusNext.current = "tab";
    if (mode !== "open") showRail(false);
    setShows((n) => n + 1);
  };
  // The strip's "Go to the request" is gone once the full rail replaces the strip: focus goes to the
  // opened tab, and the Conversation tab moves it on to the pending row when that row is there.
  const jumpFromStrip = useCallback(() => {
    focusNext.current = "tab";
    jumpToPending();
  }, [jumpToPending]);
  // Back closes the panels first: no history entry, nothing registered while collapsed.
  useTermLayer(phone && sheetOpen, collapseSheet);

  // SCROLLPIN: the page behind a terminal never scrolls while the shell is mounted.
  const shellRef = useRef<HTMLElement | null>(null);
  useTerminalScrollLock(shellRef);
  // A file dropped beside the terminal does not open in its place.
  useDropGuard();

  useEffect(() => {
    const want = focusNext.current;
    focusNext.current = null;
    if (want && shellRef.current) railFocusTarget(shellRef.current, want, railId)?.focus();
  }, [mode, tab, railId, shows]);

  const rootProps = {
    className: "kb-termshell",
    "aria-label": "Terminal workspace",
    "data-testid": "term-shell",
    "data-kb-term-layout": phone ? "phone" : "desktop",
    "data-toolbar": inHeader ? "header" : undefined,
    "data-term": props.termId,
    "data-harness": props.harness,
  } as const;

  const panels = (end?: ReactElement): ReactElement => (
    <Fragment key={termId}>
      <PanelTabs tabs={tabs} active={tab} onSelect={selectTab} idBase={idBase} label="Terminal panels" tight end={end} />
      {current ? (
        <PanelBody idBase={idBase} active={current.id} className="kb-termshell__panel">
          {current.node}
        </PanelBody>
      ) : null}
    </Fragment>
  );

  // ONE tree for both layouts: the pane child keeps its position (bar, body >
  // pane, then the layout's own extra), so crossing the phone breakpoint never
  // remounts the panel (one socket survives a rotation).
  return (
    <TermRailContext.Provider value={railCtxFull}>
      <section ref={shellRef} {...rootProps} data-rail={phone ? undefined : mode}>
        {inHeader ? null : (
          <div className="kb-termshell__bar">
            <div className="kb-termshell__head">{props.header}</div>
            {phone ? null : <PanelsToggle open={open} controls={railId} onToggle={toggleRail} />}
          </div>
        )}
        {/* Phone: the panel's own modal Sheet is portaled to body, above in-flow shell
            content, so the banner rides a fixed strip at --z-modal, offset to sit under the
            measured header (see termShell.css and useNeedsTop). */}
        <div className="kb-termshell__needs" data-testid="term-needs-slot" ref={needsSlotRef}>
          {props.panelsOf === undefined ? <NeedsYouBanner key={termId} onJump={() => jumpToPending()} /> : null}
        </div>
        {/* DISP24: who is doing what to this session. Verified binding only (a cwd guess is not a session), in flow
            above the pane, and no DOM node at all while dispatch is off or there is nothing to show. */}
        {props.panelsOf === undefined && props.sid && props.presumed !== true ? (
          <ControlBanner key={termId} sid={props.sid} phone={phone} />
        ) : null}
        <div className="kb-termshell__body">
          <div className="kb-termshell__pane">{props.children}</div>
          {props.panelsOf !== undefined && !phone && mode !== "closed" ? (
            <h2 className="kb-termshell__of" data-testid="term-panels-of">
              Panels of {props.panelsOf}
            </h2>
          ) : null}
          {phone ? null : mode === "mini" ? (
            // The strip takes the rail's id, so the toggle's aria-controls always names a mounted element.
            <MiniRail
              key={termId}
              id={railId}
              tabs={tabs}
              onOpenTab={openTabFull}
              onExpand={expandRail}
              onHide={hideRail}
              onJump={jumpFromStrip}
            />
          ) : (
            <aside className="kb-panel kb-termshell__rail" id={railId} hidden={!open} aria-label="Terminal panels">
              {open
                ? panels(
                    <button type="button" data-testid="term-rail-shrink" aria-label="Shrink panels" title="Shrink panels" onClick={shrinkRail}>
                      <Icon.Arrow aria-hidden="true" />
                    </button>,
                  )
                : null}
              {open ? <JustAttachedCard /> : null}
            </aside>
          )}
        </div>
        {phone ? (
          <div
            ref={layerRef}
            className="kb-panel kb-termshell__sheet"
            data-testid="term-sheet"
            data-open={sheetOpen ? "1" : "0"}
            onKeyDown={(e) => {
              // Esc only when focus is inside this layer: never the terminal's own.
              if (e.key === "Escape" && sheetOpen && layerRef.current?.contains(document.activeElement)) {
                // The platform's close request for the same key would close the view under the panels too.
                e.preventDefault();
                setSheetOpen(false);
              }
            }}
          >
            {/* The name shows only where the strip has no room for it (sheetTouch.css). */}
            <Handle open={sheetOpen} name={current?.label} controls={`${idBase}-sheet`} onToggle={() => setSheetOpen(!sheetOpen)} />
            {sheetOpen ? (
              <div className="kb-termshell__sheet-body" id={`${idBase}-sheet`}>
                {panels()}
              </div>
            ) : null}
          </div>
        ) : null}
        {props.keyRow}
      </section>
    </TermRailContext.Provider>
  );
}
