// The word of a terminal's connection state. A leaf: the desktop header, the phone title bar and the state
// overlay all read it, and none of them may depend on another for it.

/** The reason `session.ts` gives when the terminal does not exist. */
export const NOT_FOUND = "terminal not found";

/**
 * The word of a connection state: the phase itself, except where that would mislead. A terminal that
 * is not there was not refused, and what expired is this browser's login, not the terminal, which
 * may still be running.
 */
export function phaseWord(phase: string, blockedReason?: string | null): string {
  if (phase === "expired") return "signed out";
  return phase === "blocked" && blockedReason === NOT_FOUND ? "not found" : phase;
}
