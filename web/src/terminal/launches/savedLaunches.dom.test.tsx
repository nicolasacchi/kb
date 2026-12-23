// @vitest-environment jsdom
//
// The saved launches in the launch dialog and beside the hub's New session
// button, against an in-memory stand-in for `/api/term-launches` that follows
// the daemon's rules (rev as the ETag, 412 on a stale write).
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const confirmMock = vi.hoisted(() => vi.fn<(o: { title: string; body: unknown }) => Promise<boolean>>(async () => true));
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));

import { loadLastTermHarness, loadRecentTermCwds } from "../../api/prefs";
import { setLaunchRenderers, setTermsLimit } from "../../api/terms";
import { __resetToasts, peekToasts } from "../../lib/toast";
import { dropFocusIntent } from "../focusIntent";
import { resetFirstPromptStash, takeFirstPrompt } from "../hub/firstPromptStash";
import { LaunchDialog } from "../hub/LaunchDialog";
import { SavedLaunchMenu } from "./SavedLaunchMenu";
import { TERM_LAUNCHES_KEY, type TermLaunch } from "./launchesApi";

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
/** What the terminals list says beside its rows (the cap, the renderers). */
let listFacts: Record<string, unknown>;

const DEMO: TermLaunch = { id: "l_000000000001", name: "Demo", harness: "codex", cwd: "/srv/demo" };
const TESTS: TermLaunch = {
  id: "l_000000000002",
  name: "Run the tests",
  harness: "claude",
  cwd: "/srv/tests",
  renderer: "fullscreen",
  prompt: "run the tests",
};

function answer(method: string, url: string, body: Record<string, unknown> | null, ifMatch: string | null): [number, unknown] {
  if (url === "/api/terms" && method === "POST") return [launchReply.status, launchReply.body];
  if (!url.startsWith("/api/term-launches")) return [200, { terms: [], sessions: [], ...listFacts }];
  if (broken !== null) return [broken.status, broken.body];
  if (method === "GET") return [200, store];
  const clean = (l: Record<string, unknown>): TermLaunch => {
    const { renderer, prompt, ...rest } = l;
    return {
      ...rest,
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
  listFacts = {};
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  resetFirstPromptStash();
  setLaunchRenderers(null);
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
});

function wrap(ui: React.ReactElement) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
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
    expect(loadRecentTermCwds()).toContain("/srv/tests");
    const bySaved = launches().map((c) => c.body);
    expect(JSON.stringify(calls)).not.toContain("run the tests");

    cleanup();
    calls = [];
    await dialog();
    click("launch-harness-claude");
    set("launch-cwd", "/srv/tests");
    await waitFor(() => expect(screen.queryByTestId("launch-fullscreen")).not.toBeNull());
    click("launch-fullscreen");
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches().map((c) => c.body)).toEqual(bySaved);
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
    expect((screen.getByTestId("launch-cwd") as HTMLInputElement).value).toBe("/srv/tests");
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

describe("a change on another device", () => {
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

  it("names each with its harness, walks with the arrows and launches the chosen one", async () => {
    const { onLaunched, items } = await menu();
    expect(items().map((i) => i.textContent)).toEqual(["Demo (Codex)", "Run the tests (Claude Code)"]);
    expect(document.activeElement).toBe(items()[0]);
    fireEvent.keyDown(items()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(items()[1]);
    fireEvent.click(items()[1]);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "claude"));
    expect(launches().map((c) => c.body)).toEqual([{ harness: "claude", cwd: "/srv/tests", renderer: "fullscreen" }]);
    expect(takeFirstPrompt("t9")).toBe("run the tests");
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
