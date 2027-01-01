// @vitest-environment jsdom
//
// HUBLAUNCH - the launcher dialog: nothing is POSTed before the confirm click,
// prefill derives harness + cwd from the fetched row only, the confirm shows
// the exact target, cwd validation agrees with the server rule, any session can
// be gone on with, and the layout follows the phone predicate.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { LaunchDialog, type LaunchDialogProps } from "./LaunchDialog";
import { dropFocusIntent } from "../focusIntent";
import { LiveTerminal } from "../focusTestKit";
import { toast } from "../../lib/toast";
import { setFullscreenHarnesses } from "../../api/terms";
import { resetFirstPromptStash, takeFirstPrompt } from "./firstPromptStash";
import { mkTerm } from "./switchTestKit";
import { seedStarts } from "../starts/startsTestKit";
import {
  loadLastTermHarness,
  loadRecentTermCwds,
  saveLastTermHarness,
  saveRecentTermCwd,
} from "../../api/prefs";

type Call = { method: string; url: string; body: Record<string, unknown> | null };
let calls: Call[];
let launchReply: { status: number; body: unknown };
let sessionRows: Record<string, unknown>[];
let resumeRows: Record<string, unknown>[];
let details: Record<string, { status: number; body: unknown } | "throw">;
let termRows: ({ id: string; cwd: string } & Record<string, unknown>)[];
let groupsReply: unknown[] | null;
/** The groups are answered when this is over. */
let groupsWait: Promise<void> | null = null;
/** Where a session stands; null: nowhere yet. */
let placeReply: object | null | "failed" = null;
let limitFields: Record<string, number>;
let launchRenderersField: string[] | null;
let fullscreenHarnessesField: string[] | null;

const srow = (p: Record<string, unknown> = {}) => ({
  id: "i",
  session_id: "s1",
  harness: "claude",
  cwd: "/w/a",
  started_at: 1_700_000_000,
  display_name: "Fix the thing",
  project_key: "proj",
  ...p,
});

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});

