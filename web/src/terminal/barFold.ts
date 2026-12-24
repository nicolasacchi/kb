// TERMUI - which title-bar icons fold into the More menu when the bar is too narrow, and what the
// bar's text gives up once they have. Pure: widths in, the folded ids and the text's steps out. No
// DOM, no React, no memory: the answer depends only on the widths it is handed (an icon's or a
// label's width is the same shown or folded), so it needs no hysteresis and cannot oscillate. The
// header measures those widths once per change of content and asks again at every width of the bar.
//
// Two tiers. In the first, icons fold one by one while the text keeps its room (`foldBar`). When
// every one of them has folded and the bar still does not fit, the second tier gives up, in this
// order: the host's label chip; the labels (harness, project); the name down to its floor; an icon
// held for attention; then the icons that only fold last (Conversation, the switcher, Full screen,
// Panels); and at the very end the name's floor. More and Close never fold, and the state pill is never touched
// (`fitBar`).

export interface FoldItem {
  id: string;
  /** Icons of one group sit side by side; a rule separates two groups. */
  group: string;
  /** The room the icon takes in the bar, in px. */
  width: number;
  /** 0: never folded. Otherwise the HIGHEST number folds first. */
  keep: number;
  /** Icons of one unit (the two text sizes) share a `keep` and fold in the same step: never one without the other. */
  unit?: string;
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
  /** What is never given up: the state pill, an open Find, the gaps of what shrinks to nothing. */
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
 * of two with the same `keep` the one further right. Icons of one `unit` fold in one step, in bar
 * order. Icons with `keep` 0 or a `hold` never fold, so the result may still not fit: then the
 * bar's text gives way (the name shrinks toward its last floor). `items` are the icons on offer, in
 * bar order.
 */
export function foldBar(items: readonly FoldItem[], room: number, rule: number): string[] {
  // One step per unit: an icon alone is its own unit, placed where its last icon sits.
  const steps = new Map<string, { its: FoldItem[]; at: number; keep: number }>();
  items.forEach((it, at) => {
    if (!(it.keep > 0) || it.hold === true) return;
    const key = it.unit === undefined ? `icon ${it.id}` : `unit ${it.unit}`;
    const step = steps.get(key);
    if (step) {
      step.its.push(it);
      step.at = at;
    } else steps.set(key, { its: [it], at, keep: it.keep });
  });
  const order = [...steps.values()].sort((a, b) => b.keep - a.keep || b.at - a.at);
  const folded: string[] = [];
  let shown = items;
  for (const { its } of order) {
    if (toolsWidth(shown, rule) <= room) break;
    for (const it of its) folded.push(it.id);
    shown = shown.filter((x) => !its.includes(x));
  }
  return folded;
}

/**
 * Whether going from the folded set `prev` to `next` takes the icon `id` out of the bar: it folds
 * now and had not before. Null (no icon) and an icon that was folded already are not taken.
 */
export function foldTakes(prev: readonly string[], next: readonly string[], id: string | null): boolean {
  return id !== null && next.includes(id) && !prev.includes(id);
}

/** The tiers up to a point: `held` stops before the icons that only fold last (an open Find takes the bar over instead). */
function fitSteps(items: readonly FoldItem[], text: BarText, width: number, rule: number, upTo: "held" | "all"): { fit: BarFit; fits: boolean } {
  let textWidth = text.fixed + text.chip + text.labels + text.name;
  const fold = foldBar(items, width - textWidth, rule);
  const squeeze: Squeeze[] = [];
  const fit: BarFit = { fold, squeeze };
  const fits = (): boolean => toolsWidth(items.filter((it) => !fold.includes(it.id)), rule) + textWidth <= width;
  if (fits()) return { fit, fits: true };
  squeeze.push("chip");
  textWidth = text.fixed + text.labels + text.name;
  if (fits()) return { fit, fits: true };
  squeeze.push("labels");
  textWidth = text.fixed + text.name;
  if (fits()) return { fit, fits: true };
  squeeze.push("name");
  textWidth = text.fixed + text.nameFloor;
  if (fits()) return { fit, fits: true };
  // The icons the first tier spared: one held for attention first (of several, as the first tier
  // would have folded them), then the `last` ones.
  const at = (it: FoldItem): number => items.indexOf(it);
  const held = items.filter((it) => it.keep > 0 && it.hold === true).sort((a, b) => b.keep - a.keep || at(b) - at(a));
  const late = items.filter((it) => it.keep === 0 && (it.last ?? 0) > 0).sort((a, b) => (b.last ?? 0) - (a.last ?? 0) || at(b) - at(a));
  for (const it of upTo === "held" ? held : [...held, ...late]) {
    fold.push(it.id);
    if (fits()) return { fit, fits: true };
  }
  if (upTo === "held") return { fit, fits: false };
  squeeze.push("free");
  textWidth = text.fixed;
  return { fit, fits: fits() };
}

/**
 * The whole bar for `width` px: which icons fold and what the text gives up (see the header). The
 * first tier is `foldBar` with the text at its full room; the second starts only when that folded
 * every icon it may and the bar still does not fit, and stops at the first step that fits. The
 * shown icons plus the text never need more than `width`, unless not even More, Close and the
 * `fixed` text fit (then nothing more can give, and the answer is the last step).
 */
export function fitBar(items: readonly FoldItem[], text: BarText, width: number, rule: number): BarFit {
  return fitSteps(items, text, width, rule, "all").fit;
}

/** A piece of text that shows whole or not at all: the least it is worth showing at, and its whole width. */
export interface TextPiece {
  min: number;
  full: number;
}

/**
 * Everything the bar's text side can take. Beyond `BarText` (what the tiers decide on), the pieces
 * that only ever get the room that is LEFT, so none of them leaves a blank box behind: absent means
 * the bar has no such piece.
 */
export interface BarRoom extends BarText {
  /** The name's whole width (never past its cap): what it grows to once the chips on show have their room. */
  nameFull?: number;
  /** What the state's caption says beside the pill: shown from `min` on, cut short below `full`. */
  caption?: TextPiece;
  /** The status chips, left to right: each one's width with the gap before it. */
  chips?: readonly number[];
  /** The project beside the harness word. */
  project?: TextPiece;
  /** The program's own title. */
  title?: TextPiece;
  /**
   * An open Find: `floor` is its box with room to type in and the match note in its short form (the
   * gap after it included); `note` is what the note's words add.
   */
  find?: { floor: number; note: number };
}

export type Drop = "caption" | "project" | "title";

export interface BarLay extends BarFit {
  /** How many status chips show, from the left. Null: not told (no chip widths were given). */
  chips: number | null;
  /** The pieces that get no room: out of the bar whole, box and gap. */
  drop: Drop[];
  /** `inline`: Find sits beside the bar's content. `over`: it has the whole bar. Null: Find is closed. */
  find: "inline" | "over" | null;
  /** The match note: with its words, or the number alone. */
  note: "full" | "short";
}

/**
 * The whole bar, text and all (`fitBar` decides the icons and the text's steps; this decides who gets
 * the room that is left, and what an open Find does).
 *
 * The room left goes, in order: to the match note's words (only while nothing is folded or given
 * up), to the state's caption (whole before the first chip gets any), to the status chips (each
 * whole, from the left; the first that does not fit ends the row),
 * to the name up to its whole width, to the project, to the program title. A piece that gets less
 * than its least is dropped whole, so nothing is ever a blank box, and what stays blank is the one
 * spring before the toolbar.
 *
 * An open Find is counted at its floor. If the bar cannot hold that floor even with every ordinary
 * icon folded, the labels gone, the name at its floor and a held icon folded, Find takes the bar
 * over (`over`): nothing else is laid out, so nothing is folded and the note has the bar's room.
 * The icons that only fold last (Conversation, the switcher, Full screen, Panels) never fold FOR an
 * open Find.
 */
export function layBar(items: readonly FoldItem[], room: BarRoom, width: number, rule: number): BarLay {
  const find = room.find ?? null;
  const text: BarText = find ? { ...room, fixed: room.fixed + find.floor } : room;
  const { fit, fits } = fitSteps(items, text, width, rule, find ? "held" : "all");
  const pieces = (["caption", "project", "title"] as const).filter((id) => room[id] !== undefined);
  if (find && !fits) {
    return { fold: [], squeeze: [], chips: room.chips ? 0 : null, drop: [], find: "over", note: find.floor + find.note <= width ? "full" : "short" };
  }
  const lay: BarLay = { ...fit, chips: room.chips ? 0 : null, drop: pieces, find: find ? "inline" : null, note: "short" };
  // Once the name is below its 22ch nothing else gets room.
  if (fit.squeeze.includes("name")) return lay;
  const shown = toolsWidth(items.filter((it) => !fit.fold.includes(it.id)), rule);
  const chip = fit.squeeze.includes("chip") ? 0 : text.chip;
  const labels = fit.squeeze.includes("labels") ? 0 : text.labels;
  let left = width - shown - text.fixed - chip - labels - text.name;
  if (!(left > 0)) return lay;
  if (find && fit.fold.length === 0 && fit.squeeze.length === 0 && left >= find.note) {
    lay.note = "full";
    left -= find.note;
  }
  const drop: Drop[] = [];
  const give = (id: Drop, piece: TextPiece | undefined, gone: boolean): void => {
    if (!piece) return;
    // Never into no room at all, and never below the least it is worth showing at.
    if (gone || left <= 0 || left < Math.min(piece.min, piece.full)) drop.push(id);
    else left -= Math.min(left, piece.full);
  };
  // What the state is outranks what the terminal runs: a chip shows only beside a whole caption.
  give("caption", room.caption, false);
  let chips = 0;
  for (const w of room.chips ?? []) {
    if (w > left) break;
    left -= w;
    chips += 1;
  }
  if (room.chips) lay.chips = chips;
  left -= Math.min(left, Math.max(0, (room.nameFull ?? text.name) - text.name));
  // The project goes with the labels; the program title is the last to get any room.
  give("project", room.project, fit.squeeze.includes("labels"));
  give("title", room.title, false);
  lay.drop = drop;
  return lay;
}
