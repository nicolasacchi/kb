// @vitest-environment jsdom
// KNOW2 - the Knowledge tab: its two lists, the field, and what each press on an open memory does. The pretended kb
// keeps what is written, so a press is checked by what it sent and by what the next read shows.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const h = vi.hoisted(() => ({ sendText: vi.fn(), toastErr: vi.fn(), toastOk: vi.fn(), toastInfo: vi.fn() }));
vi.mock("../../../lib/toast", () => ({ toast: { err: h.toastErr, ok: h.toastOk, info: h.toastInfo } }));
vi.mock("../../../components/ConfirmProvider", () => ({ useConfirmOptional: () => async () => true }));
vi.mock("../../phone/driveApi", async (orig) => ({ ...(await orig<typeof import("../../phone/driveApi")>()), sendText: h.sendText }));

import type { MemoryAbout } from "../../../api/generated/MemoryAbout";
import type { MemoryVerdict } from "../../../api/generated/MemoryVerdict";
import type { SessionRecallHit } from "../../../api/generated/SessionRecallHit";
import { clearDrafts } from "../../drafts";
import { termRow } from "../../files/filesTab.testkit";
import { TermRailContext, type TermRailContextValue } from "../context";
import { ASIDE_KEY, knowledgeKey, memoryKey } from "./useKnowledge";
import { KnowledgeRail } from "./KnowledgeRail";

const NOW = Math.floor(Date.now() / 1000);
const DAY = 86_400;
const res = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

interface Mem {
  title: string;
  text: string;
  about: MemoryAbout;
}
const mem = (title: string, over: Partial<MemoryAbout> = {}, text = `${title}. More of it.\nThe second line.`): Mem => ({
  title,
  text,
  about: { sentence: `${title}, in short.`, created_unix: NOW - 21 * DAY, reach: { every_project: false, projects: ["webshop"] }, ...over },
});

let mems: Record<string, Mem>;
let recalls: SessionRecallHit[];
let wrote: string[];
let refuse: ((method: string, path: string) => Response | null) | null;
let calls: Array<{ method: string; url: URL; body: Record<string, unknown> | null }>;
let terms: unknown[];
let sessionKnown: boolean;
/** The corpus the new memory was saved in. */
let freshIn: string;

const given = (id: string, turn: number, over: Partial<SessionRecallHit> = {}): SessionRecallHit => ({ kb: "mem", id, title: mems[id]?.title, source_relative: `m/${id}.html`, turn_id: `t${turn}`, recalled_at: NOW - 1000 + turn, used: false, about: mems[id]?.about, ...over });
const writes = () => calls.filter((c) => c.method !== "GET").map((c) => `${c.method} ${c.url.pathname}${c.url.search}`);

