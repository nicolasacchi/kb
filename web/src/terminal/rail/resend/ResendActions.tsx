// CONVRESEND — the per-row actions of the Conversation rail. Text nodes only;
// nothing here reads terminal bytes. On the phone panel the buttons never take
// focus (the input proxy keeps the soft keyboard up): pointer/mouse down are
// default-prevented and tabIndex is -1, the CommandSheet pattern.
//
// PHUICONV: on the phone the row keeps ONE visible text verb that writes to the terminal (Paste prompt,
// with a leading Send glyph) and a More button; Paste excerpt and Save to queue (and whatever the row
// hands in as `moreExtra`) live behind it. The guards, the gate and the outcome notes are the same.

import { useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import type { ConvRow } from "../../../api/generated/ConvRow";
import { previewMayBeCut, type ResendApi } from "./useResend";
import "./resend.css";

export function ResendActions({ row, resend, moreExtra }: { row: ConvRow; resend: ResendApi; moreExtra?: ReactNode }): ReactElement {
  const { state, busy, project, phone, note } = resend;
  const [moreOpen, setMoreOpen] = useState(false);
  const off = busy || !state.ok;
  // The row shows a capped preview; the paste is the whole prompt, so say so when they can differ.
  const full = previewMayBeCut(row);
  const noFocus = phone
    ? {
        tabIndex: -1,
        onPointerDown: (e: { preventDefault: () => void }) => e.preventDefault(),
        onMouseDown: (e: { preventDefault: () => void }) => e.preventDefault(),
      }
    : {};
  const noteLine =
    note !== null && note.id === row.id ? (
      <p className="kb-convrail__hint" role="status" data-testid="conv-resend-note">
        {note.text}
      </p>
    ) : null;
  const promptLabel = `Paste the ${full ? "full " : ""}prompt of turn ${row.n} into the terminal`;
  if (phone) {
    return (
      <>
        <span className="kb-convrail__resend kb-convrail__resend--phone" data-testid="conv-resend" data-phone="1">
          <button
            type="button"
            className="kb-convrail__btn kb-convrail__resend-btn kb-convrail__sendbtn"
            data-testid="conv-paste-prompt"
            aria-label={promptLabel}
            title={promptLabel}
            disabled={off}
            aria-disabled={off}
            onClick={() => void resend.pastePrompt(row)}
            {...noFocus}
          >
            <Icon.Send width={16} height={16} aria-hidden="true" focusable={false} />
            Paste prompt
          </button>
          <button
            type="button"
            className="kb-convrail__btn kb-convrail__iconbtn"
            data-testid="conv-more"
            aria-expanded={moreOpen}
            aria-label={`More actions for turn ${row.n}`}
            title="More actions"
            onClick={() => setMoreOpen((o) => !o)}
            {...noFocus}
          >
            <Icon.More width={16} height={16} aria-hidden="true" focusable={false} />
          </button>
          {moreOpen ? (
            <span className="kb-convrail__more" role="group" aria-label={`More actions for turn ${row.n}`} data-testid="conv-more-menu">
              {row.answer !== null ? (
                <button
                  type="button"
                  className="kb-convrail__btn kb-convrail__resend-btn kb-convrail__morerow"
                  data-testid="conv-paste-excerpt"
                  aria-label={`Paste the answer excerpt of turn ${row.n} into the terminal`}
                  disabled={off}
                  aria-disabled={off}
                  onClick={() => void resend.pasteExcerpt(row)}
                  {...noFocus}
                >
                  <Icon.Send width={16} height={16} aria-hidden="true" focusable={false} />
                  Paste excerpt
                </button>
              ) : null}
              {project !== null ? (
                <button
                  type="button"
                  className="kb-convrail__btn kb-convrail__resend-btn kb-convrail__morerow"
                  data-testid="conv-save-queue"
                  aria-label={`Save the prompt of turn ${row.n} to the queue`}
                  disabled={busy}
                  aria-disabled={busy}
                  onClick={() => void resend.saveToQueue(row)}
                  {...noFocus}
                >
                  <Icon.Plus width={16} height={16} aria-hidden="true" focusable={false} />
                  Save to queue
                </button>
              ) : null}
              {moreExtra}
            </span>
          ) : null}
        </span>
        {noteLine}
      </>
    );
  }
  return (
    <>
      <span className="kb-convrail__tools kb-convrail__resend" data-testid="conv-resend" data-phone="0">
        <button
          type="button"
          className="kb-convrail__btn kb-convrail__resend-btn"
          data-testid="conv-paste-prompt"
          aria-label={promptLabel}
          disabled={off}
          aria-disabled={off}
          onClick={() => void resend.pastePrompt(row)}
        >
          {full ? "Paste full prompt" : "Paste prompt"}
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
          >
            Save to queue
          </button>
        ) : null}
      </span>
      {noteLine}
    </>
  );
}
