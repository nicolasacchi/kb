import { baseSha } from "./artifactHost";

export type BuildDrift = "same" | "drift" | "unknown";

const UNKNOWN_STAMPS = new Set(["", "unknown", "0.0.0-dev"]);

function normalise(sha: string | null | undefined): string | null {
  if (sha == null) return null;
  const base = baseSha(sha.trim());
  return UNKNOWN_STAMPS.has(base) ? null : base;
}

/// Compare the bundle's own build stamp with the daemon's. `unknown` when either side
/// carries no usable stamp (empty, `unknown`, the `0.0.0-dev` dev stamp): that case is the
/// existing "stamp missing" warning's business, never this notice's. `-dirty` is ignored,
/// exactly as `verifyAgainstIdentity` ignores it.
export function buildDrift(
  bundleSha: string | null | undefined,
  daemonSha: string | null | undefined,
): BuildDrift {
  const a = normalise(bundleSha);
  const b = normalise(daemonSha);
  if (a === null || b === null) return "unknown";
  return a === b ? "same" : "drift";
}
