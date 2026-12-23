// @vitest-environment jsdom
//
// The contents rail renders text an untrusted artifact sent: a heading list
// with a field of the wrong type is ignored, never handed to React.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";

vi.mock("./lists/AddToListButton", () => ({ default: () => null }));

import TocSpy from "./TocSpy";
import { artifactOrigin } from "../lib/artifactHost";

const KB = "docs";
const ID = "0123456789ab";
const SUFFIX = ".artifacts.localhost";

function mount() {
  return render(
    <TocSpy
      iframeRef={{ current: null }}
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
    postToc([{ id: "a", text: "Alpha", level: 1, top: 0 }]);
    postToc([{ id: "c", text: "Gamma", level: 1, top: 0 }, item]);
    expect(rows(container)).toEqual(["Alpha"]);
  });
});
