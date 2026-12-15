// T18 — the Claude background guard.
//
// On an EMPTY Claude prompt the `Left` arrow and the `/bg` command hand the
// conversation to Claude's background supervisor. The SPA cannot see the
// prompt, so the guard asks on every message that is exactly `/bg`, and on
// `Left` unless it knows the line may hold text (lineFact.ts: what THIS client
// sent since the last submit) or the operator ticked "do not ask again" for
// this terminal. Honest limits: text typed from another client, or removed
// with Backspace, is not known; a pasted `/bg` followed by Enter on the key
// bar is not guarded; the hardware keyboard's Left is never guarded. This is a
// convention guard against a misfire, not a security boundary.

import { harnessCaps } from "../harnessCaps";

export interface ConfirmCopy {
  title: string;
  body: string;
  confirmLabel: string;
  danger: true;
}

/** What the operator is about to send. */
export type GuardAction = { kind: "key"; key: string } | { kind: "text"; text: string };

const COPY: ConfirmCopy = {
  title: "Move this conversation to Claude's background?",
  body:
    "On an empty prompt this key/command hands the conversation to Claude's background supervisor. You will have to bring it back from the Claude CLI.",
  confirmLabel: "Send anyway",
  danger: true,
};

/** What the SPA knows about one terminal's line (absent: ask as before). */
export interface GuardCtx {
  lineNonEmpty: boolean;
  leftSuppressed: boolean;
}

/** The confirm copy when `action` needs one on `harness`, else null. `ctx` only relaxes `Left`. */
export function needsConfirm(harness: string, action: GuardAction, ctx?: GuardCtx): ConfirmCopy | null {
  if (!harnessCaps(harness).backgroundGuard) return null;
  if (action.kind === "key") {
    if (action.key !== "Left") return null;
    return ctx !== undefined && (ctx.lineNonEmpty || ctx.leftSuppressed) ? null : COPY;
  }
  return action.text.trim() === "/bg" ? COPY : null;
}
