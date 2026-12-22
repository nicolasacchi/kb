// HUBSWITCH — the frame around one terminal's page: on desktop a switcher
// column beside the shell, either the open list or a mini rail of state marks
// (never hidden: the terminals stay in sight and one click away); on a phone
// no column (the phone switcher lives in the panel's own chrome). HubFrame
// sits OUTSIDE `<TermShell key={termId}>`, so switching terminals keeps the
// column mounted (and its scroll position) while the shell remounts.

import { useCallback, useId, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { HubRail } from "./HubRail";
import { HubSwitcher } from "./HubSwitcher";
import { announceLayout } from "../layoutSignal";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { useSwitchKeys } from "./useSwitchKeys";
import { useSwitchRows } from "./useSwitchRows";
import "../../styles/hubSwitcher.css";

/** Two modes. A stored "1" is the open list; "0", nothing stored or no storage is the mini rail, at every width. */
function readOpen(): boolean {
  try {
    return window.localStorage.getItem(SWITCH_OPEN_KEY) === "1";
  } catch {
    return false;
  }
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
  const [open, setOpen] = useState<boolean>(readOpen);
  const panelId = useId();
  const rail = !open && !phone;
  const toggle = useCallback(() => {
    announceLayout("left-column");
    setOpen((o) => {
      writeOpen(!o);
      return !o;
    });
  }, []);
  const handle = open ? "Collapse terminals" : "Expand terminals";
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
            aria-label={handle}
            title={handle}
            onClick={toggle}
          >
            <Icon.PanelLeft aria-hidden="true" />
          </button>
          {rail ? <HubRail currentId={termId} /> : null}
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
