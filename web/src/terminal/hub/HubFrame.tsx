// HUBSWITCH — the frame around one terminal's page: on desktop a collapsible
// switcher column beside the shell; on a phone no column (the phone switcher
// lives in the panel's own chrome). HubFrame sits OUTSIDE
// `<TermShell key={termId}>`, so switching terminals keeps the column mounted
// (and its scroll position) while the shell remounts.

import { useCallback, useId, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { StateMark, STATE_MARK_LABELS } from "@kb/ui/StateMark";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { HubSwitcher } from "./HubSwitcher";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { useSwitchKeys } from "./useSwitchKeys";
import { useSwitchRows } from "./useSwitchRows";
import "../../styles/hubSwitcher.css";

/**
 * Three states. A stored choice ("1" open list, "0" closed handle) always wins. With no stored choice a wide
 * window (1600 and up) shows a narrow rail of state marks instead of the full column; a narrower one stays a
 * closed icon handle. The rail never writes storage: only a click on it does (and stores "1").
 */
export const SWITCH_AUTO_OPEN_MIN_WIDTH = 1600;

type SwitchMode = "open" | "closed" | "rail";

function readMode(): SwitchMode {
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

/**
 * The wrapper and the children's position are the same on a phone and on
 * desktop, so rotating across the breakpoint never remounts the shell (and
 * its terminal socket); only the aside and the key scope come and go.
 */
export function HubFrame({ termId, children }: { termId: string | null; children: ReactNode }): ReactElement {
  const phone = usePhonePanel();
  const [mode, setMode] = useState<SwitchMode>(readMode);
  const panelId = useId();
  const open = mode === "open";
  const rail = mode === "rail";
  const toggle = useCallback(() => {
    setMode((m) => {
      const next = m === "open" ? "closed" : "open";
      writeOpen(next === "open");
      return next;
    });
  }, []);
  return (
    <div
      className="kb-hubframe"
      data-phone={phone ? "1" : "0"}
      data-open={open ? "1" : "0"}
      data-rail={rail ? "1" : undefined}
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
          {rail ? <HubRail currentId={termId} onOpen={toggle} /> : null}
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

/**
 * The 44 px rail: one state mark per terminal (needs-you first, as the list orders them), the name in a tooltip,
 * and a needs-you count on the handle's column. A click anywhere on it opens the full list and stores that choice.
 */
function HubRail({ currentId, onOpen }: { currentId: string | null; onOpen: () => void }): ReactElement {
  const rows = useSwitchRows();
  const needs = rows.filter((r) => r.tier === "needs").length;
  return (
    <div className="kb-hubrail" data-testid="hub-rail" role="group" aria-label="Terminals">
      {needs > 0 ? (
        <span className="kb-hubrail__needs" data-testid="hub-rail-needs" title={`${needs} need you`}>
          {needs}
          <span className="kb-hubrail__sr"> need you</span>
        </span>
      ) : null}
      {rows.map((r) => (
        <button
          key={r.term.id}
          type="button"
          className="kb-hubrail__mark"
          data-testid="hub-rail-mark"
          data-term={r.term.id}
          data-tier={r.tier}
          aria-current={r.term.id === currentId ? "page" : undefined}
          aria-label={`${r.title}, ${STATE_MARK_LABELS[r.tier]}`}
          title={r.title}
          onClick={onOpen}
        >
          <StateMark state={r.tier} />
        </button>
      ))}
    </div>
  );
}
