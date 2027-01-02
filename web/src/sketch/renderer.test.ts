// @vitest-environment jsdom
// The sketch frame's renderer: mermaid's script is run as it was handed over, and
// initialised once however many diagrams are drawn, always with the same security
// settings, one drawing at a time.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const m = { initialize: vi.fn(), render: vi.fn() };
const CODE = "the renderer's script";
/** The text of every script this frame was made to run. */
let ran: string[] = [];
/** What running one leaves behind: mermaid's build names itself `globalThis.mermaid`. */
let leaves: unknown = m;

const SECURE = {
  startOnLoad: false,
  securityLevel: "strict",
  htmlLabels: false,
  flowchart: { htmlLabels: false },
};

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
  document.body.removeAttribute("style");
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
    expect(m.initialize.mock.calls[0][0]).toMatchObject({ ...SECURE, theme: "dark" });
    expect(m.render).toHaveBeenCalledTimes(5);
    expect(new Set(m.render.mock.calls.map((c) => c[0])).size).toBe(5);
    drawings.forEach((d, i) => expect(d).toEqual({ svg: expect.stringContaining(`>${sources[i]}<`) }));
  });

  it("draws one at a time, so two themes never overlap, and a new theme changes nothing but the theme", async () => {
    const { draw } = await fresh();
    const log: string[] = [];
    let release: () => void = () => {};
    m.initialize.mockImplementation((c: { theme: string }) => log.push(`theme ${c.theme}`));
    m.render.mockImplementation(async (_id: string, source: string) => {
      log.push(`start ${source}`);
      if (source === "one") await new Promise<void>((resolve) => (release = resolve));
      log.push(`end ${source}`);
      return { svg: "<svg/>" };
    });
    const one = draw({ source: "one", theme: "dark" });
    const two = draw({ source: "two", theme: "light" });
    await vi.waitFor(() => expect(log).toEqual(["theme dark", "start one"]));
    release();
    await Promise.all([one, two]);
    expect(log).toEqual(["theme dark", "start one", "end one", "theme default", "start two", "end two"]);
    const [dark, light] = m.initialize.mock.calls.map((c) => c[0] as Record<string, unknown>);
    expect({ ...light, theme: "dark" }).toEqual(dark);
    expect(light).toMatchObject(SECURE);
  });

  it("answers a source that does not parse with its message, clears what mermaid left behind, and draws the next", async () => {
    const { draw } = await fresh();
    m.render.mockImplementationOnce(async (id: string) => {
      const left = document.createElement("div");
      left.id = `d${id}`;
      document.body.append(left);
      throw new Error("Parse error on line 1");
    });
    const bad = await draw({ source: "nonsense", theme: "dark" });
    expect(bad).toEqual({ error: "Parse error on line 1" });
    expect(document.body.childElementCount).toBe(0);
    expect(await draw({ source: "ok", theme: "dark" })).toEqual({ svg: expect.stringContaining(">ok<") });
  });

  it("lays a diagram out at the width it will be shown in", async () => {
    const { draw } = await fresh();
    const widths: string[] = [];
    m.render.mockImplementation(async () => {
      widths.push(document.body.style.width);
      return { svg: "<svg/>" };
    });
    await draw({ source: "a", theme: "dark", width: 640 });
    await draw({ source: "b", theme: "dark", width: 320 });
    expect(widths).toEqual(["640px", "320px"]);
  });
});
