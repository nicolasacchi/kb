// OL IDEA3 — the session evidence card, SPA side. The server derives the
// verdict and its one sentence (`kb_core::sessions::checks`); everything here
// is layout and the copy that sits AROUND those strings. Display-only: nothing
// here is persisted, sorted on, filtered on or fed back into triage
// (invariant #11 — surfaced, never scored).
import type { SessionCheckOut } from "../api/sessions";

/** The muted caption every Checks section carries. */
export const CHECKS_CAPTION =
  "From this session's main transcript: edits are Edit/Write tool calls (edits made through Bash or by subagents are not seen); checks are a fixed list of test, lint and build commands.";

/** ` · N edits to agent or scratch files not counted`, or "" when none. */
export function ignoredEditsNote(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "";
  return ` · ${n} ${n === 1 ? "edit" : "edits"} to agent or scratch files not counted`;
}

/** The caption on a segmented session's section; null for an ordinary one. */
export function segmentCaption(
  idx: number | undefined,
  count: number | undefined,
): string | null {
  if (!count || count <= 1) return null;
  return `part ${idx ?? 1} of ${count}: this part's checks and edits only`;
}

export const NOT_EXTRACTED_LINE =
  "Not extracted for this capture: it predates the evidence card. Reindexing the sessions corpus fills it.";

export const NO_EDITS_LINE = "No edits seen in this session's main transcript, so nothing to check.";

export const UNCOMMITTED_LINE = "No commit detected in this session.";

/** `Not named in the closing text: a.rs, b.ts (+3 more)`, or null when none. */
export function notNamedLine(
  names: readonly string[] | undefined,
  total: number | undefined,
): string | null {
  if (!names || names.length === 0) return null;
  const more = Math.max(0, (total ?? names.length) - names.length);
  return `Not named in the closing text: ${names.join(", ")}${more > 0 ? ` (+${more} more)` : ""}`;
}

/** Where a check ran relative to the last edit. */
export function checkWhen(c: Pick<SessionCheckOut, "after_last_edit">): string {
  if (c.after_last_edit === true) return "after the last edit";
  if (c.after_last_edit === false) return "before the last edit";
  return "";
}
