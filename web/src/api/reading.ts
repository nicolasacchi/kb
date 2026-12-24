// RP-track — client for the per-artifact reading summary
// (GET /api/kb/{kb}/artifacts/{id}/reading). Best-effort: a 404 / bad JSON /
// daemon hiccup resolves to null so the Detail view degrades to no heatmap.
import { currentDaemonBase } from "./base";
// Wire types are the generated ts-rs bindings (kb-core/src/reading.rs
// is the source of truth; `just types` regenerates). `sections` is
// absent in the lite view and when nothing was captured — treat as [].
import type { SectionState } from "./generated/SectionState";
import type { ReadingSection } from "./generated/ReadingSection";
import type { ReadingStopPoint } from "./generated/ReadingStopPoint";
import type { ReadingSummary } from "./generated/ReadingSummary";
import type { ReadingMarkBody } from "./generated/ReadingMarkBody";
import type { ReadingPlaceOut } from "./generated/ReadingPlaceOut";
import type { ReadMark } from "./generated/ReadMark";

export type {
  SectionState,
  ReadingSection,
  ReadingStopPoint,
  ReadingSummary,
  ReadingPlaceOut,
  ReadMark,
};

/// PUT /api/kb/{kb}/artifacts/{id}/mark: mark a document read or unread by
/// hand; `null` takes the mark away and brings back what the reading says.
/// Throws on a refusal: a press that did nothing must say so.
export async function putReadMark(
  kb: string,
  id: string,
  mark: ReadMark | null,
): Promise<ReadingPlaceOut> {
  const body: ReadingMarkBody = { mark };
  const r = await fetch(
    `${currentDaemonBase()}/api/kb/${encodeURIComponent(kb)}/artifacts/${encodeURIComponent(
      id,
    )}/mark`,
    {
      method: "PUT",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify(body),
    },
  );
  if (!r.ok) throw new Error(`${r.status} ${r.statusText}`);
  return (await r.json()) as ReadingPlaceOut;
}

export async function fetchReading(
  kb: string,
  id: string,
  opts: { lite?: boolean; signal?: AbortSignal } = {},
): Promise<ReadingSummary | null> {
  try {
    const q = opts.lite ? "?lite=true" : "";
    const r = await fetch(
      `${currentDaemonBase()}/api/kb/${encodeURIComponent(kb)}/artifacts/${encodeURIComponent(
        id,
      )}/reading${q}`,
      { headers: { Accept: "application/json" }, signal: opts.signal },
    );
    if (!r.ok) return null;
    return (await r.json()) as ReadingSummary;
  } catch {
    return null;
  }
}
