// AGENTSUI - the phone's page of one agent: its name, the way back and to its neighbours, and what the caller puts under them.

import type { ReactElement, ReactNode, SyntheticEvent } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Sheet } from "@kb/ui/Sheet";
import type { TermAgent } from "../../api/generated/TermAgent";
import { FullscreenPortal } from "../FullscreenPortal";
import "./agents.css";

const stop = (e: SyntheticEvent): void => e.stopPropagation();

/**
 * The phone's sheets go to the end of the page, but React still hands their events to the view around them, where a
 * tap gives the keyboard to the terminal: they stop here.
 */
export function AgentLayer({ children }: { children: ReactNode }): ReactElement {
  return (
    <FullscreenPortal>
      <div
        className="kb-agents__layer"
        onKeyDown={stop}
        onPaste={stop}
        onPointerDown={stop}
        onMouseDown={stop}
        onMouseUp={stop}
        onClick={stop}
        onTouchStart={stop}
        onTouchMove={stop}
        onTouchEnd={stop}
      >
        {children}
      </div>
    </FullscreenPortal>
  );
}

export interface AgentSheetProps {
  /** Null while it is not known which agent this is. */
  agent: TermAgent | null;
  /** Which one it is of the agents of its workflow, from 0; null where it is the only one. */
  place: { at: number; of: number } | null;
  onStep(dir: 1 | -1): void;
  onBack(): void;
  children: ReactNode;
}

export function AgentSheet({ agent, place, onStep, onBack, children }: AgentSheetProps): ReactElement {
  const name = agent?.label ?? "Agent";
  return (
    <Sheet
      open
      slim
      peek="100dvh"
      full="100dvh"
      detent="peek"
      // One height: a drag down goes back.
      onDetentChange={(d) => {
        if (d === "closed") onBack();
      }}
      onClose={onBack}
      title={name}
      titleHidden
      id="kb-agent-sheet"
    >
      <div className="kb-agents kb-agents__page" data-phone="" data-testid="agent-page" data-state={agent?.state}>
        <div className="kb-agents__sheethead">
          <IconBtn className="kb-agents__iconbtn" label="Back" testId="agent-back" icon={<Icon.ArrowLeft width={20} height={20} aria-hidden="true" />} onClick={onBack} />
          <span className="kb-agents__pagename">
            <span className="kb-agents__title" data-testid="agent-page-name">
              {name}
            </span>
            {place !== null ? <span className="kb-agents__dim" data-testid="agent-page-place">{`${place.at + 1} of ${place.of}`}</span> : null}
          </span>
          {place !== null ? (
            <>
              <IconBtn
                className="kb-agents__iconbtn"
                label="Previous agent"
                testId="agent-page-prev"
                icon={<Icon.ArrowUp width={20} height={20} aria-hidden="true" />}
                aria-disabled={place.at === 0 ? true : undefined}
                onClick={() => onStep(-1)}
              />
              <IconBtn
                className="kb-agents__iconbtn"
                label="Next agent"
                testId="agent-page-next"
                icon={<Icon.ArrowDown width={20} height={20} aria-hidden="true" />}
                aria-disabled={place.at === place.of - 1 ? true : undefined}
                onClick={() => onStep(1)}
              />
            </>
          ) : null}
        </div>
        {children}
      </div>
    </Sheet>
  );
}
