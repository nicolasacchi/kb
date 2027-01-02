// @vitest-environment jsdom
// The page's one hidden frame (`/sketch.html#renderer`): it asks its parent for
// the renderer's script, says it is ready once that ran, and answers each job under
// the id it came with. It fetches nothing itself: from an opaque origin it could not.
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

const m = vi.hoisted(() => ({ draw: vi.fn(), loadRenderer: vi.fn(), fetch: vi.fn() }));
vi.mock("./renderer", () => ({ draw: m.draw, loadRenderer: m.loadRenderer }));

const PROTOCOL = "kb-sketch/1";
let parent: Window;
const sent: unknown[] = [];

function fromParent(data: Record<string, unknown>): void {
  window.dispatchEvent(new MessageEvent("message", { data: { type: PROTOCOL, ...data }, source: parent }));
}

beforeAll(async () => {
  document.body.innerHTML = '<div id="root"></div><iframe></iframe>';
  parent = document.querySelector("iframe")!.contentWindow!;
  vi.spyOn(parent, "postMessage").mockImplementation((message: unknown) => {
    sent.push(message);
  });
  vi.stubGlobal("parent", parent);
  window.location.hash = "#renderer";
  vi.stubGlobal("fetch", m.fetch);
  vi.stubGlobal("innerWidth", 0);
  await import("./main");
});

afterEach(() => {
  sent.length = 0;
});

describe("the page's renderer frame", () => {
  it("asks for the script once it has a size, and is ready only once that ran", async () => {
    expect(sent).toEqual([]);
    vi.stubGlobal("innerWidth", 320);
    await vi.waitFor(() => expect(sent).not.toEqual([]));
    expect(sent).toEqual([{ type: PROTOCOL, load: true }]);
    expect(m.loadRenderer).not.toHaveBeenCalled();
    fromParent({ code: "the script" });
    expect(m.loadRenderer.mock.calls).toEqual([["the script"]]);
    expect(sent.at(-1)).toEqual({ type: PROTOCOL, ready: true });
    expect(m.fetch).not.toHaveBeenCalled();
  });

  it("says so when the script does not run", () => {
    m.loadRenderer.mockImplementationOnce(() => {
      throw new Error("no");
    });
    fromParent({ code: "not a script" });
    expect(sent).toEqual([{ type: PROTOCOL, failed: true }]);
  });

  it("answers every job with its own id and leaves the page's root alone", async () => {
    m.draw.mockImplementation(async (job: { source: string }) =>
      job.source === "bad" ? { error: "no" } : { svg: `<svg>${job.source}</svg>` },
    );
    fromParent({ render: 7, source: "a", theme: "light", width: 640 });
    fromParent({ render: 8, source: "bad", theme: "dark", width: 320 });
    fromParent({ source: "not a job" });
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    expect(m.draw.mock.calls.map((c) => c[0])).toEqual([
      { source: "a", theme: "light", width: 640 },
      { source: "bad", theme: "dark", width: 320 },
    ]);
    expect(sent).toEqual([
      { type: PROTOCOL, rendered: 7, svg: "<svg>a</svg>" },
      { type: PROTOCOL, rendered: 8, error: "no" },
    ]);
    expect(document.getElementById("root")!.childElementCount).toBe(0);
  });
});
