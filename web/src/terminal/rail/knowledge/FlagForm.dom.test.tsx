// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { FlagForm } from "./FlagForm";

afterEach(() => {
  cleanup();
  document.body.querySelectorAll("[data-steal]").forEach((n) => n.remove());
  vi.restoreAllMocks();
});

const reason = () => screen.getByTestId("kn-flag-reason") as HTMLInputElement;
const outsider = (): HTMLElement => {
  const d = document.createElement("div");
  d.tabIndex = -1;
  d.setAttribute("data-steal", "1");
  document.body.appendChild(d);
  return d;
};
const mount = (onCancel = vi.fn()) => {
  function Host() {
    const [text, setText] = useState("");
    return <FlagForm title="m" reason={text} onReason={setText} busy={false} takeFocus onSubmit={() => undefined} onCancel={onCancel} />;
  }
  render(<Host />);
  return onCancel;
};

describe("FlagForm focus", () => {
  it("reclaims focus from a competing programmatic focus", () => {
    mount();
    expect(document.activeElement).toBe(reason());
    outsider().focus();
    expect(document.activeElement).toBe(reason());
  });

  it("reclaims a late focus after an async tick", async () => {
    mount();
    await Promise.resolve();
    outsider().focus();
    expect(document.activeElement).toBe(reason());
  });

  it("stops reclaiming after pointer or key intent", () => {
    mount();
    fireEvent.pointerDown(document.body);
    const a = outsider();
    a.focus();
    expect(document.activeElement).toBe(a);
    cleanup();
    mount();
    fireEvent.keyDown(document.body, { key: "Tab" });
    const b = outsider();
    b.focus();
    expect(document.activeElement).toBe(b);
  });

  it("stops reclaiming after touch intent", () => {
    mount();
    fireEvent.touchStart(document.body);
    const a = outsider();
    a.focus();
    expect(document.activeElement).toBe(a);
  });

  it("a bare click (no pointer event, as assistive tech sends) also ends the reclaim", () => {
    mount();
    fireEvent.click(document.body);
    const a = outsider();
    a.focus();
    expect(document.activeElement).toBe(a);
  });

  it("typing and cancel still work", () => {
    const onCancel = mount();
    expect((screen.getByTestId("kn-flag-submit") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(reason(), { target: { value: "stale" } });
    expect(reason().value).toBe("stale");
    expect((screen.getByTestId("kn-flag-submit") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.keyDown(reason(), { key: "Escape" });
    expect(onCancel).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("kn-flag-cancel"));
    expect(onCancel).toHaveBeenCalledTimes(2);
  });

  it("removes its listeners on unmount", () => {
    const rm = vi.spyOn(document, "removeEventListener");
    mount();
    cleanup();
    const types = rm.mock.calls.map((c) => c[0]);
    for (const t of ["focusin", "pointerdown", "keydown", "touchstart", "click"]) expect(types).toContain(t);
    const o = outsider();
    o.focus();
    expect(document.activeElement).toBe(o);
  });
});
