// AGENTSUI - the client of the two agents routes, on the daemon's own golden answers.
import { afterEach, describe, expect, it, vi } from "vitest";
import { wire, wireNames } from "../terminal/agents/agentsFixture.testutil";
import { fetchAgentTail, fetchTermAgents, parseAgents } from "./termAgents";

// The other routes of the agents have their answers in the same folder.
const lists = wireNames().filter((n) => wire(n).schema === "kb-agents/1");

/** Answers every request the same way and keeps what was asked. */
function serve(status: number, body: unknown = {}): { url: string; headers: Record<string, string> }[] {
  const asked: { url: string; headers: Record<string, string> }[] = [];
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    asked.push({ url, headers: (init?.headers ?? {}) as Record<string, string> });
    return new Response(typeof body === "string" ? body : JSON.stringify(body), { status });
  });
  return asked;
}

afterEach(() => vi.unstubAllGlobals());

describe("parseAgents", () => {
  it("the fixtures are here", () => expect(lists.length).toBeGreaterThanOrEqual(7));

  it.each(lists)("keeps every field of %s, and adds none", (name) => {
    expect(parseAgents(wire(name))).toEqual(wire(name));
  });

  it("keeps how many stopped on a limit, when the daemon counts them", () => {
    const body = wire("workflow-completed");
    const runs = body.runs as { counts: Record<string, number> }[];
    runs[0].counts.limit = 1;
    expect(parseAgents(body)!.runs[0].counts).toEqual(runs[0].counts);
  });

  it("a figure that is not on the wire stays absent: it is not 0", () => {
    const a = parseAgents(wire("capped"))!.runs[0].agents[0];
    for (const k of ["tools", "errors", "output_tokens", "context_tokens", "duration_ms", "pending"]) expect(k in a).toBe(false);
  });

  it("what is no answer of this route is null", () => {
    for (const body of [null, "x", [], {}, { schema: "kb-agents/2", available: true, as_of_unix: 1 }, { schema: "kb-agents/1", available: true }]) {
      expect(parseAgents(body)).toBeNull();
    }
  });

  it("a row off its shape is left out, and the others stay", () => {
    const body = wire("direct");
    const rows = body.direct as Record<string, unknown>[];
    body.direct = [null, { label: "no id" }, { ...rows[0], state: "dreaming" }, rows[1]];
    expect(parseAgents(body)!.direct.map((a) => a.id)).toEqual([rows[1].id]);
  });

  it("a reason this page does not know is still no list", () => {
    expect(parseAgents({ ...wire("none"), available: false, reason: "something-new" })!.reason).toBe("unavailable");
  });
});

describe("fetchTermAgents", () => {
  it("asks for the terminal's list with the intent header", async () => {
    const asked = serve(200, wire("workflow-open"));
    expect((await fetchTermAgents("ws-1"))!.open).toBe(5);
    expect(asked[0].url).toMatch(/\/api\/terms\/ws-1\/agents$/);
    expect(asked[0].headers["X-Kb-Intent"]).toBe("terminal");
  });

  it("asks for one older run by its id", async () => {
    const asked = serve(200, wire("workflow-open"));
    await fetchTermAgents("ws-1", "wf_00000002-bbb");
    expect(asked[0].url).toMatch(/\/agents\?run=wf_00000002-bbb$/);
  });

  it("a daemon without the route, or one that refuses, has no list", async () => {
    for (const status of [401, 403, 404]) {
      serve(status);
      expect(await fetchTermAgents("ws-1")).toBeNull();
    }
    // The app's own page, which an older daemon may answer with.
    serve(200, "<!doctype html>");
    expect(await fetchTermAgents("ws-1")).toBeNull();
  });

  it("a daemon in trouble throws, so what was read stays", async () => {
    serve(503);
    await expect(fetchTermAgents("ws-1")).rejects.toThrow();
  });
});

describe("fetchAgentTail", () => {
  it("names the agent, its run and the cursor, and reads the turns", async () => {
    const asked = serve(200, wire("tail"));
    const r = await fetchAgentTail("ws-1", "a0000000000000001", "wf_00000001-aaa", "1f.3.2.0.-");
    expect(asked[0].url).toMatch(/\/agents\/a0000000000000001\/tail\?run=wf_00000001-aaa&cursor=1f\.3\.2\.0\.-$/);
    expect(asked[0].headers["X-Kb-Intent"]).toBe("terminal");
    expect(r.available).toBe(true);
    expect(r.turns).toHaveLength(3);
    expect(r.turns[2].provisional).toBe(true);
  });

  it("an agent of the session itself goes without a run", async () => {
    const asked = serve(200, wire("tail"));
    await fetchAgentTail("ws-1", "a0000000000000009", undefined, undefined);
    expect(asked[0].url).toMatch(/\/a0000000000000009\/tail$/);
  });

  it("never throws: it says why there are no turns", async () => {
    serve(200, wire("tail-unavailable"));
    expect((await fetchAgentTail("ws-1", "a", undefined, undefined)).available).toBe(false);
    serve(404);
    expect((await fetchAgentTail("ws-1", "a", undefined, undefined)).reason).toBe("not-found");
    serve(500);
    expect((await fetchAgentTail("ws-1", "a", undefined, undefined)).reason).toBe("tail-unavailable");
    vi.stubGlobal("fetch", async () => {
      throw new TypeError("offline");
    });
    expect((await fetchAgentTail("ws-1", "a", undefined, undefined)).available).toBe(false);
  });
});
