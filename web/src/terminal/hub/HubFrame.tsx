// HUBSWITCH — the frame around one terminal's page: on desktop the column of
// terminals (`HubSwitcher.tsx`) beside the shell, as wide as the operator made
// it (never hidden: the terminals stay in sight and one click away); on a phone
// no column (the phone switcher lives in the panel's own chrome). Switching
// terminals keeps the column mounted, and so its scroll position.
//
// Its width has three sizes, small, medium and large, and everything between
// them: the handle, a key, a double click on the edge go from one size to the
// next, and the edge can be dragged (`ColumnEdge.tsx`). `columnLevels.ts` says
// what a row shows at which width; `data-level` on the frame carries that to the
// style sheet. It is one column at every width, so nothing in it is made anew.
//
// With two terminals side by side, `termId` is the active one and a row
// opens its terminal in that one's place (`split/splitPage.ts`). The links keep
// the terminal's own address (a new tab opens it alone), so the click is taken
// here before the link follows it.
//
// Two things decide the width: what the operator chose (stored) and the room
// the terminal has (`paneRoom.ts`, never stored). A column that gives way to a
// narrow window is medium or small until there is room again.

import { useCallback, useEffect, useId, useMemo, useRef, useState, type CSSProperties, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useFreshPlaces } from "../groups/heldPlaces";
import { inDialog } from "../barFocus";
import { announceLayout, type LayoutCause } from "../layoutSignal";
import { pageFullscreen } from "../pageFullscreen";
import { readColumn, writeColumn } from "../sideChoice";
import { openElsewhere } from "../switcher/elsewhereSignal";
import { isSizeKey, sizeKeyText, useJumpChord } from "../switcher/jumpChord";
import { chooseSide, useColumnRoom } from "../usePaneRoom";
import { ColumnEdge, keepColumnFocus } from "./ColumnEdge";
import { COL_LARGE, FULL_LEVEL, levelAt, maxColumn, nextRest, sizeName } from "./columnLevels";
import { publishColumnSize, sizeLabel } from "./columnSize";
import { HubSwitcher } from "./HubSwitcher";
import { openTerminal, splitPage } from "../split/splitPage";
import { opensHere } from "./railModel";
import { elsewhereNeeds, outsideRows, scopeRows } from "./scope";
import { scopeKey, useScope } from "./scopeHere";
import { switchNavOptions } from "./termHub";
import { useSwitchKeys } from "./useSwitchKeys";
import { useSwitchRows } from "./useSwitchRows";
import "../../styles/hubSwitcher.css";

/** Mounts the `terminals` key scope; a component so a phone frame can leave it out. */
function SwitchKeys({ termId }: { termId: string | null }): null {
  // Lives in the frame, not the column: collapsing the column must not turn the keys off.
  const rows = useSwitchRows();
  const scope = useScope();
  const { snoozed } = useLiveSessions();
  const inside = useMemo(() => scopeRows(rows, scope), [rows, scope]);
  useSwitchKeys(inside, termId, () => {
    if (elsewhereNeeds(outsideRows(rows, inside), snoozed, splitPage()?.ids ?? [termId]).length === 0) return false;
    openElsewhere();
    return true;
  });
  return null;
}

/**
 * The wrapper and the children's position are the same on a phone and on
 * desktop, so rotating across the breakpoint never remounts the shell (and
 * its terminal socket); only the aside and the key scope come and go. `panes` is
 * how many terminals stand side by side in `children`: each needs its own room.
 */
