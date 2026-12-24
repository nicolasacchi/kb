// @vitest-environment jsdom
//
// PH2SHELLB - the confirm prompt: a native <dialog> on desktop (unchanged), a slim Sheet on a phone
// with the same buttons, the token field focused, and the type-the-name gate intact.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ConfirmModal from "./ConfirmModal";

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

function mount(extra: Partial<Parameters<typeof ConfirmModal>[0]> = {}) {
  const onConfirm = vi.fn();
  const onClose = vi.fn();
  const r = render(
    <ConfirmModal
      title="Drain kb"
      body={<p>This cannot be undone.</p>}
      confirmLabel="Drain"
      onConfirm={onConfirm}
      onClose={onClose}
      {...extra}
    />,
  );
  return { ...r, onConfirm, onClose };
}

afterEach(() => {
  cleanup();
  // jsdom has no <dialog>.showModal: the desktop path is exercised through a stub.
  vi.restoreAllMocks();
});

describe("ConfirmModal on a phone", () => {
  it("renders the same controls inside a sheet, not a dialog", () => {
    stubMedia(true);
    const { container, onClose } = mount();
    expect(container.ownerDocument.querySelector("dialog.confirm")).toBeNull();
    const sheet = document.querySelector(".kb-sheet")!;
    expect(sheet).not.toBeNull();
    expect(sheet.querySelector(".confirm__go")).not.toBeNull();
    expect(sheet.querySelector(".confirm__cancel")).not.toBeNull();
    expect(sheet.querySelector(".confirm__title")?.textContent).toBe("Drain kb");
    expect(sheet.querySelector(".confirm__body")?.textContent).toBe("This cannot be undone.");
    fireEvent.click(screen.getByText("Cancel"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("focuses the token field and gates the action on the typed name", () => {
    stubMedia(true);
    const { onConfirm } = mount({ expectedToken: "DRAIN" });
    const input = screen.getByLabelText("confirmation token") as HTMLInputElement;
    expect(document.activeElement).toBe(input);
    const go = document.querySelector(".confirm__go") as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    fireEvent.change(input, { target: { value: "DRAI" } });
    expect(go.disabled).toBe(true);
    fireEvent.change(input, { target: { value: "DRAIN" } });
    expect(go.disabled).toBe(false);
    fireEvent.click(go);
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it("while the keyboard for the typed word is up, the sheet's layer knows the visual viewport", () => {
    stubMedia(true);
    const coarse = window.matchMedia;
    window.matchMedia = ((q: string) => (q.includes("pointer") ? { ...coarse(q), matches: true } : coarse(q))) as typeof window.matchMedia;
    const vv = Object.assign(new EventTarget(), { height: 740, offsetTop: 0, scale: 1 });
    vi.stubGlobal("visualViewport", vv);
    vi.stubGlobal("innerHeight", 740);
    try {
      mount({ expectedToken: "DRAIN" });
      const layer = document.getElementById("kb-confirm-sheet")!.parentElement!;
      const inset = () => [layer.style.getPropertyValue("--kb-term-vvh"), layer.style.getPropertyValue("--kb-term-vvt")];
      expect(inset()).toEqual(["", ""]);
      Object.assign(vv, { height: 440, offsetTop: 30 });
      act(() => void vv.dispatchEvent(new Event("resize")));
      expect(inset()).toEqual(["440px", "30px"]);
    } finally {
      cleanup();
      vi.unstubAllGlobals();
    }
  });

  it("keeps the danger modifier on the action", () => {
    stubMedia(true);
    mount();
    expect(document.querySelector(".confirm__go")?.classList.contains("is-danger")).toBe(true);
  });
});

describe("ConfirmModal on a desktop width", () => {
  it("still renders the native dialog with the same parts", () => {
    stubMedia(false);
    (HTMLDialogElement.prototype as unknown as { showModal: () => void }).showModal = function (this: HTMLDialogElement) {
      this.setAttribute("open", "");
    };
    mount({ expectedToken: "DRAIN" });
    const dlg = document.querySelector("dialog.confirm.confirm--danger")!;
    expect(dlg).not.toBeNull();
    expect(document.querySelector(".kb-sheet")).toBeNull();
    expect(dlg.getAttribute("aria-labelledby")).toBe("confirm-title");
    expect(dlg.querySelector(".confirm__cancel")).not.toBeNull();
    expect(dlg.querySelector(".confirm__go")).not.toBeNull();
    expect(dlg.querySelector("input.confirm__input")).not.toBeNull();
  });
});
