// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Disclosure } from "./Disclosure";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  globalThis.localStorage.clear();
  vi.restoreAllMocks();
});
function mount(node: ReactElement) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const cssPath = (rel: string): string => decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, "")) + rel.slice(2);

describe("Disclosure", () => {
  it("is closed by default: aria-expanded false, body hidden but mounted, controls points at it", () => {
    const el = mount(
      <Disclosure title="Filters">
        <input data-x="1" />
      </Disclosure>,
    );
    const b = el.querySelector("button")!;
    expect(b.getAttribute("aria-expanded")).toBe("false");
    const body = document.getElementById(b.getAttribute("aria-controls")!)!;
    expect(body.hidden).toBe(true);
    expect(body.querySelector("[data-x]")).not.toBeNull();
  });

  it("defaultOpen opens it and a click toggles", () => {
    const el = mount(<Disclosure title="T" defaultOpen>body</Disclosure>);
    const b = el.querySelector("button")!;
    expect(b.getAttribute("aria-expanded")).toBe("true");
    act(() => b.click());
    expect(b.getAttribute("aria-expanded")).toBe("false");
    expect(document.getElementById(b.getAttribute("aria-controls")!)!.hidden).toBe(true);
  });

  it("the count is aria-hidden so the name is the title; the head is a native button", () => {
    const el = mount(<Disclosure title="Tags" count={3}>x</Disclosure>);
    const b = el.querySelector("button")!;
    expect(b.tagName).toBe("BUTTON");
    expect(b.getAttribute("type")).toBe("button");
    const c = b.querySelector(".kb-disclosure__count")!;
    expect(c.textContent).toBe("3");
    expect(c.getAttribute("aria-hidden")).toBe("true");
    expect(b.querySelector(".kb-disclosure__title")!.textContent).toBe("Tags");
    expect(mount(<Disclosure title="No">x</Disclosure>).querySelector(".kb-disclosure__count")).toBeNull();
  });

  it("storageKey persists the open state and restores it; no key touches no storage", () => {
    const get = vi.spyOn(Storage.prototype, "getItem");
    const set = vi.spyOn(Storage.prototype, "setItem");
    const el = mount(<Disclosure title="T">x</Disclosure>);
    act(() => el.querySelector("button")!.click());
    expect(get).not.toHaveBeenCalled();
    expect(set).not.toHaveBeenCalled();
    act(() => root!.unmount());
    el.remove();
    const el2 = mount(<Disclosure title="T" storageKey="kb-test-disc">x</Disclosure>);
    act(() => el2.querySelector("button")!.click());
    expect(globalThis.localStorage.getItem("kb-test-disc")).toBe("1");
    act(() => root!.unmount());
    el2.remove();
    const el3 = mount(<Disclosure title="T" storageKey="kb-test-disc">x</Disclosure>);
    expect(el3.querySelector("button")!.getAttribute("aria-expanded")).toBe("true");
  });

  it("survives storage that throws", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("denied");
    });
    const el = mount(<Disclosure title="T" storageKey="k" defaultOpen>x</Disclosure>);
    expect(el.querySelector("button")!.getAttribute("aria-expanded")).toBe("true");
    act(() => el.querySelector("button")!.click());
    expect(el.querySelector("button")!.getAttribute("aria-expanded")).toBe("false");
  });

  it("installs no document key listener and leaves keys alone (Enter and Space are the native button's)", () => {
    const add = vi.spyOn(document, "addEventListener");
    const el = mount(<Disclosure title="T">x</Disclosure>);
    expect(add.mock.calls.filter(([t]) => String(t).startsWith("key"))).toEqual([]);
    const seen: string[] = [];
    const spy = (e: Event) => seen.push((e as KeyboardEvent).key);
    document.addEventListener("keydown", spy);
    act(() => void el.querySelector("button")!.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true })));
    document.removeEventListener("keydown", spy);
    expect(seen).toEqual(["a"]);
  });

  it("css: chevron rotates, hidden body is display:none, no font-size literal", () => {
    const css = fs.readFileSync(cssPath("./disclosure.css"), "utf8");
    expect(css).toMatch(/aria-expanded="true"\][^{]*kb-disclosure__chev\s*\{[^}]*rotate\(90deg\)/);
    expect(css).toMatch(/\.kb-disclosure__body\[hidden\]/);
    expect(css).not.toMatch(/font-size:\s*[0-9]/);
  });
});
