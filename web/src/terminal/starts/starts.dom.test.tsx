// @vitest-environment jsdom
//
// The launcher's first view: a project is one press away from a new session, and
// nothing but such a press starts anything.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import { loadGoneTermCwds, loadMadeProjects, loadNewProjectPlace, loadTermFullscreen, saveGoneTermCwd, saveLastTermHarness, saveTermFullscreen } from "../../api/prefs";
import { setFullscreenHarnesses, setTermsLimit, type TermRow } from "../../api/terms";
import { dropFocusIntent } from "../focusIntent";
import { firstPromptWaits, resetFirstPromptStash, takeFirstPrompt } from "../hub/firstPromptStash";
import { LaunchDialog, type LaunchDialogProps } from "../hub/LaunchDialog";
import { mkTerm } from "../hub/switchTestKit";
import type { TermLaunch } from "../launches/launchesApi";
import { SETTLE_MS } from "../pressGuards";
import { TERM_STARTS_KEY, type TermStarts } from "./startsApi";
import { mkProject, mkStarts } from "./startsTestKit";

interface Call {
  method: string;
  url: string;
  body: Record<string, unknown> | null;
}
let calls: Call[];
/** The answer of `/api/term-starts`: a status, or an answer that never comes. */
let startsReply: { status: number; body: unknown } | "waits";
let launchReply: { status: number; body: unknown };
let folderReply: { status: number; body: unknown };
let terms: TermRow[];
let facts: Record<string, unknown>;
let saved: TermLaunch[];
let startGate: Promise<void> | null;
/** What the lists of terminals and of saved launches wait for before they answer. */
let termsGate: Promise<void> | null;
let savedGate: Promise<void> | null;
let termsStatus: number;

const now = () => Math.floor(Date.now() / 1000);
/** Active an hour ago by the real clock, which these rows are read with. */
const project = (name: string, o: Parameters<typeof mkProject>[1] = {}) =>
  mkProject(name, { last_start_unix: now() - 7200, active_unix: now() - 3600, ...o });
const garden = () => project("garden");
const kitchen = () => project("kitchen", { harness: "claude", last: { session_id: "s-kitchen", name: "Shelves" } });
const answer = (starts: TermStarts) => ({ status: 200, body: starts });
const GONE = { status: 502, body: { title: "Runner Refused", detail: "bad-request: cwd is not an existing directory" } };

const folder = (path: string, o: Record<string, unknown> = {}) => ({ status: 201, body: { path, created: true, git: "made", ...o } });
const MADE = folder("/w/my-garden");

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  calls = [];
  startsReply = answer(mkStarts([garden(), kitchen()], { models: { omp: "luna-6", claude: "opus-9" }, last_harness: "omp" }));
  launchReply = { status: 200, body: { id: "t9" } };
  folderReply = MADE;
  terms = [];
  facts = {};
  saved = [];
  startGate = null;
  termsGate = null;
  savedGate = null;
  termsStatus = 200;
  localStorage.clear();
  setFullscreenHarnesses([]);
  setTermsLimit(null);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      calls.push({ method, url, body: init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : null });
      const json = (status: number, body: unknown) =>
        new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
      if (method === "POST") {
        if (startGate !== null) await startGate;
        if (url === "/api/term-folders") return json(folderReply.status, folderReply.body);
        return json(launchReply.status, launchReply.body);
      }
      if (url === "/api/term-starts") {
        if (startsReply === "waits") return new Promise<Response>(() => {});
        return json(startsReply.status, startsReply.body);
      }
      if (url === "/api/term-launches") {
        if (savedGate !== null) await savedGate;
        return json(200, { rev: 1, items: saved });
      }
      if (url === "/api/terms") {
        if (termsGate !== null) await termsGate;
        return json(termsStatus, { terms, ...facts });
      }
      if (url.startsWith("/api/sessions")) return json(200, { sessions: [] });
      return json(404, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  resetFirstPromptStash();
  dropFocusIntent();
  setTermsLimit(null);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const phone = () =>
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: true, media: query, addEventListener: () => {}, removeEventListener: () => {} }));

function Where() {
  const l = useLocation();
  return <div data-testid="where">{l.pathname + l.search}</div>;
}

function mount(props: Partial<LaunchDialogProps> = {}, qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
  const onClose = vi.fn();
  const onLaunched = vi.fn();
  const view = render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals"]}>
        <LaunchDialog open admitted onClose={onClose} onLaunched={onLaunched} {...props} />
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { ...view, qc, onClose, onLaunched };
}
const opened = async (props: Partial<LaunchDialogProps> = {}) => {
  const m = mount(props);
  await screen.findByTestId("launch-starts");
  // The list of terminals is there too, and on screen.
  await waitFor(() => expect(m.qc.getQueryState(["terms"])?.status).not.toBe("pending"));
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
  return m;
};

const posts = () => calls.filter((c) => c.method === "POST");
const bodies = () => posts().map((c) => c.body);
const rows = () => screen.queryAllByTestId("launch-start-row");
const ids = () => rows().map((r) => r.getAttribute("data-project"));
const of = (testid: string, name: string) =>
  screen.getAllByTestId(testid).find((el) => el.getAttribute("data-project") === `p-${name}`) as HTMLElement;
