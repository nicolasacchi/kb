// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import NewBuildNotice from "./NewBuildNotice";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { refreshIdentity } from "../../hooks/useArtifactHost";
import { DISMISS_KEY, pageActions, SETTLE_MS, VISIBILITY_THROTTLE_MS } from "../../hooks/useNewBuild";
import type { AggregatedStatus } from "../../api/sse";

vi.mock("../../hooks/useDaemonStatus", () => ({ useDaemonStatus: vi.fn() }));
vi.mock("../../hooks/useArtifactHost", () => ({ refreshIdentity: vi.fn() }));

const BUNDLE = "aaaaaaaa";

function st(phase: "idle" | "disconnected"): AggregatedStatus {
  return {
    phase,
    inFlight: 0,
    openErrors: 0,
    openComments: 0,
    authSuspect: false,
    daemons: [
      {
        url: window.location.origin,
        phase,
        inFlight: 0,
        openErrors: 0,
        openComments: 0,
        lastEventAt: null,
        authSuspect: false,
      },
    ],
  };
}

function ident(sha: string | null) {
  return { build_sha: sha } as never;
}

function mount(path = "/") {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <NewBuildNotice />
    </MemoryRouter>,
  );
}

async function settle(): Promise<void> {
  // first wait + fetch, second wait + fetch
  for (let i = 0; i < 2; i++) {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SETTLE_MS);
    });
  }
}

async function reconnect(r: ReturnType<typeof mount>, path = "/"): Promise<void> {
  vi.mocked(useDaemonStatus).mockReturnValue(st("disconnected"));
  r.rerender(
    <MemoryRouter initialEntries={[path]}>
      <NewBuildNotice />
    </MemoryRouter>,
  );
  vi.mocked(useDaemonStatus).mockReturnValue(st("idle"));
  r.rerender(
    <MemoryRouter initialEntries={[path]}>
      <NewBuildNotice />
    </MemoryRouter>,
  );
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("__KB_BUILD_SHA__", BUNDLE);
  window.sessionStorage.clear();
  vi.mocked(useDaemonStatus).mockReturnValue(st("idle"));
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("NewBuildNotice", () => {
  it("appears after a reconnect whose identity settles on a new sha", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
    await reconnect(r);
    await settle();
    expect(screen.getByTestId("new-build-notice").textContent).toContain("Reloading does not end your open terminals");
    expect(refreshIdentity).toHaveBeenCalledTimes(2);
  });

  it("stays absent when the daemon sha equals the bundle (dirty ignored)", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident(`${BUNDLE}-dirty`));
    const r = mount();
    await reconnect(r);
    await settle();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
  });

  it.each(["unknown", "0.0.0-dev", ""])("stays absent for a %j daemon stamp", async (sha) => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident(sha));
    const r = mount();
    await reconnect(r);
    await settle();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
  });

  it("stays absent when the bundle stamp is unknown", async () => {
    vi.stubGlobal("__KB_BUILD_SHA__", "unknown");
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount();
    await reconnect(r);
    await settle();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
  });

  it("a single differing read followed by a different one never shows (mid-redeploy)", async () => {
    vi.mocked(refreshIdentity)
      .mockResolvedValueOnce(ident("bbbbbbbb"))
      .mockResolvedValueOnce(ident("cccccccc"));
    const r = mount();
    await reconnect(r);
    await settle();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
  });

  it("a failed read shows nothing", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(null);
    const r = mount();
    await reconnect(r);
    await settle();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
  });

  it("dismiss hides it for that sha, survives re-render, and returns for another sha", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount();
    await reconnect(r);
    await settle();
    fireEvent.click(screen.getByTestId("new-build-dismiss"));
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
    expect(window.sessionStorage.getItem(DISMISS_KEY)).toBe("bbbbbbbb");
    r.rerender(
      <MemoryRouter>
        <NewBuildNotice />
      </MemoryRouter>,
    );
    expect(screen.queryByTestId("new-build-notice")).toBeNull();

    vi.mocked(refreshIdentity).mockResolvedValue(ident("dddddddd"));
    await reconnect(r);
    await settle();
    expect(screen.getByTestId("new-build-notice")).toBeTruthy();
  });

  it("Reload calls the page reload; showing never moves focus", async () => {
    const reload = vi.spyOn(pageActions, "reload").mockImplementation(() => {});
    const input = document.createElement("textarea");
    document.body.appendChild(input);
    input.focus();
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount();
    await reconnect(r);
    await settle();
    expect(document.activeElement).toBe(input);
    fireEvent.click(screen.getByTestId("new-build-reload"));
    expect(reload).toHaveBeenCalledTimes(1);
    input.remove();
  });

  it("a persisted pageshow re-reads once; a non-persisted one does not", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    mount();
    const plain = new Event("pageshow");
    Object.defineProperty(plain, "persisted", { value: false });
    window.dispatchEvent(plain);
    await settle();
    expect(refreshIdentity).not.toHaveBeenCalled();
    const e = new Event("pageshow");
    Object.defineProperty(e, "persisted", { value: true });
    window.dispatchEvent(e);
    await settle();
    expect(refreshIdentity).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId("new-build-notice")).toBeTruthy();
  });

  it("visibilitychange to visible re-reads once per throttle window", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident(BUNDLE));
    mount();
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    await settle();
    document.dispatchEvent(new Event("visibilitychange"));
    await settle();
    expect(refreshIdentity).toHaveBeenCalledTimes(2); // one settle pair only
    await act(async () => {
      await vi.advanceTimersByTimeAsync(VISIBILITY_THROTTLE_MS);
    });
    document.dispatchEvent(new Event("visibilitychange"));
    await settle();
    expect(refreshIdentity).toHaveBeenCalledTimes(4);
  });

  it("on a terminal page it portals into the shell's needs slot", async () => {
    const slot = document.createElement("div");
    slot.setAttribute("data-testid", "term-needs-slot");
    document.body.appendChild(slot);
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount("/terminals/t-1");
    await reconnect(r, "/terminals/t-1");
    await settle();
    const n = screen.getByTestId("new-build-notice");
    expect(slot.contains(n)).toBe(true);
    expect(n.getAttribute("data-slot")).toBe("term");
    slot.remove();
  });

  it("on a terminal page without the slot it falls back to the app strip", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount("/terminals/t-1");
    await reconnect(r, "/terminals/t-1");
    await settle();
    expect(screen.getByTestId("new-build-notice").getAttribute("data-slot")).toBe("app");
  });
});

