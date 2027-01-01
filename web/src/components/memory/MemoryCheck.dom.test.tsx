// @vitest-environment jsdom
// The question on top of the Memory page: what it shows, what a yes does and in which order, and that a refusal, a
// failure or a change made elsewhere forgets nothing.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import ConfirmProvider from "../ConfirmProvider";
import MemoryCheck from "./MemoryCheck";
import { __resetLater } from "../../lib/memoryLater";
import { installMemStorage } from "../../lib/memStorage.testutil";
import { fetchMemoryTriage, forgetMemory, resolveComment, setMemoryLinks, type MemoryTriageItem } from "../../api/client";
import type { MemoryCopy } from "../../api/generated/MemoryCopy";

vi.mock("../../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/client")>()),
  fetchMemoryTriage: vi.fn(),
  forgetMemory: vi.fn(),
  resolveComment: vi.fn(),
  setMemoryLinks: vi.fn(),
}));

const DAY = 86_400;
const copyOf = (kb: string, id: string, created: number, over: Partial<MemoryCopy> = {}): MemoryCopy => ({
  kb,
  id,
  title: "Deploys need the lock",
  source_relative: `${id}.html`,
  created_unix: created,
  reach: { every_project: false, projects: ["alpha"] },
  ...over,
});

const PAIR: MemoryTriageItem = {
  kb: "memory-alpha",
  id: "old",
  title: "Deploys need the lock",
  reason_kind: "duplicate",
  reason: "near-duplicate",
  urgency: 1,
  copy: copyOf("memory-alpha", "old", DAY, { summary: "The first text." }),
  other: copyOf("shared", "new", 9 * DAY, {
    summary: "The second text.",
    reach: { every_project: false, projects: ["beta"] },
  }),
  other_links: { global: false, linked_kbs: ["alpha", "beta"] },
};
const FLAGGED: MemoryTriageItem = {
  kb: "shared",
  id: "bad",
  title: "The port is 80",
  reason_kind: "flagged",
  reason: "flagged",
  urgency: 3,
  copy: copyOf("shared", "bad", DAY, { title: "The port is 80" }),
  flag_reason: "It moved to 81.",
  flag_comment_id: "c7",
};
const REPLACED: MemoryTriageItem = {
  kb: "shared",
  id: "v1",
  title: "Use tool one",
  reason_kind: "superseded_not_forgotten",
  reason: "superseded",
  urgency: 2,
  copy: copyOf("shared", "v1", DAY, { title: "Use tool one" }),
  other: copyOf("shared", "v2", 5 * DAY, { title: "Use tool two" }),
};

/** The daemon's queue: what a second look finds. */
let queue: MemoryTriageItem[] = [];
const answerOf = (items: MemoryTriageItem[]) => ({
  items,
  total: items.length,
  scanned: 9,
  high_salience_threshold: 0.7,
  dormant_days: 60,
});

const onUnfold = vi.fn();
function draw(items: MemoryTriageItem[], over: { folded?: boolean; total?: number } = {}) {
  queue = items;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const page = (now: MemoryTriageItem[]) => (
    <QueryClientProvider client={client}>
      <ConfirmProvider>
        <MemoryRouter>
          <MemoryCheck
            items={now}
            total={over.total ?? now.length}
            folded={over.folded ?? false}
            onUnfold={onUnfold}
          />
        </MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>
  );
  const view = render(page(items));
  return { again: (now: MemoryTriageItem[]) => view.rerender(page(now)) };
}

const card = () => screen.getByTestId("memory-check");
const yes = () => fireEvent.click(screen.getByTestId("memory-check-yes"));
const no = () => fireEvent.click(screen.getByTestId("memory-check-no"));
const answerConfirm = (name: "Forget" | "Cancel") =>
  fireEvent.click(within(screen.getByRole("dialog", { hidden: true })).getByRole("button", { name, hidden: true }));
const settle = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
});
beforeEach(() => {
  installMemStorage();
  __resetLater();
  vi.mocked(fetchMemoryTriage).mockImplementation(async () => answerOf(queue));
  vi.mocked(forgetMemory).mockResolvedValue(undefined as never);
  vi.mocked(resolveComment).mockResolvedValue(undefined as never);
  vi.mocked(setMemoryLinks).mockImplementation(async (_kb, _id, links) => links as never);
});
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

