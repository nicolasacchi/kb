// TERMEXPAND - the Expand control's one decision. Pure: no React, no DOM, no xterm.
//
// The control sends Ctrl-O (0x0f) through the ordinary input path, which a harness that collapses tool output
// reads as "expand it". The same byte answers nothing in a dialog only if no dialog is open, so the control is
// disabled whenever the session is blocked. "Blocked" is the typed beat state (`blocked`, `request`), never
// text read off the screen.

import type { BlockedRequest } from "../api/generated/BlockedRequest";
import { harnessCaps } from "./harnessCaps";

/** The single byte the control sends: Ctrl-O. */
export const EXPAND_BYTES = "\u000f";

export const EXPAND_LABEL = "Expand output";
export const EXPAND_TITLE = "Sends Ctrl-O to the agent";
export const EXPAND_REASON_BLOCKED = "Waiting on your answer";
export const EXPAND_REASON_NOT_LIVE = "Not attached";
export const EXPAND_REASON_READ = "Switch to Watch to use this";

export type ExpandState =
  | { offered: false }
  | { offered: true; enabled: true }
  | { offered: true; enabled: false; reason: string };

export interface ExpandInput {
  harness: string;
  /** The stream phase of the terminal's own session (`"live"` or anything else). */
  phase: string;
  /** The beat-derived `blocked` flag of the bound session row (absent when there is none). */
  blocked?: boolean | undefined;
  /** The pending request of a blocked row (a present request counts as blocked). */
  request?: BlockedRequest | undefined;
  /** Phone only: Read mode has no direct input. */
  mode?: "watch" | "read" | undefined;
}

export function expandState(i: ExpandInput): ExpandState {
  if (!harnessCaps(i.harness).expandKey) return { offered: false };
  if (i.blocked === true || i.request != null) return { offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED };
  if (i.phase !== "live") return { offered: true, enabled: false, reason: EXPAND_REASON_NOT_LIVE };
  if (i.mode === "read") return { offered: true, enabled: false, reason: EXPAND_REASON_READ };
  return { offered: true, enabled: true };
}
