// PERMCARD - the permission question of a terminal, on the one card (`components/permission/PermissionCard.tsx`), for
// its row, its hover card, the conversation view and the phone's dock. Two ways to answer, never both at once:
//
//   * the Dispatch board has the request: the whole argument is known, and the answer is the board's own
//     compare-and-set on the tool and the hash that this card shows (`decidePerm`);
//   * it has none: the prompt is read off the screen and answered with its key (`useAnswer`).
//
// Either way a press answers the question on the card or nothing, and the card says so.

import { useLayoutEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { cardGone, decidePerm, questionChanged, CHANGED_COPY, type DispatchAct } from "../../api/dispatch";
import { queryClient } from "../../api/queryClient";
import type { LiveStatusRow } from "../../api/sessions";
import { FOLD_SCREEN, PermissionCard, type BindPress, type PermissionAnswer } from "../../components/permission/PermissionCard";
import { useDispatchActions } from "../../hooks/useDispatchActions";
import { factsOfRequest, factsOfRow, isPlanReview } from "../../lib/permissionWords";
import { toast } from "../../lib/toast";
import { UNSURE_COPY, askFacts } from "../asks";
import { ANSWERED_UNSENT, CARD_CLOSED } from "../needs/askFacts";
import { stillAsks } from "../needs/useAskJump";
import { targetsMoved, targetsSettled } from "../pressGuards";
import { ALLOW_ONCE, DENY, permissionKeys } from "./answerModel";
import type { Answer } from "./useAnswer";

export interface PermissionPlace {
  /** The test ids of the place: `<ids>-<key>` for an answer. */
  ids: string;
  /** Named with every answer where more than one terminal can ask at once. */
  title?: string;
  tabIndex?: number;
  bind?: BindPress;
  box?: (answers: ReactNode) => ReactNode;
  saysId?: string;
  saysTestId?: string;
  saysRole?: "status";
  textId?: string;
  textTestId: string;
}

export const OMP_MORE_HOW = "omp has more answers: the arrows move its mark, and the marked one shows here.";
export const BOARD_MORE_HOW = "Other answers are in the terminal.";
const SENT = "Answer sent.";

const spoken = (words: string, title: string | undefined): string => (title === undefined ? words : `${words}, ${title}`);
const unsureOf = (live: LiveStatusRow): string | undefined => (askFacts(live).unsure ? `${UNSURE_COPY}.` : undefined);

/** Answered with a key of the prompt on the screen. */
export function KeyPermission({ live, harness, answer, readOut, ...at }: PermissionPlace & { live: LiveStatusRow; harness: string; answer: Answer; readOut: boolean }): ReactElement {
  const seen = answer.said.length > 0;
  const keys = permissionKeys([...answer.keys, ...answer.more], seen);
  const answers: PermissionAnswer[] = keys.map(({ key, label, place }) => ({
    id: key.id,
    testId: `${at.ids}-${key.id}`,
    label: key.icon === "ArrowUp" ? <Icon.ArrowUp aria-hidden="true" /> : key.icon === "ArrowDown" ? <Icon.ArrowDown aria-hidden="true" /> : label,
    aria: spoken(label, at.title),
    place,
    off: answer.off,
    // The button that was pressed keeps the keyboard.
    soft: true,
    press: () => answer.press(key),
  }));
  return (
    <PermissionCard
      facts={factsOfRow(live, harness, answer.said)}
      answers={answers}
      text={{ testId: at.textTestId, id: at.textId, max: FOLD_SCREEN, live: readOut && answer.whole }}
      saysId={at.saysId}
      saysTestId={at.saysTestId}
      saysRole={at.saysRole}
      unsure={unsureOf(live)}
      how={keys.some((k) => k.place === "move") ? OMP_MORE_HOW : undefined}
      tabIndex={at.tabIndex}
      bind={at.bind}
      box={at.box}
    />
  );
}

/** Answered on the Dispatch board, from here. */
export function BoardPermission({ act, live, onSent, ...at }: PermissionPlace & { act: DispatchAct; live: LiveStatusRow; onSent?: () => void }): ReactElement {
  const actions = useDispatchActions();
  const key = `perm:${act.id}`;
  const [said, setSaid] = useState({ id: "", text: "" });
  // Kept when another request takes this one's place, if that is what it tells of: the old one was pressed.
  const note = said.id === act.id || said.text === CHANGED_COPY ? said.text : "";
  const asking = useRef(live);
  asking.current = live;
  useLayoutEffect(() => {
    targetsMoved();
    return targetsMoved;
  }, [act.id]);

  const busy = actions.busy(key);
  const plan = isPlanReview(act);
  const decide = (decision: "allow" | "deny"): void => {
    const { answers } = act;
    if (answers === undefined || busy || note === SENT || !targetsSettled()) return;
    const setNote = (text: string): void => setSaid({ id: act.id, text });
    setNote("");
    void actions.run(key, async () => {
      try {
        await decidePerm(act.id, decision, answers.tool, answers.args_sha);
        setNote(SENT);
        onSent?.();
      } catch (e) {
        const gone = cardGone(e);
        if (questionChanged(e)) setNote(CHANGED_COPY);
        else if (gone !== null) {
          // A card that is over does not mean that the question is: its hook may have left it to the terminal.
          const { term, session_id } = asking.current;
          const stands = gone !== "answered" && (await stillAsks(queryClient, term ?? "", session_id));
          setNote(stands ? CARD_CLOSED : ANSWERED_UNSENT);
          toast.info(stands ? CARD_CLOSED : ANSWERED_UNSENT);
        }
        throw e;
      }
    });
  };
  const button = (place: "allow" | "deny", label: string): PermissionAnswer => ({
    id: place,
    testId: `${at.ids}-${place === "allow" ? "allow" : "deny"}`,
    label,
    aria: spoken(label, at.title),
    place,
    off: busy || note === SENT || (place === "allow" && act.text_redacted === true),
    soft: true,
    press: () => {
      if (place === "deny" || act.text_redacted !== true) decide(place);
    },
  });
  return (
    <PermissionCard
      facts={factsOfRequest(act)}
      answers={[button("allow", plan ? "Approve plan" : ALLOW_ONCE), button("deny", plan ? "Keep planning" : DENY)]}
      text={{ testId: at.textTestId, id: at.textId }}
      saysId={at.saysId}
      saysTestId={at.saysTestId}
      saysRole={at.saysRole}
      unsure={unsureOf(live)}
      warn={act.consent_note !== undefined ? { testId: "perm-consent", text: act.consent_note } : undefined}
      how={BOARD_MORE_HOW}
      tabIndex={at.tabIndex}
      bind={at.bind}
      box={at.box}
    >
      <p className="kb-perm__note" role="status" data-testid={`${at.ids}-note`}>
        {busy ? "Sending\u2026" : note !== "" ? note : (actions.error(key) ?? "")}
      </p>
    </PermissionCard>
  );
}
