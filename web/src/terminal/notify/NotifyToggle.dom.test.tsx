// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import NotifyToggle, { NotifyToggle as Named } from "./NotifyToggle";
import { UNSUPPORTED_CAPTION, __resetNotifySupport } from "./notifySupport";
import { NOTIFY_KEY, getNotifyPref } from "./notifyPref";

beforeEach(() => __resetNotifySupport());
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
});

function stub(result: string, permission = "default") {
  const requestPermission = vi.fn(() => Promise.resolve(result));
  vi.stubGlobal("Notification", { permission, requestPermission });
  return requestPermission;
}

describe("NotifyToggle", () => {
  it("requests permission synchronously from the click and stores on granted", async () => {
    const req = stub("granted");
    render(<NotifyToggle />);
    expect(req).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("checkbox"));
    expect(req).toHaveBeenCalledTimes(1); // same tick as the click
    await waitFor(() => expect(getNotifyPref()).toBe(true));
  });
  it("does not persist when the result is denied, and says so", async () => {
    stub("denied");
    render(<NotifyToggle />);
    fireEvent.click(screen.getByRole("checkbox"));
    await waitFor(() => expect(screen.getByText(/blocked by the browser/)).toBeTruthy());
    expect(localStorage.getItem(NOTIFY_KEY)).toBeNull();
  });
  it("turning off just clears the pref without asking", async () => {
    const req = stub("granted", "granted");
    localStorage.setItem(NOTIFY_KEY, "1");
    render(<NotifyToggle />);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(getNotifyPref()).toBe(false);
    expect(req).not.toHaveBeenCalled();
  });
  it("unsupported shows the exact caption, is disabled, never asks and never writes", () => {
    vi.stubGlobal("Notification", undefined);
    render(<NotifyToggle />);
    const box = screen.getByRole("checkbox") as HTMLInputElement;
    expect(box.disabled).toBe(true);
    expect(screen.getByTestId("notify-unsupported").textContent?.trim()).toBe(UNSUPPORTED_CAPTION);
    fireEvent.click(box);
    expect(localStorage.getItem(NOTIFY_KEY)).toBeNull();
  });
  it("Android Chrome (needs a service worker, none registered) shows the same state", () => {
    const req = stub("granted");
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14) Chrome/130.0.0.0 Mobile Safari/537.36" });
    render(<NotifyToggle />);
    expect((screen.getByRole("checkbox") as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByTestId("notify-unsupported").textContent?.trim()).toBe(UNSUPPORTED_CAPTION);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(req).not.toHaveBeenCalled();
    expect(localStorage.getItem(NOTIFY_KEY)).toBeNull();
  });
  it("needs-sw becomes usable only when a registration resolves", async () => {
    stub("granted");
    vi.stubGlobal("navigator", {
      userAgent: "Mozilla/5.0 (Linux; Android 14) Chrome/130.0.0.0 Mobile Safari/537.36",
      serviceWorker: { getRegistration: () => Promise.resolve({}) },
    });
    render(<NotifyToggle />);
    await waitFor(() => expect((screen.getByRole("checkbox") as HTMLInputElement).disabled).toBe(false));
    expect(screen.queryByTestId("notify-unsupported")).toBeNull();
  });
  it("needs-sw with the pref stored: unchecked while the probe is pending, never an enabled flash, then checked once a registration resolves", async () => {
    stub("granted", "granted");
    localStorage.setItem(NOTIFY_KEY, "1");
    let resolveReg: (v: unknown) => void = () => {};
    vi.stubGlobal("navigator", {
      userAgent: "Mozilla/5.0 (Linux; Android 14) Chrome/130.0.0.0 Mobile Safari/537.36",
      serviceWorker: { getRegistration: () => new Promise((res) => (resolveReg = res)) },
    });
    render(<NotifyToggle />);
    const box = () => screen.getByRole("checkbox") as HTMLInputElement;
    expect(box().checked).toBe(false);
    expect(box().disabled).toBe(true);
    resolveReg({});
    await waitFor(() => expect(box().disabled).toBe(false));
    expect(box().checked).toBe(true);
  });
  it("needs-sw with the pref stored and no registration stays unchecked and disabled", async () => {
    stub("granted", "granted");
    localStorage.setItem(NOTIFY_KEY, "1");
    vi.stubGlobal("navigator", {
      userAgent: "Mozilla/5.0 (Linux; Android 14) Chrome/130.0.0.0 Mobile Safari/537.36",
      serviceWorker: { getRegistration: () => Promise.resolve(undefined) },
    });
    render(<NotifyToggle />);
    await new Promise((r) => setTimeout(r, 0));
    const box = screen.getByRole("checkbox") as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(box.disabled).toBe(true);
  });
  it("a supported browser never shows the unsupported sentence; denied keeps its own caption", () => {
    stub("denied", "denied");
    render(<NotifyToggle />);
    expect(screen.queryByTestId("notify-unsupported")).toBeNull();
    expect((screen.getByRole("checkbox") as HTMLInputElement).disabled).toBe(false);
    expect(screen.getByText(/blocked by the browser/)).toBeTruthy();
  });
  it("is exported by name too", () => {
    expect(Named).toBe(NotifyToggle);
  });
});
