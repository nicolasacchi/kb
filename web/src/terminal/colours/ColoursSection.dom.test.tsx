// @vitest-environment jsdom
// The Colours choices of Settings > Terminal: what they start as, what a pick stores, and that a sample shows it.

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { COLOURS_KEY, TERMINAL_STYLES, resetTermStylesForTest, terminalColours } from "../termStyles";
import ColoursSection from "./ColoursSection";

beforeEach(() => {
  localStorage.clear();
  resetTermStylesForTest();
  document.documentElement.setAttribute("data-kbc-theme", "kb-classic-dark");
});
afterEach(() => {
  cleanup();
  document.documentElement.removeAttribute("data-kbc-theme");
});

describe("ColoursSection", () => {
  it("starts with the app's colours, and offers every style in both lists", () => {
    render(<ColoursSection />);
    expect((screen.getByTestId("settings-term-kind") as HTMLSelectElement).value).toBe("app");
    for (const list of ["settings-term-light", "settings-term-dark"]) {
      const radios = within(screen.getByTestId(list)).getAllByRole("radio") as HTMLInputElement[];
      expect(radios.map((r) => r.value)).toEqual(["app", ...TERMINAL_STYLES]);
      expect(radios.filter((r) => r.checked).map((r) => r.value)).toEqual(["app"]);
    }
  });

  it("a pick in one list leaves the other alone", () => {
    render(<ColoursSection />);
    fireEvent.change(screen.getByTestId("settings-term-kind"), { target: { value: "light" } });
    fireEvent.click(screen.getByRole("radio", { name: /Catppuccin Latte/ }));
    fireEvent.click(screen.getByRole("radio", { name: /Modus Vivendi/ }));
    expect(terminalColours()).toEqual({ mode: "light", light: "catppuccin", dark: "modus" });
    expect((screen.getByRole("radio", { name: /Catppuccin Latte/ }) as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("settings-term-kind") as HTMLSelectElement).value).toBe("light");
  });

  it("kb chooses light or dark for Claude and omp until that is switched off here", () => {
    render(<ColoursSection />);
    const box = screen.getByRole("checkbox", { name: "Let kb choose light or dark for Claude and omp" }) as HTMLInputElement;
    expect(box.checked).toBe(true);
    fireEvent.click(box);
    expect(box.checked).toBe(false);
    expect(terminalColours().ownTheme).toBe(true);
    fireEvent.click(box);
    expect(box.checked).toBe(true);
    expect(localStorage.getItem(COLOURS_KEY)).toBeNull();
  });
});
