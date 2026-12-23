// TERMUI — mounted once in the app shell. Feeds the pulse store from the ONE
// shared live-status query by listening to the query cache: every successful
// answer is recorded, including one equal to the last (the open span must
// keep growing while the rows keep their identity). It is not an observer of
// the query, so it never keeps it polling and never re-renders; no fetch, no
// stream, no query key and no interval of its own.

import { useEffect } from "react";
import { hashKey, useQueryClient } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { recordLive } from "./pulseStore";

const LIVE_HASH = hashKey(LIVE_SESSIONS_KEY);

export function PulseHost(): null {
  const qc = useQueryClient();
  useEffect(() => {
    const record = (): void => {
      const rows = qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY);
      if (rows !== undefined) recordLive(rows, Math.floor(Date.now() / 1000));
    };
    // An answer may already be cached when the shell mounts.
    record();
    return qc.getQueryCache().subscribe((event) => {
      if (event.type !== "updated" || event.action.type !== "success") return;
      if (event.query.queryHash === LIVE_HASH) record();
    });
  }, [qc]);
  return null;
}
