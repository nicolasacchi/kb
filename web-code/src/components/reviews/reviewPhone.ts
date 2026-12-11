// PH2CREVROOM - the phone Review Room's pure plans. The components render from these, so the status
// line, the More-sheet row set, the verdict caption and the tab words are pinned by plain vitest
// (web-code has no component test runner). Nothing here reads the DOM or React state.
import type { ReviewDetail } from "../../api/types";
import { stalenessMessage } from "./StalenessBanner";

export interface RoomHeaderInput {
  state: ReviewDetail["state"];
  verdict: ReviewDetail["verdict"];
  verdict_stale: boolean;
  pr_number?: number | null;
}

export interface RoomHeaderPlan {
  /// The header collapses to one row + a status line (phone only).
  phone: boolean;
  /// ONE line summarising everything that needs the reader's attention (PR chip, base warnings, a stale
  /// verdict); `null` when there is nothing, and the line is then not rendered at all.
  statusLine: string | null;
  /// Which parts the status line holds. Desktop keeps rendering each part as it always did.
  showPr: boolean;
  showWarnings: boolean;
  showStaleness: boolean;
  /// The agent verdict card lives in the Report panel on a phone; the header keeps only the verdict bar.
  agentVerdictInHeader: boolean;
}

/// `warnings` is the number of base-policy warning chips the header would draw (forge unverified, store
/// unknown, one per `review.warnings` entry).
export function roomHeaderPlan(
  isMobile: boolean,
  review: RoomHeaderInput,
  hasReport: boolean,
  warnings: number,
  latestPs: number | null,
): RoomHeaderPlan {
  const showPr = review.pr_number != null;
  const showWarnings = warnings > 0;
  const stale = stalenessMessage(review, latestPs) !== null;
  const parts: string[] = [];
  if (showPr) parts.push(`PR #${review.pr_number}`);
  if (showWarnings) parts.push(`${warnings} base warning${warnings === 1 ? "" : "s"}`);
  if (stale) parts.push("verdict stale");
  return {
    phone: isMobile,
    statusLine: isMobile && parts.length > 0 ? parts.join(" · ") : null,
    showPr,
    showWarnings,
    showStaleness: stale,
    agentVerdictInHeader: !isMobile && hasReport,
  };
}

export type RoomMoreKey = "work-this" | "tour" | "snapshot" | "toggle-state" | "delete";

export interface RoomMoreRowSpec {
  key: RoomMoreKey;
  /// The existing `data-kbc-*` hook the desktop control carries; the sheet row keeps it.
  hook: string;
  label: string;
  danger: boolean;
  disabled: boolean;
}

/// The six secondary verbs of the Room header (the seventh, Open full page, stays visible in the header row).
/// Order is the design's: Work this review, Guided tour, Snapshot, Close or Reopen, Delete.
export function moreRows(
  review: { state: ReviewDetail["state"] },
  isWorkingThis: boolean,
  busy: { snapshot?: boolean; patch?: boolean; del?: boolean } = {},
): RoomMoreRowSpec[] {
  return [
    {
      key: "work-this",
      hook: "data-kbc-review-work-this",
      label: isWorkingThis ? "Working this review" : "Work this review",
      danger: false,
      disabled: isWorkingThis,
    },
    { key: "tour", hook: "data-kbc-review-tour-start", label: "Guided tour", danger: false, disabled: false },
    {
      key: "snapshot",
      hook: "data-kbc-review-snapshot",
      label: busy.snapshot ? "Capturing…" : "Snapshot now",
      danger: false,
      disabled: !!busy.snapshot || review.state !== "open",
    },
    {
      key: "toggle-state",
      hook: "data-kbc-review-toggle-state",
      label: review.state === "open" ? "Close review" : "Reopen review",
      danger: false,
      disabled: !!busy.patch,
    },
    { key: "delete", hook: "data-kbc-review-delete", label: "Delete review", danger: true, disabled: !!busy.del },
  ];
}

/// The verdict bar's caption state. A refused caller sees the loopback sentence ONCE (one row under the
/// segments); the segments stay visible and disabled. `null` when the write is admitted.
export function verdictCaption(admitted: boolean, refused: boolean, hint: string): string | null {
  return !admitted || refused ? hint : null;
}

/// Phone tab words: icon plus a short word, the active tab shows its word. The long desktop words
/// ("Reading order") would overflow a 360 px row.
export const TAB_WORDS: Record<string, string> = {
  report: "Report",
  files: "Files",
  map: "Map",
  order: "Order",
  timeline: "Time",
  doc: "Doc",
};

/// The tabs that show their word on a phone: only the active one (the others are icon-only with an
/// `aria-label`), so five tabs plus the findings toggle fit 360 px.
export function tabShowsWord(active: boolean): boolean {
  return active;
}
