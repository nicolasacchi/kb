// @vitest-environment jsdom
//
// PH2LONG - removing a daemon asks first (#32); cancel changes nothing; a failing save toasts.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const urls = ["http://a.example:4737", "http://b.example:4737"];
const { save, load, err } = vi.hoisted(() => ({ save: vi.fn(), load: vi.fn(), err: vi.fn() }));

vi.mock("../api/sse", () => ({ sse: { loadDaemonUrls: load, saveDaemonUrls: save } }));
vi.mock("../lib/toast", () => ({ toast: { err, ok: vi.fn(), info: vi.fn() } }));

import ConfirmProvider from "./ConfirmProvider";
import DaemonsManager from "./DaemonsManager";

function mount() {
  return render(
    <ConfirmProvider>
      <DaemonsManager />
    </ConfirmProvider>,
  );
}

beforeEach(() => {
  window.matchMedia = ((q: string) => ({
    matches: false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
  load.mockReturnValue([...urls]);
  // jsdom has no <dialog>.showModal.
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
  HTMLDialogElement.prototype.close = function close() {
    this.removeAttribute("open");
  };
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("DaemonsManager remove", () => {
  it("opens a confirm and does not save yet", async () => {
    mount();
    fireEvent.click(screen.getByLabelText(`remove ${urls[0]}`));
    await screen.findByText("Remove daemon?");
    expect(save).not.toHaveBeenCalled();
    expect(screen.getByLabelText(`remove ${urls[0]}`)).toBeTruthy();
  });

  it("cancel keeps the row and storage untouched", async () => {
    mount();
    fireEvent.click(screen.getByLabelText(`remove ${urls[0]}`));
    await screen.findByText("Remove daemon?");
    fireEvent.click(screen.getByRole("button", { name: /cancel/i }));
    await waitFor(() => expect(screen.queryByText("Remove daemon?")).toBeNull());
    expect(save).not.toHaveBeenCalled();
    expect(screen.getByLabelText(`remove ${urls[0]}`)).toBeTruthy();
  });

  it("confirm removes the row and saves the rest", async () => {
    mount();
    fireEvent.click(screen.getByLabelText(`remove ${urls[0]}`));
    await screen.findByText("Remove daemon?");
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.queryByLabelText(`remove ${urls[0]}`)).toBeNull());
    expect(save).toHaveBeenCalledWith([urls[1]]);
  });

  it("a throwing save toasts and keeps the row", async () => {
    save.mockImplementation(() => {
      throw new Error("quota");
    });
    mount();
    fireEvent.click(screen.getByLabelText(`remove ${urls[0]}`));
    await screen.findByText("Remove daemon?");
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(err).toHaveBeenCalled());
    expect(screen.getByLabelText(`remove ${urls[0]}`)).toBeTruthy();
  });
});
