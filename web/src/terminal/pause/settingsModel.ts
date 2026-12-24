// BPH-S3 — Settings > Terminals > Memory, the pure half: reading `[terminal.pause]` out of the daemon's
// config JSON, the three presets, and the patch that goes back. The editor sends the WHOLE config back on
// save (api/config.ts), so a patch only ever touches `terminal.pause.*` and every other key rides through.
// Raw numbers stay in kb.toml; the page exposes the presets (design 9.4).

/** The three wire words of `[terminal.pause] mode`. */
export type PauseMode = "off" | "dry_run" | "on";

export interface PauseSettings {
  mode: PauseMode;
  idle_secs: number;
  arm_psi: number;
  arm_swap_pct: number;
  notify: boolean;
}

/** The code defaults (design section 10): off, 30 min idle, Balanced, notify on. */
export const PAUSE_DEFAULTS: PauseSettings = { mode: "off", idle_secs: 1800, arm_psi: 30, arm_swap_pct: 70, notify: true };

export type PresetId = "early" | "balanced" | "late";
export const PRESETS: readonly { id: PresetId; psi: number; swap: number }[] = [
  { id: "early", psi: 20, swap: 65 },
  { id: "balanced", psi: 30, swap: 70 },
  { id: "late", psi: 40, swap: 75 },
];

export const IDLE_CHOICES: readonly number[] = [900, 1800, 2700, 3600, 7200];

const isRec = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const posInt = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) && v > 0 ? v : null);

/** `terminal.pause` of a config JSON, total: anything missing or odd reads as the default. */
export function readPauseSettings(config: unknown): PauseSettings {
  const term = isRec(config) && isRec(config.terminal) ? config.terminal : {};
  const p = isRec(term.pause) ? term.pause : {};
  const mode: PauseMode = p.mode === "on" || p.mode === "dry_run" || p.mode === "off" ? p.mode : PAUSE_DEFAULTS.mode;
  return {
    mode,
    idle_secs: posInt(p.idle_secs) ?? PAUSE_DEFAULTS.idle_secs,
    arm_psi: posInt(p.arm_psi) ?? PAUSE_DEFAULTS.arm_psi,
    arm_swap_pct: posInt(p.arm_swap_pct) ?? PAUSE_DEFAULTS.arm_swap_pct,
    notify: typeof p.notify === "boolean" ? p.notify : PAUSE_DEFAULTS.notify,
  };
}

/** The preset the two numbers belong to, or null (hand-edited in kb.toml: shown as such, never overwritten by a view). */
export function presetOf(s: Pick<PauseSettings, "arm_psi" | "arm_swap_pct">): PresetId | null {
  return PRESETS.find((p) => p.psi === s.arm_psi && p.swap === s.arm_swap_pct)?.id ?? null;
}

/**
 * The mode the choice lands on. The first enable from Off lands in Show only (the design's safe first step);
 * choosing On again from Show only turns it on for real. Returns whether the first-enable rule applied.
 */
export function nextMode(current: PauseMode, choice: PauseMode): { mode: PauseMode; startedInShowOnly: boolean } {
  if (current === "off" && choice === "on") return { mode: "dry_run", startedInShowOnly: true };
  return { mode: choice, startedInShowOnly: false };
}

/** A copy of `config` with `terminal.pause` merged with `patch`; nothing else is touched. */
export function withPauseSettings(config: unknown, patch: Partial<PauseSettings>): Record<string, unknown> {
  const base: Record<string, unknown> = isRec(config) ? { ...config } : {};
  const term: Record<string, unknown> = isRec(base.terminal) ? { ...base.terminal } : {};
  const pause: Record<string, unknown> = isRec(term.pause) ? { ...term.pause } : {};
  for (const [k, v] of Object.entries(patch)) if (v !== undefined) pause[k] = v;
  term.pause = pause;
  base.terminal = term;
  return base;
}
