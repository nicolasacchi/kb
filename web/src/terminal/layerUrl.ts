// A view that lies over the page of its terminal and has a word of its own in the address (Review changes, the
// browser). It names its terminal, because there can be two on the page, and that page stays connected under it.
//
// Opened from that page it is an entry of its own: Back closes it. Opened from another page the entry is the
// terminal's, and closing takes the word out of the address, so the terminal is what stays.

import type { NavigateFunction } from "react-router-dom";
import { dropFocusIntent } from "./focusIntent";
import { FROM_HUB_STATE, HUB_PATH, buildHubUrl, fromHubState, hubDepth, switchNavOptions } from "./hub/termHub";
import { replacePane, splitUrl } from "./split/splitModel";
import { splitPage } from "./split/splitPage";

/** The words, one for each view. Only one view is open at a time. */
export const LAYER_PARAMS = ["changes", "browser"] as const;
export type LayerParam = (typeof LAYER_PARAMS)[number];

/** Words that belong to one of the views and go with it: the copy that Review changes shows. */
const LAYER_DETAILS = ["changesCopy"] as const;

/** On an entry that was put over its own page: closing goes back to that. The key is an old one: history has it. */
interface OverState {
  changesOver?: true;
}

/** The part of a location that is read here. */
export interface At {
  pathname: string;
  search: string;
  state: unknown;
}

/** `search` without any such view. */
export function withoutLayer(search: string): string {
  const q = new URLSearchParams(search);
  for (const p of [...LAYER_PARAMS, ...LAYER_DETAILS]) q.delete(p);
  const rest = q.toString();
  return rest === "" ? "" : `?${rest}`;
}

const add = (url: string, param: LayerParam, id: string, detail: string): string =>
  `${url}${url.includes("?") ? "&" : "?"}${param}=${id}${detail}`;

/** Open the view `param` of terminal `id` from the page at `at`. `detail` (`&changesCopy=...`) stands after it. */
export function openLayer(navigate: NavigateFunction, at: At, param: LayerParam, id: string, detail = ""): void {
  // The view takes the keyboard, not the terminal under it.
  dropFocusIntent();
  const page = splitPage();
  if (at.pathname === buildHubUrl({ id }) || page?.ids.includes(id) === true) {
    const depth = hubDepth(at.state);
    const state: OverState = { ...(depth > 0 ? fromHubState(depth + 1) : {}), changesOver: true };
    return void navigate(add(`${at.pathname}${withoutLayer(at.search)}`, param, id, detail), { state });
  }
  const url = page === null ? buildHubUrl({ id }) : splitUrl(replacePane(page.ids, page.active, id));
  void navigate(add(url, param, id, detail), at.pathname === HUB_PATH ? { state: FROM_HUB_STATE } : switchNavOptions(at.state));
}

/** Close the view at `at`. */
export function closeLayer(navigate: NavigateFunction, at: At): void {
  if ((at.state as OverState | null)?.changesOver === true) return void navigate(-1);
  void navigate({ pathname: at.pathname, search: withoutLayer(at.search) }, { replace: true, state: at.state });
}
