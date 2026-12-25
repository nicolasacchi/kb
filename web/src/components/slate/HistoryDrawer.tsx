import { useEffect, useRef, useState } from "react";
import { Icon } from "@kb/ui/icons";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { StateCard } from "@kb/ui/StateCard";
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
        className={`slate-hist${open ? " is-open" : ""}`}
        id="slate-history"
        hidden={!open}
        aria-label="History — dropped and superseded posts"
      >
        <header className="slate-hist__head">
          <h2 className="slate-hist__title">History</h2>
          <button
            ref={closeRef}
            type="button"
            className="slate-hist__close"
            onClick={onClose}
            aria-label="Close history"
          >
            <Icon.X />
          </button>
        </header>
        {error && (
          <p className="slate-hist__error" role="alert">
            {error}
          </p>
        )}
        {!error && loading &&
          (mobile ? (
            <StateCard kind="loading" size="inline" title="loading…" />
          ) : (
            <p className="slate-hist__empty">loading…</p>
          ))}
        {!error && !loading && rows.length === 0 &&
          (mobile ? (
            <StateCard
              kind="empty"
              size="inline"
              title="Nothing has been dropped or rewritten yet."
            />
          ) : (
            <p className="slate-hist__empty">
              Nothing has been dropped or rewritten yet.
            </p>
          ))}
        <ul className="slate-hist__rows">
          {rows.map((r) => {
            const k = glyphForKind(r.post.kind);
            return (
              <li
                key={r.post.seq}
                className={`slate-hist__row${flashSeq === r.post.seq ? " is-flashing" : ""}`}
                data-hist-seq={r.post.seq}
              >
                <span className="slate-hist__kind">
                  {!mobile && <SlateIcon name={k.icon} />}
                  {k.word}
                </span>
                <span className="slate-hist__seq">#{r.post.seq}</span>
                {/* Struck through — the ONE place strikethrough is used, and
                    it is decoration on top of the prose reason beside it,
                    never the only cue (§4 "Crossing out"). */}
                <s className="slate-hist__line">{r.post.line}</s>
                <span className="slate-hist__why">
                  {r.reason} by {r.who} (#{r.hidden_by})
                  {r.why ? ` — ${r.why}` : ""} · {relativeAge(r.at)}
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
