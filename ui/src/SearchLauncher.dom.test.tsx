// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SearchLauncher } from "./SearchLauncher";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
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

describe("SearchLauncher", () => {
  it("is a button with an icon and label, and no keycap by default", () => {
    const el = mount(<SearchLauncher label="Search kb" ariaLabel="open search (cmd-k)" />);
    const b = el.querySelector("button")!;
    expect(b.getAttribute("type")).toBe("button");
    expect(b.querySelector("svg")).not.toBeNull();
    expect(b.querySelector(".kb-searchlauncher__label")!.textContent).toBe("Search kb");
    expect(b.querySelector("kbd")).toBeNull();
  });

  it("its spoken name starts with the words it shows, then says what it does", () => {
    const el = mount(<SearchLauncher label="Search kb" ariaLabel="open search (cmd-k)" keys="Ctrl K" />);
    const b = el.querySelector("button")!;
    // The name comes from the content: an aria-label would replace the visible words.
    expect(b.hasAttribute("aria-label")).toBe(false);
    const spoken = b.cloneNode(true) as HTMLElement;
    for (const hidden of spoken.querySelectorAll('[aria-hidden="true"]')) hidden.remove();
    expect(spoken.textContent).toBe("Search kb, open search (cmd-k)");
  });

  it("keys render a keycap, with Ctrl swapped for the Command glyph on an Apple platform", () => {
    const el = mount(<SearchLauncher label="s" ariaLabel="a" keys="Ctrl K" />);
    expect(el.querySelector("kbd")!.textContent).toBe("Ctrl K");
    act(() => root!.unmount());
    el.remove();
    Object.defineProperty(globalThis.navigator, "platform", { value: "MacIntel", configurable: true });
    const mac = mount(<SearchLauncher label="s" ariaLabel="a" keys="Ctrl K" />);
    try {
      expect(mac.querySelector("kbd")!.textContent).toBe("⌘ K");
    } finally {
      Reflect.deleteProperty(globalThis.navigator, "platform");
    }
  });

  it("click calls onClick; title and attrs pass through", () => {
    const onClick = vi.fn();
    const el = mount(<SearchLauncher label="s" ariaLabel="a" title="Search" attrs={{ "data-testid": "search-btn" }} onClick={onClick} />);
    const b = el.querySelector("button")!;
    expect(b.getAttribute("title")).toBe("Search");
    expect(b.getAttribute("data-testid")).toBe("search-btn");
    act(() => b.click());
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it("handles no key itself: a keydown reaches a parent listener untouched", () => {
    const el = mount(<SearchLauncher label="s" ariaLabel="a" keys="Ctrl K" />);
    const seen: string[] = [];
    const spy = (e: Event) => seen.push((e as KeyboardEvent).key + ((e as KeyboardEvent).defaultPrevented ? "!" : ""));
    document.addEventListener("keydown", spy);
    act(() => void el.querySelector("button")!.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true, cancelable: true })));
    document.removeEventListener("keydown", spy);
    expect(seen).toEqual(["k"]);
  });

  it("css: control height and radius tokens, ellipsised label, no font-size literal", () => {
    const css = fs.readFileSync(cssPath("./searchlauncher.css"), "utf8");
    expect(css).toMatch(/height:\s*var\(--ctl-h\)/);
    expect(css).toMatch(/border-radius:\s*var\(--radius-md\)/);
    expect(css).toMatch(/text-overflow:\s*ellipsis/);
    expect(css).not.toMatch(/font-size:\s*[0-9]/);
  });
});
