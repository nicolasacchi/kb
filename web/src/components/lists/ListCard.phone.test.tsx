// @vitest-environment jsdom
//
// MENU5 - a reading list on the page Lists is a row of two lines on a phone and on a computer: the title leads to the
// list, pin and archive are behind "...", and no row has a "Continue reading" of its own.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import ListCard from "./ListCard";
import type { ListSummary } from "../../api/client";

const phone = vi.hoisted(() => ({ on: true }));
vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => phone.on }));

const list = {
  id: "l1",
  kb: "canon",
  title: "Reading",
  description: null,
  pinned: false,
  archived: false,
  entry_count: 4,
  read_count: 1,
  in_progress_count: 0,
  remaining_minutes: 12,
} as unknown as ListSummary;

function card(over: Partial<ListSummary> = {}) {
  const onPin = vi.fn();
  const onArchive = vi.fn();
  const r = render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <ListCard list={{ ...list, ...over }} onPin={onPin} onArchive={onArchive} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { ...r, onPin, onArchive };
}

afterEach(() => {
  phone.on = true;
  cleanup();
});

describe.each([true, false])("a reading-list row (phone: %s)", (onPhone) => {
  it("is one link with its progress and what is left, and no button of its own but More", () => {
    phone.on = onPhone;
    const { container } = card();
    expect(screen.getByRole("link", { name: "Reading" }).getAttribute("href")).toBe("/lists/canon/l1");
    expect(container.textContent).toContain("1 of 4 read, 12 min left");
    expect(screen.getAllByRole("button")).toHaveLength(1);
    expect(screen.getByRole("button", { name: "more actions" })).toBeTruthy();
    expect(screen.queryByText("Continue reading")).toBeNull();
    expect(container.textContent).not.toContain("pinned");
  });

  it("More holds Pin and Archive", () => {
    phone.on = onPhone;
    const { onPin, onArchive } = card();
    fireEvent.click(screen.getByTestId("list-card-more"));
    fireEvent.click(screen.getByTestId("list-card-pin"));
    expect(onPin).toHaveBeenCalledWith(expect.objectContaining({ id: "l1" }), true);
    fireEvent.click(screen.getByTestId("list-card-more"));
    fireEvent.click(screen.getByTestId("list-card-archive"));
    expect(onArchive).toHaveBeenCalledWith(expect.objectContaining({ id: "l1" }), true);
  });

  it("says when all is read, when there is nothing, and that it is pinned", () => {
    phone.on = onPhone;
    expect(card({ read_count: 4 }).container.textContent).toContain("All read");
    cleanup();
    const empty = card({ entry_count: 0, read_count: 0, remaining_minutes: 0, pinned: true });
    expect(empty.container.textContent).toContain("No documents yet");
    expect(empty.container.textContent).toContain("pinned");
    expect(empty.container.querySelector(".kb-list-progress")).toBeNull();
  });
});
