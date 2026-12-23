// @vitest-environment jsdom
// The page's one hidden frame (`/sketch.html#renderer`): it loads the renderer,
// says it is ready after that, and answers each job under the id it came with.
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

const m = vi.hoisted(() => ({ draw: vi.fn(), loadRenderer: vi.fn(), up: () => {} }));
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
  m.loadRenderer.mockImplementation(() => new Promise<void>((resolve) => (m.up = resolve)));
  await import("./main");
});

afterEach(() => {
  sent.length = 0;
});

describe("the page's renderer frame", () => {
  it("is ready only once the renderer has loaded, and never asks for one", async () => {
    expect(sent).toEqual([]);
    m.up();
    await vi.waitFor(() => expect(sent).toEqual([{ type: PROTOCOL, ready: true }]));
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
