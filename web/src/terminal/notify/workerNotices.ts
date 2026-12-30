// The notices that the service worker shows for a terminal (`public/push-sw.js`), closed when their question is over.
// The worker alone knows them, so it is asked. Best effort.

import type { QueryClient } from "@tanstack/react-query";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { findSwRegistration } from "./notifySupport";

/** Who asks, by the page's last pass over its rows. */
export interface AskPass {
  asking: ReadonlySet<string>;
  /** Every terminal of the list, asking or not. */
  terms: ReadonlySet<string>;
}

/** When a query was read, in ms; no limit where no query client says it. */
const readAt = (qc: QueryClient | undefined, key: readonly unknown[]): number =>
  qc === undefined ? Number.POSITIVE_INFINITY : (qc.getQueryState(key)?.dataUpdatedAt ?? 0);

/**
 * Close the notices of a question whose terminal does not ask. A notice that is newer than the rows tells of a
 * question they cannot have, and one of a terminal that is not in the list may be newer than the list: both stay, and
 * so does one that does not say when it came (not every browser tells it).
 */
export async function closeAnswered(qc: QueryClient | undefined, { asking, terms }: AskPass): Promise<void> {
  const live = readAt(qc, LIVE_SESSIONS_KEY);
  const both = Math.min(live, readAt(qc, ["terms"]));
  try {
    const reg = await findSwRegistration();
    for (const n of (await reg?.getNotifications?.()) ?? []) {
      const data = n.data as { term?: unknown; kind?: unknown; at?: unknown } | null;
      if (data?.kind !== "asks" || typeof data.term !== "string" || asking.has(data.term)) continue;
      const at = typeof data.at === "number" ? data.at : Number.MAX_VALUE;
      if (at <= (terms.has(data.term) ? live : both)) n.close();
    }
  } catch {
    // The next pass asks again.
  }
}
