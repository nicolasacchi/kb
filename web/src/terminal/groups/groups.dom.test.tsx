// @vitest-environment jsdom
//
// The named groups on a page of terminals: the rows, their headings and menus, against a fake daemon that keeps the
// places as the real one does.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import type { TermRow } from "../../api/terms";

const confirmMock = vi.hoisted(() => vi.fn<(o: { title: string; body: unknown }) => Promise<boolean>>(async () => true));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirmMock, useConfirmOptional: () => confirmMock }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../peek", () => ({ usePeekTrigger: () => ({}) }));
const putOnPhone = vi.hoisted(() => vi.fn<(scope: unknown) => void>());
vi.mock("../hub/windowApp", async (real) => ({ ...(await real<typeof import("../hub/windowApp")>()), putOnPhone }));
vi.mock("../ticketStash", () => ({ premintTicket: vi.fn() }));

import { __resetToasts, peekToasts } from "../../lib/toast";
import { HubGroupSection } from "../hub/HubGroupSection";
import { groupHub } from "../hub/hubGroups";
import type { WholeTermRow } from "../hub/termHub";
import { mkTerm } from "../hub/switchTestKit";
import { useSwitchRows } from "../hub/useSwitchRows";
import { NOTE_MS } from "./GroupNote";
import { releasePlaces, resetPlacesForTest } from "./heldPlaces";
import { useGroups } from "./useGroups";

type Call = { method: string; path: string; body: Record<string, unknown> };
let calls: Call[];
let rows: TermRow[];
let groups: NamedGroup[] | null;
/** Set: the next change is refused with it. */
let refuse: { status: number; body: Record<string, unknown> } | null;
const onNew = vi.fn();

const NOW = 1_800_000_000_000;
const mkGroup = (id: string, name: string, o: Partial<NamedGroup> = {}): NamedGroup => ({
  id,
  name,
  created_unix: NOW / 1000 - 3600,
  used_unix: NOW / 1000 - 3600,
  kept: false,
  heading: true,
  ...o,
});
const inGroup = (g: NamedGroup, o: Partial<WholeTermRow> = {}): Partial<WholeTermRow> => ({ group: g.id, group_name: g.name, group_by: "you", ...o });
const CLEAR = { group: undefined, group_name: undefined, group_by: undefined, group_harness: undefined, group_at_unix: undefined, group_alone: undefined };

function place(term: string, id: string | null): void {
  const g = groups?.find((x) => x.id === id);
  rows = rows.map((r) => (r.id === term ? { ...r, ...CLEAR, ...(g === undefined ? {} : inGroup(g)) } : r));
}

function answer(method: string, path: string, body: Record<string, unknown>): Response {
  const json = (status: number, b: unknown): Response => new Response(JSON.stringify(b), { status, headers: { "Content-Type": "application/json" } });
  if (method === "GET" && path === "/api/terms") return json(200, { terms: rows });
  if (method === "GET" && path === "/api/groups") return groups === null ? json(404, {}) : json(200, { rev: 1, groups });
  if (!path.startsWith("/api/groups")) return json(200, {});
  if (refuse !== null) {
    const r = refuse;
    refuse = null;
    return json(r.status, r.body);
  }
  if (path === "/api/groups/place") {
    place(String(body.term), body.group as string | null);
    return json(200, { rev: 2, group: groups?.find((g) => g.id === body.group) });
  }
  if (path === "/api/groups") {
    const g = mkGroup("new", String(body.name));
    groups = [...(groups ?? []), g];
    place(String((body.place as { term: string }).term), g.id);
    return json(201, { rev: 2, group: g });
  }
  const id = path.split("/").pop();
  const g = groups?.find((x) => x.id === id) as NamedGroup;
  if (typeof body.name === "string") {
    g.name = body.name;
    rows = rows.map((r) => (r.group === id ? { ...r, group_name: g.name } : r));
  }
  if (body.keep === true) {
    g.kept = true;
    rows = rows.map((r) => (r.group === id ? { ...r, group_alone: undefined } : r));
  }
  const ended = rows.filter((r) => r.group === id && r.pane_dead).map((r) => r.id);
  if (body.open === false) g.closed_unix = 1;
  return json(200, { rev: 2, group: g, ended });
}

function List({ now, phone }: { now: number; phone: boolean }) {
  useGroups();
  const all = useSwitchRows();
  return (
    <>
      {groupHub(all).map((g) => (
        <HubGroupSection key={g.key} group={g} now={now} phone={phone} onBusy={() => {}} onNew={onNew} />
      ))}
    </>
  );
}