beforeEach(() => {
  resetFirstPromptStash();
  calls = [];
  launchReply = { status: 200, body: { id: "t9" } };
  sessionRows = [];
  resumeRows = [];
  details = {};
  termRows = [];
  groupsReply = null;
  groupsWait = null;
  placeReply = null;
  limitFields = {};
  launchRenderersField = null;
  fullscreenHarnessesField = null;
  setFullscreenHarnesses([]);
  localStorage.clear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      calls.push({ method, url, body: init?.body ? JSON.parse(String(init.body)) : null });
      const json = (status: number, body: unknown) =>
        new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
      if (method === "POST") return json(launchReply.status, launchReply.body);
      if (url.startsWith("/api/groups?session=")) return placeReply === "failed" ? json(502, {}) : json(200, { rev: 1, groups: [], ...(placeReply === null ? {} : { of_session: placeReply }) });
      if (url === "/api/groups" && groupsReply !== null) {
        if (groupsWait !== null) await groupsWait;
        return json(200, { rev: 1, groups: groupsReply });
      }
      if (url.startsWith("/api/terms")) {
        return json(200, {
          terms: termRows,
          ...limitFields,
          ...(launchRenderersField ? { launch_renderers: launchRenderersField } : {}),
          ...(fullscreenHarnessesField ? { fullscreen_harnesses: fullscreenHarnessesField } : {}),
        });
      }
      const m = /^\/api\/sessions\/([^/?]+)$/.exec(url);
      if (m) {
        const d = details[decodeURIComponent(m[1])];
        if (d === "throw") throw new Error("net down");
        if (!d) return json(404, {});
        return json(d.status, d.body);
      }
      if (url.startsWith("/api/sessions")) {
        const q = new URL(url, "http://x").searchParams.get("q");
        return json(200, { sessions: q ? resumeRows : sessionRows.length ? sessionRows : resumeRows });
      }
      return json(404, {});
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

// Without a project to offer: the form, as it is there for a new one (the projects: starts/starts.dom.test.tsx).
function mount(props: Partial<LaunchDialogProps> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  seedStarts(qc);
  const onClose = vi.fn();
  const onLaunched = vi.fn();
  const view = render(
    <QueryClientProvider client={qc}>
      <LaunchDialog open admitted onClose={onClose} onLaunched={onLaunched} {...props} />
    </QueryClientProvider>,
  );
  return { ...view, onClose, onLaunched };
}

const posts = () => calls.filter((c) => c.method === "POST");
const type = (v: string) => fireEvent.change(screen.getByTestId("launch-cwd"), { target: { value: v } });
const review = () => fireEvent.click(screen.getByTestId("launch-review"));
const confirm = () => fireEvent.click(screen.getByTestId("launch-confirm"));

describe("gating and layout", () => {
  it("renders nothing for a non-admitted caller or when closed", () => {
    expect(mount({ admitted: false }).container.innerHTML).toBe("");
    cleanup();
    expect(mount({ open: false }).container.innerHTML).toBe("");
    expect(calls).toHaveLength(0);
  });
  it("desktop renders a native dialog, not a Sheet", () => {
    mount();
    expect(screen.getByTestId("launch-modal").tagName).toBe("DIALOG");
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });
  it("phone renders the shared Sheet", () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: true,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    mount();
    expect(document.querySelector("[data-kb-sheet]")).not.toBeNull();
    expect(screen.queryByTestId("launch-modal")).toBeNull();
    expect(screen.getByTestId("launch-dialog")).toBeTruthy();
  });
  it("server-renders without throwing (node smoke)", () => {
    const qc = new QueryClient();
    const html = renderToString(
      <QueryClientProvider client={qc}>
        <LaunchDialog open admitted onClose={() => {}} onLaunched={() => {}} />
      </QueryClientProvider>,
    );
    expect(html).toContain("kb-launch");
  });
});

describe("the named group it starts in", () => {
  const g = (id: string, name: string) => ({ id, name, created_unix: 1, used_unix: 1, kept: false, heading: true });
  const launch = async (): Promise<Record<string, unknown> | null> => {
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    return posts()[0].body;
  };

  it("a daemon without groups, or with none open: no line, and nothing about it is sent", async () => {
    mount({ group: "g1" });
    await waitFor(() => expect(calls.some((c) => c.url === "/api/groups")).toBe(true));
    expect(screen.queryByTestId("launch-group")).toBeNull();
    expect(await launch()).not.toHaveProperty("group");
  });

  it("a heading's New session fills it in; the confirm says it", async () => {
    groupsReply = [g("g1", "Corpora"), g("g2", "Fonts")];
    mount({ group: "g1" });
    expect(((await screen.findByTestId("launch-group")) as HTMLSelectElement).value).toBe("g1");
    type("/tmp/x");
    review();
    expect(screen.getByTestId("launch-confirm-group").textContent).toBe("Group: Corpora");
    fireEvent.click(screen.getByTestId("launch-back"));
    expect(await launch()).toMatchObject({ group: "g1" });
  });

  it("without one nothing is chosen; one that is chosen is sent, and None takes it away", async () => {
    groupsReply = [g("g1", "Corpora")];
    mount();
    const line = (await screen.findByTestId("launch-group")) as HTMLSelectElement;
    expect(line.value).toBe("");
    fireEvent.change(line, { target: { value: "g1" } });
    fireEvent.change(line, { target: { value: "" } });
    expect(await launch()).not.toHaveProperty("group");
  });

  it("in a group's window a new one starts there, and nothing starts before the groups are read", async () => {
    groupsReply = [g("g1", "Corpora"), g("g2", "Fonts")];
    let answer = () => {};
    groupsWait = new Promise((r) => (answer = r));
    mount({ joins: "g1" });
    expect(screen.getByTestId("launch-starts-loading")).toBeTruthy();
    expect(screen.queryByTestId("launch-new-form")).toBeNull();
    answer();
    expect(((await screen.findByTestId("launch-group")) as HTMLSelectElement).value).toBe("g1");
    expect(await launch()).toMatchObject({ group: "g1" });
  });

  it("the window decides, not the group of the terminal the button stood beside", async () => {
    groupsReply = [g("g1", "Corpora"), g("g2", "Fonts")];
    termRows = [{ ...mkTerm("t1", { cwd: "/w/a" }), group: "g2", group_name: "Fonts" }];
    mount({ joins: "g1", first: { term: "t1" } });
    await waitFor(() => expect((screen.getByTestId("launch-group") as HTMLSelectElement).value).toBe("g1"));
  });

  it("another group or none can still be chosen there", async () => {
    groupsReply = [g("g1", "Corpora")];
    mount({ joins: "g1" });
    fireEvent.change(await screen.findByTestId("launch-group"), { target: { value: "" } });
    expect(await launch()).not.toHaveProperty("group");
  });

  it("a group that is closed or unknown is not sent", async () => {
    groupsReply = [{ ...g("g1", "Corpora"), closed_unix: 5 }];
    mount({ joins: "g1" });
    await screen.findByTestId("launch-new-form");
    expect(await launch()).not.toHaveProperty("group");
  });

  describe("a session that goes on, in a group's window", () => {
    const goOn = async (): Promise<{ named: string | null; body: Record<string, unknown> | null }> => {
      groupsReply = [g("g1", "Corpora")];
      details.s1 = { status: 200, body: srow({ cwd: "/p/x" }) };
      mount({ joins: "g1", prefill: { resumeSid: "s1" } });
      await waitFor(() => expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(false));
      review();
      await waitFor(() => expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(false));
      const named = screen.queryByTestId("launch-confirm-group")?.textContent ?? null;
      confirm();
      await waitFor(() => expect(posts()).toHaveLength(1));
      return { named, body: posts()[0].body };
    };

    it("joins when it never had a place, and that is said before it starts", async () => {
      const { named, body } = await goOn();
      expect(named).toBe("Group: Corpora");
      expect(body).toMatchObject({ handoff_from: "s1", group: "g1" });
    });

    it.each([
      ["in another group", { group: "g7", name: "Fonts", by: "you", at_unix: 1 }],
      ["by project, chosen by him", { group: null, by: "you", at_unix: 1 }],
      ["not known, because the read failed", "failed" as const],
    ])("keeps its place: %s", async (_what, at) => {
      placeReply = at;
      const { named, body } = await goOn();
      expect(named).toBeNull();
      expect(body).toMatchObject({ handoff_from: "s1" });
      expect(body).not.toHaveProperty("group");
    });
  });

  it("New session of a terminal starts in that terminal's group", async () => {
    groupsReply = [g("g1", "Corpora")];
    termRows = [{ ...mkTerm("t1", { cwd: "/w/a" }), group: "g1", group_name: "Corpora" }];
    mount({ first: { term: "t1" } });
    await waitFor(() => expect((screen.getByTestId("launch-group") as HTMLSelectElement).value).toBe("g1"));
    expect(await launch()).toMatchObject({ group: "g1" });
  });
});

describe("nothing is sent before the Launch click", () => {
  it("counts zero POSTs through open, typing, harness change, Enter, the older sessions and review; one after Launch; a double click is still one", async () => {
    mount();
    expect(posts()).toHaveLength(0);
    type("/tmp/x");
    fireEvent.click(screen.getByTestId("launch-harness-codex"));
    fireEvent.submit(screen.getByTestId("launch-new-form")); // Enter in the cwd field
    expect(screen.getByTestId("launch-confirm-view")).toBeTruthy();
    expect(posts()).toHaveLength(0);
    fireEvent.click(screen.getByTestId("launch-back"));
    fireEvent.click(screen.getByTestId("launch-start-older"));
    fireEvent.click(screen.getByTestId("launch-past-back"));
    expect(posts()).toHaveLength(0);
    type("/tmp/x");
    review();
    expect(posts()).toHaveLength(0);
    confirm();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "codex", cwd: "/tmp/x" });
  });

  it("on success remembers the choice, reports the term and closes", async () => {
    const { onLaunched, onClose } = mount();
    type("/tmp/x");
    fireEvent.click(screen.getByTestId("launch-harness-grok"));
    review();
    confirm();
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", "grok"));
    expect(onClose).toHaveBeenCalled();
    expect(loadLastTermHarness()).toBe("grok");
    expect(loadRecentTermCwds()).toContain("/tmp/x");
  });

  it("a launch failure is said once, as an alert brought into view, and stays on the confirm view", async () => {
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    const err = vi.spyOn(toast, "err").mockImplementation(() => 0);
    const into = vi.fn();
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: into });
    const { onLaunched, onClose } = mount();
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(screen.getByTestId("launch-error")).toBeTruthy());
    Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    expect(screen.getByRole("alert").textContent).toBe("boom: no runner");
    expect(into.mock.contexts).toEqual([screen.getByTestId("launch-error")]);
    expect(err).not.toHaveBeenCalled();
    expect(screen.getByTestId("launch-confirm-view")).toBeTruthy();
    expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(false);
    expect(onLaunched).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("Cancel aborts the in-flight request and does not report a launch", async () => {
    let signal: AbortSignal | undefined;
    vi.stubGlobal(
      "fetch",
      vi.fn((_input: string | URL, init?: RequestInit) => {
        if ((init?.method ?? "GET") === "POST") {
          signal = init?.signal ?? undefined;
          return new Promise<Response>(() => {});
        }
        return Promise.resolve(new Response(JSON.stringify({ terms: [], sessions: [] }), { status: 200 }));
      }),
    );
    const { onLaunched, onClose } = mount();
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(signal).toBeDefined());
    fireEvent.click(screen.getByTestId("launch-close"));
    expect(signal?.aborted).toBe(true);
    expect(onClose).toHaveBeenCalled();
    expect(onLaunched).not.toHaveBeenCalled();
  });
});

