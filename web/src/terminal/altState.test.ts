// ALTSCREEN1 - the parser-derived alt-screen / mouse tracker, over a fake parser.

import { describe, expect, it } from "vitest";
import { osc52ClipboardText } from "./clipboard";
import {
  MOUSE_RESET,
  NO_ALT,
  altStateOf,
  attachAltState,
  sgrClick,
  sgrWheel,
  wantsWheelReports,
  type AltTerm,
} from "./altState";

type Handler = (params: (number | number[])[]) => boolean | Promise<boolean>;

/** A fake terminal whose parser dispatches `CSI ? Pm h|l` to the registered handlers. */
function fake(initialType = "normal") {
  const handlers: Record<string, Handler[]> = { h: [], l: [] };
  const writes: string[] = [];
  const buffer = { active: { type: initialType } };
  const term: AltTerm & { feed(s: string): boolean[] } = {
    parser: {
      registerCsiHandler(id, cb) {
        expect(id.prefix).toBe("?");
        handlers[id.final]!.push(cb);
        return { dispose: () => void handlers[id.final]!.splice(handlers[id.final]!.indexOf(cb), 1) };
      },
    },
    write: (d) => void writes.push(d),
    buffer,
    feed(s: string) {
      const results: boolean[] = [];
      for (const m of s.matchAll(/\x1b\[\?([0-9;]+)([hl])/g)) {
        const params = m[1]!.split(";").map(Number);
        // Like xterm: the screen switch happens when the sequence is acted on.
        if (params.some((p) => p === 47 || p === 1047 || p === 1049)) buffer.active.type = m[2] === "h" ? "alternate" : "normal";
        for (const h of handlers[m[2]!]!) results.push(h(params) as boolean);
      }
      return results;
    },
  };
  return { term, writes, buffer, handlers };
}

const flush = (): Promise<void> => new Promise((r) => queueMicrotask(r));

describe("attachAltState", () => {
  it("tracks the alternate screen from 47 / 1047 / 1049", () => {
    for (const m of [47, 1047, 1049]) {
      const { term, buffer } = fake();
      const h = attachAltState(term);
      term.feed(`\x1b[?${m}h`);
      expect(h.get().alt).toBe(true);
      buffer.active.type = "normal";
      expect(h.get().alt).toBe(false);
    }
  });

  it("tracks each mouse protocol and the SGR encoding; the last enable wins", () => {
    const { term } = fake();
    const h = attachAltState(term);
    for (const [seq, mouse] of [
      ["9", "x10"],
      ["1000", "vt200"],
      ["1002", "drag"],
      ["1003", "any"],
    ] as const) {
      term.feed(`\x1b[?${seq}h`);
      expect(h.get().mouse).toBe(mouse);
    }
    expect(h.get().sgr).toBe(false);
    term.feed("\x1b[?1006h");
    expect(h.get().sgr).toBe(true);
    term.feed("\x1b[?1002l");
    expect(h.get()).toMatchObject({ mouse: "none", sgr: true });
    term.feed("\x1b[?1006l");
    expect(h.get().sgr).toBe(false);
  });

  it("handles several modes in one sequence", () => {
    const { term } = fake();
    const h = attachAltState(term);
    term.feed("\x1b[?1049;1000;1006h");
    expect(h.get()).toEqual({ alt: true, mouse: "vt200", sgr: true });
  });

  it("never swallows a sequence: every handler returns false so xterm still acts", () => {
    const { term } = fake();
    attachAltState(term);
    expect(term.feed("\x1b[?1049h\x1b[?1000h\x1b[?1049l")).toEqual([false, false, false]);
  });

  it("leaving the alternate screen with the mouse still on writes the mouse resets after the chunk", async () => {
    const { term, writes } = fake();
    const h = attachAltState(term);
    term.feed("\x1b[?1049h\x1b[?1000h\x1b[?1006h");
    expect(h.get()).toMatchObject({ mouse: "vt200", sgr: true });
    term.feed("\x1b[?1049l");
    // not re-entrant: nothing is written from inside the handler
    expect(writes).toEqual([]);
    await flush();
    expect(writes).toEqual([MOUSE_RESET]);
    expect(h.get()).toEqual({ alt: false, mouse: "none", sgr: false });
  });

  it("a program that reset its own modes needs no extra write", async () => {
    const { term, writes } = fake();
    attachAltState(term);
    term.feed("\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?1000l\x1b[?1006l\x1b[?1049l");
    await flush();
    expect(writes).toEqual([]);
  });

  it("a mouse enable in the same chunk after the exit cancels the clear", async () => {
    const { term, writes } = fake();
    const h = attachAltState(term);
    term.feed("\x1b[?1049h\x1b[?1000h\x1b[?1049l\x1b[?1049h\x1b[?1002h");
    await flush();
    expect(writes).toEqual([]);
    expect(h.get()).toMatchObject({ alt: true, mouse: "drag" });
  });

  it("an exit that left the screen still alternate (buffer says so) clears nothing", async () => {
    const { term, writes, buffer } = fake();
    attachAltState(term);
    term.feed("\x1b[?1049h\x1b[?1000h");
    term.feed("\x1b[?1049l");
    buffer.active.type = "alternate";
    await flush();
    expect(writes).toEqual([]);
  });

  it("onChange fires when the state differs, not on every sequence", async () => {
    const { term } = fake();
    const seen: string[] = [];
    attachAltState(term, (s) => seen.push(`${s.alt ? "alt" : "main"}/${s.mouse}/${s.sgr}`));
    term.feed("\x1b[?1049h");
    term.feed("\x1b[?1049h");
    term.feed("\x1b[?1000h\x1b[?1006h");
    expect(seen).toEqual(["alt/none/false", "alt/vt200/false", "alt/vt200/true"]);
    term.feed("\x1b[?1049l");
    await flush();
    expect(seen.at(-1)).toBe("main/none/false");
  });

  it("reset() clears the record (a session reset frame)", () => {
    const { term } = fake();
    const h = attachAltState(term);
    term.feed("\x1b[?1049h\x1b[?1000h\x1b[?1006h");
    h.reset();
    expect(h.get()).toMatchObject({ mouse: "none", sgr: false });
  });

  it("altStateOf: untracked and disposed terminals read as the default", () => {
    const { term, handlers } = fake();
    expect(altStateOf(term)).toBe(NO_ALT);
    expect(altStateOf(null)).toBe(NO_ALT);
    const h = attachAltState(term);
    term.feed("\x1b[?1000h");
    expect(altStateOf(term).mouse).toBe("vt200");
    h.dispose();
    expect(altStateOf(term)).toBe(NO_ALT);
    expect(handlers.h).toHaveLength(0);
    expect(handlers.l).toHaveLength(0);
  });

  it("a terminal without a buffer falls back to the parser's alt flag", () => {
    const { term } = fake();
    delete (term as { buffer?: unknown }).buffer;
    const h = attachAltState(term);
    term.feed("\x1b[?1049h");
    expect(h.get().alt).toBe(true);
  });
});

describe("report bytes", () => {
  it("wheel up is button 64, down is 65, press only, clamped into the grid", () => {
    expect(sgrWheel(true, 12, 5, 80, 24)).toBe("\x1b[<64;12;5M");
    expect(sgrWheel(false, 12, 5, 80, 24)).toBe("\x1b[<65;12;5M");
    expect(sgrWheel(true, 0, 99, 80, 24)).toBe("\x1b[<64;1;24M");
  });

  it("a click is a press then a release at one cell", () => {
    expect(sgrClick(3, 4, 80, 24)).toBe("\x1b[<0;3;4M\x1b[<0;3;4m");
  });

  it("only vt200 and stronger protocols want wheel reports", () => {
    const s = (mouse: "none" | "x10" | "vt200" | "drag" | "any") => ({ alt: true, mouse, sgr: true });
    expect(wantsWheelReports(s("none"))).toBe(false);
    expect(wantsWheelReports(s("x10"))).toBe(false);
    for (const m of ["vt200", "drag", "any"] as const) expect(wantsWheelReports(s(m))).toBe(true);
  });
});

describe("OSC 52 from an alternate-screen program", () => {
  const payload = `c;${btoa("synthetic-copy")}`;
  it("reaches the clipboard path inside the 10 s typing window", () => {
    const now = 1_000_000;
    expect(osc52ClipboardText(payload, now - 9_000, now)).toBe("synthetic-copy");
  });
  it("does not reach it outside the window (a never-typing viewer)", () => {
    const now = 1_000_000;
    expect(osc52ClipboardText(payload, now - 11_000, now)).toBeNull();
    expect(osc52ClipboardText(payload, 0, now)).toBeNull();
  });
});
