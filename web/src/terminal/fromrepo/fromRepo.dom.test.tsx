// @vitest-environment jsdom
//
// "From a repository" in the launcher: an address, or one of the person's own; the clone is followed, stopped and
// tried again; one press is one clone; and the message goes to the page that writes it.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { loadMadeProjects } from "../../api/prefs";
import { setFullscreenHarnesses, setTermsLimit, TermsApiError } from "../../api/terms";
import { dropFocusIntent } from "../focusIntent";
import { resetFirstPromptStash } from "../hub/firstPromptStash";
import { LaunchDialog } from "../hub/LaunchDialog";
import { mkTerm } from "../hub/switchTestKit";
import { TAKE_AGAIN_MS, useFirstPrompt } from "../split/useFirstPrompt";
import { mkProject, mkStarts } from "../starts/startsTestKit";
import { CloneNews } from "./CloneCard";
import { cloneLine, isLargeRepo, lookIssue, mayBeSmaller, noQuestion, offeredRepos, repoRefusal, withoutPassword } from "./cloneWords";
import { setClonesCount } from "./clonesCount";
import type { TermClone, TermCloneLook } from "./clonesApi";

const READY: TermCloneLook = { state: "ready", label: "acme/garden", name: "garden", folder: "/w/garden" };
const MINE = { state: "ready", repos: [{ name: "acme/garden", private: true, kib: 400 }, { name: "acme/films", private: false, kib: 900_000 }] };
const making = (o: Partial<TermClone> = {}): TermClone => ({
  key: "k1",
  state: "making",
  label: "acme/garden",
  address: "https://github.com/acme/garden",
  harness: "claude",
  folder: "/w/garden",
  latest: false,
  modules: false,
  large: false,
  waits: true,
  message: false,
  ...o,
});

type Body = Record<string, unknown>;
let look: (ask: Body) => TermCloneLook;
/** The answers to the requests that begin one, in turn; the last one stays. */
let begins: ("lost" | { status: number; body: unknown })[];
let clones: TermClone[];
let onAct: (key: string, act: Body) => TermClone;
let looks: Body[];
let begun: Body[];
let acts: Body[];
let messages: Body[];
let message: (ask: Body) => unknown;
let others: string[];

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  look = () => READY;
  begins = [{ status: 202, body: making() }];
  clones = [making({ step: "getting", percent: 45, bytes: 13_107_200 })];
  onAct = () => making();
  message = () => ({ text: "Read the README." });
  [looks, begun, acts, messages, others] = [[], [], [], [], []];
  localStorage.clear();
  setFullscreenHarnesses([]);
  setTermsLimit(null);
  setClonesCount(0);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
      if (init?.method === "POST") {
        const body = JSON.parse(String(init.body)) as Body;
        if (url === "/api/term-clones/look") {
          looks.push(body);
          return json(200, look(body));
        }
        if (url === "/api/term-clones") {
          begun.push(body);
          const reply = begins.length > 1 ? begins.shift()! : begins[0];
          if (reply === "lost") throw new TypeError("network");
          return json(reply.status, reply.body);
        }
        if (url.startsWith("/api/term-clones/")) {
          acts.push({ key: url.split("/").pop(), ...body });
          return json(200, onAct(url.split("/").pop()!, body));
        }
        if (url.endsWith("/first-message")) {
          messages.push(body);
          return json(200, message(body));
        }
        others.push(url);
        return json(200, { id: "t9" });
      }
      if (url === "/api/term-clones/mine") return json(200, MINE);
      if (url === "/api/term-clones") return json(200, { clones });
      if (url === "/api/term-starts") return json(200, mkStarts([mkProject("kitchen")]));
      if (url === "/api/term-launches") return json(200, { rev: 1, items: [] });
      if (url === "/api/terms") return json(200, { terms: [] });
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
const text = (testid: string) => screen.getByTestId(testid).textContent;
const LONGER = { timeout: 6_000 };

const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });

