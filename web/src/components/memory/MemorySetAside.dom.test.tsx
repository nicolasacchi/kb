// @vitest-environment jsdom
// /memory?view=aside: the lines, what each press of Undo does, and that a line stays where it was.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import MemorySetAside from "./MemorySetAside";
import { fetchSetAsideMemories, removeMemoryVerdict, setMemoryVerdict } from "../../api/client";
import type { SetAsideMemory } from "../../api/generated/SetAsideMemory";
import { toast } from "../../lib/toast";

vi.mock("../../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/client")>()),
  fetchSetAsideMemories: vi.fn(),
  removeMemoryVerdict: vi.fn(),
  setMemoryVerdict: vi.fn(),
}));

const line = (
  id: string,
  verdict: SetAsideMemory["verdict"],
  about: Partial<SetAsideMemory["about"]> = {},
): SetAsideMemory => ({
  kb: "shared",
  id,
  title: `Fact ${id}`,
  source_relative: `${id}.html`,
  verdict,
  about: {
    sentence: "",
    reach: { every_project: true, projects: [] },
    verdicts: [verdict],
    ...about,
  },
});
const WRONG = { verdict: "wrong" as const, note: "the port is 81", by: "you", at: 200 };
const HERE = { verdict: "not_here" as const, project: "alpha", by: "you", at: 100 };

/** What the daemon holds. An Undo takes a line out, as there. */
let held: SetAsideMemory[] = [];
let client: QueryClient;

function draw(lines: SetAsideMemory[]) {
  held = lines;
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <MemorySetAside />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const rows = () => screen.findAllByTestId("memory-aside-row");
const facts = () => screen.getAllByTestId("memory-aside-facts").map((e) => e.textContent);
const acts = () => screen.getAllByTestId("memory-aside-act");
const press = async (at: number, detail = 1) => {
  await act(async () => void fireEvent.click(acts()[at], { detail }));
};
const readAgain = () => act(async () => void (await client.invalidateQueries({ queryKey: ["memories"] })));

beforeEach(() => {
  vi.mocked(fetchSetAsideMemories).mockImplementation(async () => ({ memories: held, total: held.length }));
  vi.mocked(removeMemoryVerdict).mockImplementation(async (_kb, id) => {
    held = held.filter((m) => m.id !== id);
    return { verdicts: [] };
  });
  vi.mocked(setMemoryVerdict).mockResolvedValue({ verdicts: [] });
});
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

describe("the set-aside view", () => {
  it("says why, his words as text, and offers only Undo", async () => {
    draw([line("a", { ...WRONG, note: "<b>81</b>" }), line("b", HERE)]);
    await rows();
    expect(facts()[0]).toMatch(/^wrong or old \u00b7 /);
    expect(facts()[1]).toMatch(/^not needed in alpha \u00b7 /);
    expect(screen.getByText("<b>81</b>")).toBeTruthy();
    expect(acts().map((b) => b.textContent)).toEqual(["Undo", "Undo"]);
  });

  it("an Undo keeps its line in place, and a second press sets it aside again with the same words", async () => {
    draw([line("a", WRONG), line("b", HERE)]);
    await rows();
    await press(0);
    expect(removeMemoryVerdict).toHaveBeenCalledWith("shared", "a", "wrong", undefined);
    await readAgain();
    // The daemon has one line now; the page still has both, in the same order.
    expect((await rows()).map((r) => r.dataset.id)).toEqual(["a", "b"]);
    expect(facts()[0]).toBe("Taken back. kb gives it to agents again.");

    await press(0);
    expect(setMemoryVerdict).toHaveBeenCalledWith("shared", "a", {
      verdict: "wrong",
      project: undefined,
      note: "the port is 81",
    });
    expect(acts()[0].textContent).toBe("Undo");
  });

  it("the second click of a double click does nothing", async () => {
    draw([line("a", WRONG)]);
    await rows();
    await press(0);
    await press(0, 2);
    expect(setMemoryVerdict).not.toHaveBeenCalled();
    expect(acts()[0].textContent).toBe("Set aside again");
  });

  it("says when agents still do not get it", async () => {
    draw([
      line("a", WRONG, { verdicts: [WRONG, HERE] }),
      line("b", WRONG, { below_floor: true }),
      line("c", HERE),
    ]);
    await rows();
    await press(0);
    await press(1);
    await press(2);
    expect(facts()).toEqual([
      "Taken back. It is still set aside by another line.",
      "Taken back. Its importance is too low for agents to get it.",
      "Taken back. kb gives it to agents in alpha again.",
    ]);
  });

  it("a press that fails changes nothing on the line", async () => {
    const err = vi.spyOn(toast, "err").mockImplementation(() => 0 as never);
    vi.mocked(removeMemoryVerdict).mockRejectedValue(new Error("read only"));
    draw([line("a", WRONG)]);
    await rows();
    await press(0);
    expect(acts()[0].textContent).toBe("Undo");
    expect(err).toHaveBeenCalledWith("\u201cFact a\u201d was not taken back: read only");
    err.mockRestore();
  });

  it("an empty list says so", async () => {
    draw([]);
    await waitFor(() => expect(screen.getByText("Nothing is set aside")).toBeTruthy());
  });
});
