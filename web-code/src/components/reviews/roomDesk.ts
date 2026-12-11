// DK-CODEREV-A - the desktop Room's pure plans. The components render from these so the patchset chip
// split and the density tooltip are pinned by plain vitest (web-code has no component test runner).
import type { RoomDensity } from "../../lib/reviewRoom";

/// How many patchset chips the desktop strip shows before the rest go into a menu.
export const PS_CHIPS_MAX = 3;

export interface PatchsetChips<T> {
  /// Chips drawn in the strip, oldest first.
  shown: T[];
  /// Older patchsets reachable from the "earlier" menu, newest first.
  overflow: T[];
}

/// The LAST `max` patchsets are chips; the rest overflow. The active patchset is never hidden: if it is an
/// older one, it takes the oldest chip slot so the strip always shows what the Room is looking at. `all`
/// (compare mode: two picks must stay visible) shows every patchset.
export function patchsetChips<T extends { ps_number: number }>(
  patchsets: T[],
  max: number,
  activeNum?: number | null,
  all = false,
): PatchsetChips<T> {
  if (all || max <= 0 || patchsets.length <= max) return { shown: patchsets.slice(), overflow: [] };
  const tail = patchsets.slice(patchsets.length - max);
  const active = activeNum == null ? undefined : patchsets.find((p) => p.ps_number === activeNum);
  if (active && !tail.includes(active)) {
    const shown = [active, ...tail.slice(1)];
    return { shown, overflow: patchsets.filter((p) => !shown.includes(p)).reverse() };
  }
  return { shown: tail, overflow: patchsets.slice(0, patchsets.length - max).reverse() };
}

/// The findings-rail density toggle's tooltip names the ACTION (what a press does); `aria-pressed` carries
/// the state.
export function densityToggleTitle(density: RoomDensity): string {
  return density === "compact" ? "Switch to comfortable (Space M)" : "Switch to compact (Space M)";
}