describe("the model of a new terminal", () => {
  const model = (v: string) => fireEvent.change(screen.getByTestId("launch-model"), { target: { value: v } });
  it("is named before the launch, goes with it, and belongs to the tool it was typed for", async () => {
    mount();
    type("/work");
    fireEvent.click(screen.getByTestId("launch-harness-omp"));
    model(" gpt-6-luna ");
    fireEvent.click(screen.getByTestId("launch-harness-claude"));
    expect((screen.getByTestId("launch-model") as HTMLInputElement).value).toBe("");
    fireEvent.click(screen.getByTestId("launch-harness-omp"));
    review();
    expect(screen.getByTestId("launch-confirm-model").textContent).toBe("Model: gpt-6-luna");
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "omp", cwd: "/work", model: "gpt-6-luna" });
  });
  it("is one name; and there is no field for a tool that takes none", () => {
    mount();
    type("/work");
    model("--dangerous");
    review();
    expect(screen.queryByTestId("launch-confirm-view")).toBeNull();
    expect(screen.getByTestId("launch-model-issue").textContent).toContain("one name");
    fireEvent.click(screen.getByTestId("launch-harness-opencode"));
    expect(screen.queryByTestId("launch-model")).toBeNull();
  });
});

describe("confirm step", () => {
  it("shows the exact cwd and harness label, and Back returns without a POST", () => {
    mount();
    type("/srv/proj");
    fireEvent.click(screen.getByTestId("launch-harness-opencode"));
    review();
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /srv/proj");
    expect(screen.getByTestId("launch-confirm-harness").textContent).toBe("Harness: OpenCode");
    expect(screen.queryByTestId("launch-confirm-session")).toBeNull();
    fireEvent.click(screen.getByTestId("launch-back"));
    expect(screen.getByTestId("launch-new-form")).toBeTruthy();
    expect(posts()).toHaveLength(0);
  });
});

describe("harness chips", () => {
  it("is a radiogroup, starts on the remembered choice and captions experimental ones", () => {
    saveLastTermHarness("omp");
    mount();
    const group = screen.getByRole("radiogroup");
    expect(group).toBeTruthy();
    const omp = screen.getByTestId("launch-harness-omp");
    expect(omp.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByTestId("launch-harness-opencode").textContent).toContain("(experimental)");
    expect(screen.getByTestId("launch-harness-grok").textContent).toContain("(experimental)");
    expect(screen.getByTestId("launch-harness-claude").textContent).not.toContain("(experimental)");
    fireEvent.click(screen.getByTestId("launch-harness-codex"));
    expect(screen.getByTestId("launch-harness-codex").getAttribute("aria-checked")).toBe("true");
    expect(screen.getByTestId("launch-harness-omp").getAttribute("aria-checked")).toBe("false");
  });
});

describe("cwd validation parity with the server rule", () => {
  const cases: [string, string, boolean][] = [
    ["empty", "", false],
    ["512 bytes", "/" + "a".repeat(511), true],
    ["513 bytes", "/" + "a".repeat(512), false],
    ["511 bytes, multibyte", "/" + "é".repeat(255), true],
    ["513 bytes, multibyte", "/" + "é".repeat(256), false],
    ["NUL", "/a\u0000b", false],
    ["unit separator", "/a\u001fb", false],
    ["DEL", "/a\u007fb", false],
    ["NEL (C1)", "/a\u0085b", false],
    ["relative", "relative/dir", false],
    ["root", "/", true],
  ];
  it.each(cases)("%s", (_n, value, ok) => {
    mount();
    type(value);
    review();
    expect(screen.queryByTestId("launch-confirm-view") !== null).toBe(ok);
    if (!ok) expect(screen.getByRole("alert")).toBeTruthy();
    expect(posts()).toHaveLength(0);
  });
  it("trims surrounding spaces and sends the trimmed cwd", async () => {
    mount();
    type("  /tmp/x  ");
    review();
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /tmp/x");
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(Object.keys(posts()[0].body ?? {}).sort()).toEqual(["cwd", "harness"]);
    expect(posts()[0].body?.cwd).toBe("/tmp/x");
  });
});

describe("suggestions", () => {
  it("merges recent, session (grouped by project) and live-term cwds, dropping invalid ones, with only sessions, terms, the saved launches, the named groups and the plan limits fetched", async () => {
    saveRecentTermCwd("bad-relative");
    saveRecentTermCwd("/recent");
    sessionRows = [
      srow({ session_id: "a", cwd: "/old", started_at: 1, project_key: "p" }),
      srow({ session_id: "b", cwd: "/new", started_at: 9, project_key: "p" }),
      srow({ session_id: "c", cwd: "rel", started_at: 99, project_key: "q" }),
    ];
    termRows = [{ id: "t-live", cwd: "/live" }, { id: "t-new", cwd: "/new" }];
    mount();
    const folders = () => [...document.getElementById(screen.getByTestId("launch-cwd").getAttribute("list")!)!.querySelectorAll("option")];
    await waitFor(() => expect(folders().map((o) => o.getAttribute("value"))).toEqual(["/recent", "/new", "/live"]));
    const opt = folders().find((o) => o.getAttribute("value") === "/new");
    expect(opt?.getAttribute("label")).toBe("p");
    for (const c of calls) expect(c.url).toMatch(/^\/api\/(sessions|terms|term-launches|groups|usage-limits)\b/);
    expect(posts()).toHaveLength(0);
  });
});

