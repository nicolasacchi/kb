// @vitest-environment jsdom
import { Profiler } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import DaemonStatus from "./DaemonStatus";

type Tick = (payload: Record<string, unknown>) => void;
const h = vi.hoisted(() => ({ tick: null as null | Tick, unsub: vi.fn() }));
const fleet = vi.hoisted(() => ({
  status: {
    phase: "idle",
    inFlight: 0,
    openErrors: 0,
    openComments: 0,
    authSuspect: false,
    daemons: [] as unknown[],
  },
}));

vi.mock("../../api/sse", () => ({
  sse: {
    start: () => {},
    subscribe: (fn: (s: unknown) => void) => {
      fn(fleet.status);
      return () => {};
    },
    // DaemonStatus subscribes first; the popover's metrics hook must not
    // replace the captured callback.
    subscribeEvent: (type: string, fn: Tick) => {
      if (type === "metrics.tick" && !h.tick) h.tick = fn;
      return h.unsub;
    },
  },
}));
vi.mock("../../api/client", () => ({
  fetchCrossStats: vi.fn().mockResolvedValue({
    total_docs: 1234,
    kbs: [{ name: "a" }, { name: "b" }],
    daemon: { name: "kb-test" },
  }),
}));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => null }));

afterEach(() => {
  cleanup();
  h.tick = null;
  fleet.status.openErrors = 0;
  fleet.status.daemons = [];
});

