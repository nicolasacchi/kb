import { afterEach, describe, expect, it, vi } from "vitest";
import type { KbSummary } from "../../../api/generated/KbSummary";
import {
  KnowledgeWriteError,
  cwdSlug,
  findOpenFlag,
  flagMemory,
  rememberBody,
  rememberToKb,
  resolveProjectSlug,
  resolveRememberTarget,
  isPlainGlobal,
  visibilityFor,
  type RememberTarget,
} from "./knowledgeWrite";

const kb = (name: string, memory_scope: string | null = null): KbSummary =>
  ({ name, path: `/x/${name}`, doc_count: 0, last_index_at: null, newest_doc_at: null, memory_scope, default_search_category: null, code_url: null, embedding_model: null, project_slugs: [], paused: false, kind: memory_scope === null ? "documents" : "memory" });

afterEach(() => vi.unstubAllGlobals());

describe("target ladder", () => {
  it("a memory-<slug> project corpus wins over global", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("memory-kb", "project"), kb("kb")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory-kb", scope: "project", linked_kbs: [] });
    expect((t as RememberTarget).caption).toBe("Will save to memory-kb (project)");
  });
  it("a project-named corpus that is not project-scoped does not win", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("memory-kb", "global")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory", linked_kbs: [] });
  });
  it("global is linked to a kb named exactly the slug", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("kb"), kb("other")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory", scope: "global", linked_kbs: ["kb"] });
    expect((t as RememberTarget).caption).toBe("Will save to memory, linked to kb");
  });
  it("plain global when no kb carries the slug", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("other")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory", linked_kbs: [] });
    expect((t as RememberTarget).caption).toBe("Will save to memory (shared), tagged kb");
    // The project's own sessions find it by that tag.
    expect(rememberBody({ text: "t", summary: "s", target: t as RememberTarget }).tags).toEqual(["kb"]);
  });
  it("prefers the corpus called memory among several globals, else refuses", () => {
    expect(resolveRememberTarget([kb("sessions-mem", "global"), kb("memory", "global")], "x")).toMatchObject({ kb: "memory" });
    expect(resolveRememberTarget([kb("a", "global"), kb("b", "global")], "x").kind).toBe("none");
  });
  it("a lone global is taken whatever it is called", () => {
    expect(resolveRememberTarget([kb("notes-mem", "global")], "x")).toMatchObject({ kind: "ok", kb: "notes-mem" });
  });
  it("none without a global corpus or without a slug", () => {
    expect(resolveRememberTarget([kb("kb")], "kb")).toMatchObject({ kind: "none" });
    expect(resolveRememberTarget([kb("memory", "global")], undefined)).toMatchObject({ kind: "none" });
  });
});

describe("project slug", () => {
  it("slugifies the cwd basename like the CLI", () => {
    expect(cwdSlug("/home/u/My_App/")).toBe("my-app");
    expect(cwdSlug(undefined)).toBe("");
  });
  it("cwd wins over the session project key", () => {
    expect(resolveProjectSlug({ cwd: "/w/proj", projectKey: "-w-other", kbs: [kb("other")] })).toEqual({ kind: "slug", slug: "proj" });
  });
  it("the key is accepted only on exactly one trailing-segment match", () => {
    const kbs = [kb("memory-kb", "project"), kb("memory", "global")];
    expect(resolveProjectSlug({ projectKey: "-home-u-project-kb", kbs })).toEqual({ kind: "slug", slug: "kb" });
    // two candidates both match: never guess
    const two = [kb("memory-kb", "project"), kb("kb"), kb("my-kb")];
    expect(resolveProjectSlug({ projectKey: "-home-u-my-kb", kbs: two }).kind).toBe("unknown");
    expect(resolveProjectSlug({ projectKey: "-home-u-nothing", kbs }).kind).toBe("unknown");
    expect(resolveProjectSlug({ kbs }).kind).toBe("unknown");
  });
});

describe("rememberBody", () => {
  const linked: RememberTarget = { kind: "ok", kb: "memory", scope: "global", linked_kbs: ["kb"], caption: "" };
  it("carries session, links, summary and the you role", () => {
    const b = rememberBody({ text: "  line one\nmore ", summary: " sum ", sid: "s1", target: linked });
    expect(b).toEqual({ title: "line one", body: "line one\nmore", summary: "sum", session_id: "s1", global: false, linked_kbs: ["kb"], author: "you" });
  });
  it("omits session_id when unbound; global is true exactly when nothing is linked (CLI parity)", () => {
    const plain: RememberTarget = { ...linked, linked_kbs: [] };
    const b = rememberBody({ text: "t", summary: "s", target: plain });
    expect("session_id" in b).toBe(false);
    expect(b.global).toBe(true);
    expect(rememberBody({ text: "t", summary: "s", target: { ...plain, scope: "project", kb: "memory-kb" } }).global).toBe(true);
    expect(rememberBody({ text: "t", summary: "s", target: linked }).global).toBe(false);
  });
});

function stub(handler: (url: string, init?: RequestInit) => Response): Array<{ url: string; init?: RequestInit }> {
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      return handler(url, init);
    }),
  );
  return calls;
}
const json = (body: unknown, status = 200, ct = "application/json") =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": ct } });

