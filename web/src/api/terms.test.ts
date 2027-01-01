import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  isNotStale,
  killTerm,
  launchTerm,
  listTerms,
  listTermsEnvelope,
  getFileDelete,
  getFullscreenHarnesses,
  getTermsLimit,
  mintTicket,
  decodeTermRow,
  patchTerm,
  readTermScreen,
  setTermLook,
  TERMINAL_INTENT_HEADER,
  TERMINAL_INTENT_VALUE,
  TermsApiError,
  wsUrl,
} from "./terms";
import { setDaemonBase } from "./base";
import { toldLook } from "../terminal/toldLook";
import { loadTermsGoldens } from "../test/hostileWire";

interface Call {
  url: string;
  init?: RequestInit;
}

function mockFetch(handler: (url: string) => Response | Promise<Response>) {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string | URL, init?: RequestInit) => {
      calls.push({ url: String(url), init });
      return handler(String(url));
    }),
  );
  return calls;
}

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function header(init: RequestInit | undefined, name: string): string | undefined {
  const h = init?.headers as Record<string, string> | undefined;
  return h?.[name];
}

describe("terms API", () => {
  afterEach(() => vi.unstubAllGlobals());
  beforeEach(() => {
    vi.stubGlobal("location", { protocol: "http:", host: "127.0.0.1:4737" });
  });

  it("pins the intent-header pair as literals (crates/kb-server/src/terminal/gate.rs)", () => {
    expect(TERMINAL_INTENT_HEADER).toBe("X-Kb-Intent");
    expect(TERMINAL_INTENT_VALUE).toBe("terminal");
  });

  it("mintTicket POSTs with the intent header and no Authorization/X-Kb-Token", async () => {
    const calls = mockFetch(() =>
      jsonResponse(200, { ticket: "a".repeat(32), expires_in: 30, term: "abc123" }),
    );
    const ticket = await mintTicket("abc123");
    expect(ticket.ticket).toBe("a".repeat(32));
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/abc123/ticket");
    const init = calls[0].init!;
    expect(init.method).toBe("POST");
    expect(header(init, "X-Kb-Intent")).toBe("terminal");
    expect(header(init, "Accept")).toBe("application/json");
    expect(header(init, "Authorization")).toBeUndefined();
    expect(header(init, "X-Kb-Token")).toBeUndefined();
    expect(header(init, "Origin")).toBeUndefined();
    expect(init.body).toBe("{}");
  });

  it("launchTerm POSTs the JSON body with the intent header and returns the runner confirm", async () => {
    const calls = mockFetch(() => jsonResponse(201, { id: "t9", cols: 120, rows: 40 }));
    const out = await launchTerm({ harness: "claude", cwd: "/work/p", handoff_from: "sid-1" });
    expect(out).toEqual({ id: "t9", cols: 120, rows: 40 });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms");
    const init = calls[0].init!;
    expect(init.method).toBe("POST");
    expect(header(init, "X-Kb-Intent")).toBe("terminal");
    expect(header(init, "Accept")).toBe("application/json");
    expect(header(init, "Content-Type")).toBe("application/json");
    expect(header(init, "Authorization")).toBeUndefined();
    expect(header(init, "X-Kb-Token")).toBeUndefined();
    expect(JSON.parse(String(init.body))).toEqual({
      harness: "claude",
      cwd: "/work/p",
      handoff_from: "sid-1",
    });
  });

  it("launchTerm throws TermsApiError with the problem reason on non-2xx", async () => {
    mockFetch(() =>
      jsonResponse(400, {
        type: "urn:kb:errors:bad-request",
        title: "Bad Request",
        detail: "invalid handoff_from",
      }),
    );
    await expect(
      launchTerm({ harness: "claude", cwd: "/work/p", handoff_from: "bad id" }),
    ).rejects.toMatchObject({
      name: "TermsApiError",
      status: 400,
      type: "urn:kb:errors:bad-request",
      message: "Bad Request: invalid handoff_from",
    });
  });

  it("listTerms GETs /api/terms and unwraps the {terms} envelope", async () => {
    const calls = mockFetch(() => jsonResponse(200, { terms: [{ id: "t1" }] }));
    const rows = await listTerms();
    expect(rows.map((r) => r.id)).toEqual(["t1"]);
    expect(calls[0].url).toBe("/api/terms");
    expect(calls[0].init?.method).toBeUndefined();
  });

  it("listTermsEnvelope says that a session can be moved here only for a plain true", async () => {
    for (const [move_in, want] of [[true, true], [false, false], ["true", false], [undefined, false]] as const) {
      vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ terms: [], move_in }), { status: 200 })));
      expect((await listTermsEnvelope()).moveIn).toBe(want);
    }
  });

  it("a file can be deleted only when the list says a plain true, and each read says it anew", async () => {
    for (const [file_delete, want] of [[true, true], ["true", false], [true, true], [undefined, false]] as const) {
      mockFetch(() => jsonResponse(200, { terms: [], file_delete }));
      await listTerms();
      expect(getFileDelete()).toBe(want);
    }
  });

  it("listTermsEnvelope keeps the limit only when both fields are valid", async () => {
    mockFetch(() => jsonResponse(200, { terms: [], max_terms: 8, live_count: 3 }));
    expect((await listTermsEnvelope()).limit).toEqual({ max: 8, live: 3 });
    mockFetch(() => jsonResponse(200, { terms: [], max_terms: 0, live_count: 0 }));
    expect((await listTermsEnvelope()).limit).toEqual({ max: 0, live: 0 });
    for (const body of [
      { terms: [] },
      { terms: [], max_terms: 8 },
      { terms: [], max_terms: "8", live_count: 1 },
      { terms: [], max_terms: 8, live_count: -1 },
      { terms: [], max_terms: 1.5, live_count: 1 },
    ]) {
      mockFetch(() => jsonResponse(200, body));
      expect((await listTermsEnvelope()).limit).toBeNull();
    }
  });

  it("a stale row keeps its null runner facts (no fake values); a live row decodes as sent", async () => {
    // The stale golden is shared with the Rust wire tests (tests/fixtures/terms-list-v1.json).
    const goldens = loadTermsGoldens();
    const stale = goldens.find((g) => g.name === "stale")!.row;
    const live = goldens.find((g) => g.name === "live")!.row;
    const decodedStale = decodeTermRow(stale)!;
    expect(decodedStale).toEqual(stale);
    expect(decodedStale.cwd).toBeNull();
    expect(decodedStale.harness).toBeNull();
    expect(decodedStale.started_unix).toBeNull();
    expect(decodedStale.stale).toBe(true);
    expect(decodeTermRow(live)).toEqual(live);

    mockFetch(() => jsonResponse(200, { terms: [stale, live] }));
    const rows = await listTerms();
    expect(rows).toHaveLength(2);
    expect(rows[0].cwd).toBeNull();
    expect(rows[1].cwd).toBe("/work/proj");
  });

  it("an unknown harness is kept as a string; an unknown renderer or state reads as absent", () => {
    const g = loadTermsGoldens().find((x) => x.name === "unknown_harness")!.row;
    const row = decodeTermRow({ ...g, state: "napping" })!;
    expect(row.harness).toBe("hermes");
    expect(row.renderer).toBeUndefined();
    expect(row.state).toBeNull();
    expect(decodeTermRow({ ...g, renderer: "fullscreen" })!.renderer).toBe("fullscreen");
  });

  it("the browser that took the size is kept whole or not at all", () => {
    const live = loadTermsGoldens().find((x) => x.name === "live")!.row as Record<string, unknown>;
    const by = { id: "phone000phone000", here: true };
    expect(decodeTermRow({ ...live, grid_browser: by })!.grid_browser).toEqual(by);
    for (const odd of [undefined, null, "phone", { id: 7, here: true }, { id: "phone000phone000" }]) {
      expect(decodeTermRow({ ...live, grid_browser: odd })).not.toHaveProperty("grid_browser");
    }
  });

  it("the count of messages that wait is there only when there are some", () => {
    const live = loadTermsGoldens().find((x) => x.name === "live")!.row as Record<string, unknown>;
    expect(decodeTermRow({ ...live, when_done: 2 })!.when_done).toBe(2);
    for (const odd of [undefined, null, 0, -1, "2"]) {
      expect(decodeTermRow({ ...live, when_done: odd })).not.toHaveProperty("when_done");
    }
  });

  it("label, pin and title pass through as sent, and stay absent when the runner did not send them", () => {
    const live = loadTermsGoldens().find((x) => x.name === "live")!.row as Record<string, unknown>;
    const known = decodeTermRow({ ...live, label: "build box", pinned: true, title: "tests" })!;
    expect([known.label, known.pinned, known.title]).toEqual(["build box", true, "tests"]);
    const unset = decodeTermRow({ ...live, label: null, pinned: false, title: null })!;
    expect([unset.label, unset.pinned, unset.title]).toEqual([null, false, null]);
    const absent = decodeTermRow(live)!;
    expect("label" in absent || "pinned" in absent || "title" in absent).toBe(false);
    const wrong = decodeTermRow({ ...live, label: 7, pinned: "yes", title: {} })!;
    expect("label" in wrong || "pinned" in wrong || "title" in wrong).toBe(false);
  });

  it("one unreadable row is dropped and counted, its siblings kept and a warning said once", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const live = loadTermsGoldens().find((x) => x.name === "live")!.row;
    mockFetch(() =>
      jsonResponse(200, { terms: [live, { harness: "omp" }, null, "x", { id: 5 }], dropped_rows: 2 }),
    );
    const env = await listTermsEnvelope();
    expect(env.terms.map((t) => t.id)).toEqual(["abcd1234"]);
    expect(env.dropped).toBe(6);
    expect(warn).toHaveBeenCalledTimes(1);
    await listTermsEnvelope();
    expect(warn).toHaveBeenCalledTimes(1);
    mockFetch(() => jsonResponse(200, { terms: [live] }));
    expect((await listTermsEnvelope()).dropped).toBe(0);
    warn.mockRestore();
  });

  it("a body without a terms array is an empty list, not a throw", async () => {
    mockFetch(() => jsonResponse(200, {}));
    expect((await listTermsEnvelope()).terms).toEqual([]);
    mockFetch(() => jsonResponse(200, { terms: "oops" }));
    expect((await listTermsEnvelope()).terms).toEqual([]);
  });

  it("listTerms still returns the array and publishes the limit", async () => {
    mockFetch(() => jsonResponse(200, { terms: [{ id: "t1" }], max_terms: 4, live_count: 1 }));
    expect((await listTerms()).map((r) => r.id)).toEqual(["t1"]);
    expect(getTermsLimit()).toEqual({ max: 4, live: 1 });
    mockFetch(() => jsonResponse(200, { terms: [] }));
    await listTerms();
    expect(getTermsLimit()).toBeNull();
  });

  it("FSR2: listTermsEnvelope says which harnesses can be launched full screen and listTerms publishes it", async () => {
    const launch_renderers = ["classic", "fullscreen"];
    mockFetch(() => jsonResponse(200, { terms: [], launch_renderers, fullscreen_harnesses: ["claude", "omp"] }));
    expect((await listTermsEnvelope()).fullscreenHarnesses).toEqual(["claude", "omp"]);
    await listTerms();
    expect(getFullscreenHarnesses()).toEqual(["claude", "omp"]);
    // A runner that does not say for whom takes it for Claude alone.
    mockFetch(() => jsonResponse(200, { terms: [], launch_renderers }));
    expect((await listTermsEnvelope()).fullscreenHarnesses).toEqual(["claude"]);
    // Absent (an older runner/daemon, a failed probe) and malformed shapes are nobody, never a guess.
    for (const body of [
      { terms: [] },
      { terms: [], launch_renderers: "fullscreen" },
      { terms: [], launch_renderers: [1, "fullscreen"] },
      { terms: [], launch_renderers: ["classic"], fullscreen_harnesses: ["claude", "omp"] },
    ]) {
      mockFetch(() => jsonResponse(200, body));
      expect((await listTermsEnvelope()).fullscreenHarnesses).toEqual([]);
    }
    mockFetch(() => jsonResponse(200, { terms: [] }));
    await listTerms();
    expect(getFullscreenHarnesses()).toEqual([]);
  });

  it("LOOKLIVE: a row says the look it was given, and nothing of another shape", () => {
    expect(decodeTermRow({ id: "a", look: "light", look_follows: true })).toMatchObject({ look: "light", look_follows: true });
    const row = decodeTermRow({ id: "a", look: "sepia", look_follows: "yes" })!;
    expect("look" in row || "look_follows" in row).toBe(false);
  });

  it("LOOKLIVE: listTerms publishes what each program was told, when the runner takes a look", async () => {
    mockFetch(() => jsonResponse(200, { terms: [{ id: "a", look: "light", look_follows: true }, { id: "b" }], launch_look: true }));
    await listTerms();
    expect(toldLook("a")).toMatchObject({ look: "light", follows: true });
    expect(toldLook("b")).toMatchObject({ look: "dark", follows: false });
    // One such answer can be a question that failed; two are an older runner.
    mockFetch(() => jsonResponse(200, { terms: [{ id: "a" }] }));
    await listTerms();
    expect(toldLook("a")).toMatchObject({ look: "light", follows: true });
    await listTerms();
    expect(toldLook("a")).toBeNull();
  });

  it("LOOKLIVE: setTermLook PUTs the word with the intent header", async () => {
    const calls = mockFetch(() => jsonResponse(200, { look: "light", changed: true }));
    await setTermLook("abc123", "light");
    expect([calls[0].url, calls[0].init?.method, calls[0].init?.body]).toEqual(["/api/terms/abc123/look", "PUT", '{"look":"light"}']);
    expect(header(calls[0].init!, "X-Kb-Intent")).toBe("terminal");
    mockFetch(() => jsonResponse(409, { type: "urn:kb:errors:terminal-runner-too-old", title: "Conflict" }));
    await expect(setTermLook("abc123", "light")).rejects.toMatchObject({ status: 409 });
  });

  it("FSR2: launchTerm sends renderer only when the body has it", async () => {
    const calls = mockFetch(() => jsonResponse(201, { id: "t1" }));
    await launchTerm({ harness: "claude", cwd: "/w" });
    await launchTerm({ harness: "claude", cwd: "/w", renderer: "fullscreen" });
    expect(JSON.parse(String(calls[0].init?.body))).toEqual({ harness: "claude", cwd: "/w" });
    expect(JSON.parse(String(calls[1].init?.body))).toEqual({ harness: "claude", cwd: "/w", renderer: "fullscreen" });
  });

  it("listTerms sends the intent header (a same-origin GET has no Origin, so intent is what the GET gate admits)", async () => {
    const calls = mockFetch(() => jsonResponse(200, { terms: [] }));
    await listTerms();
    const headers = calls[0].init?.headers as Record<string, string>;
    expect(headers[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
    // No Origin and no credentials header are ever set by the SPA.
    expect(Object.keys(headers).map((k) => k.toLowerCase())).not.toContain("origin");
  });

  it("wsUrl uses ws: for an http daemon, wss: for https", () => {
    expect(wsUrl("t1", "tick")).toBe("ws://127.0.0.1:4737/api/terms/t1/ws?ticket=tick");
    vi.stubGlobal("location", { protocol: "https:", host: "kb.example.com" });
    expect(wsUrl("t1", "tick")).toBe("wss://kb.example.com/api/terms/t1/ws?ticket=tick");
  });

  it("wsUrl names the small terminal of a run below the terminal's own path", () => {
    const url = wsUrl("t1", "tick", undefined, undefined, undefined, undefined, false, undefined, "r/1");
    expect(new URL(url).pathname).toBe("/api/terms/t1/runs/r%2F1/ws");
  });

  it("wsUrl carries epoch and mseq only next to a resume offset", () => {
    setDaemonBase("http://laptop.local:4000");
    try {
      const base = "ws://laptop.local:4000/api/terms/t1/ws?ticket=tick";
      expect(wsUrl("t1", "tick", 5, "e1")).toBe(`${base}&from=5&epoch=e1`);
      expect(wsUrl("t1", "tick", 5, "e1", 7)).toBe(`${base}&from=5&epoch=e1&mseq=7`);
      expect(wsUrl("t1", "tick", 5, "e1", 0)).toBe(`${base}&from=5&epoch=e1`);
      // No offset: a full join, so the epoch and mseq are dropped.
      expect(wsUrl("t1", "tick", undefined, "e1", 7)).toBe(base);
      expect(wsUrl("t1", "tick", 0, "e1", 7)).toBe(base);
    } finally {
      setDaemonBase("");
    }
  });

  it("wsUrl says phone on a full join and on a resume, and nothing without it", () => {
    const base = "ws://127.0.0.1:4737/api/terms/t1/ws?ticket=tick";
    expect(wsUrl("t1", "tick", undefined, undefined, undefined, "phone")).toBe(`${base}&profile=phone`);
    expect(wsUrl("t1", "tick", 5, "e1", 7, "phone")).toBe(`${base}&from=5&epoch=e1&mseq=7&profile=phone`);
    expect(wsUrl("t1", "tick", 5, "e1", 7)).toBe(`${base}&from=5&epoch=e1&mseq=7`);
  });

  it("wsUrl asks for compressed frames only when told to, on a full join and on a resume", () => {
    const base = "ws://127.0.0.1:4737/api/terms/t1/ws?ticket=tick";
    expect(wsUrl("t1", "tick", undefined, undefined, undefined, undefined, true)).toBe(`${base}&deflate=1`);
    expect(wsUrl("t1", "tick", 5, "e1", 7, "phone", true)).toBe(`${base}&from=5&epoch=e1&mseq=7&profile=phone&deflate=1`);
    expect(wsUrl("t1", "tick", undefined, undefined, undefined, undefined, false)).toBe(base);
    // The short history goes on a resume too, which may still end in a full join.
    expect(wsUrl("t1", "tick", undefined, undefined, undefined, undefined, false, 2000)).toBe(`${base}&history=2000`);
    expect(wsUrl("t1", "tick", 5, "e1", 7, "phone", true, 2000)).toBe(`${base}&from=5&epoch=e1&mseq=7&profile=phone&history=2000&deflate=1`);
  });

  it("wsUrl derives scheme and host from a non-empty daemon base", () => {
    setDaemonBase("https://kb.example.com:4000");
    try {
      expect(wsUrl("t1", "tick", 5)).toBe("wss://kb.example.com:4000/api/terms/t1/ws?ticket=tick&from=5");
    } finally {
      setDaemonBase("");
    }
    // http base → ws.
    setDaemonBase("http://laptop.local:4000");
    try {
      expect(wsUrl("t1", "tick")).toBe("ws://laptop.local:4000/api/terms/t1/ws?ticket=tick");
    } finally {
      setDaemonBase("");
    }
  });

  it("404 on mintTicket throws TermsApiError with status 404", async () => {
    mockFetch(() => new Response("", { status: 404 }));
    const err = await mintTicket("gone").catch((e) => e);
    expect(err).toBeInstanceOf(TermsApiError);
    expect((err as TermsApiError).status).toBe(404);
  });

  it("mintTicket never follows a redirect: an edge-auth login redirect is an auth-expired error", async () => {
    const calls = mockFetch(() => ({ type: "opaqueredirect", ok: false, status: 0, statusText: "" }) as unknown as Response);
    const err = await mintTicket("abc123").catch((e) => e);
    expect(calls[0].init?.redirect).toBe("manual");
    expect(err).toBeInstanceOf(TermsApiError);
    expect((err as TermsApiError).status).toBe(401);
    expect((err as TermsApiError).type).toBe("urn:kb:errors:auth-expired");
  });

  it("mintTicket keeps a 401 as status 401", async () => {
    mockFetch(() => new Response("<html>login</html>", { status: 401 }));
    const err = await mintTicket("abc123").catch((e) => e);
    expect(err).toBeInstanceOf(TermsApiError);
    expect((err as TermsApiError).status).toBe(401);
  });

  it("400 problem+json parses type into TermsApiError.type", async () => {
    mockFetch(() =>
      jsonResponse(400, {
        type: "urn:kb:errors:bad-request",
        title: "Bad Request",
        detail: "invalid terminal id",
      }),
    );
    const err = await mintTicket("bad/id").catch((e) => e);
    expect(err).toBeInstanceOf(TermsApiError);
    expect((err as TermsApiError).status).toBe(400);
    expect((err as TermsApiError).type).toBe("urn:kb:errors:bad-request");
  });
  it("listTerms 500 throws TermsApiError with status 500", async () => {
    mockFetch(() => new Response("", { status: 500 }));
    const err = await listTerms().catch((e) => e);
    expect(err).toBeInstanceOf(TermsApiError);
    expect((err as TermsApiError).status).toBe(500);
  });

  it("mintTicket URL-encodes the term id", async () => {
    const calls = mockFetch(() =>
      jsonResponse(200, { ticket: "a".repeat(32), expires_in: 30, term: "x" }),
    );
    await mintTicket("a/b c?d");
    expect(calls[0].url).toBe(`/api/terms/${encodeURIComponent("a/b c?d")}/ticket`);
  });

  it("killTerm POSTs /api/terms/{id}/kill with the intent header, no body, no token (FUTERMLIST)", async () => {
    const calls = mockFetch(() => jsonResponse(200, { exit_code: null }));
    await expect(killTerm("abc123")).resolves.toBeUndefined();
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/abc123/kill");
    expect(calls[0].init?.method).toBe("POST");
    expect(header(calls[0].init, TERMINAL_INTENT_HEADER)).toBe(TERMINAL_INTENT_VALUE);
    expect(header(calls[0].init, "Authorization")).toBeUndefined();
    expect(header(calls[0].init, "X-Kb-Token")).toBeUndefined();
    expect(calls[0].init?.body ?? null).toBeNull();
  });

  it("patchTerm PATCHes only the given fields with the intent header and answers what the runner holds", async () => {
    const calls = mockFetch(() => jsonResponse(200, { label: "build box", pinned: true }));
    await expect(patchTerm("a/b", { label: "build box" })).resolves.toEqual({ label: "build box", pinned: true });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/a%2Fb");
    expect(calls[0].init?.method).toBe("PATCH");
    expect(header(calls[0].init, TERMINAL_INTENT_HEADER)).toBe(TERMINAL_INTENT_VALUE);
    expect(header(calls[0].init, "Content-Type")).toBe("application/json");
    expect(calls[0].init?.body).toBe('{"label":"build box"}');
  });

  it("patchTerm says whether the session of the terminal got the name", async () => {
    for (const session_named of [true, false]) {
      const calls = mockFetch(() => jsonResponse(200, { label: "Garden plan", pinned: false, session_named }));
      await expect(patchTerm("a", { label: "Garden plan", name_session: true })).resolves.toMatchObject({ session_named });
      expect(calls[0].init?.body).toBe('{"label":"Garden plan","name_session":true}');
    }
  });

  it("patchTerm throws the problem on a non-2xx and a 502 on a reply without both fields", async () => {
    const type = "urn:kb:errors:terminal-runner-too-old";
    mockFetch(() => jsonResponse(409, { type, title: "Conflict", detail: "old" }));
    await expect(patchTerm("a", { pinned: true })).rejects.toMatchObject({ status: 409, type });
    mockFetch(() => jsonResponse(200, { label: null }));
    await expect(patchTerm("a", { pinned: true })).rejects.toMatchObject({ status: 502 });
  });

  it("killTerm with reapOnly sends ?only=stale and nothing else changes (BPH-A4)", async () => {
    const calls = mockFetch(() => jsonResponse(200, { stale_removed: true }));
    await expect(killTerm("abc123", undefined, { reapOnly: true })).resolves.toBeUndefined();
    expect(calls[0].url).toBe("/api/terms/abc123/kill?only=stale");
    expect(calls[0].init?.method).toBe("POST");
    expect(header(calls[0].init, TERMINAL_INTENT_HEADER)).toBe(TERMINAL_INTENT_VALUE);
    expect(calls[0].init?.body ?? null).toBeNull();
  });

  it("a reap-only 409 terminal-not-stale is a typed TermsApiError that isNotStale names (BPH-A4)", async () => {
    mockFetch(() =>
      jsonResponse(409, { type: "urn:kb:errors:terminal-not-stale", title: "Conflict", detail: "answers" }),
    );
    const e = await killTerm("abc123", undefined, { reapOnly: true }).catch((x: unknown) => x);
    expect(isNotStale(e)).toBe(true);
    expect(isNotStale(new Error("x"))).toBe(false);
  });

  it("killTerm encodes the id and throws TermsApiError on a non-2xx", async () => {
    const calls = mockFetch(() =>
      jsonResponse(404, { type: "urn:kb:errors:terminal-not-found", title: "Not Found", detail: "gone" }),
    );
    await expect(killTerm("a/b")).rejects.toMatchObject({ name: "TermsApiError", status: 404 });
    expect(calls[0].url).toBe("/api/terms/a%2Fb/kill");
  });

  it("readTermScreen GETs /api/terms/{id}/read uncached with the intent header", async () => {
    const calls = mockFetch(() => jsonResponse(200, { text: "$ ls\nsrc\n", truncated: true }));
    await expect(readTermScreen("a/b")).resolves.toEqual({ text: "$ ls\nsrc\n", truncated: true });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/a%2Fb/read");
    expect(calls[0].init?.method).toBeUndefined();
    expect(calls[0].init?.cache).toBe("no-store");
    expect(header(calls[0].init, TERMINAL_INTENT_HEADER)).toBe(TERMINAL_INTENT_VALUE);
    expect(header(calls[0].init, "Authorization")).toBeUndefined();
    expect(header(calls[0].init, "X-Kb-Token")).toBeUndefined();
  });

  it("readTermScreen defaults truncated to false and keeps an empty screen", async () => {
    mockFetch(() => jsonResponse(200, { text: "" }));
    await expect(readTermScreen("t1")).resolves.toEqual({ text: "", truncated: false });
  });

  it("readTermScreen hands on the prompt with its token, and leaves out one it cannot use", async () => {
    const prompt = { lines: [" Which?", " 1. Yes"], token: "ab12", abridged: true };
    mockFetch(() => jsonResponse(200, { text: "x", prompt }));
    await expect(readTermScreen("t1")).resolves.toEqual({ text: "x", truncated: false, prompt });
    for (const bad of [null, {}, { lines: "x", token: "ab12" }, { lines: ["x"], token: 7 }, { lines: [7], token: "ab12" }]) {
      mockFetch(() => jsonResponse(200, { text: "x", prompt: bad }));
      await expect(readTermScreen("t1")).resolves.toEqual({ text: "x", truncated: false });
    }
    mockFetch(() => jsonResponse(200, { text: "x", prompt: null, prompt_cut: true }));
    await expect(readTermScreen("t1")).resolves.toEqual({ text: "x", truncated: false, promptCut: true });
  });

  it("readTermScreen refuses a reply without a string text as a 502", async () => {
    for (const body of [{}, { text: 7 }, { text: null, truncated: true }, null, ["x"]]) {
      mockFetch(() => jsonResponse(200, body));
      await expect(readTermScreen("t1")).rejects.toMatchObject({
        name: "TermsApiError",
        status: 502,
        type: null,
        message: "bad read reply",
      });
    }
    mockFetch(() => new Response("<html>", { status: 200 }));
    await expect(readTermScreen("t1")).rejects.toMatchObject({ name: "TermsApiError", status: 502 });
  });

  it("readTermScreen throws TermsApiError with the problem type on a non-2xx", async () => {
    mockFetch(() =>
      jsonResponse(404, { type: "urn:kb:errors:terminal-not-found", title: "Not Found", detail: "gone" }),
    );
    await expect(readTermScreen("t1")).rejects.toMatchObject({
      name: "TermsApiError",
      status: 404,
      type: "urn:kb:errors:terminal-not-found",
    });
  });
});
