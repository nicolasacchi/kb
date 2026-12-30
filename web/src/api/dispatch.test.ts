import { afterEach, describe, expect, it, vi } from "vitest";
import {
  DispatchApiError,
  answerKeys,
  approveAct,
  createRule,
  decidePerm,
  fetchDispatchList,
  fetchKeysOffer,
  fetchDispatchRules,
  fetchDispatchPolicy,
  cardGone,
  questionChanged,
  revokeRule,
  setHandsOff,
  setPaused,
  stopChain,
} from "./dispatch";
import { setDaemonBase } from "./base";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

afterEach(() => vi.unstubAllGlobals());

function stubFetch(res: Response) {
  const f = vi.fn(async (..._args: unknown[]) => res.clone());
  vi.stubGlobal("fetch", f);
  return f;
}

describe("reads", () => {
  it("answers `off` for the bodiless 404 of a daemon with dispatch off, never a throw", async () => {
    stubFetch(new Response(null, { status: 404 }));
    expect(await fetchDispatchList()).toEqual({ kind: "off" });
    stubFetch(new Response(null, { status: 404 }));
    expect(await fetchDispatchPolicy()).toEqual({ kind: "off" });
  });

  it("answers `denied` for 401 and 403", async () => {
    stubFetch(new Response("no", { status: 403 }));
    expect(await fetchDispatchList()).toEqual({ kind: "denied", status: 403 });
    stubFetch(new Response("no", { status: 401 }));
    expect(await fetchDispatchList()).toEqual({ kind: "denied", status: 401 });
  });

  it("asks for the newest 200 and passes the state filter through", async () => {
    const f = stubFetch(new Response(JSON.stringify({ items: [], next_cursor: null }), { status: 200 }));
    const r = await fetchDispatchList({ state: "pending-operator" });
    expect(r.kind).toBe("ok");
    expect(String(f.mock.calls[0][0])).toBe("/api/dispatch?state=pending-operator&limit=200");
  });

  it("passes the session and root filters through as query params (DISP24)", async () => {
    const f = stubFetch(new Response(JSON.stringify({ items: [], next_cursor: null }), { status: 200 }));
    await fetchDispatchList({ session: "s-1", root: "d-9", limit: 50 });
    expect(String(f.mock.calls[0][0])).toBe("/api/dispatch?session=s-1&root=d-9&limit=50");
  });

  it("marks a same-origin read as the operator's, and never sends the marker to another daemon", async () => {
    const f = stubFetch(new Response(JSON.stringify({ items: [], next_cursor: null }), { status: 200 }));
    await fetchDispatchList();
    setDaemonBase("http://localhost:4001");
    try {
      await fetchDispatchList();
    } finally {
      setDaemonBase("");
    }
    const [own, other] = f.mock.calls.map(
      (c) => (c as unknown as [string, RequestInit])[1].headers as Record<string, string>,
    );
    expect(own[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
    expect(other[TERMINAL_INTENT_HEADER]).toBeUndefined();
  });

  it("throws on a server error so the board can say degraded", async () => {
    stubFetch(new Response("{}", { status: 500 }));
    await expect(fetchDispatchList()).rejects.toBeInstanceOf(DispatchApiError);
  });
});

describe("operator mutations", () => {
  it("POST with the terminal intent header and no Authorization", async () => {
    const f = stubFetch(new Response(JSON.stringify({ ids: ["d-9"], state: "queued" }), { status: 200 }));
    const r = await approveAct("d-1");
    expect(r).toEqual({ ids: ["d-9"], state: "queued" });
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/dispatch/d-1/approve");
    expect(init.method).toBe("POST");
    const h = init.headers as Record<string, string>;
    expect(h[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
    expect(h.Authorization).toBeUndefined();
    expect(init.body).toBeUndefined();
  });

  it("DISP31: approve with text posts the operator's edit as {text} and nothing else", async () => {
    const f = stubFetch(new Response(JSON.stringify({ ids: ["d-9", "d-10"], state: "delivered" }), { status: 200 }));
    await approveAct("d-1", "my own words");
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/dispatch/d-1/approve");
    expect(JSON.parse(String(init.body))).toEqual({ text: "my own words" });
    expect((init.headers as Record<string, string>)["Content-Type"]).toBe("application/json");
  });

  it("DISP42: decidePerm posts the compare-and-set body to perm-decision, a message only with a deny", async () => {
    const f = stubFetch(new Response(JSON.stringify({ ids: ["d-9"], state: "queued" }), { status: 200 }));
    await decidePerm("d-5", "allow", "Bash", "cafe01", "ignored");
    await decidePerm("d-5", "deny", "Bash", "cafe01", "PINEAPPLE");
    await decidePerm("d-5", "deny", "Bash", "cafe01");
    const bodies = f.mock.calls.map((c) => {
      const [url, init] = c as unknown as [string, RequestInit];
      expect(url).toBe("/api/dispatch/d-5/perm-decision");
      expect((init.headers as Record<string, string>)[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
      return JSON.parse(String(init.body));
    });
    expect(bodies).toEqual([
      { decision: "allow", tool: "Bash", args_sha: "cafe01" },
      { decision: "deny", tool: "Bash", args_sha: "cafe01", message: "PINEAPPLE" },
      { decision: "deny", tool: "Bash", args_sha: "cafe01" },
    ]);
  });

  it("DISP31: a text-lost or expired refusal keeps its code and detail", async () => {
    for (const code of ["text-lost", "expired"]) {
      stubFetch(
        new Response(JSON.stringify({ code, detail: `${code}: why` }), {
          status: 409,
          headers: { "Content-Type": "application/problem+json" },
        }),
      );
      const e = (await approveAct("d-1").catch((x) => x)) as DispatchApiError;
      expect(e).toBeInstanceOf(DispatchApiError);
      expect(e.status).toBe(409);
      expect(e.code).toBe(code);
      expect(e.message).toBe(`${code}: why`);
    }
  });

  it("uses the six routes with the right bodies", async () => {
    const f = stubFetch(new Response(JSON.stringify({ ids: [] }), { status: 200 }));
    await setPaused(true);
    await setPaused(false);
    await stopChain("d-4");
    await setHandsOff("s-1", true);
    const calls = f.mock.calls as unknown as [string, RequestInit][];
    expect(calls.map((c) => c[0])).toEqual([
      "/api/dispatch/pause",
      "/api/dispatch/resume",
      "/api/dispatch/d-4/stop-chain",
      "/api/dispatch/hands-off",
    ]);
    expect(calls[3][1].body).toBe(JSON.stringify({ session_id: "s-1", on: true }));
    expect((calls[3][1].headers as Record<string, string>)["Content-Type"]).toBe("application/json");
  });

  it("surfaces the server's refusal code and detail", async () => {
    stubFetch(
      new Response(JSON.stringify({ code: "dispatch-not-pending", detail: "dispatch-not-pending: d-1 is queued" }), {
        status: 409,
      }),
    );
    const e = await approveAct("d-1").catch((x) => x);
    expect(e).toBeInstanceOf(DispatchApiError);
    expect(e.status).toBe(409);
    expect(e.code).toBe("dispatch-not-pending");
    expect(e.message).toContain("d-1 is queued");
  });

  it("names a refusal that is only in `type`, and tells a question that is gone from one that changed", async () => {
    const refuse = async (code: string, detail: string): Promise<unknown> => {
      stubFetch(new Response(JSON.stringify({ type: `urn:kb:errors:${code}`, title: "Conflict", status: 409, detail }), { status: 409 }));
      return decidePerm("d-1", "allow", "Bash", "ab").catch((x) => x);
    };
    expect(((await refuse("stale-block", "x")) as DispatchApiError).code).toBe("stale-block");
    for (const [code, detail, gone] of [
      ["stale-block", "d-1 is no longer the request you saw: it was answered or closed", "closed"],
      ["stale-block", "d-1 is no longer the request you saw: the tool or arguments changed", null],
      ["stale-dialog", "the dialog is gone: the session is no longer blocked", "answered"],
      ["stale-dialog", "the terminal shows no question: nothing was sent", "unseen"],
      ["stale-block", "d-1 is no longer waiting for an answer (answered, expired or replaced)", "closed"],
      ["stale-dialog", "the terminal does not show this command whole: nothing was sent", null],
      ["already-answered", "this question was answered already", "closed"],
      ["text-redacted", "a part is hidden", null],
    ] as const) {
      const e = await refuse(code, detail);
      expect(cardGone(e), detail).toBe(gone);
      expect(questionChanged(e), detail).toBe(detail.endsWith("arguments changed"));
    }
    expect(questionChanged(await refuse("stale-dialog", "the dialog changed since the card was drawn"))).toBe(true);
    expect(cardGone(new Error("offline"))).toBeNull();
  });

  it("keeps a bodiless 404 (a tier that is off) as a code-less error", async () => {
    stubFetch(new Response(null, { status: 404 }));
    const e = await approveAct("d-1").catch((x) => x);
    expect(e.status).toBe(404);
    expect(e.code).toBeNull();
  });
});

describe("DISP43 standing rules", () => {
  it("reads the list, and a bodiless 404 (permission hook off) is a value", async () => {
    const f = stubFetch(new Response(JSON.stringify({ rules: [] }), { status: 200 }));
    expect(await fetchDispatchRules()).toEqual({ kind: "ok", data: { rules: [] } });
    expect(f.mock.calls[0][0]).toBe("/api/dispatch/rules");
    stubFetch(new Response(null, { status: 404 }));
    expect(await fetchDispatchRules()).toEqual({ kind: "off" });
  });

  it("creates through the gated POST with the intent header and revokes by id", async () => {
    const f = stubFetch(new Response(JSON.stringify({ id: "d-4", expires_at: 99 }), { status: 200 }));
    const body = {
      scope: { kind: "session" as const, value: "s-1" },
      tool: "Bash" as const,
      arg_field: "command" as const,
      match: "exact" as const,
      effect: "allow" as const,
      pattern: "ls",
      expires_in_secs: 3600,
    };
    expect(await createRule(body)).toEqual({ id: "d-4", expires_at: 99 });
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/dispatch/rules");
    expect(init.method).toBe("POST");
    expect((init.headers as Record<string, string>)[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
    expect(JSON.parse(String(init.body))).toEqual(body);
    await revokeRule("d-4");
    const [url2, init2] = f.mock.calls[1] as unknown as [string, RequestInit];
    expect(url2).toBe("/api/dispatch/rules/d-4/revoke");
    expect(init2.method).toBe("POST");
  });

  it("keeps the daemon's refusal code on a rejected create", async () => {
    stubFetch(
      new Response(JSON.stringify({ code: "rule-ttl", detail: "rule-ttl: 24 hours at most" }), {
        status: 400,
        headers: { "Content-Type": "application/problem+json" },
      }),
    );
    const e = (await createRule({
      scope: { kind: "session", value: "s" },
      tool: "Bash",
      arg_field: "command",
      match: "exact",
      effect: "allow",
      pattern: "ls",
      expires_in_secs: 999_999,
    }).catch((x) => x)) as DispatchApiError;
    expect(e.code).toBe("rule-ttl");
  });
});

describe("DISP45 keys fallback wire", () => {
  const offer = {
    session_id: "sess-k-1",
    tool: "Bash",
    args_sha: "ab".repeat(32),
    blocked_since_unix: 1_700_000_123,
    allow_label: "Allow once",
    deny_label: "Deny",
  };

  it("reads the offer with the intent header and the session in the query", async () => {
    const f = stubFetch(new Response(JSON.stringify({ keys_offer: offer }), { status: 200 }));
    const r = await fetchKeysOffer("sess k/1");
    expect(r).toEqual({ kind: "ok", data: { keys_offer: offer } });
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/dispatch/keys-offer?session_id=sess%20k%2F1");
    expect((init.headers as Record<string, string>)[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
  });

  it("a bodiless 404 is `off` (keys_fallback off) and a 403 is `denied`, never a throw", async () => {
    stubFetch(new Response(null, { status: 404 }));
    expect(await fetchKeysOffer("s")).toEqual({ kind: "off" });
    stubFetch(new Response("no", { status: 403 }));
    expect(await fetchKeysOffer("s")).toEqual({ kind: "denied", status: 403 });
  });

  it("answerKeys posts the offer's own tool, hash and block instant and nothing else", async () => {
    const f = stubFetch(new Response(JSON.stringify({ state: "sent", decision: "deny" }), { status: 200 }));
    await answerKeys("deny", { ...offer, why: undefined });
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/dispatch/keys-answer");
    expect((init.headers as Record<string, string>)[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
    expect(JSON.parse(String(init.body))).toEqual({
      session_id: "sess-k-1",
      decision: "deny",
      tool: "Bash",
      args_sha: "ab".repeat(32),
      blocked_since_unix: 1_700_000_123,
    });
  });

  it("a stale dialog keeps the daemon's words for the card caption", async () => {
    stubFetch(
      new Response(JSON.stringify({ detail: "the dialog changed since the card was drawn" }), {
        status: 409,
        headers: { "Content-Type": "application/problem+json" },
      }),
    );
    const e = (await answerKeys("allow", offer).catch((x) => x)) as DispatchApiError;
    expect(e).toBeInstanceOf(DispatchApiError);
    expect(e.status).toBe(409);
    expect(e.message).toBe("the dialog changed since the card was drawn");
  });
});
