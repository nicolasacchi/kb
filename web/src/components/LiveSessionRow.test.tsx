// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import LiveSessionRow, { resolveRequest } from "./LiveSessionRow";
import { conversationKey } from "../hooks/useConversation";
import type { ConversationResult, LiveStatusRow } from "../api/sessions";
import type { LiveRowX, LiveRequest } from "../lib/liveRowWire";

const NOW_SECS = 1_800_000_000;
const NOW_MS = NOW_SECS * 1000;

function row(over: Partial<LiveRowX> & Pick<LiveRowX, "session_id">): LiveRowX {
  return {
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: NOW_SECS - 120,
    since_secs: 120,
    resume: `claude -r ${over.session_id}`,
    blocked: false,
    ...over,
  };
}

function blockedRow(over: Partial<LiveRowX> = {}): LiveRowX {
  return row({
    session_id: "b1",
    blocked: true,
    blocked_since_unix: NOW_SECS - 300,
    project: "alpha",
    ...over,
  });
}

function convWith(gen: string, q: string, options: string[], kind = "ask"): ConversationResult {
  return {
    kind: "ok",
    kb: "demo",
    conversation: {
      schema: "conversation/1",
      total: 1,
      from: 1,
      next_cursor: null,
      capture_gen: gen,
      unchanged: false,
      rows: [
        {
          n: 1,
          id: "t-1",
          ts: null,
          prompt: "p",
          answer: null,
          asks: [{ kind, q, options, answer: null, pending: true }],
          commits: [],
          files_touched: 0,
          errors: 0,
          subagents: { n: 0, errors: 0 },
        },
      ],
    },
  } as unknown as ConversationResult;
}

