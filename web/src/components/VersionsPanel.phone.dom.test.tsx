// @vitest-environment jsdom
//
// PH2-TOOLS-B - the Versions panel on a phone: no in-panel title, the text / raw / galley toggle as a
// 3-way icon segment (names and aria-pressed kept), "Open as of" behind a clock button, and StateCards for
// the empty and loading states. Desktop keeps its title, its text toggle and its always-on form.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import VersionsPanel from "./VersionsPanel";

const state = vi.hoisted(() => ({ loading: false, versions: [] as unknown[] }));

vi.mock("../hooks/useVersions", () => ({
  useVersions: () => ({ versions: state.versions, mode: "git", loading: state.loading, error: null }),
}));

function stubMedia(mobile: boolean) {
  window.matchMedia = ((q: string) => ({
    matches: q.includes("max-width") ? mobile : false,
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
  state.loading = false;
  state.versions = [];
});
afterEach(() => cleanup());

describe("VersionsPanel on a phone", () => {
  beforeEach(() => stubMedia(true));

  it("has no title and a 3-way icon segment that keeps its names and pressed state", () => {
    const { container } = mount();
    expect(container.querySelector(".vp__title")).toBeNull();
    const group = screen.getByRole("group", { name: "diff mode" });
    const btns = within(group).getAllByRole("button");
    expect(btns.map((b) => b.getAttribute("aria-label"))).toEqual(["text", "raw", "galley"]);
    expect(btns.map((b) => b.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);
    expect(btns[2].getAttribute("data-kb-act")).toBe("galley-toggle");
    fireEvent.click(btns[1]);
    expect(btns.map((b) => b.getAttribute("aria-pressed"))).toEqual(["false", "true", "false"]);
    // Icon only: no visible word on the segment.
    for (const b of btns) expect((b.textContent ?? "").trim()).toBe("");
  });

  it("hides Open as of behind the clock and reveals the same form", () => {
    mount({ onOpenAsOf: () => undefined });
    expect(screen.queryByTestId("versions-open-as-of")).toBeNull();
    const clock = screen.getByLabelText("open as of");
    expect(clock.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(clock);
    expect(clock.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("versions-open-as-of")).toBeTruthy();
    expect(screen.getByTestId("versions-open-as-of-input")).toBeTruthy();
    expect(screen.getByTestId("versions-open-as-of-go")).toBeTruthy();
  });

  it("renders no clock when the route cannot act on a date", () => {
    mount();
    expect(screen.queryByLabelText("open as of")).toBeNull();
  });

  it("the empty and loading states are StateCards", () => {
    const { container, rerender } = mount();
    expect(container.querySelector(".vp__timeline .kb-statecard")?.textContent).toContain("no version history");
    state.loading = true;
    const qc = new QueryClient();
    rerender(
      <QueryClientProvider client={qc}>
        <VersionsPanel kb="k" id="abc123abc123" />
      </QueryClientProvider>,
    );
    expect(container.querySelector(".vp__timeline .kb-statecard")?.textContent).toContain("loading");
  });
});

describe("VersionsPanel on desktop keeps today's tree", () => {
  beforeEach(() => stubMedia(false));

  it("keeps the title, the text toggle, the always-on form and the plain empty line", () => {
    const { container } = mount({ onOpenAsOf: () => undefined });
    expect(container.querySelector(".vp__title")?.textContent).toBe("Versions");
    const group = screen.getByRole("group", { name: "diff mode" });
    expect(within(group).getByRole("button", { name: "text" }).textContent).toBe("text");
    expect(screen.getByTestId("versions-open-as-of")).toBeTruthy();
    expect(container.innerHTML).not.toContain("data-cp-act");
    expect(container.innerHTML).not.toContain("kb-statecard");
    expect(container.querySelector(".vp__hint")?.textContent).toBe("no version history");
  });
});
