// @vitest-environment jsdom
//
// The contents rail renders text an untrusted artifact sent: a heading list
// with a field of the wrong type is ignored, never handed to React.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";

vi.mock("./lists/AddToListButton", () => ({ default: () => null }));

import TocSpy, { TOC_ROOM_PX } from "./TocSpy";
import { artifactOrigin } from "../lib/artifactHost";

const KB = "docs";
const ID = "0123456789ab";
const SUFFIX = ".artifacts.localhost";

function mount(frame: HTMLIFrameElement | null = null) {
  return render(
    <TocSpy
      iframeRef={{ current: frame }}
      hostSuffix={SUFFIX}
      kb={KB}
      relPath="one.html"
      artifactId={ID}
    />,
  );
}

function postToc(toc: unknown) {
  act(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data: { kind: "kb:toc", toc },
        origin: artifactOrigin(ID, KB, SUFFIX),
      }),
    );
  });
}

const TWO = [
  { id: "a", text: "Alpha", level: 1, top: 0 },
  { id: "b", text: "Beta", level: 2, top: 90 },
];

const rows = (c: HTMLElement) =>
  [...c.querySelectorAll(".kb-toc-spy__item")].map((el) => el.textContent);

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("TocSpy heading list", () => {
  it("renders a well-formed list", () => {
    const { container } = mount();
    postToc([
      { id: "a", text: "Alpha", level: 1, top: 0 },
      { id: "b", text: "Beta", level: 2, top: 90 },
    ]);
    expect(rows(container)).toEqual(["Alpha", "Beta"]);
  });

  const bad: [string, unknown][] = [
    ["an object text", { id: "b", text: { a: 1 }, level: 1 }],
    ["an object id", { id: { a: 1 }, text: "Beta", level: 1 }],
    ["an object level", { id: "b", text: "Beta", level: { toString: 1, valueOf: 1 } }],
    ["a null item", null],
  ];
  it.each(bad)("ignores a list holding %s and keeps the last good one", (_name, item) => {
    const { container } = mount();
    postToc(TWO);
    postToc([{ id: "c", text: "Gamma", level: 1, top: 0 }, item]);
    expect(rows(container)).toEqual(["Alpha", "Beta"]);
  });

  it("draws nothing for a page with one heading, and every heading of a long one", () => {
    const { container } = mount();
    postToc([{ id: "a", text: "Alpha", level: 1, top: 0 }]);
    expect(container.querySelector(".kb-toc-spy")).toBeNull();
    postToc(Array.from({ length: 45 }, (_, i) => ({ id: `h${i}`, text: `Part ${i}`, level: 2, top: i })));
    expect(rows(container)).toHaveLength(45);
  });
});

describe("TocSpy keyboard", () => {
  it("is one Tab stop on the section on screen, with the arrows inside", () => {
    const { container } = mount();
    postToc(TWO);
    act(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { kind: "kb:section", id: "b" },
          origin: artifactOrigin(ID, KB, SUFFIX),
        }),
      );
    });
    const items = [...container.querySelectorAll<HTMLElement>(".kb-toc-spy__item")];
    expect(items.map((i) => i.tabIndex)).toEqual([-1, 0]);
    expect(items[1]!.getAttribute("aria-current")).toBe("location");
    // At rest no row carries its two verbs; the one in use does.
    expect(container.querySelector(".kb-toc-spy__acts")).toBeNull();
    act(() => items[1]!.focus());
    expect(items[1]!.parentElement!.querySelector(".kb-toc-spy__copy")).not.toBeNull();
    fireEvent.keyDown(items[1]!, { key: "ArrowUp" });
    expect(document.activeElement).toBe(items[0]);
    expect(items.map((i) => i.tabIndex)).toEqual([0, -1]);
  });
});

describe("TocSpy without room beside the page", () => {
  const frameIn = (width: number): HTMLIFrameElement => {
    const box = document.createElement("div");
    Object.defineProperty(box, "offsetWidth", { value: width });
    const frame = document.createElement("iframe");
    box.appendChild(frame);
    document.body.appendChild(box);
    return frame;
  };
  const rail = (c: HTMLElement) => c.querySelector<HTMLElement>(".kb-toc-spy--shrunk");
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("stands beside the page when the box is wide enough", () => {
    const { container } = mount(frameIn(TOC_ROOM_PX));
    postToc(TWO);
    expect(rail(container)).toBeNull();
    expect(container.querySelector(".kb-toc-spy--over")).toBeNull();
    expect(rows(container)).toEqual(["Alpha", "Beta"]);
  });

  it("is the rail, opens over the page for one look, and stores nothing", () => {
    const { container } = mount(frameIn(TOC_ROOM_PX - 1));
    postToc(TWO);
    fireEvent.click(rail(container)!);
    const open = container.querySelector<HTMLElement>(".kb-toc-spy--over")!;
    expect(document.activeElement).toBe(open.querySelector(".kb-toc-spy__item"));
    const above = vi.fn();
    window.addEventListener("keydown", above);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    window.removeEventListener("keydown", above);
    // Escape closes this layer only.
    expect(above).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(rail(container));
    expect(localStorage.getItem("kb:toc-spy.state")).toBeNull();
  });

  it("closes on a press outside and on a press inside the frame (the window loses the focus)", () => {
    const { container } = mount(frameIn(600));
    postToc(TWO);
    fireEvent.click(rail(container)!);
    fireEvent.pointerDown(document.body);
    expect(rail(container)).not.toBeNull();
    fireEvent.click(rail(container)!);
    expect(rail(container)).toBeNull();
    act(() => void window.dispatchEvent(new Event("blur")));
    expect(rail(container)).not.toBeNull();
  });
});
