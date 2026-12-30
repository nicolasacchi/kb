// The text that was typed while the terminal had no connection (`heldInput.ts`), over the top corner of the
// terminal, with what the reader can do about it. It takes no room from the grid and never takes the focus: the
// buttons leave the keyboard where it is, and one pressed by keyboard gives it back when it goes away.

import { useId, useRef, type MouseEvent, type ReactElement } from "react";
import type { HeldInput } from "./heldInput";
import "./heldText.css";

export interface HeldTextProps {
  held: HeldInput | null;
  phase: string;
  /** Types it into the prompt, without Enter. */
  onSend: () => void;
  onDiscard: () => void;
  /** Where the keyboard goes when it was on a button here. */
  giveFocus?: () => void;
}

/** What is said of it. Only changes with the connection, so a screen reader hears it once each time. */
export function heldNote(phase: string): string {
  switch (phase) {
    case "live":
      return "The terminal is back. Send puts this into the prompt and does not press Enter.";
    case "ended":
    case "blocked":
      return "Not sent, and the terminal takes no input now.";
    default:
      return "Not sent yet: the terminal has no connection.";
  }
}

const keepFocus = (e: MouseEvent): void => e.preventDefault();

export function HeldText({ held, phase, onSend, onDiscard, giveFocus }: HeldTextProps): ReactElement | null {
  const box = useRef<HTMLElement | null>(null);
  const noteId = useId();
  if (held === null) return null;
  const canSend = phase === "live" && held.text !== "";
  const press = (act: () => void) => (): void => {
    const mine = box.current?.contains(document.activeElement) === true;
    act();
    if (mine) giveFocus?.();
  };
  return (
    <section className="kb-heldtext" aria-label="Typed without a connection" data-testid="kb-term-held" ref={box}>
      <p className="kb-heldtext__note" id={noteId} role="status">
        {heldNote(phase)}
      </p>
      {held.text === "" ? null : (
        <p className="kb-heldtext__text" dir="auto" data-testid="kb-term-held-text">
          {held.text}
        </p>
      )}
      {held.full ? (
        <p className="kb-heldtext__note" role="status" data-testid="kb-term-held-full">
          The last piece was too long to keep.
        </p>
      ) : null}
      <div className="kb-heldtext__acts">
        <button
          type="button"
          className="kb-term__btn kb-heldtext__btn"
          data-testid="kb-term-held-send"
          aria-describedby={noteId}
          // Not `disabled`: it becomes possible while the reader looks at it.
          aria-disabled={!canSend}
          onPointerDown={keepFocus}
          onMouseDown={keepFocus}
          onClick={() => {
            if (canSend) press(onSend)();
          }}
        >
          Send
        </button>
        <button
          type="button"
          className="kb-term__btn kb-heldtext__btn"
          data-testid="kb-term-held-discard"
          onPointerDown={keepFocus}
          onMouseDown={keepFocus}
          onClick={press(onDiscard)}
        >
          Discard
        </button>
      </div>
    </section>
  );
}
