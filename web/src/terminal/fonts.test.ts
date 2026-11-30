import { describe, expect, it } from "vitest";
import { FONT_WAIT_MS, TERM_FONT_FAMILY, TERM_FONT_LOADS, fontGate } from "./fonts";

describe("TERM_FONT_FAMILY", () => {
  it("leads with the app's mono face and carries symbol fallbacks before the generic family", () => {
    expect(TERM_FONT_FAMILY.startsWith('"JetBrains Mono"')).toBe(true);
    expect(TERM_FONT_FAMILY).toContain("Noto Sans Symbols");
    expect(TERM_FONT_FAMILY.endsWith("monospace")).toBe(true);
  });

  it("lists the self-hosted symbol face second, before every system face", () => {
    const names = TERM_FONT_FAMILY.split(",").map((n) => n.trim());
    expect(names[0]).toBe('"JetBrains Mono"');
    expect(names[1]).toBe('"KB Terminal Symbols"');
    expect(names.indexOf('"Noto Sans Symbols 2"')).toBeGreaterThan(1);
    expect(names.indexOf("ui-monospace")).toBeGreaterThan(1);
  });
});

describe("TERM_FONT_LOADS", () => {
  it("asks for every face xterm paints: 400, bold, italic, bold italic and the symbol face", () => {
    const fonts = TERM_FONT_LOADS.map((l) => l.font);
    expect(fonts).toContain('14px "JetBrains Mono"');
    expect(fonts).toContain('bold 14px "JetBrains Mono"');
    expect(fonts).toContain('italic 14px "JetBrains Mono"');
    expect(fonts).toContain('italic bold 14px "JetBrains Mono"');
    expect(new Set(fonts).size).toBe(fonts.length);
  });

  it("gives the symbol face sample text inside its unicode-range (the default text would never load it)", () => {
    const sym = TERM_FONT_LOADS.find((l) => l.font.includes("KB Terminal Symbols"));
    expect(sym?.text).toBeDefined();
    const cps = [...(sym?.text ?? "")].map((c) => c.codePointAt(0) ?? 0);
    expect(cps.some((c) => c >= 0x2500 && c <= 0x259f)).toBe(true);
  });
});

describe("fontGate", () => {
  /** A manual timer: `fire()` runs the pending callback. */
  function timer() {
    let cb: (() => void) | null = null;
    return {
      set: (fn: () => void) => {
        cb = fn;
        return 1;
      },
      clear: () => {
        cb = null;
      },
      fire: () => cb?.(),
    };
  }

  it("is ready at once when there is no FontFaceSet", async () => {
    const g = fontGate(undefined);
    expect(await g.ready).toBe(true);
    await g.done;
  });

  it("loads every face (the symbol face with its sample text) and is ready when they arrive before the bound", async () => {
    const t = timer();
    const loads: Array<[string, string | undefined]> = [];
    const g = fontGate(
      { load: async (font, text) => void loads.push([font, text]) },
      FONT_WAIT_MS,
      t.set,
      t.clear,
    );
    expect(await g.ready).toBe(true);
    await g.done;
    expect(loads.length).toBeGreaterThanOrEqual(5);
    expect(new Set(loads.map(([f]) => f)).size).toBe(loads.length);
    expect(loads.map(([f, x]) => ({ font: f, ...(x === undefined ? {} : { text: x }) }))).toEqual(
      TERM_FONT_LOADS.map((l) => ({ ...l })),
    );
    const sym = loads.find(([f]) => f.includes("KB Terminal Symbols"));
    expect(sym?.[1]).toBe("\u2500");
  });

  it("the bound wins over a slow face, and `done` still fires when it finally loads", async () => {
    const t = timer();
    let release: () => void = () => {};
    const slow = new Promise<void>((r) => {
      release = r;
    });
    const g = fontGate({ load: () => slow }, FONT_WAIT_MS, t.set, t.clear);
    let doneFired = false;
    void g.done.then(() => {
      doneFired = true;
    });
    await Promise.resolve();
    t.fire();
    expect(await g.ready).toBe(false);
    expect(doneFired).toBe(false);
    release();
    await g.done;
    expect(doneFired).toBe(true);
  });

  it("a face that fails to load settles instead of hanging the stream", async () => {
    const g = fontGate({ load: () => Promise.reject(new Error("nope")) }, FONT_WAIT_MS, timer().set, timer().clear);
    expect(await g.ready).toBe(true);
  });

  it("one rejected face does not stop the others: ready is still true and every load was attempted", async () => {
    const t = timer();
    const seen: string[] = [];
    const g = fontGate(
      {
        load: async (font) => {
          seen.push(font);
          if (font.startsWith("bold ")) throw new Error("bold unreadable");
        },
      },
      FONT_WAIT_MS,
      t.set,
      t.clear,
    );
    expect(await g.ready).toBe(true);
    expect(seen.length).toBe(TERM_FONT_LOADS.length);
  });

  it("`done` waits for the slowest face, and the bound is ONE bound (not extended per face)", async () => {
    const t = timer();
    let release: () => void = () => {};
    const slow = new Promise<void>((r) => {
      release = r;
    });
    const timers: number[] = [];
    const g = fontGate(
      { load: (font) => (font.includes("KB Terminal Symbols") ? slow : Promise.resolve()) },
      FONT_WAIT_MS,
      (fn, ms) => {
        timers.push(ms);
        return t.set(fn);
      },
      t.clear,
    );
    let doneFired = false;
    void g.done.then(() => {
      doneFired = true;
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(doneFired).toBe(false);
    t.fire();
    expect(await g.ready).toBe(false);
    expect(timers).toEqual([FONT_WAIT_MS]);
    release();
    await g.done;
    expect(doneFired).toBe(true);
  });
});