function serve(input: unknown, init?: RequestInit): Response {
  const url = new URL(String(input), "http://kb.test");
  const method = init?.method ?? "GET";
  const p = url.pathname;
  const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null;
  calls.push({ method, url, body });
  const no = refuse?.(method, p);
  if (no) return no;
  if (p === "/api/terms") return res({ terms });
  if (p === "/api/kbs") return res([{ name: "mem", memory_scope: "global", project_slugs: [] }, { name: "memory-webshop", memory_scope: "project", project_slugs: [] }, { name: "notes", memory_scope: null, project_slugs: [] }]);
  if (p.endsWith("/recalls")) return sessionKnown ? res({ recalls: recalls.map((r) => ({ ...r, about: mems[r.id]?.about })) }) : res({}, 404);
  if (/\/api\/sessions\/[^/]+\/memories$/.test(p)) {
    const rows = wrote.map((id) => ({ id, kb: "mem", title: mems[id].title, path: `/m/${id}`, source_relative: `m/${id}.html`, mtime_unix: mems[id].about.created_unix, kb_salience: 0.5, about: mems[id].about }));
    return res({ memories: [...rows, { id: "doc", kb: "notes", title: "a document", path: "/d", source_relative: "d.html" }] });
  }
  if (p === "/api/memory/recall") {
    const q = (url.searchParams.get("q") ?? "").toLowerCase();
    const every = url.searchParams.get("project") === null;
    const hits = Object.entries(mems).filter(([, m]) => `${m.title} ${m.text}`.toLowerCase().includes(q) && !m.about.forgotten && (every || m.about.reach.every_project || m.about.reach.projects.includes("webshop")));
    return res({ ms: 1, hits: hits.map(([id, m]) => ({ id, kb: id === "fresh" ? freshIn : "mem", title: m.title, source_relative: `m/${id}.html`, path: "", summary: m.about.sentence, pinned: false, global: false, linked_kbs: m.about.reach.projects, age_days: 21.5, verdicts: m.about.verdicts })) });
  }
  if (p === "/api/memory/verdicts") {
    const memories = Object.entries(mems).flatMap(([id, m]) => (m.about.verdicts ?? []).filter((v) => v.verdict !== "useful").map((verdict) => ({ kb: "mem", id, title: m.title, source_relative: `m/${id}.html`, verdict, about: m.about })));
    return res({ memories: memories.slice(0, Number(url.searchParams.get("limit"))), total: memories.length });
  }
  const one = /^\/api\/kb\/mem\/memories\/([^/]+)(\/verdict|\/replaces)?$/.exec(p);
  if (one) {
    const m = mems[one[1]];
    if (m === undefined) return res({ detail: "no such memory" }, 404);
    if (one[2] === undefined) return res({ kb: "mem", id: one[1], title: m.title, source_relative: `m/${one[1]}.html`, text: m.text, about: m.about });
    if (one[2] === "/replaces") {
      for (const old of Object.values(mems)) if (old.about.replaced_by?.id === one[1]) old.about = { ...old.about, replaced_by: undefined };
      delete mems[one[1]];
      return res({ id: one[1] });
    }
    const verdict = (body?.verdict ?? url.searchParams.get("verdict")) as MemoryVerdict["verdict"];
    const project = (body?.project ?? url.searchParams.get("project") ?? undefined) as string | undefined;
    const was = (m.about.verdicts ?? []).find((v) => v.verdict === verdict && v.project === project);
    const rest = (m.about.verdicts ?? []).filter((v) => v !== was);
    m.about = { ...m.about, verdicts: method === "PUT" ? [...rest, { verdict, project, note: (body?.note as string | undefined) ?? was?.note, by: "you", at: NOW }] : rest };
    return res({ verdicts: m.about.verdicts });
  }
  const comment = /\/review\/([^/]+)\/comments\/([^/]+)\/(un)?resolve$/.exec(p);
  if (comment) {
    const m = mems[comment[1]];
    const open = (m.about.reports ?? []).filter((r) => r.comment_id !== comment[2]);
    m.about = { ...m.about, reports: comment[3] ? [...open, { comment_id: comment[2], reason: "the date is 12 January", by: "claude", at: NOW }] : open };
    return res({ ok: true, open_count: 0 });
  }
  if (/\/artifacts$/.test(p) && method === "POST") {
    const b = body as { title: string; body: string; summary: string; supersedes?: string };
    freshIn = p.split("/")[3];
    mems.fresh = mem(b.title, { sentence: b.summary, created_unix: NOW }, b.body);
    if (b.supersedes) mems[b.supersedes].about = { ...mems[b.supersedes].about, replaced_by: { kb: "mem", id: "fresh", title: b.title, source_relative: "m/fresh.html" } };
    return res({ id: "fresh", path: "m/fresh.html" }, 201);
  }
  if (/\/artifacts\/fresh$/.test(p) && method === "DELETE") {
    delete mems.fresh;
    return res({ id: "fresh" });
  }
  return res({}, 404);
}

function mount(ctx: Partial<TermRailContextValue> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const at = (more: Partial<TermRailContextValue> = {}) => (
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: "s1", project: "webshop", cwd: "/w/other", ...ctx, ...more }}>
        <KnowledgeRail />
      </TermRailContext.Provider>
    </QueryClientProvider>
  );
  return { qc, ...render(at()) };
}

beforeEach(() => {
  localStorage.clear();
  mems = {
    a: mem("The tests use port 5433"),
    b: mem("Short answers", { reach: { every_project: true, projects: [] } }),
    c: mem("Old carrier labels", { reports: [{ comment_id: "r1", reason: "the date is 12 January", by: "claude", at: Date.UTC(2026, 11, 26, 12) / 1000 }] }),
    site: mem("The site tests run at night", { reach: { every_project: false, projects: ["site"] } }),
    w: mem("Double orders share a code", { created_unix: NOW - 240 }),
  };
  recalls = [given("c", 1), given("a", 2), given("b", 2)];
  wrote = ["w"];
  refuse = null;
  calls = [];
  terms = [termRow("t1")];
  sessionKnown = true;
  h.sendText.mockResolvedValue({ kind: "sent" });
  vi.stubGlobal("fetch", vi.fn(async (input: unknown, init?: RequestInit) => serve(input, init)));
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.unstubAllGlobals();
  for (const m of [h.sendText, h.toastErr, h.toastOk, h.toastInfo]) m.mockReset();
});

/** The row on the page (not one behind the field or the form). */
const rowOf = (id: string): HTMLElement => {
  const at = [...document.querySelectorAll<HTMLElement>(`[data-key="mem/${id}"]`)].find((el) => el.closest("[hidden]") === null);
  if (at === undefined) throw new Error(`no row ${id}`);
  return at;
};
const button = (id: string, name: string): HTMLElement => {
  const at = rowOf(id).querySelector<HTMLElement>(`[data-act="${name}"]`);
  if (at === null) throw new Error(`no ${name} in ${id}`);
  return at;
};
const has = (id: string, name: string): boolean => rowOf(id).querySelector(`[data-act="${name}"]`) !== null;
const quiet = (id: string): string => within(rowOf(id)).getByTestId("kn-quiet").textContent ?? "";
const press = (id: string, name: string): void => {
  const at = button(id, name);
  at.focus();
  fireEvent.click(at);
};
async function openRow(id: string): Promise<void> {
  await waitFor(() => rowOf(id));
  press(id, "open");
  await waitFor(() => expect(rowOf(id).textContent).toContain("The second line."));
}
const titles = (testId: string): (string | null)[] => within(screen.getByTestId(testId)).getAllByTestId("kn-title").map((t) => t.textContent);
const tab = (name: RegExp): HTMLElement => screen.getByRole("tab", { name });
async function find(q: string): Promise<void> {
  fireEvent.change(screen.getByTestId("kn-find"), { target: { value: q } });
  await screen.findByTestId("kn-found");
  await waitFor(() => expect(screen.queryByText("Searching")).toBeNull());
}
const focused = (): string | null => document.activeElement?.getAttribute("data-act") ?? null;

