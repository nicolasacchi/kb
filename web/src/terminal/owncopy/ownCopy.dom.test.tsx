// @vitest-environment jsdom
//
// "Work in a separate copy" in the launcher: what it says, that one press makes one copy, and that nothing ever
// starts in the project's own folder instead.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermCopyPlan } from "../../api/generated/TermCopyPlan";
import type { TermOwnCopy } from "../../api/generated/TermOwnCopy";
import { loadRecentTermCwds } from "../../api/prefs";
import { toast } from "../../lib/toast";
import { setFullscreenHarnesses, setTermsLimit, type TermRow } from "../../api/terms";
import { dropFocusIntent } from "../focusIntent";
import { firstPromptIssue } from "../hub/firstPrompt";
import { firstPromptWaits, resetFirstPromptStash, takeFirstPrompt } from "../hub/firstPromptStash";
import { LaunchDialog } from "../hub/LaunchDialog";
import { mkTerm } from "../hub/switchTestKit";
import { mkProject, mkStarts } from "../starts/startsTestKit";
import { CopyFailed } from "./copyApi";
import { copyNote, copyRefusal, leftBehind, planLine, withNote } from "./ownCopy";

const READY: TermCopyPlan = { state: "ready", main: "/w/garden", name: "copy-12-30", from: "main", changed: 4 };
const FOLDER = "/w/.worktrees/garden/login-page";
const MADE: TermOwnCopy = { state: "made", folder: FOLDER, cwd: FOLDER, branch: "login-page", from: "main", local_notes: true };

type Reply = { status: number; body: unknown } | "lost";
let planned: { status: number; body: unknown };
/** The answers to the requests for a copy, in turn; the last one stays. */
let copies: Reply[];
let launch: { status: number; body: unknown };
let terms: TermRow[];
let plans: URLSearchParams[];
let asked: Record<string, unknown>[];
let started: Record<string, unknown>[];

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  planned = { status: 200, body: READY };
  copies = [{ status: 201, body: MADE }];
  launch = { status: 200, body: { id: "t9" } };
  terms = [];
  plans = [];
  asked = [];
  started = [];
  localStorage.clear();
  setFullscreenHarnesses([]);
  setTermsLimit(null);
  const now = Math.floor(Date.now() / 1000);
  const garden = mkProject("garden", { harness: "claude", last_start_unix: now - 7200, active_unix: now - 3600 });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
      if (init?.method === "POST") {
        const body = JSON.parse(String(init.body)) as Record<string, unknown>;
        if (url !== "/api/term-copies") {
          started.push(body);
          return json(launch.status, launch.body);
        }
        asked.push(body);
        const reply = copies.length > 1 ? copies.shift()! : copies[0];
        if (reply === "lost") throw new TypeError("network");
        return json(reply.status, reply.body);
      }
      if (url.startsWith("/api/term-copies?")) {
        const q = new URL(url, "http://kb.test").searchParams;
        plans.push(q);
        const name = q.get("name");
        return json(planned.status, name === null ? planned.body : { ...(planned.body as object), name });
      }
      if (url === "/api/term-starts") return json(200, mkStarts([garden]));
      if (url === "/api/term-launches") return json(200, { rev: 1, items: [] });
      if (url === "/api/terms") return json(200, { terms });
      if (url.startsWith("/api/sessions")) return json(200, { sessions: [] });
      return json(404, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  resetFirstPromptStash();
  dropFocusIntent();
  vi.unstubAllGlobals();
});

const click = (testid: string) => fireEvent.click(screen.getByTestId(testid));
const type = (testid: string, value: string) => fireEvent.change(screen.getByTestId(testid), { target: { value } });
const LONGER = { timeout: 6_000 };

/** The form of the project `garden`, filled in by its row. */
async function form() {
  const onLaunched = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <LaunchDialog open admitted onClose={vi.fn()} onLaunched={onLaunched} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  fireEvent.click(await screen.findByTestId("launch-start-change"));
  return onLaunched;
}
async function ticked() {
  const onLaunched = await form();
  fireEvent.click(await screen.findByTestId("launch-copy-on"));
  return onLaunched;
}