describe("older sessions", () => {
  it("offers every row with a usable id, then confirms the row's own harness and cwd and sends its session", async () => {
    resumeRows = [
      srow({ session_id: "ok-claude", harness: "claude", cwd: "/r/claude", display_name: "Claude one" }),
      srow({ session_id: "ok-codex", harness: "codex", cwd: "/r/codex", display_name: "Codex one" }),
      srow({ session_id: "ok-omp", harness: "omp" }),
      srow({ session_id: "ok-oc", harness: "opencode" }),
      srow({ session_id: "ok-grok", harness: "grok" }),
      srow({ session_id: "k", harness: "kimi" }),
      srow({ session_id: "nocwd", cwd: undefined }),
      srow({ session_id: "rel", cwd: "rel/dir" }),
      srow({ session_id: "-bad" }),
    ];
    mount();
    fireEvent.click(screen.getByTestId("launch-start-older"));
    await waitFor(() => expect(screen.getAllByTestId("launch-resume-row").length).toBe(8));
    expect(screen.getAllByTestId("launch-resume-row").map((b) => b.getAttribute("data-sid"))).toEqual([
      "ok-claude",
      "ok-codex",
      "ok-omp",
      "ok-oc",
      "ok-grok",
      "k",
      "nocwd",
      "rel",
    ]);
    expect(posts()).toHaveLength(0);
    fireEvent.click(screen.getAllByTestId("launch-resume-row")[1]);
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /r/codex");
    expect(screen.getByTestId("launch-confirm-harness").textContent).toBe("Harness: Codex");
    expect(screen.getByTestId("launch-confirm-session").textContent).toBe(
      "Resuming session: Codex one (ok-codex)",
    );
    expect(posts()).toHaveLength(0);
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "codex", cwd: "/r/codex", resume_sid: "ok-codex" });
  });

  it("a row without a folder is asked for one before the confirm; Back returns to the list", async () => {
    resumeRows = [srow({ session_id: "nocwd", harness: "omp", cwd: undefined, project_slug: "alpha" })];
    termRows = [{ id: "t1", cwd: "/srv/alpha" }];
    mount();
    fireEvent.click(screen.getByTestId("launch-start-older"));
    fireEvent.click(await screen.findByTestId("launch-resume-row"));
    expect(screen.queryByTestId("launch-confirm-view")).toBeNull();
    fireEvent.click(screen.getByTestId("launch-resume-back"));
    fireEvent.click(screen.getByTestId("launch-resume-row"));
    // The one a terminal of the same project runs in is proposed.
    await waitFor(() => expect((screen.getByTestId("launch-cwd") as HTMLInputElement).value).toBe("/srv/alpha"));
    type("alpha");
    review();
    expect(screen.getByTestId("launch-cwd-error")).toBeTruthy();
    type("/srv/beta");
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "omp", cwd: "/srv/beta", handoff_from: "nocwd" });
  });

  it("opens at the past sessions when asked to", async () => {
    resumeRows = [srow()];
    mount({ past: true });
    expect(await screen.findByTestId("launch-resume-row")).toBeTruthy();
  });

  it("debounces the search and queries with q", async () => {
    resumeRows = [srow({ session_id: "hit" })];
    mount();
    fireEvent.click(screen.getByTestId("launch-start-older"));
    fireEvent.change(screen.getByTestId("launch-resume-search"), { target: { value: "needle" } });
    expect(calls.some((c) => c.url.includes("q=needle"))).toBe(false);
    await waitFor(() => expect(calls.some((c) => c.url.includes("q=needle") && c.url.includes("limit=20"))).toBe(true));
  });
});

describe("prefill", () => {
  const detail = (p: Record<string, unknown> = {}) => ({
    status: 200,
    body: srow({ session_id: "sid1", harness: "codex", cwd: "/p/x", display_name: "Fix it", ...p }),
  });

  it("derives harness and cwd from the fetched row, not the defaults or the last choice", async () => {
    saveLastTermHarness("omp");
    details.sid1 = detail();
    // Extra props a caller might smuggle in are ignored by construction.
    const smuggled = { resumeSid: "sid1", harness: "grok", cwd: "/evil" } as unknown as { resumeSid: string };
    mount({ prefill: smuggled });
    expect(screen.getByTestId("launch-prefill-loading")).toBeTruthy();
    expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(true);
    await waitFor(() => expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(false));
    expect(posts()).toHaveLength(0);
    review();
    expect(screen.getByTestId("launch-confirm-cwd").textContent).toBe("Directory: /p/x");
    expect(screen.getByTestId("launch-confirm-harness").textContent).toBe("Harness: Codex");
    expect(screen.getByTestId("launch-confirm-session").textContent).toContain("(sid1)");
    expect(posts()).toHaveLength(0);
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "codex", cwd: "/p/x", resume_sid: "sid1" });
  });

  it.each([
    ["unknown sid (404)", undefined],
    ["fetch error", "throw" as const],
  ])("%s shows an alert and offers no launch path", async (_n, d) => {
    if (d) details.sid1 = d;
    mount({ prefill: { resumeSid: "sid1" } });
    await waitFor(() => expect(screen.getByTestId("launch-prefill-error")).toBeTruthy());
    expect(screen.getByRole("alert")).toBeTruthy();
    const btn = screen.getByTestId("launch-review") as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    fireEvent.click(btn);
    expect(screen.queryByTestId("launch-confirm-view")).toBeNull();
    expect(screen.queryByTestId("launch-confirm")).toBeNull();
    expect(posts()).toHaveLength(0);
  });
});

