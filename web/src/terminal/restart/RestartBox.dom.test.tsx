// @vitest-environment jsdom
//
// The box after a restart of the machine: a button on every row, one for all, and nothing that moves.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRestart } from "../../api/generated/TermRestart";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";
import { setRestartRev } from "../../api/terms";
import { ordered } from "../hub/switchTestKit";
import { boxRows, resetRestartBox, RestartBox } from "./RestartBox";
import { GoOnHere } from "./GoOnHere";
import { ReopenHere, useReopenHere } from "./ReopenHere";
import { mkAt, mkClosed, mkRound, mkSaid } from "./restartTestKit";
import { useRestart, UNDER_WAY_MS } from "./useRestart";

let said: TermRestart;
let sent: { path: string; body: unknown }[];
const onGone = vi.fn();
const NOW = 1_800_000_000_000;

const Where = () => <output data-testid="where">{useLocation().pathname}</output>;
function Page() {
  const round = useRestart()?.round;
  if (round === undefined) return null;
  const all = ordered(["a", "b", "c"].map((id) => mkClosed(id, { cwd: `/w/${id === "c" ? "two" : "one"}`, label: `job ${id}` })));
  return <RestartBox round={round} rows={boxRows(round, all)} inside={new Set()} freeBytes={null} now={NOW} phone={false} onGone={onGone} />;
}
const wrap = (children: React.ReactNode) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={["/terminals"]}>
        {children}
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  );
const mount = async (rows: TermRestartRow[]) => {
  said = mkSaid(mkRound(rows));
  const page = wrap(<Page />);
  await screen.findByTestId("restart-box");
  return page;
};
const part = (id: string, kind: "main" | "act"): HTMLElement => document.querySelector<HTMLElement>(`[data-term="${id}"] [data-rrow="${kind}"]`)!;
const order = () => screen.getAllByTestId("rrow").map((r) => r.getAttribute("data-term"));
const all = () => screen.getByTestId("restart-all");
/** The daemon says something else from now on. */
const now = async (rows: TermRestartRow[], o: Partial<NonNullable<TermRestart["round"]>> = {}) => {
  said = mkSaid(mkRound(rows, o), { rev: said.rev + 1 });
  await act(async () => setRestartRev(said.rev));
};

beforeEach(() => {
  resetRestartBox();
  sent = [];
  onGone.mockReset();
  setRestartRev(1);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input).split("/api/terms/restart")[1];
      if (path === undefined) return new Response("{}", { status: 404 });
      if (init?.method === "POST") sent.push({ path, body: JSON.parse(String(init.body)) });
      if (init?.method !== "POST" && path !== "") return new Response(JSON.stringify({ id: path.slice(1), questions: [{ text: "Keep it?", choices: ["Yes", "No"] }], helpers: [], files: 2 }));
      return new Response(JSON.stringify(said));
    }),
  );
});
afterEach(() => {
  cleanup();
  setRestartRev(undefined);
  vi.unstubAllGlobals();
});

