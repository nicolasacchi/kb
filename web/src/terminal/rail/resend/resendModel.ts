// CONVRESEND — pure gate for "put this turn back into the terminal". No React,
// no fetching. The same rule as the prompt queue's Send: never while the bound
// session is waiting on the operator, and never into a pane that is gone.

import { BLOCKED_CAPTION } from "../now/NowQueueSeam";

export const NOT_LIVE_CAPTION = "Terminal is not running";

export type ResendState = { ok: true } | { ok: false; caption: string };

export interface ResendInput {
  /** The terminal this rail sits beside; empty when there is none. */
  termId: string;
  /** The terminal's `pane_dead` flag; `null` when its row is not in the terms list. */
  paneDead: boolean | null;
  /** The bound session's `blocked` flag from the live-sessions read. */
  blocked: boolean;
}

/** Not-running outranks blocked: a dead pane cannot be answered either. */
export function resendState(i: ResendInput): ResendState {
  if (i.termId === "" || i.paneDead === null || i.paneDead) return { ok: false, caption: NOT_LIVE_CAPTION };
  if (i.blocked) return { ok: false, caption: BLOCKED_CAPTION };
  return { ok: true };
}
