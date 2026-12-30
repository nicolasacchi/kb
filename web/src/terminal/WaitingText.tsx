// The first message of a new project while its tool is not ready for it (`split/useFirstPrompt.ts`), at the bottom
// of the terminal: what the tool asks first stands at the top. It takes no room from the grid and never takes the
// focus.

import { useRef, type MouseEvent, type ReactElement } from "react";
import "./heldText.css";

const keepFocus = (e: MouseEvent): void => e.preventDefault();

export interface WaitingInput {
  text: string;
  /** Write it into the terminal now, without Enter. */
  now: () => void;
}

export function WaitingText({ waiting, phase, giveFocus }: { waiting: WaitingInput | undefined; phase: string; giveFocus?: () => void }): ReactElement | null {
  const box = useRef<HTMLElement | null>(null);
  if (waiting === undefined || phase !== "live") return null;
  return (
    <section className="kb-heldtext kb-heldtext--waits" aria-label="Your first message" data-testid="kb-term-waiting" ref={box}>
      <p className="kb-heldtext__note" role="status">
        Your first message waits until the tool is ready. If it asks something, answer that first.
      </p>
      <p className="kb-heldtext__text" dir="auto" data-testid="kb-term-waiting-text">
        {waiting.text}
      </p>
      <div className="kb-heldtext__acts">
        <button
          type="button"
          className="kb-term__btn kb-heldtext__btn"
          data-testid="kb-term-waiting-now"
          onPointerDown={keepFocus}
          onMouseDown={keepFocus}
          onClick={() => {
            const mine = box.current?.contains(document.activeElement) === true;
            waiting.now();
            if (mine) giveFocus?.();
          }}
        >
          Write it now
        </button>
      </div>
    </section>
  );
}