describe("the tick", () => {
  it("is there for a project a copy can be made of, off, and says what will be made", async () => {
    terms = [mkTerm("a", { cwd: "/w/.worktrees/garden/other", place: { main: "/w/garden", copy: "other" } })];
    await form();
    const box = (await screen.findByTestId("launch-copy-on")) as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(screen.queryByTestId("launch-copy-note")).toBeNull();
    await waitFor(() => expect(screen.getByTestId("launch-copy").textContent).toContain("Another session is working here."));
    fireEvent.click(box);
    const note = screen.getByTestId("launch-copy-note").textContent;
    expect(note).toContain("New copy copy-12-30, from main as it is now.");
    expect(note).toContain("4 changed files here will not be in the copy.");
    expect(note).toContain("The copy stays until you ask a session to clear it.");
    expect(document.body.textContent).not.toMatch(/worktree|repositor|workspace|slug/i);
    // The real name for what is typed.
    type("launch-copy-name", "Città & Login");
    await waitFor(() => expect(screen.getByTestId("launch-copy-line").textContent).toBe("New copy citta-login, from main as it is now."));
    expect(plans.map((p) => p.get("cwd"))).toEqual(["/w/garden", "/w/garden"]);
    expect([asked, started]).toEqual([[], []]);
  });

  it("is not there without a commit, and an older helper is said", async () => {
    planned = { status: 200, body: { state: "no-commit" } };
    await form();
    await waitFor(() => expect(plans).toHaveLength(1));
    expect(screen.queryByTestId("launch-copy")).toBeNull();
    cleanup();
    planned = { status: 200, body: { state: "runner-too-old" } };
    await form();
    expect((await screen.findByTestId("launch-copy-old")).textContent).toContain("update kb-term");
    expect(screen.queryByTestId("launch-copy-on")).toBeNull();
  });

  it("left off, a session starts in the project as ever", async () => {
    const onLaunched = await form();
    await screen.findByTestId("launch-copy-on");
    click("launch-start-go");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(started).toEqual([{ harness: "claude", cwd: "/w/garden" }]);
    expect(asked).toEqual([]);
  });
});

