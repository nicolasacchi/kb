// @vitest-environment jsdom
//
// The saved launches in the launch dialog and beside the hub's New session
// button, against an in-memory stand-in for `/api/term-launches` that follows
// the daemon's rules (rev as the ETag, 412 on a stale write).
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const confirmMock = vi.hoisted(() => vi.fn<(o: { title: string; body: unknown }) => Promise<boolean>>(async () => true));
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));

import { loadLastTermHarness, loadRecentTermCwds } from "../../api/prefs";
import { setFullscreenHarnesses, setTermsLimit } from "../../api/terms";
import { __resetToasts, peekToasts } from "../../lib/toast";
import { dropFocusIntent } from "../focusIntent";
import { resetFirstPromptStash, takeFirstPrompt } from "../hub/firstPromptStash";
import { LaunchDialog } from "../hub/LaunchDialog";
import { SETTLE_MS } from "../pressGuards";
import { GROUPS_KEY } from "../groups/groupsApi";
import { seedStarts } from "../starts/startsTestKit";
import { SavedLaunchMenu } from "./SavedLaunchMenu";
import { TERM_LAUNCHES_KEY, type TermLaunch } from "./launchesApi";
import { TimerNews } from "./TimerNews";

interface Call {
  method: string;
  url: string;
  body: Record<string, unknown> | null;
  ifMatch: string | null;
}
let calls: Call[];
let store: { rev: number; items: TermLaunch[] };
let broken: { status: number; body: unknown } | null;
let launchReply: { status: number; body: unknown };
/** Set: the launch route answers only when it is done. */
let launchGate: Promise<void> | null;
/** What the terminals list says beside its rows (the cap, the renderers). */
let listFacts: Record<string, unknown>;

const DEMO: TermLaunch = { id: "l_000000000001", name: "Demo", harness: "codex", cwd: "/srv/demo" };
const TESTS: TermLaunch = {
  id: "l_000000000002",
  name: "Run the tests",
  harness: "claude",
  cwd: "/srv/checks",
  renderer: "fullscreen",
  prompt: "run the tests",
};

