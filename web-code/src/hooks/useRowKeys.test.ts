// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import * as React from "react";
import { createRoot, type Root } from "react-dom/client";
import { act } from "react-dom/test-utils";
import { useRowKeys } from "./useRowKeys";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function List({ ids }: { ids: string[] }) {
  const keys = useRowKeys(ids);
  return React.createElement(
    "ul",
    keys.listProps,
    ids.map((id) =>
      React.createElement(
        "li",
        { key: id },
        React.createElement("a", { href: `#${id}`, id, ...keys.rowProps(id) }, id),
        React.createElement("button", { type: "button", id: `${id}-more`, tabIndex: keys.isStop(id) ? 0 : -1 }, "more"),
      ),
    ),
  );
}

let root: Root | null = null;
function mount(ids: string[]) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(React.createElement(List, { ids })));
}
const el = (id: string) => document.getElementById(id)!;
const stops = () => [...document.querySelectorAll('[tabindex="0"]')].map((e) => e.id);
function press(key: string, init: KeyboardEventInit = {}) {
  const e = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  act(() => {
    document.activeElement!.dispatchEvent(e);
  });
  return e.defaultPrevented;
}

afterEach(() => {
  act(() => root?.unmount());
  document.body.innerHTML = "";
});

describe("useRowKeys", () => {
  it("is one tab stop, on the first row until a row was used", () => {
    mount(["a", "b", "c"]);
    expect(stops()).toEqual(["a", "a-more"]);
  });

  it("the arrows move the focus and the tab stop follows it", () => {
    mount(["a", "b", "c"]);
    act(() => el("a").focus());
    expect(press("ArrowDown")).toBe(true);
    expect(document.activeElement).toBe(el("b"));
    expect(stops()).toEqual(["b", "b-more"]);
    press("End");
    expect(document.activeElement).toBe(el("c"));
    // The end does not wrap, and a key with nowhere to go is not taken.
    expect(press("ArrowDown")).toBe(false);
  });

  it("leaves a second control's keys and every modified key alone", () => {
    mount(["a", "b"]);
    act(() => el("a-more").focus());
    expect(press("ArrowDown")).toBe(false);
    act(() => el("a").focus());
    expect(press("ArrowDown", { ctrlKey: true })).toBe(false);
    expect(document.activeElement).toBe(el("a"));
  });
});
