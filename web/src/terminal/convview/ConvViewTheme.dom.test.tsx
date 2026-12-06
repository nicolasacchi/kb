// @vitest-environment jsdom
// CVLOOK2 - the view wears the SAME theme as the xterm under it: the panel hands xterm
// `readTheme(profile.theme)`, so the view reads that off the live terminal (the seam the font read
// already uses) and only falls back to the app theme when there is no live terminal.

import { cleanup, render } from "@testing-library/react";
import { act, useRef, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const APP = { background: "#101010", foreground: "#eeeeee", cursor: "#8a7fff" };
vi.mock("../theme", () => ({ readTheme: vi.fn(() => APP) }));

import { readPanelTheme, useConvTheme } from "./convTheme";

function View(): ReactElement {
  const ref = useRef<HTMLDivElement | null>(null);
  const vars = useConvTheme(ref);
  return <div ref={ref} data-testid="v" style={vars} />;
}

interface Term {
  options: { theme?: Record<string, string>; fontSize?: number };
}

function mount(term: Term | undefined): { el: HTMLElement; term: Term | undefined } {
  const pane = document.createElement("div");
  const host = document.createElement("div");
  host.setAttribute("data-kb-term", "");
  (host as unknown as { __kbTerm?: Term }).__kbTerm = term;
  const holder = document.createElement("div");
  pane.append(host, holder);
  document.body.append(pane);
  const r = render(<View />, { container: holder });
  return { el: r.getByTestId("v"), term };
}

const bg = (el: HTMLElement): string => el.style.getPropertyValue("--kbcv-bg");

afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
});

describe("the view's theme", () => {
  it("is the panel's xterm theme (a profile palette), not the app theme", () => {
    const { el } = mount({ options: { theme: { background: "#202b33", foreground: "#f1e9c0", cursor: "#ff8800" } } });
    expect(bg(el)).toBe("#202b33");
    expect(el.style.getPropertyValue("--kbcv-fg")).toBe("#f1e9c0");
    expect(el.style.getPropertyValue("--kbcv-accent")).toBe("#ff8800");
  });

  it("re-reads when the theme is applied", () => {
    const { el, term } = mount({ options: { theme: { background: "#202b33", foreground: "#f1e9c0" } } });
    expect(bg(el)).toBe("#202b33");
    term!.options.theme = { background: "#fafafa", foreground: "#111111" };
    act(() => {
      window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    });
    expect(bg(el)).toBe("#fafafa");
    expect(el.style.getPropertyValue("--kbcv-fg")).toBe("#111111");
  });

  it("falls back to the app theme when no live terminal holds one", () => {
    expect(bg(mount(undefined).el)).toBe(APP.background);
    cleanup();
    document.body.innerHTML = "";
    expect(bg(mount({ options: { fontSize: 14 } }).el)).toBe(APP.background);
  });
});

describe("readPanelTheme", () => {
  it("is null with no root and null when the terminal has no theme", () => {
    expect(readPanelTheme(null)).toBeNull();
    const { el } = mount({ options: { theme: {} } });
    expect(readPanelTheme(el)).toBeNull();
  });

  it("returns the terminal's theme object", () => {
    const theme = { background: "#000001", foreground: "#fffffe" };
    const { el } = mount({ options: { theme } });
    expect(readPanelTheme(el)).toBe(theme);
  });
});