function answer(method: string, url: string, body: Record<string, unknown> | null, ifMatch: string | null): [number, unknown] {
  if (url === "/api/terms" && method === "POST") return [launchReply.status, launchReply.body];
  if (!url.startsWith("/api/term-launches")) return [200, { terms: [], sessions: [], ...listFacts }];
  if (broken !== null) return [broken.status, broken.body];
  if (method === "GET") return [200, store];
  const clean = (l: Record<string, unknown>): TermLaunch => {
    const { renderer, prompt, timer, timer_off, last, seen, ...rest } = l;
    return {
      ...rest,
      ...(timer && !timer_off ? { timer } : {}),
      ...(last && !timer_off ? { last: { ...last, ...(seen ? { seen } : {}) } } : {}),
      ...(renderer === "fullscreen" ? { renderer } : {}),
      ...(prompt ? { prompt } : {}),
    } as TermLaunch;
  };
  if (method === "POST") {
    store = { rev: store.rev + 1, items: [...store.items, clean({ ...body, id: "l_00000000000a" })] };
    return [201, store];
  }
  if (ifMatch !== `"${store.rev}"`) {
    return [412, { type: "urn:kb:errors:launches-stale", title: "Precondition Failed", detail: "changed", rev: store.rev }];
  }
  const id = url.split("/").pop();
  if (!store.items.some((l) => l.id === id)) return [404, { title: "Not Found", detail: "no such saved launch" }];
  store = {
    rev: store.rev + 1,
    items:
      method === "DELETE"
        ? store.items.filter((l) => l.id !== id)
        : store.items.map((l) => (l.id === id ? clean({ ...l, ...body }) : l)),
  };
  return [200, store];
}

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  calls = [];
  store = { rev: 4, items: [DEMO, TESTS] };
  broken = null;
  launchReply = { status: 200, body: { id: "t9" } };
  launchGate = null;
  listFacts = {};
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  resetFirstPromptStash();
  setFullscreenHarnesses([]);
  setTermsLimit(null);
  __resetToasts();
  localStorage.clear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : null;
      const ifMatch = (init?.headers as Record<string, string> | undefined)?.["If-Match"] ?? null;
      calls.push({ method, url, body, ifMatch });
      if (launchGate !== null && url === "/api/terms" && method === "POST") await launchGate;
      const [status, reply] = answer(method, url, body, ifMatch);
      return new Response(JSON.stringify(reply), { status, headers: { "Content-Type": "application/json" } });
    }),
  );
});
afterEach(() => {
  cleanup();
  dropFocusIntent();
  setTermsLimit(null);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function wrap(ui: React.ReactElement) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  seedStarts(qc);
  render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
  return qc;
}
async function dialog() {
  const onClose = vi.fn();
  const onLaunched = vi.fn();
  const qc = wrap(<LaunchDialog open admitted onClose={onClose} onLaunched={onLaunched} />);
  if (store.items.length > 0 && broken === null) await screen.findByTestId("launch-saved");
  return { qc, onClose, onLaunched };
}
const launches = () => calls.filter((c) => c.method === "POST" && c.url === "/api/terms");
const writes = () => calls.filter((c) => c.method !== "GET" && c.url.startsWith("/api/term-launches"));
const rows = () => screen.queryAllByTestId("launch-saved-row");
const names = () => rows().map((r) => r.querySelector(".kb-launch__row-title")?.textContent);
const actions = (at: number, what: "rename" | "edit" | "delete") => {
  fireEvent.click(screen.getAllByTestId("launch-saved-more")[at]);
  fireEvent.click(screen.getByTestId(`launch-saved-${what}`));
};
const set = (id: string, value: string) => fireEvent.change(screen.getByTestId(id), { target: { value } });
const click = (id: string) => fireEvent.click(screen.getByTestId(id));
/** A click of a pointer; without `detail` a click is that of a key. */
const tap = (el: HTMLElement) => fireEvent.click(el, { detail: 1 });
/** Enter as a browser presses it: a keydown that nobody prevents clicks the button that has the focus. */
const enter = (repeat = false) => {
  const el = document.activeElement as HTMLElement;
  if (fireEvent.keyDown(el, { key: "Enter", repeat }) && el instanceof HTMLButtonElement) fireEvent.click(el);
};
/** The page's clock, which only moves by hand. */
const clock = () => {
  // A whole number: with a fraction, 700 ms later can come out as 699.9999.
  let now = Math.ceil(performance.now());
  vi.spyOn(performance, "now").mockImplementation(() => now);
  return (ms: number) => {
    now += ms;
  };
};

describe("launching a saved one", () => {
  it("one click sends exactly what the form sends for the same choices, and hands on the first prompt", async () => {
    listFacts = { launch_renderers: ["classic", "fullscreen"] };
    const { onLaunched, onClose } = await dialog();
    expect(rows()[1].textContent).toContain("Claude Code · full screen · first prompt");
    fireEvent.click(rows()[1]);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "claude"));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(takeFirstPrompt("t9")).toBe("run the tests");
    expect(loadLastTermHarness()).toBe("claude");
    expect(loadRecentTermCwds()).toContain("/srv/checks");
    const bySaved = launches().map((c) => c.body);
    expect(JSON.stringify(calls)).not.toContain("run the tests");

    cleanup();
    calls = [];
    await dialog();
    click("launch-harness-claude");
    set("launch-cwd", "/srv/checks");
    await waitFor(() => expect(screen.queryByTestId("launch-fullscreen")).not.toBeNull());
    click("launch-fullscreen");
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches().map((c) => c.body)).toEqual(bySaved);
  });

  it("a full-screen omp is saved and started with its choice", async () => {
    listFacts = { launch_renderers: ["classic", "fullscreen"], fullscreen_harnesses: ["claude", "omp"] };
    store = { rev: 4, items: [{ id: "l_000000000003", name: "Quiet", harness: "omp", cwd: "/srv/demo", renderer: "fullscreen" }] };
    await dialog();
    expect(rows()[0].textContent).toContain("omp · full screen");
    fireEvent.click(rows()[0]);
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "omp", cwd: "/srv/demo", renderer: "fullscreen" });
  });

  it("a saved model shows in the row and goes with the launch", async () => {
    store = { rev: 4, items: [{ ...DEMO, model: "gpt-6-luna" }] };
    await dialog();
    expect(rows()[0].textContent).toContain("Codex · gpt-6-luna");
    fireEvent.click(rows()[0]);
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "codex", cwd: "/srv/demo", model: "gpt-6-luna" });
  });

  it("a refusal is the dialog's own message; the saved launch stays and nothing is stashed", async () => {
    launchReply = { status: 400, body: { title: "Bad Request", detail: "no such directory" } };
    const { onLaunched } = await dialog();
    fireEvent.click(rows()[1]);
    await waitFor(() => expect(screen.getByTestId("launch-error").textContent).toBe("Bad Request: no such directory"));
    expect(names()).toEqual(["Demo", "Run the tests"]);
    expect(onLaunched).not.toHaveBeenCalled();
    expect(takeFirstPrompt("t9")).toBeUndefined();
    // It can be tried again.
    launchReply = { status: 200, body: { id: "t9" } };
    fireEvent.click(rows()[1]);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
  });

  it("what the form would refuse is refused here too, before anything is sent", async () => {
    store.items = [{ ...DEMO, cwd: "relative" }, { ...TESTS, prompt: "one\ntwo" }];
    await dialog();
    fireEvent.click(rows()[0]);
    expect(screen.getByTestId("launch-error").textContent).toContain("must be absolute");
    fireEvent.click(rows()[1]);
    expect(screen.getByTestId("launch-error").textContent).toContain("One line only");
    expect(launches()).toEqual([]);
  });

  it("a second click while one is under way sends nothing; at the cap none starts and the note says why", async () => {
    await dialog();
    fireEvent.click(rows()[0]);
    fireEvent.click(rows()[1]);
    expect(launches()).toHaveLength(1);
    cleanup();
    calls = [];
    listFacts = { max_terms: 2, live_count: 2 };
    await dialog();
    await waitFor(() => expect(rows()[0].getAttribute("aria-disabled")).toBe("true"));
    fireEvent.click(rows()[0]);
    expect(screen.getByTestId("launch-cap-note").textContent).toContain("Launching is paused");
    expect(launches()).toEqual([]);
  });

  it("the arrow keys walk the rows, and only one of them is a tab stop", async () => {
    await dialog();
    expect(rows().map((r) => r.tabIndex)).toEqual([0, -1]);
    act(() => rows()[0].focus());
    fireEvent.keyDown(rows()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(rows()[1]);
    expect(rows().map((r) => r.tabIndex)).toEqual([-1, 0]);
    fireEvent.keyDown(rows()[1], { key: "ArrowDown" });
    expect(document.activeElement).toBe(rows()[0]);
    fireEvent.keyDown(rows()[0], { key: "End" });
    expect(document.activeElement).toBe(rows()[1]);
  });
});