describe("a session that lacks something", () => {
  const detail = (p: Record<string, unknown> = {}) => ({
    status: 200,
    body: srow({ session_id: "sid1", harness: "codex", cwd: "/p/x", display_name: "Fix it", ...p }),
  });
  const cwdNow = () => (screen.getByTestId("launch-cwd") as HTMLInputElement).value;
  const open = async (): Promise<void> => {
    mount({ prefill: { resumeSid: "sid1" } });
    await screen.findByTestId("launch-cwd");
  };

  it.each([
    ["outside", "It runs outside kb now.", "It still runs outside kb."],
    ["inside", "It runs in one of your terminals now.", "It still runs in one of your terminals."],
  ] as const)("one that runs %s says so before a second copy starts", async (where, words, still) => {
    details.sid1 = detail();
    // "Go on here anyway" on its page.
    mount({ prefill: { resumeSid: "sid1", anyway: true }, busy: new Map([["sid1", where]]) });
    expect((await screen.findByTestId("launch-runs-elsewhere")).textContent).toBe(
      `${words} Two copies of one session could then work at the same time.`,
    );
    cleanup();
    mount({ prefill: { resumeSid: "sid1" }, busy: new Map([["sid1", where]]) });
    expect((await screen.findByTestId("launch-runs-elsewhere")).textContent).toBe(`${still} End it there first.`);
    cleanup();
    mount({ prefill: { resumeSid: "sid1" }, busy: new Map([["other", where]]) });
    await screen.findByTestId("launch-cwd");
    expect(screen.queryByTestId("launch-runs-elsewhere")).toBeNull();
  });

  it.each([true, false])("only what was asked for as a second copy is sent as one (%s)", async (anyway) => {
    details.sid1 = detail();
    mount({ prefill: { resumeSid: "sid1", anyway }, busy: new Map([["sid1", "outside"]]) });
    await screen.findByTestId("launch-runs-elsewhere");
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body?.second_copy).toBe(anyway ? true : undefined);
  });

  it("a page that did not know that it runs shows the sentence of the daemon alone", async () => {
    details.sid1 = detail();
    const said = "It still runs outside kb. End it there first.";
    launchReply = { status: 409, body: { type: "urn:kb:errors:session-running", title: "Session Running", detail: said, reason: "outside" } };
    await open();
    review();
    confirm();
    expect((await screen.findByTestId("launch-error")).textContent).toBe(said);
  });

  it("another tool that takes it over starts a session of its own", async () => {
    details.sid1 = detail();
    mount({ prefill: { resumeSid: "sid1" }, busy: new Map([["sid1", "outside"]]) });
    await screen.findByTestId("launch-runs-elsewhere");
    fireEvent.click(screen.getByTestId("launch-harness-claude"));
    expect(screen.queryByTestId("launch-runs-elsewhere")).toBeNull();
  });

  it("one of a tool that is not here any more goes on in Claude Code or omp, from kb's copy", async () => {
    details.sid1 = detail({ harness: "kimi" });
    await open();
    expect(screen.getAllByRole("radio").map((c) => c.getAttribute("data-testid"))).toEqual(["launch-harness-claude", "launch-harness-omp"]);
    fireEvent.click(screen.getByTestId("launch-harness-omp"));
    expect(screen.getByTestId("launch-resume-how").textContent).toContain("A new session in omp");
    review();
    expect(screen.getByTestId("launch-confirm-harness").textContent).toBe("Harness: omp");
    expect(screen.getByTestId("launch-confirm-from").textContent).toBe("Starts from: kb's copy of the kimi session");
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "omp", cwd: "/p/x", handoff_from: "sid1" });
  });

  it("one whose tool lost it can go on in another tool; its own is the usual one", async () => {
    details.sid1 = detail();
    await open();
    expect(screen.getByTestId("launch-harness-codex").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByTestId("launch-harness-claude"));
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/p/x", handoff_from: "sid1" });
  });

  it("a part of a long session goes on as the whole", async () => {
    details["sid1-p02"] = detail({ session_id: "sid1-p02", segment_of: "sid1", harness: "claude" });
    mount({ prefill: { resumeSid: "sid1-p02" } });
    await screen.findByTestId("launch-cwd");
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/p/x", handoff_from: "sid1" });
  });

  it("a folder the runner does not find is said, and the project's own is proposed", async () => {
    details.sid1 = detail({ harness: "claude", cwd: "/tmp/worktree", project_slug: "alpha" });
    termRows = [{ id: "t1", cwd: "/srv/alpha" }];
    launchReply = { status: 502, body: { title: "Runner Refused", detail: "bad-request: cwd is not an existing directory" } };
    await open();
    expect(cwdNow()).toBe("/tmp/worktree");
    review();
    confirm();
    expect((await screen.findByTestId("launch-folder-gone")).textContent).toContain("/tmp/worktree");
    expect(screen.queryByTestId("launch-confirm-view")).toBeNull();
    expect(cwdNow()).toBe("/srv/alpha");
    launchReply = { status: 200, body: { id: "t9" } };
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(2));
    expect(posts()[1].body).toEqual({ harness: "claude", cwd: "/srv/alpha", handoff_from: "sid1" });
  });
});

describe("prefill with a non-token session id", () => {
  it("refuses to resume", async () => {
    details["-sid1"] = { status: 200, body: srow({ session_id: "-sid1", harness: "codex" }) };
    mount({ prefill: { resumeSid: "-sid1" } });
    await waitFor(() => expect(screen.getByTestId("launch-prefill-error")).toBeTruthy());
    expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(true);
    expect(posts()).toHaveLength(0);
  });
});

describe("prefill type contract", () => {
  it("accepts only a resume sid", () => {
    // @ts-expect-error prefill carries nothing but resumeSid
    const bad: NonNullable<LaunchDialogProps["prefill"]> = { resumeSid: "s", harness: "claude" };
    expect(bad.resumeSid).toBe("s");
  });
});

function pendingPost() {
  const sig: { s?: AbortSignal; n: number } = { n: 0 };
  vi.stubGlobal(
    "fetch",
    vi.fn((_i: string | URL, init?: RequestInit) => {
      if ((init?.method ?? "GET") === "POST") {
        sig.n++;
        sig.s = init?.signal ?? undefined;
        return new Promise<Response>(() => {});
      }
      return Promise.resolve(new Response(JSON.stringify({ terms: [], sessions: [] }), { status: 200 }));
    }),
  );
  return sig;
}

describe("busy guard", () => {
  it("two clicks inside one act (before any re-render) send one POST", async () => {
    const sig = pendingPost();
    mount();
    type("/tmp/x");
    review();
    const btn = screen.getByTestId("launch-confirm");
    act(() => {
      btn.click();
      btn.click();
    });
    await waitFor(() => expect(sig.n).toBeGreaterThan(0));
    expect(sig.n).toBe(1);
  });
});

describe("close paths", () => {
  it("Esc (the dialog cancel event) aborts, closes, and uses the latest onClose", async () => {
    const sig = pendingPost();
    const qc = new QueryClient();
    seedStarts(qc);
    const first = vi.fn();
    const second = vi.fn();
    const ui = (cb: () => void) => (
      <QueryClientProvider client={qc}>
        <LaunchDialog open admitted onClose={cb} onLaunched={vi.fn()} />
      </QueryClientProvider>
    );
    const { rerender } = render(ui(first));
    rerender(ui(second));
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(sig.s).toBeDefined());
    const ev = new Event("cancel", { cancelable: true });
    screen.getByTestId("launch-modal").dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(sig.s?.aborted).toBe(true);
    expect(second).toHaveBeenCalled();
    expect(first).not.toHaveBeenCalled();
  });

  it("unmount aborts the in-flight launch", async () => {
    const sig = pendingPost();
    const { unmount } = mount();
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(sig.s).toBeDefined());
    unmount();
    expect(sig.s?.aborted).toBe(true);
  });

  it("returns focus to the opener on close", () => {
    const opener = document.createElement("button");
    document.body.appendChild(opener);
    opener.focus();
    const { unmount } = mount();
    unmount();
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });

  it("phone Sheet: Cancel aborts the in-flight launch", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: true,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    const sig = pendingPost();
    const { onClose } = mount();
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(sig.s).toBeDefined());
    fireEvent.click(screen.getByTestId("launch-back"));
    expect(sig.s?.aborted).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("prefill server error", () => {
  it("a prefill for a known-missing sid cannot launch", async () => {
    mount({ prefill: { resumeSid: "nope" } });
    await screen.findByTestId("launch-prefill-error");
    expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(true);
    expect(posts()).toHaveLength(0);
  });
});

