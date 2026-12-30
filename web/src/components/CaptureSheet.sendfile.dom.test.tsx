// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

const m = vi.hoisted(() => ({ identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: [{ name: "docs" }] }) }));
vi.mock("../hooks/useDocumentKb", () => ({ useDocumentKb: () => "docs" }));

import CaptureSheet from "./CaptureSheet";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
});
afterEach(() => {
  cleanup();
  m.identity = { terminal_admitted: true };
});

const mount = () =>
  render(
    <MemoryRouter>
      <CaptureSheet onClose={() => {}} />
    </MemoryRouter>,
  );

describe("CaptureSheet upload entry", () => {
  it("shows the terminal upload entry first when admitted and keeps the capture picker as it was", () => {
    mount();
    expect(screen.getByTestId("upload-entry")).toBeTruthy();
    const input = screen.getByTestId("capture-file-input") as HTMLInputElement;
    expect(input.accept).toBe(".md,.markdown,.html,.htm,.txt");
    expect(screen.getByTestId("capture-submit")).toBeTruthy();
  });
  it("hides it when the terminal tier is not admitted", () => {
    m.identity = { terminal_admitted: false };
    mount();
    expect(screen.queryByTestId("upload-entry")).toBeNull();
    expect(screen.getByTestId("capture-file-input")).toBeTruthy();
  });
});