async function mount({ now = NOW, phone = false } = {}): Promise<void> {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <List now={now} phone={phone} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await screen.findAllByTestId("hub-item");
  if (groups !== null) await waitFor(() => expect(calls.some((c) => c.path === "/api/groups")).toBe(true));
  // Its answer is in: the menus have what they are drawn from.
  await act(async () => void (await new Promise((r) => setTimeout(r, 5))));
}

const headings = (): string[] => screen.getAllByTestId("hub-group").map((g) => g.getAttribute("aria-label") ?? "");
const itemOf = (id: string): HTMLElement => screen.getAllByTestId("hub-item").find((x) => x.dataset.term === id) as HTMLElement;
const headOf = (id: string): string => itemOf(id).closest('[data-testid="hub-group"]')?.getAttribute("aria-label") ?? "";
const menuOf = (id: string): HTMLElement => within(itemOf(id)).getByTestId("hub-actions-menu");
const changes = (): Call[] => calls.filter((c) => c.method !== "GET");
const lastToast = () => peekToasts().slice(-1)[0];

async function openMove(id: string): Promise<void> {
  fireEvent.click(menuOf(id));
  fireEvent.click(await screen.findByTestId("hub-act-move"));
}

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  localStorage.clear();
  __resetToasts();
  resetPlacesForTest();
  calls = [];
  refuse = null;
  groups = [mkGroup("g1", "Corpora")];
  rows = [mkTerm("a", { cwd: "/w/alpha", started_unix: 10 }), mkTerm("b", { cwd: "/w/beta", started_unix: 20, ...inGroup(groups[0]) })];
  confirmMock.mockClear();
  onNew.mockClear();
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const path = new URL(String(input), "http://x").pathname;
      const method = init?.method ?? "GET";
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      calls.push({ method, path, body });
      return answer(method, path, body);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("on a phone", () => {
  it("a group can be put there from its menu, and no heading gets a menu for it", async () => {
    await mount({ phone: true });
    fireEvent.click(screen.getAllByTestId("group-menu")[0]);
    expect(screen.getByRole("menuitem", { name: "Put on the phone" })).toBeTruthy();
    expect(screen.queryByTestId("order-menu")).toBeNull();
    cleanup();
    await mount();
    fireEvent.click(screen.getAllByTestId("group-menu")[0]);
    expect(screen.queryByRole("menuitem", { name: "Put on the phone" })).toBeNull();
  });
});

