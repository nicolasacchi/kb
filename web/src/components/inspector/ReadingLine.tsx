import type { ReadingSummary } from "../../api/reading";
import type { ReadMarkControl } from "../../hooks/useReadMark";

// OL R2 — ONE reading line: estimated read time and the reader's own
// progress together. `.kb-pinsp__readby` stays on the line (e2e hook). With a
// persisted reading summary the line carries the furthest point, the share
// read at reading pace, active time and visits; with only the live in-session
// `progress` it carries that percentage. Under it: the read state and the one
// place to mark the document read or unread by hand. Marked unread, the
// document counts as not begun, so no percentage is shown. The box and the bar
// keep their room from the start: the numbers arrive after the page.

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
  progress: reached,
  summary,
  readMark,
}: {
  readMin: number | null;
  progress?: { pct: number; isDone: boolean };
  summary?: ReadingSummary | null;
  readMark?: ReadMarkControl | null;
}) {
  const mark = readMark?.mark ?? null;
  const seen =
    summary && summary.visit_count > 0 && mark !== "unread" ? summary : null;
  const progress =
    mark === "read"
      ? { pct: 100, isDone: true }
      : mark === "unread"
        ? undefined
        : reached;
  // Where to go on from: nothing to say at the very start or once it is read.
  const stopped =
    seen?.stopped_at && seen.stopped_at.pct > 0 && readMark?.state !== "read"
      ? seen.stopped_at
      : null;
  const parts: React.ReactNode[] = [];
  if (readMin !== null) {
    parts.push(
      <span key="est">
        est. <b>{readMin} min</b>
      </span>,
    );
  }
  if (seen) {
    parts.push(
      <span key="reached" title="the furthest point you have reached, over all visits">
        read up to{" "}
        <b className="kb-pinsp__pct">
          {mark === "read" ? 100 : seen.completion_pct}%
        </b>
      </span>,
      <span key="paced" title="the part you spent enough time on to have read it">
        <b>{seen.read_pct}%</b> at reading pace
      </span>,
      <span key="active">
        active {fmtReadDur(seen.active_ms_total)} · {seen.visit_count} visit
        {seen.visit_count === 1 ? "" : "s"}
      </span>,
    );
  } else if (progress) {
    parts.push(
      <span key="read">
        read up to <b className="kb-pinsp__pct">{progress.pct}%</b>
      </span>,
    );
  }
  return (
    <>
      <h4>Reading</h4>
      <div className="kb-pinsp__reading kb-pinsp__readby">
        {parts.map((p, i) => (
          <span key={i} className="kb-pinsp__reading-part">
            {p}
            {/* At the end of a part, so a wrapped line never begins with it. */}
            {i < parts.length - 1 && <span className="kb-pinsp__sep"> · </span>}
          </span>
        ))}
      </div>
      <div className="kb-pinsp__progress" aria-hidden>
        <i style={{ width: `${progress?.pct ?? 0}%` }} />
      </div>
      {stopped && (
        <div className="kb-pinsp__readby kb-pinsp__readby--stop">
          stopped at “{stopped.text}” (~{stopped.pct}%)
        </div>
      )}
      {readMark && (
        <div className="kb-pinsp__readby kb-pinsp__readby--mark">
          <span role="status">
            {STATE_LABEL[readMark.state]}
            {mark && " (marked by you)"}
          </span>
          <button
            type="button"
            className="kb-pinsp__mark"
            data-kb-act="mark-read"
            aria-keyshortcuts="x"
            title={`${readMark.state === "read" ? "Mark as unread" : "Mark as read"} (x)`}
            onClick={readMark.toggle}
          >
            {readMark.state === "read" ? "Mark as unread" : "Mark as read"}
          </button>
        </div>
      )}
    </>
  );
}
