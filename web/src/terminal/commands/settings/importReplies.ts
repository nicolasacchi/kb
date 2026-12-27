// CMDKEYS: the one-shot move of the browser-local quick replies
// (`kb.term.quickReplies`) into the daemon's command overlay. Pure: the caller
// does the PUT (with If-Match) and clears the local key only on success.
import type { OverlayPut } from "../../../api/generated/OverlayPut";
import { REPLIES_KEY, normalizeReplies } from "../../phone/QuickReplies";
import { effectiveCatalogue, forHarness, wordOf } from "../catalog";
import { EDITOR_HARNESSES, hideDefault, sameOverlay, upsertItem } from "./overlayOps";

export const REPLIES_GROUP_ID = "replies";
export const REPLIES_GROUP_LABEL = "Quick replies";

/** FNV-1a (32 bit) of the UTF-16 code units, 8 lowercase hex digits. Deterministic and dependency-free. */
export function replyHash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}

export function replyItemId(text: string): string {
  return `qr-${replyHash(text)}`;
}

/**
 * The overlay that makes the effective `reply` items of every editor harness
 * equal the local list: each local reply not already offered (by text) is
 * added as a `qr-<hash>` item in the `replies` group, and each SHIPPED reply
 * (still unchanged and visible) whose text is not in the local list is hidden.
 * The shipped words that go along with messages stay: a local list never had any.
 * An overlay reply the operator wrote or edited in the catalogue is never
 * touched. Idempotent: importing twice yields the same overlay.
 */
export function importOverlay(overlay: OverlayPut, localReplies: readonly string[]): OverlayPut {
  const local = [...new Set(localReplies)];
  let next = overlay;
  for (const harness of EDITOR_HARNESSES) {
    const replies = forHarness(effectiveCatalogue(next), harness).filter((e) => e.item.kind === "reply");
    const present = new Set(replies.map((e) => e.item.text ?? ""));
    for (const text of local) {
      if (present.has(text)) continue;
      next = upsertItem(next, harness, REPLIES_GROUP_ID, REPLIES_GROUP_LABEL, {
        id: replyItemId(text),
        kind: "reply",
        label: text,
        text,
      });
      present.add(text);
    }
    for (const e of replies) {
      const text = e.item.text ?? "";
      if (e.item.origin === "default" && wordOf(text) === null && !local.includes(text)) {
        next = hideDefault(next, harness, e.item.id);
      }
    }
  }
  return next;
}

/** Whether importing `localReplies` would change the overlay (the banner's condition). */
export function importWouldChange(overlay: OverlayPut, localReplies: readonly string[]): boolean {
  return localReplies.length > 0 && !sameOverlay(importOverlay(overlay, localReplies), overlay);
}

/** The browser-local reply list, or null when the key is absent, unreadable, not a list, or empty after normalising. */
export function readLocalReplies(): string[] | null {
  try {
    const raw = window.localStorage.getItem(REPLIES_KEY);
    if (raw === null) return null;
    const v: unknown = JSON.parse(raw);
    if (!Array.isArray(v)) return null;
    const list = normalizeReplies(v);
    return list.length > 0 ? list : null;
  } catch {
    return null;
  }
}

/** Stop using the local list (called only after the overlay PUT succeeded). */
export function clearLocalReplies(): void {
  try {
    window.localStorage.removeItem(REPLIES_KEY);
  } catch {
    // storage blocked: the list stays, the chips already follow the catalogue
  }
}
