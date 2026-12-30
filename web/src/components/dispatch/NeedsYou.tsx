// DISP14 — the Needs-you section: every act waiting on the operator, oldest
// first, with the FULL scrubbed text on screen before Approve is possible.
// DISP31 — each one is a consent CARD: who wants to do what to whom, the text
// as stored, how long is left, and one tap per message (Approve, Edit then
// Approve, Deny). There is no "approve all": every message into a session
// needs its own tap.

import { useState } from "react";
import { decidePerm, type DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { relativeAge } from "../../lib/time";
import {
  isExpiredLocally,
  isPermission,
  isPermProposal,
  leftText,
  resumeCostText,
  ruleFormFromPerm,
  secondsLeft,
  targetText,
  type RuleForm,
} from "../../lib/dispatchBoard";
import { KeysCard } from "./KeysCard";
import { SenderChip } from "./SenderChip";
import type { KeysEntry } from "../../hooks/useKeysOffers";
import { ALLOW_ONCE, DENY } from "../../terminal/answer/answerModel";
import { factsOfRequest, isPlanReview } from "../../lib/permissionWords";
import { PermissionCard } from "../permission/PermissionCard";

export interface NeedsYouProps {
  acts: DispatchAct[];
  /** False when the caller cannot use the operator routes (terminal tier not admitted). */
  canAct: boolean;
  actions: DispatchActions;
  /** `text` is set only when the operator edited the message before approving. */
  onApprove: (id: string, text?: string) => void;
  onDeny: (id: string) => void;
  /** DISP43: "Always allow this for..." on a permission card hands the board a PRE-FILLED rule form (nothing is posted). */
  onAlwaysAllow?: (form: RuleForm, actId: string) => void;
  /** DISPRULEUI: the act whose "Always allow" draft just became a rule: its card says the rule answers FUTURE requests. */
  ruleMadeFor?: string;
  /** DISP45: blocked permission dialogs with no hook request, offered the keys fallback (empty or absent = none). */
  keys?: KeysEntry[];
  now?: number;
}

/** The kinds whose text the operator may rewrite before approving. */
const EDITABLE = new Set(["send", "reply", "start", "resume", "interrupt"]);

export interface CardProps {
  a: DispatchAct;
  canAct: boolean;
  actions: DispatchActions;
  onApprove: (id: string, text?: string) => void;
  onDeny: (id: string) => void;
  onAlwaysAllow?: (form: RuleForm, actId: string) => void;
  ruleMadeFor?: string;
  now: number;
}

/**
 * DISP42 - a permission request of a session, on the one card (PERMCARD, `permission/PermissionCard.tsx`), and one tap
 * for ONE call. Allow once and Deny go to the compare-and-set route with the tool and argument hash this card shows; a
 * bare approve does not exist for these. A deny may carry a short message the model reads, on every harness.
 * An omp plan review rides the same request: its argument is the plan title, Allow reads "Approve plan" (omp runs the
 * plan as written) and Deny reads "Keep planning" (omp stays in plan mode, and the message is the feedback it reads).
 */
function PermissionRequest({ a, canAct, actions, onAlwaysAllow, ruleMadeFor, now }: CardProps) {
  const [message, setMessage] = useState("");
  const [writing, setWriting] = useState(false);
  const key = `perm:${a.id}`;
  const busy = actions.busy(key);
  const err = actions.error(key);
  const ans = a.answers;
  const proposal = isPermProposal(a);
  const left = secondsLeft(a, now);
  const expired = isExpiredLocally(a, now);
  const off = !canAct || busy || expired || !ans;
  const planReview = isPlanReview(a);
  const allowLabel = planReview ? "Approve plan" : ALLOW_ONCE;
  const denyLabel = planReview ? "Keep planning" : DENY;
  const decide = (decision: "allow" | "deny") => {
    if (!ans) return;
    const words = decision === "deny" ? message.trim() || undefined : undefined;
    void actions.run(key, () => decidePerm(a.id, decision, ans.tool, ans.args_sha, words));
  };
  const prefill = ruleFormFromPerm(a);
  // DISPRULEUI: the reason a disabled "Always allow" gives sits directly under it, tied by aria-describedby.
  const alwaysWhyId = `perm-always-why-${a.id}`;
  const alwaysWhy = !prefill.ok ? prefill.why : !canAct ? "Read-only: the terminal tier is not admitted for you." : null;
  return (
    <li
      className={`kb-dispatch__need${expired ? " is-expired" : ""}`}
      data-testid="dispatch-needs-row"
      data-act-id={a.id}
      data-kind="permission"
    >
      <div className="kb-dispatch__need-head">
        <span className="kb-dispatch__id">{a.id}</span>
        {proposal && <SenderChip act={a} />}
        <span className="kb-dispatch__age">{relativeAge(a.at, now)}</span>
        {left !== null && (
          <span
            className={`kb-dispatch__left${expired ? " is-expired" : ""}`}
            data-testid="dispatch-needs-left"
            title="The consent window is five minutes; after that the request expires and the native dialog is the only way."
          >
            {expired ? "expired" : `expires in ${leftText(left)}`}
          </span>
        )}
      </div>
      {proposal && (
        <p className="kb-dispatch__warn" role="note" data-testid="dispatch-perm-proposal">
          {a.actor.id || "An agent"} proposes you {a.body?.scrubbed === "deny" ? "deny" : "allow"} {a.parent}. It is only
          a suggestion: nothing happens until you tap.
        </p>
      )}
      <PermissionCard
        facts={factsOfRequest(a)}
        text={{ testId: "dispatch-perm-args", label: `Argument of ${a.id}` }}
        warn={a.consent_note ? { testId: "dispatch-needs-note", text: a.consent_note } : undefined}
        answers={[
          {
            id: "allow",
            testId: "dispatch-perm-allow",
            label: allowLabel,
            aria: `${allowLabel} ${a.id}`,
            place: "allow",
            off: off || a.text_redacted === true,
            press: () => decide("allow"),
          },
          {
            id: "deny",
            testId: "dispatch-perm-deny",
            label: denyLabel,
            aria: `${denyLabel} ${a.id}`,
            place: "deny",
            off,
            press: () => decide("deny"),
          },
        ]}
      >
        {err && (
          <p className="kb-dispatch__err" role="alert" data-testid="dispatch-needs-error">
            {err}
          </p>
        )}
        {ruleMadeFor === a.id && (
          <p className="kb-dispatch__hint kb-dispatch__rule-made" role="status" data-testid="dispatch-perm-rule-made">
            Rule created. It answers future matching requests. This request still needs Allow once or Deny.
          </p>
        )}
        {writing ? (
          <label className="kb-dispatch__hint">
            {planReview ? "Feedback for the model (optional, with Keep planning)" : "Message to the model (optional, with Deny)"}
            <input
              type="text"
              className="kb-dispatch__edit-text"
              data-testid="dispatch-perm-message"
              aria-label={`Message to the model for ${a.id}`}
              maxLength={200}
              value={message}
              disabled={off}
              onChange={(e) => setMessage(e.target.value)}
            />
          </label>
        ) : (
          <button
            type="button"
            className="kb-perm__fold"
            data-testid="dispatch-perm-message-open"
            disabled={off}
            aria-label={`Write a message for ${a.id}`}
            onClick={() => setWriting(true)}
          >
            {`Add a message to "${denyLabel}"`}
          </button>
        )}
        {onAlwaysAllow && !proposal && !planReview && (
          <div className="kb-dispatch__always">
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--quiet"
              data-testid="dispatch-perm-always"
              disabled={!canAct || !prefill.ok}
              aria-describedby={alwaysWhy ? alwaysWhyId : undefined}
              onClick={() => prefill.ok && onAlwaysAllow({ ...prefill.form }, a.id)}
              aria-label={`Always allow this for ${a.id}`}
            >
              Always allow this for...
            </button>
            {alwaysWhy && (
              <p className="kb-dispatch__hint" id={alwaysWhyId} data-testid="dispatch-perm-always-why">
                {alwaysWhy}
              </p>
            )}
          </div>
        )}
        <details className="kb-perm__more" data-testid="dispatch-perm-more">
          <summary>Details</summary>
          {ans && (
            <dl className="kb-dispatch__answers" data-testid="dispatch-needs-answers">
              <dt>Session</dt>
              <dd data-testid="dispatch-perm-session">{a.to?.session_id ?? "-"}</dd>
              <dt>Tool</dt>
              <dd data-testid="dispatch-perm-tool">{ans.tool}</dd>
              {a.to?.harness === "omp" && (
                <>
                  <dt>Harness</dt>
                  <dd data-testid="dispatch-perm-harness">{a.to.harness}</dd>
                </>
              )}
            </dl>
          )}
          {a.to?.harness === "omp" && (
            <p className="kb-dispatch__hint" data-testid="dispatch-perm-omp-note">
              Answers omp&apos;s own prompt. You can also answer in the terminal; the first answer wins.
            </p>
          )}
          <p className="kb-dispatch__hint" data-testid="dispatch-perm-hint">
            {planReview
              ? "The plan title as stored. The plan itself stays in the terminal. Approve plan runs it as written. Keep planning sends it back."
              : "Allow once covers this one call only. The question also stays in the terminal until you answer. A secret in the text is hidden."}
          </p>
        </details>
      </PermissionCard>
    </li>
  );
}

export function ConsentCard(props: CardProps) {
  return isPermission(props.a) ? <PermissionRequest {...props} /> : <GenericConsentCard {...props} />;
}

function GenericConsentCard({ a, canAct, actions, onApprove, onDeny, now }: CardProps) {
  const [editing, setEditing] = useState(false);
  const stored = a.body?.scrubbed ?? "";
  const [draft, setDraft] = useState(stored);
  const busy = actions.busy(`approve:${a.id}`) || actions.busy(`deny:${a.id}`);
  const err = actions.error(`approve:${a.id}`) ?? actions.error(`deny:${a.id}`);
  const lost = err?.startsWith("text-lost") === true;
  const ans = a.answers;
  const isStop = a.kind === "stop";
  const isInterrupt = a.kind === "interrupt";
  // An answer act carries its content in `answers`, not a body; a stop has no text at all.
  const reviewable = Boolean(stored) || Boolean(ans) || isStop;
  const left = secondsLeft(a, now);
  const expired = isExpiredLocally(a, now);
  const canEdit = EDITABLE.has(a.kind) && Boolean(stored);
  const off = !canAct || busy || expired;

  return (
    <li
      className={`kb-dispatch__need${expired ? " is-expired" : ""}`}
      data-testid="dispatch-needs-row"
      data-act-id={a.id}
    >
      <div className="kb-dispatch__need-head">
        <span className="kb-dispatch__id">{a.id}</span>
        <SenderChip act={a} />
        <span className="kb-dispatch__verb">{a.kind}</span>
        <span className="kb-dispatch__arrow" aria-hidden="true">
          to
        </span>
        <span className="kb-dispatch__target">{targetText(a)}</span>
        <span className="kb-dispatch__age">{relativeAge(a.at, now)}</span>
        {left !== null && (
          <span
            className={`kb-dispatch__left${expired ? " is-expired" : ""}`}
            data-testid="dispatch-needs-left"
            title="The consent window is five minutes; after that the act expires and nothing is delivered."
          >
            {expired ? "expired" : `expires in ${leftText(left)}`}
          </span>
        )}
      </div>
      {isInterrupt && (
        <p className="kb-dispatch__warn" role="note" data-testid="dispatch-needs-interrupt">
          This will STOP what the target is doing right now (its current turn), then deliver the message. Anything
          unsaved in that turn is lost.
        </p>
      )}
      {isStop && (
        <p className="kb-dispatch__hint" data-testid="dispatch-needs-stopof">
          Asks to stop {a.parent ?? "an act"}: it cancels that act if it was not delivered yet, otherwise it closes that
          session&apos;s chain. No key is sent and no terminal is killed.
        </p>
      )}
      {a.resume_cost && (
        <p className="kb-dispatch__hint" data-testid="dispatch-needs-resume-cost">
          {resumeCostText(a.resume_cost)}
        </p>
      )}
      {a.cwd && (
        <p className="kb-dispatch__hint" data-testid="dispatch-needs-cwd">
          Starts in <code>{a.cwd}</code>
        </p>
      )}
      {a.consent_note && (
        <p className="kb-dispatch__hint" data-testid="dispatch-needs-note">
          {a.consent_note}
        </p>
      )}
      {ans && (
        <dl className="kb-dispatch__answers" data-testid="dispatch-needs-answers">
          <dt>Tool</dt>
          <dd data-testid="dispatch-needs-tool">{ans.tool}</dd>
          {ans.question && (
            <>
              <dt>Question</dt>
              <dd data-testid="dispatch-needs-question">{ans.question}</dd>
            </>
          )}
        </dl>
      )}
      {!isStop && (
        <pre className="kb-dispatch__text" data-testid="dispatch-needs-text" tabIndex={0} aria-label={`Text of ${a.id}`}>
          {ans ? ans.args_scrubbed : stored || "(no text)"}
        </pre>
      )}
      {!isStop && (
        <p className="kb-dispatch__hint">
          {ans ? "Scrubbed arguments as stored." : `Scrubbed text as stored, ${a.body?.len ?? 0} bytes.`} Nothing is sent
          until you approve, and one tap releases this message only.
        </p>
      )}
      {editing && (
        <div className="kb-dispatch__edit" data-testid="dispatch-needs-edit">
          <textarea
            className="kb-dispatch__edit-text"
            aria-label={`Edited text of ${a.id}`}
            value={draft}
            rows={6}
            onChange={(e) => setDraft(e.target.value)}
          />
          <p className="kb-dispatch__hint">
            The target gets your text, with a marker line that names the original sender and says it was edited by the
            operator.
          </p>
          <div className="kb-dispatch__btns">
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--approve"
              disabled={off || draft.trim() === ""}
              onClick={() => onApprove(a.id, draft)}
              aria-label={`Approve edited ${a.id}`}
            >
              Approve edited
            </button>
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--quiet"
              onClick={() => {
                setEditing(false);
                setDraft(stored);
              }}
              aria-label={`Cancel edit of ${a.id}`}
            >
              Cancel edit
            </button>
          </div>
        </div>
      )}
      {!editing && (
        <div className="kb-dispatch__btns">
          <button
            type="button"
            className="kb-dispatch__btn kb-dispatch__btn--approve"
            disabled={off || !reviewable || lost || a.text_redacted}
            onClick={() => onApprove(a.id)}
            aria-label={`Approve ${a.id}`}
          >
            Approve
          </button>
          {canEdit && (
            <button
              type="button"
              className="kb-dispatch__btn"
              disabled={off}
              onClick={() => setEditing(true)}
              aria-label={`Edit ${a.id}`}
            >
              Edit
            </button>
          )}
          <button
            type="button"
            className="kb-dispatch__btn"
            disabled={!canAct || busy}
            onClick={() => onDeny(a.id)}
            aria-label={`Deny ${a.id}`}
          >
            Deny
          </button>
        </div>
      )}
      {lost && (
        <p className="kb-dispatch__err" role="alert" data-testid="dispatch-needs-lost">
          The text of this act was only held in memory and is gone (the daemon restarted). Deny it, or edit it and
          approve your own words.
        </p>
      )}
      {err && !lost && (
        <p className="kb-dispatch__err" role="alert" data-testid="dispatch-needs-error">
          {err}
        </p>
      )}
    </li>
  );
}

export function NeedsYou({ acts, canAct, actions, onApprove, onDeny, onAlwaysAllow, ruleMadeFor, keys, now }: NeedsYouProps) {
  const tick = now ?? Date.now();
  return (
    <section className="kb-dispatch__needs" aria-labelledby="kb-dispatch-needs-h" data-testid="dispatch-needs">
      <h2 id="kb-dispatch-needs-h" className="kb-dispatch__h2">
        Needs you <span className="kb-dispatch__count">{acts.length + (keys?.length ?? 0)}</span>
      </h2>
      {acts.length === 0 && (keys?.length ?? 0) === 0 ? (
        <p className="kb-dispatch__quiet" data-testid="dispatch-needs-empty">
          Nothing is waiting for you.
        </p>
      ) : (
        <ul className="kb-dispatch__needs-list">
          {acts.map((a) => (
            <ConsentCard
              key={a.id}
              a={a}
              canAct={canAct}
              actions={actions}
              onApprove={onApprove}
              onDeny={onDeny}
              onAlwaysAllow={onAlwaysAllow}
              ruleMadeFor={ruleMadeFor}
              now={tick}
            />
          ))}
          {keys?.map((k) => (
            <KeysCard
              key={`keys:${k.offer.session_id}`}
              offer={k.offer}
              name={k.name}
              summary={k.summary}
              row={k.row}
              canAct={canAct}
              actions={actions}
            />
          ))}
        </ul>
      )}
    </section>
  );
}

export default NeedsYou;
