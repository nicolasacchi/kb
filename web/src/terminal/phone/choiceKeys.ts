// OMPKEYS — the choice bar's per-harness key map. Pure: no React, no I/O.
//
// What a button sends depends on WHICH harness raised the prompt and WHAT it asked. Claude Code answers a
// numbered prompt with digits, y/n, Enter and Esc. omp does not: on omp 19.4.11 digits and `y` land in the
// composer, and only Enter (after Up or Down) and Esc answer a tool approval. A key is mapped here only for a
// (harness, request kind) pair that was observed; every other pair is `readonly` (the options as text and a hint
// to answer in the terminal), never a guessed key.
//
// An omp approval has no key for "Approve" or for "this session": Enter takes whichever option is marked, and
// which one that is, and which options there are, is known from the screen alone. Read in the source of omp
// 18.13.3 (not observed):
//  - the options are grants with a longer memory (some prompts), "Approve" ("Approve Once" beside grants), an
//    answer for the session (some prompts), "Deny". Without the session answer, Down+Enter is Deny;
//  - the marked line starts with `nav.cursor`: U+276F, U+F054 or `>`, by the symbol set;
//  - while the composer holds a draft, the mark is on Deny, Enter denies and sends the draft, and the arrows
//    edit the draft;
//  - Enter does nothing in the first 500 ms of the prompt.
// omp's question form (observed on 19.9.0): Up and Down move the mark and Enter takes the marked option; digits
// do nothing. After an answer omp folds that question and marks the next one; the last step marks Submit. An
// extension cannot answer it: omp has such a call for approvals and plan reviews alone.
// So Enter is offered with the words of the marked option and only while one is seen (`answerKeys` in
// `answer/answerModel.ts`), and the daemon looks at the prompt again before it writes the key.
//
// Not mapped, and why (observations still missing):
//  - omp approval under `tools.approvalKeys: strict`: Enter does nothing there, only Ctrl+Q approves, and Ctrl+Q
//    is not one of the relay's closed key names. The bar cannot see the setting, so Enter may do nothing.
//  - omp ask: which option is marked is on the screen only, so there is no per-option button; Esc on a clean
//    form is unobserved (a second Esc aborts the turn), so it is withheld.
//  - omp plan review: never tested. The Dispatch page answers it.
//  - any harness besides claude and omp: only those two raise blocked beats.

import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { LiveStatusRow } from "../../api/sessions";
import { CHOICE_ACTIONS, CHOICE_DIGITS_MORE, CHOICE_DIGITS_PRIMARY, type KeyIcon, type KeyName } from "./keys";

export interface ChoiceButton {
  /** The `data-testid` suffix (`kb-drive-choice-<id>`); a key name for the Claude buttons. */
  id: string;
  label: string;
  aria: string;
  icon?: KeyIcon;
  /** The key NAMES one press sends, in order, in ONE request. Never empty. */
  seq: readonly KeyName[];
}

export type ChoicePlan =
  | {
      mode: "keys";
      buttons: ChoiceButton[];
      /** Buttons behind the 5-9 disclosure (Claude only). */
      more: ChoiceButton[];
      /** The request's options as text beside the buttons (omp ask), never as buttons. */
      options: string[];
      /** How the options are answered, where the buttons do not say it by themselves. */
      how?: string;
    }
  | { mode: "readonly"; options: string[]; hint: string };

export const READONLY_HINT = "Answer this in the terminal";
export const OMP_QUESTION_HOW = "omp takes this answer by keys: move, then press the marked one.";

const one = (name: KeyName, label: string, aria: string, icon?: KeyIcon): ChoiceButton => ({
  id: name,
  label,
  aria,
  ...(icon ? { icon } : {}),
  seq: [name],
});

const MOVERS = {
  Up: one("Up", "", "Up", "ArrowUp"),
  Down: one("Down", "", "Down", "ArrowDown"),
  Enter: one("Enter", "", "Enter", "Enter"),
} as const;

/** From the constants of `keys.ts`. Its options are numbered, so Enter, Up and Down are not offered (`answerKeys`). */
function claudePlan(): ChoicePlan {
  return {
    mode: "keys",
    buttons: [
      ...CHOICE_DIGITS_PRIMARY.map((k) => one(k, k, `Choose ${k}`)),
      ...CHOICE_ACTIONS.map((a) => one(a.name, a.label, a.aria, a.icon)),
    ],
    more: CHOICE_DIGITS_MORE.map((k) => one(k, k, `Choose ${k}`)),
    options: [],
  };
}

function ompPermissionPlan(): ChoicePlan {
  return {
    mode: "keys",
    buttons: [
      { id: "deny", label: "Deny", aria: "Deny", seq: ["Esc"] },
      MOVERS.Up,
      MOVERS.Down,
      MOVERS.Enter,
    ],
    more: [],
    options: [],
  };
}

function ompQuestionPlan(request: BlockedRequest): ChoicePlan {
  return {
    mode: "keys",
    buttons: [MOVERS.Up, MOVERS.Down, MOVERS.Enter],
    more: [],
    options: [...(request.options ?? [])],
    how: OMP_QUESTION_HOW,
  };
}

/** The plan for a harness and the blocked request it raised (undefined = the beat carried none). */
export function choiceKeysFor(harness: string, request: BlockedRequest | undefined): ChoicePlan {
  if (harness === "claude") return claudePlan();
  if (harness === "omp" && request) {
    if (request.kind === "permission") return ompPermissionPlan();
    if (request.kind === "question") return ompQuestionPlan(request);
  }
  return { mode: "readonly", options: [...(request?.options ?? [])], hint: READONLY_HINT };
}

/**
 * What the bar was rendered from: the block's start plus every request field. Computed client-side from the
 * live-status row (the daemon's own fingerprint is not on the wire). It tells the page alone that another
 * question is reported; an answer names the prompt on the screen (`answer/useAnswer.ts`).
 */
export function requestKey(row: Pick<LiveStatusRow, "blocked" | "blocked_since_unix" | "request">): string {
  const r = row.request;
  return JSON.stringify([row.blocked_since_unix ?? null, r?.kind ?? null, r?.tool ?? null, r?.summary ?? null, r?.question ?? null, r?.options ?? null]);
}
