// BSHELL — the one host layout for a terminal at /term/:id.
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
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
} from "react";
import { Icon } from "@kb/ui/icons";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { usePhonePanel } from "../hooks/useIsMobile";
import { isRailTabId, railTabs, type RailTab, type RailTabId } from "./rail/registry";
import { TermRailContext, type TermRailContextValue } from "./rail/context";
import { MiniRail } from "./rail/mini/MiniRail";
import { ControlBanner } from "../components/dispatch/ControlBanner";
import { NeedsYouBanner } from "./needs/NeedsYouBanner";
import { requestPendingJump } from "./needs/pendingJump";
import { useNeedsTop } from "./needs/useNeedsTop";
import { useKeyboardInset } from "./phone/useKeyboardOpen";
import "./rail/registerTabs";
import { announceLayout } from "./layoutSignal";
import { useTerminalScrollLock } from "./useScrollPin";
import "./termShell.css";
import "./scrollpin.css";
import "./phone/sheetTouch.css";

export interface TermShellProps {
  termId: string;
  harness: string;
  sid?: string;
  /** BINDFIX: `sid` is the server's cwd guess, not a verified binding. */
  presumed?: boolean;
  /** BINDFIX: the terminal's own cwd (the rail's project source when nothing is verified). */
  cwd?: string;
  header?: ReactNode;
  /**
   * DK-TERM-A: the desktop title bar hosts the rail toggle (through `TermRailContext.railToggle`) and the
   * shell draws no bar of its own. Ignored on a phone panel, which never had a toggle. Default false: the
   * shell renders exactly the bar it always did (tablet and narrow desktops).
   */
  toolbarInHeader?: boolean;
  /** The pane. */
  children: ReactNode;
  /** BPHONE's key row: always a sibling of the pane (never inside the fixed grip layer). */
  keyRow?: ReactNode;
}

export const RAIL_TAB_KEY = "kb-term-rail-tab";
export const RAIL_OPEN_KEY = "kb-term-rail-open";
/** `"1"`: the rail's visible mode is the mini strip (it applies whenever the rail is not closed). */
export const RAIL_MINI_KEY = "kb-term-rail-mini";

export type RailMode = "open" | "mini" | "closed";

function readTab(): RailTabId {
  try {
    const v = window.localStorage.getItem(RAIL_TAB_KEY);
    return isRailTabId(v) ? v : "conversation";
  } catch {
    return "conversation";
  }
}

function readOpen(): boolean {
  try {
    return window.localStorage.getItem(RAIL_OPEN_KEY) !== "0";
  } catch {
    return true;
  }
}

function readMini(): boolean {
  try {
    return window.localStorage.getItem(RAIL_MINI_KEY) === "1";
  } catch {
    return false;
  }
}

function write(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // storage unavailable: the state just does not persist
  }
}

function BadgeSpan({ n, inline = false }: { n: number | undefined; inline?: boolean }): ReactElement | null {
  return n !== undefined && n > 0 ? (
    <span className={inline ? "kb-termshell__badge kb-termshell__badge--inline" : "kb-termshell__badge"} aria-label={`${n} pending`}>
      {n}
    </span>
  ) : null;
}

/** VIS2: one glyph per rail tab (the whole map lives here; unknown ids never occur, RailTabId is closed). */
const TAB_ICON: Record<RailTabId, (p: { "aria-hidden": true }) => ReactElement> = {
  now: (p) => <Icon.Clock {...p} />,
  conversation: (p) => <Icon.Comment {...p} />,
  changes: (p) => <Icon.Branch {...p} />,
  files: (p) => <Icon.Folder {...p} />,
  knowledge: (p) => <Icon.Facts {...p} />,
  board: (p) => <Icon.Slate {...p} />,
  commands: (p) => <Icon.Commands {...p} />,
};

/** A tab's glyph as an element: the mini strip draws the same one (stable identity, it is passed as a prop). */
const tabIcon = (id: RailTabId): ReactElement => TAB_ICON[id]({ "aria-hidden": true });

/** Where focus lands after a rail control replaced itself (the control it was on is gone). */
type RailFocus = "expand" | "shrink" | "tab" | "toggle";

