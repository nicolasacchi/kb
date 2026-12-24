// TERMUI — warm what the terminal panel's first open waits for, ahead of a
// likely open (the operator is resting on another terminal's row): its async
// chunk and its webfonts. The chunk import stays DYNAMIC and goes through the
// one lazy seam, so the xterm packages remain out of the entry bundle
// (no-static-xterm.test.ts). `fonts.ts` imports nothing, so it is safe here;
// the panel's own font gate then finds the faces already loaded instead of
// waiting on them (up to FONT_WAIT_MS) before it asks for a ticket.

import { fontGate } from "./fonts";
import { getOpenAs } from "./openAs";

let asked = false;

/** At most one fetch per page load. A failure is silent: the next real open imports and loads again by itself. */
export function prefetchTerminalPanel(): void {
  if (asked) return;
  asked = true;
  void import("./TerminalPanel.lazy").catch(() => undefined);
  // Agents open as conversations here: that is the code the next open waits for.
  if (getOpenAs() === "conversation") void import("./convfirst/ConvPanel").catch(() => undefined);
  // Starts every face of the terminal stack; a face that fails is settled, never thrown.
  if (typeof document !== "undefined") fontGate(document.fonts);
}
