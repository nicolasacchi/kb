// "New since you looked", for the inbox: the newest activity this browser has
// already shown. It is a time the daemon gave with the comments, never this
// device's clock, so a wrong clock cannot hide or invent anything.

import type { InboxItem } from "../api/inbox";

export const INBOX_SEEN_KEY = "kb:inbox:seen";

/// Unix seconds, or null when this browser never showed the inbox (then
/// nothing is called new: everything would be).
export function readInboxSeen(): number | null {
  try {
    const raw = localStorage.getItem(INBOX_SEEN_KEY);
    if (raw === null || raw === "") return null;
    const n = Number(raw);
    return Number.isFinite(n) && n >= 0 ? n : null;
  } catch {
    return null;
  }
}

/// Remember that everything in `items` was on screen. Never goes backwards: an
/// archived or resolved row takes its time with it.
export function markInboxSeen(items: readonly Pick<InboxItem, "updated_at">[]): void {
  const newest = items.reduce((max, i) => Math.max(max, i.updated_at), 0);
  const before = readInboxSeen();
  if (before !== null && before >= newest) return;
  try {
    localStorage.setItem(INBOX_SEEN_KEY, String(newest));
  } catch {
    // Private mode or a full store: nothing is called new next time.
  }
}

export function isNewSince(item: Pick<InboxItem, "updated_at">, seenAt: number | null): boolean {
  return seenAt !== null && item.updated_at > seenAt;
}
