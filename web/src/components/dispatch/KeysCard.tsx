// DISP45 — the keys-fallback card: a session is blocked on a permission dialog and NO hook request exists for it, so
// the only way to answer from here is one key typed into its terminal. The card shows the session, the tool and the
// scrubbed one-line summary the registry holds, and two buttons. Allow once and Deny send the offer back VERBATIM
// (the daemon computed its tool, hash and block instant and compares them twice); this file never derives any of it.
// With no key map for the harness, version or tool the buttons are absent and a caption says why.

import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { answerKeys, type KeysOffer } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";

export interface KeysCardProps {
  offer: KeysOffer;
  /** The row's display name, and the scrubbed request summary the live registry holds. */
  name?: string;
  summary?: string;
  /** False when the caller cannot use the operator routes (terminal tier not admitted). */
  canAct: boolean;
  actions: DispatchActions;
}

/** Both labels are present exactly when the daemon found a key map and nothing answered this block yet. */
export function KeysCard({ offer, name, summary, canAct, actions }: KeysCardProps) {
  const key = `keys:${offer.session_id}`;
  const busy = actions.busy(key);
  const err = actions.error(key);
  const qc = useQueryClient();
  const [answered, setAnswered] = useState<"allow" | "deny" | null>(null);
  const canKey = offer.why === undefined && offer.allow_label !== undefined && offer.deny_label !== undefined;
  const off = !canAct || busy || answered !== null;
  const tap = (decision: "allow" | "deny") => {
    void actions.run(key, async () => {
      try {
        await answerKeys(decision, offer);
        setAnswered(decision);
      } catch (e) {
        // A refusal (stale dialog, already answered) means the cached offer is out of date: re-read it.
        void qc.invalidateQueries({ queryKey: ["dispatch", "keys-offer"] });
        throw e;
      }
    });
  };
  const who = name ?? offer.session_id;
  return (
    <li
      className="kb-dispatch__need"
      data-testid="dispatch-keys-card"
      data-session-id={offer.session_id}
      data-kind="keys"
    >
      <div className="kb-dispatch__need-head">
        <span className="kb-dispatch__target">{who}</span>
        <span className="kb-dispatch__verb">is blocked on a permission</span>
        <span className="kb-dispatch__arrow" aria-hidden="true">
          for
        </span>
        <span className="kb-dispatch__target" data-testid="dispatch-keys-tool">
          {offer.tool}
        </span>
      </div>
      {summary !== undefined && summary !== "" && (
        <pre className="kb-dispatch__text" data-testid="dispatch-keys-summary" tabIndex={0} aria-label={`Request of ${who}`}>
          {summary}
        </pre>
      )}
      {offer.consent_note && (
        <p className="kb-dispatch__warn" role="note" data-testid="dispatch-keys-note">
          {offer.consent_note}
        </p>
      )}
      {canKey ? (
        <>
          <p className="kb-dispatch__hint">
            No hook request exists for this dialog, so an answer is typed into the terminal: Allow once presses the
            dialog&apos;s plain Yes, Deny presses Esc. {offer.deny_note}
          </p>
          <div className="kb-dispatch__btns">
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--approve"
              data-testid="dispatch-keys-allow"
              disabled={off || offer.text_redacted}
              onClick={() => tap("allow")}
              aria-label={`${offer.allow_label} for ${who} by key`}
            >
              {offer.allow_label}
            </button>
            <button
              type="button"
              className="kb-dispatch__btn"
              data-testid="dispatch-keys-deny"
              disabled={off}
              onClick={() => tap("deny")}
              aria-label={`${offer.deny_label} for ${who} by key`}
            >
              {offer.deny_label}
            </button>
          </div>
        </>
      ) : (
        <p className="kb-dispatch__hint" data-testid="dispatch-keys-why">
          {offer.why ?? "No key map for this dialog."} Answer it in the terminal.
        </p>
      )}
      {busy && (
        <p className="kb-dispatch__hint" role="status" data-testid="dispatch-keys-state">
          Sending...
        </p>
      )}
      {answered !== null && (
        <p className="kb-dispatch__hint" role="status" data-testid="dispatch-keys-state">
          Answered ({answered === "allow" ? "allow once" : "deny"}). The card leaves when the session unblocks.
        </p>
      )}
      {err && (
        <p className="kb-dispatch__err" role="alert" data-testid="dispatch-keys-error">
          {err}
        </p>
      )}
    </li>
  );
}

export default KeysCard;
