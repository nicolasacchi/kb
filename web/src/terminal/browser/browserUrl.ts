// The browser of a terminal in the address: `/terminals/<id>?browser=1`, or `browser=<id>` for one of two on the
// page. How such a view opens and closes: `../layerUrl.ts`.

import type { NavigateFunction } from "react-router-dom";
import { openTermParam } from "../../lib/termId";
import { closeLayer, openLayer, type At } from "../layerUrl";

export const BROWSER_PARAM = "browser";
/** The terminal of the path: what a person or an agent writes by hand. */
export const BROWSER_OF_PAGE = "1";

/** The terminal whose browser the address shows, or null. `first` is the terminal of the path. */
export function browserOf(search: string, first: string | null): string | null {
  const word = new URLSearchParams(search).get(BROWSER_PARAM);
  return word === BROWSER_OF_PAGE ? first : openTermParam(word);
}

export function openBrowser(navigate: NavigateFunction, at: At, id: string): void {
  openLayer(navigate, at, BROWSER_PARAM, id);
}

export const closeBrowser = closeLayer;
