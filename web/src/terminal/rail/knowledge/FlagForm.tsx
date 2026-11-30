// KNOWACT — the inline "why is this memory wrong" form under a memory row.
// The draft lives here, in component state, and nowhere else. The parent owns
// the request: `onSubmit` resolves true to close the form, false to keep the
// text for another try.

import { useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent, type ReactElement } from "react";
import { REASON_MAX } from "./knowledgeWrite";

export function FlagForm({
  title,
  onSubmit,
  onCancel,
}: {
  title: string;
  onSubmit: (reason: string) => Promise<boolean>;
  onCancel: () => void;
}): ReactElement {
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const uid = useId();
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    input.current?.focus();
    // A late programmatic focus (a sheet mounting after this form, as the phone
    // terminal panel's lazy chunk can) must not leave the input inactive. Until
    // the user acts (pointer, key, touch, or a bare click as assistive tech
    // synthesises one) a focus landing outside the form is handed back; after
    // any intent the form never fights the user.
    let intent = false;
    const mark = (): void => {
      intent = true;
    };
    const onFocusIn = (e: FocusEvent): void => {
      if (intent) return;
      const t = e.target as Node | null;
      const el = input.current;
      if (!el || !el.isConnected || t === el || (t && form.current?.contains(t))) return;
      el.focus({ preventScroll: true });
    };
    const opts = { capture: true, passive: true } as const;
    document.addEventListener("pointerdown", mark, opts);
    document.addEventListener("keydown", mark, opts);
    document.addEventListener("touchstart", mark, opts);
    document.addEventListener("click", mark, opts);
    document.addEventListener("focusin", onFocusIn, true);
    return () => {
      document.removeEventListener("pointerdown", mark, opts);
      document.removeEventListener("keydown", mark, opts);
      document.removeEventListener("touchstart", mark, opts);
      document.removeEventListener("click", mark, opts);
      document.removeEventListener("focusin", onFocusIn, true);
    };
  }, []);

  const valid = reason.trim() !== "";
  const submit = async (e: FormEvent): Promise<void> => {
    e.preventDefault();
    if (!valid || busy) return;
    setBusy(true);
    try {
      await onSubmit(reason);
    } finally {
      setBusy(false);
    }
  };
  const onKey = (e: KeyboardEvent<HTMLFormElement>): void => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onCancel();
    }
  };

  return (
    <form
      ref={form}
      className="kb-knowrail__form kb-knowrail__flagform"
      data-testid="kn-flag-form"
      onSubmit={(e) => void submit(e)}
      onKeyDown={onKey}
    >
      <label className="kb-knowrail__label" htmlFor={`${uid}-reason`}>
        Why is this wrong or outdated?
      </label>
      <input
        ref={input}
        id={`${uid}-reason`}
        type="text"
        className="kb-knowrail__input"
        data-testid="kn-flag-reason"
        aria-label={`Reason for flagging ${title}`}
        maxLength={REASON_MAX}
        value={reason}
        onChange={(e) => setReason(e.target.value)}
      />
      <div className="kb-knowrail__tools">
        <button type="submit" className="kb-knowrail__btn" data-testid="kn-flag-submit" disabled={!valid || busy}>
          {busy ? "Flagging" : "Flag"}
        </button>
        <button type="button" className="kb-knowrail__btn" data-testid="kn-flag-cancel" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}