describe("a press that was not meant for the row", () => {
  it("a tap counts only once the rows have stood still; a new row starts the wait again, a new name does not", async () => {
    const later = clock();
    const { qc } = await dialog();
    tap(rows()[0]);
    expect(launches()).toEqual([]);
    later(SETTLE_MS);

    // Another device puts one on top: what was under the finger is another row now.
    store = { rev: 5, items: [{ ...DEMO, id: "l_00000000000b", name: "New on top" }, DEMO, TESTS] };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    await waitFor(() => expect(rows()).toHaveLength(3));
    tap(rows()[0]);
    expect(launches()).toEqual([]);
    later(SETTLE_MS);

    store = { rev: 6, items: store.items.map((l) => (l.id === DEMO.id ? { ...l, name: "Renamed" } : l)) };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    await waitFor(() => expect(names()[1]).toBe("Renamed"));
    tap(rows()[1]);
    expect(launches().map((c) => c.body)).toEqual([{ harness: "codex", cwd: "/srv/demo" }]);
  });

  it("Enter held down over Rename neither ends the renaming nor launches the row that gets the focus back", async () => {
    await dialog();
    fireEvent.click(screen.getAllByTestId("launch-saved-more")[0]);
    act(() => screen.getByTestId("launch-saved-rename").focus());
    enter();
    const input = screen.getByTestId("launch-saved-name");
    expect(document.activeElement).toBe(input);
    enter(true);
    expect(document.activeElement).toBe(input);
    expect(fireEvent.keyDown(input, { key: " ", repeat: true })).toBe(true);

    set("launch-saved-name", "Other");
    enter();
    await waitFor(() => expect(document.activeElement).toBe(rows()[0]));
    enter(true);
    enter(true);
    expect(launches()).toEqual([]);
    enter();
    expect(launches()).toHaveLength(1);
  });
});

