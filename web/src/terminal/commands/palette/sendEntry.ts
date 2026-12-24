// CMDPALETTE: send one catalogue entry through the EXISTING Drive paths
// (`sendText` / `sendChord` in phone/driveApi.ts). No new route and no new
// request shape: paste-mode is one paste WITHOUT Enter; run-mode is one paste
// request carrying `enter: true` (the server decides whether the Enter may go).

import { DriveError, sendChord, sendText, type Drive } from "../../phone/driveApi";
import { composerOf } from "../../composeHere";
import { standIn } from "../../focusIntent";
import type { Keystrokes } from "../catalog";
import { flattenToLine } from "./flatten";

export type SendOutcome =
  /** Everything was sent. */
  | { kind: "sent" }
  /** The Claude guard was declined; nothing was sent. */
  | { kind: "declined" }
  /** Run-mode: the text is in the pane but the server refused the Enter. */
  | { kind: "refused"; detail: string }
  /** Nothing was sent (invalid entry) or a request failed. */
  | { kind: "error"; detail: string };

const INVALID: Record<string, string> = {
  "arg-control-char": "An argument holds a control character.",
  "bad-key": "This entry names a key the terminal does not accept.",
  "bad-item": "This entry is incomplete.",
};

/** Why `ks` cannot be sent, or null when it can. */
export function unsendable(ks: Keystrokes): string | null {
  if (ks.kind === "incomplete") return `Missing: ${ks.missing.join(", ")}`;
  if (ks.kind === "invalid") return INVALID[ks.reason] ?? "This entry cannot be sent.";
  return null;
}

/** Said when keys are sent that act on what the screen shows, and the screen is not on show. */
export const KEYS_NEED_TERMINAL = "These keys act on what the terminal shows, so here is the terminal.";

function detailOf(e: unknown): string {
  if (e instanceof DriveError) return e.detail;
  return e instanceof Error ? e.message : "Send failed";
}

export async function sendEntry(d: Drive, ks: Keystrokes): Promise<SendOutcome> {
  const bad = unsendable(ks);
  if (bad !== null) return { kind: "error", detail: bad };
  // The terminal is not on show: a text to run goes the composer's way, with its guards. Esc alone interrupts,
  // which needs no screen; any other chord does.
  const composer = composerOf(d.termId);
  if (composer !== null) {
    if (ks.kind === "text" && ks.enter) {
      composer.send(ks.text);
      return { kind: "sent" };
    }
    if (ks.kind === "keys" && !(ks.keys.length === 1 && ks.keys[0] === "Esc")) composer.openTerminal(KEYS_NEED_TERMINAL);
  }
  try {
    if (ks.kind === "keys") return await sendChord(d, ks.keys);
    if (ks.kind !== "text") return { kind: "error", detail: "This entry cannot be sent." };
    const text = ks.enter ? ks.text : flattenToLine(ks.text);
    if (text === "") return { kind: "error", detail: "Nothing to send" };
    const r = await sendText(d, text, { enter: ks.enter });
    if (r.kind === "declined") return { kind: "declined" };
    if (r.kind === "pasted-not-sent") return { kind: "refused", detail: r.detail };
    return { kind: "sent" };
  } catch (e) {
    return { kind: "error", detail: detailOf(e) };
  }
}

const PANE_INPUT = '[data-testid="kb-terminal"] .xterm-helper-textarea, [data-kb-alone="desktop"] .kb-drive__input';

/**
 * The terminal pane's own input (xterm exports no focus API; this is its helper textarea), or the composer of a
 * terminal that is shown as its conversation alone. Of two it is the active pane's and never the other one's: a
 * pane with no terminal drawn yet has the keyboard on its frame.
 */
export function focusTerminalPane(): void {
  const pane = document.querySelector<HTMLElement>("[data-kb-pane][data-active]");
  const input = (pane ?? document).querySelector<HTMLElement>(PANE_INPUT);
  if (input !== null) input.focus();
  else if (pane !== null) standIn(pane);
}
