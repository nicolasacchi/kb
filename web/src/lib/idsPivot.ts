// The cap of a "?ids= gallery pivot": a chip that opens the documents of
// another list in the gallery. The `ids=` atom has a HARD 500-id cap on both
// sides (invariant #35), so a longer list is refused with its reason, never cut
// without a word.

/// Mirrors the server/SPA `?ids=` hard cap (invariant #35, W2.3a).
export const GALLERY_IDS_CAP = 500;

/// A group at/over the cap can't be a working `?ids=` pivot at all (the
/// gallery route would 400 it) — the caller renders a disabled chip with
/// an explicit reason instead of silently trimming the id set.
export function isOverIdsCap(ids: readonly string[]): boolean {
  return ids.length > GALLERY_IDS_CAP;
}
