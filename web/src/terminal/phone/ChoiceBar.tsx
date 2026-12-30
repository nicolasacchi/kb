// T18 — the choice bar: answers for a session that is waiting on the operator.
//
// Visible ONLY while the bound session is blocked, and "blocked" is the live
// row's word (the shared live-sessions query: no new query, no new SSE kind) —
// never read off the terminal's bytes here. A question answered from the bar
// takes the bar with it at once (`lib/answeredHere.ts`); what moves under the
// finger then takes no press (`targetsMoved`, in `useAnswer`). Hidden means it renders
// nothing at all, so it takes no layout. The AUTHORITATIVE check is on the
// server (`enter` refuses 409 while blocked); here Enter is a KEY, because
// answering a blocked dialog IS pressing Enter.
//
// OMPKEYS: what a button sends comes from the pure per-harness map (`choiceKeys.ts`); a harness/kind pair that
// was never observed renders the options as read-only text, with the way to the Dispatch page while that one answers.
//
// How an answer goes is the list's (`answer/useAnswer.ts`): it names the prompt the daemon read off the screen, and
// goes only while that prompt is still there. Where the daemon sees none there is no answer key, and the bar says
// so: the terminal is right above it, and the key bar below has every key.
//
// PHUI-TERM: ONE 52 px row (a 2 px warn rule, a one-line caption that ellipsizes, the 44 px keys). A truncated
// caption stays whole in the DOM and is the group's accessible description, so nothing is lost to the ellipsis.

//
// PERMCARD: a permission question is not one row: it is the one card (`answer/PermissionAsk.tsx`), whole, and it
// scrolls inside the room it has. Answered on the board while that has the request, else with the prompt's keys.

import { useId, useState } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useBoardPermission, useDispatchHolds } from "../../hooks/useDispatch";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import type { DispatchAct } from "../../api/dispatch";
import type { LiveStatusRow } from "../../api/sessions";
import { UNSURE_COPY, askFacts } from "../asks";
import { isDigit } from "../answer/answerModel";
import { BoardPermission, KeyPermission, type PermissionPlace } from "../answer/PermissionAsk";
import { LOOK_LABEL, useAnswer } from "../answer/useAnswer";
import { asksPermission } from "../needs/needsYou";
import { choiceKeysFor, requestKey, type ChoiceButton } from "./choiceKeys";
import type { Drive } from "./driveApi";
import { useTapPress } from "./useTapPress";

export interface ChoiceBarProps {
  drive: Drive;
  /** A choice pick went to the session. */
  onTyped?: () => void;
}

export function ChoiceBar({ drive, onTyped }: ChoiceBarProps) {
  const { rows } = useLiveSessions();
  const row = rows.find((r) => r.term === drive.termId && r.blocked);
  if (row === undefined) return null;
  return asksPermission(row) ? <Permission drive={drive} row={row} onTyped={onTyped} /> : <Bar drive={drive} row={row} onTyped={onTyped} />;
}

const CARD_IDS = "kb-drive-choice";

function Permission({ drive, row, onTyped }: ChoiceBarProps & { row: LiveStatusRow }) {
  const board = useBoardPermission(row);
  const saysId = useId();
  // Read-only where the board does not have it and nobody ever saw how this program takes its answer.
  const mode = board === null && choiceKeysFor(drive.harness, row.request).mode === "readonly" ? "readonly" : "keys";
  if (mode === "readonly") return <Bar drive={drive} row={row} onTyped={onTyped} />;
  // The card scrolls: it answers on a tap, never on contact.
  const at: PermissionPlace = { ids: CARD_IDS, tabIndex: -1, saysId, saysTestId: `${CARD_IDS}-caption`, saysRole: "status", textTestId: `${CARD_IDS}-text` };
  return (
    <div className="kb-drive__choice" data-card="permission" data-testid="kb-drive-choicebar" data-mode="keys" role="group" aria-label="Answer the prompt" aria-describedby={saysId}>
      {board !== null ? <OnBoard act={board} live={row} at={at} onSent={onTyped} /> : <ByKeys drive={drive} row={row} at={at} onTyped={onTyped} />}
    </div>
  );
}

function OnBoard({ act, live, at, onSent }: { act: DispatchAct; live: LiveStatusRow; at: PermissionPlace; onSent?: () => void }) {
  const tap = useTapPress();
  return <BoardPermission act={act} live={live} onSent={onSent} {...at} bind={tap} />;
}