function mount(r: LiveStatusRow, opts: { admitted?: boolean; phone?: boolean; conv?: ConversationResult } = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  // Seeded so the staleTime-Infinity Conversation read never goes to the network in a test.
  qc.setQueryData(conversationKey(r.session_id), opts.conv ?? ({ kind: "none" } as ConversationResult));
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <ol>
          <LiveSessionRow row={r} now={NOW_MS} terminalAdmitted={opts.admitted ?? false} phone={opts.phone ?? false} />
        </ol>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

afterEach(cleanup);

const REQ = (over: Partial<LiveRequest> = {}): LiveRequest => ({ kind: "question", question: "Which database?", ...over });

describe("LiveSessionRow - the request block", () => {
  it.each(["question", "plan", "permission"] as const)("renders the %s kind badge and the beat's own words", (kind) => {
    mount(blockedRow({ request: { kind, question: "Say it in words", tool: kind === "permission" ? "Bash" : undefined } }));
    expect(screen.getByTestId("nowf-kind").textContent).toBe(kind);
    expect(screen.getByTestId("nowf-request-text").textContent).toBe("Say it in words");
    expect(screen.getByTestId("nowf-request-source").textContent).toBe("from the hook");
  });

  it("shows at most four options, as plain chips (no buttons)", () => {
    mount(blockedRow({ request: REQ({ options: ["a", "b", "c", "d", "e", "f"] }) }));
    const chips = screen.getAllByTestId("nowf-option");
    expect(chips.map((c) => c.textContent)).toEqual(["a", "b", "c", "d"]);
    const block = screen.getByTestId("nowf-request");
    expect(within(block).queryAllByRole("button")).toHaveLength(0);
    for (const c of chips) expect(c.tagName).toBe("LI");
  });

  it("clamps a long request behind a more/less expander", () => {
    mount(blockedRow({ request: REQ({ question: "x".repeat(300) }) }));
    const text = screen.getByTestId("nowf-request-text");
    expect(text.className).toContain("is-clamped");
    fireEvent.click(screen.getByTestId("nowf-request-more"));
    expect(text.className).not.toContain("is-clamped");
    expect(screen.getByTestId("nowf-request-more").textContent).toBe("less");
  });

  it("renders markup in a request as text, never HTML", () => {
    mount(blockedRow({ request: REQ({ question: "<img src=x onerror=alert(1)> ok?" }) }));
    expect(screen.getByTestId("nowf-request-text").textContent).toBe("<img src=x onerror=alert(1)> ok?");
    expect(document.querySelector("img")).toBeNull();
  });

  it("a permission with only a kind and a tool says the harness did not send the text", () => {
    mount(blockedRow({ request: { kind: "permission", tool: "Bash" }, detail_reason: undefined }));
    expect(screen.getByTestId("nowf-kind").textContent).toBe("permission");
    expect(screen.getByTestId("nowf-request-tool").textContent).toBe("permission: Bash");
    expect(screen.getByTestId("nowf-no-prompt-text").textContent).toBe("this harness did not send the prompt text");
    expect(screen.getByTestId("nowf-request-text").textContent).not.toBe("");
  });

  it("with no request at all (today's daemon) falls back to the beat's reason, labelled", () => {
    mount(blockedRow({ blocked_tool: "Bash", detail_reason: "Claude needs your permission to use Bash" }));
    expect(screen.getByTestId("nowf-request-text").textContent).toBe("Claude needs your permission to use Bash");
    expect(screen.getByTestId("nowf-request-source").textContent).toBe("from the beat");
    expect(screen.getByTestId("nowf-no-prompt-text")).toBeTruthy();
  });

  it("never shows an empty box: no request, no reason is a generic line", () => {
    mount(blockedRow());
    expect(screen.getByTestId("nowf-request-text").textContent).toBe("Waiting for you");
    expect(screen.queryByTestId("nowf-request-source")).toBeNull();
  });

  it("reads the capture-scoped transcript for a blocked row whose beat carried no request", () => {
    const sid = "b1";
    mount(blockedRow({ session_id: sid, blocked_since_unix: NOW_SECS - 300 }), {
      conv: convWith(`${NOW_SECS - 100}-3`, "Pick a plan", ["fast", "slow"]),
    });
    expect(screen.getByTestId("nowf-request-text").textContent).toBe("Pick a plan");
    expect(screen.getByTestId("nowf-request-source").textContent).toContain("from the transcript, as of");
    expect(screen.getAllByTestId("nowf-option").map((o) => o.textContent)).toEqual(["fast", "slow"]);
  });

  it("the hook request wins over the transcript", () => {
    mount(blockedRow({ request: REQ({ question: "From the hook" }) }), {
      conv: convWith(`${NOW_SECS - 100}-3`, "From the transcript", []),
    });
    expect(screen.getByTestId("nowf-request-text").textContent).toBe("From the hook");
  });

  it("a row that is not blocked has no request block", () => {
    mount(row({ session_id: "w1", request: REQ() }));
    expect(screen.queryByTestId("nowf-request")).toBeNull();
  });
});

describe("resolveRequest", () => {
  it("is null for a row that is not blocked", () => {
    expect(resolveRequest(row({ session_id: "x", request: REQ() }), undefined)).toBeNull();
  });
  it("orders hook > transcript > reason > generic", () => {
    const c = convWith(`${NOW_SECS}-1`, "T?", []);
    const r = blockedRow({ detail_reason: "reason" });
    expect(resolveRequest(r, c)?.source).toBe("transcript");
    expect(resolveRequest(r, undefined)?.source).toBe("reason");
    expect(resolveRequest(blockedRow(), undefined)?.source).toBe("none");
    expect(resolveRequest(blockedRow({ request: REQ() }), c)?.source).toBe("hook");
  });
});

describe("LiveSessionRow - identity, state and links", () => {
  it("shows the daemon name, and a fallback name muted", () => {
    mount(row({ session_id: "n1", name: "refactor auth", name_source: "native" }));
    expect(screen.getByTestId("nowf-name").textContent).toBe("refactor auth");
    expect(screen.getByTestId("nowf-name").hasAttribute("data-name-fallback")).toBe(false);
    cleanup();
    mount(row({ session_id: "n2", name: "alpha · 1234abcd", name_source: "fallback" }));
    expect(screen.getByTestId("nowf-name").hasAttribute("data-name-fallback")).toBe(true);
    expect(screen.getByTestId("nowf-name").className).toContain("is-fallback");
  });

  it("renders correctly when the three new fields are absent (today's daemon)", () => {
    mount(row({ session_id: "old", project: "alpha", status: { branch: "feat/x" } }));
    expect(screen.getByTestId("nowf-name").textContent).toBe("alpha");
    expect(screen.getByTestId("nowf-branch").textContent).toBe("feat/x");
    expect(screen.getByTestId("nowf-state").textContent).toContain("working");
    expect(screen.queryByTestId("nowf-request")).toBeNull();
  });

  it("a session that is no longer saved says so in words; a saved one says nothing", () => {
    mount(row({ session_id: "u1", status: { save: { state: "behind", since: NOW_SECS - 600, copy: true } } }));
    expect(screen.getByTestId("nowf-unsaved").textContent).toMatch(/^Not saved since /);
    const note = screen.getByTestId("nowf-unsaved-note").textContent;
    expect(note).toContain("The agent no longer saves this session");
    expect(note).toContain("kb keeps a copy");
    cleanup();
    mount(row({ session_id: "u2", status: { save: { state: "saved", copy: false } } }));
    expect(screen.queryByTestId("nowf-unsaved")).toBeNull();
    expect(screen.queryByTestId("nowf-unsaved-note")).toBeNull();
  });

  it("the blocked state chip ages from the block, not the last activity", () => {
    mount(blockedRow({ since_unix: NOW_SECS - 7200, blocked_since_unix: NOW_SECS - 300 }));
    expect(screen.getByTestId("nowf-state").textContent).toBe("needs you · 5m");
    expect(screen.getByTestId("nowf-waiting").textContent).toBe("waiting for you");
  });

  it("names the tool a permission waits on", () => {
    mount(blockedRow({ request: { kind: "permission", tool: "Bash", summary: "ls -la" } }));
    expect(screen.getByTestId("nowf-waiting").textContent).toBe("waiting for you · tool: Bash");
  });

  it("an agent-held row waits for the agent and shows its last line", () => {
    mount(row({ session_id: "w", last_line: "running the tests" }));
    expect(screen.getByTestId("nowf-waiting").textContent).toBe("waiting for agent");
    expect(screen.getByTestId("nowf-doing").textContent).toBe("running the tests");
  });

  it("offers exactly two links: Open session, and Open terminal only when admitted and bound", () => {
    mount(blockedRow({ term: "t1" }), { admitted: true });
    const links = screen.getAllByRole("link");
    expect(links.map((l) => l.textContent)).toEqual(["Open session", "Open terminal"]);
    expect(links[0].getAttribute("href")).toBe("/sessions/b1");
    expect(links[1].getAttribute("href")).toBe("/sessions/b1#sec-terminal");
    cleanup();
    mount(blockedRow({ term: "t1" }), { admitted: false });
    expect(screen.getAllByRole("link").map((l) => l.textContent)).toEqual(["Open session"]);
    cleanup();
    mount(blockedRow(), { admitted: true });
    expect(screen.getAllByRole("link").map((l) => l.textContent)).toEqual(["Open session"]);
  });

  it("sends nothing: the only buttons are the more/less disclosure and the browser-local Snooze menu", () => {
    mount(blockedRow({ request: REQ({ question: "x".repeat(300), options: ["a"] }), term: "t1" }), { admitted: true });
    const names = screen.queryAllByRole("button").map((b) => b.textContent);
    // SNOOZE is browser-local attention state: it writes nothing to the daemon.
    expect(names).toEqual(["more", "Snooze"]);
  });

  it("a presumed_ended row with the sticky blocked flag shows no request block", () => {
    mount(blockedRow({ state: "presumed_ended", confidence: "presumed", source: "capture", detail_reason: "perm" }));
    const li = screen.getByTestId("nowf-row");
    expect(li.className).not.toContain("is-blocked");
    expect(li.hasAttribute("data-blocked")).toBe(false);
    expect(screen.queryByTestId("nowf-request")).toBeNull();
    expect(screen.queryByTestId("nowf-kind")).toBeNull();
  });

  it("a presumed row is muted and captioned, and never invents a request", () => {
    mount(row({ session_id: "p", state: "waiting", holder: "human", confidence: "presumed", source: "capture" }));
    const li = screen.getByTestId("nowf-row");
    expect(li.className).toContain("is-presumed");
    expect(screen.getByTestId("nowf-honesty").textContent).toBe("presumed");
    expect(screen.queryByTestId("nowf-request")).toBeNull();
  });

  it("marks the anchor id on the row", () => {
    const qc = new QueryClient();
    qc.setQueryData(conversationKey("b1"), { kind: "none" } as ConversationResult);
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <ol>
            <LiveSessionRow row={blockedRow()} now={NOW_MS} terminalAdmitted={false} phone={false} anchorId="kb-now-blocked" />
          </ol>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("nowf-row").id).toBe("kb-now-blocked");
  });

  it("GLANCE4: a working row is one line: name, state with age, and ONE summary element carrying the full text as title", () => {
    const text = "Editing a very long file path /work/alpha/src/some/deep/module/file.ts to add the thing";
    mount(row({ session_id: "w1", last_line: text, holder: "agent" }));
    const li = screen.getByTestId("nowf-row");
    expect(within(li).getByTestId("nowf-name")).toBeTruthy();
    expect(within(li).getByTestId("nowf-state").textContent).toContain("working");
    const summary = within(li).getByTestId("nowf-doing");
    expect(summary.getAttribute("title")).toBe(text);
    expect(li.querySelectorAll("[data-testid='nowf-doing']")).toHaveLength(1);
    expect(screen.queryByTestId("nowf-request")).toBeNull();
    expect(screen.queryByTestId("nowf-request-more")).toBeNull();
    expect(screen.queryByTestId("nowf-request-source")).toBeNull();
  });

  it("GLANCE4: the last-tool summary carries its own text in the title", () => {
    mount(row({ session_id: "w2", holder: "agent", last_tool: "Bash", last_tool_at: NOW_SECS - 30 }));
    const summary = screen.getByTestId("nowf-doing");
    expect(summary.textContent).toMatch(/^last: Bash/);
    expect(summary.getAttribute("title")).toContain(summary.textContent ?? "never");
  });

  it("GLANCE4: only a blocked row takes the request block, with at most four option chips", () => {
    mount(blockedRow({ request: REQ({ options: ["a", "b", "c", "d", "e"] }) }));
    expect(screen.getByTestId("nowf-request")).toBeTruthy();
    expect(screen.getAllByTestId("nowf-option")).toHaveLength(4);
  });
});

