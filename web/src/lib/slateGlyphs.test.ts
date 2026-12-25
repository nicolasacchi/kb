import { describe, expect, it } from "vitest";
import { Icon } from "@kb/ui/icons";
import {
  KIND_GLYPHS,
  STATE_GLYPHS,
  ageStep,
  authorChip,
  colorForKind,
  glyphForKind,
  glyphForLiveness,
  type SlateColorToken,
} from "./slateGlyphs";
import type { SlateKind, SlateLiveness } from "../api/slateTypes";

// The design's non-negotiable: "Every glyph has a text alternative (the kind
// word), so nothing is conveyed by emoji or colour alone." These cases are
// that sentence, executable. The glyph is a drawn icon, so it cannot turn into
// an empty box on a machine without an emoji font.

const ALL_KINDS: SlateKind[] = [
  "now",
  "warn",
  "take",
  "done",
  "hand",
  "ask",
  "answer",
  "found",
  "idea",
  "tried",
  "drop",
  "mark",
];

const FAMILIES: Record<string, SlateColorToken> = {
  now: "--accent",
  warn: "--accent",
  take: "--blue",
  done: "--blue",
  hand: "--blue",
  ask: "--warn",
  answer: "--warn",
  found: "--ok",
  idea: "--ok",
  tried: "--danger",
  drop: "--ink-mute",
  mark: "--ink-mute",
};

describe("slateGlyphs — every kind and state has a glyph AND a word", () => {
  it("covers all twelve kinds with a non-empty glyph and word", () => {
    expect(Object.keys(KIND_GLYPHS).sort()).toEqual([...ALL_KINDS].sort());
    for (const k of ALL_KINDS) {
      const g = glyphForKind(k);
      expect(Icon[g.icon], `${k} icon is drawn`).toBeTypeOf("function");
      expect(g.word.length, `${k} word`).toBeGreaterThan(0);
      // The word is the digest's own capitalised kind word (Kind::word()),
      // so board and CLI name a post the same thing.
      expect(g.word).toBe(k.toUpperCase());
    }
  });

  it("gives every kind its own icon", () => {
    expect(new Set(ALL_KINDS.map((k) => glyphForKind(k).icon)).size).toBe(ALL_KINDS.length);
  });

  it("assigns every kind the design's colour family", () => {
    for (const k of ALL_KINDS) {
      expect(glyphForKind(k).token, `${k} family`).toBe(FAMILIES[k]);
      expect(colorForKind(k)).toBe(`var(${FAMILIES[k]})`);
    }
  });

  it("colours are tokens.css custom-property NAMES, never literals", () => {
    for (const g of [
      ...Object.values(KIND_GLYPHS),
      ...Object.values(STATE_GLYPHS),
    ]) {
      expect(g.token).toMatch(/^--[a-z]+(-[a-z]+)*$/);
    }
  });

  it("covers every state badge with a glyph and a word", () => {
    const states = ["pin", "mark", "contested", "live", "stale", "expired", "human"];
    expect(Object.keys(STATE_GLYPHS).sort()).toEqual([...states].sort());
    for (const s of states) {
      const g = STATE_GLYPHS[s as keyof typeof STATE_GLYPHS];
      expect(Icon[g.icon], `${s} icon is drawn`).toBeTypeOf("function");
      expect(g.word.length).toBeGreaterThan(0);
    }
  });

  it("maps each liveness value to its own badge, with `stale?` honest about being derived", () => {
    const l: SlateLiveness[] = ["live", "stale", "expired"];
    const words = l.map((v) => glyphForLiveness(v).word);
    expect(words).toEqual(["live", "stale?", "expired"]);
    expect(new Set(l.map((v) => glyphForLiveness(v).icon)).size).toBe(3);
  });

  it("an unknown wire kind degrades to a plain note plus the raw word, never a blank card", () => {
    const g = glyphForKind("sketch" as SlateKind);
    expect(g.icon).toBe("Note");
    expect(g.word).toBe("SKETCH");
  });
});

describe("slateGlyphs — age steps", () => {
  it("steps at 8 hours and at 2 days", () => {
    expect(ageStep(0)).toBe("fresh");
    expect(ageStep(8 * 3600 - 1)).toBe("fresh");
    expect(ageStep(8 * 3600)).toBe("aged");
    expect(ageStep(2 * 86400 - 1)).toBe("aged");
    expect(ageStep(2 * 86400)).toBe("old");
    expect(ageStep(400 * 86400)).toBe("old");
  });

  it("a nonsense age reads as fresh", () => {
    expect(ageStep(Number.NaN)).toBe("fresh");
    expect(ageStep(-5)).toBe("fresh");
  });
});

describe("slateGlyphs — the author chip", () => {
  it("prefers the daemon's own composed tag", () => {
    expect(
      authorChip({ origin: "agent", harness: "codex", session_short: "8f2a", tag: "codex/8f2a" }),
    ).toBe("codex/8f2a");
  });
  it("falls back per origin when a row predates `tag`", () => {
    expect(authorChip({ origin: "human", harness: "spa", session_short: "" })).toBe("you");
    expect(
      authorChip({ origin: "import", harness: "job", session_short: "", job_id: "01M11" }),
    ).toBe("job:01M11");
    expect(
      authorChip({ origin: "agent", harness: "claude", session_short: "4b7e" }),
    ).toBe("claude/4b7e");
    // Legacy provenance: kimi support was removed, but an old slate post
    // that names it still renders its label verbatim.
    expect(authorChip({ origin: "agent", harness: "kimi", session_short: "" })).toBe("kimi");
  });
});
