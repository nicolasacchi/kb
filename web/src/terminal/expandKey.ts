// TERMEXPAND - the Expand control's one decision. Pure: no React, no DOM, no xterm.
//
// The control sends Ctrl-O (0x0f) through the ordinary input path, which a harness that collapses tool output
// reads as "expand it". What the byte does in a dialog is the dialog's business, so the control is disabled
// whenever the session is blocked, but for an approval of an agent that unfolds its command with it
// (`expandInApproval`). "Blocked" is the typed beat state (`blocked`, `request`), never text read off the screen.
//
// The rows of an agent's other keys (`extraKeys`) go the same way and have the same two reasons to be off.

import type { BlockedRequest } from "../api/generated/BlockedRequest";
import { expandInApproval, harnessCaps } from "./harnessCaps";

/** The single byte the control sends: Ctrl-O. */
export const EXPAND_BYTES = "\u000f";

export const EXPAND_LABEL = "Expand output";
export const EXPAND_TITLE = "Sends Ctrl-O to the agent";
export const EXPAND_REASON_BLOCKED = "Waiting on your answer";
export const EXPAND_REASON_NOT_LIVE = "Not attached";
export const EXPAND_REASON_READ = "Switch to Watch to use this";

/** Whether a key that needs the agent's live screen can be pressed. */
export type KeyState = { enabled: true } | { enabled: false; reason: string };

export type ExpandState = { offered: false } | ({ offered: true } & KeyState);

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
  const asks = i.blocked === true || i.request != null;
  const approval = i.request?.kind === "permission" && expandInApproval(i.harness);
  if (asks && !approval) return { offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED };
  return { offered: true, ...extraKeyState(i) };
}

/** The state of every row of `extraKeys`. */
export function extraKeyState(i: Pick<ExpandInput, "phase" | "mode">): KeyState {
  if (i.phase !== "live") return { enabled: false, reason: EXPAND_REASON_NOT_LIVE };
  if (i.mode === "read") return { enabled: false, reason: EXPAND_REASON_READ };
  return { enabled: true };
}
