// @vitest-environment jsdom
//
// PHUI-TERM - the phone title bar's slots: the host's switcher node, the presumed-binding chip, the End request
// (a row of the More sheet, never a title-bar button), the state mark, the name block and the status line.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { PhoneTerminal } from "./PhoneTerminal";
import { loadPrefs } from "../hub/termPrefs";
import { TermRailContext } from "../rail/context";

const base = {
  term: null,
  profile: null,
  hostRef: { current: null },
  mode: "watch" as const,
  onMode: () => {},
  stream: { phase: "live", applied: 0, resets: 0, gaps: 0 },
  caption: "live",
};

const q = (c: HTMLElement, id: string): HTMLElement | null => c.querySelector(`[data-testid="${id}"]`);

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("PhoneTerminal title bar slots", () => {
  it("renders the host's switcher inside the bar, before Read, More and Hide panel", () => {
    const { container } = render(<PhoneTerminal {...base} onClose={() => {}} switcher={<button data-testid="x-switcher" aria-label="Terminals" />} />);
    const bar = q(container, "kb-term-phone-bar")!;
    expect(bar.querySelector('[data-testid="x-switcher"]')).toBeTruthy();
    const order = Array.from(bar.querySelectorAll("button"))
      .map((b) => b.dataset.testid)
      .filter((t): t is string => t !== undefined);
    expect(order).toEqual(["x-switcher", "kb-term-phone-mode", "kb-term-phone-more", "kb-term-close"]);
  });

  it("has no extra row and no sub row any more", () => {
    const { container } = render(<PhoneTerminal {...base} switcher={<i />} />);
    expect(q(container, "kb-term-phone-extra")).toBeNull();
    expect(container.querySelector(".kb-term-phone__extra, .kb-term-phone__sub")).toBeNull();
  });

  it("puts the presumed-binding chip in the name block's second line", () => {
    const { container } = render(<PhoneTerminal {...base} harness="claude" project="demo" binding={<span data-testid="x-binding">guess</span>} />);
    const line = container.querySelector(".kb-term-phone__line")!;
    expect(line.querySelector('[data-testid="x-binding"]')).toBeTruthy();
  });

  it("names the terminal by its project and says the harness and model on the second line", () => {
    const { container } = render(
      <PhoneTerminal
        {...base}
        harness="claude"
        project="demo"
        chips={[{ id: "model", label: "opus", title: "Model, reported by the harness hook" }]}
      />,
    );
    expect(q(container, "kb-term-phone-title")!.textContent).toBe("demo");
    expect(q(container, "kb-term-phone-line")!.textContent).toBe("claude · opus");
    expect(q(container, "kb-term-state")!.getAttribute("data-phase")).toBe("live");
  });

  it("without a project the name is the harness and the line carries only the model", () => {
    const { container } = render(<PhoneTerminal {...base} harness="omp" chips={[{ id: "model", label: "m1", title: "t" }]} />);
    expect(q(container, "kb-term-phone-title")!.textContent).toBe("omp");
    expect(q(container, "kb-term-phone-line")!.textContent).toBe("m1");
  });

  it("the state mark follows the live row: needs you, working, ended", () => {
    const mark = (c: HTMLElement): string | null => c.querySelector(".kb-statemark")?.getAttribute("data-state") ?? null;
    const a = render(<PhoneTerminal {...base} needsYou working />);
    expect(mark(a.container)).toBe("needs");
    a.unmount();
    const b = render(<PhoneTerminal {...base} working />);
    expect(mark(b.container)).toBe("working");
    b.unmount();
    const c = render(<PhoneTerminal {...base} />);
    expect(mark(c.container)).toBe("idle");
    c.unmount();
    const d = render(<PhoneTerminal {...base} stream={{ ...base.stream, phase: "ended" }} needsYou />);
    expect(mark(d.container)).toBe("ended");
  });

  it("the context bar shows from the percentage and turns warn from 80", () => {
    const a = render(<PhoneTerminal {...base} contextPct={41} />);
    const bar = q(a.container, "kb-term-phone-ctx")!;
    expect(bar.getAttribute("data-warn")).toBeNull();
    expect((bar.firstElementChild as HTMLElement).style.width).toBe("41%");
    a.unmount();
    const b = render(<PhoneTerminal {...base} contextPct={82} />);
    expect(q(b.container, "kb-term-phone-ctx")!.getAttribute("data-warn")).toBe("1");
    b.unmount();
    const c = render(<PhoneTerminal {...base} />);
    expect(q(c.container, "kb-term-phone-ctx")).toBeNull();
  });

  it("tapping the name block shows a status line (model, grid, cropped) for four seconds", () => {
    vi.useFakeTimers();
    const { container } = render(
      <PhoneTerminal {...base} profile={{ cols: 120, rows: 40 }} chips={[{ id: "model", label: "opus", title: "t" }, { id: "context", label: "ctx 41%", title: "t" }]} />,
    );
    expect(q(container, "kb-term-phone-status")).toBeNull();
    fireEvent.click(container.querySelector(".kb-term-phone__nameblock")!);
    const st = q(container, "kb-term-phone-status")!;
    expect(st.getAttribute("role")).toBe("status");
    expect(st.textContent).toContain("opus");
    expect(st.textContent).toContain("ctx 41%");
    expect(q(container, "kb-term-phone-grid")!.textContent).toBe("120x40");
    act(() => {
      vi.advanceTimersByTime(3999);
    });
    expect(q(container, "kb-term-phone-status")).not.toBeNull();
    act(() => {
      vi.advanceTimersByTime(2);
    });
    expect(q(container, "kb-term-phone-status")).toBeNull();
  });

  it("keeps the state caption as a visually hidden status, not a visible row", () => {
    const { container } = render(<PhoneTerminal {...base} caption="reconnecting in 3s" />);
    const cap = q(container, "kb-term-caption")!;
    expect(cap.textContent).toBe("reconnecting in 3s");
    expect(cap.className).toContain("kb-term__sr");
  });

  it("TERMUI: the program's own title reaches the header, which remembers it for the terminal; the bar does not show it", () => {
    window.localStorage.clear();
    const { container } = render(
      <QueryClientProvider client={new QueryClient()}>
        <TermRailContext.Provider value={{ termId: "abcd1234", harness: "omp" }}>
          <PhoneTerminal {...base} harness="omp" progTitle="Deploy the hub" />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    expect(loadPrefs().names.abcd1234?.osc).toBe("Deploy the hub");
    expect(q(container, "kb-term-phone-bar")!.textContent).not.toContain("Deploy the hub");
    window.localStorage.clear();
  });

  it("shows no chips element until the status line opens", () => {
    const { container } = render(<PhoneTerminal {...base} chips={[{ id: "model", label: "opus", title: "t" }]} />);
    expect(q(container, "kb-term-status-chips")).toBeNull();
  });
});
