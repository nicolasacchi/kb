// @vitest-environment jsdom
//
// The annotator's messages come from an untrusted document. The bridge passes
// on only an anchor the comment routes take and finite numbers; anything else
// is dropped.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import AnnotatorBridge, { expectedIframeOrigin } from "./AnnotatorBridge";
import { MAX_FIELD_CHARS } from "../lib/frameMessages";

const SUFFIX = ".artifacts.example.test";

function mount() {
  const iframe = document.createElement("iframe");
  vi.spyOn(iframe, "getBoundingClientRect").mockReturnValue({
    top: 100,
    left: 10,
  } as DOMRect);
  const on = {
    compose: vi.fn(),
    focus: vi.fn(),
    selection: vi.fn(),
    pull: vi.fn(),
  };
  render(
    <AnnotatorBridge
      iframeRef={{ current: iframe }}
      artifactId="art1"
      kb="k"
      hostSuffix={SUFFIX}
      annotateMode={false}
      onComposeAnchor={on.compose}
      onFocusComment={on.focus}
      onExitAnnotate={() => {}}
      onSelection={on.selection}
      onSelectionClear={() => {}}
      onSelectionPull={on.pull}
    />,
  );
  return on;
}

function post(data: unknown) {
  window.dispatchEvent(
    new MessageEvent("message", {
      data,
      origin: expectedIframeOrigin("art1", "k", SUFFIX),
    }),
  );
}

afterEach(cleanup);

const LONG = "x".repeat(MAX_FIELD_CHARS + 1);
const SEL = { kind: "selection", css_path: "body > p:nth-of-type(1)", offset: 3, snippet: "hi" };
const RECT = { top: 1, left: 2, bottom: 5 };

describe("AnnotatorBridge cm:compose", () => {
  it.each([
    [{ kind: "file" }],
    [{ kind: "chapter", path: "One > Two" }],
    [{ kind: "section", id: "intro", tag: "h2" }],
    [{ kind: "section", id: "intro", tag: null, snippet: null }],
    [{ kind: "section", id: "intro", tag: "p", snippet: "some text" }],
    [SEL],
  ])("passes on %j", (anchor) => {
    const on = mount();
    post({ type: "cm:compose", anchor });
    expect(on.compose).toHaveBeenCalledTimes(1);
    expect(on.compose.mock.calls[0][0]).toEqual(anchor);
  });

  it("drops fields the anchor does not have", () => {
    const on = mount();
    post({ type: "cm:compose", anchor: { kind: "file", extra: { a: 1 } } });
    expect(on.compose.mock.calls[0][0]).toEqual({ kind: "file" });
  });

  const bad: [string, unknown][] = [
    ["no anchor", undefined],
    ["a string anchor", "file"],
    ["an unknown kind", { kind: "line", n: 1 }],
    ["an object path", { kind: "chapter", path: { a: 1 } }],
    ["a missing id", { kind: "section" }],
    ["an object tag", { kind: "section", id: "a", tag: { a: 1 } }],
    ["an object section snippet", { kind: "section", id: "a", snippet: { a: 1 } }],
    ["an object snippet", { ...SEL, snippet: { toString: 1 } }],
    ["an object css_path", { ...SEL, css_path: {} }],
    ["a string offset", { ...SEL, offset: "3" }],
    ["a fractional offset", { ...SEL, offset: 1.5 }],
    ["a negative offset", { ...SEL, offset: -1 }],
    ["an offset past u32", { ...SEL, offset: 2 ** 32 }],
    ["an offset that is not finite", { ...SEL, offset: Number.POSITIVE_INFINITY }],
    ["a snippet over the cap", { ...SEL, snippet: LONG }],
    ["a path over the cap", { kind: "chapter", path: LONG }],
  ];
  it.each(bad)("ignores %s", (_name, anchor) => {
    const on = mount();
    post({ type: "cm:compose", anchor });
    expect(on.compose).not.toHaveBeenCalled();
  });
});

describe("AnnotatorBridge cm:focus", () => {
  it("takes a string id only", () => {
    const on = mount();
    for (const commentId of [{ a: 1 }, 7, "", LONG, undefined]) {
      post({ type: "cm:focus", commentId });
    }
    expect(on.focus).not.toHaveBeenCalled();
    post({ type: "cm:focus", commentId: "c1" });
    expect(on.focus).toHaveBeenCalledExactlyOnceWith("c1");
  });
});

describe("AnnotatorBridge selections", () => {
  it("moves the rect into the page's own coordinates", () => {
    const on = mount();
    post({ type: "cm:selection", anchor: SEL, rect: RECT, scroll_y: 40 });
    const page = { top: 101, left: 12, bottom: 105 };
    expect(on.selection).toHaveBeenCalledExactlyOnceWith(SEL, page, 40);
    post({ type: "cm:selection-pull", anchor: SEL, rect: RECT });
    expect(on.pull).toHaveBeenCalledExactlyOnceWith(SEL, page);
  });

  const bad: [string, Record<string, unknown>][] = [
    ["an anchor of another kind", { anchor: { kind: "file" }, rect: RECT }],
    ["an object snippet", { anchor: { ...SEL, snippet: { a: 1 } }, rect: RECT }],
    ["no rect", { anchor: SEL }],
    ["a string edge", { anchor: SEL, rect: { ...RECT, top: "1" } }],
    ["an edge that is not a number", { anchor: SEL, rect: { ...RECT, left: Number.NaN } }],
    ["an infinite edge", { anchor: SEL, rect: { ...RECT, bottom: Number.POSITIVE_INFINITY } }],
  ];
  it.each(bad)("ignores %s, pushed or pulled", (_name, fields) => {
    const on = mount();
    post({ type: "cm:selection", scroll_y: 0, ...fields });
    post({ type: "cm:selection-pull", ...fields });
    expect(on.selection).not.toHaveBeenCalled();
    expect(on.pull).not.toHaveBeenCalled();
  });

  it("ignores a scroll offset that is not a finite number", () => {
    const on = mount();
    post({ type: "cm:selection", anchor: SEL, rect: RECT, scroll_y: { a: 1 } });
    post({ type: "cm:selection", anchor: SEL, rect: RECT, scroll_y: Number.NaN });
    expect(on.selection).not.toHaveBeenCalled();
  });

  it("still reports an empty pull, so the reader can say so", () => {
    const on = mount();
    post({ type: "cm:selection-pull", anchor: null });
    expect(on.pull).toHaveBeenCalledExactlyOnceWith(null, null);
  });
});