async function form() {
  const onLaunched = vi.fn();
  render(
    <QueryClientProvider client={client()}>
      <MemoryRouter>
        <LaunchDialog open admitted onClose={vi.fn()} onLaunched={onLaunched} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  fireEvent.click(await screen.findByTestId("launch-start-new"));
  click("launch-from-repo");
  return onLaunched;
}

/** The check, for the address `acme/garden`. */
async function check() {
  const onLaunched = await form();
  type("launch-repo-address", "https://github.com/acme/garden");
  await waitFor(() => expect(text("launch-repo-folder")).toContain("/w/garden"));
  click("launch-review");
  return onLaunched;
}

describe("the form", () => {
  it("offers the person's own by typing, says where it goes, and fetches nothing yet", async () => {
    await form();
    await waitFor(() => expect(screen.getAllByTestId("launch-repo-pick")).toHaveLength(2));
    type("launch-repo-address", "gard");
    expect(screen.getAllByTestId("launch-repo-pick").map((b) => b.textContent)).toEqual(["acme/garden private"]);
    click("launch-repo-pick");
    expect(screen.queryByTestId("launch-repo-mine")).toBeNull();
    await waitFor(() => expect(text("launch-repo-folder")).toBe("New folder: /w/garden"));
    expect(looks.at(-1)).toEqual({ address: "acme/garden", parent: "/w" });
    expect(screen.queryByTestId("launch-repo-latest")).toBeNull();
    // A large one: the smaller way is offered before anything comes.
    type("launch-repo-address", "acme/films");
    expect(screen.getByTestId("launch-repo-latest")).toBeTruthy();
    expect([begun, others]).toEqual([[], []]);
  });

  it("takes a password out of an address before anything is sent", async () => {
    await form();
    type("launch-repo-address", "https://me:secret@github.com/acme/garden");
    expect((screen.getByTestId("launch-repo-address") as HTMLInputElement).value).toBe("https://github.com/acme/garden");
    expect(text("launch-repo-password")).toContain("taken out");
    await waitFor(() => expect(looks).toHaveLength(1));
    expect(JSON.stringify(looks)).not.toContain("secret");
  });

  it("says a taken name at once, and opens the folder that is a clone of it already", async () => {
    look = () => ({ ...READY, name: "garden-2", folder: "/w/garden-2", taken: "garden", there: "/w/garden" });
    await form();
    type("launch-repo-address", "acme/garden");
    expect((await screen.findByTestId("launch-repo-taken")).textContent).toContain("garden-2");
    click("launch-repo-open");
    expect((screen.getByTestId("launch-cwd") as HTMLInputElement).value).toBe("/w/garden");
    expect(begun).toEqual([]);
  });

  it("says what is wrong with an address, and Next goes no further", async () => {
    look = () => ({ state: "bad-address" });
    await form();
    click("launch-review");
    expect(text("launch-repo-issue")).toContain("Type the address");
    type("launch-repo-address", "garden");
    await waitFor(() => expect(text("launch-repo-issue")).toContain("no address of a repository"));
    click("launch-review");
    expect(screen.queryByTestId("launch-confirm")).toBeNull();
  });
});

describe("the clone", () => {
  it("says before the press when the tool asks nothing about the new folder", async () => {
    await form();
    type("launch-repo-address", "https://github.com/acme/garden");
    await waitFor(() => expect(text("launch-repo-folder")).toContain("/w/garden"));
    click("launch-harness-omp");
    click("launch-review");
    expect(text("launch-confirm-trust")).toContain("omp does not ask whether you trust this repository");
    expect(begun).toEqual([]);
    expect([noQuestion("claude"), noQuestion("codex")]).toEqual([null, null]);
  });

  it("is followed, and leads to its session when that has started", async () => {
    const onLaunched = await check();
    expect(text("launch-confirm-repo")).toContain("acme/garden");
    type("launch-first-prompt", "Read the README.");
    click("launch-confirm");
    await waitFor(() => expect(text("clone-line")).toBe("Fetching it, 45%, 13 MB so far"), LONGER);
    expect(begun).toEqual([
      {
        key: expect.stringMatching(/^[0-9a-f]{32}$/),
        address: "https://github.com/acme/garden",
        parent: "/w",
        name: "garden",
        latest: false,
        modules: false,
        launch: { harness: expect.any(String) },
        message: "Read the README.",
      },
    ]);
    clones = [making({ state: "made", waits: false, term: "t9" })];
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "claude"), LONGER);
    expect(onLaunched).toHaveBeenCalledTimes(1);
    expect(loadMadeProjects().map((m) => m.cwd)).toEqual(["/w/garden"]);
    // The host starts it: this page asked for no terminal.
    expect(others).toEqual([]);
  }, 10_000);

  it("pressed again after a lost answer, or one refused on the way, is the same one", async () => {
    const refused = { type: "urn:kb:errors:unauthorized", title: "Unauthorized", detail: "sign in again" };
    begins = ["lost", { status: 401, body: refused }, { status: 202, body: making() }];
    await check();
    click("launch-confirm");
    expect((await screen.findByTestId("launch-error")).textContent).toContain("does not fetch it twice");
    click("launch-confirm");
    await waitFor(() => expect(begun).toHaveLength(2));
    await waitFor(() => expect(text("launch-error")).not.toContain("does not fetch it twice"));
    click("launch-confirm");
    await screen.findByTestId("clone-card");
    expect(begun).toHaveLength(3);
    expect(begun[1]).toEqual(begun[0]);
    expect(begun[2]).toEqual(begun[0]);
  });

  it("can be stopped, tried again as the latest version alone, and put away", async () => {
    await check();
    click("launch-confirm");
    await screen.findByTestId("clone-stop");
    const stopped = making({ state: "failed", why: "stopped", large: true, waits: false });
    clones = [stopped];
    onAct = () => stopped;
    click("clone-stop");
    await waitFor(() => expect(text("clone-line")).toBe("Stopped. Nothing of it was left."));
    const second = making({ key: "k2", latest: true });
    clones = [second];
    onAct = () => second;
    click("clone-latest");
    await waitFor(() => expect(screen.getByTestId("clone-card").dataset.state).toBe("making"));
    expect(acts.map((a) => a.do)).toEqual(["stop", "again"]);
    expect(acts[1]).toEqual({ key: "k1", do: "again", new_key: expect.stringMatching(/^[0-9a-f]{32}$/), latest: true });
  });
});

