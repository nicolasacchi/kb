// PRR-U1 — kb v0.39 "The PR Room," unit U1 (design-ui.md §2 S1): the
// landing page's attention-ranked inbox list. Pure render over
// `lib/reviewInbox.ts`'s `InboxViewRow[]` — server order is never re-sorted
// here (`review_inbox::sort_inbox_rows` already did the ranking).
//
// Deliberately does NOT show a live CI summary or the report's own authored
// verdict word — neither is on the inbox row (`review_inbox.rs`'s own doc:
// no per-row live GitHub call, no re-derived verdict enum); the risk-score
// bucket (`inboxDotTone`) and the row's own named terms (reason chips) are
// what's honestly available without an N-request storm on one page load.
import { Link } from "react-router";
import type { InboxReasonChip, InboxViewRow } from "../../lib/reviewInbox";
import { reviewUrl } from "../../lib/codeUrl";
import { relativeTime } from "../../lib/format";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { tellApart } from "@kb/ui/tellApart";

/// The inbox dot's tone as a mark SHAPE: red needs a human (ringed), warn is working, green is done (square),
/// hollow (no agent review yet) is idle.
const INBOX_DOT_MARK: Record<InboxViewRow["dot"], StateMarkState> = {
  red: "needs",
  warn: "working",
  green: "ended",
  hollow: "idle",
};

/// One mark per reason, so a row can be read by shape as well as by its words.
function ReasonMark({ reason }: { reason: InboxReasonChip["key"] }) {
  switch (reason) {
    case "awaiting":
      return <Icon.Question aria-hidden="true" />;
    case "unresolved":
      return <Icon.Warn aria-hidden="true" />;
    case "head_drift":
      return <Icon.Branch aria-hidden="true" />;
    case "verdict_stale":
      return <Icon.Clock aria-hidden="true" />;
    case "human_open":
      return <Icon.Comment aria-hidden="true" />;
  }
}

export interface InboxListProps {
  repo: string;
  rows: InboxViewRow[];
}

export default function InboxList({ repo, rows }: InboxListProps) {
  // Two reviews of one branch carry the same title: their number tells them apart.
  const apart = tellApart(rows.map((r) => ({ name: r.title, hints: [`review ${r.reviewId}`] })));
  return (
    <ul className="kbc-inbox__list" data-kbc-inbox-list>
      {rows.map((row, i) => (
        <InboxRow key={row.reviewId} repo={repo} row={row} apart={apart[i] ?? null} />
      ))}
    </ul>
  );
}

function InboxRow({ repo, row, apart }: { repo: string; row: InboxViewRow; apart: string | null }) {
  const isMobile = useIsMobile();
  const dotTitle = row.hasReport ? `risk ${row.riskScore ?? "?"}/10` : "no agent review yet";
  if (isMobile) {
    // PH2CREVROOM - the row is ONE link (no "Open room" pill); the dot is a labelled mark; the reason chips
    // fold into the meta line (same hooks).
    return (
      <li>
        <Link
          to={reviewUrl(repo, row.reviewId)}
          className="kbc-inbox__row kbc-inbox__row--phone"
          data-kbc-inbox-row={row.reviewId}
          data-kbc-inbox-dot={row.dot}
        >
          <span
            className={`kbc-inbox__dot kbc-inbox__dot--${row.dot}`}
            role="img"
            aria-label={dotTitle}
            title={dotTitle}
          />
          <span className="kbc-inbox__body">
            <span className="kbc-inbox__title-row">
              {row.prNumber != null && <span className="kbc-inbox__pr">#{row.prNumber}</span>}
              <span className="kbc-inbox__row-title">{row.title}</span>
            </span>
            <span className="kbc-inbox__meta">
              {apart && <span>{apart}</span>}
              {row.prAuthor && <span>{row.prAuthor}</span>}
              {row.prDraft && <span>draft</span>}
              {row.hasReport && row.riskScore != null && (
                <span data-kbc-inbox-risk={row.riskScore}>risk {row.riskScore}/10</span>
              )}
              {!row.hasReport && <span>no agent review yet</span>}
              {row.chips.map((c) => (
                <span key={c.key} className="kbc-inbox__reason" data-kbc-inbox-reason={c.key}>
                  <ReasonMark reason={c.key} />
                  {c.label}
                </span>
              ))}
              <span title={new Date(row.updatedAt * 1000).toLocaleString()}>{relativeTime(row.updatedAt)}</span>
            </span>
          </span>
        </Link>
      </li>
    );
  }
  // DK-CODEREV-A - desktop: the dot is a labelled `StateMark` (a distinct SHAPE per tone, never colour
  // alone), and the "Open room" pill is a chevron that shows on hover, keyboard focus and the keyboard cursor.
  return (
    <li>
      <Link
        to={reviewUrl(repo, row.reviewId)}
        className="kbc-inbox__row"
        data-kbc-inbox-row={row.reviewId}
        data-kbc-inbox-dot={row.dot}
      >
        <span
          className={`kbc-inbox__dot kbc-inbox__dot--${row.dot}`}
          role="img"
          aria-label={dotTitle}
          title={dotTitle}
          data-kbc-inbox-mark
        >
          <StateMark state={INBOX_DOT_MARK[row.dot]} />
        </span>
        <span className="kbc-inbox__body">
          <span className="kbc-inbox__title-row">
            {row.prNumber != null && <span className="kbc-inbox__pr">#{row.prNumber}</span>}
            <span className="kbc-inbox__row-title">{row.title}</span>
          </span>
          <span className="kbc-inbox__meta">
            {apart && <span>{apart}</span>}
            {row.prAuthor && <span>{row.prAuthor}</span>}
            {row.prDraft && <span>draft</span>}
            {row.hasReport && row.riskScore != null && (
              <span data-kbc-inbox-risk={row.riskScore}>risk {row.riskScore}/10</span>
            )}
            {!row.hasReport && <span>no agent review yet</span>}
            <span title={new Date(row.updatedAt * 1000).toLocaleString()}>{relativeTime(row.updatedAt)}</span>
          </span>
          {row.chips.length > 0 && (
            <span className="kbc-inbox__chips">
              {row.chips.map((c) => (
                <span key={c.key} className="kbc-inbox-chip" data-kbc-inbox-reason={c.key}>
                  <ReasonMark reason={c.key} />
                  {c.label}
                </span>
              ))}
            </span>
          )}
        </span>
        <span className="kbc-inbox__go" aria-hidden="true" data-kbc-inbox-go>
          <Icon.Chevron />
        </span>
      </Link>
    </li>
  );
}
