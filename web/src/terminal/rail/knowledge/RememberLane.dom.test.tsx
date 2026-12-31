// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const toastErr = vi.hoisted(() => vi.fn());
const toastOk = vi.hoisted(() => vi.fn());
vi.mock("../../../lib/toast", () => ({ toast: { err: toastErr, ok: toastOk, info: vi.fn() } }));

import { RememberLane } from "./RememberLane";
import { TermRailContext, type TermRailContextValue } from "../context";
import { useKnowledgeSearch } from "./useKnowledge";
import { resetFlagStore } from "./flagStore";
import { clearDrafts } from "../../drafts";

const kb = (name: string, memory_scope: string | null = null) => ({ name, path: "/x", doc_count: 0, last_index_at: null, memory_scope });
const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } });

let kbs: unknown;
let kbsStatus: number;
let card: unknown;
let ingest: () => Response;
let calls: Array<{ url: string; init?: RequestInit }>;
let cardGate: Promise<void> | null;
let sessionSlug: string;

beforeEach(() => {
  cardGate = null;
  sessionSlug = "proj";
  kbs = [kb("memory", "global"), kb("memory-proj", "project"), kb("proj")];
  kbsStatus = 200;
  card = { schema: "kb-session-card/1", summary: { project_slug: "proj" } };
  ingest = () => json({ id: "n1", path: "m/n1.html" }, 201);
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      if (url.endsWith("/api/kbs")) return json(kbs, kbsStatus);
      if (url.includes("/artifacts")) return ingest();
      if (url.endsWith("/card")) {
        if (cardGate) await cardGate;
        return json(card);
      }
      if (/\/api\/sessions\/[^/?]+$/.test(url)) return json({ project_key: "-home-u-proj", project_slug: sessionSlug, first_user_prompt: "p" });
      return json({ hits: [], ms: 1 });
    }),
  );
});
afterEach(() => {
  cleanup();
  clearDrafts();
  resetFlagStore();
  vi.unstubAllGlobals();
  toastErr.mockReset();
  toastOk.mockReset();
});

function mount(sid: string | undefined, rail: Partial<TermRailContextValue> & { cwd?: string; presumed?: boolean } = {}, qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
  const value = { termId: "t1", harness: "claude", sid, ...rail } as TermRailContextValue;
  render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={value}>
        <RememberLane sid={sid} />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
  return qc;
}
const save = () => screen.getByTestId("kn-remember-save") as HTMLButtonElement;
const target = () => screen.findByTestId("kn-remember-target");
function fill(text: string, summary: string) {
  fireEvent.change(screen.getByTestId("kn-remember-text"), { target: { value: text } });
  fireEvent.change(screen.getByTestId("kn-remember-summary"), { target: { value: summary } });
}
const posts = () => calls.filter((c) => c.url.includes("/artifacts"));

