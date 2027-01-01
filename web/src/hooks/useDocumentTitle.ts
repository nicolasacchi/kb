import { useEffect } from "react";
import { titleWithBadge } from "../lib/termAttention";

const SUFFIX = "kb";

// The route's own title and the attention count (sessions blocked on the
// operator) live here together, so every write to document.title is
// `(n) <title>` and a route change can never drop the badge.
let baseTitle = SUFFIX;
// -1 = unknown: the first resolved count always syncs the OS badge, because an
// installed app's badge outlives the page.
let attention = -1;

// NOTIFYWIRE: terminals that finished a turn and were not opened since. Owned by
// the terminal notify host and summed in on top of the blocked count, so the
// two writers never overwrite each other.
let extra = 0;
// The last total pushed to the app badge (-1 = nothing pushed yet).
let badged = -1;

// WINDOWS: a page of kb that is about one project or group. The name leads the title always, before the count too, so
// that whatever arranges windows by their titles finds it at the same place; the count is of that one's terminals.
// The badge of an installed app stays the total: it is one for all windows.
let windowTitle: { name: string; count: number } | null = null;

function total(): number {
  return Math.max(0, attention) + extra;
}

function apply(): void {
  document.title = windowTitle === null ? titleWithBadge(baseTitle, total()) : `${windowTitle.name}: ${titleWithBadge(baseTitle, windowTitle.count)}`;
}

function syncBadge(): void {
  const next = total();
  if (next === badged || typeof navigator === "undefined") return;
  badged = next;
  try {
    const nav = navigator as Navigator & {
      setAppBadge?: (n: number) => Promise<void>;
      clearAppBadge?: () => Promise<void>;
    };
    // The Badging API is best effort (installed PWAs); a refusal is not an error.
    if (next > 0) void nav.setAppBadge?.(next)?.catch(() => {});
    else void nav.clearAppBadge?.()?.catch(() => {});
  } catch {
    // a synchronous throw must not escape the effect
  }
}

// FUTERMATTN: the "(n) " tab-title prefix and the installed-app badge. Called
// from the live-status consumer; it opens no query or stream of its own.
export function setAttentionCount(n: number): void {
  attention = Number.isFinite(n) ? Math.max(0, Math.floor(n)) : 0;
  apply();
  syncBadge();
}

/** Null: the title of a window that is about everything. */
export function setWindowTitle(next: { name: string; count: number } | null): void {
  windowTitle = next;
  apply();
}

// NOTIFYWIRE: the finished-unseen count, additive to the blocked count above.
export function setExtraAttention(n: number): void {
  const next = Number.isFinite(n) ? Math.max(0, Math.floor(n)) : 0;
  if (next === extra) return;
  extra = next;
  apply();
  // Until the first blocked count resolves, a zero total must not clear an
  // installed app's badge (the first resolved count owns that sync).
  if (attention === -1 && badged === -1 && total() === 0) return;
  syncBadge();
}

// Test seam: forget the published count (back to unknown).
export function resetAttentionForTest(): void {
  attention = -1;
  extra = 0;
  badged = -1;
  windowTitle = null;
}

// Sets document.title to `<title> · kb`, or just "kb" when title is
// null/empty (with the attention prefix when sessions need you). With
// `{ bare: true }` the title is used verbatim (no " · kb" suffix), for pages
// that carry their own full title such as the terminal page. Restores "kb" on
// unmount so a route that doesn't set a title can't leave a stale tab name
// behind; the attention prefix is always recomputed from the live count.
export function useDocumentTitle(
  title: string | null | undefined,
  opts?: { bare?: boolean },
): void {
  const bare = opts?.bare === true;
  useEffect(() => {
    const t = title?.trim();
    baseTitle = t ? (bare ? t : `${t} · ${SUFFIX}`) : SUFFIX;
    apply();
    return () => {
      baseTitle = SUFFIX;
      apply();
    };
  }, [title, bare]);
}
