// @vitest-environment jsdom
import { act, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { InlineNameField, type InlineNameFieldProps } from "./InlineNameField";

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

const type = (input: HTMLInputElement, v: string) =>
  act(() => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(input, v);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
const press = (el: Element, key: string, init: KeyboardEventInit = {}) => {
  const ev = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  act(() => void el.dispatchEvent(ev));
  return ev;
};

function setup(extra: Partial<InlineNameFieldProps> = {}) {
  const onConfirm = vi.fn();
  const onCancel = vi.fn();
  const el = mount(<InlineNameField label="Query name" onConfirm={onConfirm} onCancel={onCancel} {...extra} />);
  return { el, onConfirm, onCancel, input: el.querySelector("input")!, confirm: el.querySelector<HTMLButtonElement>("button")! };
}

describe("InlineNameField", () => {
  it("has the label as the input's accessible name and focuses by default", () => {
    const { input } = setup();
    expect(input.getAttribute("aria-label")).toBe("Query name");
    expect(document.activeElement).toBe(input);
  });

  it("autoFocus={false} does not take focus", () => {
    const { input } = setup({ autoFocus: false });
    expect(document.activeElement).not.toBe(input);
  });

  it("Enter confirms with the trimmed value and is consumed", () => {
    const { input, onConfirm } = setup();
    type(input, "  my query  ");
    const parent = vi.fn();
    document.addEventListener("keydown", parent);
    const ev = press(input, "Enter");
    document.removeEventListener("keydown", parent);
    expect(onConfirm).toHaveBeenCalledWith("my query");
    expect(ev.defaultPrevented).toBe(true);
    expect(parent).not.toHaveBeenCalled();
  });

  it("Enter on an empty or blank value does nothing", () => {
    const { input, onConfirm } = setup();
    press(input, "Enter");
    type(input, "   ");
    press(input, "Enter");
    expect(onConfirm).not.toHaveBeenCalled();
  });

  it("Enter during IME composition is ignored", () => {
    const { input, onConfirm } = setup();
    type(input, "x");
    press(input, "Enter", { isComposing: true });
    expect(onConfirm).not.toHaveBeenCalled();
  });

  it("Escape cancels and is consumed", () => {
    const { input, onCancel } = setup();
    const parent = vi.fn();
    document.addEventListener("keydown", parent);
    const ev = press(input, "Escape");
    document.removeEventListener("keydown", parent);
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(ev.defaultPrevented).toBe(true);
    expect(parent).not.toHaveBeenCalled();
  });

  it("every other key propagates to a parent listener and is not prevented", () => {
    const { input } = setup();
    const seen: string[] = [];
    const spy = (e: Event) => seen.push((e as KeyboardEvent).key + ((e as KeyboardEvent).defaultPrevented ? "!" : ""));
    document.addEventListener("keydown", spy);
    for (const k of ["a", "g", "/", " ", "ArrowDown", "Tab"]) press(input, k);
    document.removeEventListener("keydown", spy);
    expect(seen).toEqual(["a", "g", "/", " ", "ArrowDown", "Tab"]);
  });

  it("blur does nothing", () => {
    const { input, onConfirm, onCancel } = setup();
    type(input, "x");
    act(() => void input.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
    act(() => input.blur());
    expect(onConfirm).not.toHaveBeenCalled();
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("validate shows a role=alert error, links it, and blocks Enter and the button", () => {
    const { el, input, onConfirm, confirm } = setup({ validate: (v) => (v === "dup" ? "Already used" : null) });
    type(input, "dup");
    const alert = el.querySelector('[role="alert"]')!;
    expect(alert.textContent).toBe("Already used");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.getAttribute("aria-describedby")).toBe(alert.id);
    expect(confirm.disabled).toBe(true);
    press(input, "Enter");
    expect(onConfirm).not.toHaveBeenCalled();
    type(input, "ok");
    expect(el.querySelector('[role="alert"]')).toBeNull();
    press(input, "Enter");
    expect(onConfirm).toHaveBeenCalledWith("ok");
  });

  it("the confirm button confirms and takes confirmLabel", () => {
    const { input, onConfirm, confirm } = setup({ confirmLabel: "Add", defaultValue: "seed" });
    expect(confirm.textContent).toBe("Add");
    expect(input.value).toBe("seed");
    act(() => confirm.click());
    expect(onConfirm).toHaveBeenCalledWith("seed");
  });

  it("works controlled", () => {
    const onConfirm = vi.fn();
    function Host() {
      const [v, setV] = useState("a");
      return <InlineNameField label="n" value={v} onChange={setV} onConfirm={onConfirm} onCancel={() => {}} />;
    }
    const el = mount(<Host />);
    const input = el.querySelector("input")!;
    type(input, "b c");
    expect(input.value).toBe("b c");
    press(input, "Enter");
    expect(onConfirm).toHaveBeenCalledWith("b c");
  });

  it("css: no font-size literal, error uses role-free token colour", () => {
    const css = fs.readFileSync(cssPath("./inlinenamefield.css"), "utf8");
    expect(css).not.toMatch(/font-size:\s*[0-9]/);
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b/i);
  });
});