const click = (testid: string) => fireEvent.click(screen.getByTestId(testid));
const type = (testid: string, value: string) => fireEvent.change(screen.getByTestId(testid), { target: { value } });
const value = (testid: string) => (screen.getByTestId(testid) as HTMLInputElement).value;
/** A click of a pointer; without `detail` a click is that of a key. */
const tap = (el: HTMLElement, detail = 1) => fireEvent.click(el, { detail });
/** Enter as a browser presses it: a keydown that nobody prevents clicks the button that has the focus. */
const enter = (repeat = false) => {
  const el = document.activeElement as HTMLElement;
  if (fireEvent.keyDown(el, { key: "Enter", repeat }) && el instanceof HTMLButtonElement) fireEvent.click(el);
};
/** The page's clock, which only moves by hand. */
const clock = () => {
  let at = Math.ceil(performance.now());
  vi.spyOn(performance, "now").mockImplementation(() => at);
  return (ms: number) => {
    at += ms;
  };
};
const typing = () => document.activeElement instanceof HTMLInputElement || document.activeElement instanceof HTMLTextAreaElement;

describe("opening", () => {
  it("shows the projects with what each starts, the first one ready for Enter, and sends nothing", async () => {
    await opened();
    expect(screen.getByRole("heading", { name: "New session" })).toBeTruthy();
    expect(ids()).toEqual(["p-garden", "p-kitchen"]);
    expect(screen.getByRole("button", { name: "New session in garden, omp" })).toBe(rows()[0]);
    expect(rows()[0].textContent).toContain("omp · usually luna-6");
    expect(rows()[1].textContent).toContain("Claude Code · usually opus-9");
    expect(document.activeElement).toBe(rows()[0]);
    expect(screen.queryByTestId("launch-new-form")).toBeNull();
    expect(posts()).toEqual([]);
  });

  it("a later opening shows them at once, without a loading line", async () => {
    const { qc, unmount } = await opened();
    unmount();
    mount({}, qc);
    expect(ids()).toEqual(["p-garden", "p-kitchen"]);
    expect(screen.queryByTestId("launch-starts-loading")).toBeNull();
    expect(calls.filter((c) => c.url === "/api/term-starts")).toHaveLength(1);
  });

  it("nothing is sent by Change, the full list, the search, a new project or the older sessions", async () => {
    startsReply = answer(mkStarts(["a", "b", "c", "d", "e", "f", "g"].map((n) => project(n))));
    await opened();
    fireEvent.click(of("launch-start-change", "a"));
    click("launch-form-back");
    click("launch-start-all");
    type("launch-start-search", "g");
    click("launch-start-fewer");
    click("launch-start-new");
    type("launch-name", "Shed");
    click("launch-use-folder");
    click("launch-form-back");
    click("launch-review");
    click("launch-back");
    click("launch-form-back");
    click("launch-start-older");
    click("launch-past-back");
    expect(rows()).toHaveLength(5);
    expect(posts()).toEqual([]);
  });

  it("on a phone no view gives the focus to a text field", async () => {
    phone();
    startsReply = answer(mkStarts(["a", "b", "c", "d", "e", "f", "g"].map((n) => project(n))));
    await opened();
    expect(document.activeElement).toBe(rows()[0]);
    click("launch-start-all");
    expect([typing(), document.activeElement]).toEqual([false, rows()[0]]);
    click("launch-start-new");
    expect([typing(), document.activeElement]).toEqual([false, screen.getByTestId("launch-form-back")]);
    click("launch-use-folder");
    expect([typing(), document.activeElement]).toEqual([false, screen.getByTestId("launch-form-back")]);
    click("launch-form-back");
    expect([typing(), document.activeElement]).toEqual([false, screen.getByTestId("launch-form-back")]);
    click("launch-form-back");
    click("launch-start-older");
    expect(typing()).toBe(false);
  });
});

