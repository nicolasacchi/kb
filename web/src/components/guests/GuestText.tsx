// GSPA1 — text a guest wrote (a search query today), shown as QUOTED PLAIN
// TEXT: one React text node, never Markdown, never HTML, with control and
// bidi characters made visible by the same helper the terminal file names use.
// It is never placed in a `title`, an `aria-label`, a URL or a clipboard
// payload: this component is the only way the board draws such text.

import { displayName } from "../../terminal/files/displayName";

export function GuestText({ text }: { text: string }) {
  return (
    <span className="kb-guests__quote" data-testid="guests-quote">
      {`\u201c${displayName(text)}\u201d`}
    </span>
  );
}

export default GuestText;