describe("MemoryCheck: one question", () => {
  it("nothing waits = nothing is drawn", () => {
    draw([]);
    expect(screen.queryByTestId("memory-check")).toBeNull();
  });

  it("a pair shows both copies, where each lies, who gets it and which one goes", () => {
    draw([PAIR, FLAGGED]);
    expect(screen.getByTestId("memory-check-count").textContent).toBe("1 of 2");
    expect(card().textContent).toContain("The same memory is saved twice");
    const [goes, stays] = screen.getAllByTestId("memory-check-copy");
    expect(goes.dataset.id).toBe("old");
    expect(goes.textContent).toContain("This one goes");
    expect(goes.textContent).toContain("in memory-alpha \u00b7 for alpha");
    expect(stays.dataset.id).toBe("new");
    expect(stays.textContent).toContain("This one stays");
    expect(stays.textContent).toContain("in shared \u00b7 for beta");
    expect(screen.getByTestId("memory-check-lost").textContent).toBe("Every project that gets it now still gets it.");
    expect(screen.getByTestId("memory-check-yes").textContent).toBe("Forget the older copy");
    // Two answers, and nothing of the next question.
    expect(card().textContent).not.toContain("The port is 80");
  });

  it("the texts of both are one press away", () => {
    draw([PAIR]);
    expect(screen.queryByText("The first text.")).toBeNull();
    fireEvent.click(screen.getByTestId("memory-check-both"));
    expect(screen.getByText("The first text.")).toBeTruthy();
    expect(screen.getByText("The second text.")).toBeTruthy();
  });

  it("names the projects that would lose the memory, on the card and in the confirm", async () => {
    draw([{ ...PAIR, other_links: undefined, lost: { every_project: false, projects: ["gamma"] } }]);
    expect(screen.getByTestId("memory-check-lost").textContent).toBe("No longer given to: gamma.");
    yes();
    await settle();
    expect(screen.getByRole("dialog", { hidden: true }).textContent).toContain("No longer given to: gamma.");
    answerConfirm("Cancel");
    await settle();
    expect(forgetMemory).not.toHaveBeenCalled();
  });

  it("the copy that goes can be the newer one, and the button says so", () => {
    draw([{ ...PAIR, copy: { ...PAIR.copy!, created_unix: 20 * DAY } }]);
    expect(screen.getByTestId("memory-check-yes").textContent).toBe("Forget the newer copy");
  });
});

describe("MemoryCheck: yes", () => {
  it("asks first, then gives the other copy its projects, then forgets", async () => {
    draw([PAIR]);
    yes();
    await settle();
    expect(setMemoryLinks).not.toHaveBeenCalled();
    answerConfirm("Forget");
    await waitFor(() => expect(forgetMemory).toHaveBeenCalledTimes(1));
    expect(setMemoryLinks).toHaveBeenCalledWith("shared", "new", { global: false, linked_kbs: ["alpha", "beta"] });
    expect(vi.mocked(forgetMemory).mock.calls[0].slice(0, 2)).toEqual(["memory-alpha", "old"]);
    expect(vi.mocked(setMemoryLinks).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(forgetMemory).mock.invocationCallOrder[0],
    );
    await waitFor(() => expect(screen.queryByTestId("memory-check")).toBeNull());
  });

  it("forgets nothing when the projects could not be carried over", async () => {
    vi.mocked(setMemoryLinks).mockRejectedValue(new Error("disk full"));
    draw([PAIR]);
    yes();
    await settle();
    answerConfirm("Forget");
    await waitFor(() => expect(setMemoryLinks).toHaveBeenCalled());
    await settle();
    expect(forgetMemory).not.toHaveBeenCalled();
    expect(card()).toBeTruthy();
  });

  it("forgets nothing when the question changed in the meantime", async () => {
    draw([PAIR]);
    for (const now of [[], [{ ...PAIR, lost: { every_project: true, projects: [] } }]]) {
      queue = now;
      yes();
      await settle();
      answerConfirm("Forget");
      await settle();
      await waitFor(() => expect((screen.getByTestId("memory-check-yes") as HTMLButtonElement).disabled).toBe(false));
    }
    expect(fetchMemoryTriage).toHaveBeenCalledTimes(2);
    expect(setMemoryLinks).not.toHaveBeenCalled();
    expect(forgetMemory).not.toHaveBeenCalled();
  });

  it("the next question takes the place, with the keyboard on its title", async () => {
    draw([REPLACED, FLAGGED]);
    expect(card().textContent).toContain("A newer memory replaces this one");
    yes();
    await settle();
    answerConfirm("Forget");
    await waitFor(() => expect(card().dataset.kind).toBe("flagged"));
    expect(vi.mocked(forgetMemory).mock.calls[0].slice(0, 2)).toEqual(["shared", "v1"]);
    expect(screen.getByTestId("memory-check-count").textContent).toBe("1 of 1");
    await waitFor(() => expect(document.activeElement?.textContent).toContain("To check"));
  });

  it("a pair is not asked about once its other copy was forgotten: both would be gone", async () => {
    const other: MemoryTriageItem = { ...PAIR, kb: "shared", id: "x", copy: copyOf("shared", "x", 2 * DAY), other: PAIR.copy };
    draw([PAIR, other]);
    yes();
    await settle();
    answerConfirm("Forget");
    await waitFor(() => expect(screen.queryByTestId("memory-check")).toBeNull());
    expect(forgetMemory).toHaveBeenCalledTimes(1);
  });
});

