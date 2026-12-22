// TERMUI - which title-bar icons fold into the More menu when the bar is too narrow, and what the
// bar's text gives up once they have. Pure: widths in, the folded ids and the text's steps out. No
// DOM, no React, no memory: the answer depends only on the widths it is handed (an icon's or a
// label's width is the same shown or folded), so it needs no hysteresis and cannot oscillate. The
// header measures once per resize and asks again.
//
// Two tiers. In the first, icons fold one by one while the text keeps its room (`foldBar`). When
// every one of them has folded and the bar still does not fit, the second tier gives up, in this
// order: the host's label chip; the labels (harness, project); the name down to its floor; an icon
// held for attention; then the icons that only fold last (the switcher, Full screen, Panels); and at
// the very end the name's floor. More and Close never fold, and the state pill is never touched
// (`fitBar`).

export interface FoldItem {
  id: string;
  /** Icons of one group sit side by side; a rule separates two groups. */
  group: string;
  /** The room the icon takes in the bar, in px. */
  width: number;
  /** 0: never folded. Otherwise the HIGHEST number folds first. */
  keep: number;
  /**
   * The icon asks for attention now (Fit, while the grid does not match the window): it does not fold
   * with the first tier, whatever its `keep`. In the second tier it folds before the `last` icons.
   */
  hold?: boolean;
  /** Second tier only, for an icon whose `keep` is 0: the HIGHEST number folds first. Absent or 0: never folded. */
  last?: number;
}

/** The room the bar's text side takes, in px, each with the gap that follows it. */
export interface BarText {
  /** What is never given up: the state pill, a caption's floor, an open Find, the gaps of what shrinks to nothing. */
  fixed: number;
  /** The host's label beside the icons (a session binding that is only presumed): the first to go, whole. */
  chip: number;
  /** The harness and project labels: shown whole or not at all. */
  labels: number;
  /** The name while the first tier folds (22ch, or its own width when shorter); 0 without a name. */
  name: number;
  /** The name's floor (10ch, or its own width when shorter): what the second tier leaves it until the very end. */
  nameFloor: number;
}

/** What the text gave up, in order: each step includes the ones before it. */
export type Squeeze = "chip" | "labels" | "name" | "free";

export interface BarFit {
  /** The folded icons, in the order they folded. */
  fold: string[];
  /** `chip`: the host's label is gone. `labels`: so are the harness and the project. `name`: the name is at its floor. `free`: the name has no floor left. */
  squeeze: Squeeze[];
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

/**
 * The whole bar for `width` px: which icons fold and what the text gives up (see the header). The
 * first tier is `foldBar` with the text at its full room; the second starts only when that folded
 * every icon it may and the bar still does not fit, and stops at the first step that fits. The
 * shown icons plus the text never need more than `width`, unless not even More, Close and the
 * `fixed` text fit (then nothing more can give, and the answer is the last step).
 */
export function fitBar(items: readonly FoldItem[], text: BarText, width: number, rule: number): BarFit {
  let textWidth = text.fixed + text.chip + text.labels + text.name;
  const fold = foldBar(items, width - textWidth, rule);
  const squeeze: Squeeze[] = [];
  const fits = (): boolean => toolsWidth(items.filter((it) => !fold.includes(it.id)), rule) + textWidth <= width;
  if (fits()) return { fold, squeeze };
  squeeze.push("chip");
  textWidth = text.fixed + text.labels + text.name;
  if (fits()) return { fold, squeeze };
  squeeze.push("labels");
  textWidth = text.fixed + text.name;
  if (fits()) return { fold, squeeze };
  squeeze.push("name");
  textWidth = text.fixed + text.nameFloor;
  if (fits()) return { fold, squeeze };
  // The icons the first tier spared: one held for attention first (of several, as the first tier
  // would have folded them), then the `last` ones.
  const at = (it: FoldItem): number => items.indexOf(it);
  const held = items.filter((it) => it.keep > 0 && it.hold === true).sort((a, b) => b.keep - a.keep || at(b) - at(a));
  const late = items.filter((it) => it.keep === 0 && (it.last ?? 0) > 0).sort((a, b) => (b.last ?? 0) - (a.last ?? 0) || at(b) - at(a));
  for (const it of [...held, ...late]) {
    fold.push(it.id);
    if (fits()) return { fold, squeeze };
  }
  squeeze.push("free");
  return { fold, squeeze };
}
