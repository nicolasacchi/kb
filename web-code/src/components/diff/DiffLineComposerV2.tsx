import { useState } from "react";
import type { AnnotationIntent } from "../../api/types";
import {
  REVIEW_MUTATIONS_ADMITTED_HINT,
  useReviewMutationsAdmitted,
} from "../../hooks/useReviewMutationsAdmitted";
import { INTENT_OPTIONS, intentLabel } from "../../lib/annotations";
import { SEVERITIES, severityLabel, type FindingSeverity } from "../../lib/diffFindings";
import { useKeptText } from "../../lib/keptText";
import type { DiffSide } from "../../lib/reviewComments";
import { toast } from "../../lib/toast";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";

/// PRR-U3 (addendum §E) — the composer's finding-mode draft. `path`/`side`/
/// `line` are already known to the caller (the composer is always opened at
/// a specific gutter line) — this carries only what the OPERATOR types.
export interface FindingDraftInput {
  severity: string;
  category: string;
  title: string;
  rationale: string;
  recommendation: string;
}

/// PRR-U4 (§4) adds `"question"` — a third peer beside comment/finding,
/// always offered (unlike finding mode, which needs `onSubmitFinding`):
/// posts through the SAME `onSubmit` every composer already has, hardcoding
/// `intent: "question"` so the resulting thread shows the ❓ awaiting-agent
/// chip (`lib/questionState.ts`) until a claude-authored reply lands. The
/// plain "comment" mode's own Intent select still offers `question` too
/// (unchanged, `lib/annotations.ts`'s `INTENT_OPTIONS`) — this mode is a
/// one-click shortcut for the common case, not a replacement for it.
export type ComposerMode = "comment" | "finding" | "question";

export interface DiffLineComposerV2Props {
  side: DiffSide;
  line: number;
  /// Names the place this text is for (review, path, side, line). What is typed here is kept under it until
  /// it is sent, so a cancel, a fold or a reload does not lose it.
  keepKey: string;
  onSubmit: (body: string, intent: string) => Promise<void>;
  /// PRR-U3 (addendum §E) — creates a manual finding at this composer's
  /// line/side. Omitted callers (none in this crate today, but kept
  /// optional for forward-compat) never show the "finding" mode segment —
  /// a composer that can't create a finding shouldn't offer to.
  onSubmitFinding?: (draft: FindingDraftInput) => Promise<void>;
  onDone: () => void;
}

