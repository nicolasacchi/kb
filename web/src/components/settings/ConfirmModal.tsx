import { useEffect, useRef, useState, type ReactNode } from "react";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useKeyboardInset, useKeyboardOpen } from "@kb/ui/useKeyboardOpen";
import { useIsMobile } from "../../hooks/useIsMobile";

// Type-the-name confirmation modal for destructive admin actions.
// Mirrors GitHub's repo-deletion pattern: the user must type a specific
// token (the kb name, `DRAIN`, etc.) before the action button enables.
// Native <dialog>.showModal() for the focus trap + ::backdrop + Escape
// behaviour, same pattern as CommentModal.
export default function ConfirmModal({
  title,
  body,
  expectedToken,
  confirmLabel,
  cancelLabel = "Cancel",
  danger = true,
  busy = false,
  onConfirm,
  onClose,
}: {
  title: string;
  body: ReactNode;
  /// User must type this exact string to enable the confirm button. Omit for
  /// a plain yes/no prompt (no token field; confirm enabled immediately).
  expectedToken?: string;
  confirmLabel: string;
  /// What the way out is called ("Keep it"). Default "Cancel".
  cancelLabel?: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDialogElement | null>(null);
  const [typed, setTyped] = useState("");
  // PH2SHELLB: on a phone the same prompt is a slim bottom sheet (the LaunchDialog precedent); the
  // desktop <dialog> below is unchanged. Hooks run in the same order on both paths.
  // Over an open modal dialog the sheet would lie behind it, out of reach: there it is a dialog on a phone too.
  const [overDialog] = useState(() => document.querySelector("dialog[open]") !== null);
  const phone = useIsMobile() && !overDialog;
  const [detent, setDetent] = useState<Detent>("peek");
  const tokenRef = useRef<HTMLInputElement | null>(null);
  // The keyboard for the typed word may lie over the page: the sheet then ends where the visual viewport does
  // (styles/phone/shell-overlays.css).
  const layerRef = useRef<HTMLDivElement | null>(null);
  useKeyboardInset(layerRef, phone);
  // A phone on its side leaves less than the sheet's height: show the buttons, and the field above all.
  const goRef = useRef<HTMLButtonElement | null>(null);
  const keyboard = useKeyboardOpen();
  useEffect(() => {
    if (!keyboard) return;
    goRef.current?.scrollIntoView?.({ block: "nearest" });
    tokenRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [keyboard]);

  useEffect(() => {
    const trigger = document.activeElement as HTMLElement | null;
    const dlg = ref.current;
    if (dlg && !dlg.open) dlg.showModal();
    return () => trigger?.focus?.();
  }, []);

  useEffect(() => {
    const dlg = ref.current;
    if (!dlg) return;
    const onCancel = (e: Event) => {
      e.preventDefault();
      onClose();
    };
    dlg.addEventListener("cancel", onCancel);
    return () => dlg.removeEventListener("cancel", onCancel);
  }, [onClose]);

  const matches = expectedToken === undefined ? true : typed === expectedToken;

  const parts = (
    <>
      <h2 id="confirm-title" className="confirm__title" aria-hidden={phone ? true : undefined}>
        {title}
      </h2>
      <div className="confirm__body">{body}</div>
      {expectedToken !== undefined && (
        <label className="confirm__field">
          <span className="confirm__hint">
            Type <code>{expectedToken}</code> to confirm:
          </span>
          <input
            ref={tokenRef}
            type="text"
            autoFocus
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            aria-label="confirmation token"
            className="confirm__input"
            // Hard to autocomplete a per-action token — disable so the
            // browser doesn't pre-fill with a previous value.
            autoComplete="off"
            spellCheck={false}
          />
        </label>
      )}
      <div className="confirm__actions">
        <button type="button" className="confirm__cancel" onClick={onClose} disabled={busy}>
          {cancelLabel}
        </button>
        <button
          ref={goRef}
          type="button"
          className={`confirm__go ${danger ? "is-danger" : ""}`}
          disabled={!matches || busy}
          onClick={onConfirm}
        >
          {busy ? "Working…" : confirmLabel}
        </button>
      </div>
    </>
  );

  if (phone) {
    return (
      <div ref={layerRef} className="confirm-layer">
        <Sheet
          open
          slim
          titleHidden
          peek="fit"
          full="fit"
          detent={detent}
          // A confirm has one height: only "closed" (a drag down, Esc, Back) dismisses.
          onDetentChange={(d) => {
            if (d === "closed") onClose();
            else setDetent("peek");
          }}
          onClose={onClose}
          title={title}
          id="kb-confirm-sheet"
          initialFocus={expectedToken !== undefined ? tokenRef : "panel"}
        >
          <div className={`confirm-sheet ${danger ? "confirm-sheet--danger" : ""}`}>{parts}</div>
        </Sheet>
      </div>
    );
  }

  return (
    <dialog
      ref={ref}
      className={`confirm ${danger ? "confirm--danger" : ""}`}
      aria-labelledby="confirm-title"
    >
      {parts}
    </dialog>
  );
}
