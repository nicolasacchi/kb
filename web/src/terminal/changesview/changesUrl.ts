// Review changes in the address: `/terminals/<id>?changes=<id>`. It names its terminal, because there can be two on
// the page, and with `&changesCopy=` a copy of its repository instead of its own folder. The view lies over the page of its terminal, which stays connected under it.
//
// Opened from that page it is an entry of its own: Back closes it. Opened from another page the entry is the
// terminal's, and closing takes the word out of the address, so the terminal is what stays.

import type { NavigateFunction } from "react-router-dom";
import { openTermParam } from "../../lib/termId";
import { dropFocusIntent } from "../focusIntent";
import { FROM_HUB_STATE, HUB_PATH, buildHubUrl, fromHubState, hubDepth, switchNavOptions } from "../hub/termHub";
import { replacePane, splitUrl } from "../split/splitModel";
import { splitPage } from "../split/splitPage";

export const CHANGES_PARAM = "changes";
export const COPY_PARAM = "changesCopy";

/** On an entry that was put over its own page: closing goes back to that. */
interface OverState {
  changesOver?: true;
}

/** The part of a location that is read here. */
export interface At {
  pathname: string;
  search: string;
  state: unknown;
}

/** The terminal whose changes the address shows, or null. */
export function changesOf(search: string): string | null {
  return openTermParam(new URLSearchParams(search).get(CHANGES_PARAM));
}

/** The copy that is shown (`copies.ts`), or null for the terminal's own folder. */
export function copyOf(search: string): string | null {
  const id = new URLSearchParams(search).get(COPY_PARAM);
  return id !== null && /^[0-9a-f]{16}$/.test(id) ? id : null;
}

/** `search` without the view. */
export function withoutChanges(search: string): string {
  const q = new URLSearchParams(search);
  q.delete(CHANGES_PARAM);
  q.delete(COPY_PARAM);
  const rest = q.toString();
  return rest === "" ? "" : `?${rest}`;
}

const add = (url: string, id: string, copy: string | null): string =>
  `${url}${url.includes("?") ? "&" : "?"}${CHANGES_PARAM}=${id}${copy === null ? "" : `&${COPY_PARAM}=${copy}`}`;

/** Open the changes of terminal `id` from the page at `at`: of its own folder, or of `copy`. */
export function openChanges(navigate: NavigateFunction, at: At, id: string, copy: string | null = null): void {
  // The view takes the keyboard, not the terminal under it.
  dropFocusIntent();
  const page = splitPage();
  if (at.pathname === buildHubUrl({ id }) || page?.ids.includes(id) === true) {
    const depth = hubDepth(at.state);
    const state: OverState = { ...(depth > 0 ? fromHubState(depth + 1) : {}), changesOver: true };
    return void navigate(add(`${at.pathname}${withoutChanges(at.search)}`, id, copy), { state });
  }
  const url = page === null ? buildHubUrl({ id }) : splitUrl(replacePane(page.ids, page.active, id));
  void navigate(add(url, id, copy), at.pathname === HUB_PATH ? { state: FROM_HUB_STATE } : switchNavOptions(at.state));
}

/** Show another copy in the view at `at`. The entry stays the one it is: Back still closes the view. */
export function showCopy(navigate: NavigateFunction, at: At, copy: string | null): void {
  const q = new URLSearchParams(at.search);
  if (copy === null) q.delete(COPY_PARAM);
  else q.set(COPY_PARAM, copy);
  void navigate({ pathname: at.pathname, search: `?${q.toString()}` }, { replace: true, state: at.state });
}

/** Close the view at `at`. */
export function closeChanges(navigate: NavigateFunction, at: At): void {
  if ((at.state as OverState | null)?.changesOver === true) return void navigate(-1);
  void navigate({ pathname: at.pathname, search: withoutChanges(at.search) }, { replace: true, state: at.state });
}
