// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useNavigate } from "react-router-dom";
import HostBoundary, { __resetHostToasts } from "./HostBoundary";
import { DegradedHeader, DegradedSheet, DegradedTabBar } from "./degraded";
import { __resetDegradedHosts, peekDegradedHosts } from "../lib/degradedHosts";
import { __resetToasts, peekToasts } from "../lib/toast";

let broken = true;
function Thrower(): null {
  if (broken) throw new TypeError("cwd.split is not a function");
  return null;
}
function Healthy() {
  return <span data-testid="healthy">ok</span>;
}
function GoTo({ to }: { to: string }) {
  const navigate = useNavigate();
  return (
    <button type="button" onClick={() => navigate(to)}>
      go
    </button>
  );
}

describe("HostBoundary (BPH-A1)", () => {
  const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  afterEach(() => {
    cleanup();
    broken = true;
    __resetDegradedHosts();
    __resetHostToasts();
    __resetToasts();
    errSpy.mockClear();
  });

  it("a throwing region renders its fallback, siblings stay, the failure is recorded and toasted once", () => {
    render(
      <MemoryRouter>
        <HostBoundary label="header" fallback={<DegradedHeader />}>
          <Thrower />
        </HostBoundary>
        <HostBoundary label="notify">
          <Thrower />
        </HostBoundary>
        <Healthy />
      </MemoryRouter>,
    );
    expect(screen.getByTestId("degraded-header").textContent).toContain("header failed to load");
    expect(screen.getByTestId("healthy")).toBeTruthy();
    expect(peekDegradedHosts()).toEqual([
      "header stopped: cwd.split is not a function (reload)",
      "notify stopped: cwd.split is not a function (reload)",
    ]);
    expect(peekToasts()).toHaveLength(2);
  });

  it("a null fallback (invisible host) still reports", () => {
    render(
      <MemoryRouter>
        <HostBoundary label="notify">
          <Thrower />
        </HostBoundary>
      </MemoryRouter>,
    );
    expect(peekDegradedHosts()).toHaveLength(1);
  });

  it("navigation retries the region and clears its entry (resetKey, not a key)", () => {
    render(
      <MemoryRouter initialEntries={["/a"]}>
        <GoTo to="/b" />
        <HostBoundary label="notify" fallback={<span data-testid="fb">fb</span>}>
          <Thrower />
          <Healthy />
        </HostBoundary>
      </MemoryRouter>,
    );
    expect(screen.getByTestId("fb")).toBeTruthy();
    broken = false;
    fireEvent.click(screen.getByText("go"));
    expect(screen.queryByTestId("fb")).toBeNull();
    expect(screen.getByTestId("healthy")).toBeTruthy();
    expect(peekDegradedHosts()).toEqual([]);
  });

  it("re-catching after navigation does not toast again", () => {
    render(
      <MemoryRouter initialEntries={["/a"]}>
        <GoTo to="/b" />
        <HostBoundary label="notify">
          <Thrower />
        </HostBoundary>
      </MemoryRouter>,
    );
    expect(peekToasts()).toHaveLength(1);
    fireEvent.click(screen.getByText("go"));
    expect(peekDegradedHosts()).toHaveLength(1);
    expect(peekToasts()).toHaveLength(1);
  });
});

describe("degraded fallbacks", () => {
  afterEach(cleanup);
  it("are plain links that need no router", () => {
    render(
      <div>
        <DegradedHeader />
        <DegradedTabBar />
        <DegradedSheet open onClose={() => {}} />
      </div>,
    );
    expect(screen.getAllByText("Home").length).toBeGreaterThan(0);
    expect(document.querySelectorAll("a[href='/terminals']").length).toBe(2);
  });
  it("the sheet renders nothing while closed and closes on the button", () => {
    const onClose = vi.fn();
    const { rerender } = render(<DegradedSheet open={false} onClose={onClose} />);
    expect(screen.queryByTestId("degraded-sheet")).toBeNull();
    rerender(<DegradedSheet open onClose={onClose} />);
    fireEvent.click(screen.getByText("Close"));
    expect(onClose).toHaveBeenCalled();
  });
});