// DISP24 - the "controlled" chip: one shared read for the whole band, only once the dispatch probe answered 200.
describe("LiveSessionRow - the controlled chip", () => {
  afterEach(() => vi.unstubAllGlobals());

  function stubDispatch(probeStatus: number, open: object[]) {
    const f = vi.fn(async (input: unknown) => {
      const url = String(input);
      if (url.includes("state=")) return new Response(JSON.stringify({ items: open, next_cursor: null }), { status: 200 });
      if (probeStatus !== 200) return new Response(null, { status: probeStatus });
      return new Response(JSON.stringify({ items: [], next_cursor: null }), { status: 200 });
    });
    vi.stubGlobal("fetch", f);
    return f;
  }

  const openAct = (to: string, state = "queued") => ({
    seq: 1,
    id: "d-1",
    at: 1,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: "s-x", harness: "claude", strength: "claimed" },
    to: { session_id: to, harness: "claude", cwd_basename: "" },
    parent: null,
    depth: 0,
    root: "d-1",
    consent: "operator",
    state,
    unconfirmed: false,
    text: "",
  });

  it("shows a chip linking to the filtered board when an open act is addressed to the row's session", async () => {
    stubDispatch(200, [openAct("c1")]);
    mount(row({ session_id: "c1" }));
    const chip = await screen.findByTestId("nowf-controlled");
    expect(chip.textContent).toBe("controlled");
    expect(chip.getAttribute("href")).toBe("/dispatch?session=c1");
  });

  it("shows no chip for a session nothing is addressed to", async () => {
    const f = stubDispatch(200, [openAct("someone-else")]);
    mount(row({ session_id: "c1" }));
    await waitFor(() => expect(f.mock.calls.some((c) => String(c[0]).includes("state="))).toBe(true));
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("nowf-controlled")).toBeNull();
  });

  it("makes no open-acts request and shows no chip when dispatch is off", async () => {
    const f = stubDispatch(404, [openAct("c1")]);
    mount(row({ session_id: "c1" }));
    await waitFor(() => expect(f.mock.calls.some((c) => String(c[0]).startsWith("/api/dispatch?limit=1"))).toBe(true));
    await new Promise((r) => setTimeout(r, 20));
    expect(f.mock.calls.filter((c) => String(c[0]).includes("state="))).toEqual([]);
    expect(screen.queryByTestId("nowf-controlled")).toBeNull();
  });
});

