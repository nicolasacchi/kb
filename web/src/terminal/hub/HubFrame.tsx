// HUBSWITCH — the frame around one terminal's page: on desktop a collapsible
// switcher column beside the shell; on a phone no column (the phone switcher
// lives in the panel's own chrome). HubFrame sits OUTSIDE
// `<TermShell key={termId}>`, so switching terminals keeps the column mounted
// (and its scroll position) while the shell remounts.

import { useCallback, useId, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { HubSwitcher } from "./HubSwitcher";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { useSwitchKeys } from "./useSwitchKeys";
import { useSwitchRows } from "./useSwitchRows";
import "../../styles/hubSwitcher.css";

/**
 * Below this width the column is CLOSED (an icon handle only); from it, with no stored choice, the column
 * is a slim rail of state marks that opens to the full list on a click. A stored choice ("1" open, "0"
 * closed) always wins at every width.
 */
export const SWITCH_AUTO_OPEN_MIN_WIDTH = 1600;

/** Marks the rail draws before it says "+N" (a tall list of terminals never grows the rail). */
const RAIL_MAX_MARKS = 14;

type Mode = "open" | "rail" | "closed";

function readMode(): Mode {
  try {
    const v = window.localStorage.getItem(SWITCH_OPEN_KEY);
    if (v === "1") return "open";
    if (v === "0") return "closed";
  } catch {
    // fall through to the width default
  }
  return window.innerWidth >= SWITCH_AUTO_OPEN_MIN_WIDTH ? "rail" : "closed";
}

function writeOpen(open: boolean): void {
  try {
    window.localStorage.setItem(SWITCH_OPEN_KEY, open ? "1" : "0");
  } catch {
    // storage unavailable: the choice just does not persist
  }
}

/** Mounts the `terminals` key scope; a component so a phone frame can leave it out. */
function SwitchKeys({ termId }: { termId: string | null }): null {
  // Lives in the frame, not the column: collapsing the column must not turn the keys off.
  useSwitchKeys(useSwitchRows(), termId);
  return null;
}

/** The 44 px rail: one StateMark per terminal (its name in the tooltip) and a needs-you badge. */
function SwitchRail({ onOpen, panelId }: { onOpen: () => void; panelId: string }): ReactElement {
  const rows = useSwitchRows();
  const needs = rows.filter((r) => r.tier === "needs").length;
  const shown = rows.slice(0, RAIL_MAX_MARKS);
  return (
    <button
      type="button"
      className="kb-hubframe__rail"
      data-testid="hub-switch-rail"
      aria-controls={panelId}
      aria-expanded={false}
      aria-label={needs > 0 ? `Show terminals, ${needs} need you` : "Show terminals"}
      onClick={onOpen}
    >
      {needs > 0 ? (
        <span className="kb-hubframe__badge" data-testid="hub-switch-rail-needs" aria-hidden="true">
          {needs}
        </span>
      ) : null}
      {shown.map((r) => (
        <span key={r.term.id} className="kb-hubframe__railmark" data-term={r.term.id} data-tier={r.tier} title={r.title}>
          <StateMark state={r.tier} />
        </span>
      ))}
      {rows.length > shown.length ? <span className="kb-hubframe__railmore">+{rows.length - shown.length}</span> : null}
    </button>
  );
}

/**
 * The wrapper and the children's position are the same on a phone and on
 * desktop, so rotating across the breakpoint never remounts the shell (and
 * its terminal socket); only the aside and the key scope come and go.
 */
export function HubFrame({ termId, children }: { termId: string | null; children: ReactNode }): ReactElement {
  const phone = usePhonePanel();
  const [mode, setMode] = useState<Mode>(readMode);
  const open = mode === "open";
  const panelId = useId();
  const toggle = useCallback(() => {
    setMode((m) => {
      writeOpen(m !== "open");
      return m === "open" ? "closed" : "open";
    });
  }, []);
  return (
    <div
      className="kb-hubframe"
      data-phone={phone ? "1" : "0"}
      data-open={open ? "1" : "0"}
      data-mode={mode}
      data-testid={phone ? undefined : "hub-frame"}
    >
      {phone ? null : (
        <aside className="kb-hubframe__side">
          <button
            type="button"
            className="kb-hubframe__toggle"
            data-testid="hub-switch-toggle"
            aria-expanded={open}
            aria-controls={panelId}
            aria-label={open ? "Hide terminals" : "Terminals"}
            title={open ? "Hide terminals" : "Terminals"}
            onClick={toggle}
          >
            <Icon.TerminalHub aria-hidden="true" />
          </button>
          {mode === "rail" ? <SwitchRail onOpen={toggle} panelId={panelId} /> : null}
          <div id={panelId} className="kb-hubframe__panel" hidden={!open}>
            {open ? <HubSwitcher currentId={termId} /> : null}
          </div>
        </aside>
      )}
      <div className="kb-hubframe__main">{children}</div>
      {phone ? null : <SwitchKeys termId={termId} />}
    </div>
  );
}
