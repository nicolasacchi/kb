// One message to several terminals: who can be chosen, what is not sent, and what came of it, in words. Pure.
//
// Only an agent's terminal can be chosen: in a shell a sentence would run as a command. Whether a terminal can
// take the message at this moment is the daemon's to say, in the request that writes it (`if_free` on the paste
// route), so nothing here refuses a terminal for a state the page may have read a while ago.

import { isLaunchHarness, launchHarnessLabel } from "../../lib/termLaunch";
import { agentName, isPlainCommand, takesWhileWorking } from "../harnessCaps";
import { isEndedRow } from "../hub/hubActions";
import type { HubRow } from "../hub/termHub";
import { DROPPED_TEXT, HUNG_TEXT, INTERRUPTED_TEXT, LOST_BEFORE_TEXT } from "../inputLine";
import { DriveError } from "../phone/driveError";

export type ManyResult =
  /** Its turn has not come yet, or its answer has not. */
  | { kind: "sending" }
  | { kind: "sent" }
  /** Nothing was written there: it can be tried again. */
  | { kind: "refused"; why: string }
  /** The text stands in the input line there, without its Enter. Another try would write it a second time. */
  | { kind: "written" }
  /** No clear answer. */
  | { kind: "unknown" };

export function canChoose(row: HubRow): boolean {
  return !isEndedRow(row) && isLaunchHarness(row.term.harness);
}

/** Why `text` goes to none of these harnesses, or null when it can go. */
export function stopReason(text: string, harnesses: readonly string[]): string | null {
  const body = text.trim();
  if (body.startsWith("@")) return "Not sent. A text that starts with @ opens the list of files. Put a word before it.";
  if (!body.startsWith("/")) return null;
  if (/[\r\n]/.test(body)) return "Not sent. A text that starts with / is a command, and a command is one line.";
  const unsure = [...new Set(harnesses)].filter((h) => !isPlainCommand(h, body));
  if (unsure.length === 0) return null;
  const command = body.split(/\s/, 1)[0];
  const names = unsure.map(launchHarnessLabel).join(", ");
  return `Not sent. ${command} may open a menu in ${names}. A menu waits for a choice in every terminal, so send it in each one by itself.`;
}

const REFUSED: Readonly<Record<string, string>> = {
  "urn:kb:errors:term-blocked": "It asks something. Answer that first.",
  "urn:kb:errors:term-just-typed": "Somebody typed there less than 20 seconds ago. Look at its input line first.",
  "urn:kb:errors:term-unbound": "No session is linked to it, so kb cannot see whether it asks something.",
  "urn:kb:errors:terminal-refused": "It takes only one line at the moment.",
  "urn:kb:errors:terminal-not-found": "This terminal is gone.",
  "urn:kb:errors:payload-too-large": "The message is too long.",
};

/** What `inputLine.ts` says of an input it never sent. */
const NEVER_LEFT: Readonly<Record<string, string>> = {
  [LOST_BEFORE_TEXT]: "What was typed there before it did not go through.",
  [INTERRUPTED_TEXT]: "An interrupt came first.",
  [DROPPED_TEXT]: "The connection dropped while you typed there.",
};

export const HELD_HERE: ManyResult = {
  kind: "refused",
  why: "A text you put in its input line from here is not sent yet. Send or clear it there first.",
};

/**
 * What a failed request means. The daemon's own refusal (4xx) comes before it writes anything. After any other
 * failure the message may have arrived, and that is never read as a refusal.
 */
export function resultOfError(e: unknown): ManyResult {
  if (!(e instanceof DriveError) || e.detail === HUNG_TEXT) return { kind: "unknown" };
  if (e.status === 0) {
    const why = NEVER_LEFT[e.detail];
    return why === undefined ? { kind: "unknown" } : { kind: "refused", why };
  }
  if (e.status >= 500 || e.status === 408) return { kind: "unknown" };
  return { kind: "refused", why: (e.type !== null ? REFUSED[e.type] : undefined) ?? `The daemon says: ${e.detail}` };
}

/** The line under a row after a send. */
export function resultNote(r: ManyResult): string {
  switch (r.kind) {
    case "sending":
      return "Sending\u2026";
    case "sent":
      return "Sent.";
    case "refused":
      return `Not sent. ${r.why}`;
    case "written":
      return "Written in its input line, but not sent. Open the terminal to send it.";
    case "unknown":
      return "Not known whether it arrived. Look there before you send it again.";
  }
}

/** The line under a chosen row before a send: what the message meets there. Null when there is nothing to say. */
export function chosenNote(row: HubRow): string | null {
  switch (row.run) {
    case "needs":
      return "It asks something now. Until that is answered it takes no message.";
    case "starting":
      return "No session is linked to it yet. Until then it takes no message.";
    case "working":
    case "stalled":
      return `${agentName(row.term.harness)} is working. ${takesWhileWorking(row.term.harness) ?? "kb does not know when it reads the message."}`;
    case "idle":
    case "ended":
      return null;
  }
}

/** The totals of a send in one line. */
export function totals(results: Iterable<ManyResult>): string {
  const n: Record<ManyResult["kind"], number> = { sending: 0, sent: 0, refused: 0, written: 0, unknown: 0 };
  for (const r of results) n[r.kind] += 1;
  return [
    `Sent to ${n.sent}.`,
    ...(n.refused > 0 ? [`${n.refused} not sent.`] : []),
    ...(n.written > 0 ? [`${n.written} written but not sent.`] : []),
    ...(n.unknown > 0 ? [`${n.unknown} not known.`] : []),
  ].join(" ");
}