function ByKeys({ drive, row, at, onTyped }: ChoiceBarProps & { row: LiveStatusRow; at: PermissionPlace }) {
  const answer = useAnswer(drive, { live: row, key: requestKey(row) }, onTyped);
  const tap = useTapPress();
  return (
    <>
      <KeyPermission live={row} harness={drive.harness} answer={answer} readOut {...at} bind={tap} />
      <p className="kb-drive__choice-hint" role="status" data-testid="kb-drive-choice-hint">
        {answer.note}
      </p>
      {answer.look !== null ? (
        <button type="button" tabIndex={-1} className="kb-drive__key kb-drive__key--choice" data-testid="kb-drive-choice-look" {...tap("look", answer.look)}>
          {LOOK_LABEL}
        </button>
      ) : null}
    </>
  );
}

/** Where a prompt without keys is answered: on the Dispatch page while it waits there, else as `hint` says. */
function Elsewhere({ sid, hint }: { sid: string; hint: string }) {
  const held = useDispatchHolds(sid) === true;
  return (
    <p className="kb-drive__choice-hint" data-testid="kb-drive-choice-hint">
      {held ? (
        <span>
          This waits on the <Link to="/dispatch">Dispatch page</Link>
        </span>
      ) : (
        hint
      )}
    </p>
  );
}

function Bar({ drive, row, onTyped }: ChoiceBarProps & { row: LiveStatusRow }) {
  const [more, setMore] = useState(false);
  const captionId = useId();
  const answer = useAnswer(drive, { live: row, key: requestKey(row) }, onTyped);
  const { plan, keys } = answer;
  // The keys scroll sideways: they answer on a tap, never on contact.
  const tap = useTapPress();

  const icons = { ArrowUp: Icon.ArrowUp, ArrowDown: Icon.ArrowDown } as const;
  const btn = (b: ChoiceButton) => {
    const G = b.icon === "ArrowUp" || b.icon === "ArrowDown" ? icons[b.icon] : null;
    return (
      <button
        key={b.id}
        type="button"
        tabIndex={-1}
        className="kb-drive__key kb-drive__key--choice"
        data-testid={`kb-drive-choice-${b.id}`}
        aria-disabled={answer.off}
        aria-label={b.aria}
        title={b.aria}
        {...tap(b.id, () => answer.press(b))}
      >
        {G ? <G aria-hidden="true" /> : b.label}
      </button>
    );
  };

  const waitingOn = row.blocked_tool ?? row.detail_reason ?? "a prompt";
  const optionList = (options: string[]) =>
    options.length === 0 ? null : (
      <ol className="kb-drive__choice-options" data-testid="kb-drive-choice-options" aria-label="Options">
        {options.map((o, i) => (
          <li key={`${i}-${o}`}>{o}</li>
        ))}
      </ol>
    );

  // The digits (and 5-9 behind the disclosure) lead; the rest follow, the same order the bar always had.
  const lead = keys.filter(isDigit);
  const rest = keys.filter((b) => !isDigit(b));
  return (
    <div
      className="kb-drive__choice"
      data-testid="kb-drive-choicebar"
      data-mode={plan.mode}
      role="group"
      aria-label="Answer the prompt"
      aria-describedby={captionId}
    >
      <div id={captionId} className="kb-drive__choice-caption" data-testid="kb-drive-choice-caption" role="status">
        {answer.busy ? answer.note : `${askFacts(row).unsure ? UNSURE_COPY : "Waiting on you"}: ${waitingOn}`}
      </div>
      {plan.mode === "keys" ? (
        <>
          <div className="kb-drive__keys">
            {lead.map(btn)}
            {more ? answer.more.map(btn) : null}
            {answer.more.length > 0 ? (
              <button
                type="button"
                tabIndex={-1}
                className="kb-drive__key"
                data-testid="kb-drive-choice-more"
                aria-expanded={more}
                aria-label={more ? "Fewer choices" : "More choices"}
                title={more ? "Fewer choices" : "More choices"}
                {...tap("more", () => setMore((v) => !v))}
              >
                {more ? <Icon.Minus aria-hidden="true" /> : "5-9"}
              </button>
            ) : null}
            {rest.map(btn)}
          </div>
          {optionList(answer.options)}
          {answer.how !== "" ? (
            <p className="kb-drive__choice-how" data-testid="kb-drive-choice-how">
              {answer.how}
            </p>
          ) : null}
          {!answer.busy && answer.note !== "" ? (
            <p className="kb-drive__choice-hint" data-testid="kb-drive-choice-hint">
              {answer.note}
            </p>
          ) : null}
          {answer.look !== null ? (
            <button type="button" tabIndex={-1} className="kb-drive__key kb-drive__key--choice" data-testid="kb-drive-choice-look" {...tap("look", answer.look)}>
              {LOOK_LABEL}
            </button>
          ) : null}
        </>
      ) : (
        <div className="kb-drive__choice-readonly" data-testid="kb-drive-choice-readonly">
          {optionList(plan.options)}
          <Elsewhere sid={row.session_id} hint={plan.hint} />
        </div>
      )}
    </div>
  );
}
