// DISP45 — the keys-fallback card: a session is blocked on a permission dialog and NO hook request exists for it, so
// the only way to answer from here is one key typed into its terminal. The card shows the session, the tool and the
// scrubbed one-line summary the registry holds, and two buttons. Allow once and Deny send the offer back VERBATIM
// (the daemon computed its tool, hash and block instant and compares them twice); this file never derives any of it.
// PERMCARD: it is the same card as everywhere (`permission/PermissionCard.tsx`).
// With no key map for the harness, version or tool the buttons are absent and a caption says why.

import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { answerKeys, type KeysOffer } from "../../api/dispatch";
import type { LiveStatusRow } from "../../api/sessions";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { factsOfRow } from "../../lib/permissionWords";
import { PermissionCard } from "../permission/PermissionCard";

export interface KeysCardProps {
  offer: KeysOffer;
  /** The row's display name, and the scrubbed request summary the live registry holds. */
  name?: string;
  summary?: string;
  /** The row that asks: its program, its folder and its helper. */
  row?: LiveStatusRow;
  /** False when the caller cannot use the operator routes (terminal tier not admitted). */
  canAct: boolean;
  actions: DispatchActions;
}

/** Both labels are present exactly when the daemon found a key map and nothing answered this block yet. */
export function KeysCard({ offer, name, summary, row, canAct, actions }: KeysCardProps) {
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
  // The offer names the tool that it answers; the line is the registry's.
  const request = { ...row?.request, kind: "permission" as const, tool: offer.tool, ...(summary !== undefined ? { summary } : {}) };
  const facts = factsOfRow({ ...row, blocked: true, request } as LiveStatusRow, row?.harness ?? "");
  return (
    <li
      className="kb-dispatch__need"
      data-testid="dispatch-keys-card"
      data-session-id={offer.session_id}
      data-kind="keys"
    >
      <div className="kb-dispatch__need-head">
        <span className="kb-dispatch__target">{who}</span>
      </div>
      <PermissionCard
        facts={facts}
        text={{ testId: "dispatch-keys-summary", label: `Request of ${who}` }}
        warn={offer.consent_note ? { testId: "dispatch-keys-note", text: offer.consent_note } : undefined}
        answers={
          canKey
            ? [
                {
                  id: "allow",
                  testId: "dispatch-keys-allow",
                  label: offer.allow_label,
                  aria: `${offer.allow_label} for ${who} by key`,
                  place: "allow",
                  off: off || offer.text_redacted === true,
                  press: () => tap("allow"),
                },
                {
                  id: "deny",
                  testId: "dispatch-keys-deny",
                  label: offer.deny_label,
                  aria: `${offer.deny_label} for ${who} by key`,
                  place: "deny",
                  off,
                  press: () => tap("deny"),
                },
              ]
            : []
        }
      >
        {canKey ? (
          <details className="kb-perm__more">
            <summary>Details</summary>
            <dl className="kb-dispatch__answers">
              <dt>Tool</dt>
              <dd data-testid="dispatch-keys-tool">{offer.tool}</dd>
            </dl>
            <p className="kb-dispatch__hint">
              No hook request exists for this dialog, so an answer is typed into the terminal: Allow once presses the
              dialog&apos;s plain Yes, Deny presses Esc. {offer.deny_note}
            </p>
          </details>
        ) : (
          <p className="kb-dispatch__hint" data-testid="dispatch-keys-why">
            {offer.why ?? "No key map for this dialog."} Answer it in the terminal.
          </p>
        )}
      </PermissionCard>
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
