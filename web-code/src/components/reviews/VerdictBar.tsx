import { useState } from "react";
import { ApiError } from "../../api/client";
import type { ReviewDetail, ReviewVerdict, ReviewVerdictState } from "../../api/types";
import {
  REVIEW_MUTATIONS_ADMITTED_HINT,
  useReviewMutationsAdmitted,
} from "../../hooks/useReviewMutationsAdmitted";
import { usePutReviewVerdict, useReviewSince } from "../../hooks/useReviews";
import { canReaffirm, reaffirmLabel, sinceApplies } from "../../lib/reviewSince";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";
import { isLoopbackRefusal } from "./ReviewHeader";
import { verdictCaption } from "./reviewPhone";

const STATES: { key: ReviewVerdictState; label: string; short: string }[] = [
  { key: "comment", label: "Comment", short: "Comment" },
  { key: "approve", label: "Approve", short: "Approve" },
  { key: "request-changes", label: "Request changes", short: "Changes" },
];

function stateLabel(state: ReviewVerdictState): string {
  if (state === "request-changes") return "changes requested";
  if (state === "approve") return "approved";
  return "commented";
}

function StateGlyph({ state }: { state: ReviewVerdictState }) {
  if (state === "approve") return <Icon.Check />;
  if (state === "request-changes") return <Icon.Warn />;
  return <Icon.Comment />;
}

export function VerdictChip({
  verdict,
  stale,
  latestPs,
}: {
  verdict: ReviewVerdict | null | undefined;
  stale?: boolean;
  latestPs?: number | null;
}) {
  if (!verdict) return null;
  const staleHint =
    stale && verdict.ps != null && latestPs != null && latestPs > verdict.ps
      ? `${stateLabel(verdict.state)} at ps${verdict.ps} — ps${latestPs} landed`
      : stale
        ? `${stateLabel(verdict.state)} at ps${verdict.ps ?? "?"} — newer patchset landed`
        : null;
  return (
    <span
      className={`kbc-verdict-chip kbc-verdict-chip--${verdict.state}`}
      data-kbc-review-verdict-chip={verdict.state}
      title={verdict.note ?? undefined}
    >
      <StateGlyph state={verdict.state} />
      {verdict.state}
      {staleHint && (
        <span className="kbc-verdict-chip__stale" data-kbc-review-verdict-stale title={staleHint}>
          stale
        </span>
      )}
    </span>
  );
}

export interface VerdictBarProps {
  repo: string;
  reviewId: number;
  review: ReviewDetail;
}