export function HubFrame({ termId, panes = 1, children }: { termId: string | null; panes?: number; children: ReactNode }): ReactElement {
  // Another terminal is opened, or another scope: the lists beside it are looked at anew, and rows that changed group go there.
  const scope = scopeKey(useScope());
  useFreshPlaces(`${termId ?? ""} ${scope}`);
  const phone = usePhonePanel();
  // The chosen width and the step it shows: at one width it can be the one above, after a drag (`levelAt`).
  const [chosen, setChosen] = useState(() => {
    const px = readColumn();
    return { px, level: levelAt(px) };
  });
  const panelId = useId();
  const frameRef = useRef<HTMLDivElement | null>(null);
  const sideRef = useRef<HTMLElement | null>(null);
  const px = useColumnRoom(chosen.px, {
    phone,
    panes,
    termId,
    element: () => sideRef.current,
    onOwnChange: (shrunk) => {
      if (shrunk) keepColumnFocus(frameRef.current);
    },
  });
  const level = px === chosen.px ? chosen.level : levelAt(px);

  const take = (to: { px: number; level: number }, cause: LayoutCause): void => {
    // The edge has moved the box already; every other control moves it with the next commit.
    if (cause === "left-column") announceLayout(cause);
    if (to.level < FULL_LEVEL) keepColumnFocus(frameRef.current);
    chooseSide("left", to.px);
    setChosen(to);
    writeColumn(to.px);
    if (cause === "left-edge") announceLayout(cause);
  };
  const latest = useRef({ px, take });
  latest.current = { px, take };
  const goTo = useCallback((to: number): void => {
    // The edge may stand there already (Home, then this control before the run of keys was told): the box does not
    // move again, and a terminal that waited for it to move would keep its old size.
    const there = frameRef.current?.style.getPropertyValue("--hub-col-w") === `${to}px`;
    latest.current.take({ px: to, level: levelAt(to) }, there ? "left-edge" : "left-column");
  }, []);
  // From what is shown, which in a narrow window may not be what is stored.
  const cycle = useCallback((): void => goTo(nextRest(latest.current.px, maxColumn(window.innerWidth))), [goTo]);
  const edgeAt = useCallback((to: number, step: number): void => latest.current.take({ px: to, level: step }, "left-edge"), []);
  /** The list with everything: what the button of the ended ones needs to show them. */
  const grow = useCallback((): void => goTo(COL_LARGE), [goTo]);

  const nextName = sizeName(nextRest(px, maxColumn(window.innerWidth)));
  const label = sizeLabel(nextName);
  const keys = sizeKeyText(useJumpChord());
  useEffect(() => {
    if (phone) return;
    publishColumnSize({ next: nextName, go: cycle });
    return () => publishColumnSize(null);
  }, [phone, nextName, cycle]);
  useEffect(() => {
    if (phone) return;
    // On `window`, before the terminal has it, like the other Alt keys of the page.
    const onKey = (e: KeyboardEvent): void => {
      if (!isSizeKey(e) || inDialog(e.target) || e.defaultPrevented) return;
      // Where the column is not on screen the key is nobody's: the program does not get it either.
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat || pageFullscreen().on || document.querySelector('[data-kb-cover], [data-kb-reader="full"]') !== null) return;
      cycle();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [phone, cycle]);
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
      ref={frameRef}
      className="kb-hubframe"
      data-phone={phone ? "1" : "0"}
      data-level={phone ? undefined : level}
      style={phone ? undefined : ({ "--hub-col-w": `${px}px` } as CSSProperties)}
      data-testid={phone ? undefined : "hub-frame"}
    >
      {phone ? null : (
        <aside ref={sideRef} id={panelId} className="kb-hubframe__side" onClickCapture={openInPane}>
          <HubSwitcher
            currentId={termId}
            full={level === FULL_LEVEL}
            onGrow={grow}
            handle={
              <button
                type="button"
                className="kb-hubframe__toggle"
                data-testid="hub-switch-toggle"
                aria-controls={panelId}
                aria-label={label}
                aria-keyshortcuts={keys ?? undefined}
                title={keys === null ? label : `${label} (${keys})`}
                onClick={cycle}
              >
                <Icon.PanelLeft aria-hidden="true" />
              </button>
            }
          />
        </aside>
      )}
      {phone ? null : <ColumnEdge frameRef={frameRef} px={px} controls={panelId} onWidth={edgeAt} onNext={cycle} />}
      <div className="kb-hubframe__main">{children}</div>
      {phone ? null : <SwitchKeys termId={termId} />}
    </div>
  );
}
