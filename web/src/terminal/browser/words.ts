// The sentences of the browser view. Who drives, why there is none, and what a question must say to get its button.

import type { TermBrowserField } from "../../api/generated/TermBrowserField";
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";

export const LOGIN_NOTE = "After this the agent can act here in your name.";
export const OPEN_LABEL = "Open the browser";

/** One sentence: who drives. `here`: the person does it in this view. */
export function whoWords(state: TermBrowserStatus["state"], here: boolean): string {
  switch (state) {
    case "none":
      return "The agent has no page open.";
    case "idle":
      return "The agent is not using it now.";
    case "agent":
      return "The agent is using it.";
    case "person":
      return here ? "You are using it. The agent waits." : "You are using it in another place.";
    case "gone":
      return "The browser stopped.";
    default:
      // A state of a newer runner.
      return "The browser is open.";
  }
}

const SETUP: Partial<Record<TermBrowserStatus["setup"], string>> = {
  off: "The browser is switched off on this machine.",
  "no-browser": "No Chromium was found on this machine.",
  "no-sandbox": "Chromium cannot protect itself on this machine, so kb does not start it.",
  "old-terminal": "This terminal was started before the browser was switched on. Restart it.",
};

/** What stands in the place of the picture; null while there is one to wait for. */
export function emptyWords(s: TermBrowserStatus): { title: string; reason: string } | null {
  if (s.state === "gone") {
    const why = s.gone === "memory" ? "It took too much memory. " : s.gone === "not-started" ? "It could not start. " : "";
    return { title: "The browser stopped.", reason: `${why}The agent can open a page again.` };
  }
  if (s.state !== "none") return null;
  const why = SETUP[s.setup];
  return why === undefined ? { title: "No page is open.", reason: "When the agent opens one, you see it here." } : { title: "There is no browser here.", reason: why };
}

export interface FieldLook {
  /** Dots instead of letters. */
  masked: boolean;
  inputMode: "text" | "email" | "tel" | "decimal" | "url";
  label: string;
}

/** How kb's field is for the field of the page. `unsure`: another one may have the focus by now, on a page with a login. */
export function fieldLook(field: TermBrowserField | null, unsure: boolean, phone: boolean): FieldLook {
  const kind = field?.kind ?? "none";
  const of = (label: string, inputMode: FieldLook["inputMode"] = "text", masked = unsure): FieldLook => ({ masked, inputMode, label });
  switch (kind) {
    case "none":
      return of(phone ? "Tap a field in the page first" : "Click a field in the page first");
    case "password":
      return of("Password", "text", true);
    case "code":
      return of("Code", "text", true);
    case "email":
      return of("E-mail", "email");
    case "tel":
      return of("Phone number", "tel");
    case "number":
      return of("Number", "decimal");
    case "url":
      return of("Address", "url");
    default:
      return of("Type here");
  }
}

/** A question that is about the browser says so in these words (the skill of the agent names them). */
export function asksForBrowser(text: string | null | undefined): boolean {
  return text !== null && text !== undefined && /\bkb browser\b/i.test(text);
}