describe("saving", () => {
  it("offers no list while there is none; Save this launch adds the form with its first prompt", async () => {
    store = { rev: 0, items: [] };
    await dialog();
    expect(screen.queryByTestId("launch-saved")).toBeNull();
    click("launch-harness-omp");
    set("launch-cwd", "/srv/new");
    click("launch-review");
    set("launch-first-prompt", "say hi");
    click("launch-save");
    const name = screen.getByTestId("launch-save-name") as HTMLInputElement;
    expect(document.activeElement).toBe(name);
    expect(name.value).toBe("new, omp");
    set("launch-save-name", "  ");
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    expect(screen.getByTestId("launch-save-error").textContent).toBe("Enter a name.");
    set("launch-save-name", " My start ");
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    expect((await screen.findByTestId("launch-save-done")).textContent).toContain("My start");
    expect(writes().map((c) => [c.method, c.body])).toEqual([
      ["POST", { name: "My start", harness: "omp", cwd: "/srv/new", renderer: "classic", prompt: "say hi" }],
    ]);
    expect(launches()).toEqual([]);
    click("launch-back");
    expect(names()).toEqual(["My start"]);
  });

  it("is not offered for a prompt that cannot be pasted", async () => {
    await dialog();
    set("launch-cwd", "/srv/new");
    click("launch-review");
    set("launch-first-prompt", "a\nb");
    expect((screen.getByTestId("launch-save") as HTMLButtonElement).disabled).toBe(true);
  });

  it("a full list says so and keeps the form", async () => {
    await dialog();
    set("launch-cwd", "/srv/new");
    click("launch-review");
    click("launch-save");
    broken = { status: 409, body: { type: "urn:kb:errors:launches-full", title: "Conflict", detail: "there are already 50 saved launches; delete one first" } };
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    expect((await screen.findByTestId("launch-save-error")).textContent).toBe("there are already 50 saved launches; delete one first");
  });
});