describe("Given and Saved", () => {
  it("Given opens first: what kb gave last with its time, the rest closed behind one line", async () => {
    mount();
    await screen.findByTestId("kn-last");
    expect(titles("kn-last")).toEqual(["The tests use port 5433", "Short answers"]);
    expect(screen.getByText(/^Given last/).textContent).toMatch(/^Given last, \d\d:\d\d$/);
    expect(quiet("a")).toBe("webshop, 3 weeks ago");
    expect(quiet("b")).toBe("all projects, 3 weeks ago");
    expect(screen.queryByTestId("kn-earlier")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Earlier in this session: 1" }));
    expect(titles("kn-earlier")).toEqual(["Old carrier labels"]);
  });

  it("what is given while he reads adds no row: the heading becomes its button, in the same line", async () => {
    const { qc } = mount();
    await openRow("a");
    const heading = screen.getByText(/^Given last/).parentElement;
    recalls = [...recalls, given("w", 3, { turn_id: undefined }), given("a", 3, { turn_id: undefined })];
    await act(() => qc.invalidateQueries({ queryKey: knowledgeKey("recalls", "s1") }));
    const show = await screen.findByRole("button", { name: "2 new. Show" });
    expect(show.parentElement).toBe(heading);
    expect(titles("kn-last")).toEqual(["The tests use port 5433", "Short answers"]);
    expect(rowOf("a").hasAttribute("data-open")).toBe(true);
    fireEvent.click(show);
    expect(titles("kn-last")).toEqual(["Double orders share a code", "The tests use port 5433"]);
    expect(rowOf("a").hasAttribute("data-open")).toBe(true);
    expect(document.activeElement).toBe(tab(/^Given/));
  });

  it("Saved has the agent's memories and no document; the list he left is open the next time", async () => {
    const first = mount();
    await screen.findByTestId("kn-last");
    fireEvent.click(tab(/^Saved/));
    await screen.findByTestId("kn-saved");
    expect(titles("kn-saved")).toEqual(["Double orders share a code"]);
    expect(quiet("w")).toBe("webshop, 4 min ago");
    first.unmount();
    mount();
    expect(await screen.findByTestId("kn-saved")).toBeTruthy();
  });

  it("the number on Saved calls him, the list does not change by itself", async () => {
    localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: 0, seen: {}, open: {} }));
    mount();
    await waitFor(() => expect(tab(/^Saved/).getAttribute("aria-label")).toBe("Saved, 1 new"));
    expect(tab(/^Given/).getAttribute("aria-selected")).toBe("true");
    fireEvent.click(tab(/^Saved/));
    await waitFor(() => expect(tab(/^Saved/).getAttribute("aria-label")).toBe("Saved"));
    expect(within(rowOf("w")).getByRole("img", { name: "New" })).toBeTruthy();
  });

  it("a session kb knows nothing of yet says so, and one list that fails leaves the other and the field", async () => {
    sessionKnown = false;
    wrote = [];
    mount();
    expect(await screen.findByText("kb has given nothing to this agent yet.")).toBeTruthy();
    fireEvent.click(tab(/^Saved/));
    expect(await screen.findByText("This agent has saved nothing yet.")).toBeTruthy();
    cleanup();
    refuse = (_m, p) => (p.endsWith("/recalls") ? res({}, 500) : null);
    wrote = ["w"];
    mount();
    fireEvent.click(tab(/^Given/));
    expect((await screen.findByRole("alert")).textContent).toContain("Could not read the list.");
    expect(screen.getByTestId("kn-find")).toBeTruthy();
    refuse = null;
    sessionKnown = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByTestId("kn-last")).toBeTruthy();
  });

  it("memory text is text", async () => {
    mems.a = mem("<b>bold</b>", { sentence: "<i>s</i>" }, "<img src=x onerror=alert(1)>\nThe second line.");
    recalls = [given("a", 1)];
    mount();
    await openRow("a");
    expect(rowOf("a").querySelector("b, i, img")).toBeNull();
    expect(within(rowOf("a")).getByTestId("kn-text").textContent).toContain("<img src=x onerror=alert(1)>");
  });
});

