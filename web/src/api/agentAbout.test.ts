// AGENTVIEW - the parsers of the three routes of one agent, and their addresses.
import { afterEach, describe, expect, it, vi } from "vitest";
import { aboutAtWork, aboutFinished, aboutLimit, aboutUnchanged, askedWhole, stepsOfChecks } from "../terminal/agents/about.testkit";
import { wire, wireNames } from "../terminal/agents/agentsFixture.testutil";
import { ABOUT_SCHEMA, ASKED_SCHEMA, fetchAgentAbout, fetchAgentAsked, fetchAgentSteps, parseAbout, parseAsked, parseSteps, STEPS_SCHEMA } from "./agentAbout";

afterEach(() => vi.unstubAllGlobals());

describe("the answers", () => {
  it("what the wire sends arrives as it is", () => {
    for (const w of [aboutFinished(), aboutAtWork(), aboutLimit(), aboutUnchanged("r")]) expect(parseAbout(w)).toEqual(w);
    expect(parseAsked(askedWhole())).toEqual(askedWhole());
    expect(parseSteps(stepsOfChecks())).toEqual(stepsOfChecks());
  });

  it("so does every example the daemon keeps of its own answers", () => {
    const parsers: Record<string, (body: unknown) => unknown> = { [ABOUT_SCHEMA]: parseAbout, [ASKED_SCHEMA]: parseAsked, [STEPS_SCHEMA]: parseSteps };
    for (const name of wireNames()) {
      const parse = parsers[String(wire(name).schema)];
      if (parse !== undefined) expect(parse(wire(name)), name).toEqual(wire(name));
    }
  });

  it("another schema or a body that is none is nothing", () => {
    for (const bad of [null, [], "x", {}, aboutFinished({ schema: "kb-agent-about/2" }), aboutFinished({ available: "yes" }), aboutFinished({ as_of_unix: null })]) expect(parseAbout(bad)).toBeNull();
    expect(parseAsked(aboutFinished())).toBeNull();
    expect(parseSteps(askedWhole())).toBeNull();
  });

  it("no answer has a reason; one this page does not know is that it cannot be read", () => {
    expect(parseAbout({ schema: "kb-agent-about/1", available: false, reason: "not-found", as_of_unix: 1 })?.reason).toBe("not-found");
    expect(parseAbout({ schema: "kb-agent-about/1", available: false, reason: "new-one", as_of_unix: 1 })?.reason).toBe("unavailable");
  });

  it("a kind of step or value from a newer daemon is left out, and the rest stays", () => {
    const w = parseAbout(
      aboutFinished({
        did: { steps: 9, groups: [{ kind: "sing", count: 1, calls: 1, failed: 0 }, { kind: "read", count: 2, calls: 2, failed: 0 }] },
        gave: { times: 1, worked_on: false, first: "", cut: false, fields: [{ name: "x", label: "X", value: { kind: "hologram" } }, { name: "y", label: "Y", value: { kind: "flag", on: true } }] },
      }),
    );
    expect(w?.did).toEqual({ steps: 9, groups: [{ kind: "read", count: 2, calls: 2, failed: 0 }] });
    expect(w?.gave?.fields?.map((f) => f.name)).toEqual(["y"]);
  });

  it("a value that nests without end does not take the page with it", () => {
    let value: unknown = { kind: "text", text: "deep" };
    for (let i = 0; i < 500; i += 1) value = { kind: "record", fields: [{ name: "n", label: "N", value }] };
    const w = parseAbout(aboutFinished({ gave: { times: 1, worked_on: false, first: "", cut: false, fields: [{ name: "a", label: "A", value }] } }));
    expect(JSON.stringify(w)).not.toContain("deep");
  });
});

describe("the reads", () => {
  const stub = (status: number, body: unknown) => {
    const f = vi.fn(async (_url: string) => new Response(JSON.stringify(body), { status }));
    vi.stubGlobal("fetch", f);
    return () => f.mock.calls.map((c) => c[0].replace(/^https?:\/\/[^/]+/, ""));
  };
  it("name the agent, its run and what is held", async () => {
    const urls = stub(200, aboutFinished());
    await fetchAgentAbout("t1", "Map/Routes", undefined, undefined);
    await fetchAgentAbout("t1", "a1", "wf_1", "7-8-0");
    await fetchAgentAsked("t1", "a1", "wf_1");
    await fetchAgentSteps("t1", "a1", undefined, "check");
    expect(urls()).toEqual([
      "/api/terms/t1/agents/Map%2FRoutes/about",
      "/api/terms/t1/agents/a1/about?run=wf_1&rev=7-8-0",
      "/api/terms/t1/agents/a1/asked?run=wf_1",
      "/api/terms/t1/agents/a1/steps?kind=check",
    ]);
  });
  it("404 is null: the daemon has it not for us; a daemon in trouble throws, without a word of the session", async () => {
    stub(404, {});
    await expect(fetchAgentAbout("t1", "a1", "wf_1", undefined)).resolves.toBeNull();
    stub(503, { text: "private" });
    await expect(fetchAgentAbout("t1", "a1", "wf_1", undefined)).rejects.toThrow(/^agent 503$/);
  });
});
