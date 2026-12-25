// The address of the page that compares answers: `/terminals/_compare?t=<id>,<id>`. The question is not in it.

import { openTermParam } from "../../lib/termId";
import { MAX_COLUMNS } from "./lastQuestion";

/** No terminal id has an underscore, so it can never be a terminal's. */
export const COMPARE_PATH = "/terminals/_compare";

export function compareUrl(ids: readonly string[]): string {
  return `${COMPARE_PATH}?t=${ids.slice(0, MAX_COLUMNS).join(",")}`;
}

/** The terminals an address names: each once, at most MAX_COLUMNS; what is no terminal's id is left out. */
export function parseCompare(search: string): string[] {
  const ids = (new URLSearchParams(search).get("t") ?? "").split(",").filter((id) => openTermParam(id) !== null);
  return [...new Set(ids)].slice(0, MAX_COLUMNS);
}
