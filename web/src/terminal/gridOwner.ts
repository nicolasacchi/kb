// FUTERMFIT — who owns the session grid, in words.
//
// The runner records one owner per session: `kb-term` is the relay (every web
// client shares that one name, so it cannot tell windows apart: never say
// "this window"), `local:<pid>` is a `kb-term attach`, null/empty is nobody.
//
// The daemon knows a little more: which browser took the size last, and whether
// that browser still has the terminal open (`grid_browser` in the list). While
// it is another one than this, the owner is ELSEWHERE: a press on Fit takes the
// size as from any web client, but nothing here takes it by only following its
// window.

import { browserId } from "./browserId";

export type OwnerClass = "free" | "web" | "elsewhere" | "local" | "other";

/** The relay's grid-owner name for a grid a web client took (`routes/terms.rs`). */
export const WEB_OWNER = "kb-term";
/** Never on the wire: what `trustedOwner` makes of a web owner that is another browser, still there. */
export const ELSEWHERE_OWNER = "kb-term:elsewhere";
const LOCAL_PREFIX = "local:";

export function ownerClass(owner: string | null | undefined): OwnerClass {
  if (owner === null || owner === undefined || owner === "") return "free";
  if (owner === WEB_OWNER) return "web";
  if (owner === ELSEWHERE_OWNER) return "elsewhere";
  if (owner.startsWith(LOCAL_PREFIX)) return "local";
  return "other";
}

export function ownerLabel(owner: string | null | undefined): string {
  switch (ownerClass(owner)) {
    case "free":
      return "free";
    case "web":
      return "web";
    case "elsewhere":
      return "another browser";
    case "local":
      return "local attach";
    default:
      return owner as string;
  }
}

/** `201x48 · web`; `201x48` alone while the owner is unknown (undefined: no list row yet). */
export function chipText(grid: { cols: number; rows: number }, owner: string | null | undefined): string {
  if (owner === undefined) return `${grid.cols}x${grid.rows}`;
  return `${grid.cols}x${grid.rows} · ${ownerLabel(owner)}`;
}

/**
 * The owner a list row can vouch for, given the grid the stream shows NOW.
 *
 * The `["terms"]` row is a snapshot: after a grid change it keeps the old size
 * (and the old owner) until the next refetch. A row whose size differs from the
 * live grid describes a grid that no longer exists, so it must not say who owns
 * this one: `undefined` (unknown) until the refetch lands, never a stale `free`.
 * A stale row (its holder did not answer) names no owner and may carry the last
 * known size, so it is unknown whatever its size. No row at all is unknown too.
 */
export function trustedOwner(
  row:
    | {
        cols: number | null;
        rows: number | null;
        grid_owner?: string | null;
        stale?: boolean;
        grid_browser?: { id: string; here: boolean };
      }
    | undefined,
  grid: { cols: number; rows: number } | null,
): string | null | undefined {
  if (!row || row.stale) return undefined;
  if (grid && (row.cols !== grid.cols || row.rows !== grid.rows)) return undefined;
  const by = row.grid_browser;
  if (row.grid_owner === WEB_OWNER && by && by.here && by.id !== browserId()) return ELSEWHERE_OWNER;
  return row.grid_owner ?? null;
}

/** The web owns the size, from here or from elsewhere: it can be given back from here. */
export function webOwns(owner: string | null | undefined): boolean {
  const cls = ownerClass(owner);
  return cls === "web" || cls === "elsewhere";
}