describe("aria patterns", () => {
  it("harness chips use roving tabindex and arrow keys", () => {
    mount();
    const chips = screen.getAllByRole("radio");
    expect(chips.filter((c) => c.tabIndex === 0)).toHaveLength(1);
    const checked = chips.findIndex((c) => c.getAttribute("aria-checked") === "true");
    fireEvent.keyDown(chips[checked], { key: "ArrowRight" });
    const after = screen.getAllByRole("radio").findIndex((c) => c.getAttribute("aria-checked") === "true");
    expect(after).toBe((checked + 1) % chips.length);
  });

  it("there are no tabs; the older sessions are a named group, and Back has the focus on their button again", async () => {
    mount();
    expect(screen.queryByRole("tab")).toBeNull();
    fireEvent.click(screen.getByTestId("launch-start-older"));
    expect(screen.getByRole("group", { name: "Older sessions" })).toBe(screen.getByTestId("launch-resume-panel"));
    expect(document.activeElement).toBe(screen.getByTestId("launch-resume-search"));
    fireEvent.click(screen.getByTestId("launch-past-back"));
    expect(document.activeElement).toBe(screen.getByTestId("launch-start-older"));
    expect(screen.getByTestId("launch-new-form")).toBeTruthy();
  });
});

describe("prefill error classes (HUBHOST)", () => {
  const detailOk = { status: 200, body: srow({ session_id: "sid1", harness: "codex", cwd: "/p/x" }) };

  it("a 404 reads Unknown session, with no Retry and no launch path", async () => {
    mount({ prefill: { resumeSid: "sid1" } });
    const e = await screen.findByTestId("launch-prefill-error");
    expect(e.textContent).toContain("Unknown session");
    expect(screen.queryByTestId("launch-prefill-retry")).toBeNull();
    expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(true);
  });

  it.each([
    ["a 500", { status: 500, body: {} }],
    ["a network failure", "throw" as const],
  ])("%s is an error with Retry, never Unknown session", async (_n, d) => {
    details.sid1 = d;
    mount({ prefill: { resumeSid: "sid1" } });
    const e = await screen.findByTestId("launch-prefill-error");
    expect(e.textContent).toContain("Could not load that session");
    expect(e.textContent).not.toContain("Unknown session");
    expect(screen.getByTestId("launch-prefill-retry")).toBeTruthy();
    expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(true);
    expect(posts()).toHaveLength(0);
  });

  it("Retry refetches and a recovered server shows the row", async () => {
    details.sid1 = { status: 500, body: {} };
    mount({ prefill: { resumeSid: "sid1" } });
    await screen.findByTestId("launch-prefill-retry");
    const before = calls.filter((c) => c.url === "/api/sessions/sid1").length;
    details.sid1 = detailOk;
    fireEvent.click(screen.getByTestId("launch-prefill-retry"));
    await waitFor(() => expect((screen.getByTestId("launch-review") as HTMLButtonElement).disabled).toBe(false));
    expect(calls.filter((c) => c.url === "/api/sessions/sid1").length).toBe(before + 1);
    expect(screen.queryByTestId("launch-prefill-error")).toBeNull();
    expect(posts()).toHaveLength(0);
  });
});

describe("launch refusals (HUBHOST)", () => {
  it("renders any problem+json refusal by its title and detail, whatever its type, and stays on confirm", async () => {
    launchReply = {
      status: 429,
      body: { type: "urn:example:anything", title: "Too many terminals", detail: "limit is 3" },
    };
    const { onLaunched, onClose } = mount();
    type("/tmp/x");
    review();
    confirm();
    const alert = await screen.findByTestId("launch-error");
    expect(alert.textContent).toBe("Too many terminals: limit is 3");
    expect(screen.getByTestId("launch-confirm-view")).toBeTruthy();
    expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(false);
    expect(onLaunched).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("a bodiless failure keeps the status-line message", async () => {
    launchReply = { status: 503, body: "not json" };
    mount();
    type("/tmp/x");
    review();
    confirm();
    const alert = await screen.findByTestId("launch-error");
    expect(alert.textContent).toMatch(/^503/);
  });
});

describe("phone Sheet detent (HUBHOST)", () => {
  const phone = () =>
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: true,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));

  it("opens at full and a peek request (Arrow down on the handle) never leaves a clipped peek", () => {
    phone();
    mount();
    const sheet = () => document.querySelector("[data-kb-sheet]") as HTMLElement;
    expect(sheet().getAttribute("data-detent")).toBe("full");
    const handle = screen.getByLabelText("Resize");
    fireEvent.keyDown(handle, { key: "ArrowDown" });
    expect(sheet().getAttribute("data-detent")).toBe("full");
    fireEvent.keyDown(handle, { key: "ArrowUp" });
    expect(sheet().getAttribute("data-detent")).toBe("full");
  });

  it("while the keyboard is up the sheet's layer knows the visual viewport and the focused field is brought into view", () => {
    phone();
    const vv = Object.assign(new EventTarget(), { height: 740, offsetTop: 0, scale: 1 });
    vi.stubGlobal("visualViewport", vv);
    vi.stubGlobal("innerHeight", 740);
    const into = vi.fn();
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: into });
    try {
      mount();
      const field = screen.getByTestId("launch-cwd");
      act(() => field.focus());
      const layer = document.getElementById("kb-launch-sheet")!.parentElement!;
      expect(layer.hasAttribute("data-kb-keyboard")).toBe(false);
      expect(into).not.toHaveBeenCalled();
      Object.assign(vv, { height: 440, offsetTop: 30 });
      act(() => void vv.dispatchEvent(new Event("resize")));
      expect(layer.hasAttribute("data-kb-keyboard")).toBe(true);
      expect(layer.style.getPropertyValue("--kb-term-vvh")).toBe("440px");
      expect(layer.style.getPropertyValue("--kb-term-vvt")).toBe("30px");
      expect(into.mock.contexts).toEqual([field]);
    } finally {
      Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    }
  });

  it("a drag-down release never ends at peek: it closes or stays full", () => {
    phone();
    const { onClose } = mount();
    const handle = screen.getByLabelText("Resize");
    fireEvent.pointerDown(handle, { clientY: 100, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientY: 160, pointerId: 1 });
    fireEvent.pointerUp(handle, { clientY: 160, pointerId: 1 });
    const sheet = document.querySelector("[data-kb-sheet]") as HTMLElement | null;
    if (sheet) expect(sheet.getAttribute("data-detent")).toBe("full");
    else expect(onClose).toHaveBeenCalled();
  });
});

// ------------------------------------------------------------- HUBPROMPT