describe("one press starts it", () => {
  it.each([
    ["garden", { harness: "omp", cwd: "/w/garden" }],
    ["kitchen", { harness: "claude", cwd: "/w/kitchen" }],
  ])("%s: its tool and its folder, and no model", async (name, body) => {
    const { onLaunched, onClose } = await opened();
    fireEvent.click(of("launch-start-row", name));
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", body.harness));
    expect(bodies()).toEqual([body]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("Enter right after opening starts the first one, once, however long it is held", async () => {
    let answerNow = (): void => {};
    startGate = new Promise((r) => {
      answerNow = r;
    });
    const { onLaunched } = await opened();
    // The key that opened the dialog is still down.
    enter(true);
    expect(posts()).toEqual([]);
    enter();
    enter(true);
    enter();
    expect(bodies()).toEqual([{ harness: "omp", cwd: "/w/garden" }]);
    act(answerNow);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
  });

  it("a pointer counts once the rows have stood still, and a double click is one start", async () => {
    const later = clock();
    await opened();
    tap(rows()[0]);
    expect(posts()).toEqual([]);
    later(SETTLE_MS);
    tap(rows()[0]);
    tap(rows()[0], 2);
    tap(rows()[1]);
    expect(posts()).toHaveLength(1);
  });

  it("full screen goes with it where this browser started the tool so before", async () => {
    facts = { launch_renderers: ["classic", "fullscreen"], fullscreen_harnesses: ["claude", "omp"] };
    saveTermFullscreen("omp", true);
    await opened();
    await waitFor(() => expect(rows()[0].textContent).toContain("full screen"));
    expect(rows()[1].textContent).not.toContain("full screen");
    fireEvent.click(rows()[1]);
    await waitFor(() => expect(bodies()).toEqual([{ harness: "claude", cwd: "/w/kitchen" }]));
    // What was started is what the next row says.
    await waitFor(() => expect(loadTermFullscreen()).toEqual({ omp: true, claude: false }));
  });

  it("a refusal is said once and the row stays", async () => {
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    await opened();
    fireEvent.click(rows()[0]);
    expect((await screen.findByTestId("launch-error")).textContent).toBe("boom: no runner");
    expect(ids()).toEqual(["p-garden", "p-kitchen"]);
    expect(loadGoneTermCwds()).toEqual([]);
  });

  it("without room for another terminal none starts and the note says why; the other ways still work", async () => {
    facts = { max_terms: 2, live_count: 2 };
    terms = [mkTerm("t1", { session_id: "s-garden" })];
    await opened();
    await waitFor(() => expect(rows()[0].getAttribute("aria-disabled")).toBe("true"));
    fireEvent.click(rows()[0]);
    fireEvent.click(screen.getByTestId("launch-start-goon"));
    expect(screen.getByTestId("launch-cap-note").textContent).toContain("Launching is paused");
    expect(screen.getByTestId("launch-start-open").getAttribute("href")).toBe("/terminals/t1");
    fireEvent.click(of("launch-start-change", "garden"));
    expect(screen.getByTestId("launch-start-go").getAttribute("aria-disabled")).toBe("true");
    click("launch-start-go");
    expect(posts()).toEqual([]);
  });
});

describe("Change", () => {
  it("fills in the row; Start sends what it says, changed or not, once", async () => {
    facts = { launch_renderers: ["fullscreen"], fullscreen_harnesses: ["omp"] };
    saveTermFullscreen("omp", true);
    await opened();
    await waitFor(() => expect(rows()[0].textContent).toContain("full screen"));
    fireEvent.click(screen.getByRole("button", { name: "Change before starting: garden" }));
    expect(value("launch-cwd")).toBe("/w/garden");
    expect(screen.getByTestId("launch-harness-omp").getAttribute("aria-checked")).toBe("true");
    expect((screen.getByTestId("launch-fullscreen") as HTMLInputElement).checked).toBe(true);
    // The usual model is only said: kb does not know its provider.
    expect([value("launch-model"), screen.getByTestId("launch-model").getAttribute("placeholder")]).toEqual([
      "",
      "omp's own choice, usually luna-6",
    ]);
    expect(document.activeElement).toBe(screen.getByTestId("launch-start-go"));
    type("launch-cwd", "/w/garden/shed");
    click("launch-start-go");
    click("launch-start-go");
    await waitFor(() => expect(bodies()).toEqual([{ harness: "omp", cwd: "/w/garden/shed", renderer: "fullscreen" }]));
  });

  it("the tap that opened it does not reach Start", async () => {
    const later = clock();
    await opened();
    later(SETTLE_MS);
    tap(of("launch-start-change", "garden"));
    tap(screen.getByTestId("launch-start-go"), 2);
    expect(posts()).toEqual([]);
    later(SETTLE_MS);
    tap(screen.getByTestId("launch-start-go"));
    expect(posts()).toHaveLength(1);
  });

  it("Enter in a field, and First message and more, lead to the check; a bad folder is said in the form", async () => {
    await opened();
    fireEvent.click(of("launch-start-change", "kitchen"));
    // Enter in a text field clicks the form's submit button.
    expect(screen.getByTestId("launch-new-form").querySelector("[type=submit]")).toBe(screen.getByTestId("launch-review"));
    expect(screen.getByTestId("launch-review").textContent).toBe("First message and more");
    fireEvent.submit(screen.getByTestId("launch-new-form"));
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /w/kitchen");
    expect(screen.getByRole("heading", { name: "Confirm launch" })).toBeTruthy();
    click("launch-back");
    type("launch-cwd", "kitchen");
    click("launch-start-go");
    expect(screen.getByTestId("launch-cwd-error").textContent).toContain("absolute");
    expect(posts()).toEqual([]);
  });

  it("a first message typed in the check goes with Start too", async () => {
    await opened();
    fireEvent.click(of("launch-start-change", "garden"));
    click("launch-review");
    type("launch-first-prompt", "a\nb");
    click("launch-back");
    click("launch-start-go");
    expect(screen.getByTestId("launch-first-prompt-issue")).toBeTruthy();
    expect(posts()).toEqual([]);
  });

  it("Back returns to the row's own button, also in the full list", async () => {
    startsReply = answer(mkStarts(["a", "b", "c", "d", "e", "f", "g"].map((n) => project(n))));
    await opened();
    click("launch-start-all");
    fireEvent.click(of("launch-start-change", "g"));
    click("launch-form-back");
    expect(rows()).toHaveLength(7);
    expect(document.activeElement).toBe(of("launch-start-change", "g"));
  });
});

/** New project, its name, and Next. */
const named = (name: string) => {
  click("launch-start-new");
  type("launch-name", name);
  click("launch-review");
};
const text = (testid: string) => screen.getByTestId(testid).textContent;

describe("New project", () => {
  it("asks for a name, says what is made, and makes and starts it after the check, once", async () => {
    saveLastTermHarness("grok");
    const { onLaunched, onClose } = await opened();
    click("launch-start-new");
    expect(screen.getByRole("heading", { name: "New project" })).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByTestId("launch-name"));
    expect(screen.queryByTestId("launch-cwd")).toBeNull();
    // In the tool used last, where the projects are.
    expect(screen.getByTestId("launch-harness-omp").getAttribute("aria-checked")).toBe("true");
    expect(text("launch-name-folder")).toBe("A folder is made with this name.");
    type("launch-name", "My Gärden");
    expect(text("launch-name-folder")).toBe("New folder: /w/my-garden");
    fireEvent.submit(screen.getByTestId("launch-name-form"));
    expect([text("launch-confirm-cwd"), text("launch-confirm-git"), text("launch-confirm")]).toEqual([
      "New folder: /w/my-garden",
      "History of the changes: Kept, with git",
      "Create and start",
    ]);
    // It can be saved as a launch only once it is there.
    expect(screen.queryByTestId("launch-save")).toBeNull();
    expect(posts()).toEqual([]);
    click("launch-confirm");
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "omp"));
    expect(posts().map((c) => c.url)).toEqual(["/api/term-folders", "/api/terms"]);
    expect(bodies()).toEqual([
      { parent: "/w", name: "my-garden", git: true },
      { harness: "omp", cwd: "/w/my-garden" },
    ]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("starts in the named group whose heading asked for it, and the check says so", async () => {
    const rest = globalThis.fetch;
    const groups = [{ id: "g1", name: "Corpora", created_unix: 1, used_unix: 1, kept: true, heading: true }];
    vi.stubGlobal("fetch", async (input: string | URL, init?: RequestInit) =>
      String(input) === "/api/groups" ? new Response(JSON.stringify({ rev: 1, groups }), { status: 200, headers: { "Content-Type": "application/json" } }) : rest(input, init),
    );
    const { onLaunched } = await opened({ group: "g1" });
    await screen.findByTestId("launch-group");
    named("Shed");
    expect(text("launch-confirm-group")).toBe("Group: Corpora");
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "omp"));
    expect(bodies()[1]).toMatchObject({ cwd: "/w/my-garden", group: "g1" });
  });

  it("falls back to this browser's last tool", async () => {
    saveLastTermHarness("codex");
    startsReply = answer(mkStarts([garden()]));
    await opened();
    click("launch-start-new");
    expect(screen.getByTestId("launch-harness-codex").getAttribute("aria-checked")).toBe("true");
  });

  it("Change shows the two parts of the path; the place is kept for the next one, and git can be left out", async () => {
    folderReply = folder("/home/me/code/beds");
    const { qc, unmount } = await opened();
    click("launch-start-new");
    type("launch-name", "Garden");
    expect(screen.queryByTestId("launch-folder-place")).toBeNull();
    click("launch-name-change");
    expect([value("launch-folder-name"), value("launch-folder-place")]).toEqual(["garden", "/w"]);
    type("launch-folder-name", "beds");
    type("launch-folder-place", "~/code");
    click("launch-folder-git");
    // A name that is typed on does not take the folder's back.
    type("launch-name", "Garden beds");
    expect(text("launch-name-folder")).toBe("New folder: ~/code/beds");
    click("launch-review");
    expect(text("launch-confirm-git")).toBe("History of the changes: Not kept");
    click("launch-confirm");
    await waitFor(() => expect(bodies()).toHaveLength(2));
    expect(bodies()).toEqual([
      { parent: "~/code", name: "beds", git: false },
      { harness: "omp", cwd: "/home/me/code/beds" },
    ]);
    expect(loadNewProjectPlace()).toBe("~/code");
    unmount();
    mount({}, qc);
    // The new project is there like any other, before kb has a session of it.
    expect(ids()).toEqual(["made:/home/me/code/beds", "p-garden", "p-kitchen"]);
    expect(screen.getByRole("button", { name: "New session in beds, omp" })).toBe(rows()[0]);
    click("launch-start-new");
    type("launch-name", "Pots");
    expect(text("launch-name-folder")).toBe("New folder: ~/code/pots");
  });

  it("goes in the home folder when kb knows no project", async () => {
    startsReply = answer(mkStarts([]));
    mount();
    await screen.findByTestId("launch-new-form");
    click("launch-start-new");
    type("launch-name", "Garden");
    expect(text("launch-name-folder")).toBe("New folder: ~/garden");
    // Without a word about it, the usual place stays the usual one.
    folderReply = folder("/home/me/garden");
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(bodies()[0]).toEqual({ parent: "~", name: "garden", git: true }));
    expect(loadNewProjectPlace()).toBeNull();
  });

  it("says what is wrong with the name or the place before anything is sent", async () => {
    await opened();
    click("launch-start-new");
    expect(screen.queryByTestId("launch-name-issue")).toBeNull();
    click("launch-review");
    expect(text("launch-name-issue")).toBe("Type a name first.");
    type("launch-name", "???");
    click("launch-review");
    // The parts are open now: that is where it is put right.
    expect(text("launch-name-issue")).toBe("Type a name for the folder.");
    type("launch-folder-name", "a/b");
    expect(text("launch-name-issue")).toContain("no slash");
    type("launch-folder-name", "ab");
    type("launch-folder-place", "work");
    expect(text("launch-name-issue")).toContain("starts with / or ~");
    click("launch-review");
    expect(screen.queryByTestId("launch-confirm-view")).toBeNull();
    expect(posts()).toEqual([]);
  });

  it("a folder that is there is not touched: start there, or choose another name", async () => {
    folderReply = { status: 200, body: { path: "/w/my-garden", created: false, git: "off" } };
    const { onLaunched } = await opened();
    named("My garden");
    click("launch-confirm");
    expect((await screen.findByTestId("launch-folder-note")).textContent).toBe(
      "This folder is there already: /w/my-garden. Nothing in it was changed.",
    );
    expect(posts()).toHaveLength(1);
    expect(loadMadeProjects()).toEqual([]);
    expect(text("launch-confirm")).toBe("Start there");
    // The second click of a double one was for the button that stood there before.
    tap(screen.getByTestId("launch-confirm"), 2);
    expect(posts()).toHaveLength(1);
    click("launch-back");
    expect([value("launch-name"), document.activeElement]).toEqual(["My garden", screen.getByTestId("launch-name")]);
    click("launch-review");
    expect(screen.getByRole("button", { name: "Choose another name" })).toBeTruthy();
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(bodies()[1]).toEqual({ harness: "omp", cwd: "/w/my-garden" });
  });

  it("another name is another folder", async () => {
    folderReply = { status: 200, body: { path: "/w/my-garden", created: false, git: "off" } };
    await opened();
    named("My garden");
    click("launch-confirm");
    await screen.findByTestId("launch-folder-note");
    click("launch-back");
    type("launch-name", "My shed");
    click("launch-review");
    expect([text("launch-confirm"), screen.queryByTestId("launch-folder-note")]).toEqual(["Create and start", null]);
    folderReply = folder("/w/my-shed");
    click("launch-confirm");
    await waitFor(() => expect(bodies()).toHaveLength(3));
    expect(bodies()[1]).toEqual({ parent: "/w", name: "my-shed", git: true });
  });

  it("a start that fails says that the folder was made, and the next try only starts", async () => {
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    const { onLaunched } = await opened();
    named("My garden");
    click("launch-confirm");
    expect((await screen.findByTestId("launch-error")).textContent).toBe("boom: no runner");
    expect(text("launch-folder-note")).toBe("The folder was made: /w/my-garden.");
    expect(text("launch-confirm")).toBe("Start again");
    expect(loadMadeProjects().map((m) => m.cwd)).toEqual(["/w/my-garden"]);
    launchReply = { status: 200, body: { id: "t9" } };
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "omp"));
    expect(posts().map((c) => c.url)).toEqual(["/api/term-folders", "/api/terms", "/api/terms"]);
  });

  it("a project whose first start failed is offered next time, and its first message still waits", async () => {
    // One of that name was gone before.
    saveGoneTermCwd("/w/my-garden", now() + 60);
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    const { qc, unmount } = await opened();
    named("My garden");
    click("launch-confirm");
    await screen.findByTestId("launch-error");
    unmount();
    launchReply = { status: 200, body: { id: "t9" } };
    mount({}, qc);
    expect(ids()).toEqual(["made:/w/my-garden", "p-garden", "p-kitchen"]);
    fireEvent.click(screen.getAllByTestId("launch-start-change")[0]);
    click("launch-review");
    type("launch-first-prompt", "plan the beds");
    click("launch-confirm");
    await waitFor(() => expect(firstPromptWaits("t9")).toBe(true));
  });

  it("a place that is refused can be changed right after Back", async () => {
    folderReply = { status: 404, body: { type: "urn:kb:errors:terminal-not-found", title: "Not Found", detail: "x" } };
    await opened();
    named("My garden");
    click("launch-confirm");
    expect((await screen.findByTestId("launch-error")).textContent).toBe("The folder it goes in is not there.");
    click("launch-back");
    expect(value("launch-folder-place")).toBe("/w");
  });

  it("a space at the end of the folder's name can be typed and is not sent", async () => {
    await opened();
    click("launch-start-new");
    type("launch-name", "Garden");
    click("launch-name-change");
    type("launch-folder-name", "my ");
    expect([value("launch-folder-name"), text("launch-name-folder")]).toEqual(["my ", "New folder: /w/my"]);
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(bodies()[0]).toEqual({ parent: "/w", name: "my", git: true }));
  });

  it("a history that could not be set up is said before anything starts", async () => {
    folderReply = folder("/w/my-garden", { git: "failed" });
    await opened();
    named("My garden");
    click("launch-confirm");
    expect((await screen.findByTestId("launch-folder-note")).textContent).toContain("git did not work");
    expect([text("launch-confirm-git"), text("launch-confirm")]).toEqual(["History of the changes: Not kept", "Start"]);
    expect(posts()).toHaveLength(1);
    click("launch-confirm");
    await waitFor(() => expect(bodies()[1]).toEqual({ harness: "omp", cwd: "/w/my-garden" }));
  });

  it("a terminal service that cannot make folders is said, and a folder that is there still works", async () => {
    folderReply = { status: 409, body: { type: "urn:kb:errors:terminal-runner-too-old", title: "Conflict", detail: "update kb-termd" } };
    await opened();
    named("My garden");
    click("launch-confirm");
    expect((await screen.findByTestId("launch-error")).textContent).toContain("The terminal service must be updated");
    expect(posts()).toHaveLength(1);
    click("launch-back");
    click("launch-use-folder");
    expect(document.activeElement).toBe(screen.getByTestId("launch-cwd"));
    type("launch-cwd", "/w/attic");
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(bodies()[1]).toEqual({ harness: "omp", cwd: "/w/attic" }));
  });

  it("the first message waits for the tool in a new folder, and not in one that was chosen", async () => {
    await opened();
    named("My garden");
    type("launch-first-prompt", "plan the beds");
    click("launch-confirm");
    await waitFor(() => expect(posts()).toHaveLength(2));
    await waitFor(() => expect(firstPromptWaits("t9")).toBe(true));
    expect(takeFirstPrompt("t9")).toBe("plan the beds");
    cleanup();
    await opened();
    click("launch-start-new");
    click("launch-use-folder");
    type("launch-cwd", "/w/attic");
    click("launch-review");
    type("launch-first-prompt", "look around");
    click("launch-confirm");
    await waitFor(() => expect(takeFirstPrompt("t9")).toBe("look around"));
    expect(firstPromptWaits("t9")).toBe(false);
  });
});

