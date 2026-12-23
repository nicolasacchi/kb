// GSPA1 — text a guest wrote (a search query today), shown as QUOTED PLAIN
// TEXT: one React text node, never Markdown, never HTML, with control, bidi and
// invisible characters made visible (`cleanText`). The quotation marks are NOT
// part of the text: the stylesheet draws them outside the node
// (`.kb-guests__quote::before` / `::after`), so a closing quote typed by the
// guest is just a character inside the box and cannot end the quotation. The
// text is never placed in a `title`, an `aria-label`, a URL or a clipboard
// payload: this component is the only way the board draws such text.

import { cleanText } from "../../lib/guestBoard";

export function GuestText({ text }: { text: string }) {
  return (
    <span className="kb-guests__quote" data-testid="guests-quote">
      {cleanText(text)}
    </span>
  );
}

export default GuestText;
