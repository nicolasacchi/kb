// A page load at a terminal's own address (/terminals/<id>), the most common way in: a bookmark, a
// notification, a restored tab. What the page is going to need is asked for before the first render, all at
// once: the route's code, the terminals list, the code of the view that opens first, and, where that is the
// terminal, the ticket of its first connection. Left to the page, each waits for the one before it.
//
// It only warms: the route, the list's readers and the view ask for the same things by themselves and find
// them on their way, or ask again when one failed here. So a failure is silent.
//
// A ticket may be asked for early, a connection may not: whether there is a terminal to connect is the page's to
// say (`convfirst/useOpenView.ts`). The ticket waits in the stash (`ticketStash.ts`), whose rules on its life and
// its single use are the same here. For a terminal that is gone the daemon answers 404 and nothing is stashed.
// None is asked for where agents open as conversations: only the list says which view this one has.
//
// Every import is dynamic: this module is in the entry chunk (no-static-xterm.test.ts).

import type { QueryClient } from "@tanstack/react-query";
import { isSafeMode } from "../lib/safeMode";
import { openTermParam } from "../lib/termId";
import { fontGate } from "./fonts";
import { parseHubUrl } from "./hub/termHub";
import { getOpenAs, viewOf } from "./openAs";
import { BESIDE_PARAM } from "./split/splitModel";
import { termPageCode, termPanelCode } from "./termCode";
import { premintTicket } from "./ticketStash";
import { termsQueryOptions } from "./useTerms";

const silent = (): void => undefined;

/** The code that may be needed, each a chunk that is loaded elsewhere too. */
const CODE = {
  route: (): Promise<unknown> => termPageCode.load(),
  terminal: (): Promise<unknown> => termPanelCode.load(),
  conversation: (): Promise<unknown> => import("./convfirst/ConvPanel"),
};
export type LinkCode = typeof CODE;

/** The longest the first render waits for code. On a slow link the page then shows what it is loading, as before. */
export const FIRST_RENDER_WAIT_MS = 600;

function warmTerminal(code: LinkCode): Promise<void> {
  // Starts every face of the terminal stack; a face that fails is settled, never thrown.
  fontGate(document.fonts);
  return code.terminal().then(silent, silent);
}

/**
 * Once, before the first render. Nothing (null) for any other address, and nothing in safe mode, which adds no
 * extras.
 *
 * The returned promise never fails and says when to render: the code the first render needs is there (or will not
 * be), or FIRST_RENDER_WAIT_MS are over. A page that is drawn before its code shows a stand-in, and React keeps a
 * stand-in for 300 ms at least, also when the code comes 20 ms later.
 */
export function startTerminalLink(
  { pathname, search }: Pick<Location, "pathname" | "search">,
  client: QueryClient,
  code: LinkCode = CODE,
): Promise<void> | null {
  const { id } = parseHubUrl(pathname, search);
  if (id === null || isSafeMode()) return null;
  const route = code.route().then(silent, silent);
  const list = client.fetchQuery(termsQueryOptions);
  if (getOpenAs() === "terminal") {
    list.catch(silent);
    // Only for the terminal the address names: the one beside it asks when its pane is drawn.
    premintTicket(id);
    return orAfter(Promise.all([route, warmTerminal(code)]).then(silent), FIRST_RENDER_WAIT_MS);
  }
  // Agents open as conversations here. Which terminals are agents with one is in the list, so the terminal's
  // code, several times as much, waits for that.
  code.conversation().catch(silent);
  const beside = openTermParam(new URLSearchParams(search).get(BESIDE_PARAM));
  void list.then((rows) => {
    const opens = rows.filter((r) => (r.id === id || r.id === beside) && r.ended === undefined);
    if (opens.some((r) => viewOf(r.id, r) === "terminal")) void warmTerminal(code);
  }, silent);
  // Which view opens is known only from the list: the route draws its own frame until then.
  return orAfter(route, FIRST_RENDER_WAIT_MS);
}

function orAfter(ready: Promise<void>, ms: number): Promise<void> {
  return new Promise((resolve) => {
    const late = setTimeout(resolve, ms);
    void ready.then(() => {
      clearTimeout(late);
      resolve();
    });
  });
}
