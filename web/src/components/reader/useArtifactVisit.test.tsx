// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render as renderBare } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";

const recordOpen = vi.fn(
  (): Promise<unknown> =>
    Promise.resolve({ visit_id: 7, scroll_y: 0, reading: null }),
);
vi.mock("../../api/history", async () => {
  const actual =
    await vi.importActual<typeof import("../../api/history")>(
      "../../api/history",
    );
  return { ...actual, recordOpen: (...a: unknown[]) => recordOpen(...(a as [])) };
});

import { useArtifactVisit } from "./ArtifactPane";
import { recordsReadingKey } from "../../hooks/useReadMark";

function render(ui: ReactElement) {
  const qc = new QueryClient();
  renderBare(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
  return qc;
}

function Probe({ enabled }: { enabled?: boolean }) {
  useArtifactVisit("k", "a1", enabled);
  return null;
}

afterEach(() => {
  cleanup();
  recordOpen.mockClear();
});

describe("useArtifactVisit enabled flag (OL TIME2)", () => {
  it("never calls history.open when enabled=false (a historical render is not a read)", () => {
    render(<Probe enabled={false} />);
    expect(recordOpen).not.toHaveBeenCalled();
  });

  it("learns from the answer whether the corpus records reading", async () => {
    const off = render(<Probe />);
    await act(async () => {});
    expect(off.getQueryData(recordsReadingKey("k"))).toBe(false);
    recordOpen.mockResolvedValueOnce({
      visit_id: 7,
      scroll_y: 0,
      reading: { active_ms: 0, sections: [] },
    });
    const on = render(<Probe />);
    await act(async () => {});
    expect(on.getQueryData(recordsReadingKey("k"))).toBe(true);
  });

  it("calls history.open once when enabled (default)", () => {
    render(<Probe />);
    expect(recordOpen).toHaveBeenCalledTimes(1);
  });
});
