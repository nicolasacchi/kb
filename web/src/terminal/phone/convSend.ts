// CVTYPE - which bytes the operator sent count as a SEND for the Conversation view.
//
// The view stays open while the operator types (characters, Backspace, arrows, a
// multi-line paste) so they can read above and write in the prompt below; it closes
// when the line is submitted. A submit is a carriage return or a line feed that is
// NOT inside a bracketed paste (a pasted newline is text, not Enter) and is not
// ESC + CR (Alt/Meta+Enter inserts a newline in the agent's prompt, it does not send).
// Shift+Enter travels as the CSI-u sequence `ESC[13;2u`, which has neither byte.

const PASTE_SPAN = /\x1b\[200~[\s\S]*?(?:\x1b\[201~|$)/g;
const ESC_NEWLINE = /\x1b[\r\n]/g;

/** True when `bytes` (one WS input frame) contains an Enter outside a bracketed paste. */
export function isSubmit(bytes: string): boolean {
  if (bytes === "") return false;
  const s = bytes.replace(PASTE_SPAN, "").replace(ESC_NEWLINE, "");
  return s.includes("\r") || s.includes("\n");
}
