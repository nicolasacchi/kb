// The contrast slider (kb-code's): apart from `apply.ts`, because kb has none and would load the colour arithmetic.
import { fromOklch, parseHex, toHex, toOklch } from "./derive";

export const CONTRAST_MIN = -2;
export const CONTRAST_MAX = 2;
/// One contrast step is this much OKLCH lightness on the background roles.
export const CONTRAST_STEP_L = 0.018;

const CONTRAST_BG_ROLES = ["bg", "bg-panel", "bg-panel-2", "bg-card", "bg-card-hi"];

/// Apply the contrast slider as inline OKLCH lightness deltas on the five
/// background roles. The inline properties are REMOVED first so the read
/// back sees the theme's own value, never a previous delta compounding on
/// itself. The arithmetic is done in JS (not `oklch(from …)` in CSS) so the
/// result is a plain hex a browser without relative-colour support still
/// paints, and so the value is the same one `theme lint` would measure.
export function applyContrast(delta: number): void {
  const root = document.documentElement;
  for (const role of CONTRAST_BG_ROLES) root.style.removeProperty(`--${role}`);
  if (!delta) return;
  const cs = getComputedStyle(root);
  for (const role of CONTRAST_BG_ROLES) {
    const raw = cs.getPropertyValue(`--${role}`).trim();
    if (!/^#[0-9a-fA-F]{6}$/.test(raw)) continue;
    const lch = toOklch(parseHex(raw));
    // Positive contrast pushes surfaces AWAY from the ink: darker on a dark
    // theme, lighter on a light one. `lch.l < 0.5` is the cheap, stable test
    // for which side of the ramp this palette sits on.
    const dir = lch.l < 0.5 ? -1 : 1;
    const l = Math.max(0, Math.min(1, lch.l + dir * delta * CONTRAST_STEP_L));
    root.style.setProperty(`--${role}`, toHex(fromOklch({ l, c: lch.c, h: lch.h })));
  }
}