/// Segmented review-pass verdict. `PUT /api/reviews/{id}/verdict` is one of
/// `review_mutations_gate`'s five graduated families (loopback admits
/// unconditionally, else `[review] remote_mutations`) — V80-F2 reads the
/// loopback pre-probe (`useReviewMutationsAdmitted`) to disable the
/// segment BEFORE a submit rather than only after one 404s. `admitted` is
/// `true` unless the daemon EXPLICITLY said `false` (V80-F2b: an older
/// daemon that omits the field must never read as refused — that pre-empts
/// a write the daemon would actually have admitted). The post-submit
/// latch (`refused`) stays as the fallback that discovers an unknown-but-
/// actually-refused write, exactly as it did before the probe existed.
export default function VerdictBar({ repo, reviewId, review }: VerdictBarProps) {
  const put = usePutReviewVerdict(repo);
  const { admitted } = useReviewMutationsAdmitted();
  const [noteOpen, setNoteOpen] = useState(false);
  const [note, setNote] = useState(review.verdict?.note ?? "");
  const [refused, setRefused] = useState(false);
  const isMobile = useIsMobile();
  // PH2CREVROOM - on a phone the stale hint, the re-affirm and the note composer sit behind ONE button.
  const [detailsOpen, setDetailsOpen] = useState(false);
  const disabled = !admitted || refused;
  const latestPs = review.patchsets.length > 0 ? review.patchsets[review.patchsets.length - 1].ps_number : null;

  // v0.44 F9b — a stale verdict whose newer patchset is rebase-only offers a
  // one-click re-affirm. The fetch runs only when the verdict is stale with a
  // later patchset; the click records an ordinary verdict (a human action,
  // never automatic: the daemon carries no verdict forward, D20).
  const verdictPs = review.verdict?.ps ?? null;
  const wantsSince = !!review.verdict_stale && sinceApplies(verdictPs, latestPs);
  const sinceQ = useReviewSince(repo, reviewId, "verdict", "latest", wantsSince);
  const reaffirm =
    review.verdict && latestPs != null && canReaffirm(verdictPs, review.verdict_stale, latestPs, sinceQ.data)
      ? { state: review.verdict.state, note: review.verdict.note ?? undefined, ps: latestPs }
      : null;

  async function choose(state: ReviewVerdictState, withNote?: string) {
    if (disabled) return;
    try {
      const trimmed = (withNote ?? note).trim();
      await put.mutateAsync({
        id: reviewId,
        input: { state, note: trimmed || undefined },
      });
      setNoteOpen(false);
    } catch (e) {
      if (isLoopbackRefusal(e) || (e instanceof ApiError && e.status === 404)) {
        setRefused(true);
      }
    }
  }

  if (isMobile) {
    const caption = verdictCaption(admitted, refused, REVIEW_MUTATIONS_ADMITTED_HINT);
    const hasDetails = !!(review.verdict_stale && review.verdict) || !!reaffirm || !!review.verdict;
    return (
      <div className="kbc-verdict kbc-verdict--phone" data-kbc-review-verdict-bar>
        <div className="kbc-verdict__seg" role="group" aria-label="review verdict">
          {STATES.map((s) => (
            <button
              key={s.key}
              type="button"
              className={"kbc-verdict__btn" + (review.verdict?.state === s.key ? " is-active" : "")}
              aria-pressed={review.verdict?.state === s.key}
              aria-label={s.label}
              disabled={disabled || put.isPending}
              title={disabled ? REVIEW_MUTATIONS_ADMITTED_HINT : s.label}
              onClick={() => void choose(s.key)}
              data-kbc-review-verdict={s.key}
            >
              <StateGlyph state={s.key} />
              <span className="kbc-verdict__word" aria-hidden="true">
                {s.short}
              </span>
            </button>
          ))}
          {hasDetails && (
            <button
              type="button"
              className={
                "kbc-verdict__details-toggle" + (review.verdict_stale && review.verdict ? " is-stale" : "")
              }
              aria-label="Verdict details"
              aria-expanded={detailsOpen}
              onClick={() => setDetailsOpen((v) => !v)}
              data-kbc-review-verdict-details
            >
              <Icon.Info />
            </button>
          )}
        </div>
        {caption && (
          <p className="kbc-verdict__loopback" data-kbc-review-verdict-loopback title={caption}>
            {caption}
          </p>
        )}
        {detailsOpen && hasDetails && (
          <div className="kbc-verdict__details" data-kbc-review-verdict-details-panel>
            <VerdictChip verdict={review.verdict} stale={review.verdict_stale} latestPs={latestPs} />
            {review.verdict_stale && review.verdict && (
              <span className="kbc-verdict__hint" data-kbc-review-verdict-stale-hint>
                {stateLabel(review.verdict.state)} at ps{review.verdict.ps ?? "?"}
                {latestPs != null ? ` — ps${latestPs} landed` : " — newer patchset landed"}
              </span>
            )}
            {reaffirm && !disabled && (
              <button
                type="button"
                className="kbc-verdict__reaffirm"
                disabled={put.isPending}
                onClick={() => void choose(reaffirm.state, reaffirm.note ?? "")}
                data-kbc-review-verdict-reaffirm={reaffirm.ps}
              >
                <Icon.Check />
                {reaffirmLabel(reaffirm.state, reaffirm.ps)}
              </button>
            )}
            {review.verdict && !disabled && (
              <button
                type="button"
                className="kbc-verdict__note-toggle"
                onClick={() => {
                  setNote(review.verdict?.note ?? "");
                  setNoteOpen((v) => !v);
                }}
                data-kbc-review-verdict-note-toggle
              >
                <Icon.Pen />
                Note
              </button>
            )}
            {noteOpen && review.verdict && !disabled && (
              <div className="kbc-verdict__popover" role="dialog" aria-label="verdict note">
                <input
                  type="text"
                  className="kbc-verdict__note"
                  value={note}
                  onChange={(e) => setNote(e.target.value)}
                  placeholder="Optional note"
                  aria-label="verdict note"
                  data-kbc-review-verdict-note
                />
                <div className="kbc-verdict__popover-actions">
                  <button type="button" onClick={() => setNoteOpen(false)}>
                    Cancel
                  </button>
                  <button
                    type="button"
                    onClick={() => void choose(review.verdict!.state, note)}
                    disabled={put.isPending}
                    data-kbc-review-verdict-confirm
                  >
                    {put.isPending ? "Saving…" : "Save note"}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="kbc-verdict" data-kbc-review-verdict-bar>
      <div className="kbc-verdict__seg" role="group" aria-label="review verdict">
        {STATES.map((s) => (
          <button
            key={s.key}
            type="button"
            className={
              "kbc-verdict__btn" + (review.verdict?.state === s.key ? " is-active" : "")
            }
            aria-pressed={review.verdict?.state === s.key}
            disabled={disabled || put.isPending}
            title={disabled ? REVIEW_MUTATIONS_ADMITTED_HINT : undefined}
            onClick={() => void choose(s.key)}
            data-kbc-review-verdict={s.key}
          >
            <StateGlyph state={s.key} />
            {s.label}
          </button>
        ))}
      </div>
      <VerdictChip verdict={review.verdict} stale={review.verdict_stale} latestPs={latestPs} />
      {review.verdict_stale && review.verdict && (
        <span className="kbc-verdict__hint" data-kbc-review-verdict-stale-hint>
          {stateLabel(review.verdict.state)} at ps{review.verdict.ps ?? "?"}
          {latestPs != null ? ` — ps${latestPs} landed` : " — newer patchset landed"}
        </span>
      )}
      {reaffirm && !disabled && (
        <button
          type="button"
          className="kbc-verdict__reaffirm"
          disabled={put.isPending}
          title="The newer patchset is a rebase with no author changes since your verdict. Records your verdict again on it; nothing is carried forward automatically."
          onClick={() => void choose(reaffirm.state, reaffirm.note ?? "")}
          data-kbc-review-verdict-reaffirm={reaffirm.ps}
        >
          <Icon.Check />
          {reaffirmLabel(reaffirm.state, reaffirm.ps)}
        </button>
      )}
      {disabled && (
        <p
          className="kbc-verdict__loopback"
          data-kbc-review-verdict-loopback
          title={REVIEW_MUTATIONS_ADMITTED_HINT}
        >
          {REVIEW_MUTATIONS_ADMITTED_HINT}
        </p>
      )}
      {review.verdict && !disabled && (
        <button
          type="button"
          className="kbc-verdict__note-toggle"
          onClick={() => {
            setNote(review.verdict?.note ?? "");
            setNoteOpen((v) => !v);
          }}
          data-kbc-review-verdict-note-toggle
          aria-label="Verdict note"
          aria-expanded={noteOpen}
          title={review.verdict.note ? `Note: ${review.verdict.note}` : "Add a note to the verdict"}
        >
          <Icon.Pen />
        </button>
      )}
      {noteOpen && review.verdict && !disabled && (
        <div className="kbc-verdict__popover" role="dialog" aria-label="verdict note">
          <input
            type="text"
            className="kbc-verdict__note"
            value={note}
            onChange={(e) => setNote(e.target.value)}
            placeholder="Optional note"
            aria-label="verdict note"
            data-kbc-review-verdict-note
            autoFocus
          />
          <div className="kbc-verdict__popover-actions">
            <button type="button" onClick={() => setNoteOpen(false)}>
              Cancel
            </button>
            <button
              type="button"
              onClick={() => void choose(review.verdict!.state, note)}
              disabled={put.isPending}
              data-kbc-review-verdict-confirm
            >
              {put.isPending ? "Saving…" : "Save note"}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