describe("NewBuildNotice terminal slot and dismiss key", () => {
  it("moves into the terminal slot when the user navigates there with the notice already shown", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const { Routes, Route, useNavigate } = await import("react-router-dom");
    let go: (p: string) => void = () => {};
    function Nav() {
      go = useNavigate();
      return null;
    }
    const r = render(
      <MemoryRouter initialEntries={["/"]}>
        <Nav />
        <NewBuildNotice />
        <Routes>
          <Route path="*" element={null} />
        </Routes>
      </MemoryRouter>,
    );
    await reconnect(r);
    await settle();
    expect(screen.getByTestId("new-build-notice").getAttribute("data-slot")).toBe("app");
    act(() => go("/terminals/x"));
    const slot = document.createElement("div");
    slot.setAttribute("data-testid", "term-needs-slot");
    await act(async () => {
      document.body.appendChild(slot);
      await Promise.resolve();
    });
    expect(screen.getByTestId("new-build-notice").getAttribute("data-slot")).toBe("term");
    expect(slot.contains(screen.getByTestId("new-build-notice"))).toBe(true);
    slot.remove();
  });

  it("dismiss is keyed on the base sha: a -dirty flip of the same build stays dismissed", async () => {
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb"));
    const r = mount();
    await reconnect(r);
    await settle();
    fireEvent.click(screen.getByTestId("new-build-dismiss"));
    expect(window.sessionStorage.getItem(DISMISS_KEY)).toBe("bbbbbbbb");
    vi.mocked(refreshIdentity).mockResolvedValue(ident("bbbbbbbb-dirty"));
    await reconnect(r);
    await settle();
    expect(screen.queryByTestId("new-build-notice")).toBeNull();
  });
});
