// QUOTE - put a text on a terminal's prompt, quoted, never with Enter. The one door: a selection in the conversation
// or in the terminal, a whole answer, a code block, the shortcut. The text goes the way of every other text for the
// prompt (`sendText`, in the terminal's one input line), or into the message field that stands for it. No text goes
// to a log.

import { toast } from "../../lib/toast";
import { takesLines } from "../harnessCaps";
import { tellOnce } from "../inputLine";
import { DriveError, sendText, type Drive } from "../phone/driveApi";
import { quotePlace } from "./quotePlace";
import { planQuote, planWhole, TOO_LONG_FOR_MESSAGE, TOO_LONG_TO_PUT, type QuotePlan, type QuoteAt } from "./quoteText";

export const NO_PROMPT = "Nothing can be written to this terminal now.";

/** A form a text takes on the prompt, and its name in what the person is told. */
interface Form {
  plan: (text: string, at: QuoteAt) => QuotePlan;
  what: string;
  tooLong: string;
}
const QUOTED: Form = { plan: planQuote, what: "quote", tooLong: TOO_LONG_FOR_MESSAGE };
const WHOLE: Form = { plan: planWhole, what: "message", tooLong: TOO_LONG_TO_PUT };

/** The texts on their way to each terminal. */
const flying = new Map<string, Set<string>>();

/**
 * Quote `text` on the prompt of `termId`. `accepted` runs once it is clear that it goes, before the keyboard moves:
 * the caller drops its selection there. False: refused, and the person was told why.
 */
export function quoteOnPrompt(termId: string, harness: string, text: string, accepted?: () => void): boolean {
  return onPrompt(QUOTED, termId, harness, text, accepted);
}

/** Put `text` there as it is, all its lines, by the same way and never with Enter: a message the person wrote before. */
export function putOnPrompt(termId: string, harness: string, text: string): boolean {
  return onPrompt(WHOLE, termId, harness, text);
}

function onPrompt(form: Form, termId: string, harness: string, text: string, accepted?: () => void): boolean {
  const field = quotePlace(termId, "field")?.() ?? null;
  const rowHasText = quotePlace(termId, "rowHasText");
  if (field === null && rowHasText === undefined) {
    toast.err(NO_PROMPT);
    return false;
  }
  const brackets = quotePlace(termId, "brackets")?.() ?? null;
  if (field !== null) {
    const plan = form.plan(text, { harness, brackets, lead: false, touches: false });
    // A message goes to the program in one paste.
    const refused = "refused" in plan ? plan.refused : plan.pastes.length > 1 ? form.tooLong : null;
    if (refused !== null || "refused" in plan) {
      toast.info(refused ?? NO_PROMPT);
      return false;
    }
    accepted?.();
    // Where a line break runs what stands before it, the message stays one line.
    field.quote(plan.pastes[0], !takesLines(harness, brackets));
    return true;
  }

  const onTheWay = flying.get(termId);
  // A second press: Claude Code would open the first quote's label instead of adding a copy.
  if (onTheWay?.has(text)) return true;
  // The screen does not show a quote yet that is on its way.
  const plan = form.plan(text, { harness, brackets, lead: onTheWay !== undefined || rowHasText?.() === true, touches: quotePlace(termId, "touches")?.() ?? false });
  if ("refused" in plan) {
    toast.info(plan.refused);
    return false;
  }
  accepted?.();
  quotePlace(termId, "focus")?.();
  void write(form, termId, harness, text, plan.pastes);
  return true;
}

async function write(form: Form, termId: string, harness: string, text: string, pastes: readonly string[]): Promise<void> {
  const mine = flying.get(termId) ?? new Set<string>();
  flying.set(termId, mine.add(text));
  const drive: Drive = { termId, harness, viewer: quotePlace(termId, "viewer")?.() ?? null, confirm: async () => false };
  // All at once: they stand one behind the other in the input line, with nothing typed meanwhile between them.
  const answers = await Promise.allSettled(pastes.map((p) => sendText(drive, p, { enter: false, toPrompt: true })));
  mine.delete(text);
  if (mine.size === 0 && flying.get(termId) === mine) flying.delete(termId);
  const bad = answers.findIndex((a) => a.status === "rejected" || a.value.kind !== "sent");
  if (bad === -1) {
    quotePlace(termId, "wrote")?.(pastes.join(""));
    return;
  }
  const first = answers[bad];
  const error: unknown = first.status === "rejected" ? first.reason : null;
  if (!tellOnce(error)) return;
  const why = error instanceof DriveError ? error.detail : "Could not reach the terminal";
  if (bad > 0) toast.err(`Only a part of the ${form.what} is on the prompt: ${why}`);
  else toast.err(`The ${form.what} is not on the prompt: ${why}`, { label: "Try again", onClick: () => void onPrompt(form, termId, harness, text) });
}