describe("on the Terminals page", () => {
  const page = () =>
    render(
      <QueryClientProvider client={client()}>
        <CloneNews />
      </QueryClientProvider>,
    );

  it("nothing is asked while there is none", async () => {
    page();
    await act(async () => undefined);
    expect(fetch).not.toHaveBeenCalled();
    expect(screen.queryByTestId("clone-news")).toBeNull();
  });

  it("one that failed is found again, says why and what stayed", async () => {
    clones = [making({ state: "failed", why: "no-key", left: "/w/.kb-clone-k1", waits: false }), making({ key: "k3", state: "made", term: "t1", waits: false })];
    setClonesCount(1);
    page();
    const line = (await screen.findByTestId("clone-line")).textContent;
    expect(line).toContain("The server took no key of this machine.");
    expect(line).toContain("/w/.kb-clone-k1");
    click("clone-close");
    await waitFor(() => expect(screen.queryByTestId("clone-news")).toBeNull());
    expect(acts).toEqual([{ key: "k1", do: "seen" }]);
  });
});

describe("the first message of a project that started by itself", () => {
  const row = mkTerm("t1", { session_id: null, first_message: true });
  const visit = () => renderHook(() => useFirstPrompt("t1", row, vi.fn()));

  it("is shown by the page and taken when it is written", async () => {
    const { result } = visit();
    await waitFor(() => expect(result.current.waiting?.text).toBe("Read the README."));
    expect(messages.map((m) => m.take)).toEqual([false]);
    act(() => result.current.waiting?.now());
    await waitFor(() => expect(result.current.text).toBe("Read the README."));
    expect(result.current.waiting).toBeNull();
    expect(messages.map((m) => m.take)).toEqual([false, true]);
    expect(new Set(messages.map((m) => m.page)).size).toBe(1);
    // The list this page has still names it: another visit writes nothing twice.
    cleanup();
    const second = visit();
    await act(async () => undefined);
    expect(messages).toHaveLength(2);
    expect(second.result.current).toEqual({ text: undefined, waiting: null });
  });

  it("is asked for again after an answer that was lost", async () => {
    let lost = true;
    message = () => {
      if (lost) throw new TypeError("network");
      return { text: "Read the README." };
    };
    const { result } = visit();
    await waitFor(() => expect(messages).toHaveLength(1));
    lost = false;
    await waitFor(() => expect(result.current.waiting?.text).toBe("Read the README."), { timeout: TAKE_AGAIN_MS + 4_000 });
  }, 15_000);

  it("is written by one page alone", async () => {
    message = ({ take }) => (take === true ? {} : { text: "Read the README." });
    const { result } = visit();
    await waitFor(() => expect(result.current.waiting).not.toBeNull());
    act(() => result.current.waiting?.now());
    await waitFor(() => expect(result.current.waiting).toBeNull());
    expect(result.current.text).toBeUndefined();
  });
});

describe("the words", () => {
  it("find a password only where one can stand", () => {
    expect(withoutPassword("https://x@h.org/a/b")).toEqual({ text: "https://h.org/a/b", had: true });
    for (const same of ["git@github.com:a/b", "https://h.org/a/b@2", "a/b"]) expect(withoutPassword(same)).toEqual({ text: same, had: false });
  });

  it("offer the person's own only for a part of a name", () => {
    expect(offeredRepos(MINE.repos, "ACME").map((r) => r.name)).toEqual(["acme/garden", "acme/films"]);
    expect(offeredRepos(MINE.repos, "acme/films")).toEqual([]);
    expect(offeredRepos(MINE.repos, "https:")).toEqual([]);
    expect([isLargeRepo(MINE.repos, "acme/films"), isLargeRepo(MINE.repos, "acme/garden")]).toEqual([true, false]);
  });

  it("say how far it is and why not", () => {
    expect(cloneLine(making())).toBe("Asking for it");
    expect(cloneLine(making({ step: "writing", percent: 7 }))).toBe("Writing the files, 7%");
    expect(cloneLine(making({ state: "made" }))).toContain("Claude Code starts now");
    expect(cloneLine(making({ state: "made", waits: false, not_started: "Too many" }))).toContain("did not start: Too many");
    expect(cloneLine(making({ state: "failed", why: "later" }))).toContain("git gave an error");
    expect(mayBeSmaller(making({ large: true }))).toBe(true);
    expect(mayBeSmaller(making({ large: true, latest: true }))).toBe(false);
    expect(lookIssue(READY)).toBeNull();
    expect(repoRefusal(new TermsApiError(409, "urn:kb:errors:terminal-runner-too-old", "x"))).toContain("must be updated");
    expect(repoRefusal(new TypeError("x"))).toContain("does not fetch it twice");
  });
});
