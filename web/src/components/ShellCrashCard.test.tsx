// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ErrorBoundary from "./ErrorBoundary";
import ShellCrashCard from "./ShellCrashCard";
import { installMemStorage } from "../lib/memStorage.testutil";
import { SAFE_KEY, __resetSafeModeMemory } from "../lib/safeMode";

function Boom(): null {
  throw new TypeError("provider exploded");
}

describe("ShellCrashCard (BPH-A1)", () => {
  // jsdom logs "not implemented: navigation" for location.reload; that is not a failure here.
  const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  beforeEach(() => {
    installMemStorage();
    __resetSafeModeMemory();
    vi.stubGlobal("__KB_BUILD_SHA__", "abc1234");
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    errSpy.mockClear();
  });

  it("is the shell boundary's fallback: message, build and every recovery button", () => {
    render(
      <ErrorBoundary label="shell" renderFallback={(e) => <ShellCrashCard error={e} />}>
        <Boom />
      </ErrorBoundary>,
    );
    expect(screen.getByTestId("crash-message").textContent).toBe("provider exploded");
    expect(screen.getByText("Build abc1234")).toBeTruthy();
    for (const t of ["Reload", "Reload in safe mode", "Reset local settings", "Copy details"]) {
      expect(screen.getByText(t)).toBeTruthy();
    }
  });

  it("Reload in safe mode sets the flag", () => {
    render(<ShellCrashCard error={new Error("x")} />);
    fireEvent.click(screen.getByText("Reload in safe mode"));
    expect(localStorage.getItem(SAFE_KEY)).toBe("1");
  });

  it("while safe mode is on the card offers the way out and says so", () => {
    localStorage.setItem(SAFE_KEY, "auto");
    render(<ShellCrashCard error={new Error("x")} />);
    expect(screen.getByTestId("crash-safe-note").textContent).toContain("automatically");
    expect(screen.getByText("Exit safe mode")).toBeTruthy();
    expect(screen.queryByText("Reload in safe mode")).toBeNull();
  });

  it("Reset local settings needs a second tap, then clears kb keys", () => {
    localStorage.setItem("kb:prefs", "{}");
    localStorage.setItem("other", "keep");
    render(<ShellCrashCard error={new Error("x")} />);
    fireEvent.click(screen.getByText("Reset local settings"));
    expect(localStorage.getItem("kb:prefs")).toBe("{}");
    fireEvent.click(screen.getByText("Tap again: erase local settings"));
    expect(localStorage.getItem("kb:prefs")).toBeNull();
    expect(localStorage.getItem("other")).toBe("keep");
  });

  it("Copy details falls back to a readable textarea when there is no clipboard", () => {
    vi.stubGlobal("navigator", {});
    render(<ShellCrashCard error={new Error("copy me")} />);
    fireEvent.click(screen.getByText("Copy details"));
    const area = document.querySelector("textarea") as HTMLTextAreaElement;
    expect(area.value).toContain("message: copy me");
    expect(area.value).toContain("build: abc1234");
  });
});