describe("the project's last session", () => {
  it("goes on in its own tool and folder", async () => {
    startsReply = answer(mkStarts([project("garden", { last: { harness: "claude", cwd: "/w/garden/shed", name: "Fence" } })]));
    const { onLaunched } = await opened();
    const go = screen.getByRole("button", { name: "Go on with Fence in garden" });
    expect(go.textContent).toBe("Go on: Fence (Claude Code)");
    fireEvent.click(go);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "claude"));
    expect(bodies()).toEqual([{ harness: "claude", cwd: "/w/garden/shed", handoff_from: "s-garden" }]);
  });

  it("whose folder is gone asks where, and Back leads to the row again", async () => {
    launchReply = GONE;
    await opened();
    fireEvent.click(of("launch-start-goon", "kitchen"));
    expect((await screen.findByTestId("launch-folder-gone")).textContent).toContain("/w/kitchen");
    expect(document.activeElement).toBe(screen.getByTestId("launch-cwd"));
    // That is a session's folder: the project itself is still offered.
    expect(loadGoneTermCwds()).toEqual([]);
    click("launch-resume-back");
    expect(document.activeElement).toBe(of("launch-start-goon", "kitchen"));
    fireEvent.click(of("launch-start-goon", "kitchen"));
    await screen.findByTestId("launch-folder-gone");
    launchReply = { status: 200, body: { id: "t9" } };
    type("launch-cwd", "/w/pantry");
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(bodies()[2]).toEqual({ harness: "claude", cwd: "/w/pantry", handoff_from: "s-kitchen" }));
  });

  it.each(["omp", "claude"])("in %s is not offered to go on with until the list of terminals is there: it may run in one", async (harness) => {
    let answerNow = (): void => {};
    termsGate = new Promise((r) => {
      answerNow = r;
    });
    terms = [mkTerm("t1", { session_id: "s-garden", harness })];
    startsReply = answer(mkStarts([project("garden", { harness })]));
    mount();
    await screen.findByTestId("launch-starts");
    expect(screen.queryByTestId("launch-start-goon")).toBeNull();
    await act(async () => answerNow());
    expect((await screen.findByTestId("launch-start-open")).textContent).toBe("Open: Work on garden");
    expect(screen.queryByTestId("launch-start-goon")).toBeNull();
  });

  it("is not offered to go on with when the list of terminals could not be read", async () => {
    termsStatus = 503;
    await opened();
    expect(rows()).toHaveLength(2);
    expect(screen.queryByTestId("launch-start-goon")).toBeNull();
  });

  it("that runs in a terminal is opened, not started", async () => {
    terms = [mkTerm("t1", { session_id: "s-garden" })];
    await opened();
    const open = await screen.findByTestId("launch-start-open");
    expect(open.textContent).toBe("Open: Work on garden");
    fireEvent.click(open);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/t1");
    expect(posts()).toEqual([]);
  });
});

