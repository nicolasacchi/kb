import { afterEach, describe, expect, it, vi } from "vitest";
import type { KbSummary } from "../../../api/generated/KbSummary";
import { KnowledgeHttpError, fetchKnowledgeRecalls, findMemories, findScope } from "./knowledgeApi";

function stub(status: number, json: () => Promise<unknown>) {
  const f = vi.fn(async () => ({ ok: status >= 200 && status < 300, status, statusText: "x", json }));
  vi.stubGlobal("fetch", f);
  return f;
}
afterEach(() => vi.unstubAllGlobals());

describe("knowledgeApi", () => {
  it("maps 404 to not-captured", async () => {
    stub(404, async () => ({}));
    expect(await fetchKnowledgeRecalls("s1")).toEqual({ kind: "not-captured" });
  });
  it("returns the body on 200", async () => {
    stub(200, async () => ({ recalls: [] }));
    expect(await fetchKnowledgeRecalls("s1")).toEqual({ kind: "ok", data: { recalls: [] } });
  });
  it("throws a typed error on 500", async () => {
    stub(500, async () => ({}));
    await expect(fetchKnowledgeRecalls("s1")).rejects.toBeInstanceOf(KnowledgeHttpError);
  });
  it("throws on bad JSON", async () => {
    stub(200, async () => {
      throw new SyntaxError("bad");
    });
    await expect(fetchKnowledgeRecalls("s1")).rejects.toBeInstanceOf(KnowledgeHttpError);
  });
  it("the search asks as the project's agents do, finds what is set aside, and never names the session", async () => {
    const f = stub(200, async () => ({ hits: [], ms: 1 }));
    await findMemories("abc", { project: "memory-webshop", visibleTo: "webshop,memory-webshop", here: "webshop" });
    const q = new URL(String((f.mock.calls[0] as unknown[])[0]), "http://kb.test").searchParams;
    expect(Object.fromEntries(q)).toEqual({ q: "abc", scope: "all", limit: "20", project: "memory-webshop", visible_to: "webshop,memory-webshop", here: "webshop", with_set_aside: "true" });
  });
});

describe("findScope", () => {
  const kb = (name: string, memory_scope: string | null, over: Partial<KbSummary> = {}): KbSummary =>
    ({ name, path: `/x/${name}`, doc_count: 0, last_index_at: null, newest_doc_at: null, memory_scope, default_search_category: null, code_url: null, embedding_model: null, project_slugs: [], paused: false, kind: "memory", ...over }) as KbSummary;
  it("is the project's corpus and the shared ones", () => {
    const own = { project: "memory-webshop", visibleTo: "webshop,memory-webshop", here: "webshop" };
    expect(findScope([kb("memory", "global"), kb("memory-webshop", "project")], "webshop", false)).toEqual(own);
    // Without a corpus of its own the same filters leave the shared ones, without those of others.
    expect(findScope([kb("memory", "global")], "webshop", false)).toEqual(own);
    expect(findScope(null, "webshop", false)).toEqual(own);
  });
  it("follows an alias", () => {
    expect(findScope([kb("memory", "global"), kb("memory-shop", "project", { project_slugs: ["webshop"] })], "webshop", false)).toEqual({ project: "memory-shop", visibleTo: "webshop,memory-shop", here: "webshop" });
  });
  it("sends no filter that would read nothing: the sessions corpus is no shared memory", () => {
    expect(findScope([kb("notes", null), kb("sessions", "global")], "webshop", false)).toEqual({ here: "webshop" });
    expect(findScope([kb("talks", "global", { default_search_category: "memory-session" })], "webshop", false)).toEqual({ here: "webshop" });
  });
  it("every project: only what is set aside here is still marked; no project: nothing", () => {
    expect(findScope([kb("memory", "global")], "webshop", true)).toEqual({ here: "webshop" });
    expect(findScope([kb("memory", "global")], null, false)).toEqual({});
  });
});