function railFocusTarget(root: HTMLElement, want: RailFocus, railId: string): HTMLElement | null {
  if (want === "toggle") {
    // The shell's own toggle or the title bar's: whichever names the rail.
    for (const b of root.querySelectorAll<HTMLElement>("button[aria-expanded]")) {
      if (b.getAttribute("aria-controls") === railId) return b;
    }
    return null;
  }
  if (want === "tab") {
    const rail = root.querySelector<HTMLElement>(".kb-termshell__rail");
    // A tab body that already took focus for itself (the pending request's row) keeps it.
    if (!rail || rail.contains(document.activeElement)) return null;
    return rail.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
  }
  return root.querySelector<HTMLElement>(want === "expand" ? ".kb-minirail__expand" : ".kb-termshell__shrink");
}

/**
 * Icon for every tab; only the selected one also shows its label, so all seven
 * fit the 280-340 px rail with no sideways scroll. The others keep their name
 * through aria-label/title on the button. An unselected tab's badge sits on the
 * tab's corner, clear of the icon; the selected tab's badge sits in flow after its label.
 */
function tabLabel(t: RailTab, selected: boolean, n: number | undefined): ReactNode {
  return (
    <>
      <span className="kb-termshell__tab-icon">
        {tabIcon(t.id)}
        {selected ? null : <BadgeSpan n={n} />}
      </span>
      {selected ? <span className="kb-termshell__tab-label">{t.label}</span> : null}
      {selected ? <BadgeSpan n={n} inline /> : null}
    </>
  );
}

const NO_BADGE = (): number | undefined => undefined;

/** One tab button. Its own component so the tab's badge hook runs in a stable order, and the name and the badge share one count. */
function TabButton({
  t,
  on,
  idBase,
  register,
  onSelect,
}: {
  t: RailTab;
  on: boolean;
  idBase: string;
  register: (el: HTMLButtonElement | null) => void;
  onSelect: (id: RailTabId) => void;
}): ReactElement {
  const live = (t.useBadge ?? NO_BADGE)();
  const n = t.useBadge ? live : t.badge;
  const pending = n !== undefined && n > 0;
  return (
    <button
      type="button"
      role="tab"
      id={`${idBase}-tab-${t.id}`}
      aria-selected={on}
      aria-controls={`${idBase}-panel`}
      tabIndex={on ? 0 : -1}
      className="kb-termshell__tab"
      aria-label={pending ? `${t.label}, ${n} pending` : on ? undefined : t.label}
      title={t.label}
      data-testid={`term-tab-${t.id}`}
      ref={register}
      onClick={() => onSelect(t.id)}
    >
      {tabLabel(t, on, n)}
    </button>
  );
}

/**
 * Tabs + the active panel; shared by the desktop rail and the phone layer. `onShrink` (the desktop rail
 * only) adds the "Shrink panels" control after the tablist, never inside it: it is not a tab.
 */
function TabSet({
  tabs,
  active,
  onSelect,
  idBase,
  onShrink,
}: {
  tabs: RailTab[];
  active: RailTabId;
  onSelect: (id: RailTabId) => void;
  idBase: string;
  onShrink?: () => void;
}): ReactElement {
  const refs = useRef<Map<RailTabId, HTMLButtonElement>>(new Map());
  const current = tabs.find((t) => t.id === active) ?? tabs[0];
  const onKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    // Horizontal tabs: Left/Right/Home/End only (Up/Down stay with the scroller),
    // and only from a tab itself, never a modifier combo or a nested control.
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    if ((e.target as Element).getAttribute?.("role") !== "tab") return;
    const i = tabs.findIndex((t) => t.id === current?.id);
    let n = -1;
    if (e.key === "ArrowRight") n = (i + 1) % tabs.length;
    else if (e.key === "ArrowLeft") n = (i - 1 + tabs.length) % tabs.length;
    else if (e.key === "Home") n = 0;
    else if (e.key === "End") n = tabs.length - 1;
    if (n < 0) return;
    e.preventDefault();
    const next = tabs[n];
    if (!next) return;
    onSelect(next.id);
    refs.current.get(next.id)?.focus();
  };
  const tablist = (
    <div className="kb-termshell__tabs" role="tablist" aria-orientation="horizontal" aria-label="Terminal panels" onKeyDown={onKey}>
      {tabs.map((t) => {
        const on = t.id === current?.id;
        return (
          <TabButton
            key={t.id}
            t={t}
            on={on}
            idBase={idBase}
            onSelect={onSelect}
            register={(el) => {
              if (el) refs.current.set(t.id, el);
              else refs.current.delete(t.id);
            }}
          />
        );
      })}
    </div>
  );
  return (
    <>
      {onShrink ? (
        <div className="kb-termshell__strip">
          {tablist}
          <span className="kb-termshell__strip-end">
            <button
              type="button"
              className="kb-termshell__shrink"
              data-testid="term-rail-shrink"
              aria-label="Shrink panels"
              title="Shrink panels"
              onClick={onShrink}
            >
              <Icon.Collapse aria-hidden="true" />
            </button>
          </span>
        </div>
      ) : (
        tablist
      )}
      {current ? (
        <div
          role="tabpanel"
          id={`${idBase}-panel`}
          aria-labelledby={`${idBase}-tab-${current.id}`}
          tabIndex={0}
          className="kb-termshell__panel"
        >
          {current.node}
        </div>
      ) : null}
    </>
  );
}

