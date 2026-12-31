// Review changes in the address: `/terminals/<id>?changes=<id>`, and with `&changesCopy=` a copy of its repository
// instead of its own folder. How such a view opens and closes: `layerUrl.ts`.

import type { NavigateFunction } from "react-router-dom";
import { openTermParam } from "../../lib/termId";
import { closeLayer, openLayer, type At } from "../layerUrl";

export type { At };
export const CHANGES_PARAM = "changes";
export const COPY_PARAM = "changesCopy";

/** The terminal whose changes the address shows, or null. */
export function changesOf(search: string): string | null {
  return openTermParam(new URLSearchParams(search).get(CHANGES_PARAM));
}

/** The copy that is shown (`copies.ts`), or null for the terminal's own folder. */
export function copyOf(search: string): string | null {
  const id = new URLSearchParams(search).get(COPY_PARAM);
  return id !== null && /^[0-9a-f]{16}$/.test(id) ? id : null;
}

/** Open the changes of terminal `id` from the page at `at`: of its own folder, or of `copy`. */
export function openChanges(navigate: NavigateFunction, at: At, id: string, copy: string | null = null): void {
  openLayer(navigate, at, CHANGES_PARAM, id, copy === null ? "" : `&${COPY_PARAM}=${copy}`);
}

/** Show another copy in the view at `at`. The entry stays the one it is: Back still closes the view. */
export function showCopy(navigate: NavigateFunction, at: At, copy: string | null): void {
  const q = new URLSearchParams(at.search);
  if (copy === null) q.delete(COPY_PARAM);
  else q.set(COPY_PARAM, copy);
  void navigate({ pathname: at.pathname, search: `?${q.toString()}` }, { replace: true, state: at.state });
}

/** Close the view at `at`. */
export const closeChanges = closeLayer;
