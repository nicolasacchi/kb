// BINDFIX — what a rail tab may ask the daemon about "this terminal's
// project", in the three states a terminal can be in: nothing bound (S0), a
// session known only from hook beats with no capture yet (S1, the card's
// `capture_pending`), and a captured session (S2). The project always comes
// from the terminal's own cwd when nothing is verified; a presumed (hinted)
// session never supplies it, so no write is ever keyed on the guess.
//
// A captured session's project is read off its CARD (one request, already held
// by most tabs). The ten-request detail bundle is loaded only for a caller that
// asks for it (`{ detail: true }`: the Conversation rail's jump links), or when
// the card cannot name the project (it failed, or its summary lane is missing):
// every tab's badge runs this hook, so the bundle must not ride along by default.

import { useSessionCard } from "../hooks/useSessionCard";
import { useSessionDetail } from "../hooks/useSessions";
import type { SessionCard, SessionDetail } from "../api/sessions";
import { cwdProject, projectFor } from "./binding";
import { validProject } from "./prompts/promptsModel";
import { useTermRail } from "./rail/context";

export type TermSessionState = "none" | "pending" | "captured" | "unknown";

export interface TermProject {
  /** A valid project slug (board, prompt queue), or null when none can be named. */
  project: string | null;
  /** The session's own state: none = nothing bound; pending = live-only card; unknown = still reading, or the read failed. */
  state: TermSessionState;
  /** True while the card (or a detail this call waits on) is still loading. */
  loading: boolean;
  /** A genuine failure to read a bound session (never a 404-no-capture). */
  failed: boolean;
  presumed: boolean;
  /** The captured session's detail; null unless it was asked for (`detail: true`) or the card could not name the project. */
  detail: SessionDetail | null;
  detailLoading: boolean;
}

export interface TermProjectOptions {
  /** Load the session's detail bundle (ten requests) and wait on it. Default false: the card answers. */
  detail?: boolean;
}

export function useTermProject(opts?: TermProjectOptions): TermProject {
  const { sid, presumed = false, cwd } = useTermRail();
  const { card, loading: cardLoading, error: cardError } = useSessionCard(sid ?? "");
  const pending = !!card?.capture_pending;
  // Nothing verified names the project but the terminal's own cwd.
  const own = cwdProject(cwd);
  // Not every answer carries the lane (an older daemon): read it as absent, not as a crash.
  const summary: Partial<SessionCard["summary"]> | undefined = card?.summary;
  // The card's slug is the session row's own, the same one the detail reads. A presumed
  // binding never needs it; an available summary without a slug is a session without a project.
  const cardProject = presumed ? own : validProject(summary?.project_slug);
  const cardAnswers = !!card && !pending && (presumed || cardProject !== null || summary?.available === true);
  const wantDetail = opts?.detail === true || !cardAnswers;
  // The detail bundle only 404s for a live-only session: hold it off until the card has answered
  // and did not say "pending" (a card that FAILED still lets the detail try on its own).
  const { detail, loading: detailLoading } = useSessionDetail(sid && !cardLoading && !pending && wantDetail ? sid : null);
  const base = { presumed, detail, detailLoading };
  if (!sid) return { ...base, project: own, state: "none", loading: false, failed: false };
  if (pending) {
    return {
      ...base,
      project: projectFor({ presumed, cardSlug: summary?.project_slug, cwd }),
      state: "pending",
      loading: false,
      failed: false,
    };
  }
  // A presumed binding already knows its project (the cwd): it never waits on the guessed session.
  if (cardLoading) return { ...base, project: presumed ? own : null, state: "unknown", loading: !presumed, failed: false };
  if (!wantDetail) return { ...base, project: cardProject, state: "captured", loading: false, failed: false };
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