/// Review-scoped inline composer (both sides). Legacy `DiffLineComposer`
/// (Commit/Compare, `anchor_kind: "diff"`) is untouched.
///
/// PRR-U3 adds a `comment` / `finding` mode segment (addendum §E). Finding
/// mode swaps the intent select for severity + category + title/rationale/
/// recommendation fields and posts through `onSubmitFinding` instead of
/// `onSubmit` — findings are ALWAYS code-anchored at this composer's own
/// line (design-addendum-2 §E: "no path-less finding from here"), so there
/// is no path/location picker here at all, only the fields a human adds on
/// top of the anchor the caller already resolved.
export default function DiffLineComposerV2({
  side,
  line,
  keepKey,
  onSubmit,
  onSubmitFinding,
  onDone,
}: DiffLineComposerV2Props) {
  const [mode, setMode] = useState<ComposerMode>("comment");
  const [body, setBody] = useKeptText(`compose:${keepKey}:body`);
  const [intent, setIntent] = useState<AnnotationIntent>("note");
  const [severity, setSeverity] = useState<FindingSeverity>("concern");
  const [category, setCategory] = useKeptText(`compose:${keepKey}:category`);
  const [title, setTitle] = useKeptText(`compose:${keepKey}:title`);
  const [rationale, setRationale] = useKeptText(`compose:${keepKey}:rationale`);
  const [recommendation, setRecommendation] = useKeptText(`compose:${keepKey}:recommendation`);
  const [busy, setBusy] = useState(false);
  /// V80-F2 — `POST /api/reviews/{id}/findings` (manual finding create) is
  /// one of `review_mutations_gate`'s five graduated families; the
  /// composer's Comment/Question modes ride the ordinary bearer
  /// `POST /api/annotations` route untouched by that gate (`onSubmit`
  /// above is never affected by this flag). V80-F2b: `admitted` is `true`
  /// unless the daemon explicitly said `false` — an absent probe (older
  /// daemon) must never disable this button.
  const { admitted: findingWritesAdmitted } = useReviewMutationsAdmitted();
  // PH2-CREV-DIFF: phone-only icon lead on the action buttons (the words stay).
  const isMobile = useIsMobile();
  const sendIcon = isMobile ? <Icon.Send aria-hidden="true" /> : null;
  const cancelIcon = isMobile ? <Icon.X aria-hidden="true" /> : null;
  // DK-CODEREV-B: desktop-only icon lead on the three mode buttons (the words stay).
  const modeIcon = (m: ComposerMode) =>
    isMobile ? null : m === "comment" ? (
      <Icon.Comment aria-hidden="true" />
    ) : m === "finding" ? (
      <Icon.Warn aria-hidden="true" />
    ) : (
      <Icon.Question aria-hidden="true" />
    );

  async function saveComment() {
    const trimmed = body.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    try {
      await onSubmit(trimmed, intent);
      setBody("");
      onDone();
    } catch (e) {
      toast.err(`couldn't save comment: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function saveFinding() {
    if (busy || !onSubmitFinding || !findingWritesAdmitted) return;
    if (!category.trim() || !title.trim() || !rationale.trim()) return;
    setBusy(true);
    try {
      await onSubmitFinding({ severity, category, title, rationale, recommendation });
      for (const clear of [setCategory, setTitle, setRationale, setRecommendation]) clear("");
      onDone();
    } catch (e) {
      toast.err(`couldn't save finding: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  }

  /// PRR-U4 — question mode shares the SAME `body` state as comment mode
  /// (both are plain-text composes to `onSubmit`); only the posted intent
  /// differs.
  async function saveQuestion() {
    const trimmed = body.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    try {
      await onSubmit(trimmed, "question");
      setBody("");
      onDone();
    } catch (e) {
      toast.err(`couldn't ask: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  }

  const showFindingMode = !!onSubmitFinding;
  const canSaveFinding =
    !!category.trim() && !!title.trim() && !!rationale.trim() && !busy && findingWritesAdmitted;
  const modeLabel = mode === "finding" ? "Finding" : mode === "question" ? "Question" : "Comment";

  return (
    <div
      className={"kbc-rcompose" + (mode === "finding" && !isMobile ? " kbc-rcompose--finding" : "")}
      data-kbc-review-composer={`${side}:${line}`}
    >
      <div className="kbc-rcompose__label">
        {modeLabel} on line {line}, {side} side
      </div>
      <div
        className="kbc-rcompose__mode"
        role="group"
        aria-label="composer mode"
        data-kbc-review-composer-mode
      >
        <button
          type="button"
          className={"kbc-rcompose__mode-btn" + (mode === "comment" ? " is-active" : "")}
          aria-pressed={mode === "comment"}
          onClick={() => setMode("comment")}
          data-kbc-review-composer-mode-btn="comment"
        >
          {modeIcon("comment")}
          Comment
        </button>
        {showFindingMode && (
          <button
            type="button"
            className={"kbc-rcompose__mode-btn" + (mode === "finding" ? " is-active" : "")}
            aria-pressed={mode === "finding"}
            onClick={() => setMode("finding")}
            data-kbc-review-composer-mode-btn="finding"
          >
            {modeIcon("finding")}
            Finding
          </button>
        )}
        <button
          type="button"
          className={"kbc-rcompose__mode-btn" + (mode === "question" ? " is-active" : "")}
          aria-pressed={mode === "question"}
          onClick={() => setMode("question")}
          data-kbc-review-composer-mode-btn="question"
        >
          {modeIcon("question")}
          Question
        </button>
      </div>
      {mode === "question" ? (
        <>
          <p className="kbc-rcompose__hint" data-kbc-review-composer-question-hint>
            Asks the agent about line {line}. The thread says{" "}
            <Icon.Question className="kbc-rcompose__hint-icon" aria-hidden="true" /> waiting for the agent until
            it replies.
          </p>
          <textarea
            className="kbc-rcompose__body"
            placeholder="What do you want to ask about this line?"
            value={body}
            onChange={(e) => setBody(e.target.value)}
            rows={3}
            aria-label="question body"
            autoFocus
            data-kbc-review-composer-question-body
          />
          <div className="kbc-rcompose__row">
            <div className="kbc-rcompose__actions">
              <button
                type="button"
                onClick={() => void saveQuestion()}
                disabled={!body.trim() || busy}
                data-kbc-review-composer-submit-question
              >
                {sendIcon}
                {busy ? "Asking…" : "Ask"}
              </button>
              <button type="button" onClick={onDone} data-kbc-review-composer-cancel>
                {cancelIcon}
                Cancel
              </button>
            </div>
          </div>
        </>
      ) : mode === "finding" && showFindingMode ? (
        <>
          <p className="kbc-rcompose__hint" data-kbc-review-composer-finding-hint>
            A finding belongs to a line. This one goes on line {line}. For a general point, write a comment
            instead.
          </p>
          {!findingWritesAdmitted && (
            <p
              className="kbc-rcompose__hint kbc-rcompose__hint--admit"
              data-kbc-review-composer-finding-admit-hint
              title={REVIEW_MUTATIONS_ADMITTED_HINT}
            >
              {REVIEW_MUTATIONS_ADMITTED_HINT}
            </p>
          )}
          <div className="kbc-rcompose__row">
            <label className="kbc-rcompose__intent">
              <span>Severity</span>
              <select
                value={severity}
                onChange={(e) => setSeverity(e.target.value as FindingSeverity)}
                aria-label="finding severity"
                data-kbc-review-composer-severity
              >
                {SEVERITIES.map((s) => (
                  <option key={s} value={s}>
                    {severityLabel(s)}
                  </option>
                ))}
              </select>
            </label>
            <input
              type="text"
              className="kbc-rcompose__category"
              placeholder="Category (e.g. correctness)"
              value={category}
              onChange={(e) => setCategory(e.target.value)}
              aria-label="finding category"
              data-kbc-review-composer-category
            />
          </div>
          <input
            type="text"
            className="kbc-rcompose__title"
            placeholder="Title"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            aria-label="finding title"
            data-kbc-review-composer-finding-title
          />
          <textarea
            className="kbc-rcompose__body"
            placeholder="Why this matters"
            value={rationale}
            onChange={(e) => setRationale(e.target.value)}
            rows={3}
            aria-label="finding rationale"
            data-kbc-review-composer-rationale
          />
          <textarea
            className="kbc-rcompose__body"
            placeholder="Recommendation (optional)"
            value={recommendation}
            onChange={(e) => setRecommendation(e.target.value)}
            rows={2}
            aria-label="finding recommendation"
            data-kbc-review-composer-recommendation
          />
          <div className="kbc-rcompose__row">
            <div className="kbc-rcompose__actions">
              <button
                type="button"
                onClick={() => void saveFinding()}
                disabled={!canSaveFinding}
                title={!findingWritesAdmitted ? REVIEW_MUTATIONS_ADMITTED_HINT : undefined}
                data-kbc-review-composer-submit-finding
              >
                {sendIcon}
                {busy ? "Saving…" : "Create finding"}
              </button>
              <button type="button" onClick={onDone} data-kbc-review-composer-cancel>
                {cancelIcon}
                Cancel
              </button>
            </div>
          </div>
        </>
      ) : (
        <>
          <textarea
            className="kbc-rcompose__body"
            placeholder="What's worth flagging about this line?"
            value={body}
            onChange={(e) => setBody(e.target.value)}
            rows={3}
            aria-label="review comment body"
            autoFocus
            data-kbc-review-composer-body
          />
          <div className="kbc-rcompose__row">
            <label className="kbc-rcompose__intent">
              <span>Intent</span>
              <select
                value={intent}
                onChange={(e) => setIntent(e.target.value as AnnotationIntent)}
                aria-label="comment intent"
                data-kbc-review-composer-intent
              >
                {INTENT_OPTIONS.map((opt) => (
                  <option key={opt} value={opt}>
                    {intentLabel(opt)}
                  </option>
                ))}
              </select>
            </label>
            <div className="kbc-rcompose__actions">
              <button
                type="button"
                onClick={() => void saveComment()}
                disabled={!body.trim() || busy}
                data-kbc-review-composer-submit
              >
                {sendIcon}
                {busy ? "Saving…" : "Submit"}
              </button>
              <button type="button" onClick={onDone} data-kbc-review-composer-cancel>
                {cancelIcon}
                Cancel
              </button>
            </div>
          </div>
        </>
      )}
    </div>
  );
}
