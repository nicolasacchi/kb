// QUOTE - the small button beside a selection; with no place (`at` null) in the lower right corner of its box, where a
// phone's own menu, which stands at the selection, does not cover it. It never takes the keyboard.

import type { MouseEvent, PointerEvent, ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { QUOTE_KEYS } from "./quoteKey";
import "./quote.css";

/** The room the button is given beside a selection (px). */
export const QUOTE_BOX = { w: 96, h: 34 };
const GAP = 4;

export interface Spot {
  x: number;
  y: number;
}

/**
 * A place for the button at the end of a selection: under `end`, or over it where there is no room. All in px of
 * the window; `box` is what the button is positioned in, `room` the part of it where it may stand. Null: the end is
 * out of sight.
 */
export function placeQuote(end: DOMRect | Spanned, box: Spanned, room: Spanned): Spot | null {
  if (end.bottom < room.top || end.top > room.bottom) return null;
  const x = Math.max(room.left + GAP, Math.min(end.right, room.right - QUOTE_BOX.w - GAP));
  const under = end.bottom + GAP;
  const y = under + QUOTE_BOX.h <= room.bottom ? under : Math.max(room.top, end.top - GAP - QUOTE_BOX.h);
  return { x: Math.round(x - box.left), y: Math.round(y - box.top) };
}

export type Spanned = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

const keepFocus = (e: MouseEvent | PointerEvent): void => e.preventDefault();

export function QuoteButton({ at, phone = false, onQuote }: { at: Spot | null; phone?: boolean; onQuote: () => void }): ReactElement {
  return (
    <button
      type="button"
      className={`kb-quote${at === null ? " kb-quote--corner" : ""}${phone ? " kb-quote--phone" : ""}`}
      data-testid="kb-quote"
      style={at === null ? undefined : { left: at.x, top: at.y }}
      title={`Put this text on the prompt, quoted${phone ? "" : ` (${QUOTE_KEYS})`}`}
      {...(phone ? {} : { "aria-keyshortcuts": QUOTE_KEYS })}
      onPointerDown={keepFocus}
      onMouseDown={keepFocus}
      onClick={onQuote}
    >
      <Icon.Quote aria-hidden="true" focusable={false} />
      Quote
    </button>
  );
}
