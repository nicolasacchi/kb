// BINDFIX — what a rail tab may ask the daemon about "this terminal's
// project", in the three states a terminal can be in: nothing bound (S0), a
// session known only from hook beats with no capture yet (S1, the card's
// `capture_pending`), and a captured session (S2). The project always comes
// from the terminal's own cwd when nothing is verified; a presumed (hinted)
// session never supplies it, so no write is ever keyed on the guess.

import { useSessionCard } from "../hooks/useSessionCard";
import { useSessionHead } from "../hooks/useSessionHead";
import type { SessionDetail } from "../api/sessions";
import { cwdProject, projectFor } from "./binding";
import { validProject } from "./prompts/promptsModel";
import { useTermRail } from "./rail/context";

export type TermSessionState = "none" | "pending" | "captured" | "unknown";

export interface TermProject {
  /** A valid project slug (board, prompt queue), or null when none can be named. */
  project: string | null;
  /** The session's own state: none = nothing bound; pending = live-only card; unknown = still reading, or the read failed. */
  state: TermSessionState;
  /** True while the card or the detail is still loading. */
  loading: boolean;
  /** A genuine failure to read a bound session (never a 404-no-capture). */
  failed: boolean;
  presumed: boolean;
  /** The captured session's detail; null unless the card says it is captured. */
  detail: SessionDetail | null;
  detailLoading: boolean;
}

export function useTermProject(): TermProject {
  const { sid, presumed = false, cwd } = useTermRail();
  const { card, loading: cardLoading, error: cardError } = useSessionCard(sid ?? "");
  const pending = !!card?.capture_pending;
  // The session's own row, never the ten-request detail bundle: the Board tab's badge keeps this
  // hook mounted for as long as the rail is open. The read only 404s for a live-only session: hold
  // it off until the card has answered and did not say "pending" (a card that FAILED still lets it
  // try on its own).
  const { detail, loading: detailLoading } = useSessionHead(sid && !cardLoading && !pending ? sid : null);
  const base = { presumed, detail, detailLoading };
  // Nothing verified names the project but the terminal's own cwd.
  const own = cwdProject(cwd);
  if (!sid) return { ...base, project: own, state: "none", loading: false, failed: false };
  if (pending) {
    return {
      ...base,
      project: projectFor({ presumed, cardSlug: card?.summary.project_slug, cwd }),
      state: "pending",
      loading: false,
      failed: false,
    };
  }
  // A presumed binding already knows its project (the cwd): it never waits on the guessed session.
  if (cardLoading) return { ...base, project: presumed ? own : null, state: "unknown", loading: !presumed, failed: false };
  if (detailLoading) return { ...base, project: presumed ? own : null, state: "captured", loading: !presumed, failed: false };
  if (!detail) return { ...base, project: own, state: cardError || !card ? "unknown" : "captured", loading: false, failed: true };
  return {
    ...base,
    project: presumed ? own : validProject(detail.project_slug),
    state: "captured",
    loading: false,
    failed: false,
  };
}