describe("changing one", () => {
  it("Rename changes the name only; Escape changes nothing and does not close the dialog", async () => {
    const { onClose } = await dialog();
    actions(0, "rename");
    const input = screen.getByTestId("launch-saved-name") as HTMLInputElement;
    expect([input.value, document.activeElement === input]).toEqual(["Demo", true]);
    expect(fireEvent.keyDown(input, { key: "Escape" })).toBe(false);
    expect(onClose).not.toHaveBeenCalled();
    expect(names()).toEqual(["Demo", "Run the tests"]);
    actions(0, "rename");
    set("launch-saved-name", "Other");
    fireEvent.keyDown(screen.getByTestId("launch-saved-name"), { key: "Enter" });
    await waitFor(() => expect(names()).toEqual(["Other", "Run the tests"]));
    expect(writes()).toEqual([{ method: "PATCH", url: `/api/term-launches/${DEMO.id}`, body: { name: "Other" }, ifMatch: '"4"' }]);
    expect(store.items[0]).toEqual({ ...DEMO, name: "Other" });
  });

  it("Edit loads it into the form, with its prompt; Save changes keeps its id and its renderer", async () => {
    await dialog();
    actions(1, "edit");
    const note = screen.getByTestId("launch-editing");
    expect(note.textContent).toContain("Run the tests");
    expect(document.activeElement).toBe(note);
    expect((screen.getByTestId("launch-cwd") as HTMLInputElement).value).toBe("/srv/checks");
    expect(screen.getByTestId("launch-harness-claude").getAttribute("aria-checked")).toBe("true");
    set("launch-cwd", "/srv/elsewhere");
    click("launch-review");
    expect((screen.getByTestId("launch-first-prompt") as HTMLTextAreaElement).value).toBe("run the tests");
    click("launch-save");
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    await screen.findByTestId("launch-save-done");
    // This runner reports no full-screen renderer: the choice is still kept.
    expect(store.items).toEqual([DEMO, { ...TESTS, cwd: "/srv/elsewhere" }]);
    expect(writes().map((c) => c.method)).toEqual(["PATCH"]);
  });

  it("Stop editing empties the form, the prompt included", async () => {
    await dialog();
    actions(1, "edit");
    click("launch-editing-stop");
    expect(screen.queryByTestId("launch-editing")).toBeNull();
    set("launch-cwd", "/srv/new");
    click("launch-review");
    expect((screen.getByTestId("launch-first-prompt") as HTMLTextAreaElement).value).toBe("");
    expect(screen.getByTestId("launch-save").textContent).toBe("Save this launch");
  });

  it("Delete asks first, then removes it", async () => {
    await dialog();
    confirmMock.mockResolvedValueOnce(false);
    actions(0, "delete");
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(writes()).toEqual([]);
    fireEvent.click(screen.getByTestId("launch-saved-delete"));
    await waitFor(() => expect(names()).toEqual(["Run the tests"]));
    expect(writes().map((c) => [c.method, c.ifMatch])).toEqual([["DELETE", '"4"']]);
  });
});

