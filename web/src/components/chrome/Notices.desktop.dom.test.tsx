// @vitest-environment jsdom
//
// DKSHELLB - desktop banners publish their stacked height. Both rows count, the daemon-down height is also
// published alone so the notice stacks under it, and the root attribute and both properties clear together.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import DaemonDownBanner, { BANNER_GRACE_MS } from "./DaemonDownBanner";
import NewBuildNotice from "./NewBuildNotice";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { refreshIdentity } from "../../hooks/useArtifactHost";
import { SETTLE_MS } from "../../hooks/useNewBuild";
import type { AggregatedStatus } from "../../api/sse";

vi.mock("../../hooks/useDaemonStatus", () => ({ useDaemonStatus: vi.fn() }));
vi.mock("../../hooks/useArtifactHost", () => ({ refreshIdentity: vi.fn() }));

function st(phase: "idle" | "disconnected"): AggregatedStatus {
  return {
    phase,
    inFlight: 0,
    openErrors: 0,
    openComments: 0,
    authSuspect: false,
    daemons: [
      { url: window.location.origin, phase, inFlight: 0, openErrors: 0, openComments: 0, lastEventAt: null, authSuspect: false },
    ],
  };
}

const tree = () => (
  <MemoryRouter initialEntries={["/"]}>
    <DaemonDownBanner />
    <NewBuildNotice />
  </MemoryRouter>
);
const root = () => document.documentElement;
const prop = (n: string) => root().style.getPropertyValue(n);

const realRect = HTMLElement.prototype.getBoundingClientRect;
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("__KB_BUILD_SHA__", "aaaaaaaa");
  window.sessionStorage.clear();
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
  HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
    const h = this.classList.contains("kb-daemon-down") ? 36 : this.hasAttribute("data-testid") ? 40 : 0;
    return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: h, width: 100, height: h, toJSON: () => ({}) } as DOMRect;
  };
  vi.mocked(useDaemonStatus).mockReturnValue(st("idle"));
  vi.mocked(refreshIdentity).mockResolvedValue({ build_sha: "bbbbbbbb" } as never);
});
afterEach(() => {
  cleanup();
  HTMLElement.prototype.getBoundingClientRect = realRect;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("desktop banners publish --notices-h", () => {
  it("sums both rows, publishes the daemon row alone, and clears everything with the last row", async () => {
    const r = render(tree());
    expect(root().hasAttribute("data-kb-banner")).toBe(false);
    expect(prop("--notices-h")).toBe("");
    await act(async () => {
      window.dispatchEvent(Object.assign(new Event("pageshow"), { persisted: true }));
    });
    for (let i = 0; i < 2; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(SETTLE_MS);
      });
    }
    expect(screen.getByTestId("new-build-notice")).not.toBeNull();
    expect(root().hasAttribute("data-kb-banner")).toBe(true);
    expect(prop("--notices-h")).toBe("40px");
    expect(prop("--notices-daemon-h")).toBe("");

    vi.mocked(useDaemonStatus).mockReturnValue(st("disconnected"));
    r.rerender(tree());
    act(() => {
      vi.advanceTimersByTime(BANNER_GRACE_MS);
    });
    expect(screen.getByRole("alert")).not.toBeNull();
    expect(prop("--notices-h")).toBe("76px");
    expect(prop("--notices-daemon-h")).toBe("36px");

    vi.mocked(useDaemonStatus).mockReturnValue(st("idle"));
    r.rerender(tree());
    expect(prop("--notices-h")).toBe("40px");
    expect(prop("--notices-daemon-h")).toBe("");

    act(() => screen.getByTestId("new-build-dismiss").click());
    expect(root().hasAttribute("data-kb-banner")).toBe(false);
    expect(prop("--notices-h")).toBe("");
  });
});
