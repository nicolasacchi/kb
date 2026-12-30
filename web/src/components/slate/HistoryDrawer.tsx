import { useEffect, useRef, useState } from "react";
import { Icon } from "@kb/ui/icons";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { StateCard } from "@kb/ui/StateCard";
import "@kb/ui/sidepanel.css";
import SlateIcon from "./SlateIcon";
import { useReturnFocus } from "./useReturnFocus";
import { glyphForKind } from "../../lib/slateGlyphs";
import { relativeAge } from "../../lib/time";
import type { SlateHistoryRow } from "../../api/slateTypes";

// The history drawer (§10 "Crossing out" / §7 D17's "an attributed
// tombstone"): every dropped and superseded post, struck through, with WHO
// hid it and WHY. This is the one place a wiped note still exists — the
// board itself never renders a hidden post.
//
// On mobile it is a bottom SHEET with a scrim, dismissed by ✕, scrim tap or
// Esc — the `.kb-pinsp` pattern from `styles/mobile.css`. On desktop it is a
// right-hand drawer. Both are the same DOM; only the CSS differs, so the
// e2e selectors and the aria tree are identical at both widths.

type Props = {
  open: boolean;
  rows: SlateHistoryRow[];
  loading: boolean;
  error: string | null;
  onRetry: () => void;
  onClose: () => void;
  mobile?: boolean;
  /// A `(was #n)` link flashes its ancestor here.
  flashSeq?: number | null;
};

export default function HistoryDrawer({
  open,
  rows,
  loading,
  error,
  onRetry,
  onClose,
  mobile = false,
  flashSeq = null,
}: Props) {
  const ref = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const [detent, setDetent] = useState<Detent>("peek");
  useEffect(() => {
    if (open) setDetent("peek");
  }, [open]);

  useReturnFocus(open && !mobile);
  useEffect(() => {
    if (open && !mobile) closeRef.current?.focus();
  }, [open, mobile]);

  // Phone: the Sheet owns Esc, Back and CloseWatcher (one close request).
  useEffect(() => {
    if (!open || mobile) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, mobile, onClose]);

  useEffect(() => {
    if (open && flashSeq != null) {
      ref.current
        ?.querySelector(`[data-hist-seq="${flashSeq}"]`)
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
    }
  }, [open, flashSeq, rows]);

  const drawer = (
      <div
        ref={ref}
        className={`kb-panel slate-hist${open ? " is-open" : ""}`}
        id="slate-history"
        hidden={!open}
        aria-label="History — dropped and superseded posts"
      >
        <header className="slate-hist__head">
          <h2 className="slate-hist__title">History</h2>
          <button
            ref={closeRef}
            type="button"
            className="kb-panel__btn slate-hist__close"
            onClick={onClose}
            aria-label="Close history"
          >
            <Icon.X />
          </button>
        </header>
        {error && (
          <div role="alert">
            <StateCard
              kind="degraded"
              size="inline"
              title="History could not be loaded."
              reason={error}
              actions={[{ label: "Try again", onClick: onRetry }]}
            />
          </div>
        )}
        {!error && loading && (
          <StateCard kind="loading" size="inline" title="Loading history…" />
        )}
        {!error && !loading && rows.length === 0 && (
          <StateCard kind="empty" size="inline" title="Nothing has been removed or rewritten yet." />
        )}
        <ul className="kb-panel__list">
          {rows.map((r) => {
            const k = glyphForKind(r.post.kind);
            return (
              <li
                key={r.post.seq}
                className={`kb-panel__row slate-hist__row${flashSeq === r.post.seq ? " is-flashing" : ""}`}
                data-hist-seq={r.post.seq}
              >
                <div className="kb-panel__rowhead">
                  <span className="slate-hist__kind">
                    {!mobile && <SlateIcon name={k.icon} />}
                    {k.word}
                  </span>
                  <span className="kb-panel__meta">#{r.post.seq}</span>
                </div>
                {/* Struck through — the ONE place strikethrough is used, and
                    it is decoration on top of the prose reason below it,
                    never the only cue (§4 "Crossing out"). */}
                <s className="kb-panel__name">{r.post.line}</s>
                <span className="kb-panel__meta">
                  {r.reason} {r.reason === "superseded" ? "by" : "in"} #{r.hidden_by}
                  {r.why ? ` · ${r.why}` : ""} · {r.who} · {relativeAge(r.at)}
                </span>
              </li>
            );
          })}
        </ul>
      </div>
  );

  if (!mobile) return drawer;
  return (
    <Sheet
      open={open}
      detent={detent}
      onDetentChange={setDetent}
      onClose={onClose}
      title="History"
      titleHidden
      slim
      peek="60dvh"
      full="92dvh"
    >
      {drawer}
    </Sheet>
  );
}
