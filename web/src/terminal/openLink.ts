// A page load at a terminal's own address (/terminals/<id>), the most common way in: a bookmark, a
// notification, a restored tab. What the page is going to need is asked for before the first render, all at
// once: the route's code, the terminals list, and the code of the view that opens first. Left to the page,
// each waits for the one before it.
//
// It only warms: the route, the list's readers and the view ask for the same things by themselves and find
// them on their way, or ask again when one failed here. So a failure is silent. No ticket and no connection
// starts here: whether there is a terminal to connect is the page's to say (`convfirst/useOpenView.ts`).
//
// Every import is dynamic: this module is in the entry chunk (no-static-xterm.test.ts).

import type { QueryClient } from "@tanstack/react-query";
import { isSafeMode } from "../lib/safeMode";
import { openTermParam } from "../lib/termId";
import { fontGate } from "./fonts";
import { parseHubUrl } from "./hub/termHub";
import { getOpenAs, viewOf } from "./openAs";
import { BESIDE_PARAM } from "./split/splitModel";
import { termsQueryOptions } from "./useTerms";

const silent = (): void => undefined;

/** The code that may be needed, each a chunk that is loaded elsewhere too. */
const CODE = {
  route: (): Promise<unknown> => import("../routes/termPage"),
  terminal: (): Promise<unknown> => import("./TerminalPanel.lazy"),
  conversation: (): Promise<unknown> => import("./convfirst/ConvPanel"),
};
export type LinkCode = typeof CODE;

function warmTerminal(code: LinkCode): void {
  code.terminal().catch(silent);
  // Starts every face of the terminal stack; a face that fails is settled, never thrown.
  fontGate(document.fonts);
}

/** Once, before the first render. Nothing for any other address, and nothing in safe mode, which adds no extras. */
export function startTerminalLink(
  { pathname, search }: Pick<Location, "pathname" | "search">,
  client: QueryClient,
  code: LinkCode = CODE,
): void {
  const { id } = parseHubUrl(pathname, search);
  if (id === null || isSafeMode()) return;
  code.route().catch(silent);
  const list = client.fetchQuery(termsQueryOptions);
  if (getOpenAs() === "terminal") {
    list.catch(silent);
    return warmTerminal(code);
  }
  // Agents open as conversations here. Which terminals are agents with one is in the list, so the terminal's
  // code, several times as much, waits for that.
  code.conversation().catch(silent);
  const beside = openTermParam(new URLSearchParams(search).get(BESIDE_PARAM));
  void list.then((rows) => {
    const opens = rows.filter((r) => (r.id === id || r.id === beside) && r.ended === undefined);
    if (opens.some((r) => viewOf(r.id, r) === "terminal")) warmTerminal(code);
  }, silent);
}
