// HUBSWITCH — the frame around one terminal's page: on desktop a switcher
// column beside the shell, either the open list or a mini rail of tiles
// (never hidden: the terminals stay in sight and one click away); on a phone
// no column (the phone switcher lives in the panel's own chrome). Switching
// terminals keeps the column mounted, and so its scroll position.
//
// With two terminals side by side, `termId` is the active one and a row or mark
// opens its terminal in that one's place (`split/splitPage.ts`). The links keep
// the terminal's own address (a new tab opens it alone), so the click is taken
// here, for the list and the rail alike, before the link follows it.
//
// Two things decide the column: what the operator chose (stored) and the room
// the terminal has (`paneRoom.ts`, never stored). A list that gives way to a
// narrow window is the mini rail until there is room again.

import { useCallback, useId, useRef, useState, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useFreshPlaces } from "../groups/heldPlaces";
import { HubRail } from "./HubRail";
import { HubSwitcher } from "./HubSwitcher";
import { announceLayout } from "../layoutSignal";
import { readList, writeChoice } from "../sideChoice";
import { chooseSide, useSideRoom } from "../usePaneRoom";
import { openTerminal, splitPage } from "../split/splitPage";
import { opensHere } from "./railModel";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { switchNavOptions } from "./termHub";
import { useSwitchKeys } from "./useSwitchKeys";
import { useSwitchRows } from "./useSwitchRows";
import "../../styles/hubSwitcher.css";

/** Mounts the `terminals` key scope; a component so a phone frame can leave it out. */
function SwitchKeys({ termId }: { termId: string | null }): null {
  // Lives in the frame, not the column: collapsing the column must not turn the keys off.
  useSwitchKeys(useSwitchRows(), termId);
  return null;
}

/**
 * The wrapper and the children's position are the same on a phone and on
 * desktop, so rotating across the breakpoint never remounts the shell (and
 * its terminal socket); only the aside and the key scope come and go. `panes` is
 * how many terminals stand side by side in `children`: each needs its own room.
 */
export function HubFrame({ termId, panes = 1, children }: { termId: string | null; panes?: number; children: ReactNode }): ReactElement {
  // Another terminal is opened: the lists beside it are looked at anew, and rows that changed group go there.
  useFreshPlaces(termId);
  const phone = usePhonePanel();
  const [chosen, setChosen] = useState<boolean>(readList);
  const panelId = useId();
  const sideRef = useRef<HTMLElement | null>(null);
  const toggleRef = useRef<HTMLButtonElement | null>(null);
  const mode = useSideRoom("left", chosen ? "open" : "mini", {
    phone,
    panes,
    termId,
    element: () => sideRef.current,
    // The content is about to be replaced: a focus inside it goes to the handle, which stays.
    onOwnChange: () => {
      if (sideRef.current?.contains(document.activeElement)) toggleRef.current?.focus();
    },
  });
  const open = mode === "open";
  const rail = !open && !phone;
  // It turns round what is shown, which in a narrow window may not be what is stored.
  const choose = (list: boolean): void => {
    announceLayout("left-column");
    chooseSide("left", list ? "open" : "mini");
    setChosen(list);
    writeChoice(SWITCH_OPEN_KEY, list ? "1" : "0");
  };
  // The rail's Ended button: the list opens, and once it does it starts at its ended terminals. The list takes
  // the wish back as it mounts, so one that opens again later (by the handle, or with room) starts as ever.
  const [atEnded, setAtEnded] = useState(false);
  const showEnded = (): void => {
    setAtEnded(true);
    choose(true);
  };
  const endedShown = useCallback(() => setAtEnded(false), []);
  const handle = open ? "Collapse terminals" : "Expand terminals";
  const navigate = useNavigate();
  const location = useLocation();
  const openInPane = (e: MouseEvent<HTMLElement>): void => {
    if (splitPage() === null || !opensHere(e) || e.altKey) return;
    const id = (e.target as Element).closest<HTMLElement>("a[data-term]")?.dataset.term;
    if (id === undefined) return;
    e.preventDefault();
    openTerminal(navigate, id, switchNavOptions(location.state));
  };
  return (
    <div
      className="kb-hubframe"
      data-phone={phone ? "1" : "0"}
      data-open={open ? "1" : "0"}
      data-rail={rail ? "1" : undefined}
      data-testid={phone ? undefined : "hub-frame"}
    >
      {phone ? null : (
        <aside ref={sideRef} className="kb-hubframe__side" onClickCapture={openInPane}>
          <button
            ref={toggleRef}
            type="button"
            className="kb-hubframe__toggle"
            data-testid="hub-switch-toggle"
            aria-expanded={open}
            aria-controls={panelId}
            aria-label={handle}
            title={handle}
            onClick={() => choose(!open)}
          >
            <Icon.PanelLeft aria-hidden="true" />
          </button>
          {rail ? <HubRail currentId={termId} onShowEnded={showEnded} /> : null}
          <div id={panelId} className="kb-hubframe__panel" hidden={!open}>
            {open ? <HubSwitcher currentId={termId} atEnded={atEnded} onEndedShown={endedShown} /> : null}
          </div>
        </aside>
      )}
      <div className="kb-hubframe__main">{children}</div>
      {phone ? null : <SwitchKeys termId={termId} />}
    </div>
  );
}