describe("a folder that is not there any more", () => {
  it("is said once, leads to another folder in the same tool, and is not offered again", async () => {
    launchReply = GONE;
    const { qc, unmount } = await opened();
    fireEvent.click(of("launch-start-row", "kitchen"));
    const note = await screen.findByTestId("launch-start-gone");
    expect(note.textContent).toContain("This folder is not there any more: /w/kitchen. It is not offered again.");
    expect(screen.queryByTestId("launch-error")).toBeNull();
    expect(ids()).toEqual(["p-garden"]);
    // The row that was pressed is gone: the focus is on the way on, not lost.
    // It moves in an effect, which can come a moment after the note.
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Choose another folder" })));
    fireEvent.click(screen.getByRole("button", { name: "Choose another folder" }));
    expect([value("launch-cwd"), screen.getByTestId("launch-harness-claude").getAttribute("aria-checked")]).toEqual(["", "true"]);
    unmount();
    mount({}, qc);
    expect(ids()).toEqual(["p-garden"]);
    expect(screen.queryByTestId("launch-start-gone")).toBeNull();
  });

  it("is offered again once a start there worked", async () => {
    saveGoneTermCwd("/w/kitchen", now());
    await opened();
    expect(ids()).toEqual(["p-garden"]);
    click("launch-start-new");
    click("launch-use-folder");
    type("launch-cwd", "/w/kitchen");
    click("launch-review");
    click("launch-confirm");
    await waitFor(() => expect(loadGoneTermCwds()).toEqual([]));
  });

  it("in the check is said there, and can be made there", async () => {
    launchReply = GONE;
    folderReply = folder("/w/attic", { git: "off" });
    const { onLaunched } = await opened();
    click("launch-start-new");
    click("launch-use-folder");
    type("launch-cwd", "/w/attic");
    click("launch-review");
    click("launch-confirm");
    expect((await screen.findByTestId("launch-start-gone")).textContent).toContain("This folder is not there: /w/attic.");
    click("launch-start-elsewhere");
    expect(value("launch-cwd")).toBe("");
    type("launch-cwd", "/w/attic/");
    click("launch-review");
    click("launch-confirm");
    const create = await screen.findByRole("button", { name: "Create it and start" });
    // The folder is made, its start fails, and the next press only starts.
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    fireEvent.click(create);
    expect((await screen.findByTestId("launch-error")).textContent).toBe("The folder was made. boom: no runner");
    expect(bodies().slice(2)).toEqual([
      { parent: "/w", name: "attic", git: false },
      { harness: "omp", cwd: "/w/attic" },
    ]);
    launchReply = { status: 200, body: { id: "t9" } };
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(posts()).toHaveLength(5);
  });

  it("whose parent is not there either is not made", async () => {
    launchReply = GONE;
    folderReply = { status: 404, body: { type: "urn:kb:errors:terminal-not-found", title: "Not Found", detail: "x" } };
    await opened();
    click("launch-start-new");
    click("launch-use-folder");
    type("launch-cwd", "/w/no/attic");
    click("launch-review");
    click("launch-confirm");
    fireEvent.click(await screen.findByTestId("launch-start-create"));
    expect((await screen.findByTestId("launch-error")).textContent).toBe("The folder it goes in is not there.");
    expect(screen.getByTestId("launch-start-create")).toBeTruthy();
    expect(posts()).toHaveLength(2);
  });
});

