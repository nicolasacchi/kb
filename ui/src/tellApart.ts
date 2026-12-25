// Names that start alike look the same in a list that cuts them. This finds, for each such row, the one short
// fact that sets it apart (its folder, its branch, its time), and says nothing for a row that needs none.

export interface TellApartItem {
  name: string;
  /** Facts that may tell this item from its neighbours, best first. Empty ones are skipped. */
  hints: readonly (string | null | undefined)[];
}

/** Spaces as a page draws them: a run is one space, none at the ends. */
const drawn = (text: string): string => text.trim().replace(/\s+/g, " ");

/**
 * One entry per item: null when its first `shown` characters are its own, else the first of its hints that no
 * other item with the same start has, else null (nothing it was given tells it apart).
 */
export function tellApart(items: readonly TellApartItem[], shown = 48): (string | null)[] {
  // Two code units are the most one character takes, so this much always holds `shown` of them.
  const starts = items.map((it) => Array.from(drawn(it.name).slice(0, shown * 2)).slice(0, shown).join(""));
  const hints = items.map((it) => [...new Set(it.hints.map((h) => drawn(h ?? "")).filter((h) => h !== ""))]);

  const alike = new Map<string, { items: number; hints: Map<string, number> }>();
  starts.forEach((start, i) => {
    const group = alike.get(start) ?? { items: 0, hints: new Map<string, number>() };
    group.items += 1;
    for (const h of hints[i]) group.hints.set(h, (group.hints.get(h) ?? 0) + 1);
    alike.set(start, group);
  });

  return starts.map((start, i) => {
    const group = alike.get(start);
    if (!group || group.items === 1) return null;
    return hints[i].find((h) => group.hints.get(h) === 1) ?? null;
  });
}
