// The panes of the terminal page: one terminal, or two side by side with a divider. One of the two is the
// ACTIVE pane, the one that has or last had the focus; what the page shows once (the right panel, the tab's
// title, the shortcuts) follows it. In a window too narrow for two the active one is shown alone, under a
// switch that changes the side.
//
// A pane that stays is never mounted again and never moved in the document, whatever happens beside it: its
// element is keyed by the terminal's id, and its place is a grid column (`mountOrder`). With two terminals
// everything about one of them stands in its own pane, the needs-you banner included, so nothing on the page
// moves when the other one becomes active.
//
// In full screen (`pageFullscreen.ts`) the active pane's frame is the box over the window, from the render that
// makes it active or mounts it: what it holds may change as it likes. The page behind it, the other pane
// included, is inert meanwhile.

import { useCallback, useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { Notice } from "@kb/ui/Notice";
import { StateMark } from "@kb/ui/StateMark";
import { ControlBanner } from "../../components/dispatch/ControlBanner";
import { focusFirstControl, isLeaveKey } from "../barFocus";
import { coverPage } from "../coverPage";
import { focusOnOpen, focusPlace, moveKeyboard, muteKey, type FocusPlace } from "../focusIntent";
import { RUN_LABEL } from "../hub/runState";
import { announceLayout } from "../layoutSignal";
import { NeedsYouBanner } from "../needs/NeedsYouBanner";
import { FramedContext, usePageFullscreen } from "../pageFullscreen";
import { TermRailContext, useTermRail, type TermRailContextValue } from "../rail/context";
import { useTermTitle } from "../useTermTitle";
import { PaneContext, paneRole } from "./paneContext";
import { SplitDivider, writeColumns } from "./SplitDivider";
import { EQUAL_SHARE, PROBLEM_TEXT, mountOrder, type PaneIds, type SplitProblem } from "./splitModel";
import { readShare, writeShare } from "./splitPrefs";
import "./split.css";

/** What the shell's context says of one terminal. */
export type PaneFacts = Pick<TermRailContextValue, "harness" | "sid" | "presumed" | "cwd" | "project">;

const SIDE = ["Left", "Right"] as const;

/** The harness stands in for a terminal with no row yet. */
function usePaneName(termId: string, harness: string): string {
  return useTermTitle(termId)?.title ?? harness;
}

function PaneFrame({
  termId,
  side,
  active,
  facts,
  phone,
  onActivate,
  children,
}: {
  termId: string;
  /** Null: the only pane on the page. */
  side: 0 | 1 | null;
  active: boolean;
  facts: PaneFacts;
  phone: boolean;
  onActivate: (id: string) => void;
  children: ReactNode;
}): ReactElement {
  const shell = useTermRail();
  const name = usePaneName(termId, facts.harness);
  const { harness, sid, presumed, cwd, project } = facts;
  const two = side !== null;
  const activate = (): void => {
    if (!active) onActivate(termId);
  };
  const activateRef = useRef(activate);
  activateRef.current = activate;
  // The shell's context speaks of the active terminal; in here it speaks of this one. The right panel is the active
  // terminal's, so a pane that shows a tab becomes that one first.
  const rail = useMemo<TermRailContextValue>(() => {
    const { openTab: show } = shell;
    const openTab: TermRailContextValue["openTab"] =
      show &&
      ((id, opener) => {
        activateRef.current();
        show(id, opener);
      });
    return {
      ...shell,
      termId,
      harness,
      sid,
      presumed,
      cwd,
      project,
      openTab,
    };
  }, [shell, termId, harness, sid, presumed, cwd, project]);
  // The press that chose this pane, until its click: the browser takes the focus away in between when the
  // press is on text or on a gap.
  const chosen = useRef<FocusPlace | null>(null);
  const frame = useRef<HTMLDivElement>(null);
  // The phone's sheet is the maximum there is: nothing covers it.
  const covers = usePageFullscreen().on && active && !phone;
  useLayoutEffect(() => {
    if (covers && frame.current) return coverPage(frame.current);
  }, [covers]);
  return (
    <PaneContext.Provider value={paneRole(active, !two)}>
      <TermRailContext.Provider value={rail}>
        <div
          ref={frame}
          className="kb-split__pane"
          data-kb-cover={covers ? "" : undefined}
          data-kb-pane={termId}
          data-active={active ? "" : undefined}
          onFocusCapture={activate}
          onPointerDownCapture={() => {
            chosen.current = active ? null : focusPlace();
            activate();
          }}
          onClick={() => {
            const was = chosen.current;
            chosen.current = null;
            if (was !== null && document.activeElement === document.body) moveKeyboard(termId, was);
          }}
          onKeyDown={(e) => {
            // The frame has the keyboard in place of a terminal that cannot take it (`focusIntent.ts`): text
            // meant for that is not one of the page's one-key shortcuts.
            if (e.target !== e.currentTarget) return;
            if (!isLeaveKey(e)) return muteKey(e);
            e.preventDefault();
            focusFirstControl(e.currentTarget.querySelector(".kb-term__bar, .kb-convview__bar"));
          }}
          {...(two
            ? {
                id: `kb-pane-${termId}`,
                "data-side": side === 0 ? "left" : "right",
                "data-testid": "split-pane",
                role: "group",
                "aria-label": `${SIDE[side]} terminal: ${name}`,
                "aria-current": active ? ("true" as const) : undefined,
                "aria-keyshortcuts": "Shift+F6",
              }
            : phone
              ? {}
              : { role: "group", "aria-label": `Terminal: ${name}` })}
        >
          {two ? (
            <div className="kb-split__needs" data-testid="split-needs-slot">
              <NeedsYouBanner
                onTerminal={activate}
                onJump={() => {
                  activate();
                  shell.jumpToPending?.(termId);
                }}
              />
              {sid && presumed !== true ? <ControlBanner sid={sid} /> : null}
            </div>
          ) : null}
          <FramedContext.Provider value={true}>{children}</FramedContext.Provider>
        </div>
      </TermRailContext.Provider>
    </PaneContext.Provider>
  );
}

function SwitchButton({
  termId,
  side,
  harness,
  on,
  onActivate,
}: {
  termId: string;
  side: 0 | 1;
  harness: string;
  on: boolean;
  onActivate: (id: string) => void;
}): ReactElement {
  const run = useTermTitle(termId)?.run ?? null;
  const name = usePaneName(termId, harness);
  return (
    <button
      type="button"
      className="kb-split__side"
      data-testid="split-switch-side"
      data-term={termId}
      aria-pressed={on}
      aria-label={`${SIDE[side]}: ${name}${run === null ? "" : `, ${RUN_LABEL[run]}`}`}
      title={name}
      onClick={(e: MouseEvent) => {
        focusOnOpen(e, termId);
        onActivate(termId);
      }}
    >
      {run === null ? null : (
        <span className="kb-split__mark" aria-hidden="true">
          <StateMark state={run} size="sm" />
        </span>
      )}
      <span className="kb-split__name" dir="auto">
        {name}
      </span>
      {run === null ? null : <span className="kb-split__word">{RUN_LABEL[run]}</span>}
    </button>
  );
}

export interface SplitPanesProps {
  ids: PaneIds;
  /** The page has the room (and the layout) for both. With one id it means nothing. */
  two: boolean;
  active: string;
  /** The page's address: a change of it is the reader's own, a terminal that goes by itself is not. */
  address: string;
  /** Why one terminal is shown although the address names two; null for nothing to say. */
  problem: SplitProblem | null;
  /** The narrowest pane, in px. */
  minPane: number;
  factsOf: (id: string) => PaneFacts;
  renderPane: (id: string) => ReactElement;
  onActivate: (id: string) => void;
  onDismissProblem: () => void;
  /** The phone layout: one pane, no switch, no sentence. */
  phone: boolean;
}

export function SplitPanes({
  ids,
  two,
  active,
  address,
  problem,
  minPane,
  factsOf,
  renderPane,
  onActivate,
  onDismissProblem,
  phone,
}: SplitPanesProps): ReactElement {
  const both = two && ids.length === 2;
  const shown: readonly string[] = both ? ids : [active];
  const order = useRef<readonly string[]>([]);
  const mounted = both ? mountOrder(order.current, ids) : shown;
  order.current = mounted;

  const boxRef = useRef<HTMLDivElement | null>(null);
  const [share, setShare] = useState(readShare);
  const onShare = useCallback((next: number): void => {
    setShare(next);
    writeShare(next);
  }, []);
  useLayoutEffect(() => {
    if (boxRef.current !== null) writeColumns(boxRef.current, share);
  }, [share]);

  // The reader opened, closed or swapped a pane: a terminal that stays and has another box now follows it,
  // once. Told after the layout has changed, and only for a change of the address: a pane that goes because
  // its terminal ended is nobody's gesture.
  const last = useRef<{ address: string; shown: readonly string[] } | null>(null);
  const shownKey = shown.join(" ");
  useLayoutEffect(() => {
    const was = last.current;
    const now = shownKey.split(" ");
    last.current = { address, shown: now };
    if (was === null || was.address === address) return;
    const moved = now.some((id, i) => {
      const at = was.shown.indexOf(id);
      return at !== -1 && (was.shown.length !== now.length || (at !== i && share !== EQUAL_SHARE));
    });
    if (moved) announceLayout("panes");
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the width of now is read, a change of it is the divider's own gesture
  }, [address, shownKey]);

  return (
    <div className="kb-split" data-panes={shown.length}>
      {problem !== null && !phone ? (
        <Notice attrs={{ "data-testid": "split-problem" }} onDismiss={onDismissProblem}>
          {PROBLEM_TEXT[problem]}
        </Notice>
      ) : null}
      {ids.length === 2 && !both && !phone ? (
        <div
          className="kb-split__switch"
          role="group"
          aria-label="Terminals on this page"
          aria-keyshortcuts="Shift+F6"
          title="The window is too narrow for both."
          data-testid="split-switch"
        >
          {ids.map((id, i) => (
            <SwitchButton key={id} termId={id} side={i as 0 | 1} harness={factsOf(id).harness} on={id === active} onActivate={onActivate} />
          ))}
        </div>
      ) : null}
      <div className="kb-split__panes" ref={boxRef} style={{ ["--kb-split-min" as string]: `${minPane}px` }}>
        {mounted.map((id) => (
          <PaneFrame
            key={id}
            termId={id}
            side={both ? (id === ids[0] ? 0 : 1) : null}
            active={id === active}
            facts={factsOf(id)}
            phone={phone}
            onActivate={onActivate}
          >
            {renderPane(id)}
          </PaneFrame>
        ))}
        {both ? <SplitDivider boxRef={boxRef} share={share} minPane={minPane} controls={`kb-pane-${ids[0]}`} onShare={onShare} /> : null}
      </div>
    </div>
  );
}
