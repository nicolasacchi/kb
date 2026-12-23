// Test kit: a terminal reduced to its input and the way its panel takes the keyboard (`focusIntent.ts`).
// Imported by tests only.
import { useRef, type ReactElement } from "react";
import { createEvent, fireEvent } from "@testing-library/react";
import { useFocusIntent } from "./focusIntent";

export function LiveTerminal({ id, ready = true }: { id: string; ready?: boolean }): ReactElement {
  const input = useRef<HTMLTextAreaElement>(null);
  useFocusIntent(id, ready, () => input.current?.focus());
  return (
    <div className="xterm">
      <textarea ref={input} className="xterm-helper-textarea" data-testid={`input-${id}`} />
    </div>
  );
}

/** A click that a mouse press made; one with `detail` 0 (fireEvent's own) is what Enter makes. */
export const MOUSE = { detail: 1 } as const;

/** The click of a finger's tap on `el`. */
export function tap(el: Element): void {
  const click = createEvent.click(el, MOUSE);
  Object.defineProperty(click, "pointerType", { value: "touch" });
  fireEvent(el, click);
}
