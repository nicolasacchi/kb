// A message can be entered and still not be taken: a dialog of the agent that opens on Enter (a warning about a
// secret, say) gets that Enter, and the message stays on the prompt. The daemon cannot see it. The page can, a
// little: an agent that was idle and takes a message starts a turn and says so. When it neither works nor asks a
// few seconds later, the person is told to look.
//
// Nothing here asks the daemon anything: the live rows are the ones the page already has and hears of by events.
// Nothing here offers to send again: the text is in the terminal.

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { agentName, harnessCaps } from "../harnessCaps";

/** How long an idle agent has to start its turn. */
export const TAKEN_WAIT_MS = 6000;

export type TurnFacts = Pick<LiveStatusRow, "session_id" | "state" | "blocked" | "since_unix">;

export function notTaken(harness: string): string {
  return `${agentName(harness)} did not take the message yet. Show the terminal.`;
}

/** A turn follows `text`: it is no command, and no line for the agent's own shell. */
function startsATurn(harness: string, text: string): boolean {
  const first = text.trimStart().charAt(0);
  return first !== "/" && !(first === "!" && harnessCaps(harness).bangShell);
}

export interface SentMessage {
  harness: string;
  text: string;
  /** The row of the terminal's session when the message was sent. */
  before: TurnFacts | undefined;
  /** That row now. */
  row(): TurnFacts | undefined;
  /** Call `changed` whenever the rows may have changed; returns what ends that. */
  listen(changed: () => void): () => void;
  say(sentence: string): void;
  /** The sentence that was said does not hold any more. */
  unsay(): void;
}

const watches = new Map<string, () => void>();

/** What was said, or would be, about the message sent to terminal `termId` before is over. */
export function forgetSent(termId: string): void {
  watches.get(termId)?.();
}

/**
 * A message with its Enter went to terminal `termId`. It goes on also when whoever sent it left the page, until
 * the turn starts or another message is sent.
 */
export function watchSent(termId: string, sent: SentMessage): void {
  forgetSent(termId);
  const { before } = sent;
  if (before === undefined || before.blocked || (before.state !== "waiting" && before.state !== "cold")) return;
  if (!startsATurn(sent.harness, sent.text)) return;

  let said = false;
  let over = false;
  let unlisten: (() => void) | null = null;
  const end = (): void => {
    if (over) return;
    over = true;
    clearTimeout(timer);
    unlisten?.();
    watches.delete(termId);
    if (said) sent.unsay();
  };
  const look = (): void => {
    const now = sent.row();
    // Another session, or none: nothing is known of this message any more.
    if (now === undefined || now.session_id !== before.session_id) return end();
    // A turn, a question, or any newer sign of life (a turn that is over already).
    if (now.blocked || now.state === "working" || now.state === "stalled" || now.since_unix > before.since_unix) end();
  };
  const timer = setTimeout(() => {
    look();
    if (over) return;
    said = true;
    sent.say(notTaken(sent.harness));
  }, TAKEN_WAIT_MS);
  watches.set(termId, end);
  unlisten = sent.listen(look);
  look();
  if (over) unlisten();
}