describe("Move to group", () => {
  it("one press moves the row at once, and Undo puts it back where it was", async () => {
    await mount();
    expect(headings()).toEqual(["Group Corpora", "alpha"]);
    await openMove("a");
    const dialog = screen.getByRole("dialog", { name: "Move to group" });
    expect(within(dialog).getByTestId("group-move-now").textContent).toBe("Now: by project (alpha)");
    expect(within(dialog).getByTestId("group-choice-project").getAttribute("aria-current")).toBe("true");
    fireEvent.click(within(dialog).getByRole("button", { name: "Corpora" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(headOf("a")).toBe("Group Corpora"));
    await waitFor(() => expect(lastToast()?.msg).toBe("Moved to Corpora."));
    act(() => lastToast()?.action?.onClick());
    await waitFor(() => expect(headOf("a")).toBe("alpha"));
    expect(changes().map((c) => c.body)).toEqual([
      { term: "a", group: "g1" },
      { term: "a", group: null },
    ]);
  });

  it("Undo of a move to the project puts it back into its group", async () => {
    await mount();
    await openMove("b");
    fireEvent.click(screen.getByTestId("group-choice-project"));
    await waitFor(() => expect(headings()).toEqual(expect.arrayContaining(["beta"])));
    await waitFor(() => expect(lastToast()?.action).toBeTruthy());
    act(() => lastToast()?.action?.onClick());
    await waitFor(() => expect(headOf("b")).toBe("Group Corpora"));
  });

  it("Undo when that group is gone makes it again, and says so", async () => {
    await mount();
    await openMove("b");
    fireEvent.click(screen.getByTestId("group-choice-project"));
    await waitFor(() => expect(lastToast()?.action).toBeTruthy());
    // An agent's own group goes when the move leaves it empty.
    groups = [];
    refuse = { status: 404, body: { type: "urn:kb:errors:group-not-found", title: "Not found", detail: "There is no such group." } };
    act(() => lastToast()?.action?.onClick());
    await waitFor(() => expect(lastToast()).toMatchObject({ kind: "info", msg: "The group Corpora was gone, so it was made again." }));
    await waitFor(() => expect(headOf("b")).toBe("Group Corpora"));
    expect(changes().slice(-1)[0]).toMatchObject({ path: "/api/groups", body: { name: "Corpora", place: { term: "b" } } });
  });

  it("a refused move is put back, and says why", async () => {
    await mount();
    refuse = { status: 503, body: { type: "urn:kb:errors:group-runner-unavailable", title: "Not now", detail: "The terminal runner does not answer." } };
    await openMove("a");
    fireEvent.click(screen.getByRole("button", { name: "Corpora" }));
    await waitFor(() => expect(lastToast()).toMatchObject({ kind: "err", msg: "Not moved: The terminal runner does not answer." }));
    expect(headOf("a")).toBe("alpha");
  });

  it("New group: a refused name stays in its field with the reason; a good one is made with the terminal in it", async () => {
    await mount();
    await openMove("a");
    fireEvent.click(screen.getByTestId("group-new"));
    const field = screen.getByRole("textbox", { name: "Name of the new group" });
    refuse = { status: 409, body: { type: "urn:kb:errors:groups-full", title: "Full", detail: "There are 20 open groups. Close one first." } };
    fireEvent.change(field, { target: { value: "Fonts" } });
    fireEvent.click(screen.getByRole("button", { name: "Make and move" }));
    expect((await screen.findByTestId("group-move-error")).textContent).toBe("There are 20 open groups. Close one first.");
    fireEvent.click(screen.getByRole("button", { name: "Make and move" }));
    await waitFor(() => expect(headOf("a")).toBe("Group Fonts"));
    expect(changes().slice(-1)[0]).toMatchObject({ path: "/api/groups", body: { name: "Fonts", place: { term: "a" } } });
  });

  it("a group with no terminal in it has no heading: it is closed here, and a refusal says why", async () => {
    groups = [mkGroup("g1", "Corpora"), mkGroup("g2", "Old work")];
    await mount();
    await openMove("a");
    // Only the empty one: the other is closed from its heading.
    const close = screen.getByTestId("group-choice-close");
    expect(close.getAttribute("aria-label")).toBe("Close group Old work");
    refuse = { status: 409, body: { type: "urn:kb:errors:group-busy", title: "Conflict", detail: "busy", busy: 1 } };
    fireEvent.click(close);
    expect((await screen.findByTestId("group-move-error")).textContent).toBe("Old work is not closed: 1 terminal still runs or waits here. End or move it first.");
    fireEvent.click(screen.getByTestId("group-choice-close"));
    await waitFor(() => expect(screen.getAllByTestId("group-choice").map((c) => c.dataset.group)).toEqual(["g1"]));
    expect(changes().slice(-1)[0]).toMatchObject({ method: "PATCH", path: "/api/groups/g2", body: { open: false } });
    expect(screen.getByRole("dialog", { name: "Move to group" })).toBeTruthy();
  });

  it("closed without a choice, the keyboard is on the row's menu button again", async () => {
    await mount();
    await openMove("a");
    fireEvent.click(screen.getByTestId("group-move-close"));
    await waitFor(() => expect(document.activeElement).toBe(menuOf("a")));
    expect(changes()).toEqual([]);
  });

  it("a daemon without groups: nothing speaks of them", async () => {
    groups = null;
    rows = rows.map((r) => ({ ...r, ...CLEAR }));
    await mount();
    expect(headings().sort()).toEqual(["alpha", "beta"]);
    fireEvent.click(menuOf("a"));
    await screen.findByTestId("hub-act-rename");
    expect(screen.queryByTestId("hub-act-move")).toBeNull();
    expect(screen.queryByTestId("group-menu")).toBeNull();
  });
});

describe("what an agent did", () => {
  const byOmp = { group_by: "command" as const, group_harness: "omp", group_at_unix: NOW / 1000 - 60 };

  it("one it put in a group says so for a day; Undo sends it to its project", async () => {
    rows = [mkTerm("a", { cwd: "/w/alpha", ...inGroup(groups![0], byOmp) })];
    await mount();
    expect(screen.getByTestId("group-note").textContent).toContain("put this in Corpora");
    expect(screen.queryByTestId("group-note-keep")).toBeNull();
    fireEvent.click(screen.getByTestId("group-note-undo"));
    await waitFor(() => expect(headOf("a")).toBe("alpha"));
    expect(changes().map((c) => c.body)).toEqual([{ term: "a", group: null }]);
  });

  it("after a day the line is gone", async () => {
    rows = [mkTerm("a", { ...inGroup(groups![0], byOmp) })];
    await mount({ now: NOW - 60_000 + NOTE_MS });
    expect(screen.queryByTestId("group-note")).toBeNull();
  });

  it("one alone in a group it made stands under its project; Keep gives the group its heading", async () => {
    groups = [mkGroup("g1", "Fonts", { made_by: { by: "command", harness: "omp" }, heading: false })];
    rows = [mkTerm("a", { cwd: "/w/alpha", ...inGroup(groups[0], { ...byOmp, group_alone: true }) })];
    // Also after a day: it is all there is of that group.
    await mount({ now: NOW + NOTE_MS });
    expect(headings()).toEqual(["alpha"]);
    expect(screen.getByTestId("group-note").textContent).toMatch(/made the group \u201cFonts\u201d/);
    fireEvent.click(screen.getByRole("button", { name: "Keep the group Fonts" }));
    await waitFor(() => expect(headings()).toEqual(["Group Fonts"]));
    expect(changes()[0]).toMatchObject({ method: "PATCH", path: "/api/groups/g1", body: { keep: true } });
  });

  it("a row it moves while the list is looked at stays where it is, with the line", async () => {
    rows = [mkTerm("a", { cwd: "/w/alpha" })];
    await mount();
    cleanup();
    rows = [mkTerm("a", { cwd: "/w/alpha", ...inGroup(groups![0], byOmp) })];
    await mount();
    expect(headOf("a")).toBe("alpha");
    expect(screen.getByTestId("group-note").textContent).toContain("put this in Corpora");
    act(() => releasePlaces());
    expect(headOf("a")).toBe("Group Corpora");
  });
});

describe("the menu of a group's heading", () => {
  const openMenu = (): void => void fireEvent.click(screen.getByRole("button", { name: "Actions for the group Corpora" }));

  it("starts a session in it, and says who made it", async () => {
    groups = [mkGroup("g1", "Corpora", { made_by: { by: "command", harness: "omp" }, kept: true })];
    await mount();
    openMenu();
    expect(screen.getByRole("menu").textContent).toMatch(/^Made by .+, 1h ago/);
    expect(screen.queryByTestId("group-menu-keep")).toBeNull();
    fireEvent.click(screen.getByTestId("group-menu-new"));
    expect(onNew).toHaveBeenCalledWith("g1");
  });

  it("one an agent made is kept before it is put on the phone, and is not put there when that is refused", async () => {
    groups = [mkGroup("g1", "Corpora", { made_by: { by: "command", harness: "omp" } })];
    await mount({ phone: true });
    const press = (): void => {
      openMenu();
      fireEvent.click(screen.getByTestId("put-on-phone"));
    };
    putOnPhone.mockClear();
    refuse = { status: 503, body: { type: "urn:kb:errors:group-runner-unavailable", title: "Not now", detail: "The terminal runner does not answer." } };
    press();
    await waitFor(() => expect(lastToast()).toMatchObject({ kind: "err", msg: "Corpora is not put on the phone: The terminal runner does not answer." }));
    expect(putOnPhone).not.toHaveBeenCalled();

    let keptThen: boolean | undefined;
    putOnPhone.mockImplementationOnce(() => void (keptThen = groups?.[0].kept));
    press();
    await waitFor(() => expect(putOnPhone).toHaveBeenCalledWith({ group: "g1" }));
    expect(keptThen).toBe(true);
    expect(changes().slice(-1)[0]).toMatchObject({ method: "PATCH", path: "/api/groups/g1", body: { keep: true } });
  });

  it("the operator's own goes on the phone as it is", async () => {
    await mount({ phone: true });
    putOnPhone.mockClear();
    openMenu();
    fireEvent.click(screen.getByTestId("put-on-phone"));
    expect(putOnPhone).toHaveBeenCalledWith({ group: "g1" });
    expect(changes()).toEqual([]);
  });

  it("renames it in place", async () => {
    await mount();
    openMenu();
    fireEvent.click(screen.getByTestId("group-menu-rename"));
    const field = screen.getByRole("textbox", { name: "New name of the group Corpora" });
    fireEvent.change(field, { target: { value: "Library" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(headings()).toContain("Group Library"));
  });

  it("is not closed while something runs in it, and says how much", async () => {
    await mount();
    openMenu();
    fireEvent.click(screen.getByTestId("group-menu-close"));
    await waitFor(() => expect(lastToast()?.msg).toBe("Corpora is not closed: 1 terminal still runs or waits here. End or move it first."));
    expect(changes()).toEqual([]);
  });

  it("with only ended ones in it asks first, then closes it and removes those", async () => {
    rows = [rows[0], mkTerm("b", { cwd: "/w/beta", pane_dead: true, ...inGroup(groups![0]) })];
    await mount();
    confirmMock.mockResolvedValueOnce(false);
    openMenu();
    fireEvent.click(screen.getByTestId("group-menu-close"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Close Corpora?", body: "1 ended terminal is removed from this list. Saved conversations stay in Worklog." });
    expect(changes()).toEqual([]);
    openMenu();
    fireEvent.click(screen.getByTestId("group-menu-close"));
    await waitFor(() => expect(lastToast()?.msg).toBe("Corpora is closed."));
    expect(changes().map((c) => [c.method, c.path])).toEqual([
      ["PATCH", "/api/groups/g1"],
      ["POST", "/api/terms/b/kill"],
    ]);
  });
});