describe("starting by itself", () => {
  const weekdays = { at: "07:30", days: [1, 2, 3, 4, 5], zone: "Europe/Rome" };
  const TIMED: TermLaunch = { ...TESTS, timer: weekdays, next_unix: 4_000_000_000 };
  const save = () => fireEvent.submit(screen.getByTestId("launch-save-form"));

  it("is offered with a first prompt to Claude or omp, and saved with the zone of this page", async () => {
    store = { rev: 0, items: [] };
    await dialog();
    click("launch-harness-claude");
    set("launch-cwd", "/srv/new");
    click("launch-review");
    click("launch-save");
    const on = () => screen.getByTestId("launch-timer-on") as HTMLInputElement;
    expect(on().disabled).toBe(true);
    expect(screen.getByTestId("launch-timer-note").textContent).toContain("needs a first prompt");
    set("launch-first-prompt", "look at the runs");
    expect(on().disabled).toBe(false);
    fireEvent.click(on());
    set("launch-timer-at", "");
    save();
    expect(screen.getByTestId("launch-save-error").textContent).toBe("Enter a time.");
    set("launch-timer-at", "07:30");
    click("launch-timer-day-1");
    expect(screen.getByTestId("launch-timer-day-1").getAttribute("aria-pressed")).toBe("false");
    // The dialog's one save button: it saves what was typed, and does not begin the form anew.
    expect(screen.queryByTestId("launch-save")).toBeNull();
    click("launch-save-go");
    await screen.findByTestId("launch-save-done");
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    expect(writes()[0].body?.timer).toEqual({ at: "07:30", days: [2, 3, 4, 5], zone });
  });

  it("an edit keeps the zone it was set in; without the tick the timer is taken off", async () => {
    store = { rev: 4, items: [TIMED] };
    await dialog();
    actions(0, "edit");
    click("launch-review");
    click("launch-save");
    set("launch-timer-at", "06:00");
    save();
    await screen.findByTestId("launch-save-done");
    expect(writes()[0].body?.timer).toEqual({ ...weekdays, at: "06:00" });
    expect(writes()[0].body).not.toHaveProperty("timer_off");
    click("launch-save");
    click("launch-timer-on");
    save();
    await screen.findByTestId("launch-save-done");
    expect(writes()[1].body).toMatchObject({ timer_off: true });
    expect(store.items[0].timer).toBeUndefined();
  });

  it("an edit of one without a timer says nothing about timers", async () => {
    await dialog();
    actions(1, "edit");
    click("launch-review");
    click("launch-save");
    save();
    await screen.findByTestId("launch-save-done");
    expect(Object.keys(writes()[0].body ?? {})).toEqual(["name", "harness", "cwd", "renderer", "prompt"]);
  });

  it("the row says when it starts and what came of the last time, and its timer can be turned off there", async () => {
    store = { rev: 4, items: [{ ...TIMED, last: { due_unix: 1_000, outcome: "refused", why: "The limit is reached." } }] };
    await dialog();
    expect(screen.getByTestId("launch-saved-timer").textContent).toMatch(/^Starts Mon to Fri at 07:30.* · next /);
    expect(screen.getByTestId("launch-saved-last").textContent).toContain("The limit is reached.");
    fireEvent.click(screen.getByTestId("launch-saved-more"));
    click("launch-saved-timeroff");
    await waitFor(() => expect(screen.queryByTestId("launch-saved-timer")).toBeNull());
    expect(writes().map((c) => c.body)).toEqual([{ timer_off: true }]);
  });

  it("one that went wrong is said on the page until it is read, with the way to its terminal", async () => {
    store = { rev: 4, items: [DEMO, { ...TIMED, last: { due_unix: 1_000, outcome: "unsent", term: "t7", why: "The agent asks something first." } }] };
    wrap(
      <MemoryRouter>
        <TimerNews now={Date.now()} />
      </MemoryRouter>,
    );
    const row = await screen.findByTestId("timer-news-row");
    expect(row.textContent).toContain("Run the tests started ");
    expect(row.textContent).toContain("The agent asks something first.");
    expect(within(row).getByTestId("timer-news-open").getAttribute("href")).toBe("/terminals/t7");
    fireEvent.click(within(row).getByTestId("timer-news-read"));
    await waitFor(() => expect(screen.queryByTestId("timer-news")).toBeNull());
    expect(writes().map((c) => [c.body, c.ifMatch])).toEqual([[{ seen: true }, '"4"']]);
  });

  it("one that was missed or cut off does not lead to the terminal of the time before", async () => {
    const last = (outcome: "missed" | "interrupted" | "skipped") => ({ due_unix: 1_000, outcome, term: "t7", why: "Why." });
    store = {
      rev: 4,
      items: [
        { ...TIMED, id: "l_1", last: last("missed") },
        { ...TIMED, id: "l_2", last: last("interrupted") },
        { ...TIMED, id: "l_3", last: last("skipped") },
      ],
    };
    wrap(
      <MemoryRouter>
        <TimerNews now={Date.now()} />
      </MemoryRouter>,
    );
    const rows = await screen.findAllByTestId("timer-news-row");
    expect(rows.map((r) => within(r).queryByTestId("timer-news-open") !== null)).toEqual([false, false, true]);
  });
});

