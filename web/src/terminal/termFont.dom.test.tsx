// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TERM_FONT_EVENT, TERM_FONT_KEY, __resetTermFont, readTermFont, useTermFont, writeTermFont } from "./termFont";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLElement;
let root: Root;
const seen: number[] = [];

function Readout() {
  const px = useTermFont();
  seen.push(px);
  return <output data-testid="px">{px}</output>;
}
const shown = (): string | null => host.querySelector('[data-testid="px"]')!.textContent;

beforeEach(() => {
  window.localStorage.clear();
  __resetTermFont();
  seen.length = 0;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  window.localStorage.clear();
  __resetTermFont();
});

describe("useTermFont", () => {
  it("shows the stored size, and a write in this tab at once", () => {
    window.localStorage.setItem(TERM_FONT_KEY, "16");
    act(() => root.render(<Readout />));
    expect(shown()).toBe("16");
    act(() => void writeTermFont(20));
    expect(shown()).toBe("20");
    expect(window.localStorage.getItem(TERM_FONT_KEY)).toBe("20");
  });

  it("follows another tab's write (the storage event), and a cleared store", () => {
    act(() => root.render(<Readout />));
    expect(shown()).toBe("14");
    window.localStorage.setItem(TERM_FONT_KEY, "11");
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: TERM_FONT_KEY, newValue: "11" })));
    expect(shown()).toBe("11");
    window.localStorage.clear();
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: null })));
    expect(shown()).toBe("14");
  });

  it("another key's storage event changes nothing and raises nothing", () => {
    act(() => root.render(<Readout />));
    const heard = vi.fn();
    window.addEventListener(TERM_FONT_EVENT, heard);
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "kb:prefs", newValue: "{}" })));
    window.removeEventListener(TERM_FONT_EVENT, heard);
    expect(heard).not.toHaveBeenCalled();
    expect(seen).toEqual([14]);
  });

  it("readTermFont is the same value without a hook, kept between reads until a change is heard", () => {
    window.localStorage.setItem(TERM_FONT_KEY, "18");
    const get = vi.spyOn(Storage.prototype, "getItem");
    expect(readTermFont()).toBe(18);
    expect(readTermFont()).toBe(18);
    expect(get).toHaveBeenCalledTimes(1);
    writeTermFont(19);
    expect(readTermFont()).toBe(19);
    get.mockRestore();
  });
});
