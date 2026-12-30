import type { Density } from "../../api/prefs";

/** The heights of a document row in px, one number for the list that draws only what is in sight and for the boxes. */
export function docRowHeight(density: Density, phone: boolean): number {
  const compact = density === "compact";
  if (phone) return compact ? 48 : 60;
  return compact ? 36 : 56;
}
