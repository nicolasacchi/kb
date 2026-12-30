// @vitest-environment jsdom
//
// PH2-BAR - on a phone the trail queue bar is one 44 px row of glyph buttons
// (each keeps a name); the n/p key listener stays mounted.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import QueueBar from "./QueueBar";
import { isLastList } from "../../lib/lastList";

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => true }));
const setReadOverride = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useLists", () => ({
  useListDetail: () => ({
    loading: false,
    list: { title: "Trail", remaining_minutes: 12 },
    entries: [
      { id: "e1", artifact_id: "a1", source_relative: "a.html", read_state: "unread", tombstone: false },
      { id: "e2", artifact_id: "a2", source_relative: "b.html", read_state: "read", tombstone: false },
    ],
    setReadOverride,
  }),
}));
const navigateMock = vi.hoisted(() => vi.fn());
vi.mock("react-router-dom", async (orig) => ({
  ...(await orig<typeof import("react-router-dom")>()),
  useNavigate: () => navigateMock,
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const bar = () =>
  render(
    <MemoryRouter>
      <QueueBar kb="canon" listId="l1" entryId="e1" />
    </MemoryRouter>,
  );

describe("QueueBar on a phone", () => {
  it("makes the list that is being read the one the page Lists offers first", () => {
    localStorage.clear();
    bar();
    expect(isLastList({ kb: "canon", id: "l1" })).toBe(true);
  });

  it("is one row: list title, n/N, then glyph buttons that all keep a name", () => {
    const { container } = bar();
    const el = container.querySelector('[data-testid="queue-bar"]')!;
    expect(el.classList.contains("kb-queuebar--phone")).toBe(true);
    expect(el.querySelector(".kb-queuebar__pos")!.textContent).toBe("1/2");
    expect(el.querySelector(".kb-queuebar__left")).toBeNull();
    for (const b of Array.from(el.querySelectorAll("button")))
      expect(b.getAttribute("aria-label"), b.outerHTML).toBeTruthy();
    expect(el.querySelector('[data-testid="queue-next"]')).not.toBeNull();
  });

  it("next moves the entry pointer; the n key does the same", () => {
    const { container } = bar();
    fireEvent.click(container.querySelector('[data-testid="queue-next"]')!);
    expect(navigateMock).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(window, { key: "n" });
    expect(navigateMock).toHaveBeenCalledTimes(2);
  });

  it("the mark button toggles read state", () => {
    const { container } = bar();
    fireEvent.click(container.querySelector(".kb-queuebar__mark")!);
    expect(setReadOverride).toHaveBeenCalledWith("e1", "read");
  });
});
