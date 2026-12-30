import { PanelSection } from "@kb/ui/SidePanel";
import type { ReadingSummary } from "../../api/reading";
import type { ReadMarkControl } from "../../hooks/useReadMark";

// How far the reader is, in one sentence: the state, the furthest point over
// all visits, and how long the document takes. Below it the bar, where the
// reader stopped, and the one place to mark the document read or unread by
// hand. Marked unread, it counts as not begun: no percentage and no stopping
// place. In a corpus that records no reading only the length is known.
//
// The numbers arrive after the page, so the sentence, the bar and the button
// keep their room from the start (`waiting`).

const STATE_LABEL = {
  unread: "Unread",
  in_progress: "In progress",
  read: "Read",
} as const;

/// `372000` → `6m 12s`.
export function fmtReadDur(ms: number): string {
  const secs = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${s}s`;
  return `${s}s`;
}

export default function ReadingLine({
  readMin,
  progress,
  summary,
  readMark,
  waiting = false,
  sections = [],
  onJump,
}: {
  readMin: number | null;
  progress?: { pct: number; isDone: boolean };
  summary?: ReadingSummary | null;
  readMark?: ReadMarkControl | null;
  /** Whether this corpus records reading is not known yet, or its answer is on the way. */
  waiting?: boolean;
  /** The document's sections: a stopping place among them can be gone to. */
  sections?: readonly { id: string }[];
  onJump?: (id: string) => void;
}) {
  if (!readMark && !waiting && readMin === null) return null;
  const state = readMark?.state;
  const begun = readMark && readMark.mark !== "unread";
  const seen = begun && summary && summary.visit_count > 0 ? summary : null;
  const reached = begun ? (seen?.completion_pct ?? progress?.pct ?? 0) : 0;
  // Nothing to say at the very start or once it is read.
  const stopped = seen?.stopped_at && seen.stopped_at.pct > 0 && state !== "read" ? seen.stopped_at : null;
  return (
    <PanelSection title="Reading" attrs={{ "data-testid": "rail-reading" }}>
      <p className="kb-pinsp__reading kb-pinsp__readby">
        {readMark && (
          <>
            <span role="status">
              {STATE_LABEL[readMark.state]}
              {readMark.mark && " (marked by you)"}
            </span>
            .{" "}
          </>
        )}
        {reached > 0 && state !== "read" && (
          <>
            You reached <b className="kb-pinsp__pct">{reached}%</b>.{" "}
          </>
        )}
        {readMin !== null && <>About {readMin} min to read.</>}
      </p>
      {(readMark || waiting) && (
        <div className="kb-pinsp__progress" aria-hidden>
          <i style={{ width: `${state === "read" ? 100 : reached}%` }} />
        </div>
      )}
      {stopped && (
        <p className="kb-pinsp__readby kb-pinsp__readby--stop">
          You stopped at{" "}
          {onJump && sections.some((s) => s.id === stopped.section_id) ? (
            <button type="button" className="kb-pinsp__link" data-kb-act="reading-stop" onClick={() => onJump(stopped.section_id)}>
              {stopped.text}
            </button>
          ) : (
            stopped.text
          )}
          .
        </p>
      )}
      {(readMark || waiting) && (
        <div className="kb-panel__tools kb-pinsp__marks">
          {readMark && (
            <button
              type="button"
              className={`kb-panel__btn ${state === "read" ? "kb-panel__btn--quiet" : "kb-panel__btn--main"}`}
              data-kb-act="mark-read"
              aria-keyshortcuts="x"
              title={`${state === "read" ? "Mark as unread" : "Mark as read"} (x)`}
              onClick={readMark.toggle}
            >
              {state === "read" ? "Mark as unread" : "Mark as read"}
            </button>
          )}
        </div>
      )}
    </PanelSection>
  );
}
