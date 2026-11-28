// CONVRESEND — the per-row actions of the Conversation rail. Text nodes only;
// nothing here reads terminal bytes. On the phone panel the buttons never take
// focus (the input proxy keeps the soft keyboard up): pointer/mouse down are
// default-prevented and tabIndex is -1, the CommandSheet pattern.

import type { ReactElement } from "react";
import type { ConvRow } from "../../../api/generated/ConvRow";
import type { ResendApi } from "./useResend";
import "./resend.css";

export function ResendActions({ row, resend }: { row: ConvRow; resend: ResendApi }): ReactElement {
  const { state, busy, project, phone, note } = resend;
  const off = busy || !state.ok;
  const noFocus = phone
    ? {
        tabIndex: -1,
        onPointerDown: (e: { preventDefault: () => void }) => e.preventDefault(),
        onMouseDown: (e: { preventDefault: () => void }) => e.preventDefault(),
      }
    : {};
  return (
    <>
      <span className="kb-convrail__tools kb-convrail__resend" data-testid="conv-resend" data-phone={phone ? "1" : "0"}>
        <button
          type="button"
          className="kb-convrail__btn kb-convrail__resend-btn"
          data-testid="conv-paste-prompt"
          aria-label={`Paste the prompt of turn ${row.n} into the terminal`}
          disabled={off}
          aria-disabled={off}
          onClick={() => void resend.pastePrompt(row)}
          {...noFocus}
        >
          Paste prompt
        </button>
        {row.answer !== null ? (
          <button
            type="button"
            className="kb-convrail__btn kb-convrail__resend-btn"
            data-testid="conv-paste-excerpt"
            aria-label={`Paste the answer excerpt of turn ${row.n} into the terminal`}
            disabled={off}
            aria-disabled={off}
            onClick={() => void resend.pasteExcerpt(row)}
            {...noFocus}
          >
            Paste excerpt
          </button>
        ) : null}
        {project !== null ? (
          <button
            type="button"
            className="kb-convrail__btn kb-convrail__resend-btn"
            data-testid="conv-save-queue"
            aria-label={`Save the prompt of turn ${row.n} to the queue`}
            disabled={busy}
            aria-disabled={busy}
            onClick={() => void resend.saveToQueue(row)}
            {...noFocus}
          >
            Save to queue
          </button>
        ) : null}
      </span>
      {note !== null && note.id === row.id ? (
        <p className="kb-convrail__hint" role="status" data-testid="conv-resend-note">
          {note.text}
        </p>
      ) : null}
    </>
  );
}