describe("a change on another device", () => {
  it("behind the Delete question: the newer version is not deleted, and the page says so", async () => {
    const { qc } = await dialog();
    let reply: (ok: boolean) => void = () => {};
    confirmMock.mockImplementationOnce(() => new Promise<boolean>((r) => (reply = r)));
    actions(0, "delete");
    store = { rev: 5, items: [{ ...DEMO, name: "Theirs" }, TESTS] };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    await waitFor(() => expect(names()).toEqual(["Theirs", "Run the tests"]));
    await act(async () => reply(true));
    expect((await screen.findByTestId("launch-saved-error")).textContent).toContain("changed on another device");
    expect(writes().map((c) => [c.method, c.ifMatch])).toEqual([["DELETE", '"4"']]);
    expect(names()).toEqual(["Theirs", "Run the tests"]);
  });

  it("shows when the list is invalidated, as the term.launches event does", async () => {
    const { qc } = await dialog();
    store = { rev: 5, items: [TESTS] };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    await waitFor(() => expect(names()).toEqual(["Run the tests"]));
  });

  it("a stale rename is refused, says so and loads the list again", async () => {
    await dialog();
    store = { rev: 7, items: [{ ...DEMO, name: "Theirs" }, TESTS] };
    actions(0, "rename");
    set("launch-saved-name", "Mine");
    fireEvent.keyDown(screen.getByTestId("launch-saved-name"), { key: "Enter" });
    expect((await screen.findByTestId("launch-saved-error")).textContent).toContain("changed on another device");
    expect(names()).toEqual(["Theirs", "Run the tests"]);
    expect(store.rev).toBe(7);
  });

  it("an edit never overwrites a newer version unseen, even when the list was already loaded again", async () => {
    const { qc } = await dialog();
    actions(0, "edit");
    set("launch-cwd", "/srv/mine");
    click("launch-review");
    click("launch-save");
    store = { rev: 8, items: [{ ...DEMO, cwd: "/srv/theirs" }, TESTS] };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    expect(screen.getByTestId("launch-save-error").textContent).toContain("changed on another device");
    expect(writes()).toEqual([]);
    // The operator has been told: the next press is a decision.
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    await screen.findByTestId("launch-save-done");
    expect(store.items[0].cwd).toBe("/srv/mine");
  });

  it("an edit of one that was deleted meanwhile can be saved as a new one", async () => {
    const { qc } = await dialog();
    actions(0, "edit");
    click("launch-review");
    click("launch-save");
    store = { rev: 5, items: [TESTS] };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    expect(screen.getByTestId("launch-save-error").textContent).toContain("deleted on another device");
    fireEvent.submit(screen.getByTestId("launch-save-form"));
    await screen.findByTestId("launch-save-done");
    expect(writes().map((c) => c.method)).toEqual(["POST"]);
  });

  it("a file the daemon cannot read is said; the form still works", async () => {
    broken = { status: 500, body: { type: "urn:kb:errors:launches-corrupt", title: "Internal Server Error", detail: "the saved launches are unreadable" } };
    await dialog();
    expect((await screen.findByTestId("launch-saved-broken")).textContent).toBe("the saved launches are unreadable");
    expect(screen.getByTestId("launch-new-form")).toBeTruthy();
  });
});

