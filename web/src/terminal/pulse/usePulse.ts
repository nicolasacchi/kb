// TERMUI — read one session's pulse (the in-memory history in pulseStore)
// from React. Re-renders only when THAT session's snapshot changes: the
// store keeps a snapshot's identity until its data does.

import { useSyncExternalStore } from "react";
import { getPulse, subscribePulse, type PulseSeries } from "./pulseStore";

export function usePulse(sid: string | undefined): PulseSeries | null {
  return useSyncExternalStore(subscribePulse, () => (sid ? getPulse(sid) : null));
}
