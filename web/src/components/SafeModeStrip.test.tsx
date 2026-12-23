// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import SafeModeStrip from "./SafeModeStrip";
import { installMemStorage } from "../lib/memStorage.testutil";
import { SAFE_KEY, __resetSafeModeMemory } from "../lib/safeMode";

describe("SafeModeStrip (BPH-A1)", () => {
  const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  beforeEach(() => {
    installMemStorage();
    __resetSafeModeMemory();
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    errSpy.mockClear();
  });

  it("says safe mode is on and Exit clears the flag", () => {
    localStorage.setItem(SAFE_KEY, "1");
    render(<SafeModeStrip />);
    expect(screen.getByTestId("safe-mode-strip").textContent).toContain("Safe mode");
    fireEvent.click(screen.getByText("Exit safe mode"));
    expect(localStorage.getItem(SAFE_KEY)).toBeNull();
  });

  it("names the automatic entry", () => {
    localStorage.setItem(SAFE_KEY, "auto");
    render(<SafeModeStrip />);
    expect(screen.getByTestId("safe-mode-strip").textContent).toContain("repeated crashes");
  });
});