describe("what a press does", () => {
  it("Useful: one line with Undo until the row is closed, then a pressed button that takes it away", async () => {
    mount();
    await openRow("a");
    press("a", "useful");
    expect(rowOf("a").textContent).toContain("Marked useful. kb will not ask if you still need it.");
    expect(focused()).toBe("undo");
    expect(quiet("a")).toBe("useful, webshop, 3 weeks ago");
    await waitFor(() => expect(writes()).toEqual(["PUT /api/kb/mem/memories/a/verdict"]));
    press("a", "open");
    press("a", "open");
    expect(button("a", "useful").getAttribute("aria-pressed")).toBe("true");
    press("a", "useful");
    expect(button("a", "useful").getAttribute("aria-pressed")).toBe("false");
    expect(focused()).toBe("useful");
    await waitFor(() => expect(writes()[1]).toBe("DELETE /api/kb/mem/memories/a/verdict?verdict=useful"));
  });

  it("Not useful only opens the answers: twice Enter, or a double click that lands on an answer, sets nothing aside", async () => {
    mount();
    await openRow("a");
    press("a", "not");
    expect(focused()).toBe("not");
    expect(has("a", "wrong")).toBe(true);
    // The second click of a double click, on the button that came under the pointer.
    fireEvent.click(button("a", "wrong"), { detail: 2 });
    expect(has("a", "wrong")).toBe(true);
    press("a", "not");
    expect(has("a", "wrong")).toBe(false);
    press("a", "not");
    fireEvent.keyDown(button("a", "wrong"), { key: "Escape" });
    expect(has("a", "wrong")).toBe(false);
    expect(focused()).toBe("not");
    expect(writes()).toEqual([]);
  });

  it("Wrong or old: set aside, and the row stays in its place with Undo and the correction alone", async () => {
    mount();
    await openRow("a");
    press("a", "not");
    press("a", "wrong");
    expect(rowOf("a").textContent).toContain("Set aside. kb gives it to no agent until it is corrected.");
    expect(focused()).toBe("undo");
    expect(quiet("a")).toBe("set aside, wrong or old");
    for (const gone of ["useful", "not", "more"]) expect(has("a", gone), gone).toBe(false);
    expect(titles("kn-last")).toEqual(["The tests use port 5433", "Short answers"]);
    expect(await screen.findByRole("button", { name: "Set aside 1" })).toBeTruthy();
    press("a", "undo");
    expect(focused()).toBe("useful");
    expect(quiet("a")).toBe("webshop, 3 weeks ago");
    await waitFor(() => expect(writes()).toEqual(["PUT /api/kb/mem/memories/a/verdict", "DELETE /api/kb/mem/memories/a/verdict?verdict=wrong"]));
    await waitFor(() => expect(screen.queryByRole("button", { name: /^Set aside \d/ })).toBeNull());
  });

  it("one that others get too says so before and after", async () => {
    mount();
    await openRow("b");
    press("b", "not");
    expect(button("b", "wrong").textContent).toContain("in any project");
    press("b", "wrong");
    expect(rowOf("b").textContent).toContain("Set aside in every project.");
  });

  it("Not needed here names this project and no other", async () => {
    mount();
    await openRow("a");
    press("a", "not");
    press("a", "here");
    expect(rowOf("a").textContent).toContain("kb no longer gives it to agents in webshop. No other project had it.");
    expect(quiet("a")).toBe("set aside in webshop");
    await waitFor(() => expect(calls.find((c) => c.method === "PUT")?.body).toEqual({ verdict: "not_here", project: "webshop" }));
    press("a", "undo");
    await waitFor(() => expect(writes()[1]).toBe("DELETE /api/kb/mem/memories/a/verdict?verdict=not_here&project=webshop"));
  });

  it("a terminal without a project cannot say 'here', and says why", async () => {
    mount({ project: undefined, cwd: undefined });
    await openRow("a");
    press("a", "not");
    expect((button("a", "here") as HTMLButtonElement).disabled).toBe(true);
    expect(button("a", "here").textContent).toContain("The project of this terminal is not known.");
  });

  it("while the session is asked for its project, the folder's name is not taken for it", async () => {
    const answer = fetch;
    vi.stubGlobal("fetch", vi.fn((input: unknown, init?: RequestInit) => (String(input).endsWith("/card") ? new Promise(() => {}) : answer(String(input), init))));
    mount({ project: undefined, cwd: "/w/webshop/docs" });
    await openRow("a");
    press("a", "not");
    expect((button("a", "here") as HTMLButtonElement).disabled).toBe(true);
    expect(calls.some((c) => c.url.pathname === "/api/memory/verdicts")).toBe(false);
  });

  it("a refused press puts the row back and says the server's words; what he wrote stays", async () => {
    mount();
    await openRow("a");
    refuse = (m) => (m === "GET" ? null : res({ detail: "kb is read only" }, 403));
    press("a", "not");
    press("a", "wrong");
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("kb is read only"));
    expect(quiet("a")).toBe("webshop, 3 weeks ago");
    expect(has("a", "useful")).toBe(true);
    refuse = null;
    press("a", "wrong");
    await waitFor(() => expect(mems.a.about.verdicts).toHaveLength(1));
    refuse = (m) => (m === "GET" ? null : res({ detail: "kb is read only" }, 403));
    fireEvent.change(screen.getByTestId("kn-right"), { target: { value: "it is 5434" } });
    fireEvent.blur(screen.getByTestId("kn-right"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledTimes(2));
    expect((screen.getByTestId("kn-right") as HTMLInputElement).value).toBe("it is 5434");
  });

  it("presses on one memory arrive in the order they were made", async () => {
    mount();
    await openRow("a");
    press("a", "useful");
    press("a", "undo");
    press("a", "not");
    press("a", "wrong");
    await waitFor(() => expect(writes()).toHaveLength(3));
    expect(writes().map((w) => w.split(" ")[0])).toEqual(["PUT", "DELETE", "PUT"]);
    await waitFor(() => expect(mems.a.about.verdicts?.map((v) => v.verdict)).toEqual(["wrong"]));
    expect(quiet("a")).toBe("set aside, wrong or old");
  });

  it("a report stands over the buttons; It is right closes it and Undo opens exactly that one", async () => {
    mount();
    await screen.findByTestId("kn-last");
    fireEvent.click(screen.getByRole("button", { name: /^Earlier/ }));
    expect(quiet("c")).toBe("reported, webshop, 3 weeks ago");
    await openRow("c");
    expect(screen.getByTestId("kn-report").textContent).toContain("Claude Code reported it as wrong on 26 Dec: the date is 12 January");
    press("c", "useful");
    expect(screen.getByTestId("kn-report")).toBeTruthy();
    press("c", "right");
    expect(screen.getByTestId("kn-report-closed").textContent).toContain("Report closed.");
    expect(focused()).toBe("reopen");
    press("c", "reopen");
    expect(await screen.findByTestId("kn-report")).toBeTruthy();
    await waitFor(() => expect(writes().slice(1)).toEqual(["POST /api/kb/mem/review/c/comments/r1/resolve", "POST /api/kb/mem/review/c/comments/r1/unresolve"]));
  });

  it("says what he must know before he judges", async () => {
    mems.a.about = { ...mems.a.about, below_floor: true, pinned: true };
    recalls = [given("a", 1, { used: true })];
    mount();
    await openRow("a");
    expect(rowOf("a").textContent).toContain("Agents do not get it: its importance is set too low.");
    expect(rowOf("a").textContent).toContain("The agent named it later.");
    expect(quiet("a")).toBe("webshop, 3 weeks ago, pinned");
  });

  it("one that is gone has no buttons", async () => {
    mount();
    await waitFor(() => rowOf("a"));
    delete mems.a;
    press("a", "open");
    await waitFor(() => expect(rowOf("a").textContent).toContain("This memory no longer exists."));
    expect(rowOf("a").querySelectorAll("button")).toHaveLength(1);
  });
});

