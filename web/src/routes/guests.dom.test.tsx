// @vitest-environment jsdom
//
// GSPA1 - the Guests board end to end in jsdom: the real route, hooks, API module and components over a stubbed
// `fetch`. Each test names the property it pins; the PR body names the production line that makes it fail.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { GuestAccessRow, GuestActRow, GuestGrant, GuestOverview } from "../api/guest";
import { NOT_ADMITTED_TEXT, PAUSE_CAPTION } from "../lib/guestBoard";

const NOW_S = Math.floor(Date.now() / 1000);

let identity: unknown = { guest: { enabled: true, admitted: true } };
vi.mock("../hooks/useDocumentTitle", () => ({ useDocumentTitle: () => {} }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => NOW_S * 1000 }));

import GuestsRoute from "./guests";

interface Req {
  method: string;
  url: URL;
  headers: Headers;
  body: string | null;
}
const reqs: Req[] = [];
let overviewStatus = 200;
let overviewPending = false;
let overviewBody: unknown;
let postStatus = 200;
let postBody: unknown = { changed: true, grant: "abcd1234", seq: 7 };
let logHandler: (url: URL, nth: number) => unknown;

const json = (status: number, body: unknown, ct = "application/json") =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": ct } });

function grant(over: Partial<GuestGrant> = {}): GuestGrant {
  return {
    id: "abcd1234",
    label: "acme-bot",
    created: NOW_S - 3 * 86400,
    expires: NOW_S + 12 * 86400 + 3600,
    state: "live",
    paused: null,
    effective_paused: false,
    drop: false,
    kbs: { granted: ["docs", "private"], effective: ["docs"], blocked: ["private"] },
    last_call_at: null,
    stats24h: { calls: 0, reads: 0, searches: 0, lists: 0, refusals: 0, throttled: 0, bytes_out: 0, distinct_docs: 0 },
    budget: { bytes: { cap: 16777216, used: 0 }, docs: { cap: 200, used: 0 } },
    networks: [],
    pending_drops: 0,
    ...over,
  };
}

function overviewOf(over: Partial<GuestOverview> = {}): GuestOverview {
  return {
    state: "mounted",
    problems: [],
    hostname: "guest.example.com",
    ceiling: ["docs", "private"],
    blocked: [{ kb: "private", why: "personal corpus" }],
    drops: { enabled: false, why_not: "[guest] drops is off" },
    store: { ok: true, why: null },
    paused_all: null,
    ledger_unreadable: null,
    pending_drops: 0,
    head_seq: { acts: 5, access: 100 },
    log_floor_at: NOW_S - 2 * 86400,
    preauth: { failures: 0, throttled: 0, dead_presentations: 0, since: NOW_S - 3600 },
    edge_warning: false,
    budget_built: true,
    grants: [grant()],
    ...over,
  };
}

function accessRow(seq: number, over: Partial<GuestAccessRow> = {}): GuestAccessRow {
  return { seq, at: NOW_S - 120 * seq, grant: "abcd1234", verb: "list", net: "203.0.113.0/24", bytes_out: 2048, status: 200, kb: "docs", ...over };
}

function accessPage(rows: GuestAccessRow[], over: Record<string, unknown> = {}) {
  return { kind: "access", rows, next_cursor: null, head_seq: 100, log_floor_at: NOW_S - 2 * 86400, text_included: true, ...over };
}

function actsPage(rows: GuestActRow[]) {
  return { kind: "acts", rows, next_cursor: null, head_seq: 5 };
}

