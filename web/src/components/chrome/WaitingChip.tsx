// LSC-4 — the global "N waiting" chip: the piece design §7 calls "the piece
// that makes the feature worth building — the operator should not have to
// go look." Visible on every route (mounted in Header.tsx, chrome that
// never unmounts on navigation); same geometry/hidden-at-zero convention as
// the existing AnchorPill/InboxPill chips beside it (Header.tsx) — extracted
// to its own file (unlike those two, which are inline) so it gets direct
// component coverage without mounting the whole Header (workspace
// selector, identity chip, saved queries, …).
//
// Reads the SAME cached `useLiveSessions()` query the lists of what runs
// reads (`["sessions","live"]`, invariant #23's fifth documented exception)
// — mounting this chip does not add a second poll/connection (#24); it's
// one more consumer of one shared cache entry.

import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconBtnClass } from "@kb/ui/IconBtn";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../hooks/useSnoozedRows";
import { blockedCount, waitingCount } from "../../lib/liveSessionLanes";

export default function WaitingChip() {
  // SNOOZE: a snoozed session leaves the chip until it wakes.
  // These hooks run for every caller, also one that sees no chip: this is the one part of the page that is always
  // there, and its read keeps the shared live-status answer fresh for the menu's count and the number in the tab title.
  const { attentionRows } = useSnoozedRows(useLiveSessions().rows);
  const terminals = useIdentity()?.terminal_admitted === true;
  const count = waitingCount(attentionRows);
  const blocked = blockedCount(attentionRows);
  // ELSEWHERE: with terminals the number stands on the Terminals door, once.
  if (terminals) return null;
  // Zero cost when quiet: no element at all, so the chip never reserves
  // layout space it isn't using (design §7's "must not shift layout when it
  // appears" — same hidden-at-zero rule AnchorPill/InboxPill already follow).
  if (count === 0 && blocked === 0) return null;
  // OL IDEA1: blocked rows (a permission prompt nobody answered) lead the
  // chip; with none, the chip is exactly
  // the pre-IDEA1 waiting chip.
  if (blocked > 0) {
    const plural = (n: number) => `${n} session${n === 1 ? "" : "s"}`;
    const text = `${blocked} blocked${count > 0 ? ` · ${count} waiting` : ""}`;
    const title =
      `${plural(blocked)} blocked on you` + (count > 0 ? ` · ${count} waiting on you` : "");
    // The accessible name starts with the visible text (WCAG 2.5.3).
    const label = `${text}: ${title}`;
    return (
      <Link
        to="/sessions#running-elsewhere"
        className={iconBtnClass({ tone: "warn", word: text, className: "kb-waiting kb-waiting--blocked" })}
        data-testid="header-waiting"
        data-kb-blocked=""
        title={title}
        aria-label={label}
      >
        <Icon.Terminal aria-hidden />
        {/* DKSHELLA: the word stays in the DOM (textContent is exactly the text) and is clipped below 1500px by
            `.kb-ibtn__word`; the danger ink comes from `.kb-waiting--blocked` in desk/shell.css. */}
        <span className="kb-ibtn__word">{text}</span>
      </Link>
    );
  }
  return (
    <Link
      to="/sessions#running-elsewhere"
      className={iconBtnClass({ tone: "warn", badge: count, className: "kb-waiting" })}
      data-testid="header-waiting"
      title={`${count} session${count === 1 ? "" : "s"} waiting on you`}
      aria-label={`${count} session${count === 1 ? "" : "s"} waiting on you`}
    >
      <Icon.Terminal aria-hidden />
      <span className="kb-ibtn__badge" aria-hidden="true">
        {count}
      </span>
    </Link>
  );
}