describe("RestartBox", () => {
  it("every closed row has its own button, and it brings back only that terminal", async () => {
    await mount([mkAt("a", { was: "working" }), mkAt("b", { was: "finished" }), mkAt("c")]);
    for (const id of ["a", "b", "c"]) expect(part(id, "act").textContent).toBe("Reopen");
    expect(all().textContent).toBe("Reopen all (3)");
    fireEvent.click(part("b", "act"));
    await waitFor(() => expect(sent).toEqual([{ path: "/reopen", body: { ids: ["b"] } }]));
  });

  it("the button for all names what it covers, and after a filter only the rows that are shown", async () => {
    await mount([mkAt("a", { was: "working" }), mkAt("b", { was: "finished" }), mkAt("c", { was: "working" })]);
    fireEvent.click(screen.getByRole("button", { name: "Was at work 2" }));
    expect(order()).not.toContain("b");
    expect(all().textContent).toBe("Reopen these (2)");
    fireEvent.click(screen.getByTestId("restart-choose"));
    expect(all().textContent).toBe("Reopen chosen (0)");
    fireEvent.click(all());
    fireEvent.click(screen.getByRole("checkbox", { name: "Choose job a" }));
    expect(all().textContent).toBe("Reopen chosen (1)");
    fireEvent.click(all());
    await waitFor(() => expect(sent).toEqual([{ path: "/reopen", body: { ids: ["a"] } }]));
  });

  it("a row that is back stays where it is, and its button takes no press for a moment after it became Go on", async () => {
    const rows = [mkAt("a", { was: "working" }), mkAt("b", { was: "finished" }), mkAt("c")];
    await mount(rows);
    const before = order();
    part("a", "act").focus();
    await now([mkAt("a", { was: "working", step: "opening" }), rows[1], rows[2]]);
    await waitFor(() => expect(part("a", "act").textContent).toBe("Opening"));
    fireEvent.click(part("a", "act"));
    await now([mkAt("a", { was: "working", step: "open", go_on: true }), rows[1], rows[2]]);
    await waitFor(() => expect(part("a", "act").textContent).toBe("Go on"));
    expect(document.activeElement).toBe(part("a", "act"));
    expect(order()).toEqual(before);
    fireEvent.click(part("a", "act"));
    expect(sent).toEqual([]);
    const later = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 800);
    fireEvent.click(part("a", "act"));
    later.mockRestore();
    await waitFor(() => expect(sent).toEqual([{ path: "/go-on", body: { ids: ["a"] } }]));
    expect(all().textContent).toBe("Reopen all (2)");
  });

  it("while the line runs the button for all counts and takes no press; then it asks again by itself", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      await mount([mkAt("a", { step: "opening" }), mkAt("b", { step: "queued" }), mkAt("c", { step: "queued" })]);
      said.round!.run = { n: 1, of: 3 };
      await vi.advanceTimersByTimeAsync(UNDER_WAY_MS + 50);
      await waitFor(() => expect(all().textContent).toBe("Reopening 1 of 3"));
      fireEvent.click(all());
      expect(sent).toEqual([]);
      expect(part("b", "act").textContent).toBe("In line");
    } finally {
      vi.useRealTimers();
    }
  });

  it("Done puts it away", async () => {
    await mount([mkAt("a", { was: "finished", step: "open" })]);
    expect(all().textContent).toBe("Done");
    said = mkSaid(undefined, { rev: 5 });
    fireEvent.click(all());
    await waitFor(() => expect(screen.queryByTestId("restart-box")).toBeNull());
    expect(sent).toEqual([{ path: "/done", body: {} }]);
    expect(onGone).toHaveBeenCalledTimes(1);
  });

  it("the opened row says the question with its choices first, and leaves out what is not known", async () => {
    await mount([mkAt("a", { was: "asked", line: { kind: "asks", text: "Keep it?" } }), mkAt("b"), mkAt("c")]);
    fireEvent.click(part("a", "main"));
    const details = await screen.findByTestId("rrow-details");
    await waitFor(() => expect(within(details).getByTestId("rrow-question-0").textContent).toBe("The questionKeep it?YesNo"));
    expect(details.textContent).toContain("2 files you had sent");
    expect(details.textContent).not.toContain("Branch");
    expect(details.textContent).toContain("Changes (after Reopen)");
  });

  it("Open goes to the terminal; Right goes from a row to its button", async () => {
    await mount([mkAt("a", { was: "finished", step: "open" }), mkAt("b"), mkAt("c")]);
    part("a", "main").focus();
    fireEvent.keyDown(part("a", "main"), { key: "ArrowRight" });
    expect(document.activeElement).toBe(part("a", "act"));
    fireEvent.click(part("a", "act"));
    expect(screen.getByTestId("where").textContent).toBe("/terminals/a");
  });
});

describe("the page of one terminal", () => {
  function Card() {
    const here = useReopenHere("a");
    return here === null ? <GoOnHere termId="a" place="over" /> : <ReopenHere {...here} />;
  }
  it("has Reopen and Reopen all, then Go on in their place", async () => {
    said = mkSaid(mkRound([mkAt("a", { was: "working" }), mkAt("b")]));
    wrap(<Card />);
    expect((await screen.findByTestId("reopen-here-all")).textContent).toBe("Reopen all (2)");
    fireEvent.click(screen.getByTestId("pause-card-resume"));
    await waitFor(() => expect(sent).toEqual([{ path: "/reopen", body: { ids: ["a"] } }]));
    await now([mkAt("a", { was: "working", step: "open", go_on: true }), mkAt("b")]);
    const go = await screen.findByTestId("go-on-here-press");
    expect(go.textContent).toBe("Go on");
    await now([mkAt("a", { was: "working", step: "open", told: "sent" }), mkAt("b")]);
    await waitFor(() => expect(screen.queryByTestId("go-on-here")).toBeNull());
  });
});
