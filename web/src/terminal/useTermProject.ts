// BINDFIX — what a rail tab may ask the daemon about "this terminal's
// project", in the three states a terminal can be in: nothing bound (S0), a
// session known only from hook beats with no capture yet (S1, the card's
// `capture_pending`), and a captured session (S2). The server names the
// project by the terminal's own folder, a copy by its main folder; that name
// holds in every state, so nothing changes while a session is read. Where it
// names none, the project comes from the cwd until a verified session says it;
// a presumed (hinted) session never supplies it, so no write is ever keyed on
// the guess.

import { useSessionCard } from "../hooks/useSessionCard";
import { useSessionHead } from "../hooks/useSessionHead";
import type { SessionDetail } from "../api/sessions";
import { folderProject, projectFor } from "./binding";
import { validProject } from "./prompts/promptsModel";
import { useTermRail } from "./rail/context";

export type TermSessionState = "none" | "pending" | "captured" | "unknown";

export interface TermProject {
  /** A valid project slug (board, prompt queue), or null when none can be named. */
  project: string | null;
  /** The server named it by the terminal's folder (never set by a caller that has only the cwd). */
  named: boolean;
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
  /** Read the session again, after `failed`. */
  retry: () => void;
}

export function useTermProject(): TermProject {
  const { sid, presumed = false, cwd, project: fromServer } = useTermRail();
  const { card, loading: cardLoading, error: cardError, retry: cardAgain } = useSessionCard(sid ?? "");
  const pending = !!card?.capture_pending;
  // The session's own row, never the ten-request detail bundle: the number of the Now tab keeps this
  // hook mounted for as long as a terminal is on the page. The read only 404s for a live-only session: hold
  // it off until the card has answered and did not say "pending" (a card that FAILED still lets it
  // try on its own).
  const head = useSessionHead(sid && !cardLoading && !pending ? sid : null);
  const { detail, loading: detailLoading } = head;
  const retry = (): void => {
    if (cardError) cardAgain();
    head.retry();
  };
  const named = validProject(fromServer);
  const base = { presumed, detail, detailLoading, retry, named: named !== null };
  // Without a verified session only the terminal's own folder names the project.
  const own = folderProject({ project: named, cwd });
  if (!sid) return { ...base, project: own, state: "none", loading: false, failed: false };
  if (pending) {
    return {
      ...base,
      project: named ?? projectFor({ presumed, cardSlug: card?.summary.project_slug, cwd }),
      state: "pending",
      loading: false,
      failed: false,
    };
  }
  // A named project, and that of a presumed binding (the cwd), is known already: neither waits on the session.
  const known = presumed ? own : named;
  const loading = known === null && !presumed;
  if (cardLoading) return { ...base, project: known, state: "unknown", loading, failed: false };
  if (detailLoading) return { ...base, project: known, state: "captured", loading, failed: false };
  if (!detail) return { ...base, project: own, state: cardError || !card ? "unknown" : "captured", loading: false, failed: true };
  return {
    ...base,
    project: known ?? (presumed ? null : validProject(detail.project_slug)),
    state: "captured",
    loading: false,
    failed: false,
  };
}
