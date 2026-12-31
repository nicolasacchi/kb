// @vitest-environment jsdom
// The Colours choices of Settings > Terminal: what they start as, what a pick stores, and that a sample shows it.

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { forgetLooksForTest } from "@kb/ui/themes/looks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { COLOURS_KEY, TERMINAL_STYLES, resetTermStylesForTest, terminalColours } from "../termStyles";
import ColoursSection from "./ColoursSection";

beforeEach(() => {
  localStorage.clear();
  resetTermStylesForTest();
  forgetLooksForTest();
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

  it("any other theme with a look of the kind can be named, and its sample shows it once it is loaded", async () => {
    render(<ColoursSection />);
    const light = [...(screen.getByTestId("settings-term-light-more") as HTMLSelectElement).options].map((o) => o.value);
    const dark = [...(screen.getByTestId("settings-term-dark-more") as HTMLSelectElement).options].map((o) => o.value);
    expect(light).toContain("paper");
    expect(light).not.toContain("dracula");
    expect(dark).toContain("dracula");
    expect(dark).toContain("nord");
    for (const shown of TERMINAL_STYLES) expect(dark).not.toContain(shown);

    fireEvent.change(screen.getByTestId("settings-term-dark-more"), { target: { value: "dracula" } });
    expect(terminalColours()).toEqual({ mode: "app", light: "app", dark: "dracula" });
    const sample = () => screen.getByTestId("settings-term-dark-other").querySelector<HTMLElement>(".kb-colours__sample")!.style.background;
    await waitFor(() => expect(sample()).toBe("rgb(40, 42, 54)"));
    expect(within(screen.getByTestId("settings-term-dark")).queryAllByRole("radio").some((r) => (r as HTMLInputElement).checked)).toBe(false);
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