describe("HUBPROMPT: the optional first prompt", () => {
  const toConfirm = () => {
    type("/tmp/x");
    review();
  };
  const prompt = (v: string) => fireEvent.change(screen.getByTestId("launch-first-prompt"), { target: { value: v } });

  it("a typed prompt is stashed under the returned id; the POST body is only harness+cwd", async () => {
    const { onLaunched } = mount();
    toConfirm();
    prompt("echo hi");
    confirm();
    await waitFor(() => expect(onLaunched).toHaveBeenCalledWith("t9", expect.any(String)));
    expect(posts()).toHaveLength(1);
    expect(Object.keys(posts()[0].body ?? {}).sort()).toEqual(["cwd", "harness"]);
    expect(JSON.stringify(calls)).not.toContain("echo hi");
    expect(takeFirstPrompt("t9")).toBe("echo hi");
  });

  it("the stash is filled before onLaunched runs", async () => {
    let seen: string | undefined;
    const { onLaunched } = mount();
    onLaunched.mockImplementation((id: string) => {
      seen = takeFirstPrompt(id);
    });
    toConfirm();
    prompt("echo hi");
    confirm();
    await waitFor(() => expect(onLaunched).toHaveBeenCalled());
    expect(seen).toBe("echo hi");
  });

  it("no prompt (or blank) stashes nothing", async () => {
    const { onLaunched } = mount();
    toConfirm();
    prompt("   ");
    confirm();
    await waitFor(() => expect(onLaunched).toHaveBeenCalled());
    expect(takeFirstPrompt("t9")).toBeUndefined();
  });

  it("a multi-line prompt shows the caption, disables Launch and sends nothing", () => {
    mount();
    toConfirm();
    prompt("a\nb");
    expect(screen.getByTestId("launch-first-prompt-issue").textContent).toMatch(/Enter/);
    const go = screen.getByTestId("launch-confirm") as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    fireEvent.click(go);
    expect(posts()).toHaveLength(0);
    prompt("a b");
    expect(screen.queryByTestId("launch-first-prompt-issue")).toBeNull();
    expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(false);
  });

  it("the confirm view shows the character count, never the text", () => {
    mount();
    toConfirm();
    prompt("my-secret-token");
    expect(screen.getByTestId("launch-confirm-prompt").textContent).toBe("First prompt: 15 characters");
    // The field itself holds the value; nothing else in the view may echo it.
    const echoed = Array.from(screen.getByTestId("launch-confirm-view").querySelectorAll("dl, p, small, span:not(:has(textarea)), code")).map((e) => e.textContent ?? "");
    expect(echoed.join("|")).not.toContain("my-secret-token");
    expect(document.title).not.toContain("my-secret-token");
  });

  it("a launch failure keeps the typed prompt and stashes nothing", async () => {
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    mount();
    toConfirm();
    prompt("echo hi");
    confirm();
    await waitFor(() => expect(screen.getByTestId("launch-error")).toBeTruthy());
    expect((screen.getByTestId("launch-first-prompt") as HTMLTextAreaElement).value).toBe("echo hi");
    expect(takeFirstPrompt("t9")).toBeUndefined();
  });

  it("the prompt text never reaches the error or the console", async () => {
    launchReply = { status: 500, body: { title: "boom", detail: "no runner" } };
    const log = vi.spyOn(console, "log").mockImplementation(() => {});
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mount();
    toConfirm();
    prompt("echo hi");
    confirm();
    const alert = await screen.findByTestId("launch-error");
    expect(JSON.stringify([alert.textContent, log.mock.calls, warn.mock.calls])).not.toContain("echo hi");
  });
});

describe("MAXTERMS cap", () => {
  const toConfirm = async () => {
    type("/srv/proj");
    review();
    await screen.findByTestId("launch-confirm-view");
  };
  it("at the cap Launch is disabled with a caption", async () => {
    limitFields = { max_terms: 2, live_count: 2 };
    mount();
    await waitFor(() => expect(screen.queryByTestId("launch-cwd")).toBeTruthy());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
    await toConfirm();
    expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("launch-cap-note").textContent).toContain("end one");
  });
  it("below the cap Launch stays enabled", async () => {
    limitFields = { max_terms: 3, live_count: 1 };
    mount();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
    await toConfirm();
    expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByTestId("launch-cap-note").textContent).toBe("1 of 3 terminals");
  });
  it("absent fields leave Launch enabled and show nothing", async () => {
    mount();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
    await toConfirm();
    expect((screen.getByTestId("launch-confirm") as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByTestId("launch-cap-note")).toBeNull();
  });
});

// ------------------------------------------------------------- PHUIHUB