describe("starting in a copy", () => {
  it("makes the copy, starts in it, and tells the agent what it lacks; the project is the one to offer again", async () => {
    const onLaunched = await ticked();
    type("launch-copy-name", "Login page");
    click("launch-review");
    expect(screen.getByTestId("launch-confirm-copy").textContent).toContain("New copy");
    expect(screen.queryByTestId("launch-save")).toBeNull();
    type("launch-first-prompt", "fix the login");
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(asked).toEqual([{ cwd: "/w/garden", name: "login-page", key: expect.stringMatching(/^[0-9a-f]{32}$/) }]);
    expect(started).toEqual([{ harness: "claude", cwd: FOLDER }]);
    // It waits until the tool asks nothing.
    expect(firstPromptWaits("t9")).toBe(true);
    const text = takeFirstPrompt("t9") ?? "";
    expect(text.startsWith("fix the login (You work in a separate copy")).toBe(true);
    expect(firstPromptIssue(text)).toBeNull();
    expect(loadRecentTermCwds()).toEqual(["/w/garden"]);
  });

  it("a slow copy and a lost answer are asked for again with the same key", async () => {
    copies = [{ status: 202, body: { state: "making", local_notes: false } }, "lost", { status: 201, body: MADE }];
    const onLaunched = await ticked();
    click("launch-start-go");
    await waitFor(() => expect(screen.getByTestId("launch-status").textContent).toContain("On a slow disk this can take some minutes"));
    expect(started).toEqual([]);
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1), LONGER);
    expect(asked).toHaveLength(3);
    expect(new Set(asked.map((a) => a.key)).size).toBe(1);
    expect(started).toHaveLength(1);
  }, 10_000);

  it("an answer that is refused on the way does not make the next press another copy", async () => {
    const refused = { type: "urn:kb:errors:unauthorized", title: "Unauthorized", detail: "sign in again" };
    copies = [{ status: 202, body: { state: "making", local_notes: false } }, { status: 401, body: refused }, { status: 201, body: MADE }];
    const onLaunched = await ticked();
    click("launch-start-go");
    await screen.findByTestId("launch-error", undefined, LONGER);
    expect(started).toEqual([]);
    click("launch-start-go");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(asked).toHaveLength(3);
    expect(new Set(asked.map((a) => a.key)).size).toBe(1);
  }, 10_000);

  it("Back while it is made says that the copy goes on, and the next press is the same one", async () => {
    copies = [{ status: 202, body: { state: "making", local_notes: false } }, { status: 201, body: MADE }];
    const info = vi.spyOn(toast, "info");
    const onLaunched = await ticked();
    click("launch-review");
    click("launch-confirm");
    await screen.findByTestId("launch-status");
    click("launch-back");
    expect(info.mock.calls).toEqual([["kb still makes the copy. No session starts in it."]]);
    await waitFor(() => expect(screen.getByTestId("launch-start-go").getAttribute("aria-disabled")).toBe("false"));
    click("launch-start-go");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1), LONGER);
    expect(new Set(asked.map((a) => a.key)).size).toBe(1);
    expect(started).toHaveLength(1);
  }, 10_000);

  it("a copy that failed starts nothing, says what was left, keeps what was written, and the next press is another one", async () => {
    copies = [{ status: 200, body: { state: "failed", folder: FOLDER, branch: "login-page", local_notes: false, why: "slow" } }, { status: 201, body: MADE }];
    const onLaunched = await ticked();
    click("launch-review");
    type("launch-first-prompt", "fix the login");
    click("launch-confirm");
    const said = (await screen.findByTestId("launch-error")).textContent;
    expect(said).toContain("took too long");
    expect(said).toContain(FOLDER);
    expect(said).toContain("No session was started.");
    expect(started).toEqual([]);
    expect((screen.getByTestId("launch-first-prompt") as HTMLTextAreaElement).value).toBe("fix the login");
    click("launch-confirm");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(new Set(asked.map((a) => a.key)).size).toBe(2);
  });

  it("a session that did not start leaves the copy, and the next press starts in that one", async () => {
    launch = { status: 429, body: { type: "urn:kb:errors:terminal-cap", title: "Too many", detail: "all are in use" } };
    const onLaunched = await ticked();
    click("launch-start-go");
    expect((await screen.findByTestId("launch-error")).textContent).toContain("The copy login-page was made");
    expect(screen.getByTestId("launch-copy-line").textContent).toBe("The copy login-page is there. The session starts in it.");
    launch = { status: 200, body: { id: "t9" } };
    click("launch-start-go");
    await waitFor(() => expect(onLaunched).toHaveBeenCalledTimes(1));
    expect(new Set(asked.map((a) => a.key)).size).toBe(1);
    expect(started.map((s) => s.cwd)).toEqual([FOLDER, FOLDER]);
  });
});

describe("the words", () => {
  it("say what is not known", () => {
    expect(planLine({ state: "ready", name: "a" })).toBe("New copy a, from the project as it is now.");
    expect(leftBehind({ ...READY, changed: 0 }, "/w/garden")).toBeNull();
    expect(leftBehind({ ...READY, changed: 1 }, "/w/garden/web")).toBe("1 changed file here will not be in the copy.");
    expect(leftBehind(READY, FOLDER)).toBe("4 changed files in the main folder will not be in the copy.");
    expect(leftBehind({ ...READY, changed: undefined }, "/w/garden")).toBe("Changes that are not committed will not be in the copy.");
    expect(copyRefusal(new TypeError("x"))).toContain("makes no second copy");
    expect(copyRefusal(new CopyFailed({ state: "failed", local_notes: false, why: "later" }))).toContain("git gave an error");
  });

  it("tell the agent of the one file that came along only when it did", () => {
    expect(copyNote(MADE)).toContain("CLAUDE.local.md");
    expect(copyNote({ ...MADE, local_notes: false })).not.toContain("CLAUDE.local.md");
    expect(withNote("  ", MADE)).toBe(copyNote(MADE));
    expect(copyNote(MADE)).toMatch(/Ports and databases are shared/);
    expect(copyNote(MADE)).toContain("not committed are not here either");
  });
});
