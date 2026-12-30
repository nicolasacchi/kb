import {
  CHECKS_CAPTION,
  NO_EDITS_LINE,
  NOT_EXTRACTED_LINE,
  UNCOMMITTED_LINE,
  checkWhen,
  ignoredEditsNote,
  notNamedLine,
  segmentCaption,
} from "../../lib/sessionEvidence";
import type { SessionDetail, SessionRow } from "../../api/sessions";

// OL IDEA3 — the session evidence card: was the code checked after it was
// last edited. The sentence and every per-check line are the SERVER's
// (`kb_core::sessions::checks`); this section lays them out and adds the
// captions that say what the evidence can and cannot see. Surfaced, never
// scored: it reorders and filters nothing.
export function ChecksSection({
  row,
  detail,
}: {
  row: SessionRow;
  detail: SessionDetail | null;
}) {
  const ev = detail?.evidence ?? row.evidence;
  // An older daemon sends no evidence: say nothing rather than guess.
  if (!ev) return null;
  const checks = detail?.checks ?? [];
  const notNamed = notNamedLine(detail?.unnamed_edits, detail?.unnamed_edits_total);
  const segment = segmentCaption(row.segment_idx, row.segment_count);
  const lead =
    ev.verdict === "not_extracted"
      ? NOT_EXTRACTED_LINE
      : ev.verdict === "no_edits"
        ? NO_EDITS_LINE
        : ev.phrase;
  return (
    <section className="kb-ses__ins-section" data-testid="session-checks">
      <h3>Checks</h3>
      {lead && (
        <p className="kb-ses__ins-outcome-text" data-testid="session-checks-phrase">
          {lead}
        </p>
      )}
      {checks.length > 0 && (
        <ul className="kb-ses__ins-list">
          {checks.map((c, i) => (
            <li key={`${i}:${c.cmd}`} data-testid="session-check" data-outcome={c.outcome}>
              <span>{c.text}</span> · <span>{c.label}</span> · <code>{c.cmd}</code>
              {c.at ? ` · ${formatStarted(c.at)}` : ""}
              {checkWhen(c) ? ` · ${checkWhen(c)}` : ""}
            </li>
          ))}
        </ul>
      )}
      {notNamed && (
        <p className="kb-ses__ins-empty" data-testid="session-checks-not-named">
          {notNamed}
        </p>
      )}
      {ev.uncommitted && (
        <p className="kb-ses__ins-empty" data-testid="session-checks-uncommitted">
          {UNCOMMITTED_LINE}
        </p>
      )}
      {segment && (
        <p className="kb-ses__ins-empty" data-testid="session-checks-segment">
          {segment}
        </p>
      )}
      <p className="kb-ses__ins-empty" data-testid="session-checks-caption">
        {CHECKS_CAPTION}
        {ignoredEditsNote(ev.edits_ignored)}
      </p>
    </section>
  );
}

function formatStarted(unix: number): string {
  if (!unix) return "—";
  const d = new Date(unix * 1000);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}