describe("RememberLane", () => {
  it("Save stays disabled until both fields are non-blank", async () => {
    mount("s1", { cwd: "/w/proj" });
    await target();
    expect(save().disabled).toBe(true);
    fill("a fact", "   ");
    expect(save().disabled).toBe(true);
    fill("  ", "sum");
    expect(save().disabled).toBe(true);
    fill("a fact", "sum");
    expect(save().disabled).toBe(false);
  });

  it("states the project corpus target", async () => {
    mount("s1", { cwd: "/w/proj" });
    expect((await target()).textContent).toBe("Will save to memory-proj (project)");
  });

  it("states a global target linked to the project kb", async () => {
    kbs = [kb("memory", "global"), kb("other")];
    sessionSlug = "other";
    card = { schema: "kb-session-card/1", summary: { project_slug: sessionSlug } };
    mount("s1", { cwd: "/w/other" });
    expect((await target()).textContent).toBe("Will save to memory, linked to other");
  });

  it("states a plain global target", async () => {
    kbs = [kb("memory", "global")];
    sessionSlug = "unknown";
    card = { schema: "kb-session-card/1", summary: { project_slug: sessionSlug } };
    mount("s1", { cwd: "/w/unknown" });
    expect((await target()).textContent).toBe("Will save to memory (shared), tagged unknown");
  });

  it("submits once to the target corpus with session and links, then clears the draft", async () => {
    kbs = [kb("memory", "global"), kb("proj")];
    mount("s1", { cwd: "/w/proj" });
    await target();
    fill("first line\nrest", "one liner");
    fireEvent.click(save());
    await waitFor(() => expect(toastOk).toHaveBeenCalledWith("Memory saved"));
    expect(posts()).toHaveLength(1);
    expect(posts()[0].url).toBe("/api/kb/memory/artifacts");
    expect(JSON.parse(String(posts()[0].init?.body))).toMatchObject({
      title: "first line",
      body: "first line\nrest",
      summary: "one liner",
      session_id: "s1",
      global: false,
      linked_kbs: ["proj"],
      author: "you",
    });
    await waitFor(() => expect((screen.getByTestId("kn-remember-text") as HTMLTextAreaElement).value).toBe(""));
    expect((screen.getByTestId("kn-remember-summary") as HTMLInputElement).value).toBe("");
  });

  it("a form that comes back before the answer cannot save the same memory again; after a refusal it can", async () => {
    let refuse!: () => void;
    const held = new Promise<void>((r) => {
      refuse = r;
    });
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      const answer = await real(url, init);
      if (url.includes("/artifacts")) await held;
      return answer;
    });
    ingest = () => json({ title: "Server error", detail: "index busy" }, 500);
    mount("s1", { cwd: "/w/proj" });
    await target();
    fill("once only", "one liner");
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    cleanup();
    mount("s1", { cwd: "/w/proj" });
    await target();
    expect(save().textContent).toBe("Saving");
    expect(save().disabled).toBe(true);
    fireEvent.submit(screen.getByTestId("kn-remember-form"));
    expect(posts()).toHaveLength(1);
    refuse();
    await waitFor(() => expect(save().disabled).toBe(false));
    expect((screen.getByTestId("kn-remember-text") as HTMLTextAreaElement).value).toBe("once only");
    expect(toastErr).toHaveBeenCalledWith("index busy");
  });

  it("keeps the draft and toasts the detail when the daemon refuses", async () => {
    ingest = () => json({ title: "Server error", detail: "index busy" }, 500);
    mount("s1", { cwd: "/w/proj" });
    await target();
    fill("keep me", "kept");
    fireEvent.click(save());
    await waitFor(() => expect(toastErr).toHaveBeenCalledWith("index busy"));
    expect(toastOk).not.toHaveBeenCalled();
    expect((screen.getByTestId("kn-remember-text") as HTMLTextAreaElement).value).toBe("keep me");
    expect(save().disabled).toBe(false);
  });

  it("a project-corpus save sends the CLI's (global:true, no links) wire", async () => {
    mount("s1", { cwd: "/w/proj" });
    await target();
    fill("t", "s");
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url).toBe("/api/kb/memory-proj/artifacts");
    expect(JSON.parse(String(posts()[0].init?.body))).toMatchObject({ global: true, linked_kbs: [] });
  });

  it("a card error with no verified slug falls back to the cwd target once loading clears", async () => {
    card = { schema: "kb-session-card/1" };
    sessionSlug = "";
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => (String(url).endsWith("/card") ? json({ detail: "boom" }, 500) : real(url, init))));
    mount("s1", { cwd: "/w/proj" });
    expect((await target()).textContent).toBe("Will save to memory-proj (project)");
    fill("t", "s");
    await waitFor(() => expect(save().disabled).toBe(false));
  });

  it("an unbound terminal still saves, without a session id", async () => {
    mount(undefined, { cwd: "/w/proj" });
    expect((await screen.findByTestId("kn-remember-session")).textContent).toBe("Not linked to a session");
    fill("t", "s");
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect("session_id" in JSON.parse(String(posts()[0].init?.body))).toBe(false);
  });

  it("without a cwd a captured session's own project slug names the project", async () => {
    mount("s1");
    expect((await target()).textContent).toBe("Will save to memory-proj (project)");
  });

  it("an unknown project disables the composer and says why", async () => {
    mount(undefined);
    const t = await target();
    expect(t.textContent).toBe("The project is not known yet");
    expect((screen.getByTestId("kn-remember-text") as HTMLTextAreaElement).disabled).toBe(true);
    expect(save().disabled).toBe(true);
  });

  it("no global corpus and no project corpus disables with the reason", async () => {
    kbs = [kb("proj")];
    mount("s1", { cwd: "/w/proj" });
    expect((await target()).textContent).toBe("No memory corpus is configured");
    expect(save().disabled).toBe(true);
  });

  it("shows a loading state, then an error with a Retry that refetches only the kbs list", async () => {
    kbsStatus = 500;
    mount("s1", { cwd: "/w/proj" });
    expect(screen.getByTestId("kn-state-remember-loading")).toBeTruthy();
    const err = await screen.findByTestId("kn-state-remember-error");
    kbsStatus = 200;
    const before = calls.length;
    fireEvent.click(err.querySelector("button") as HTMLButtonElement);
    await target();
    expect(calls.slice(before).every((c) => c.url.endsWith("/api/kbs"))).toBe(true);
  });

  it("a capture-pending session with no detail still saves from cwd, with the session id", async () => {
    card = { schema: "kb-session-card/1", capture_pending: true, summary: { project_slug: "proj" } };
    mount("s1", { cwd: "/w/proj" });
    expect((await target()).textContent).toBe("Will save to memory-proj (project)");
    expect(screen.queryByTestId("kn-state-remember-error")).toBeNull();
    fill("t", "s");
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(JSON.parse(String(posts()[0].init?.body)).session_id).toBe("s1");
  });

  it("a kb list that is not a list degrades to a quiet caption instead of throwing", async () => {
    kbs = { hits: [] };
    mount("s1", { cwd: "/w/proj" });
    expect((await screen.findByTestId("kn-state-remember-error")).textContent).toContain("unavailable");
    expect(document.querySelector("[data-kb-state-kind]")).toBeNull();
  });

  it("Ctrl+Enter in the text field saves", async () => {
    mount("s1", { cwd: "/w/proj" });
    await target();
    fill("t", "s");
    fireEvent.keyDown(screen.getByTestId("kn-remember-text"), { key: "Enter", ctrlKey: true });
    await waitFor(() => expect(posts()).toHaveLength(1));
  });

  it("a presumed (guessed) session id is never sent or shown", async () => {
    kbs = [kb("memory", "global"), kb("proj")];
    mount("guess", { cwd: "/w/proj", presumed: true });
    expect((await screen.findByTestId("kn-remember-session")).textContent).toBe("Not linked to a session");
    fill("t", "s");
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect("session_id" in JSON.parse(String(posts()[0].init?.body))).toBe(false);
  });

  it("a plain global target needs an explicit acknowledgement before Save", async () => {
    kbs = [kb("memory", "global")];
    sessionSlug = "elsewhere";
    card = { schema: "kb-session-card/1", summary: { project_slug: sessionSlug } };
    mount("s1", { cwd: "/w/elsewhere" });
    await target();
    fill("t", "s");
    expect(save().disabled).toBe(true);
    fireEvent.click(screen.getByTestId("kn-remember-global-ack"));
    expect(save().disabled).toBe(false);
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(JSON.parse(String(posts()[0].init?.body)).global).toBe(true);
    await waitFor(() => expect((screen.getByTestId("kn-remember-global-ack") as HTMLInputElement).checked).toBe(false));
  });

  it("a save itself pokes no cache; only a [memories] invalidation (the SSE bridge's job) refetches the search lane", async () => {
    // What this proves: RememberLane does not invalidate on its own (the bridge
    // owns that, #23), and the search lane's key sits under the ["memories"] prefix.
    function Probe() {
      useKnowledgeSearch("project", "needle");
      return null;
    }
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: "s1", cwd: "/w/proj" } as unknown as TermRailContextValue}>
          <Probe />
          <RememberLane sid="s1" />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    const recalls = () => calls.filter((c) => c.url.includes("/api/memory/recall")).length;
    await waitFor(() => expect(recalls()).toBe(1));
    await target();
    fill("t", "s");
    fireEvent.click(save());
    await waitFor(() => expect(toastOk).toHaveBeenCalledWith("Memory saved"));
    expect(recalls()).toBe(1);
    await qc.invalidateQueries({ queryKey: ["memories"] });
    await waitFor(() => expect(recalls()).toBe(2));
  });
  it("KNOWMIN: a verified session names the project, not a worktree folder, and an unverified one says the folder was used", async () => {
    mount("s1", { cwd: "/w/wt/knowmin" });
    await waitFor(() => expect(screen.getByTestId("kn-remember-target").textContent).toBe("Will save to memory-proj (project)"));
    expect(screen.queryByTestId("kn-remember-source")).toBeNull();
    cleanup();
    mount(undefined, { cwd: "/w/proj" });
    expect((await screen.findByTestId("kn-remember-source")).textContent).toBe("Project taken from the folder name");
  });

  it("KNOWMIN: no form, no Save and no POST while the bound session's project is still loading, even with a cwd", async () => {
    let release!: () => void;
    cardGate = new Promise<void>((r) => (release = r));
    mount("s1", { cwd: "/w/wt/knowmin" });
    await waitFor(() => expect(calls.some((c) => c.url.endsWith("/api/kbs"))).toBe(true));
    expect(screen.getByTestId("kn-state-remember-loading")).toBeTruthy();
    expect(screen.queryByTestId("kn-remember-save")).toBeNull();
    expect(posts()).toHaveLength(0);
    release();
    await waitFor(() => expect(screen.getByTestId("kn-remember-target").textContent).toBe("Will save to memory-proj (project)"));
    expect(save().disabled).toBe(true);
  });

  it("KNOWMIN: the shared caption and ack appear exactly for a plain global target, and the wire body is visibilityFor(target)", async () => {
    // [kbs, cwd, plainGlobal, wire global, wire linked_kbs]
    const cases: Array<[unknown[], string, boolean, boolean, string[]]> = [
      // project corpus: wire global=true (CLI parity) but other projects never get it
      [[kb("memory", "global"), kb("memory-proj", "project")], "/w/proj", false, true, []],
      [[kb("memory", "global"), kb("proj")], "/w/proj", false, false, ["proj"]],
      [[kb("memory", "global")], "/w/elsewhere", true, true, []],
    ];
    for (const [list, cwd, plainGlobal, global, linked] of cases) {
      kbs = list;
      calls = [];
      mount(undefined, { cwd });
      const cap = (await target()).textContent ?? "";
      expect(cap.includes("(shared), tagged elsewhere")).toBe(plainGlobal);
      expect(screen.queryByTestId("kn-remember-global-ack") !== null).toBe(plainGlobal);
      if (plainGlobal) fireEvent.click(screen.getByTestId("kn-remember-global-ack"));
      fill("t", "s");
      fireEvent.click(save());
      await waitFor(() => expect(posts()).toHaveLength(1));
      const body = JSON.parse(String(posts()[0].init?.body));
      expect(body.global).toBe(global);
      expect(body.linked_kbs).toEqual(linked);
      expect(body.tags).toEqual(plainGlobal ? ["elsewhere"] : undefined);
      cleanup();
    }
  });
});

describe("an unsaved memory (drafts.ts)", () => {
  it("waits for its own terminal, and is gone once it is saved", async () => {
    const fields = () => ["kn-remember-text", "kn-remember-summary"].map((id) => (screen.getByTestId(id) as HTMLInputElement).value);
    mount("s1", { cwd: "/w/proj" });
    await target();
    fill("a fact", "a line");
    cleanup();
    mount("s1", { cwd: "/w/proj", termId: "t2" });
    await target();
    expect(fields()).toEqual(["", ""]);
    cleanup();
    mount("s1", { cwd: "/w/proj" });
    await target();
    expect(fields()).toEqual(["a fact", "a line"]);
    fireEvent.click(save());
    await waitFor(() => expect(posts()).toHaveLength(1));
    await waitFor(() => expect(fields()).toEqual(["", ""]));
  });
});
