// What goes to the agent, and what went. The exact text is shown before it goes and can be changed; it goes by the
// two ways a message to a terminal goes everywhere: now (`many/manyStore.ts` sendOne, where the daemon writes nothing
// while the agent asks something or somebody types there), or when the agent is done (`prompts/whenDone.ts`).
//
// A text that went, or may have gone, takes its comments with it under "Sent": sending twice is worse than looking.
// They can be taken back among the open ones, which takes nothing back from the agent.

import { useEffect, useRef, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { useNowTick } from "../../hooks/useNowTick";
import { timeAgo } from "../../lib/time";
import { copyTextOk } from "../convview/ConvText";
import { useSending } from "../drafts";
import { agentName } from "../harnessCaps";
import { isEndedRow } from "../hub/hubActions";
import type { HubRow } from "../hub/termHub";
import { canChoose, chosenNote, resultNote, stopReason } from "../many/manyModel";
import { sendOne } from "../many/manyStore";
import { WHEN_DONE_LABEL, inTurn, useHoldUntilDone } from "../prompts/whenDone";
import { finished, reviewText } from "./reviewText";
import { editMessage, keepSent, markSent, useKept, type Review, type SentHow, type SentReview } from "./reviewStore";

/** Why nothing can be sent to this terminal, or null when it can. */
export function sendOff(row: HubRow | null): string | null {
  if (row === null) return "This terminal is not in the list any more, so nothing can be sent to it. Your comments stay here, and you can copy the text.";
  if (isEndedRow(row)) return "This terminal is not running, so nothing can be sent to it. Your comments stay here, and you can copy the text.";
  if (!canChoose(row)) return "There is no agent in this terminal that could read a message. You can copy the text.";
  return null;
}

const HOW_WORDS: Readonly<Record<SentHow, string>> = {
  sent: "Sent.",
  waits: "It goes by itself when the agent is done. Until then it stands over the terminal, where you can stop it.",
  written: resultNote({ kind: "written" }),
  unknown: resultNote({ kind: "unknown" }),
};

function Sent({ termId, s, now }: { termId: string; s: SentReview; now: number }): ReactElement {
  const n = s.comments.length;
  return (
    <li className="kb-chgv__sent" data-testid="review-sent" data-how={s.how}>
      <p className="kb-chgv__where">
        {n === 1 ? "1 comment" : `${n} comments`}, {timeAgo(s.at, now)}. {HOW_WORDS[s.how]}
      </p>
      <details>
        <summary>Show the text</summary>
        <pre className="kb-chgv__quote">{s.text}</pre>
      </details>
      <div className="kb-chgv__acts">
        <button type="button" className="kb-chgv__btn" data-testid="review-sent-copy" onClick={() => void copyTextOk(s.text)}>
          Copy
        </button>
        <button
          type="button"
          className="kb-chgv__btn"
          data-testid="review-sent-keep"
          title="They are open comments again. What the agent got stays with it."
          onClick={() => keepSent(termId, s.id)}
        >
          Keep them
        </button>
      </div>
    </li>
  );
}

export interface SendPanelProps {
  termId: string;
  row: HubRow | null;
  review: Review;
  onClose: () => void;
}

export function SendPanel({ termId, row, review, onClose }: SendPanelProps): ReactElement {
  const now = useNowTick();
  const kept = useKept();
  const ready = finished(review.comments);
  const unsaved = review.comments.filter((c) => c.draft !== undefined).length;
  const built = reviewText(review.comments);
  const edited = review.message;
  const text = edited?.text ?? built;
  const [sending, setSending] = useSending(termId, "review");
  const [said, setSaid] = useState<string | null>(null);
  const head = useRef<HTMLHeadingElement>(null);
  const term = row?.term;
  const harness = term?.harness ?? "";
  const hold = useHoldUntilDone({ termId, harness, cwd: term?.cwd, project: term?.project_slug, live: row?.live, bracketPaste: term?.bracket_paste_flag ?? null });

  // The panel takes the keyboard as it opens; what had it gets it back from the view.
  useEffect(() => head.current?.focus(), []);

  const off = sendOff(row);
  const empty = ready.length === 0 || text.trim() === "";
  const send = async (way: "now" | "done"): Promise<void> => {
    if (sending || empty || off !== null || row === null) return;
    const body = text.trim();
    const stop = stopReason(body, [harness]);
    if (stop !== null) return setSaid(stop);
    if (way === "done" && hold === undefined) return;
    setSending(true);
    setSaid("Sending\u2026");
    try {
      let how: SentHow;
      if (way === "done" && hold !== undefined) {
        const why = await hold(body);
        if (why !== null) return setSaid(why);
        how = "waits";
      } else {
        const r = await sendOne(row, body);
        if (r.kind === "refused" || r.kind === "sending") return setSaid(`${resultNote(r)} Your comments are still here.`);
        how = r.kind;
      }
      markSent(termId, ready, body, how, Math.floor(Date.now() / 1000));
      setSaid(HOW_WORDS[how]);
      head.current?.focus();
    } finally {
      setSending(false);
    }
  };

  const note = row === null || off !== null ? null : chosenNote(row);
  const waitOff = hold !== undefined ? null : inTurn(row?.live) ? "kb knows no project for this folder, so a message cannot wait." : "The agent is not working now, so Send now does the same.";
  return (
    <aside className="kb-chgv__panel" aria-label="Send comments" data-testid="review-panel">
      <div className="kb-chgv__panelhead">
        <h2 className="kb-chgv__title" ref={head} tabIndex={-1}>
          {ready.length === 0 ? "Comments" : ready.length === 1 ? "Send 1 comment" : `Send ${ready.length} comments`}
        </h2>
        <IconBtn label="Close the comments" icon={<Icon.X aria-hidden="true" />} testId="review-panel-close" keys="Esc" className="kb-chgv__icon" onClick={onClose} />
      </div>
      {kept ? null : (
        <p className="kb-chgv__warn" role="status">
          This browser does not keep your comments: they are gone when you close or reload the page.
        </p>
      )}
      {ready.length === 0 ? (
        <p className="kb-chgv__quiet">Click the number of a line to write a comment. It stays in this browser until you send it.</p>
      ) : (
        <>
          <p className="kb-chgv__quiet">This is the text that goes to {harness === "" ? "the agent" : agentName(harness)}. You can change it.</p>
          <textarea
            className="kb-chgv__field kb-chgv__message"
            data-testid="review-message"
            aria-label="The message"
            value={text}
            readOnly={sending}
            onChange={(e) => editMessage(termId, edited?.of ?? built, e.target.value)}
          />
          {edited !== undefined ? (
            <p className="kb-chgv__quiet" data-testid="review-message-edited">
              {edited.of === built ? "You changed this text. " : "You changed this text, and your comments changed after that. "}
              <button type="button" className="kb-chgv__btn" data-testid="review-message-again" disabled={sending} onClick={() => editMessage(termId, built, built)}>
                Write it from the comments again
              </button>
            </p>
          ) : null}
        </>
      )}
      {unsaved > 0 ? (
        <p className="kb-chgv__warn" data-testid="review-unsaved">
          {unsaved === 1 ? "1 comment is not saved yet. What is typed there is not in this text." : `${unsaved} comments are not saved yet. What is typed there is not in this text.`}
        </p>
      ) : null}
      {off !== null ? (
        <p className="kb-chgv__warn" data-testid="review-send-off">
          {off}
        </p>
      ) : null}
      {ready.length > 0 ? (
        <>
          <div className="kb-chgv__acts">
            <button
              type="button"
              className="kb-chgv__btn kb-chgv__btn--main"
              data-testid="review-send-now"
              // Not `disabled`: the button that was pressed keeps the keyboard.
              aria-disabled={sending || empty || off !== null}
              title={off ?? undefined}
              onClick={() => void send("now")}
            >
              Send now
            </button>
            <button
              type="button"
              className="kb-chgv__btn"
              data-testid="review-send-done"
              aria-disabled={sending || empty || off !== null || waitOff !== null}
              title={off ?? waitOff ?? undefined}
              onClick={() => void send("done")}
            >
              {WHEN_DONE_LABEL}
            </button>
            <button type="button" className="kb-chgv__btn" data-testid="review-copy" onClick={() => void copyTextOk(text)}>
              Copy
            </button>
          </div>
          {off === null && waitOff !== null ? <p className="kb-chgv__hint">{`${WHEN_DONE_LABEL}: ${waitOff}`}</p> : null}
          {note !== null ? (
            <p className="kb-chgv__hint" data-testid="review-send-note">
              {note}
            </p>
          ) : null}
        </>
      ) : null}
      <p className="kb-chgv__said" role="status" data-testid="review-said">
        {said}
      </p>
      {review.sent.length > 0 ? (
        <section aria-label="Sent">
          <h3 className="kb-chgv__title">Sent</h3>
          <ul className="kb-chgv__sentlist">
            {review.sent.map((s) => (
              <Sent key={s.id} termId={termId} s={s} now={now} />
            ))}
          </ul>
        </section>
      ) : null}
    </aside>
  );
}
