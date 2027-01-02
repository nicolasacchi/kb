// @vitest-environment jsdom
// A diagram's own frame: it never runs the renderer. It asks its parent for one,
// says it is ready only when there is one, hands its source back to be drawn and
// shows the answer to the newest request.
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

const m = vi.hoisted(() => ({ draw: vi.fn(), loadRenderer: vi.fn() }));
vi.mock("./renderer", () => ({ draw: m.draw, loadRenderer: m.loadRenderer }));

const PROTOCOL = "kb-sketch/1";
let parent: Window;
const sent: unknown[] = [];

function fromParent(data: Record<string, unknown>): void {
  window.dispatchEvent(new MessageEvent("message", { data: { type: PROTOCOL, ...data }, source: parent }));
}
const root = (): HTMLElement => document.getElementById("root")!;

beforeAll(async () => {
  document.body.innerHTML = '<div id="root"></div><iframe></iframe>';
  parent = document.querySelector("iframe")!.contentWindow!;
  vi.spyOn(parent, "postMessage").mockImplementation((message: unknown) => {
    sent.push(message);
  });
  vi.stubGlobal("parent", parent);
  await import("./main");
});

afterEach(() => {
  sent.length = 0;
});

describe("a diagram's own sketch frame", () => {
  it("asks for a renderer first, says when there is none, and is ready once told there is one", () => {
    expect(sent).toEqual([{ type: PROTOCOL, want: true }]);
    fromParent({ renderer: false });
    // A note in the frame, but neither ready nor a height: to its parent it is still silent.
    expect(root().querySelector(".sketch-err")?.textContent).toBe("The diagram renderer did not load.");
    fromParent({ source: "too early" });
    expect(sent).toHaveLength(1);
    fromParent({ renderer: true });
    expect(sent.at(-1)).toEqual({ type: PROTOCOL, ready: true });
    root().replaceChildren();
  });

  it("hands its source to the page's renderer, keeps the last named theme, and loads nothing itself", () => {
    fromParent({ source: "graph TD; A-->B" });
    expect(sent.at(-1)).toMatchObject({ type: PROTOCOL, source: "graph TD; A-->B", theme: "dark" });
    fromParent({ source: "graph TD; A-->B", theme: "light" });
    expect(sent.at(-1)).toMatchObject({ theme: "light" });
    expect(document.documentElement.style.colorScheme).toBe("light");
    fromParent({ source: "graph TD; A-->C" });
    expect(sent.at(-1)).toMatchObject({ source: "graph TD; A-->C", theme: "light" });
    expect(m.draw).not.toHaveBeenCalled();
    expect(m.loadRenderer).not.toHaveBeenCalled();
  });

  it("shows the newest drawing, drops an older one, reports a height, and shows an error as text", () => {
    fromParent({ source: "one" });
    fromParent({ source: "two" });
    const [one, two] = sent.map((s) => (s as { draw: number }).draw);
    expect(two).not.toBe(one);
    const svg = (id: string): string => `<svg xmlns="http://www.w3.org/2000/svg" id="${id}"><g/></svg>`;
    fromParent({ drawn: one, svg: svg("old") });
    expect(root().childElementCount).toBe(0);
    fromParent({ drawn: two, svg: svg("new") });
    expect(root().firstElementChild?.id).toBe("new");
    expect(sent.at(-1)).toMatchObject({ type: PROTOCOL, height: expect.any(Number) });
    fromParent({ drawn: two, error: "Parse error <b>" });
    expect(root().querySelector(".sketch-err")?.textContent).toBe("Parse error <b>");
    expect(root().querySelector("b")).toBeNull();
  });

  it("takes the address from every link and image, but not from a picture that is in the source", () => {
    fromParent({ source: "links" });
    const { draw } = sent[0] as { draw: number };
    const picture = "data:image/png;base64,AAAA";
    fromParent({
      drawn: draw,
      svg:
        '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">' +
        '<a href="/away"><text>one</text></a><g><a xlink:href="#there"><text>two</text></a></g>' +
        `<image href="/p.png"/><image xlink:href="https://a.example/p.png"/><image href="${picture}"/></svg>`,
    });
    expect(root().textContent).toBe("onetwo");
    const addresses = [...root().querySelectorAll("a, image")].map(
      (e) => e.getAttribute("href") ?? e.getAttribute("xlink:href"),
    );
    expect(addresses).toEqual([null, null, null, null, picture]);
  });
});