describe("LiveSessionRow: what the session holds", () => {
  const take = (subject: string, more = 0) => ({ subject, slug: "orchard", atUnix: NOW_SECS - 3 * 3600, more });
  const mountTakes = (r: LiveStatusRow, takes: ReadonlyMap<string, ReturnType<typeof take>>) => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <ol>
            <LiveSessionRow row={r} now={NOW_MS} terminalAdmitted={false} phone={false} takes={takes} />
          </ol>
        </MemoryRouter>
      </QueryClientProvider>,
    );
  };

  it.each(["claude", "omp"])("shows the take of its exact session id in a %s row", (harness) => {
    mountTakes(row({ session_id: "sid-1", harness }), new Map([["sid-1", take("loader/unit")]]));
    const line = screen.getByTestId("now-row-take");
    expect(line.textContent).toBe("Took: loader/unit, 3h ago");
    expect(line.getAttribute("href")).toBe("/slates/orchard");
    // The desktop stylesheet gives such a row a second line.
    expect(screen.getByTestId("nowf-row").classList.contains("has-take")).toBe(true);
  });

  it("draws no line for another session's take", () => {
    mountTakes(
      row({ session_id: "sid-1", project: "orchard" }),
      new Map([["sid-10", take("loader/unit")]]),
    );
    expect(screen.queryByTestId("now-row-take")).toBeNull();
    expect(screen.getByTestId("nowf-row").classList.contains("has-take")).toBe(false);
  });

  it("shows the newest and +2 when the session holds three", () => {
    mountTakes(row({ session_id: "sid-1" }), new Map([["sid-1", take("newest/unit", 2)]]));
    expect(screen.getByTestId("now-row-take").textContent).toBe("Took: newest/unit, 3h ago+2");
  });
});