describe("the agent is asked", () => {
  it("one line on the prompt, without Enter, with his words; Undo says that it may still be there", async () => {
    mems.a.title = "The tests\nuse \"port\" 5433";
    recalls = [given("a", 1)];
    const onPasted = vi.fn();
    mount({ onPasted });
    await openRow("a");
    press("a", "not");
    press("a", "wrong");
    expect(screen.getByTestId("kn-note").textContent).toBe("This session has already read it.");
    fireEvent.change(screen.getByTestId("kn-right"), { target: { value: "it is 5434" } });
    fireEvent.keyDown(screen.getByTestId("kn-right"), { key: "Enter" });
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
    const [to, text, how] = h.sendText.mock.calls[0] as [{ termId: string }, string, { enter: boolean }];
    expect(to.termId).toBe("t1");
    expect(how).toEqual({ enter: false });
    expect(text).not.toMatch(/[\r\n]/);
    expect(text).toContain("The kb memory a \"The tests use 'port' 5433\" is wrong or old. What is right: it is 5434.");
    await waitFor(() => expect(screen.getByTestId("kn-note").textContent).toBe("Ready to send. You press Enter."));
    expect(onPasted).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(mems.a.about.verdicts?.[0].note).toBe("it is 5434"));
    press("a", "undo");
    expect(rowOf("a").textContent).toContain("The request may still be on the prompt.");
  });

  it("the sheet of a phone closes with the request: when he is back, its Undo still says so", async () => {
    const first = mount();
    await openRow("a");
    press("a", "not");
    press("a", "wrong");
    press("a", "ask");
    await waitFor(() => expect(screen.getByTestId("kn-note").textContent).toBe("Ready to send. You press Enter."));
    first.unmount();
    mount();
    await openRow("a");
    press("a", "undo");
    expect(rowOf("a").textContent).toContain("The request may still be on the prompt.");
  });

  it("Put on the prompt is the reference, without Enter", async () => {
    mount();
    await openRow("a");
    fireEvent.click(button("a", "more"));
    fireEvent.click(screen.getByTestId("kn-put"));
    await waitFor(() => expect(h.sendText).toHaveBeenCalledWith(expect.anything(), "[The tests use port 5433] (mem/m/a.html)", { enter: false }));
  });

  it("a terminal that has ended has nobody to ask; judging works", async () => {
    terms = [termRow("t1", { pane_dead: true })];
    mount();
    await openRow("a");
    fireEvent.click(button("a", "more"));
    await waitFor(() => expect((screen.getByTestId("kn-put") as HTMLButtonElement).disabled).toBe(true));
    expect(screen.getByText("This terminal has ended.")).toBeTruthy();
    press("a", "not");
    press("a", "wrong");
    expect((button("a", "ask") as HTMLButtonElement).disabled).toBe(true);
    await waitFor(() => expect(mems.a.about.verdicts).toHaveLength(1));
  });
});

