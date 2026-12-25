// @vitest-environment jsdom
//
// PH2-TRIAGE-A - an entry row on a phone: the read mark is a visible target that opens the entry sheet (move up
// and down, edit note, remove), there is no hover strip and no `draggable`. The desktop row is unchanged.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import EntryRow from "./EntryRow";
import type { ListEntry } from "../../api/client";

const phone = vi.hoisted(() => ({ on: true }));
vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => phone.on }));

const entry = (over: Partial<ListEntry> = {}): ListEntry =>
  ({
    id: "e1",
    artifact_id: "a1",
    position: 0,
    title: "First doc",
    source_relative: "a.html",
    folder: "",
    note: null,
    read_state: "unread",
    read_override: null,
    tombstone: false,
    is_session: false,
    anchor: null,
    anchor_stale: false,
    est_minutes: null,
    ...over,
  }) as unknown as ListEntry;

function row(e: ListEntry = entry()) {
  const h = { onToggleRead: vi.fn(), onNote: vi.fn(), onMoveBy: vi.fn(), onDropBefore: vi.fn(), onRemove: vi.fn(), onDragState: vi.fn() };
  const r = render(
    <MemoryRouter>
      <ol>
        <EntryRow entry={e} kb="canon" listId="l1" {...h} />
      </ol>
    </MemoryRouter>,
  );
  return { ...r, h };
}

afterEach(() => {
  phone.on = true;
  cleanup();
});

describe("EntryRow on a phone", () => {
  it("is not draggable, has no hover strip, and keeps the entry hooks", () => {
    const { container } = row();
    const li = container.querySelector("li")!;
    expect(li.getAttribute("draggable")).toBeNull();
    expect(li.getAttribute("data-testid")).toBe("list-entry");
    expect(li.getAttribute("data-entry-id")).toBe("e1");
    expect(container.querySelector(".kb-listd__acts")).toBeNull();
    expect(container.querySelector(".kb-listd__note.is-empty")).toBeNull();
  });

  it("the read mark keeps its accessible name and opens the entry sheet instead of toggling", () => {
    const { h } = row();
    const mark = screen.getByRole("button", { name: "read state: unread" });
    fireEvent.click(mark);
    expect(h.onToggleRead).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "entry actions" })).toBeTruthy();
  });

  it("Move up calls onMoveBy(id, -1) and closes the sheet; Remove calls onRemove(id)", () => {
    const { h } = row();
    fireEvent.click(screen.getByRole("button", { name: "read state: unread" }));
    fireEvent.click(screen.getByTestId("entry-act-up"));
    expect(h.onMoveBy).toHaveBeenCalledWith("e1", -1);
    expect(screen.queryByRole("dialog", { name: "entry actions" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "read state: unread" }));
    fireEvent.click(screen.getByTestId("entry-act-down"));
    expect(h.onMoveBy).toHaveBeenLastCalledWith("e1", 1);
    fireEvent.click(screen.getByRole("button", { name: "read state: unread" }));
    fireEvent.click(screen.getByTestId("entry-act-remove"));
    expect(h.onRemove).toHaveBeenCalledWith("e1");
  });

  it("Mark as read is a sheet row, so the override toggle is still reachable", () => {
    const { h } = row();
    fireEvent.click(screen.getByRole("button", { name: "read state: unread" }));
    fireEvent.click(screen.getByTestId("entry-act-read"));
    expect(h.onToggleRead).toHaveBeenCalledTimes(1);
  });

  it("Add a note opens the note editor and saving reports it", () => {
    const { h } = row();
    fireEvent.click(screen.getByRole("button", { name: "read state: unread" }));
    fireEvent.click(screen.getByTestId("entry-act-note"));
    const ta = screen.getByLabelText("entry note");
    fireEvent.change(ta, { target: { value: "check the intro" } });
    fireEvent.blur(ta);
    expect(h.onNote).toHaveBeenCalledWith("e1", "check the intro");
  });

  it("a session entry keeps its non-interactive marker and gets an entry-actions button", () => {
    row(entry({ is_session: true }));
    expect(screen.queryByRole("button", { name: /read state/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "entry actions" }));
    expect(screen.getByRole("dialog", { name: "entry actions" })).toBeTruthy();
    expect(screen.queryByTestId("entry-act-read")).toBeNull();
  });
});

describe("EntryRow: what it says", () => {
  it("the title stands alone on its line, and the folder is whole in its tooltip", () => {
    const { container } = row(entry({ folder: "a/very/long/folder", est_minutes: 7 }));
    const line = container.querySelector(".kb-listd__line")!;
    expect(line.textContent).toBe("First doc");
    const folder = container.querySelector(".kb-listd__folder")!;
    expect(line.contains(folder)).toBe(false);
    expect(folder.getAttribute("title")).toBe("a/very/long/folder");
  });

  it("a document that left the kb says so in words", () => {
    row(entry({ tombstone: true, source_relative: undefined }));
    expect(screen.getByText("no longer in the kb")).toBeTruthy();
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("a note that could not be saved comes back into the editor with its text", async () => {
    phone.on = false;
    const { h } = row();
    h.onNote.mockRejectedValueOnce(new Error("offline"));
    fireEvent.click(screen.getByRole("button", { name: "add a note…" }));
    const box = screen.getByLabelText("entry note");
    fireEvent.change(box, { target: { value: "read the end first" } });
    fireEvent.blur(box);
    const again = (await screen.findByLabelText("entry note")) as HTMLTextAreaElement;
    expect(again.value).toBe("read the end first");
  });
});

describe("EntryRow on a desktop", () => {
  it("is draggable, keeps the hover strip and toggles read on a click", () => {
    phone.on = false;
    const { container, h } = row();
    expect(container.querySelector("li")!.getAttribute("draggable")).toBe("true");
    expect(container.querySelector(".kb-listd__acts")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "read state: unread" }));
    expect(h.onToggleRead).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog", { name: "entry actions" })).toBeNull();
  });
});