describe("the menu beside New session", () => {
  const menu = async () => {
    const onLaunched = vi.fn();
    wrap(<SavedLaunchMenu onLaunched={onLaunched} />);
    fireEvent.click(await screen.findByTestId("hub-saved"));
    return { onLaunched, items: () => within(screen.getByRole("menu")).getAllByRole("menuitem") };
  };

  it("is there only when something is saved", async () => {
    store = { rev: 0, items: [] };
    wrap(<SavedLaunchMenu onLaunched={() => {}} />);
    await waitFor(() => expect(calls).toHaveLength(1));
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.queryByTestId("hub-saved")).toBeNull();
  });

  it("names each with its harness and folder, walks with the arrows and launches the chosen one", async () => {
    const { onLaunched, items } = await menu();
    expect(items().map((i) => i.textContent)).toEqual(["Demo (Codex), /srv/demo", "Run the tests (Claude Code), /srv/checks"]);
    expect(document.activeElement).toBe(items()[0]);
    fireEvent.keyDown(items()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(items()[1]);
    fireEvent.click(items()[1]);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "claude"));
    expect(launches().map((c) => c.body)).toEqual([{ harness: "claude", cwd: "/srv/checks", renderer: "fullscreen" }]);
    expect(takeFirstPrompt("t9")).toBe("run the tests");
  });

  it.each([
    ["open", {}, { group: "g_0123456789ab" }],
    ["closed", { closed_unix: 5 }, {}],
  ])("in the window of a group that is %s it starts there, or as ever", async (_what, o, sent) => {
    const G = "g_0123456789ab";
    const qc = wrap(<SavedLaunchMenu onLaunched={() => {}} joins={G} />);
    qc.setQueryData(GROUPS_KEY, { rev: 1, groups: [{ id: G, name: "Fonts", created_unix: 1, used_unix: 1, kept: true, heading: true, ...o }] });
    fireEvent.click(await screen.findByTestId("hub-saved"));
    fireEvent.click(within(screen.getByRole("menu")).getAllByRole("menuitem")[0]);
    await waitFor(() => expect(launches()).toHaveLength(1));
    const { group } = launches()[0].body as { group?: string };
    expect(group === undefined ? {} : { group }).toEqual(sent);
  });

  it("Enter held down on the button opens the menu and starts nothing", async () => {
    wrap(<SavedLaunchMenu onLaunched={() => {}} />);
    const button = await screen.findByTestId("hub-saved");
    act(() => button.focus());
    enter();
    const first = within(screen.getByRole("menu")).getAllByRole("menuitem")[0];
    expect(document.activeElement).toBe(first);
    enter(true);
    enter(true);
    expect(launches()).toEqual([]);
    expect(document.activeElement).toBe(first);
    enter();
    expect(launches()).toHaveLength(1);
  });

  it("an entry that came under the pointer while the menu was open is not chosen, and the menu stays", async () => {
    const later = clock();
    const qc = wrap(<SavedLaunchMenu onLaunched={() => {}} />);
    fireEvent.click(await screen.findByTestId("hub-saved"));
    later(SETTLE_MS);
    store = { rev: 5, items: [TESTS] };
    await act(() => qc.invalidateQueries({ queryKey: TERM_LAUNCHES_KEY }));
    const items = () => within(screen.getByRole("menu")).getAllByRole("menuitem");
    await waitFor(() => expect(items()).toHaveLength(1));
    tap(items()[0]);
    expect(launches()).toEqual([]);
    later(SETTLE_MS);
    tap(items()[0]);
    expect(launches()).toHaveLength(1);
  });

  it("a launch under way is said, and neither the menu nor the dialog offers another until it answers", async () => {
    let open: () => void = () => {};
    launchGate = new Promise<void>((r) => (open = r));
    launchReply = { status: 400, body: { title: "Bad Request", detail: "no such directory" } };
    wrap(
      <>
        <SavedLaunchMenu onLaunched={() => {}} />
        <LaunchDialog open admitted onClose={() => {}} onLaunched={() => {}} />
      </>,
    );
    await screen.findByTestId("launch-saved");
    const entries = () => within(screen.getByRole("menu")).getAllByRole("menuitem") as HTMLButtonElement[];
    click("hub-saved");
    fireEvent.click(entries()[0]);
    expect(screen.getByTestId("hub-launching").textContent).toBe("Launching…");
    expect(rows().map((r) => r.getAttribute("aria-disabled"))).toEqual(["true", "true"]);
    fireEvent.click(rows()[1]);
    click("hub-saved");
    expect(entries().map((i) => i.disabled)).toEqual([true, true]);
    set("launch-cwd", "/srv/new");
    click("launch-review");
    const go = screen.getByTestId("launch-confirm") as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    expect(launches()).toHaveLength(1);

    await act(async () => open());
    await waitFor(() => expect(screen.queryByTestId("hub-launching")).toBeNull());
    expect(go.disabled).toBe(false);
    expect(entries().map((i) => i.disabled)).toEqual([false, false]);

    // The other way round: the dialog's launch is said beside New session too.
    launchGate = new Promise<void>((r) => (open = r));
    fireEvent.click(go);
    expect(screen.getByTestId("hub-launching")).toBeTruthy();
    expect(entries().map((i) => i.disabled)).toEqual([true, true]);
    await act(async () => open());
    await waitFor(() => expect(screen.queryByTestId("hub-launching")).toBeNull());
    expect(launches()).toHaveLength(2);
  });

  it("a refusal is a toast with the dialog's words", async () => {
    launchReply = { status: 400, body: { title: "Bad Request", detail: "no such directory" } };
    const { onLaunched, items } = await menu();
    fireEvent.click(items()[0]);
    await waitFor(() => expect(peekToasts().map((t) => t.msg)).toEqual(["Bad Request: no such directory"]));
    expect(onLaunched).not.toHaveBeenCalled();
  });

  it("starts nothing at the cap", async () => {
    setTermsLimit({ max: 1, live: 1 });
    const { items } = await menu();
    expect(items().every((i) => (i as HTMLButtonElement).disabled)).toBe(true);
    expect(screen.getByRole("menu").textContent).toContain("No room");
  });
});
