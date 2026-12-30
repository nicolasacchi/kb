// FUWEBLAUNCH — the pure rules of launching a kb-term session from the web.
//
// The harness set is the closed set the runner's profile table knows
// (docs/kb-term.md); `cwd` is validated exactly as `POST /api/terms` does
// (`routes/terms.rs` `free_text` + absolute): non-empty, at most 512 bytes,
// no control character, absolute. The SPA never builds an argv and never
// browses the host's directories: suggestions come only from data it already
// holds.

import type { TermWayFrom } from "../api/generated/TermWayFrom";
import type { LaunchBody } from "../api/terms";

export type LaunchHarness = { id: string; label: string; experimental: boolean };

export const LAUNCH_HARNESSES: readonly LaunchHarness[] = [
  { id: "claude", label: "Claude Code", experimental: false },
  { id: "codex", label: "Codex", experimental: false },
  { id: "omp", label: "omp", experimental: false },
  { id: "opencode", label: "OpenCode", experimental: true },
  { id: "grok", label: "Grok", experimental: true },
];

export const DEFAULT_LAUNCH_HARNESS = "claude";
export const CWD_MAX_BYTES = 512;

export function isLaunchHarness(h: string | null | undefined): h is string {
  return !!h && LAUNCH_HARNESSES.some((x) => x.id === h);
}

export function launchHarnessLabel(id: string): string {
  return LAUNCH_HARNESSES.find((h) => h.id === id)?.label ?? id;
}

/// Resolve the stored last choice to a launchable harness (default `claude`).
export function pickLaunchHarness(stored: string | null | undefined): string {
  return isLaunchHarness(stored) ? stored : DEFAULT_LAUNCH_HARNESS;
}

/// `null` when `cwd` is acceptable, else the reason to show. Mirrors the
/// server's check so a request the server would refuse is never sent.
export function validateCwd(cwd: string): string | null {
  if (cwd === "") return "enter a working directory";
  if (new TextEncoder().encode(cwd).length > CWD_MAX_BYTES) {
    return `the path is longer than ${CWD_MAX_BYTES} bytes`;
  }
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(cwd)) return "the path has a control character";
  if (!cwd.startsWith("/")) return "the path must be absolute (start with /)";
  return null;
}

/// The harnesses with a full-screen renderer of their own (`Renderer::has_fullscreen`
/// in `terminal/wire.rs`). Whether THIS runner can launch it is `useCanLaunchFullscreen`.
const FULLSCREEN_HARNESSES: readonly string[] = ["claude", "omp"];

/// The exact `POST /api/terms` body. A New terminal carries no `resume_sid`;
/// a Resume carries exactly the session id (never a bare continue). `renderer`
/// (FSR2) is added ONLY for `"fullscreen"` on a Claude or omp launch: classic is
/// the absent value, and any other harness never carries the key.
export function launchBody(harness: string, cwd: string, resumeSid?: string, renderer?: "classic" | "fullscreen"): LaunchBody {
  const body: LaunchBody = { harness, cwd };
  if (resumeSid !== undefined) body.resume_sid = resumeSid;
  if (renderer === "fullscreen" && FULLSCREEN_HARNESSES.includes(harness)) body.renderer = "fullscreen";
  return body;
}

/// Where a session of ANY tool can go on: `kb sessions handoff` runs in the new
/// terminal, and resumes the session itself while its own tool still has it, or
/// starts a new one from kb's copy of it.
const TAKES_ANY_SESSION: readonly string[] = ["claude", "omp"];

/// The tools a session of `harness` can go on in, its own first.
export function resumeHarnesses(harness: string): string[] {
  const own = isLaunchHarness(harness) ? [harness] : [];
  return [...own, ...TAKES_ANY_SESSION.filter((h) => h !== harness)];
}

/// The body that goes on with the session `sid` in `harness`, one of its
/// [`resumeHarnesses`]. A tool outside [`TAKES_ANY_SESSION`] reads only what it
/// wrote itself. No renderer: a session handed to Claude takes none.
export function continueBody(harness: string, cwd: string, sid: string): LaunchBody {
  return TAKES_ANY_SESSION.includes(harness) ? { harness, cwd, handoff_from: sid } : { harness, cwd, resume_sid: sid };
}

/// The launch of another way. Without `cwd` it opens in the folder of the conversation.
export type WayBody = Pick<LaunchBody, "harness" | "renderer" | "group" | "look" | "own_theme"> & { cwd?: string; way_from: TermWayFrom };

/// The body that opens another way of the conversation `sid`: just before the message `turnId`, or, without one, from
/// where it stands now. `request` names the press. The model is that of the conversation, so none is sent.
export function wayBody(
  harness: string,
  sid: string,
  turnId: string | null,
  request: string,
  at: { cwd?: string | null | undefined; renderer?: string | null | undefined } = {},
): WayBody {
  const body: WayBody = { harness, way_from: { session_id: sid, ...(turnId === null ? {} : { turn_id: turnId }), request } };
  if (at.cwd && validateCwd(at.cwd) === null) body.cwd = at.cwd;
  if (at.renderer === "fullscreen" && FULLSCREEN_HARNESSES.includes(harness)) body.renderer = "fullscreen";
  return body;
}

/// What going on with a session of `from` in `to` does, for the launcher.
export function resumeHow(from: string, to: string): string {
  const tool = launchHarnessLabel(to);
  if (from !== to) return `A new session in ${tool} that starts from kb's copy of this one.`;
  return TAKES_ANY_SESSION.includes(to)
    ? `It goes on where it stopped. If ${tool} does not have it any more, it starts from kb's copy.`
    : `It goes on where it stopped. If ${tool} does not have it any more, choose Claude Code or omp: they start from kb's copy.`;
}

/// Suggestion list: recent launch cwds first, then the cwds of sessions the
/// page already holds; valid, unique, capped.
export function cwdSuggestions(
  recent: readonly string[],
  sessionCwds: readonly (string | null | undefined)[],
  max = 12,
): string[] {
  const out: string[] = [];
  for (const c of [...recent, ...sessionCwds]) {
    if (!c || validateCwd(c) !== null || out.includes(c)) continue;
    out.push(c);
    if (out.length >= max) break;
  }
  return out;
}

/// A terms row is bound once it carries a session id.
export const BOUND_POLL_MS = 2_000;
export const BOUND_DEADLINE_MS = 120_000;
