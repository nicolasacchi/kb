// A message that needs the terminal, written where no terminal is on show: under a conversation shown alone, or in
// a card of the To review page. The host opens the terminal and says why (`openedWith`), and the text is left in
// its prompt, not entered (`leaveInPrompt`). A `/model` may open a menu, which an Enter nobody sees would answer.

import { toast } from "../../lib/toast";
import { tellOnce } from "../inputLine";
import { saveDraft } from "./Composer";
import { DriveError, sendText, type Drive } from "./driveApi";

/** Something was not sent to the terminal: say why. */
export function sendFailed(e: unknown): void {
  if (tellOnce(e)) toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
}

/** Said when a text needs the terminal: the terminal opens with it in the prompt, not entered. */
export function openedWith(text: string): string {
  const word = text.trim().split(/\s/, 1)[0];
  if (word.startsWith("/")) return `${word} may open a menu, so here is the terminal. Press Enter there to run it.`;
  if (word.startsWith("@")) return "A message that starts with @ needs the terminal. Press Enter there to send it.";
  return "No session is linked to this terminal now, so here is the terminal. Your message is in its prompt.";
}

/** Put `text` in the prompt of the terminal that opens. Should it not get there, it is a draft again. */
export function leaveInPrompt(drive: Drive, text: string): void {
  sendText(drive, text, { enter: false, toPrompt: true }).then(
    (r) => {
      if (r.kind === "declined") saveDraft(drive.termId, text);
    },
    (e: unknown) => {
      saveDraft(drive.termId, text);
      sendFailed(e);
    },
  );
}