describe("Correct it myself", () => {
  async function correct(): Promise<void> {
    await openRow("a");
    press("a", "not");
    press("a", "wrong");
    fireEvent.change(screen.getByTestId("kn-right"), { target: { value: "It is 5434." } });
    press("a", "mine");
  }

  it("his words over the old text; it takes the old one's place, and Undo brings it back as it was", async () => {
    mount();
    await correct();
    const text = screen.getByTestId("kn-form-text") as HTMLTextAreaElement;
    expect(text.value).toBe(`It is 5434.\n${mems.a.text}`);
    expect((screen.getByTestId("kn-form-sentence") as HTMLInputElement).value).toBe("It is 5434.");
    expect(screen.getByTestId("kn-target").textContent).toBe("For webshop, as before. It takes the place of the old one.");
    fireEvent.change(text, { target: { value: "It is 5434." } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect((await screen.findByTestId("kn-corrected")).textContent).toContain("Corrected. Agents get the new one: It is 5434.");
    expect(calls.find((c) => c.url.pathname.endsWith("/artifacts"))?.body).toEqual({ title: "It is 5434.", body: "It is 5434.", summary: "It is 5434.", session_id: "s1", supersedes: "a", author: "you" });
    expect(quiet("a")).toBe("corrected");
    expect(focused()).toBe("open");
    press("a", "undo");
    expect(screen.queryByTestId("kn-corrected")).toBeNull();
    // It was set aside before, and is so again.
    expect(quiet("a")).toBe("set aside, wrong or old");
    await waitFor(() => expect(writes().at(-1)).toBe("DELETE /api/kb/mem/memories/fresh/replaces"));
  });

  it("Save is off until the text differs from the old one", async () => {
    mount();
    await openRow("a");
    fireEvent.click(button("a", "more"));
    fireEvent.click(screen.getByTestId("kn-correct"));
    const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
    const text = screen.getByTestId("kn-form-text") as HTMLTextAreaElement;
    expect(text.value).toBe(mems.a.text);
    expect((screen.getByTestId("kn-form-sentence") as HTMLInputElement).value).toBe("The tests use port 5433, in short.");
    expect(save.disabled).toBe(true);
    fireEvent.change(text, { target: { value: `${mems.a.text} ` } });
    expect(save.disabled).toBe(true);
    fireEvent.change(text, { target: { value: `${mems.a.text} And one more.` } });
    expect(save.disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(focused()).toBe("open");
    expect(writes()).toEqual([]);
  });

  it("a correction somebody else wrote is only linked", async () => {
    mems.a.about = { ...mems.a.about, replaced_by: { kb: "mem", id: "other", title: "It is 5434", source_relative: "m/other.html" } };
    mount();
    await openRow("a");
    const line = screen.getByTestId("kn-corrected");
    expect(within(line).getByRole("link", { name: "It is 5434" }).getAttribute("href")).toContain("m/other.html");
    expect(has("a", "undo")).toBe(false);
  });

  it("his own correction has its Undo also after he left the tab, without a session too", async () => {
    const first = mount({ harness: "shell", sid: undefined });
    await find("port");
    await openRow("a");
    fireEvent.click(button("a", "more"));
    fireEvent.click(screen.getByTestId("kn-correct"));
    fireEvent.change(screen.getByTestId("kn-form-text"), { target: { value: "The port is 5434." } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByTestId("kn-corrected");
    first.unmount();
    mount({ harness: "shell", sid: undefined });
    // The field has his words still.
    await waitFor(() => rowOf("a"));
    press("a", "open");
    await screen.findByTestId("kn-corrected");
    press("a", "undo");
    await waitFor(() => expect(writes().at(-1)).toBe("DELETE /api/kb/mem/memories/fresh/replaces"));
  });

  it("a correction of this session has its Undo; that of a guessed one may be somebody else's", async () => {
    mems.a.about = { ...mems.a.about, replaced_by: { kb: "mem", id: "w", title: "Double orders share a code", source_relative: "m/w.html" } };
    mount();
    await openRow("a");
    await waitFor(() => expect(has("a", "undo")).toBe(true));
    cleanup();
    calls = [];
    mount({ presumed: true });
    await openRow("a");
    await waitFor(() => expect(calls.some((c) => c.url.pathname === "/api/kbs")).toBe(true));
    await act(() => new Promise((r) => setTimeout(r, 20)));
    expect(screen.getByTestId("kn-corrected")).toBeTruthy();
    expect(has("a", "undo")).toBe(false);
  });

  it("a guessed session is never written into a memory", async () => {
    mount({ presumed: true });
    expect(screen.getByTestId("binding-caption")).toBeTruthy();
    await correct();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByTestId("kn-corrected");
    expect(calls.find((c) => c.url.pathname.endsWith("/artifacts"))?.body).not.toHaveProperty("session_id");
  });
});

describe("Find or add", () => {
  it("the results take the place of the lists; Esc brings them back as they were", async () => {
    mount();
    await openRow("a");
    fireEvent.click(screen.getByRole("button", { name: /^Earlier/ }));
    await find("labels");
    expect(titles("kn-results")).toEqual(["Old carrier labels"]);
    expect(tabsShown()).toBe(false);
    const q = calls.find((c) => c.url.pathname === "/api/memory/recall")!.url.searchParams;
    expect(Object.fromEntries(q)).toMatchObject({ q: "labels", scope: "all", project: "memory-webshop", visible_to: "webshop,memory-webshop", here: "webshop", with_set_aside: "true" });
    expect(q.has("session")).toBe(false);
    fireEvent.keyDown(screen.getByTestId("kn-find"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("kn-found")).toBeNull());
    expect(tabsShown()).toBe(true);
    expect(rowOf("a").hasAttribute("data-open")).toBe(true);
    expect(screen.getByTestId("kn-earlier")).toBeTruthy();
    expect((screen.getByTestId("kn-find") as HTMLInputElement).value).toBe("");
  });
  const tabsShown = (): boolean => screen.getAllByRole("tab", { hidden: true })[0].closest("[hidden]") === null;

  it("says where nothing was found; every project has more, and there 'Not needed here' is no answer", async () => {
    mount();
    await find("night");
    expect(screen.getByText("Nothing found in webshop.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Search every project" }));
    await waitFor(() => expect(titles("kn-results")).toEqual(["The site tests run at night"]));
    expect(screen.queryByRole("button", { name: "Search every project" })).toBeNull();
    expect(quiet("site")).toBe("site, 3 weeks ago");
    await openRow("site");
    press("site", "not");
    expect(has("site", "wrong")).toBe(true);
    expect(has("site", "here")).toBe(false);
  });

  it("a found one that he sets aside stays in its place", async () => {
    const { qc } = mount();
    await find("port");
    await openRow("a");
    press("a", "not");
    press("a", "wrong");
    await waitFor(() => expect(mems.a.about.verdicts).toHaveLength(1));
    await act(() => qc.invalidateQueries({ queryKey: ["memories"] }));
    expect(titles("kn-results")).toEqual(["The tests use port 5433"]);
    expect(quiet("a")).toBe("set aside, wrong or old");
  });

  it("saves what he typed: who gets it is said before, and the new one stands on top with Undo", async () => {
    mount();
    await find("port");
    fireEvent.click(screen.getByRole("button", { name: "Save this as a memory" }));
    expect((screen.getByTestId("kn-form-text") as HTMLTextAreaElement).value).toBe("port");
    expect(screen.getByTestId("kn-target").textContent).toBe("For webshop.");
    fireEvent.change(screen.getByTestId("kn-form-text"), { target: { value: "The port moved. It is 5434 now." } });
    expect((screen.getByTestId("kn-form-sentence") as HTMLInputElement).value).toBe("The port moved.");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(titles("kn-results")[0]).toBe("The port moved. It is 5434 now."));
    expect(calls.find((c) => c.method === "POST")?.url.pathname).toBe("/api/kb/memory-webshop/artifacts");
    const row = document.querySelector<HTMLElement>('[data-key="memory-webshop/fresh"]')!;
    expect(row.textContent).toContain("Saved.");
    expect(row.contains(document.activeElement)).toBe(true);
    fireEvent.click(within(row).getByRole("button", { name: "Undo: saved" }));
    expect(titles("kn-results")).toEqual(["The tests use port 5433"]);
    expect(document.activeElement).toBe(screen.getByTestId("kn-find"));
    await waitFor(() => expect(writes().at(-1)).toBe("DELETE /api/kb/memory-webshop/artifacts/fresh"));
  });

  it("a saved one that was found meanwhile is gone with its Undo", async () => {
    const { qc } = mount();
    fireEvent.change(screen.getByTestId("kn-find"), { target: { value: "refunds" } });
    await screen.findByText("Nothing found in webshop.");
    fireEvent.click(screen.getByRole("button", { name: "Save this as a memory" }));
    fireEvent.change(screen.getByTestId("kn-form-text"), { target: { value: "Refunds take 14 days." } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(titles("kn-results")).toEqual(["Refunds take 14 days."]));
    await act(() => qc.invalidateQueries({ queryKey: ["memories", "find"] }));
    expect(titles("kn-results")).toEqual(["Refunds take 14 days."]);
    fireEvent.click(screen.getByRole("button", { name: "Undo: saved" }));
    expect(document.querySelector('[data-key="memory-webshop/fresh"]')).toBeNull();
    await waitFor(() => expect(writes().at(-1)).toBe("DELETE /api/kb/memory-webshop/artifacts/fresh"));
  });

  it("a saved one stands over the search it came from and over no other", async () => {
    mount();
    await find("refunds");
    fireEvent.click(screen.getByRole("button", { name: "Save this as a memory" }));
    fireEvent.change(screen.getByTestId("kn-form-text"), { target: { value: "Refunds take 14 days." } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(titles("kn-results")).toEqual(["Refunds take 14 days."]));
    fireEvent.change(screen.getByTestId("kn-find"), { target: { value: "port" } });
    await waitFor(() => expect(titles("kn-results")).toEqual(["The tests use port 5433"]));
    fireEvent.change(screen.getByTestId("kn-find"), { target: { value: "zebra" } });
    expect(await screen.findByText("Nothing found in webshop.")).toBeTruthy();
  });

  it("a form that comes back with the tab leaves the keyboard where it is; one he opens takes it", async () => {
    const first = mount();
    await find("port");
    fireEvent.click(screen.getByRole("button", { name: "Save this as a memory" }));
    expect(document.activeElement).toBe(screen.getByTestId("kn-form-text"));
    fireEvent.change(screen.getByTestId("kn-form-text"), { target: { value: "half a thought" } });
    first.unmount();
    mount();
    expect(screen.getByTestId("kn-form-text")).toBeTruthy();
    expect(document.activeElement).toBe(document.body);
  });

  it("the unsent memory is there again when he comes back, and Cancel ends it", async () => {
    const first = mount();
    await find("port");
    fireEvent.click(screen.getByRole("button", { name: "Save this as a memory" }));
    fireEvent.change(screen.getByTestId("kn-form-text"), { target: { value: "half a thought" } });
    first.unmount();
    mount();
    expect((screen.getByTestId("kn-form-text") as HTMLTextAreaElement).value).toBe("half a thought");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("kn-form")).toBeNull();
    cleanup();
    mount();
    expect(screen.queryByTestId("kn-form")).toBeNull();
  });

  it("a shell has the field alone, and nobody to ask", async () => {
    mount({ harness: "shell", sid: undefined });
    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.getByText("Find what kb knows about webshop.")).toBeTruthy();
    expect(screen.queryByTestId("kn-session")).toBeNull();
    await find("port");
    await openRow("a");
    fireEvent.click(button("a", "more"));
    expect(screen.queryByTestId("kn-put")).toBeNull();
    press("a", "not");
    press("a", "wrong");
    expect(has("a", "ask")).toBe(false);
    expect(has("a", "mine")).toBe(true);
  });
});

describe("Set aside", () => {
  it("lists what is set aside, with Undo however old; the row stays until he comes back", async () => {
    mems.a.about = { ...mems.a.about, verdicts: [{ verdict: "wrong", by: "you", at: NOW - 90 * DAY, note: "it is 5434" }] };
    mems.b.about = { ...mems.b.about, verdicts: [{ verdict: "not_here", project: "webshop", by: "you", at: NOW }] };
    const { qc } = mount();
    fireEvent.click(await screen.findByRole("button", { name: "Set aside 2" }));
    expect(screen.getByText("Set aside for webshop")).toBeTruthy();
    expect(focused()).toBe("back");
    await waitFor(() => expect(titles("kn-aside-rows")).toHaveLength(2));
    await openRow("a");
    expect((within(screen.getByTestId("kn-aside")).getByTestId("kn-right") as HTMLInputElement).value).toBe("it is 5434");
    press("a", "undo");
    await waitFor(() => expect(mems.a.about.verdicts).toEqual([]));
    await waitFor(() => expect(quiet("a")).toBe("webshop, 3 weeks ago"));
    expect(titles("kn-aside-rows")).toHaveLength(2);
    // The list is read once more, without it: what the row says is still his press.
    await new Promise((r) => setTimeout(r, 5));
    await act(() => qc.invalidateQueries({ queryKey: ASIDE_KEY }));
    expect(quiet("a")).toBe("webshop, 3 weeks ago");
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByRole("button", { name: "Set aside 1" })).toBeTruthy();
    expect(focused()).toBe("aside");
  });
});

describe("what was read last counts", () => {
  it("a verdict from another window shows when kb says so", async () => {
    const { qc } = mount();
    await openRow("a");
    press("a", "useful");
    await waitFor(() => expect(mems.a.about.verdicts).toHaveLength(1));
    press("a", "open");
    press("a", "open");
    mems.a.about = { ...mems.a.about, verdicts: [{ verdict: "wrong", by: "you", at: NOW }] };
    await new Promise((r) => setTimeout(r, 5));
    await act(() => qc.invalidateQueries({ queryKey: memoryKey("mem", "a") }));
    await waitFor(() => expect(quiet("a")).toBe("set aside, wrong or old"));
  });
});
