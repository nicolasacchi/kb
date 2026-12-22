// TERMUI - which title-bar icons fold into the More menu when the bar is too narrow. Pure: widths
// in, the folded ids out. No DOM, no React, no memory: the answer depends only on the widths it is
// handed (an icon's width is the same shown or folded), so it needs no hysteresis and cannot
// oscillate. The header measures once per resize and asks again.

export interface FoldItem {
  id: string;
  /** Icons of one group sit side by side; a rule separates two groups. */
  group: string;
  /** The room the icon takes in the bar, in px. */
  width: number;
  /** 0: never folded. Otherwise the HIGHEST number folds first. */
  keep: number;
  /** The icon asks for attention now (Fit, while the grid does not match the window): not folded, whatever its `keep`. */
  hold?: boolean;
}

/** The toolbar's width with these icons showing: their widths plus one rule per boundary between groups. */
export function toolsWidth(items: readonly FoldItem[], rule: number): number {
  let width = 0;
  let last: string | null = null;
  for (const it of items) {
    if (last !== null && it.group !== last) width += rule;
    width += it.width;
    last = it.group;
  }
  return width;
}

/**
 * The ids to fold so the toolbar fits `room`, in the order they fold: the highest `keep` first, and
 * of two with the same `keep` the one further right. Icons with `keep` 0 or a `hold` never fold, so
 * the result may still not fit: then the bar's text gives way (the name shrinks toward its last floor).
 * `items` are the icons on offer, in bar order.
 */
export function foldBar(items: readonly FoldItem[], room: number, rule: number): string[] {
  const order = items
    .map((it, at) => ({ it, at }))
    .filter((x) => x.it.keep > 0 && x.it.hold !== true)
    .sort((a, b) => b.it.keep - a.it.keep || b.at - a.at);
  const folded: string[] = [];
  let shown = items;
  for (const { it } of order) {
    if (toolsWidth(shown, rule) <= room) break;
    folded.push(it.id);
    shown = shown.filter((x) => x !== it);
  }
  return folded;
}
