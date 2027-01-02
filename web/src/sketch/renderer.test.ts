// @vitest-environment jsdom
// The sketch frame's renderer: mermaid's script is run as it was handed over, and
// initialised once however many diagrams are drawn; a drawing adds its theme and its
// width, and nothing else.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const m = { initialize: vi.fn(), render: vi.fn() };
const CODE = "the renderer's script";
/** The text of every script this frame was made to run. */
let ran: string[] = [];
/** What running one leaves behind: mermaid's build names itself `globalThis.mermaid`. */
let leaves: unknown = m;

/** What a drawing was asked with, without its id. */
const asked = () => m.render.mock.calls.map((c) => c.slice(1));

/** A renderer that has run nothing yet. */
async function bare(): Promise<typeof import("./renderer")> {
  vi.resetModules();
  return import("./renderer");
}
/** A renderer that has drawn nothing yet. */
async function fresh(): Promise<typeof import("./renderer")> {
  const renderer = await bare();
  renderer.loadRenderer(CODE);
  return renderer;
}

beforeEach(() => {
  document.body.innerHTML = "";
  ran = [];
  leaves = m;
  // jsdom would run it in a global of its own.
  vi.spyOn(document.head, "append").mockImplementation((script) => {
    ran.push((script as HTMLScriptElement).textContent ?? "");
    vi.stubGlobal("mermaid", leaves);
  });
  m.initialize.mockReset();
  m.render.mockReset().mockImplementation(async (id: string, source: string) => ({ svg: `<svg id="${id}">${source}</svg>` }));
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the diagram renderer", () => {
  it("refuses a script that is not the renderer, and says so for a drawing asked of it", async () => {
    const { draw, loadRenderer } = await bare();
    leaves = undefined;
    expect(() => loadRenderer("something else")).toThrow();
    expect(ran).toEqual(["something else"]);
    expect(await draw({ source: "a", theme: "dark" })).toEqual({ error: "The diagram renderer did not load." });
  });

  it("runs the script it is given and initialises mermaid once for five diagrams", async () => {
    const { draw } = await fresh();
    const sources = ["a", "b", "c", "d", "e"];
    const drawings = await Promise.all(sources.map((source) => draw({ source, theme: "dark" })));
    expect(ran).toEqual([CODE]);
    expect(m.initialize).toHaveBeenCalledTimes(1);
    expect(m.initialize.mock.calls[0]).toEqual([
      { startOnLoad: false, securityLevel: "stricter", fontFamily: expect.any(String) },
    ]);
    expect(m.render).toHaveBeenCalledTimes(5);
    expect(new Set(m.render.mock.calls.map((c) => c[0])).size).toBe(5);
    drawings.forEach((d, i) => expect(d).toEqual({ svg: expect.stringContaining(`>${sources[i]}<`) }));
  });

  it("names the theme and the width with each drawing, so one never reaches the next", async () => {
    const { draw } = await fresh();
    await draw({ source: "a", theme: "dark", width: 640 });
    await draw({ source: "b", theme: "light" });
    // A frame that is folded away has no width to lay out to.
    await draw({ source: "c", theme: "light", width: 0 });
    expect(asked()).toEqual([
      ["a", { config: { theme: "classic-dark", gantt: { useWidth: 640 } } }],
      ["b", { config: { theme: "classic" } }],
      ["c", { config: { theme: "classic" } }],
    ]);
  });

  it("answers a source that does not parse with its message, and draws the next", async () => {
    const { draw } = await fresh();
    m.render.mockRejectedValueOnce(new Error("Error at line 1"));
    expect(await draw({ source: "nonsense", theme: "dark" })).toEqual({ error: "Error at line 1" });
    expect(await draw({ source: "ok", theme: "dark" })).toEqual({ svg: expect.stringContaining(">ok<") });
  });
});
