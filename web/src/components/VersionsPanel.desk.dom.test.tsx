// @vitest-environment jsdom
//
// DK-COMMENTS - the desktop Versions panel: one header row (title, mode, text|raw|galley, a Clock button),
// the "Open as of" picker as a popover under the Clock, and CSS dots instead of text glyphs on the timeline.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import VersionsPanel from "./VersionsPanel";

const state = vi.hoisted(() => ({ versions: [] as unknown[] }));

vi.mock("../hooks/useVersions", () => ({
  useVersions: () => ({ versions: state.versions, mode: "git", loading: false, error: null }),
}));
vi.mock("../api/versions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/versions")>()),
  fetchDiff: vi.fn().mockResolvedValue({ hunks: [] }),
}));

function stubDesktop() {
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
}

function mount(props: Partial<React.ComponentProps<typeof VersionsPanel>> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <VersionsPanel kb="k" id="abc123abc123" {...props} />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  stubDesktop();
  state.versions = [];
});
afterEach(() => cleanup());

describe("VersionsPanel on desktop - header and as-of popover", () => {
  it("is one header row: title, mode, the diff-mode group and the clock", () => {
    const { container } = mount({ onOpenAsOf: () => undefined });
    const head = container.querySelector("header.vp__head")!;
    expect([...head.children].map((c) => c.className)).toEqual(["vp__title", "vp__mode", "vp__toggle", "vp__openas-toggle"]);
    const group = within(head as HTMLElement).getByRole("group", { name: "diff mode" });
    expect(within(group).getAllByRole("button").map((b) => b.textContent)).toEqual(["text", "raw", "galley"]);
  });

  it("opens the picker from the clock and submits the picked instant", () => {
    const onOpenAsOf = vi.fn();
    mount({ onOpenAsOf });
    expect(screen.queryByTestId("versions-open-as-of")).toBeNull();
    const clock = screen.getByRole("button", { name: "open as of" });
    expect(clock.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(clock);
    expect(clock.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("versions-open-as-of").closest(".vp__openas-pop")).not.toBeNull();
    const go = screen.getByTestId("versions-open-as-of-go") as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    fireEvent.change(screen.getByTestId("versions-open-as-of-input"), { target: { value: "2020-01-02T03:04" } });
    expect(go.disabled).toBe(false);
    fireEvent.submit(screen.getByTestId("versions-open-as-of"));
    expect(onOpenAsOf).toHaveBeenCalledTimes(1);
    expect(onOpenAsOf.mock.calls[0][0]).toBe(Math.floor(new Date(2020, 0, 2, 3, 4).getTime() / 1000));
    // The popover closes after a pick.
    expect(screen.queryByTestId("versions-open-as-of")).toBeNull();
  });

  it("seeds the input from the current ?at=", () => {
    mount({ onOpenAsOf: () => undefined, at: 1_700_000_000 });
    fireEvent.click(screen.getByRole("button", { name: "open as of" }));
    expect((screen.getByTestId("versions-open-as-of-input") as HTMLInputElement).value).toMatch(/^2023-11-1[345]T\d\d:\d\d$/);
  });

  it("Esc closes the popover and refocuses the clock", () => {
    mount({ onOpenAsOf: () => undefined });
    const clock = screen.getByRole("button", { name: "open as of" });
    fireEvent.click(clock);
    fireEvent.keyDown(screen.getByTestId("versions-open-as-of-input"), { key: "Escape" });
    expect(screen.queryByTestId("versions-open-as-of")).toBeNull();
    expect(document.activeElement).toBe(clock);
  });

  it("renders no clock without a handler", () => {
    mount();
    expect(screen.queryByRole("button", { name: "open as of" })).toBeNull();
  });

  it("marks the timeline with CSS dots, not text glyphs", () => {
    state.versions = [
      { ref: "WORKING", short: "wip", source: "working", ts_unix: 1_700_000_100, label: "", author: "" },
      { ref: "abc", short: "abc", source: "git", ts_unix: 1_700_000_000, label: "msg", author: "me" },
      { ref: "idx", short: "idx", source: "index", ts_unix: 1_699_000_000, label: "", author: "" },
    ];
    const { container } = mount();
    expect([...container.querySelectorAll(".vp__glyph .vp__dot")].map((d) => d.className)).toEqual([
      "vp__dot vp__dot--working",
      "vp__dot vp__dot--git",
      "vp__dot vp__dot--index",
    ]);
    expect(container.querySelector(".vp__timeline")?.textContent).not.toMatch(/[✎●○]/u);
  });
});
