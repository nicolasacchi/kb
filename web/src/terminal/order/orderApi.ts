// The page's client for the operator's own order of the terminals (server side:
// crates/kb-server/src/terminal/order.rs). The order itself comes with the list of terminals.

import { currentDaemonBase } from "../../api/base";
import type { TermOrderAutomatic } from "../../api/generated/TermOrderAutomatic";
import type { TermOrderBlockMove } from "../../api/generated/TermOrderBlockMove";
import type { TermOrderMove } from "../../api/generated/TermOrderMove";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError } from "../../api/terms";

async function send(path: string, body: TermOrderMove | TermOrderBlockMove | TermOrderAutomatic): Promise<void> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/order${path}`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw await termsError(res);
}

export const postMove = (ask: TermOrderMove | TermOrderBlockMove): Promise<void> => send("", ask);
export const postAutomatic = (blocks: string[]): Promise<void> => send("/automatic", { blocks });
/** The blocks themselves stand by name again; their rows keep their order. */
export const postByName = (): Promise<void> => send("/automatic", { blocks: [], by_name: true });
