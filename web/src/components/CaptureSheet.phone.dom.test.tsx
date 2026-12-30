// @vitest-environment jsdom
//
// PH2-TRIAGE-B - the capture sheet on a phone: a slim Sheet named "capture files", the paste area focused on
// open, title/tags folded behind Options, one Capture button, the same capture-* ids.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";

const m = vi.hoisted(() => ({ mobile: true }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: false }) }));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: [{ name: "docs" }] }) }));
vi.mock("../hooks/useDocumentKb", () => ({ useDocumentKb: () => "docs" }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => m.mobile }));

import CaptureSheet from "./CaptureSheet";

afterEach(() => {
  cleanup();
  m.mobile = true;
});

const mount = (onClose = () => {}) =>
  render(
    <MemoryRouter>
      <CaptureSheet onClose={onClose} />
    </MemoryRouter>,
  );

describe("CaptureSheet phone branch", () => {
  it("is a dialog named 'capture files' with a close button, and focuses the paste area", () => {
    const { container } = mount();
    expect(screen.getByRole("dialog", { name: "capture files" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "close" })).toBeTruthy();
    expect(container.querySelector("dialog")).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId("capture-text"));
  });
  it("folds title and tags behind the Options row", () => {
    mount();
    const opt = screen.getByRole("button", { name: "Options" });
    expect(opt.getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByTestId("capture-title").closest("[hidden]")).not.toBeNull();
    fireEvent.click(opt);
    expect(opt.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("capture-title").closest("[hidden]")).toBeNull();
    expect(screen.getByTestId("capture-tags").closest("[hidden]")).toBeNull();
  });
  it("one Capture button, disabled until there is something to capture", () => {
    mount();
    const btn = screen.getByTestId("capture-submit") as HTMLButtonElement;
    expect(btn.textContent).toBe("Capture");
    expect(btn.disabled).toBe(true);
    fireEvent.change(screen.getByTestId("capture-text"), { target: { value: "hello" } });
    expect(btn.disabled).toBe(false);
  });
  it.each([true, false])("New note opens the notes page in the open folder (phone: %s)", (mobile) => {
    m.mobile = mobile;
    HTMLDialogElement.prototype.showModal = function showModal() {
      this.setAttribute("open", "");
    };
    const onClose = vi.fn();
    const Where = () => <output data-testid="where">{`${useLocation().pathname}${useLocation().search}`}</output>;
    render(
      <MemoryRouter initialEntries={["/?kb=docs&folder=plans"]}>
        <CaptureSheet onClose={onClose} />
        <Where />
      </MemoryRouter>,
    );
    fireEvent.click(screen.getByTestId("capture-new-note"));
    expect(screen.getByTestId("where").textContent).toBe("/notes?kb=docs&folder=plans&new=1");
    expect(onClose).toHaveBeenCalledTimes(1);
  });
  it("close calls onClose", () => {
    const onClose = vi.fn();
    mount(onClose);
    fireEvent.click(screen.getByRole("button", { name: "close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
  it("desktop keeps the native dialog", () => {
    m.mobile = false;
    HTMLDialogElement.prototype.showModal = function showModal() {
      this.setAttribute("open", "");
    };
    const { container } = mount();
    expect(container.querySelector("dialog.capture-sheet")).not.toBeNull();
  });
});