beforeEach(() => {
  reqs.length = 0;
  identity = { guest: { enabled: true, admitted: true } };
  overviewStatus = 200;
  overviewPending = false;
  overviewBody = overviewOf();
  postStatus = 200;
  postBody = { changed: true, grant: "abcd1234", seq: 7 };
  logHandler = (url) =>
    url.searchParams.get("kind") === "acts" ? actsPage([]) : accessPage([accessRow(5), accessRow(4, { verb: "search", q: "hello", hits: 2 })]);
  let logCalls = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown, init?: RequestInit) => {
      const url = new URL(String(input), "http://daemon.test");
      const method = init?.method ?? "GET";
      reqs.push({ method, url, headers: new Headers(init?.headers), body: typeof init?.body === "string" ? init.body : null });
      if (method === "POST") return json(postStatus, postBody, postStatus >= 400 ? "application/problem+json" : "application/json");
      if (url.pathname === "/api/guest/log") return json(200, logHandler(url, ++logCalls));
      if (url.pathname === "/api/guest") {
        if (overviewPending) return new Promise<Response>(() => {});
        return overviewStatus === 200 ? json(200, overviewBody) : new Response(null, { status: overviewStatus });
      }
      return new Response(null, { status: 404 });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/guests"]}>
        <GuestsRoute />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const posts = () => reqs.filter((r) => r.method === "POST");
const logGets = () => reqs.filter((r) => r.method === "GET" && r.url.pathname === "/api/guest/log");

describe("one StateCard per status", () => {
  it("off: says the tier is off and names the config section; no activity is read", async () => {
    overviewStatus = 404;
    mount();
    await screen.findByText("The guest tier is off");
    expect(document.body.textContent).toContain("[guest]");
    expect(logGets()).toHaveLength(0);
  });

  it("denied: says the daemon refused and with which status", async () => {
    overviewStatus = 403;
    mount();
    await screen.findByText("Guests are not readable here");
    expect(document.body.textContent).toContain("403");
  });

  it("loading: a loading card before the first answer", () => {
    overviewPending = true;
    mount();
    expect(screen.getByText("Loading guests")).toBeTruthy();
  });

  it("unmounted: lists the problems, shows no keys and reads no activity", async () => {
    overviewBody = { state: "unmounted", problems: ["no hostname is set", "the corpora list is empty"] };
    mount();
    const list = await screen.findByTestId("guests-problems-list");
    expect(within(list).getAllByRole("listitem").map((l) => l.textContent)).toEqual([
      "no hostname is set",
      "the corpora list is empty",
    ]);
    expect(screen.queryByTestId("guests-cards")).toBeNull();
    expect(screen.queryByTestId("guests-activity")).toBeNull();
    expect(logGets()).toHaveLength(0);
  });

  it("no keys: an empty card whose command is prefilled with the real ceiling", async () => {
    overviewBody = overviewOf({ grants: [] });
    mount();
    await screen.findByText("No keys yet");
    expect(screen.getByText("kb guest issue --label <name> --kb docs,private")).toBeTruthy();
  });
});

describe("a key's card", () => {
  it("carries the four fixed headings, strikes a blocked corpus with its reason, and never says online", async () => {
    mount();
    const card = await screen.findByTestId("guests-card");
    expect(within(card).getAllByRole("heading", { level: 4 }).map((h) => h.textContent)).toEqual([
      "CAN REACH",
      "DID",
      "LEFT THIS MACHINE",
      "ENDS",
    ]);
    const blocked = within(card).getByText("private");
    expect(blocked.tagName).toBe("S");
    expect(card.textContent).toContain("cannot be reached: personal corpus");
    expect(within(card).getByText("docs").tagName).not.toBe("S");
    expect(within(card).getByTestId("guests-last-call").textContent).toMatch(/^no calls since the log began /);
    expect(within(card).getByTestId("guests-ends").textContent).toContain("in 12 days");
    expect(within(card).getByText("kb guest revoke abcd1234")).toBeTruthy();
    expect(within(card).queryByRole("button", { name: /^revoke/i })).toBeNull();
    expect(document.body.textContent?.toLowerCase()).not.toContain("online");
    const meters = Array.from(card.querySelectorAll('[role="meter"]'));
    expect(meters.map((m) => m.getAttribute("aria-valuetext"))).toEqual(["0 B / 16 MB", "0 / 200"]);
  });

  it("puts live keys first, then paused, then ended", async () => {
    overviewBody = overviewOf({
      grants: [
        grant({ id: "11111111", label: "old-bot", state: "expired" }),
        grant({ id: "22222222", label: "stopped-bot", effective_paused: true, paused: { at: NOW_S - 60, by: "nik", via: "spa", why: "manual" } }),
        grant({ id: "33333333", label: "busy-bot" }),
      ],
    });
    mount();
    await screen.findAllByTestId("guests-card");
    expect(screen.getAllByTestId("guests-card").map((c) => c.getAttribute("data-grant-id"))).toEqual(["33333333", "22222222", "11111111"]);
    expect(screen.getAllByTestId("guests-chip").map((c) => c.textContent)).toEqual(["live", "paused", "expired"]);
  });

  it("says by whom and why a key is paused, in the daemon's own words for a budget", async () => {
    overviewBody = overviewOf({
      grants: [grant({ effective_paused: true, paused: { at: NOW_S - 60, by: "daemon", via: "daemon", why: "budget-docs" } })],
    });
    mount();
    expect((await screen.findByTestId("guests-paused-why")).textContent).toBe("paused by the daemon: daily document budget reached");
  });
});

describe("Resume is the only widening control", () => {
  const pausedAndLive = () =>
    overviewOf({
      grants: [
        grant({ id: "aaaaaaaa", label: "stopped-bot", effective_paused: true, paused: { at: NOW_S - 60, by: "nik", via: "spa", why: "manual" } }),
        grant({ id: "bbbbbbbb", label: "live-bot" }),
      ],
    });

  it("is disabled with its caption when this browser session is not admitted, and Pause is not", async () => {
    identity = { guest: { enabled: true, admitted: false } };
    overviewBody = pausedAndLive();
    mount();
    const resume = await screen.findByTestId("guests-resume");
    expect((resume as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("guests-card-caption").textContent).toBe(NOT_ADMITTED_TEXT);
    expect((screen.getByTestId("guests-pause") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(resume);
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toHaveLength(0);
  });

  it("is enabled for an admitted session and posts the key's id with the intent header", async () => {
    overviewBody = pausedAndLive();
    mount();
    const resume = await screen.findByTestId("guests-resume");
    expect((resume as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(resume);
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url.pathname).toBe("/api/guest/resume");
    expect(posts()[0].body).toBe(JSON.stringify({ grant: "aaaaaaaa" }));
  });

  it("is treated as not admitted when the identity omits the field", async () => {
    identity = {};
    overviewBody = pausedAndLive();
    mount();
    expect(((await screen.findByTestId("guests-resume")) as HTMLButtonElement).disabled).toBe(true);
  });

  it("Pause all / Resume all: the label and aria-pressed follow the global mark, the caption is always there", async () => {
    mount();
    const pauseAll = await screen.findByTestId("guests-pause-all");
    expect(pauseAll.textContent).toBe("Pause all");
    expect(pauseAll.getAttribute("aria-pressed")).toBe("false");
    expect(screen.getByTestId("guests-pause-caption").textContent).toBe(PAUSE_CAPTION);
    cleanup();
    overviewBody = overviewOf({ paused_all: { at: NOW_S - 30, by: "nik", via: "spa", why: "manual" } });
    mount();
    await waitFor(() => expect(screen.getByTestId("guests-pause-all").textContent).toBe("Resume all"));
    expect(screen.getByTestId("guests-pause-all").getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("guests-pause-caption").textContent).toBe(PAUSE_CAPTION);
    expect(screen.getByTestId("guests-paused-all").textContent).toContain("paused by nik");
  });

  it("Resume all is disabled with the caption for a session that is not admitted", async () => {
    identity = { guest: { enabled: true, admitted: false } };
    overviewBody = overviewOf({ paused_all: { at: NOW_S - 30, by: "nik", via: "spa", why: "manual" } });
    mount();
    await waitFor(() => expect((screen.getByTestId("guests-pause-all") as HTMLButtonElement).disabled).toBe(true));
    expect(screen.getByTestId("guests-resume-caption").textContent).toBe(NOT_ADMITTED_TEXT);
  });
});

describe("the wire: intent header yes, Origin never", () => {
  it("pause (one key and all) and the log GET carry X-Kb-Intent: guest; the overview GET does not; none sets Origin", async () => {
    mount();
    await screen.findByTestId("guests-card");
    await waitFor(() => expect(logGets().length).toBeGreaterThan(0));
    fireEvent.click(screen.getByTestId("guests-pause"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    fireEvent.click(screen.getByTestId("guests-pause-all"));
    await waitFor(() => expect(posts()).toHaveLength(2));
    expect(posts().map((p) => p.url.pathname)).toEqual(["/api/guest/pause", "/api/guest/pause"]);
    expect(posts().map((p) => p.body)).toEqual([JSON.stringify({ grant: "abcd1234" }), "{}"]);
    for (const p of posts()) expect(p.headers.get("x-kb-intent")).toBe("guest");
    for (const l of logGets()) expect(l.headers.get("x-kb-intent")).toBe("guest");
    const overview = reqs.filter((r) => r.method === "GET" && r.url.pathname === "/api/guest");
    expect(overview.length).toBeGreaterThan(0);
    for (const o of overview) expect(o.headers.get("x-kb-intent")).toBeNull();
    for (const r of reqs) expect(r.headers.has("origin")).toBe(false);
  });

  it("a resume carries X-Kb-Intent: guest too", async () => {
    overviewBody = overviewOf({ grants: [grant({ effective_paused: true, paused: { at: NOW_S - 60, by: "nik", via: "spa", why: "manual" } })] });
    mount();
    fireEvent.click(await screen.findByTestId("guests-resume"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url.pathname).toBe("/api/guest/resume");
    expect(posts()[0].headers.get("x-kb-intent")).toBe("guest");
    expect(posts()[0].headers.has("origin")).toBe(false);
  });

  it("a failed action shows the server's sentence inline as an alert and is not retried", async () => {
    postStatus = 503;
    postBody = { type: "urn:kb:errors:guest-unavailable", title: "Service Unavailable", status: 503, detail: "acts ledger: disk full" };
    mount();
    fireEvent.click(await screen.findByTestId("guests-pause"));
    const alert = await screen.findByTestId("guests-card-error");
    expect(alert.getAttribute("role")).toBe("alert");
    expect(alert.textContent).toBe("acts ledger: disk full");
    await new Promise((r) => setTimeout(r, 40));
    expect(posts()).toHaveLength(1);
    fireEvent.click(screen.getByTestId("guests-pause-all"));
    expect((await screen.findByTestId("guests-pause-error")).getAttribute("role")).toBe("alert");
  });
});

describe("what needs the operator's eye", () => {
  it("is absent when everything is fine", async () => {
    mount();
    await screen.findByTestId("guests-card");
    for (const id of ["edge-warning", "store-warning", "ledger-warning", "budget-warning", "problems", "refused"]) {
      expect(screen.queryByTestId(`guests-${id}`), id).toBeNull();
    }
  });

  it("shows each notice with its text when it applies", async () => {
    overviewBody = overviewOf({
      edge_warning: true,
      store: { ok: false, why: "x" },
      ledger_unreadable: "line 7 is damaged",
      budget_built: false,
      problems: ["a warning from boot"],
      preauth: { failures: 4, throttled: 2, dead_presentations: 1, since: NOW_S - 3600 },
    });
    mount();
    expect((await screen.findByTestId("guests-edge-warning")).textContent).toContain("Fix the edge rule.");
    expect(screen.getByTestId("guests-store-warning").textContent).toContain("every key is refused");
    expect(screen.getByTestId("guests-ledger-warning").textContent).toContain("line 7 is damaged");
    expect(screen.getByTestId("guests-budget-warning").textContent).toContain("answers “unavailable”");
    expect(screen.getByTestId("guests-problems").textContent).toContain("a warning from boot");
    expect(screen.getByTestId("guests-refused").textContent).toMatch(/^4 refused, 2 throttled, 1 with a dead key, since /);
    expect(document.body.textContent?.toLowerCase()).not.toContain("token");
  });

  it("states the tier header: Host, ceiling, blocked corpora with the reason, drops", async () => {
    mount();
    await screen.findByTestId("guests-tier");
    expect(screen.getByTestId("guests-state").textContent).toContain("guest.example.com");
    expect(screen.getByTestId("guests-ceiling").textContent).toBe("docs, private");
    expect(screen.getByTestId("guests-blocked").textContent).toBe("private: personal corpus");
    expect(screen.getByTestId("guests-drops").textContent).toContain("off");
  });
});

describe("the activity feed", () => {
  it("shows a guest's query as quoted plain text: no element, control and bidi characters made visible, never in an attribute", async () => {
    const evil = "<img src=x onerror=alert(1)>\u202eevil\u0007";
    logHandler = () => accessPage([accessRow(3, { verb: "search", q: evil, hits: 1 })]);
    const { container } = mount();
    const quote = await screen.findByTestId("guests-quote");
    expect(quote.textContent).toBe("\u201c<img src=x onerror=alert(1)>\\u{202e}evil\\u{7}\u201d");
    expect(quote.children).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();
    for (const el of Array.from(container.querySelectorAll("*"))) {
      for (const a of Array.from(el.attributes)) {
        expect(a.value, `${el.tagName} ${a.name}`).not.toContain("onerror");
        expect(a.value, `${el.tagName} ${a.name}`).not.toContain("evil");
      }
    }
    expect(reqs.some((r) => r.url.href.includes("onerror"))).toBe(false);
  });

  it("says 'a query of N characters (not kept)' when the text was withheld, and never invents it", async () => {
    logHandler = () => accessPage([accessRow(3, { verb: "search", q_len: 14, hits: 0 })], { text_included: false });
    mount();
    await screen.findByText("a query of 14 characters (not kept)");
    expect(screen.queryByTestId("guests-quote")).toBeNull();
  });

  it("folds consecutive reads of one document into one row with a count", async () => {
    logHandler = () =>
      accessPage([
        accessRow(9, { verb: "read", doc: "d1", rel: "a.md" }),
        accessRow(8, { verb: "read", doc: "d1", rel: "a.md" }),
        accessRow(7, { verb: "read", doc: "d1", rel: "a.md" }),
        accessRow(6, { verb: "read", doc: "d2", rel: "b.md" }),
      ]);
    mount();
    const rows = await screen.findAllByTestId("guests-call");
    expect(rows).toHaveLength(2);
    expect(rows[0].getAttribute("data-count")).toBe("3");
    expect(rows[0].textContent).toContain("read 3 times docs/a.md");
    expect(rows[1].getAttribute("data-count")).toBe("1");
  });

  it("states the log's floor", async () => {
    mount();
    expect((await screen.findByTestId("guests-floor")).textContent).toMatch(/^The log reaches back to /);
  });

  it("announces newer rows as a count from the overview's head and loads them only on a tap", async () => {
    overviewBody = overviewOf({ head_seq: { acts: 5, access: 107 } });
    logHandler = (_url, nth) => accessPage([accessRow(5)], { head_seq: nth === 1 ? 100 : 107 });
    mount();
    const newer = await screen.findByTestId("guests-newer");
    expect(newer.textContent).toBe("7 newer in the log");
    await new Promise((r) => setTimeout(r, 40));
    expect(logGets()).toHaveLength(1);
    fireEvent.click(newer);
    await waitFor(() => expect(screen.queryByTestId("guests-newer")).toBeNull());
    expect(logGets()).toHaveLength(2);
    expect(logGets()[1].url.searchParams.has("cursor")).toBe(false);
  });

  it("shows no 'newer' control when the feed is current", async () => {
    mount();
    await screen.findAllByTestId("guests-call");
    expect(screen.queryByTestId("guests-newer")).toBeNull();
  });

  it("loads the next page by cursor when Older is tapped", async () => {
    logHandler = (url) =>
      url.searchParams.get("cursor") === "40"
        ? accessPage([accessRow(39, { verb: "outline", doc: "zz", rel: "older.md" })])
        : accessPage([accessRow(41)], { next_cursor: 40 });
    mount();
    fireEvent.click(await screen.findByTestId("guests-older"));
    await waitFor(() => expect(screen.getAllByTestId("guests-call")).toHaveLength(2));
    expect(logGets()[1].url.searchParams.get("cursor")).toBe("40");
    expect(screen.queryByTestId("guests-older")).toBeNull();
  });

  it("Decisions reads the acts ledger and says each act as a sentence", async () => {
    logHandler = (url) =>
      url.searchParams.get("kind") === "acts"
        ? actsPage([{ seq: 4, at: NOW_S - 30, kind: "paused", by: "nik", via: "spa", grant: "abcd1234", why: "manual", reason: "checking a thing" }])
        : accessPage([accessRow(5)]);
    mount();
    await screen.findAllByTestId("guests-call");
    fireEvent.click(screen.getByRole("button", { name: "Decisions" }));
    const act = await screen.findByTestId("guests-act");
    expect(act.textContent).toContain("nik paused acme-bot (stopped by hand, on the board)");
    expect(within(act).getByTestId("guests-quote").textContent).toBe("\u201cchecking a thing\u201d");
    expect(logGets().some((r) => r.url.searchParams.get("kind") === "acts")).toBe(true);
    expect(screen.queryByTestId("guests-filter-refused")).toBeNull();
  });

  it("filters by key, by call and refused-only through the server's own parameters", async () => {
    mount();
    await screen.findAllByTestId("guests-call");
    fireEvent.change(screen.getByTestId("guests-filter-grant"), { target: { value: "abcd1234" } });
    await waitFor(() => expect(logGets().some((r) => r.url.searchParams.get("grant") === "abcd1234")).toBe(true));
    fireEvent.change(screen.getByTestId("guests-filter-verb"), { target: { value: "read" } });
    await waitFor(() => expect(logGets().some((r) => r.url.searchParams.get("verb") === "read")).toBe(true));
    fireEvent.click(screen.getByTestId("guests-filter-refused"));
    await waitFor(() => expect(logGets().some((r) => r.url.searchParams.get("status") === "4")).toBe(true));
  });
});
