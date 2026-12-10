// @vitest-environment jsdom
//
// PH2SHELLB - one banner row on a phone. The daemon-down banner and the newer-version notice share
// one slot: daemon-down wins, the root carries `data-kb-banner` while a row shows (DKSHELLB: on desktop
// too, with `--notices-h`), and the terminal-slot markup is untouched.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import DaemonDownBanner, { BANNER_GRACE_MS } from "./DaemonDownBanner";
import NewBuildNotice from "./NewBuildNotice";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { refreshIdentity } from "../../hooks/useArtifactHost";
import { SETTLE_MS } from "../../hooks/useNewBuild";
import type { AggregatedStatus } from "../../api/sse";

vi.mock("../../hooks/useDaemonStatus", () => ({ useDaemonStatus: vi.fn() }));
vi.mock("../../hooks/useArtifactHost", () => ({ refreshIdentity: vi.fn() }));

function st(phase: "idle" | "disconnected", authSuspect = false): AggregatedStatus {
  return {
    phase,
    inFlight: 0,
    openErrors: 0,
    openComments: 0,
    authSuspect,
    daemons: [
      {
        url: window.location.origin,
        phase,
        inFlight: 0,
        openErrors: 0,
        openComments: 0,
        lastEventAt: null,
        authSuspect,
      },
    ],
  };
}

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

function tree(path = "/") {
  return (
    <MemoryRouter initialEntries={[path]}>
      <DaemonDownBanner />
      <NewBuildNotice />
    </MemoryRouter>
  );
}

const attr = () => document.documentElement.hasAttribute("data-kb-banner");

async function settleNewBuild(): Promise<void> {
  await act(async () => {
    window.dispatchEvent(Object.assign(new Event("pageshow"), { persisted: true }));
  });
  for (let i = 0; i < 2; i++) {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SETTLE_MS);
    });
  }
}

function setDown(r: ReturnType<typeof render>, down: boolean, authSuspect = false) {
  vi.mocked(useDaemonStatus).mockReturnValue(st(down ? "disconnected" : "idle", authSuspect));
  r.rerender(tree());
  if (down) {
    act(() => {
      vi.advanceTimersByTime(BANNER_GRACE_MS);
    });
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("__KB_BUILD_SHA__", "aaaaaaaa");
  window.sessionStorage.clear();
  vi.mocked(useDaemonStatus).mockReturnValue(st("idle"));
  vi.mocked(refreshIdentity).mockResolvedValue({ build_sha: "bbbbbbbb" } as never);
});
afterEach(() => {
  cleanup();
  document.querySelectorAll('[data-testid="term-needs-slot"]').forEach((e) => e.remove());
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("banners on a phone", () => {
  beforeEach(() => stubMedia(true));

  it("daemon-down is one short row, the whole sentence is its name, and the root attribute follows it", () => {
    const r = render(tree());
    expect(attr()).toBe(false);
    setDown(r, true, true);
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("Offline, reconnecting");
    expect(alert.textContent).not.toContain("Content may be stale");
    expect(alert.getAttribute("aria-label")).toContain("Lost connection to the daemon");
    expect(alert.getAttribute("aria-label")).toContain("reload to sign in");
    expect(alert.querySelector("a")?.textContent).toBe("reload to sign in");
    expect(attr()).toBe(true);
    setDown(r, false);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(attr()).toBe(false);
  });

  it("the newer-version notice is a row with two icon buttons and the terminals sentence as a description", async () => {
    const r = render(tree());
    await settleNewBuild();
    const n = screen.getByTestId("new-build-notice");
    expect(n.getAttribute("data-slot")).toBe("app");
    expect(n.getAttribute("aria-description")).toBe("Reloading does not end your open terminals.");
    expect(n.textContent).not.toContain("Reloading does not end");
    expect(screen.getByTestId("new-build-reload").getAttribute("aria-label")).toBe("Reload");
    expect(screen.getByTestId("new-build-dismiss").getAttribute("aria-label")).toBe("Dismiss");
    expect(attr()).toBe(true);
    fireEvent.click(screen.getByTestId("new-build-dismiss"));
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
    expect(attr()).toBe(false);
    r.unmount();
  });

  it("with both conditions true only the daemon-down row shows, then the notice returns on recovery", async () => {
    const r = render(tree());
    await settleNewBuild();
    expect(screen.getByTestId("new-build-notice")).not.toBeNull();
    setDown(r, true);
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(attr()).toBe(true);
    setDown(r, false);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByTestId("new-build-notice")).not.toBeNull();
    expect(attr()).toBe(true);
  });

  it("the terminal-slot notice keeps the desktop markup and sets no root attribute", async () => {
    const slot = document.createElement("div");
    slot.setAttribute("data-testid", "term-needs-slot");
    document.body.appendChild(slot);
    render(
      <MemoryRouter initialEntries={["/terminals/t-1"]}>
        <NewBuildNotice />
      </MemoryRouter>,
    );
    await settleNewBuild();
    const n = screen.getByTestId("new-build-notice");
    expect(n.getAttribute("data-slot")).toBe("term");
    expect(n.textContent).toContain("Reloading does not end your open terminals");
    expect(n.textContent).toContain("Dismiss");
    expect(attr()).toBe(false);
  });
});

describe("banners on a desktop width", () => {
  beforeEach(() => stubMedia(false));

  it("keep the full sentence, a Dismiss icon button, and publish the root attribute (DKSHELLB)", async () => {
    const r = render(tree());
    await settleNewBuild();
    expect(screen.getByTestId("new-build-notice").textContent).toContain("Reloading does not end your open terminals");
    const dismiss = screen.getByTestId("new-build-dismiss");
    expect(dismiss.getAttribute("aria-label")).toBe("Dismiss");
    expect(dismiss.textContent).toBe("");
    expect(attr()).toBe(true);
    setDown(r, true);
    expect(screen.getByRole("alert").textContent).toContain("Lost connection to the daemon");
    expect(attr()).toBe(true);
  });
});
