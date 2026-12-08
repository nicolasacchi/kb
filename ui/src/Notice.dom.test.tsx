// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Keycap, isApplePlatform, platformKeyText } from "./Keycap";
import { Notice } from "./Notice";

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

describe("Notice", () => {
  it("renders each tone with an icon and the message", () => {
    for (const tone of ["info", "warn", "danger"] as const) {
      const el = mount(<Notice tone={tone}>Hello</Notice>);
      const n = el.querySelector(".kb-notice")!;
      expect(n.classList.contains(`kb-notice--${tone}`)).toBe(true);
      expect(n.querySelector(".kb-notice__icon svg")).not.toBeNull();
      expect(n.querySelector(".kb-notice__msg")!.textContent).toBe("Hello");
      act(() => root!.unmount());
      el.remove();
      root = host = null;
    }
  });

  it("a Dismiss button named exactly 'Dismiss' appears only with onDismiss and calls it", () => {
    const onDismiss = vi.fn();
    const el = mount(<Notice onDismiss={onDismiss}>Hi</Notice>);
    const b = el.querySelector<HTMLButtonElement>('button[aria-label="Dismiss"]')!;
    expect(b).not.toBeNull();
    act(() => b.click());
    expect(onDismiss).toHaveBeenCalledTimes(1);
    act(() => root!.render(<Notice>Hi</Notice>));
    expect(el.querySelector("button")).toBeNull();
  });

  it("actions render after the message; warn and danger announce as alerts", () => {
    const el = mount(
      <Notice tone="warn" actions={<a href="#x">Fix</a>}>
        Heads up
      </Notice>,
    );
    expect(el.querySelector(".kb-notice__actions a")!.textContent).toBe("Fix");
    expect(el.querySelector(".kb-notice")!.getAttribute("role")).toBe("alert");
    act(() => root!.render(<Notice>Fyi</Notice>));
    expect(el.querySelector(".kb-notice")!.getAttribute("role")).toBe("status");
  });
});

describe("Keycap", () => {
  it("is a literal <kbd> by default, even for Ctrl", () => {
    expect(renderToString(<Keycap text="Ctrl+K" />)).toBe('<kbd class="kb-keycap">Ctrl+K</kbd>');
  });

  it("platform text maps Ctrl to the Command glyph on Apple only", () => {
    expect(isApplePlatform("MacIntel")).toBe(true);
    expect(isApplePlatform("iPhone")).toBe(true);
    expect(isApplePlatform("Linux x86_64")).toBe(false);
    expect(platformKeyText("Ctrl+K", "MacIntel")).toBe("⌘+K");
    expect(platformKeyText("Ctrl+K", "Win32")).toBe("Ctrl+K");
    expect(platformKeyText("g i", "MacIntel")).toBe("g i");
  });

  it("platform mode reads navigator.platform; default mode ignores it", () => {
    Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });
    try {
      expect(mount(<Keycap text="Ctrl+K" platform />).querySelector("kbd")!.textContent).toBe("⌘+K");
      act(() => root!.render(<Keycap text="Ctrl+K" />));
      expect(host!.querySelector("kbd")!.textContent).toBe("Ctrl+K");
    } finally {
      Reflect.deleteProperty(navigator, "platform");
    }
  });
});