export function TermShell(props: TermShellProps): ReactElement {
  const phone = usePhonePanel();
  const idBase = useId();
  const [tab, setTab] = useState<RailTabId>(readTab);
  // Two stored facts, three modes: `open` is "the rail is visible", `mini` is which visible mode it has
  // (kept while closed, so reopening returns to the last visible mode).
  const [open, setOpen] = useState<boolean>(readOpen);
  const [mini, setMini] = useState<boolean>(readMini);
  const mode: RailMode = !open ? "closed" : mini ? "mini" : "open";
  const [sheetOpen, setSheetOpen] = useState(false);
  const layerRef = useRef<HTMLDivElement | null>(null);
  const needsSlotRef = useRef<HTMLDivElement | null>(null);
  useNeedsTop(needsSlotRef, phone);
  useKeyboardInset(layerRef, phone);
  const tabs = railTabs();
  const selectTab = useCallback((id: RailTabId) => {
    setTab(id);
    write(RAIL_TAB_KEY, id);
  }, []);
  // PHONEMIN: a successful paste from inside the phone sheet drops it to its grip so the result shows.
  // Desktop provides no callback at all (the field stays undefined).
  const onPasted = useCallback(() => setSheetOpen(false), []);
  const opener = useRef<HTMLElement | null>(null);
  const openPanels = useCallback((from: HTMLElement | null) => {
    opener.current = from;
    setSheetOpen(true);
  }, []);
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
  const railCtx = useMemo<TermRailContextValue>(
    () => ({
      termId: props.termId,
      harness: props.harness,
      sid: props.sid,
      presumed: props.presumed,
      cwd: props.cwd,
      selectTab,
      ...(phone ? { onPasted, openPanels } : {}),
    }),
    [props.termId, props.harness, props.sid, props.presumed, props.cwd, selectTab, phone, onPasted, openPanels],
  );
  const toggleRail = useCallback(() => {
    announceLayout("right-panel");
    setOpen((o) => {
      write(RAIL_OPEN_KEY, o ? "0" : "1");
      return !o;
    });
  }, []);
  const showRail = useCallback((asMini: boolean) => {
    announceLayout("right-panel");
    setOpen(true);
    setMini(asMini);
    write(RAIL_OPEN_KEY, "1");
    write(RAIL_MINI_KEY, asMini ? "1" : "0");
  }, []);
  // A rail control that replaces itself hands focus to its counterpart (see the effect below).
  const focusNext = useRef<RailFocus | null>(null);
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
    setOpen(false);
    write(RAIL_OPEN_KEY, "0");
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
  const railId = `${idBase}-rail`;
  const railCtxFull = useMemo<TermRailContextValue>(
    () => (inHeader ? { ...railCtx, railToggle: { open, toggle: toggleRail, controlsId: railId } } : railCtx),
    [railCtx, inHeader, open, toggleRail, railId],
  );
  const collapseSheet = useCallback(() => setSheetOpen(false), []);
  // CONVNEED: open the Conversation tab (rail or sheet) and ask it to focus the pending row.
  const jumpToPending = useCallback(() => {
    selectTab("conversation");
    if (phone) setSheetOpen(true);
    else showRail(false);
    requestPendingJump();
  }, [phone, selectTab, showRail]);
  // The strip's "Go to the request" is gone once the full rail replaces the strip: focus goes to the
  // opened tab, and the Conversation tab moves it on to the pending row when that row is there.
  const jumpFromStrip = useCallback(() => {
    focusNext.current = "tab";
    jumpToPending();
  }, [jumpToPending]);
  // CloseWatcher / platform close request: no history entry, no listener while collapsed.
  useCloseRequest(phone && sheetOpen, collapseSheet);

  // SCROLLPIN: the page behind a terminal never scrolls while the shell is mounted.
  const shellRef = useRef<HTMLElement | null>(null);
  useTerminalScrollLock(shellRef);

  useEffect(() => {
    const want = focusNext.current;
    focusNext.current = null;
    if (want && shellRef.current) railFocusTarget(shellRef.current, want, railId)?.focus();
  }, [mode, tab, railId]);

  const rootProps = {
    className: "kb-termshell",
    "aria-label": "Terminal workspace",
    "data-testid": "term-shell",
    "data-kb-term-layout": phone ? "phone" : "desktop",
    "data-toolbar": inHeader ? "header" : undefined,
    "data-term": props.termId,
    "data-harness": props.harness,
  } as const;

  // ONE tree for both layouts: the pane child keeps its position (bar, body >
  // pane, then the layout's own extra), so crossing the phone breakpoint never
  // remounts the panel (one socket survives a rotation).
  return (
    <TermRailContext.Provider value={railCtxFull}>
      <section ref={shellRef} {...rootProps} data-rail={phone ? undefined : mode}>
        {inHeader ? null : (
          <div className="kb-termshell__bar">
            <div className="kb-termshell__head">{props.header}</div>
            {phone ? null : (
              <button
                type="button"
                className="kb-termshell__toggle"
                data-testid="term-rail-toggle"
                aria-expanded={open}
                aria-controls={railId}
                onClick={toggleRail}
              >
                {open ? "Hide panels" : "Show panels"}
              </button>
            )}
          </div>
        )}
        {/* Phone: the panel's own modal Sheet is portaled to body, above in-flow shell
            content, so the banner rides a fixed strip at --z-modal, offset to sit under the
            measured header (see termShell.css and useNeedsTop). */}
        <div className="kb-termshell__needs" data-testid="term-needs-slot" ref={needsSlotRef}>
          <NeedsYouBanner onJump={jumpToPending} />
        </div>
        {/* DISP24: who is doing what to this session. Verified binding only (a cwd guess is not a session), in flow
            above the pane, and no DOM node at all while dispatch is off or there is nothing to show. */}
        {props.sid && props.presumed !== true ? <ControlBanner sid={props.sid} phone={phone} /> : null}
        <div className="kb-termshell__body">
          <div className="kb-termshell__pane">{props.children}</div>
          {phone ? null : mode === "mini" ? (
            // The strip takes the rail's id, so the toggle's aria-controls always names a mounted element.
            <MiniRail
              id={railId}
              tabs={tabs}
              tabIcon={tabIcon}
              onOpenTab={openTabFull}
              onExpand={expandRail}
              onHide={hideRail}
              onJump={jumpFromStrip}
            />
          ) : (
            <aside className="kb-termshell__rail" id={railId} hidden={!open} aria-label="Terminal panels">
              {open ? <TabSet tabs={tabs} active={tab} onSelect={selectTab} idBase={idBase} onShrink={shrinkRail} /> : null}
            </aside>
          )}
        </div>
        {phone ? (
          <div
            ref={layerRef}
            className="kb-termshell__sheet"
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
            <button
              type="button"
              className="kb-termshell__handle"
              data-testid="term-sheet-handle"
              aria-expanded={sheetOpen}
              aria-controls={`${idBase}-sheet`}
              aria-label={sheetOpen ? "Hide panels" : "Show panels"}
              onClick={() => setSheetOpen((o) => !o)}
            >
              <span className="kb-termshell__grip" aria-hidden="true" />
            </button>
            {sheetOpen ? (
              <div className="kb-termshell__sheet-body" id={`${idBase}-sheet`}>
                <TabSet tabs={tabs} active={tab} onSelect={selectTab} idBase={idBase} />
              </div>
            ) : null}
          </div>
        ) : null}
        {props.keyRow}
      </section>
    </TermRailContext.Provider>
  );
}
