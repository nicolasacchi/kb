// @vitest-environment jsdom
//
// PH2-BAR - on a phone the bar variant has no button: the reading lists are a
// slim sheet opened by the Cmdk event (and the More sheet's row, which raises
// the same event). The toggle logic is the desktop popover's.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import AddToListButton from "./AddToListButton";

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => true }));

const api = vi.hoisted(() => ({
  addListEntry: vi.fn(),
  removeListEntry: vi.fn(),
  fetchList: vi.fn(),
}));
vi.mock("../../api/client", () => api);
const create = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useLists", () => ({
  useLists: () => ({
    lists: [
      { kb: "k", id: "l1", title: "Reading", entry_count: 1, archived: false },
      { kb: "k", id: "l2", title: "Later", entry_count: 0, archived: false },
    ],
    create,
  }),
}));

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <AddToListButton kb="k" artifactId="a1" />
    </QueryClientProvider>,
  );
}
const open = () => act(() => void window.dispatchEvent(new Event("kb:add-to-list.open")));

beforeEach(() => {
  api.fetchList.mockImplementation(async (_kb: string, id: string) => ({
    entries: id === "l1" ? [{ id: "e1", artifact_id: "a1", anchor: null }] : [],
  }));
  api.addListEntry.mockResolvedValue({});
  api.removeListEntry.mockResolvedValue({});
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("AddToListButton bar variant on a phone", () => {
  it("renders nothing until the Cmdk event, then a slim sheet named reading lists", () => {
    const { container } = mount();
    expect(container.innerHTML).toBe("");
    open();
    const dlg = container.querySelector("[data-kb-sheet]")!;
    expect(dlg.getAttribute("role")).toBe("dialog");
    expect(dlg.classList.contains("kb-sheet--slim")).toBe(true);
    expect(dlg.querySelector("h2")!.textContent).toBe("reading lists");
    expect(container.querySelector('[data-kb-act="add-to-list"]')).toBeNull();
    expect(container.querySelectorAll(".kb-atl__row")).toHaveLength(2);
  });

  it("toggling an unchecked list adds the entry; a member list removes it", async () => {
    const { container } = mount();
    open();
    await vi.waitFor(() => {
      const boxes = container.querySelectorAll<HTMLInputElement>(".kb-atl__row input");
      expect(boxes[0].checked).toBe(true);
      expect(boxes[1].disabled).toBe(false);
    });
    const boxes = () => container.querySelectorAll<HTMLInputElement>(".kb-atl__row input");
    fireEvent.click(boxes()[1]);
    await vi.waitFor(() =>
      expect(api.addListEntry).toHaveBeenCalledWith("k", "l2", { artifact_id: "a1", anchor: null }),
    );
    // The toggle is busy-guarded: wait for the add to settle before the next tap.
    await vi.waitFor(() => expect(boxes()[1].disabled).toBe(false));
    await vi.waitFor(() => expect(api.fetchList.mock.calls.length).toBeGreaterThan(2));
    fireEvent.click(boxes()[0]);
    await vi.waitFor(() => expect(api.removeListEntry).toHaveBeenCalledWith("k", "l1", "e1"));
  });

  it("a tap inside the sheet does not close it; Escape does", () => {
    const { container } = mount();
    open();
    fireEvent.mouseDown(container.querySelector(".kb-atl__row")!);
    expect(container.querySelector("[data-kb-sheet]")).not.toBeNull();
    fireEvent.keyDown(container.querySelector("[data-kb-sheet]")!, { key: "Escape" });
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
  });
});
