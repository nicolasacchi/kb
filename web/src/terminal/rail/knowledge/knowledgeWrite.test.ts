import { afterEach, describe, expect, it, vi } from "vitest";
import type { KbSummary } from "../../../api/generated/KbSummary";
import {
  KnowledgeWriteError,
  cwdSlug,
  correctBody,
  projectCorpus,
  rememberBody,
  rememberToKb,
  resolveRememberTarget,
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
    expect((t as RememberTarget).caption).toBe("For kb.");
  });
  it("a corpus that names the project in project_slugs is its corpus", () => {
    const shop = { ...kb("memory-shop", "project"), project_slugs: ["webshop"] };
    expect(projectCorpus([kb("memory-webshop", "project"), shop], "webshop")).toBe("memory-shop");
    expect(resolveRememberTarget([kb("memory", "global"), shop], "webshop")).toMatchObject({ kb: "memory-shop", scope: "project", caption: "For webshop." });
    expect(projectCorpus([shop], "other")).toBeUndefined();
  });
  it("a project-named corpus that is not project-scoped does not win", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("memory-kb", "global")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory", linked_kbs: [] });
  });
  it("global is linked to a kb named exactly the slug", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("kb"), kb("other")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory", scope: "global", linked_kbs: ["kb"] });
    expect((t as RememberTarget).caption).toBe("For kb.");
  });
  it("plain global when no kb carries the slug", () => {
    const t = resolveRememberTarget([kb("memory", "global"), kb("other")], "kb");
    expect(t).toMatchObject({ kind: "ok", kb: "memory", linked_kbs: [] });
    expect((t as RememberTarget).caption).toBe("For kb. Others get it only when a question names kb.");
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

describe("correctBody", () => {
  it("names the old memory and nothing it should take over from it", () => {
    const b = correctBody({ text: " The port is 5433.\nNot 5432. ", summary: " The port is 5433. ", sid: "s1", old: "m1" });
    expect(b).toEqual({ title: "The port is 5433.", body: "The port is 5433.\nNot 5432.", summary: "The port is 5433.", session_id: "s1", supersedes: "m1", author: "you" });
    expect(Object.keys(correctBody({ text: "t", summary: "s", old: "m1" })).sort()).toEqual(["author", "body", "summary", "supersedes", "title"]);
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

describe("visibilityFor (KNOWMIN)", () => {
  it("is global only for a global corpus with nothing linked, and always agrees with the body", () => {
    const t = (scope: "project" | "global", linked_kbs: string[]): RememberTarget => ({ kind: "ok", kb: "m", scope, linked_kbs, caption: "" });
    // CLI parity (resolve_visibility): project corpus, no auto-link -> (true, []).
    expect(visibilityFor(t("project", []))).toEqual({ global: true, linked_kbs: [] });
    expect(visibilityFor(t("global", ["kb"]))).toEqual({ global: false, linked_kbs: ["kb"] });
    expect(visibilityFor(t("global", []))).toEqual({ global: true, linked_kbs: [] });
    for (const tg of [t("project", []), t("global", ["kb"]), t("global", [])]) {
      const b = rememberBody({ text: "x", summary: "s", target: tg });
      expect({ global: b.global, linked_kbs: b.linked_kbs }).toEqual(visibilityFor(tg));
    }
  });
});
