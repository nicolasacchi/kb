// Edge decoding for list reads (BPH A2). A wire row that does not have the
// shape the app needs is dropped AT THE API EDGE and counted, so a render or an
// effect of an app-wide host (the notifier, the nav) never meets it. The
// guards are tiny and hand-written on purpose: they read only the fields a
// consumer needs, and the TYPES they produce come from the generated wire
// types (a guard is never the source of a field's type).
//
// A decoder must keep a row the operator can still act on: a stale terminal
// (every runner fact null) is a valid row with null facts, not a drop.

export function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** A string, else null. */
export function str(v: unknown): string | null {
  return typeof v === "string" ? v : null;
}

/** A finite number, else null. */
export function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

/** One of `allowed`, else null. */
export function oneOf<T extends string>(v: unknown, allowed: readonly T[]): T | null {
  return typeof v === "string" && (allowed as readonly string[]).includes(v) ? (v as T) : null;
}

/**
 * Decode every element of a wire array. An element the decoder refuses
 * (returns null for, or throws on) is dropped and counted; its siblings are
 * kept. A value that is not an array decodes to no rows and no drops.
 */
export function decodeRows<T>(raw: unknown, decodeRow: (row: unknown) => T | null): { ok: T[]; dropped: number } {
  if (!Array.isArray(raw)) return { ok: [], dropped: 0 };
  const ok: T[] = [];
  let dropped = 0;
  for (const item of raw) {
    let row: T | null = null;
    try {
      row = decodeRow(item);
    } catch {
      row = null;
    }
    if (row === null) dropped += 1;
    else ok.push(row);
  }
  return { ok, dropped };
}