describe("DaemonStatus (the footer bar folded into the Spine)", () => {
  it("shows a text label beside the dot and keeps the popover closed", async () => {
    render(<DaemonStatus warnings={[]} />);
    const btn = await screen.findByRole("button", { name: /idle/ });
    expect(btn.textContent).toContain("idle");
    expect(screen.queryByRole("dialog", { name: "daemon status" })).toBeNull();
  });

  it("opens a popover with name, counts and warnings; Escape closes it", async () => {
    render(<DaemonStatus warnings={["build stamp drift"]} />);
    // a warning flips the label off "idle" (never hue-only)
    fireEvent.click(await screen.findByRole("button", { name: /1 environment warning/ }));
    const pop = screen.getByRole("dialog", { name: "daemon status" });
    await waitFor(() => expect(pop.textContent).toContain("1,234 artifacts · 2 kbs"));
    expect(pop.textContent).toContain("kb-test");
    expect(pop.textContent).toContain("build stamp drift");
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "daemon status" })).toBeNull();
  });

  it("DKSHELLA: the trigger is an IconBtn (name + title + act hook); Escape returns focus to it", async () => {
    render(<DaemonStatus warnings={[]} />);
    const btn = await screen.findByRole("button", { name: /idle/ });
    expect(btn.getAttribute("data-kb-act")).toBe("daemon-status");
    expect(btn.getAttribute("title")).toMatch(/: idle$/);
    expect(btn.className).toContain("kb-statusind__btn");
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "daemon status" })).toBeNull();
    expect(document.activeElement).toBe(btn);
  });

  it("is the one desktop status home: the popover carries per-daemon rows and fleet metrics", async () => {
    fleet.status.daemons = [
      { url: "http://127.0.0.1:4001", phase: "idle", inFlight: 0, openErrors: 2, openComments: 0 },
      { url: "http://127.0.0.1:4002", phase: "indexing", inFlight: 1, openErrors: 0, openComments: 3 },
    ];
    render(<DaemonStatus warnings={[]} />);
    fireEvent.click(await screen.findByRole("button", { name: /daemon status/ }));
    const pop = screen.getByRole("dialog", { name: "daemon status" });
    expect(pop.textContent).toContain("127.0.0.1:4001");
    expect(pop.textContent).toContain("127.0.0.1:4002");
    expect(pop.textContent).toContain("2 errors");
    expect(pop.textContent).toContain("1 running");
    expect(pop.textContent).toContain("3 comments");
    expect(pop.textContent).toContain("fleet metrics");
    expect(pop.textContent).toContain("req/s");
  });

  it("one cause: the word says what is wrong, not just that something is", async () => {
    const { rerender } = render(<DaemonStatus warnings={["a", "b"]} />);
    const btn = await screen.findByRole("button", { name: /2 environment warnings/ });
    expect(btn.textContent).toBe("2 warnings");
    rerender(<DaemonStatus warnings={["a"]} />);
    expect(btn.textContent).toBe("1 warning");
  });

  it("several causes: the word counts them, name and tooltip list them", async () => {
    fleet.status.openErrors = 1;
    render(<DaemonStatus warnings={["a", "b"]} />);
    const btn = await screen.findByRole("button", { name: /2 environment warnings/ });
    expect(btn.textContent).toBe("2 problems");
    for (const said of [btn.getAttribute("aria-label"), btn.getAttribute("title")]) {
      expect(said).toContain("1 error while indexing, 2 environment warnings");
    }
  });

  it("open errors lead to the page that lists them", async () => {
    fleet.status.openErrors = 3;
    render(
      <MemoryRouter>
        <DaemonStatus warnings={[]} />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByRole("button", { name: /3 errors/ }));
    const link = screen.getByRole("link", { name: "See them" });
    expect(link.getAttribute("href")).toBe("/settings#errors");
    fireEvent.click(link);
    expect(screen.queryByRole("dialog", { name: "daemon status" })).toBeNull();
  });

  it("still follows metrics.tick: request rate -> active, embedder degraded -> limited search", async () => {
    render(<DaemonStatus warnings={[]} />);
    expect(h.tick).not.toBeNull();
    act(() => h.tick!({ requests_last_sec: 3 }));
    const btn = await screen.findByRole("button", { name: /active/ });
    fireEvent.click(btn);
    expect(screen.getByRole("dialog").textContent).toContain("active · 3/s");
    act(() => h.tick!({ requests_last_sec: 0, embedder_degraded: true }));
    expect(screen.getByRole("dialog").textContent).toContain("embedder degraded");
    expect(screen.getByRole("button", { name: /limited search/ })).toBeTruthy();
  });

  it("says offline once the stats probe fails", async () => {
    const { fetchCrossStats } = await import("../../api/client");
    vi.mocked(fetchCrossStats).mockRejectedValueOnce(new Error("down"));
    render(<DaemonStatus warnings={[]} />);
    expect(await screen.findByRole("button", { name: /offline/ })).toBeTruthy();
  });

  it("a tick with nothing new to show renders nothing", async () => {
    const commits = vi.fn();
    render(
      <Profiler id="status" onRender={commits}>
        <DaemonStatus warnings={[]} />
      </Profiler>,
    );
    const tick = { requests_last_sec: 3, embedder_degraded: false, embedder_respawn_count: 0 };
    act(() => h.tick!(tick));
    await screen.findByRole("button", { name: /active/ });
    act(() => h.tick!(tick));
    commits.mockClear();
    for (let i = 0; i < 5; i++) act(() => h.tick!(tick));
    expect(commits).not.toHaveBeenCalled();
  });

  it("a tick after a pause brings the label back, even with the rate it already held", () => {
    const clock = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    try {
      const { rerender } = render(<DaemonStatus warnings={[]} />);
      act(() => h.tick!({ requests_last_sec: 3 }));
      expect(screen.getByRole("button", { name: /active/ })).toBeTruthy();
      clock.mockReturnValue(1_010_000);
      rerender(<DaemonStatus warnings={[]} />);
      expect(screen.getByRole("button", { name: /idle/ })).toBeTruthy();
      act(() => h.tick!({ requests_last_sec: 3 }));
      expect(screen.getByRole("button", { name: /active/ })).toBeTruthy();
    } finally {
      clock.mockRestore();
    }
  });

  it("drops the tick while the tab is hidden and takes it up again when shown", () => {
    const own = Object.getOwnPropertyDescriptor(document, "visibilityState");
    const show = (v: "visible" | "hidden") => {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => v });
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
    };
    try {
      render(<DaemonStatus warnings={[]} />);
      expect(h.tick).not.toBeNull();
      h.unsub.mockClear();
      show("hidden");
      show("hidden");
      expect(h.unsub).toHaveBeenCalledTimes(1);
      h.tick = null;
      show("visible");
      expect(h.tick).not.toBeNull();
    } finally {
      if (own) Object.defineProperty(document, "visibilityState", own);
      else delete (document as unknown as Record<string, unknown>).visibilityState;
    }
  });

  it("unsubscribes from metrics.tick on unmount", () => {
    const { unmount } = render(<DaemonStatus warnings={[]} />);
    unmount();
    expect(h.unsub).toHaveBeenCalled();
  });
});
