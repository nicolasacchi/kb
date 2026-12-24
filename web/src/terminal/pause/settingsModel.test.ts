import { describe, expect, it } from "vitest";
import { IDLE_CHOICES, PAUSE_DEFAULTS, PRESETS, nextMode, presetOf, readPauseSettings, withPauseSettings } from "./settingsModel";
import { pauseCopy } from "./pauseCopy";

describe("readPauseSettings", () => {
  it("an empty or odd config reads as the code defaults (off)", () => {
    for (const c of [undefined, null, {}, [], "x", { terminal: 3 }, { terminal: { pause: [] } }]) {
      expect(readPauseSettings(c)).toEqual(PAUSE_DEFAULTS);
    }
    expect(PAUSE_DEFAULTS.mode).toBe("off");
  });
  it("reads the keys and ignores the wrong types", () => {
    expect(readPauseSettings({ terminal: { pause: { mode: "dry_run", idle_secs: 3600, arm_psi: 20, arm_swap_pct: 65, notify: false } } })).toEqual({
      mode: "dry_run",
      idle_secs: 3600,
      arm_psi: 20,
      arm_swap_pct: 65,
      notify: false,
    });
    const s = readPauseSettings({ terminal: { pause: { mode: "turbo", idle_secs: "30", arm_psi: -1, notify: "yes" } } });
    expect(s).toEqual(PAUSE_DEFAULTS);
  });
});

describe("presets", () => {
  it("three presets, matching the design numbers, and the idle choices match the copy", () => {
    expect(PRESETS.map((p) => [p.id, p.psi, p.swap])).toEqual([
      ["early", 20, 65],
      ["balanced", 30, 70],
      ["late", 40, 75],
    ]);
    expect(IDLE_CHOICES).toEqual(pauseCopy.settings.idleChoices.map((c) => c.secs));
  });
  it("a hand-edited pair is no preset", () => {
    expect(presetOf({ arm_psi: 30, arm_swap_pct: 70 })).toBe("balanced");
    expect(presetOf({ arm_psi: 31, arm_swap_pct: 70 })).toBeNull();
  });
});

describe("nextMode", () => {
  it("the first enable from Off lands in Show only", () => {
    expect(nextMode("off", "on")).toEqual({ mode: "dry_run", startedInShowOnly: true });
  });
  it("every other choice is taken as it is", () => {
    expect(nextMode("dry_run", "on")).toEqual({ mode: "on", startedInShowOnly: false });
    expect(nextMode("on", "off")).toEqual({ mode: "off", startedInShowOnly: false });
    expect(nextMode("off", "dry_run")).toEqual({ mode: "dry_run", startedInShowOnly: false });
  });
});

describe("withPauseSettings", () => {
  it("touches terminal.pause only and does not mutate its input", () => {
    const cfg = { server: { port: 1 }, terminal: { enabled: true, pause: { mode: "off", idle_secs: 1800 } } };
    const copy = JSON.parse(JSON.stringify(cfg));
    const out = withPauseSettings(cfg, { mode: "dry_run" });
    expect(cfg).toEqual(copy);
    expect(out).toEqual({ server: { port: 1 }, terminal: { enabled: true, pause: { mode: "dry_run", idle_secs: 1800 } } });
  });
  it("builds the nesting when the config has none", () => {
    expect(withPauseSettings(null, { notify: false })).toEqual({ terminal: { pause: { notify: false } } });
  });
});