describe("rememberToKb", () => {
  it("POSTs the body to the artifacts route", async () => {
    const calls = stub(() => json({ id: "i", path: "p" }, 201));
    const body = rememberBody({ text: "t", summary: "s", sid: "s1", target: { kind: "ok", kb: "m", scope: "global", linked_kbs: [], caption: "" } });
    await expect(rememberToKb("mem ory", body)).resolves.toEqual({ id: "i", path: "p" });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/kb/mem%20ory/artifacts");
    expect(calls[0].init?.method).toBe("POST");
    expect(JSON.parse(String(calls[0].init?.body))).toEqual(body);
  });
  it("a rejected ingest surfaces problem detail, falling back to title then status", async () => {
    stub(() => json({ title: "Bad", detail: "linked_kbs: unknown kb 'x'" }, 400, "application/problem+json"));
    const b = rememberBody({ text: "t", summary: "s", target: { kind: "ok", kb: "m", scope: "global", linked_kbs: ["x"], caption: "" } });
    await expect(rememberToKb("m", b)).rejects.toMatchObject({ status: 400, message: "linked_kbs: unknown kb 'x'" });
    stub(() => json({ title: "Bad" }, 400, "application/problem+json"));
    await expect(rememberToKb("m", b)).rejects.toMatchObject({ message: "Bad" });
    stub(() => new Response("oops", { status: 500, statusText: "Server Error" }));
    await expect(rememberToKb("m", b)).rejects.toBeInstanceOf(KnowledgeWriteError);
  });
});

describe("flagMemory", () => {
  it("files exactly one [kb-flag] comment when none is open", async () => {
    const calls = stub((url) => (url.includes("/reviews") ? json({ comments: [{ comment_id: "c1", body: "ordinary" }] }) : json({ id: "c2" }, 201)));
    await flagMemory("mem", "id1", "  stale  ");
    const posts = calls.filter((c) => c.init?.method === "POST");
    expect(posts).toHaveLength(1);
    expect(posts[0].url).toBe("/api/kb/mem/review/id1/comments");
    expect(JSON.parse(String(posts[0].init?.body))).toEqual({ body: "[kb-flag] stale", anchor: { kind: "file" }, author: "you" });
    const read = calls.find((c) => c.url.includes("/reviews"))!;
    expect(read.url).toContain("status=open");
    expect(read.url).toContain("artifact_id=id1");
  });
  it("an open flag means no write and a typed already-flagged", async () => {
    const calls = stub(() => json({ comments: [{ comment_id: "c9", body: "[kb-flag] earlier" }] }));
    await expect(flagMemory("mem", "id1", "again")).rejects.toMatchObject({ code: "already-flagged" });
    expect(calls.filter((c) => c.init?.method === "POST")).toHaveLength(0);
    await expect(findOpenFlag("mem", "id1")).resolves.toBe("c9");
  });
  it("a failed write is a typed error with the detail", async () => {
    stub((url) => (url.includes("/reviews") ? json({ comments: [] }) : json({ title: "Boom", detail: "disk full" }, 500, "application/problem+json")));
    await expect(flagMemory("mem", "id1", "r")).rejects.toMatchObject({ name: "KnowledgeWriteError", status: 500, message: "disk full" });
  });
  it("a failed dedup read writes nothing", async () => {
    const calls = stub(() => new Response("x", { status: 500, statusText: "Err" }));
    await expect(flagMemory("mem", "id1", "r")).rejects.toMatchObject({ status: 500 });
    expect(calls.filter((c) => c.init?.method === "POST")).toHaveLength(0);
  });
  it("refuses an empty reason before any request", async () => {
    const calls = stub(() => json({}));
    await expect(flagMemory("mem", "id1", "   ")).rejects.toBeInstanceOf(KnowledgeWriteError);
    expect(calls).toHaveLength(0);
  });
});

describe("visibilityFor (KNOWMIN)", () => {
  it("is global only for a global corpus with nothing linked, and always agrees with the body", () => {
    const t = (scope: "project" | "global", linked_kbs: string[]): RememberTarget => ({ kind: "ok", kb: "m", scope, linked_kbs, caption: "" });
    // CLI parity (resolve_visibility): project corpus, no auto-link -> (true, []).
    expect(visibilityFor(t("project", []))).toEqual({ global: true, linked_kbs: [] });
    expect(isPlainGlobal(t("project", []))).toBe(false);
    expect(isPlainGlobal(t("global", []))).toBe(true);
    expect(isPlainGlobal(t("global", ["kb"]))).toBe(false);
    expect(visibilityFor(t("global", ["kb"]))).toEqual({ global: false, linked_kbs: ["kb"] });
    expect(visibilityFor(t("global", []))).toEqual({ global: true, linked_kbs: [] });
    for (const tg of [t("project", []), t("global", ["kb"]), t("global", [])]) {
      const b = rememberBody({ text: "x", summary: "s", target: tg });
      expect({ global: b.global, linked_kbs: b.linked_kbs }).toEqual(visibilityFor(tg));
    }
  });
});
