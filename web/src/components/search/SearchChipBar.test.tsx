// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import SearchChipBar from "./SearchChipBar";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function setPhone(on: boolean) {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: on,
    media: q,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }));
}

const chips = [
  { key: "a", label: "tag: pm", onRemove: vi.fn() },
  { key: "b", label: "caps: code", onRemove: vi.fn() },
];

describe("SearchChipBar clear all", () => {
  it("is the X icon on a phone, still named 'clear all'", () => {
    setPhone(true);
    const onClearAll = vi.fn();
    const c = render(<SearchChipBar chips={chips} onClearAll={onClearAll} />);
    const btn = c.getByRole("button", { name: "clear all" });
    expect(btn.textContent).toBe("");
    expect(btn.querySelector("svg")).not.toBeNull();
    fireEvent.click(btn);
    expect(onClearAll).toHaveBeenCalledTimes(1);
  });

  it("is the plain text on desktop, with no aria-label or title of its own", () => {
    setPhone(false);
    const c = render(<SearchChipBar chips={chips} onClearAll={() => {}} />);
    const btn = c.container.querySelector<HTMLButtonElement>(".kb-search-chips__clear")!;
    expect(btn.textContent).toBe("clear all");
    expect(btn.querySelector("svg")).toBeNull();
    expect(btn.hasAttribute("aria-label")).toBe(false);
    expect(btn.hasAttribute("title")).toBe(false);
  });

  it("a single chip has no clear all on either", () => {
    for (const phone of [true, false]) {
      setPhone(phone);
      const c = render(<SearchChipBar chips={chips.slice(0, 1)} onClearAll={() => {}} />);
      expect(c.container.querySelector(".kb-search-chips__clear")).toBeNull();
      c.unmount();
    }
  });
});
