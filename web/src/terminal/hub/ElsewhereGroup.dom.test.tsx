// @vitest-environment jsdom
//
// ELSEWHERE — the two lists of sessions that run in no terminal of kb: closed, short, one link per row.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";

const m = vi.hoisted(() => ({ rows: [] as unknown[], snoozed: new Map<string, unknown>() }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: m.rows, snoozed: m.snoozed }) }));

import { setMoveIn } from "../../api/terms";
import { ElsewhereGroup } from "./ElsewhereGroup";

const NOW = 1_000_000_000_000;
const live = (sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state: "working",
  source: "hook",
  confidence: "observed",
  since_unix: NOW / 1000 - 300,
  since_secs: 77_777,
  resume: "",
  blocked: false,
  place: "outside",
  name: `Name ${sid}`,
  ...o,
});
type P = Partial<React.ComponentProps<typeof ElsewhereGroup>>;
const ui = (p: P = {}) => (
  <MemoryRouter initialEntries={["/terminals?needs=1"]}>
    <ElsewhereGroup now={NOW} phone={false} {...p} />
  </MemoryRouter>
);
const outside = () => screen.queryByTestId("hub-elsewhere") as HTMLDetailsElement | null;
const helpers = () => screen.queryByTestId("hub-helpers") as HTMLDetailsElement | null;
const press = (d: HTMLElement) => fireEvent.click(d.querySelector("summary")!);

beforeEach(() => {
  m.rows = [];
  m.snoozed = new Map();
});
afterEach(cleanup);

describe("the group", () => {
  it("is not there without a session, nor for one whose place is not known", () => {
    m.rows = [live("a", { place: undefined }), live("b", { place: "terminal" })];
    const { container } = render(ui());
    expect(container.innerHTML).toBe("");
  });

  it("is one closed line with its number, and says what kb can and cannot do", () => {
    m.rows = [live("a"), live("b")];
    render(ui());
    expect(outside()!.open).toBe(false);
    expect(outside()!.querySelector("summary")!.textContent).toBe("Running outside kb (2)");
    expect(outside()!.textContent).toContain("These sessions run outside kb. kb shows their state but cannot type in them.");
    expect(helpers()).toBeNull();
  });

  it("in a window of one project has its sessions only, and in a group's window none", () => {
    m.rows = [live("a", { project: "alpha" }), live("b", { project: "beta" })];
    render(ui({ scope: { project: "alpha" } }));
    expect(outside()!.querySelector("summary")!.textContent).toBe("Running outside kb (1)");
    cleanup();
    const { container } = render(ui({ scope: { group: "g_0123456789ab" } }));
    expect(container.innerHTML).toBe("");
  });

  it("where a session can be moved here, says that instead", () => {
    m.rows = [live("a")];
    setMoveIn(true);
    try {
      render(ui());
      expect(outside()!.textContent).toContain("These sessions run outside kb. Open one to see it or move it here.");
      expect(outside()!.textContent).not.toContain("cannot type");
      expect(screen.queryByTestId("move-here")).toBeNull();
    } finally {
      setMoveIn(false);
    }
  });

  it("a helper has its own line, and is never said to run outside kb", () => {
    m.rows = [live("h", { place: "inside" })];
    render(ui());
    expect(outside()).toBeNull();
    expect(helpers()!.open).toBe(false);
    expect(helpers()!.querySelector("summary")!.textContent).toBe("1 helper inside your terminals");
    expect(document.body.textContent).not.toMatch(/outside kb|elsewhere/i);
    cleanup();
    m.rows = [live("h", { place: "inside" }), live("i", { place: "inside" }), live("o")];
    render(ui());
    expect(helpers()!.querySelector("summary")!.textContent).toBe("2 helpers inside your terminals");
    expect(within(outside()!).getAllByTestId("elsewhere-row")).toHaveLength(1);
  });

  it("shows five, and the rest after a press", () => {
    m.rows = ["1", "2", "3", "4", "5", "6", "7"].map((s) => live(s));
    render(ui({ open: true }));
    expect(screen.getAllByTestId("elsewhere-row")).toHaveLength(5);
    const more = screen.getByTestId("hub-elsewhere-more");
    expect(more.textContent).toBe("2 more");
    fireEvent.click(more);
    expect(screen.getAllByTestId("elsewhere-row")).toHaveLength(7);
    expect(screen.queryByTestId("hub-elsewhere-more")).toBeNull();
  });

  it("takes the id and the open state a caller gives it", () => {
    m.rows = [live("a")];
    render(ui({ id: "running-elsewhere", open: true }));
    expect(document.getElementById("running-elsewhere")).toBe(outside());
    expect(outside()!.open).toBe(true);
  });

  it("for a caller without terminals it is one list of all that run now", () => {
    m.rows = [live("a", { place: undefined }), live("b", { place: "inside" }), live("c", { state: "cold", place: undefined })];
    render(ui({ everywhere: true }));
    expect(outside()!.querySelector("summary")!.textContent).toBe("Running now (2)");
    expect(helpers()).toBeNull();
    expect(outside()!.textContent).not.toContain("outside kb");
  });
});

describe("opening", () => {
  it.each(["outside", "inside"] as const)("a question opens the list of its session (%s), and the answer does not close it", (place) => {
    m.rows = [live("a", { place, blocked: true })];
    const { rerender } = render(ui());
    const list = () => (place === "outside" ? outside() : helpers())!;
    expect(list().open).toBe(true);
    m.rows = [live("a", { place })];
    rerender(ui());
    expect(list().open).toBe(true);
  });

  it("a snoozed question opens nothing", () => {
    m.rows = [live("a", { blocked: true })];
    m.snoozed = new Map([["a", {}]]);
    render(ui());
    expect(outside()!.open).toBe(false);
  });

  it("what the operator chose stands, also when a question comes", () => {
    m.rows = [live("a")];
    const { rerender } = render(ui());
    press(outside()!);
    expect(outside()!.open).toBe(true);
    press(outside()!);
    expect(outside()!.open).toBe(false);
    m.rows = [live("a", { blocked: true })];
    rerender(ui());
    expect(outside()!.open).toBe(false);
  });
});

describe("a row", () => {
  it.each(["claude", "omp"])("is one link to the session's page (%s), and offers nothing kb cannot do", (harness) => {
    m.rows = [live("s/1", { harness, project: "alpha", state: "waiting", last_line: "All done." })];
    render(ui({ open: true }));
    const item = screen.getByTestId("elsewhere-item");
    expect(within(item).getAllByRole("link")).toHaveLength(1);
    expect(within(item).queryByRole("button")).toBeNull();
    const row = screen.getByTestId("elsewhere-row");
    expect(row.getAttribute("href")).toBe("/sessions/s%2F1");
    for (const said of ["Name s/1", "idle", "5m", "All done.", "alpha", harness]) expect(row.textContent).toContain(said);
    expect(item.textContent).not.toMatch(/\b(End|Pause|Rename|Pin|Answer|Send)\b/);
    // `since_secs` is old by the time it is drawn: the time comes from `since_unix`.
    expect(row.textContent).not.toMatch(/21h|77/);
  });

  it("says what is asked, since when it is asked", () => {
    m.rows = [
      live("s", {
        blocked: true,
        blocked_since_unix: NOW / 1000 - 120,
        request: { kind: "question", question: "Which one?" },
      }),
    ];
    render(ui());
    const row = screen.getByTestId("elsewhere-row");
    expect(row.textContent).toContain("needs you");
    expect(row.textContent).toContain("2m");
    expect(row.textContent).toContain("Which one?");
  });
});
