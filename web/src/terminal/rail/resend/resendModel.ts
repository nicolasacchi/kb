// CONVRESEND — pure gate for "put this text into the terminal". No React, no
// fetching. One rule for the Conversation tab's resend and the prompt queue's
// Send (both through `useSendGate`): never while the bound session is waiting
// on the operator, and never into a terminal the list says is gone. A terminal
// the list does not name at all is NOT gone: see `paneDead` below.

export const BLOCKED_CAPTION = "Session is waiting on you; answer it first";
export const NOT_LIVE_CAPTION = "Terminal is not running";
/** The terminals list has not answered yet: the terminal may well be live, so never say it is not. */
export const LOADING_CAPTION = "Loading terminal...";

export type ResendState = { ok: true } | { ok: false; caption: string };

export interface ResendInput {
  /** The terminal this rail sits beside; empty when there is none. */
  termId: string;
  /**
   * True when the terminal's row is in the list and says it ended (a dead pane,
   * or a stale row whose holder does not answer); false when the row is there
   * and running. `null` = the row is UNKNOWN: not in the list. That is not
   * "gone": the list read may have failed, or a terminal launched a moment ago
   * is not listed yet, and the terminal is live in front of the reader. An
   * unknown row waits only while the list is loading; after that it does not
   * block (the paste goes to the terminal by id, and the daemon answers if it
   * really is gone).
   */
  paneDead: boolean | null;
  /** The bound session's `blocked` flag from the live-sessions read. */
  blocked: boolean;
  /** The terminals list is still loading (and so a missing row means "unknown", not "gone"). */
  loading?: boolean;
}

/** Not-running outranks blocked: a dead pane cannot be answered either. Only a row that is present says "not running". */
export function resendState(i: ResendInput): ResendState {
  if (i.termId === "") return { ok: false, caption: NOT_LIVE_CAPTION };
  if (i.paneDead === null && i.loading === true) return { ok: false, caption: LOADING_CAPTION };
  if (i.paneDead === true) return { ok: false, caption: NOT_LIVE_CAPTION };
  if (i.blocked) return { ok: false, caption: BLOCKED_CAPTION };
  return { ok: true };
}