describe("phone launch sheet (PHUIHUB)", () => {
  const phone = () =>
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: true,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));

  it("one close control: the header X; no footer Cancel on any view", async () => {
    phone();
    const { onClose } = mount();
    expect(screen.getAllByTestId("launch-close")).toHaveLength(1);
    expect(screen.getByTestId("launch-close").classList.contains("kb-launch__x")).toBe(true);
    expect(screen.queryByTestId("launch-cancel")).toBeNull();
    fireEvent.click(screen.getByTestId("launch-start-older"));
    expect(screen.queryByTestId("launch-cancel")).toBeNull();
    expect(screen.getAllByTestId("launch-close")).toHaveLength(1);
    fireEvent.click(screen.getByTestId("launch-close"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("the form's one primary is Review launch, and Back/Launch stay on the confirm view", () => {
    phone();
    mount();
    const form = screen.getByTestId("launch-new-form");
    expect(form.querySelectorAll("button").length).toBeGreaterThan(0);
    expect(screen.getByTestId("launch-review").classList.contains("kb-launch__btn--go")).toBe(true);
    type("/tmp/x");
    review();
    expect(screen.getByTestId("launch-back")).toBeTruthy();
    expect(screen.getByTestId("launch-confirm")).toBeTruthy();
  });

  it("harness tiles keep their test ids; experimental is a labelled flame, not text", () => {
    phone();
    mount();
    const radios = screen.getAllByRole("radio");
    expect(radios.length).toBeGreaterThan(1);
    for (const r of radios) expect(r.getAttribute("data-testid")).toMatch(/^launch-harness-/);
    expect(screen.queryByText("(experimental)")).toBeNull();
    const flames = document.querySelectorAll(".kb-launch__flame");
    expect(flames.length).toBeGreaterThan(0);
    for (const f of Array.from(flames)) {
      expect(f.getAttribute("aria-label")).toBe("experimental");
      expect(f.getAttribute("width")).toBe("12");
    }
  });

  it("the directory field has a leading folder icon on a phone only", () => {
    phone();
    mount();
    expect(document.querySelector(".kb-launch__inputwrap .kb-launch__fieldicon")).not.toBeNull();
    cleanup();
    vi.unstubAllGlobals();
    mount();
    expect(document.querySelector(".kb-launch__inputwrap")).toBeNull();
  });

  it("desktop keeps its dialog: header X, footer Cancel, text experimental label", () => {
    mount();
    expect(screen.getByTestId("launch-modal")).toBeTruthy();
    expect(screen.getAllByTestId("launch-close")).toHaveLength(1);
    expect(screen.getByTestId("launch-cancel")).toBeTruthy();
    expect(document.querySelector(".kb-launch__flame")).toBeNull();
  });

  it("resume rows lead with a clock on a phone", async () => {
    phone();
    resumeRows = [srow({ session_id: "r1", resume: "" })];
    mount();
    fireEvent.click(screen.getByTestId("launch-start-older"));
    const row = await screen.findByTestId("launch-resume-row");
    expect(row.querySelector(".kb-launch__row-meta svg")).not.toBeNull();
  });
});

describe("FSR2: the full-screen choice", () => {
  const FULL = ["classic", "fullscreen"];
  const termsRead = () => calls.some((c) => c.method === "GET" && c.url.startsWith("/api/terms"));
  const settle = async () => {
    await waitFor(() => expect(termsRead()).toBe(true));
    await act(async () => {});
  };

  it("is hidden when the runner reports no capability (older runner or daemon), even for Claude", async () => {
    mount();
    await settle();
    expect(screen.queryByTestId("launch-fullscreen")).toBeNull();
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/tmp/x" });
  });

  it("is hidden when the runner only reports classic", async () => {
    launchRenderersField = ["classic"];
    mount();
    await settle();
    expect(screen.queryByTestId("launch-fullscreen")).toBeNull();
  });

  it("a runner that knows it for Claude alone: shows for Claude, with the one line saying what is given up, and for no other", async () => {
    launchRenderersField = FULL;
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    expect(screen.getByText("Full screen (Claude)")).toBeTruthy();
    expect(screen.getByTestId("launch-fullscreen-note").textContent).toBe(
      "Gives up the Conversation view, live tail, and Read and Find over scroll-back.",
    );
    // Not for any other harness.
    for (const id of ["codex", "omp", "opencode", "grok"]) {
      fireEvent.click(screen.getByTestId(`launch-harness-${id}`));
      expect(screen.queryByTestId("launch-fullscreen")).toBeNull();
    }
    fireEvent.click(screen.getByTestId("launch-harness-claude"));
    expect(screen.getByTestId("launch-fullscreen")).toBeTruthy();
  });

  it("a runner that takes it for omp: omp has the choice too, says what stays, and sends it", async () => {
    launchRenderersField = FULL;
    fullscreenHarnessesField = ["claude", "omp"];
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    // A tick is for the harness it was set on.
    fireEvent.click(screen.getByTestId("launch-fullscreen"));
    fireEvent.click(screen.getByTestId("launch-harness-omp"));
    expect(screen.getByText("Full screen (omp)")).toBeTruthy();
    expect((screen.getByTestId("launch-fullscreen") as HTMLInputElement).checked).toBe(false);
    const note = screen.getByTestId("launch-fullscreen-note").textContent;
    expect(note).toContain("The Conversation view stays.");
    expect(note).toContain("omp 19.3");
    for (const id of ["codex", "opencode", "grok"]) {
      fireEvent.click(screen.getByTestId(`launch-harness-${id}`));
      expect(screen.queryByTestId("launch-fullscreen")).toBeNull();
    }
    fireEvent.click(screen.getByTestId("launch-harness-omp"));
    fireEvent.click(screen.getByTestId("launch-fullscreen"));
    type("/tmp/x");
    review();
    expect(screen.getByTestId("launch-confirm-renderer").textContent).toContain("Full screen");
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "omp", cwd: "/tmp/x", renderer: "fullscreen" });
  });

  it("the body carries renderer ONLY when ticked, and the confirm names it", async () => {
    launchRenderersField = FULL;
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    // Unticked: byte-identical to a classic launch.
    type("/tmp/x");
    review();
    expect(screen.queryByTestId("launch-confirm-renderer")).toBeNull();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/tmp/x" });
    cleanup();
    calls = [];
    // Ticked.
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    type("/tmp/x");
    fireEvent.click(screen.getByTestId("launch-fullscreen"));
    review();
    expect(screen.getByTestId("launch-confirm-renderer").textContent).toContain("Full screen");
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/tmp/x", renderer: "fullscreen" });
  });

  it("a tick left on while switching to another harness is NOT sent", async () => {
    launchRenderersField = FULL;
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    fireEvent.click(screen.getByTestId("launch-fullscreen"));
    fireEvent.click(screen.getByTestId("launch-harness-omp"));
    type("/tmp/x");
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "omp", cwd: "/tmp/x" });
  });

  it("the phone Sheet offers the same choice", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: true,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    launchRenderersField = FULL;
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    expect(document.querySelector("[data-kb-sheet]")).not.toBeNull();
    type("/tmp/x");
    fireEvent.click(screen.getByTestId("launch-fullscreen"));
    review();
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/tmp/x", renderer: "fullscreen" });
  });

  it("an older session never carries a renderer", async () => {
    launchRenderersField = FULL;
    resumeRows = [srow({ session_id: "s9" })];
    mount();
    await waitFor(() => expect(screen.getByTestId("launch-fullscreen")).toBeTruthy());
    fireEvent.click(screen.getByTestId("launch-fullscreen"));
    fireEvent.click(screen.getByTestId("launch-start-older"));
    expect(screen.queryByTestId("launch-fullscreen")).toBeNull();
    const row = await screen.findByTestId("launch-resume-row");
    fireEvent.click(row);
    confirm();
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].body).toEqual({ harness: "claude", cwd: "/w/a", handoff_from: "s9" });
  });
});

describe("the keyboard goes into the launched terminal", () => {
  afterEach(dropFocusIntent);
  const launched = async (): Promise<void> => {
    const { onLaunched, unmount } = mount();
    type("/tmp/x");
    review();
    act(() => screen.getByTestId("launch-confirm").focus());
    confirm(); // Enter or a click: both launch it
    await waitFor(() => expect(onLaunched).toHaveBeenCalled());
    unmount();
  };

  it("once its page shows it live, and no other terminal", async () => {
    await launched();
    render(
      <>
        <LiveTerminal id="other" />
        <LiveTerminal id="t9" />
      </>,
    );
    expect(document.activeElement).toBe(screen.getByTestId("input-t9"));
  });

  it("a refused launch leaves nothing behind", async () => {
    launchReply = { status: 409, body: { title: "Refused", detail: "no" } };
    const { unmount } = mount();
    type("/tmp/x");
    review();
    confirm();
    await screen.findByTestId("launch-error");
    unmount();
    render(<LiveTerminal id="t9" />);
    expect(document.activeElement).toBe(document.body);
  });
});
