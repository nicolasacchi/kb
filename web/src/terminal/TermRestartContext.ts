// TIDY2 — how the ended-state card reaches the hub row's Restart without a prop
// threaded through the panel (the phone card is the same component). The terminal
// page provides it; no provider means no Restart button. No xterm import here.

import { createContext, useContext, type MouseEvent } from "react";

export interface TermRestartContextValue {
  /** Start the hub's restart (resume the same session in the same cwd). */
  run: (e: MouseEvent) => void;
  /** A launch is in flight. */
  busy: boolean;
  /** Why Restart is unavailable (null = available). */
  why: string | null;
}

export const TermRestartContext = createContext<TermRestartContextValue | null>(null);

export function useTermRestart(): TermRestartContextValue | null {
  return useContext(TermRestartContext);
}
