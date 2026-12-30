// The terminals the open terminal page shows, for everything around it that is not inside a pane: the lists,
// the shortcuts, the notifications, the preview. The page publishes; everybody else reads. Null while the
// open page is no terminal page, on the phone layout and for a terminal alone on its own address: then a
// terminal opens by its own address, as anywhere.
//
// `openTerminal` is how the app opens a terminal by an act of the operator. With two on the page the one
// that opens takes the place of the active pane, and one that is on the page already is made the active pane.

import { useSyncExternalStore } from "react";
import type { NavigateFunction, NavigateOptions } from "react-router-dom";
import { lastShownOther } from "../enginePool";
import { buildHubUrl } from "../hub/termHub";
import { exitPageFullscreen } from "../pageFullscreen";
import { besidePane, otherPane, replacePane, splitUrl, type PaneIds } from "./splitModel";

export interface SplitPage {
  /** The id in the page's path. One that has no terminal leaves the other one alone on the page. */
  readonly pageId: string | null;
  /** Left to right. */
  readonly ids: PaneIds;
  readonly active: string;
  /** The ones in sight: both, or the active one alone in a window too narrow for two. */
  readonly shown: readonly string[];
  readonly activate: (id: string) => void;
}

let page: SplitPage | null = null;
const listeners = new Set<() => void>();

const same = (a: SplitPage | null, b: SplitPage | null): boolean =>
  a === b ||
  (a !== null &&
    b !== null &&
    a.pageId === b.pageId &&
    a.active === b.active &&
    a.activate === b.activate &&
    a.ids.join(" ") === b.ids.join(" ") &&
    a.shown.join(" ") === b.shown.join(" "));

export function publishSplit(next: SplitPage | null): void {
  if (same(page, next)) return;
  page = next;
  for (const fn of [...listeners]) fn();
}

export function splitPage(): SplitPage | null {
  return page;
}

function subscribe(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

export function useSplitPage(): SplitPage | null {
  return useSyncExternalStore(subscribe, splitPage, splitPage);
}

/** The terminal beside the active one, for a list that marks both; null without one. */
export function useBesideId(): string | null {
  return useSyncExternalStore(
    subscribe,
    () => (page === null ? null : otherPane(page.ids, page.active)),
    () => null,
  );
}

/** Whether `id` is one of two terminals in sight now. */
export function useInSight(id: string | null): boolean {
  return useSyncExternalStore(
    subscribe,
    () => id !== null && page !== null && page.shown.includes(id),
    () => false,
  );
}

/** The router state of an entry that names the pane it makes active. The page reads it when the entry is entered. */
export function withPane(state: unknown, id: string): object {
  return { ...(typeof state === "object" && state !== null ? state : {}), pane: id };
}

/** The pane an entry names, or null. */
export function paneOfState(state: unknown): string | null {
  const id = (state as { pane?: unknown } | null | undefined)?.pane;
  return typeof id === "string" ? id : null;
}

/** Open terminal `id`. `from` is the pane it takes the place of, when that is not the active one. */
export function openTerminal(navigate: NavigateFunction, id: string, opts?: NavigateOptions, from?: string): void {
  const p = page;
  if (p === null) return void navigate(buildHubUrl({ id }), opts);
  if (p.ids.includes(id)) return p.activate(id);
  const gone = from !== undefined && p.ids.includes(from) ? from : p.active;
  void navigate(splitUrl(replacePane(p.ids, gone, id)), opts);
}

/** The terminal `id` would open beside when no terminal page says it: the one this tab looked at last. */
export function besideAnchor(id: string): string | null {
  return lastShownOther(id);
}

/**
 * Open `id` beside `anchor`, the terminal on the page (or, on the Terminals page, `besideAnchor`). It is the
 * active pane afterwards. With two open it takes the place of the one that is not `anchor`. The operator asks to
 * see both, so full screen ends.
 */
export function openBeside(navigate: NavigateFunction, anchor: string, id: string, opts?: NavigateOptions): void {
  const p = page;
  if (p !== null && p.ids.includes(id)) return p.activate(id);
  if (id === anchor) return;
  const ids: PaneIds = p !== null && p.ids.includes(anchor) ? p.ids : [anchor];
  exitPageFullscreen();
  void navigate(splitUrl(besidePane(ids, anchor, id)), { ...opts, state: withPane(opts?.state, id) });
}

/** The terminal that stays on the page when `id` closes; null when `id` is not one of two. */
export function staysOpen(id: string): string | null {
  return page === null ? null : otherPane(page.ids, id);
}

/** A pane under another one's full screen is on the page but not in sight. The phone's full screen has no cover. */
export function paneCovered(id: string): boolean {
  const pane = document.querySelector(`[data-kb-pane="${id}"]`);
  if (pane === null) return false;
  const cover = document.querySelector("[data-kb-pane][data-kb-cover]");
  return pane.closest("[inert]") !== null || (cover !== null && cover !== pane);
}

/** The terminals the reader sees now, on the page of terminal `pageId` (null: no terminal page). */
export function seenTerminals(p: SplitPage | null, pageId: string | null): ReadonlySet<string> {
  if (p === null || pageId !== p.pageId) return new Set(pageId === null ? [] : [pageId]);
  return new Set(p.shown.filter((id) => !paneCovered(id)));
}
