// LISTMARKS — the letters the mini rail drew last, kept for as long as the tab
// is open. The rail unmounts whenever the list opens or another page is shown,
// and a terminal must come back with the letters the operator has learned. Not
// stored: a reload starts from the names alone (`railTiles.ts`).

import { tileLetters, type TileRow, type TileText } from "./railTiles";

let last: ReadonlyMap<string, TileText> = new Map();

/** The letters of the tiles to draw now; asked again with the same rows it answers the same. */
export function railLetters(rows: readonly TileRow[]): ReadonlyMap<string, TileText> {
  // No tile at all says nothing about the names (the list has not arrived): what is known stays.
  if (rows.length > 0) last = tileLetters(rows, last);
  return rows.length > 0 ? last : new Map();
}

export function __resetRailLetters(): void {
  last = new Map();
}