describe("the full list", () => {
  beforeEach(() => {
    startsReply = answer(mkStarts(["a", "b", "c", "d", "e", "f", "garden shed"].map((n) => project(n))));
  });

  it("has every project and a search; Esc leaves the list first, then the dialog", async () => {
    const { onClose } = await opened();
    expect(screen.getByTestId("launch-start-all").textContent).toBe("All projects (7)");
    click("launch-start-all");
    expect(document.activeElement).toBe(screen.getByRole("searchbox", { name: "Find a project" }));
    expect(rows()).toHaveLength(7);
    type("launch-start-search", "SHED");
    expect(ids()).toEqual(["p-garden shed"]);
    type("launch-start-search", "nowhere");
    expect(screen.getByText("No project with that name.")).toBeTruthy();
    const esc = () => fireEvent(screen.getByTestId("launch-modal"), new Event("cancel", { cancelable: true }));
    esc();
    expect(onClose).not.toHaveBeenCalled();
    expect(rows()).toHaveLength(5);
    expect(document.activeElement).toBe(screen.getByTestId("launch-start-all"));
    esc();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("Esc does the same in the phone's sheet", async () => {
    phone();
    const { onClose } = await opened();
    click("launch-start-all");
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    expect(rows()).toHaveLength(5);
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("is one tab stop: the arrows move between rows, and only that row's buttons are in the tab order", async () => {
    await opened();
    const stops = () => rows().map((r) => r.tabIndex);
    expect(stops()).toEqual([0, -1, -1, -1, -1]);
    fireEvent.keyDown(rows()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(rows()[1]);
    expect(stops()).toEqual([-1, 0, -1, -1, -1]);
    expect(of("launch-start-change", "b").tabIndex).toBe(0);
    expect(of("launch-start-goon", "b").tabIndex).toBe(0);
    expect(of("launch-start-change", "a").tabIndex).toBe(-1);
    fireEvent.keyDown(of("launch-start-change", "b"), { key: "End" });
    expect(document.activeElement).toBe(rows()[4]);
    fireEvent.keyDown(rows()[4], { key: "Home" });
    expect(document.activeElement).toBe(rows()[0]);
  });
});

describe("saved launches", () => {
  const launch = (n: number, o: Partial<TermLaunch> = {}): TermLaunch => ({
    id: `l_00000000000${n}`,
    name: `Saved ${n}`,
    harness: "omp",
    cwd: `/w/s${n}`,
    ...o,
  });

  it("stand above the projects, three first, and the first of them has the focus", async () => {
    saved = [1, 2, 3, 4].map((n) => launch(n));
    const qc = new QueryClient();
    qc.setQueryData(["term", "launches"], { rev: 1, items: saved });
    mount({}, qc);
    await screen.findByTestId("launch-starts");
    const savedRows = () => screen.getAllByTestId("launch-saved-row");
    expect(savedRows()).toHaveLength(3);
    expect(savedRows()[0].compareDocumentPosition(rows()[0]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(savedRows()[0]));
    expect(screen.getByTestId("launch-saved-all").textContent).toBe("All saved launches (4)");
    click("launch-saved-all");
    expect(savedRows()).toHaveLength(4);
    click("launch-saved-all");
    expect(savedRows()).toHaveLength(3);
  });

  it("are waited for, so that none pushes a project away or stands beside one that starts the same", async () => {
    let answerNow = (): void => {};
    savedGate = new Promise((r) => {
      answerNow = r;
    });
    saved = [launch(1, { harness: "omp", cwd: "/w/garden" })];
    const { qc } = mount();
    await waitFor(() => expect(qc.getQueryData(TERM_STARTS_KEY)).toBeDefined());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(screen.queryByTestId("launch-starts")).toBeNull();
    expect(screen.getByTestId("launch-starts-loading")).toBeTruthy();
    await act(async () => answerNow());
    await screen.findByTestId("launch-starts");
    expect(ids()).toEqual(["p-kitchen"]);
    expect(document.activeElement).toBe(screen.getByTestId("launch-saved-row"));
  });

  it("Edit opens the form on its own page, and Back leads to the projects", async () => {
    saved = [launch(1)];
    await opened();
    fireEvent.click(await screen.findByTestId("launch-saved-more"));
    click("launch-saved-edit");
    expect(screen.queryByTestId("launch-starts")).toBeNull();
    expect(value("launch-cwd")).toBe("/w/s1");
    expect(document.activeElement).toBe(screen.getByTestId("launch-editing"));
    click("launch-form-back");
    expect(ids()).toEqual(["p-garden", "p-kitchen"]);
    click("launch-start-new");
    click("launch-use-folder");
    expect([value("launch-cwd"), screen.queryByTestId("launch-editing")]).toEqual(["", null]);
  });
});

describe("whose button it was", () => {
  it("the terminal's project is first, above the saved launches, and has the focus", async () => {
    saved = [{ id: "l_000000000001", name: "Saved", harness: "claude", cwd: "/w/kitchen" }];
    terms = [mkTerm("t1", { cwd: "/w/kitchen" })];
    await opened({ first: { term: "t1" } });
    const own = of("launch-start-row", "kitchen");
    expect(document.activeElement).toBe(own);
    const other = await screen.findByTestId("launch-saved-row");
    expect(own.compareDocumentPosition(other) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(ids()).toEqual(["p-kitchen", "p-garden"]);
  });
});

describe("while the dialog is open", () => {
  it("a newer answer moves no row; it changes only where the last line leads, and restarts the wait for a pointer", async () => {
    const later = clock();
    const { qc } = await opened();
    later(SETTLE_MS);
    const newer = mkStarts([project("porch"), kitchen(), project("garden", { last: { session_id: "s-new", name: "Newer" } })]);
    act(() => {
      qc.setQueryData(TERM_STARTS_KEY, newer);
    });
    await waitFor(() => expect(of("launch-start-goon", "garden").textContent).toBe("Go on: Newer"));
    expect(ids()).toEqual(["p-garden", "p-kitchen"]);
    tap(of("launch-start-goon", "garden"));
    expect(posts()).toEqual([]);
    later(SETTLE_MS);
    tap(of("launch-start-goon", "garden"));
    expect(bodies()).toEqual([{ harness: "omp", cwd: "/w/garden", handoff_from: "s-new" }]);
  });
});

describe("without an answer", () => {
  it("while it is on its way a new project and the older sessions are there", () => {
    startsReply = "waits";
    mount();
    expect(screen.getByTestId("launch-starts-loading").textContent).toContain("Loading your projects…");
    click("launch-start-older");
    expect(screen.getByTestId("launch-resume-search")).toBeTruthy();
    click("launch-past-back");
    click("launch-start-new");
    expect(screen.getByTestId("launch-name")).toBeTruthy();
  });

  it.each([
    ["no project", answer(mkStarts([])), false],
    ["a daemon that does not know the route", { status: 404, body: {} }, false],
    ["a refusal", { status: 403, body: {} }, false],
    ["a daemon that failed", { status: 500, body: {} }, true],
  ])("%s: the form, as before", async (_n, reply, says) => {
    startsReply = reply;
    mount();
    expect(await screen.findByTestId("launch-new-form")).toBeTruthy();
    expect(screen.getByTestId("launch-review").textContent).toBe("Review launch");
    expect(screen.getByTestId("launch-start-older")).toBeTruthy();
    expect(screen.queryByTestId("launch-start-failed") !== null).toBe(says);
  });

  it("Try again brings the projects, ready for Enter", async () => {
    startsReply = { status: 500, body: {} };
    mount();
    expect((await screen.findByTestId("launch-start-failed")).textContent).toContain("Your projects could not be loaded.");
    startsReply = answer(mkStarts([garden()]));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByTestId("launch-starts");
    expect(document.activeElement).toBe(rows()[0]);
  });

  it("projects that come late do not push away a form that is being filled in", async () => {
    startsReply = { status: 500, body: {} };
    const { qc } = mount();
    await screen.findByTestId("launch-new-form");
    type("launch-cwd", "/w/at");
    act(() => {
      qc.setQueryData(TERM_STARTS_KEY, mkStarts([garden()]));
    });
    await act(async () => {});
    expect(value("launch-cwd")).toBe("/w/at");
    type("launch-cwd", "");
    expect(screen.getByTestId("launch-new-form")).toBeTruthy();
    click("launch-start-older");
    click("launch-past-back");
    expect(ids()).toEqual(["p-garden"]);
  });
});
