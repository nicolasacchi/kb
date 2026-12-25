// @vitest-environment jsdom
//
// The anchors page: an unpin can be undone, and a list of stale anchors that
// could not be read never passes for an empty one.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import AnchorsRoute from "./anchors";
import { fetchStaleAnchors } from "../api/client";
import { __resetToasts, peekToasts } from "../lib/toast";

const h = vi.hoisted(() => ({ pin: vi.fn(async () => undefined), unpin: vi.fn(async () => undefined) }));

vi.mock("../hooks/useAnchors", () => ({
  useAnchors: () => ({
    anchors: [{ kb: "docs", artifact_id: "a1", created_at: 1, title: "The plan", source_relative: "plan.html" }],
    loading: false,
    error: null,
    pin: h.pin,
    unpin: h.unpin,
    refresh: vi.fn(),
  }),
}));
vi.mock("../api/sse", () => ({
  sse: { subscribeEvent: () => () => undefined, onResync: () => () => undefined },
}));
vi.mock("../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/client")>()),
  fetchStaleAnchors: vi.fn(),
}));

const mount = (url: string) =>
  render(
    <MemoryRouter initialEntries={[url]}>
      <AnchorsRoute />
    </MemoryRouter>,
  );

afterEach(() => {
  cleanup();
  __resetToasts();
  vi.clearAllMocks();
});

describe("anchors page", () => {
  it("an unpinned document can be pinned again from the toast", () => {
    mount("/anchors");
    fireEvent.click(screen.getByRole("button", { name: "unpin The plan" }));
    expect(h.unpin).toHaveBeenCalledWith("docs", "a1");
    peekToasts()[0].action!.onClick();
    expect(h.pin).toHaveBeenCalledWith("docs", "a1");
  });

  it("a failed read of the stale anchors is an error with a way to try again, not 'none'", async () => {
    vi.mocked(fetchStaleAnchors).mockRejectedValueOnce(new Error("daemon unreachable"));
    mount("/anchors?filter=stale");
    expect(screen.queryByText("No stale anchors")).toBeNull();
    const again = await screen.findByRole("button", { name: "Try again" });
    expect(screen.queryByText("No stale anchors")).toBeNull();

    vi.mocked(fetchStaleAnchors).mockResolvedValueOnce({ anchors: [] });
    fireEvent.click(again);
    expect(await screen.findByText("No stale anchors")).toBeTruthy();
  });

  it("a stale anchor opens its document on the comments", async () => {
    vi.mocked(fetchStaleAnchors).mockResolvedValueOnce({
      anchors: [
        {
          kb: "docs",
          artifact_id: "a1",
          comment_id: "c1",
          anchor_kind: "section",
          fuzzy_score: 0,
          source_relative: "plan.html",
        },
      ],
    });
    mount("/anchors?filter=stale");
    const link = await screen.findByRole("link", { name: /plan\.html/ });
    expect(link.getAttribute("href")).toBe("/a/docs/plan.html?panel=comments");
  });
});