describe("MemoryCheck: no", () => {
  it("'Not now' hides one question on this device, and touches no memory", async () => {
    draw([PAIR, FLAGGED]);
    no();
    await waitFor(() => expect(card().dataset.kind).toBe("flagged"));
    cleanup();
    draw([PAIR]);
    expect(screen.queryByTestId("memory-check")).toBeNull();
    expect(forgetMemory).not.toHaveBeenCalled();
    expect(setMemoryLinks).not.toHaveBeenCalled();
  });

  it("'It is right' closes the agent's comment and keeps the memory", async () => {
    draw([FLAGGED]);
    expect(card().textContent).toContain("It moved to 81.");
    no();
    await waitFor(() => expect(resolveComment).toHaveBeenCalled());
    expect(vi.mocked(resolveComment).mock.calls[0].slice(0, 3)).toEqual(["shared", "bad", "c7"]);
    await waitFor(() => expect(screen.queryByTestId("memory-check")).toBeNull());
    expect(forgetMemory).not.toHaveBeenCalled();
  });

  it("one that is only not needed any more is asked as that, and a no keeps it", async () => {
    draw([{ ...FLAGGED, flag_reason: "Not needed any more: the newer one covers it and stays." }]);
    expect(card().textContent).toContain("Is this one still needed?");
    expect(screen.getByTestId("memory-check-no").textContent).toBe("Keep it");
    no();
    await waitFor(() => expect(resolveComment).toHaveBeenCalled());
    expect(forgetMemory).not.toHaveBeenCalled();
  });

  it("'It is right' answers one comment: a second one about the same memory is asked next", async () => {
    const { again } = draw([FLAGGED]);
    no();
    await waitFor(() => expect(screen.queryByTestId("memory-check")).toBeNull());
    again([{ ...FLAGGED, flag_comment_id: "c8", flag_reason: "And the host is wrong." }]);
    expect(card().textContent).toContain("And the host is wrong.");
  });

  it("'It is right' that was not saved keeps the question", async () => {
    vi.mocked(resolveComment).mockRejectedValue(new Error("offline"));
    draw([FLAGGED]);
    no();
    await settle();
    expect(card().dataset.kind).toBe("flagged");
  });
});

describe("MemoryCheck: it does not move under the reader", () => {
  it("a queue that comes back in another order keeps the question", () => {
    const { again } = draw([PAIR, FLAGGED]);
    again([FLAGGED, PAIR]);
    expect(card().dataset.kind).toBe("duplicate");
  });

  it("folded it is one line with the number, until it is opened", () => {
    draw([PAIR, FLAGGED], { folded: true, total: 40 });
    expect(screen.queryByTestId("memory-check")).toBeNull();
    expect(screen.getByTestId("memory-check-late").textContent).toContain("To check: 40.");
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(onUnfold).toHaveBeenCalledTimes(1);
  });
});
