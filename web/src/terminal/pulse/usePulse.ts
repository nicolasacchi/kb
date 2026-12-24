// TERMUI — read one session's pulse (the in-memory history in pulseStore)
// from React. Re-renders only when THAT session's snapshot changes: the
// store keeps a snapshot's identity until its data does. A reader that draws
// up to a fixed moment passes it (`drawnTo`), and a poll that only says "still
// in the same state" then renders nothing.

import { useSyncExternalStore } from "react";
import { getPulse, subscribePulse, type PulseSeries } from "./pulseStore";

export function usePulse(sid: string | undefined, drawnTo?: number): PulseSeries | null {
  return useSyncExternalStore(subscribePulse, () => (sid ? getPulse(sid, drawnTo) : null));
}
