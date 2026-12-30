// X1 — where a reader came from. The Library records the full URL it was last viewed at (path + query: kb, tags,
// folder, sort, view, …) and Search the URL of the results it last showed, so that the reader's back arrow returns
// to exactly that view instead of the bare default grid. Returning to the same URL also re-hits the
// useScrollRestoration slot, so the scroll position comes back too (#31). Module-level (one tab, ephemeral) — never
// persisted; a fresh tab simply has none and falls back.
//
// Each kind is kept: a search must not cost the way back to the Library. Neither is used blindly. The Library's
// counts only for a document of its own corpus (a directly-opened /a/otherkb/... never jumps to a stale gallery for
// a different kb), and a search only for a document it showed, whatever its corpus (one opened from a terminal never
// jumps to an old search).

import { withKb } from "./navItems";

export interface LastView {
  from: "library" | "search";
  /** The exact path and query: the scroll slot is keyed on it. */
  url: string;
  kb: string | null;
  /** A search only: the documents it showed (`docKey`). */
  docs?: ReadonlySet<string>;
}

/** The newest first; at most one of each kind. */
let views: readonly LastView[] = [];

function remember(view: LastView): void {
  views = [view, ...views.filter((v) => v.from !== view.from)];
}

export const docKey = (kb: string, id: string): string => `${kb}:${id}`;

export function setLastGalleryUrl(url: string, kb: string | null): void {
  remember({ from: "library", url, kb });
}

export function setLastSearchUrl(url: string, kb: string | null, docs: ReadonlySet<string>): void {
  remember({ from: "search", url, kb, docs });
}

/** The Library's own record. */
export function getLastGalleryUrl(): LastView | null {
  return views.find((v) => v.from === "library") ?? null;
}

/** Only for tests: this tab has been nowhere. */
export function forgetLastViews(): void {
  views = [];
}

export interface ReturnTarget {
  to: string;
  label: "Back to search results" | "Back to Library";
}

/** Where the back arrow of the document `id` of `kb` leads. */
export function returnTarget(kb: string, id: string): ReturnTarget {
  const last = views.find((v) => (v.from === "search" ? v.docs?.has(docKey(kb, id)) === true : v.kb === kb));
  return last?.from === "search"
    ? { to: last.url, label: "Back to search results" }
    : { to: last?.url ?? withKb("/", kb), label: "Back to Library" };
}
