// @vitest-environment jsdom
//
// PH2SHELLB / DKSHELLB - a toast leads with a status icon on every width; the contract attributes stay.
import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import Toasts from "./Toasts";
import { __resetToasts, toast } from "../lib/toast";

function stubMedia(mobile: boolean) {
  window.matchMedia = ((q: string) => ({
    matches: q.includes("max-width") ? mobile : false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
}

afterEach(() => {
  cleanup();
  act(() => __resetToasts());
});

describe("Toasts", () => {
  it("has its status region before the first message, and fills that same one", () => {
    const { container } = render(<Toasts />);
    const region = container.querySelector(".kb-toasts")!;
    expect(region.getAttribute("role")).toBe("status");
    expect(region.getAttribute("aria-live")).toBe("polite");
    expect(region.childElementCount).toBe(0);
    act(() => {
      toast.ok("saved");
    });
    expect(container.querySelector(".kb-toasts")).toBe(region);
    expect(region.childElementCount).toBe(1);
  });

  it("leads each toast with an aria-hidden icon on a phone", () => {
    stubMedia(true);
    const { container } = render(<Toasts />);
    act(() => {
      toast.ok("saved");
      toast.err("failed");
    });
    const toasts = [...container.querySelectorAll(".kb-toast")];
    expect(toasts).toHaveLength(2);
    for (const t of toasts) {
      const icon = t.firstElementChild!;
      expect(icon.tagName.toLowerCase()).toBe("svg");
      expect(icon.getAttribute("aria-hidden")).toBe("true");
      expect(icon.classList.contains("kb-toast__icon")).toBe(true);
      expect(t.querySelector(".kb-toast__x")?.getAttribute("aria-label")).toBe("Dismiss");
    }
    expect(toasts[0].getAttribute("data-kb-toast")).toBe("ok");
    expect(toasts[1].getAttribute("data-kb-toast")).toBe("err");
  });

  it("leads an info toast with an aria-hidden icon on a phone", () => {
    stubMedia(true);
    const { container } = render(<Toasts />);
    act(() => {
      toast.info("fyi");
    });
    const t = container.querySelector(".kb-toast")!;
    expect(t.getAttribute("data-kb-toast")).toBe("info");
    const icon = t.firstElementChild!;
    expect(icon.tagName.toLowerCase()).toBe("svg");
    expect(icon.getAttribute("aria-hidden")).toBe("true");
  });

  it("leads each toast with the same aria-hidden icon on a desktop width", () => {
    stubMedia(false);
    const { container } = render(<Toasts />);
    act(() => {
      toast.ok("saved");
      toast.err("failed");
      toast.info("fyi");
    });
    const toasts = [...container.querySelectorAll(".kb-toast")];
    expect(toasts).toHaveLength(3);
    for (const t of toasts) {
      const icon = t.firstElementChild!;
      expect(icon.tagName.toLowerCase()).toBe("svg");
      expect(icon.getAttribute("aria-hidden")).toBe("true");
      expect(icon.classList.contains("kb-toast__icon")).toBe(true);
      expect(t.querySelector(".kb-toast__x")?.getAttribute("aria-label")).toBe("Dismiss");
    }
  });
});
