// @vitest-environment jsdom
//
// PH2-TRIAGE-A - a reading-list card on a phone: title, kb chip, Pin and More (archive lives in the sheet) and
// one Play for Continue; the desktop card keeps its text buttons.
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

describe("ListCard on a phone", () => {
  it("has Pin (aria-pressed), More and exactly one Continue Play; no text pin/archive buttons", () => {
    const { container } = card();
    expect(screen.getByTestId("list-card").className).toContain("kb-list-card--phone");
    expect(screen.getByTestId("list-card-pin").getAttribute("aria-pressed")).toBe("false");
    expect(screen.getByTestId("list-card-more")).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Continue reading" })).toHaveLength(1);
    expect(container.querySelector(".kb-list-card__act")).toBeNull();
  });

  it("Pin reports the flip; More holds archive", () => {
    const { onPin, onArchive } = card();
    fireEvent.click(screen.getByTestId("list-card-pin"));
    expect(onPin).toHaveBeenCalledWith(expect.objectContaining({ id: "l1" }), true);
    fireEvent.click(screen.getByTestId("list-card-more"));
    expect(screen.getByRole("dialog", { name: "list actions" })).toBeTruthy();
    fireEvent.click(screen.getByTestId("list-card-archive"));
    expect(onArchive).toHaveBeenCalledWith(expect.objectContaining({ id: "l1" }), true);
  });

  it("Continue is disabled once everything is read", () => {
    card({ read_count: 4 });
    expect((screen.getByTestId("list-card-continue") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("ListCard of an empty list", () => {
  it.each([true, false])("offers to add documents instead of a dead Continue (phone: %s)", (onPhone) => {
    phone.on = onPhone;
    const { container } = card({ entry_count: 0, read_count: 0, remaining_minutes: 0 });
    expect(screen.queryByRole("button", { name: "Continue reading" })).toBeNull();
    expect(screen.getByRole("link", { name: "Add documents" }).getAttribute("href")).toBe("/lists/canon/l1");
    expect(container.querySelector(".kb-list-progress")).toBeNull();
  });
});

describe("ListCard on a desktop", () => {
  it("keeps the text pin / archive / Continue buttons", () => {
    phone.on = false;
    const { container } = card();
    expect(container.querySelectorAll(".kb-list-card__act")).toHaveLength(2);
    expect(screen.queryByTestId("list-card-pin")).toBeNull();
    expect(screen.getByRole("button", { name: "Continue reading" }).className).toBe("kb-list-card__continue");
  });
});
