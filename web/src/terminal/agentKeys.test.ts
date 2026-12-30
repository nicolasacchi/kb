// The chords of an agent: which events are one, and what they send.

import { describe, expect, it } from "vitest";
import { NO_AGENT_KEYS, agentKeyBytes, type ChordEvent } from "./agentKeys";
import { agentKeysNow, extraKeys } from "./harnessCaps";

const ev = (key: string, mods: Partial<ChordEvent> = {}): ChordEvent => ({ key, ctrlKey: true, shiftKey: false, altKey: false, metaKey: false, ...mods });
const OMP = agentKeysNow("omp", undefined, false);

const CHORDS: Array<[string, ChordEvent, string]> = [
  ["Ctrl+Enter", ev("Enter"), "\x1b[13;5u"],
  ["Ctrl+Backspace", ev("Backspace"), "\x1b[127;5u"],
  ["Ctrl+Shift+O", ev("O", { shiftKey: true }), "\x1b[111;6u"],
  ["Ctrl+Shift+O with Caps Lock", ev("o", { shiftKey: true }), "\x1b[111;6u"],
  ["Ctrl+Shift+P", ev("P", { shiftKey: true }), "\x1b[112;6u"],
];

describe("agentKeyBytes", () => {
  it.each(CHORDS)("omp: %s", (_name, e, bytes) => {
    expect(agentKeyBytes(e, OMP)).toBe(bytes);
  });

  it.each(["claude", "codex", "shell", "", "constructor"])("%j has none", (h) => {
    expect(agentKeysNow(h, undefined, false)).toEqual({});
    for (const [name, e] of CHORDS) expect(agentKeyBytes(e, agentKeysNow(h, undefined, false)), name).toBeNull();
  });

  it("every other key stays xterm's: no Ctrl, another letter, Alt or Meta held, a composition", () => {
    for (const e of [
      ev("Enter", { ctrlKey: false }),
      ev("Enter", { ctrlKey: false, shiftKey: true }),
      ev("Enter", { shiftKey: true }),
      ev("Enter", { altKey: true }),
      ev("Enter", { metaKey: true }),
      ev("Enter", { isComposing: true }),
      ev("o"),
      ev("p"),
      ev("c"),
      ev("C", { shiftKey: true }),
      ev("V", { shiftKey: true }),
      ev("F6", { ctrlKey: false }),
      ev("ArrowUp", { ctrlKey: false, altKey: true }),
    ]) {
      expect(agentKeyBytes(e, OMP), JSON.stringify(e)).toBeNull();
    }
    expect(agentKeyBytes(ev("Enter"), NO_AGENT_KEYS)).toBeNull();
  });
});

describe("agentKeysNow", () => {
  it("on the alternate screen only where that is the agent's own", () => {
    expect(agentKeysNow("omp", undefined, true)).toEqual({});
    expect(agentKeysNow("omp", "classic", true)).toEqual({});
    expect(agentKeysNow("omp", "fullscreen", true)).toEqual(OMP);
  });
});

it("omp's keys with a row in More: the same bytes as the chord, and Shift+Up", () => {
  expect(extraKeys("omp").map((k) => [k.label, k.bytes])).toEqual([
    ["Show or hide tool activity", OMP["ctrl+shift+o"]],
    ["Edit the queued message", "\x1b[1;2A"],
  ]);
  for (const h of ["claude", "codex", "", "constructor"]) expect(extraKeys(h), h).toEqual([]);
});
