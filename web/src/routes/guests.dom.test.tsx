// @vitest-environment jsdom
//
// GSPA1 - the Guests board end to end in jsdom: the real route, hooks, API module and components over a stubbed
// `fetch`. Each test names the property it pins; the PR body names the production line that makes it fail.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { focusManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { GuestAccessRow, GuestActRow, GuestGrant, GuestOverview } from "../api/guest";
import { NOT_ADMITTED_TEXT, PAUSE_CAPTION } from "../lib/guestBoard";

const NOW_S = Math.floor(Date.now() / 1000);
let tickMs = NOW_S * 1000;

let identity: unknown = { guest: { enabled: true, admitted: true } };
vi.mock("../hooks/useDocumentTitle", () => ({ useDocumentTitle: () => {} }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => tickMs }));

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
let logStatus: (url: URL) => number = () => 200;
let onPost: ((r: Req) => void) | null = null;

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
  tickMs = NOW_S * 1000;
  logStatus = () => 200;
  onPost = null;
  logHandler = (url) =>
    url.searchParams.get("kind") === "acts" ? actsPage([]) : accessPage([accessRow(5), accessRow(4, { verb: "search", q: "hello", hits: 2 })]);
  let logCalls = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown, init?: RequestInit) => {
      const url = new URL(String(input), "http://daemon.test");
      const method = init?.method ?? "GET";
      reqs.push({ method, url, headers: new Headers(init?.headers), body: typeof init?.body === "string" ? init.body : null });
      if (method === "POST") {
        onPost?.(reqs[reqs.length - 1]);
        return json(postStatus, postBody, postStatus >= 400 ? "application/problem+json" : "application/json");
      }
      if (url.pathname === "/api/guest/log") {
        const st = logStatus(url);
        if (st !== 200) return new Response(null, { status: st });
        return json(200, logHandler(url, ++logCalls));
      }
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

function mount(qc: QueryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
  return {
    qc,
    ...render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/guests"]}>
          <GuestsRoute />
        </MemoryRouter>
      </QueryClientProvider>,
    ),
  };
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
    // The quotation marks are drawn by the stylesheet, outside the guest's text: the node holds the text and nothing else.
    expect(quote.textContent).toBe("<img src=x onerror=alert(1)>\\u{202e}evil\\u{7}");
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

  it("says the text was not shown to this browser when the page withheld it, and never invents it", async () => {
    logHandler = () => accessPage([accessRow(3, { verb: "search", q_len: 14, hits: 0 })], { text_included: false });
    mount();
    await screen.findByText("a query of 14 characters (text not shown to this browser)");
    expect(document.body.textContent).not.toContain("not kept");
    expect(screen.queryByTestId("guests-quote")).toBeNull();
  });

  it("says 'not kept' only for a row without text on a page whose text IS included", async () => {
    logHandler = () => accessPage([accessRow(3, { verb: "search", q_len: 14, hits: 0 })], { text_included: true });
    mount();
    await screen.findByText("a query of 14 characters (not kept)");
    expect(document.body.textContent).not.toContain("not shown to this browser");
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
    expect(within(act).getByTestId("guests-quote").textContent).toBe("checking a thing");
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

// ---- review round (GSPA1R) ----

const MARK = { at: NOW_S - 60, by: "nik", via: "spa", why: "manual" };
const pausedGrant = (id: string, label: string, over: Partial<GuestGrant> = {}) =>
  grant({ id, label, effective_paused: true, paused: MARK, ...over });

describe("the stop button stays a stop button", () => {
  it("a second tap on Pause all across the flip to Resume all sends nothing: everything stays paused", async () => {
    onPost = (r) => {
      if (r.url.pathname === "/api/guest/pause") overviewBody = overviewOf({ paused_all: { at: NOW_S, by: "nik", via: "spa", why: "manual" } });
    };
    mount();
    fireEvent.click(await screen.findByTestId("guests-pause-all"));
    await waitFor(() => expect(screen.getByTestId("guests-pause-all").textContent).toBe("Resume all"));
    const resumeAll = screen.getByTestId("guests-pause-all") as HTMLButtonElement;
    expect(resumeAll.disabled).toBe(true);
    fireEvent.click(resumeAll);
    await new Promise((r) => setTimeout(r, 50));
    expect(posts().map((p) => p.url.pathname)).toEqual(["/api/guest/pause"]);
  });

  it("a second tap on a card's Pause across the flip to Resume sends nothing", async () => {
    onPost = (r) => {
      if (r.url.pathname === "/api/guest/pause") overviewBody = overviewOf({ grants: [pausedGrant("abcd1234", "acme-bot")] });
    };
    mount();
    fireEvent.click(await screen.findByTestId("guests-pause"));
    const resume = (await screen.findByTestId("guests-resume")) as HTMLButtonElement;
    expect(resume.disabled).toBe(true);
    fireEvent.click(resume);
    await new Promise((r) => setTimeout(r, 50));
    expect(posts().map((p) => p.url.pathname)).toEqual(["/api/guest/pause"]);
  });

  it("a key that changes state keeps its card where it was between aim and click", async () => {
    overviewBody = overviewOf({
      grants: [pausedGrant("11111111", "p1"), grant({ id: "22222222", label: "hostile" }), pausedGrant("33333333", "p2")],
    });
    const { qc } = mount();
    await screen.findAllByTestId("guests-card");
    const ids = () => screen.getAllByTestId("guests-card").map((c) => c.getAttribute("data-grant-id"));
    expect(ids()).toEqual(["22222222", "11111111", "33333333"]);
    // The hostile key spends its own budget and the daemon pauses it: sorted afresh it would fall below p1.
    await act(async () => {
      qc.setQueryData(["guest", "overview"], {
        kind: "ok",
        data: overviewOf({
          grants: [pausedGrant("11111111", "p1"), pausedGrant("22222222", "hostile", { paused: { ...MARK, by: "daemon", why: "budget-docs" } }), pausedGrant("33333333", "p2")],
        }),
      });
    });
    await waitFor(() => expect(document.querySelector('[data-grant-id="22222222"]')?.getAttribute("data-chip")).toBe("paused"));
    expect(ids()).toEqual(["22222222", "11111111", "33333333"]);
  });

  it("every Pause and Resume names its key, and two keys with one label also show their ids", async () => {
    overviewBody = overviewOf({
      grants: [grant({ id: "aaaaaaaa", label: "bot" }), pausedGrant("bbbbbbbb", "bot"), grant({ id: "cccccccc", label: "solo" })],
    });
    mount();
    await screen.findAllByTestId("guests-card");
    expect(screen.getByRole("button", { name: "Pause bot (aaaaaaaa)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Resume bot (bbbbbbbb)" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Pause solo" })).toBeTruthy();
  });

  it("a label with a bidi control or a soft hyphen is shown made visible everywhere: title, button, feed row, sentence", async () => {
    overviewBody = overviewOf({ grants: [grant({ id: "abcd1234", label: "evil\u202egnp\u00ad" })] });
    logHandler = (url) =>
      url.searchParams.get("kind") === "acts"
        ? actsPage([{ seq: 4, at: NOW_S - 30, kind: "paused", by: "nik", via: "spa", grant: "abcd1234" }])
        : accessPage([accessRow(5)]);
    mount();
    expect(await screen.findByRole("button", { name: "Pause evil\\u{202e}gnp\\u{ad}" })).toBeTruthy();
    expect((await screen.findAllByTestId("guests-call"))[0].textContent).toContain("evil\\u{202e}gnp\\u{ad}");
    fireEvent.click(screen.getByRole("button", { name: "Decisions" }));
    expect((await screen.findByTestId("guests-act")).textContent).toContain("nik paused evil\\u{202e}gnp\\u{ad}");
    expect(document.body.textContent).not.toMatch(/[\u202a-\u202e\u00ad]/u);
  });
});

describe("the page never says something it does not know", () => {
  it("the meters are the daily budget and say a resume starts it again; the true 24-hour totals stand beside them", async () => {
    overviewBody = overviewOf({
      grants: [
        grant({
          budget: { bytes: { cap: 16777216, used: 0 }, docs: { cap: 200, used: 0 } },
          stats24h: { calls: 9, reads: 4, searches: 3, lists: 2, refusals: 0, throttled: 0, bytes_out: 5 * 1024 * 1024, distinct_docs: 7 },
        }),
      ],
    });
    mount();
    const left = await screen.findByTestId("guests-block-left");
    expect(left.textContent).toContain("Daily budget used (a resume starts it again)");
    expect(left.textContent).not.toContain("today");
    expect(screen.getByTestId("guests-24h").textContent).toBe("5 MB sent, 7 documents read");
    expect(Array.from(left.querySelectorAll('[role="meter"]')).map((m) => m.getAttribute("aria-valuetext"))).toEqual(["0 B / 16 MB", "0 / 200"]);
  });

  it("an unbuilt budget says it is not known instead of 0 / cap", async () => {
    overviewBody = overviewOf({ budget_built: false });
    mount();
    const left = await screen.findByTestId("guests-block-left");
    expect(within(left).getByTestId("guests-budget-unknown").textContent).toContain("Not known");
    expect(left.querySelector('[role="meter"]')).toBeNull();
  });

  it("an unreadable call log says every number from it is not known instead of 0 and 'no calls'", async () => {
    overviewBody = overviewOf({ head_seq: { acts: 5, access: null } });
    mount();
    const card = await screen.findByTestId("guests-card");
    expect(within(card).getByTestId("guests-last-call").textContent).toBe("not known: the call log cannot be read");
    expect(within(card).getByTestId("guests-calls-unknown").textContent).toContain("Not known");
    expect(within(card).getByTestId("guests-24h").textContent).toContain("not known");
    expect(card.querySelector(".kb-guests__stats")).toBeNull();
    expect(card.textContent).not.toContain("None seen");
  });

  it("throttled is not in the 24-hour group: it is counted since the daemon last started, and says so", async () => {
    overviewBody = overviewOf({ grants: [grant({ stats24h: { calls: 1, reads: 1, searches: 0, lists: 0, refusals: 0, throttled: 3, bytes_out: 10, distinct_docs: 1 } })] });
    mount();
    const did = await screen.findByTestId("guests-block-did");
    expect(Array.from(did.querySelectorAll("dt")).map((d) => d.textContent)).toEqual(["calls", "reads", "searches", "lists", "refused"]);
    expect(within(did).getByTestId("guests-throttled").textContent).toBe("Throttled since the daemon last started: 3");
  });

  it("the networks line says what it covers, and 'newest 8' when the list is full", async () => {
    mount();
    expect((await screen.findByTestId("guests-block-left")).textContent).toContain("None seen since 24 hours before the daemon last started.");
    cleanup();
    const nets = Array.from({ length: 8 }, (_v, i) => ({ net: `203.0.113.${i}/32`, first_at: NOW_S - 3600, last_at: NOW_S - 60 }));
    overviewBody = overviewOf({ grants: [grant({ networks: nets })] });
    mount();
    await waitFor(() => expect(screen.getByTestId("guests-networks")).toBeTruthy());
    expect(screen.getByTestId("guests-block-left").textContent).toContain("Networks it called from (newest 8)");
  });

  it("waiting drops are a number in the Drops fact and on the card that holds them", async () => {
    overviewBody = overviewOf({ pending_drops: 3, grants: [grant({ pending_drops: 2 }), grant({ id: "bbbbbbbb", label: "quiet-bot" })] });
    mount();
    expect((await screen.findByTestId("guests-drops-pending")).textContent).toBe("3 drops wait for you");
    const cards = screen.getAllByTestId("guests-card");
    expect(within(cards[0]).getByTestId("guests-card-drops").textContent).toBe("2 drops wait for you");
    expect(within(cards[1]).queryByTestId("guests-card-drops")).toBeNull();
  });

  it("the header says the tier is on, or that everything is paused", async () => {
    mount();
    expect((await screen.findByTestId("guests-state")).textContent).toContain("The guest tier is on.");
    expect(screen.getByTestId("guests-state").textContent).not.toContain("running");
    cleanup();
    overviewBody = overviewOf({ paused_all: { at: NOW_S - 30, by: "nik", via: "spa", why: "manual" } });
    mount();
    await waitFor(() => expect(screen.getByTestId("guests-state").textContent).toContain("Everything is paused."));
  });

  it("a Pause all that is off because the record of pauses is unreadable says why next to the button", async () => {
    overviewBody = overviewOf({ ledger_unreadable: "line 7 is damaged" });
    mount();
    const btn = (await screen.findByTestId("guests-pause-all")) as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    const caption = screen.getByTestId("guests-pause-off-caption");
    expect(caption.textContent).toContain("Pause all is off");
    expect(btn.getAttribute("aria-describedby")).toContain(caption.id);
  });
});

describe("a failed read never removes the board", () => {
  it("a re-read that fails keeps the board and the stop button, says so with a way to retry, and clears when it works", async () => {
    const { qc } = mount();
    await screen.findByTestId("guests-pause-all");
    await screen.findAllByTestId("guests-call");
    overviewStatus = 503;
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["guest"] });
    });
    const alert = await screen.findByTestId("guests-refresh-error");
    expect(alert.getAttribute("role")).toBe("alert");
    expect(alert.textContent).toContain("What is shown was read");
    expect(screen.getByTestId("guests-pause-all")).toBeTruthy();
    expect(screen.getByTestId("guests-activity")).toBeTruthy();
    expect(screen.getAllByTestId("guests-call").length).toBeGreaterThan(0);
    overviewStatus = 200;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByTestId("guests-refresh-error")).toBeNull());
  });

  it("a first read that fails says so with a retry, and the retry brings the board", async () => {
    overviewStatus = 503;
    mount();
    await screen.findByText("Could not read guests");
    overviewStatus = 200;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByTestId("guests-card");
  });

  it("a refused later page is an error line with a retry, never the end of the log, and the rows stay", async () => {
    logHandler = (url) =>
      url.searchParams.get("cursor") === "40" ? accessPage([accessRow(39, { verb: "outline", doc: "zz", rel: "older.md" })]) : accessPage([accessRow(41)], { next_cursor: 40 });
    logStatus = (url) => (url.searchParams.get("cursor") === "40" ? 403 : 200);
    mount();
    fireEvent.click(await screen.findByTestId("guests-older"));
    const alert = await screen.findByTestId("guests-page-error");
    expect(alert.getAttribute("role")).toBe("alert");
    expect(alert.textContent).toContain("refused to read the next page (403)");
    expect(screen.getAllByTestId("guests-call")).toHaveLength(1);
    expect(screen.getByTestId("guests-older")).toBeTruthy();
    logStatus = () => 200;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.getAllByTestId("guests-call")).toHaveLength(2));
    expect(screen.queryByTestId("guests-page-error")).toBeNull();
  });
});

describe("an old overview is never shown as current", () => {
  const overviewGets = () => reqs.filter((r) => r.method === "GET" && r.url.pathname === "/api/guest");

  it("entering the board again re-reads the overview even though the cache holds one", async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    qc.setQueryData(["guest", "overview"], { kind: "ok", data: overviewOf({ grants: [grant({ label: "cached-bot" })] }) });
    overviewBody = overviewOf({ grants: [grant({ label: "fresh-bot" })] });
    mount(qc);
    expect(await screen.findByRole("heading", { level: 3, name: "fresh-bot" })).toBeTruthy();
    expect(overviewGets().length).toBeGreaterThan(0);
  });

  it("coming back to the window re-reads the overview", async () => {
    mount();
    await screen.findByTestId("guests-card");
    const before = overviewGets().length;
    await act(async () => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    await waitFor(() => expect(overviewGets().length).toBeGreaterThan(before));
    focusManager.setFocused(undefined);
  });

  it("an overview older than two polls says how old it is; a fresh one says nothing", async () => {
    mount();
    await screen.findByTestId("guests-card");
    expect(screen.queryByTestId("guests-as-of")).toBeNull();
    cleanup();
    tickMs = NOW_S * 1000 + 5 * 60_000;
    mount();
    expect((await screen.findByTestId("guests-as-of")).textContent).toMatch(/read [45] min ago/);
  });
});

describe("the activity feed, review round", () => {
  it("the filters say 'Refused (4xx)', offer the unknown call, and show words, never the daemon's machine names", async () => {
    mount();
    await screen.findAllByTestId("guests-call");
    expect(screen.getByTestId("guests-filter-refused").closest("label")?.textContent).toBe("Refused (4xx)");
    const verbOptions = () => Array.from(screen.getByTestId("guests-filter-verb").querySelectorAll("option")).map((o) => o.textContent);
    expect(verbOptions()).toContain("Unknown call");
    fireEvent.click(screen.getByRole("button", { name: "Decisions" }));
    await waitFor(() => expect(verbOptions()).toContain("Key appeared"));
    for (const t of verbOptions()) {
      expect(t ?? "", String(t)).not.toMatch(/grant|-/i);
    }
    fireEvent.change(screen.getByTestId("guests-filter-verb"), { target: { value: "grant-appeared" } });
    await waitFor(() => expect(logGets().some((r) => r.url.searchParams.get("verb") === "grant-appeared")).toBe(true));
  });

  it("a collapsed run shows its time span, and reads from two networks never fold into one row", async () => {
    logHandler = () =>
      accessPage([
        accessRow(9, { verb: "read", doc: "d1", rel: "a.md", net: "203.0.113.0/24", at: NOW_S - 600 }),
        accessRow(8, { verb: "read", doc: "d1", rel: "a.md", net: "203.0.113.0/24", at: NOW_S - 3000 }),
        accessRow(7, { verb: "read", doc: "d1", rel: "a.md", net: "198.51.100.0/24", at: NOW_S - 3100 }),
      ]);
    mount();
    const rows = await screen.findAllByTestId("guests-call");
    expect(rows).toHaveLength(2);
    expect(rows[0].getAttribute("data-count")).toBe("2");
    expect(rows[0].querySelector("time")?.textContent).toMatch(/^\d\d:\d\d to \d\d:\d\d$/);
    expect(rows[1].getAttribute("data-count")).toBe("1");
  });

  it("a quote typed by the guest is a character inside the box: the node holds the text and nothing else", async () => {
    const typed = "he said \u201chi\u201d then \u201d";
    logHandler = () => accessPage([accessRow(3, { verb: "search", q: typed, hits: 0 })]);
    mount();
    const quote = await screen.findByTestId("guests-quote");
    expect(quote.textContent).toBe(typed);
    expect(quote.children).toHaveLength(0);
  });
});

describe("the copy line says what happened", () => {
  const revokeButton = () => screen.findByRole("button", { name: "Copy the command that revokes acme-bot" });

  it("with no clipboard it selects the line and says to copy it by hand", async () => {
    mount();
    fireEvent.click(await revokeButton());
    const state = await screen.findByTestId("guests-copy-state");
    expect(state.textContent).toContain("Not copied");
    expect(window.getSelection()?.toString()).toContain("kb guest revoke abcd1234");
  });

  it("with a clipboard it writes the command and says Copied", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    try {
      mount();
      fireEvent.click(await revokeButton());
      expect((await screen.findByTestId("guests-copy-state")).textContent).toBe("Copied");
      expect(writeText).toHaveBeenCalledWith("kb guest revoke abcd1234");
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("a clipboard that refuses the write gets the same hand-copy caption", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    try {
      mount();
      fireEvent.click(await revokeButton());
      expect((await screen.findByTestId("guests-copy-state")).textContent).toContain("Not copied");
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });
});

describe("GSESSUI: the right to follow sessions in progress", () => {
  const withTier = { enabled: true, projects: ["alpha", "beta"] };
  const card = async () => await screen.findByTestId("guests-card");

  it("a key with the right shows the warning line under its corpora; without it, or from an older daemon, there is no line", async () => {
    overviewBody = overviewOf({ sessions: withTier, grants: [grant({ sessions: true })] });
    const first = mount();
    const line = await within(await card()).findByTestId("guests-card-sessions");
    expect(line.textContent).toBe("Your sessions in progress: alpha, beta. It reads the whole conversation.");
    expect(line.className).toContain("kb-guests__warn");
    first.unmount();

    overviewBody = overviewOf({ sessions: withTier, grants: [grant({ sessions: false })] });
    const second = mount();
    await card();
    expect(screen.queryByTestId("guests-card-sessions")).toBeNull();
    second.unmount();

    overviewBody = overviewOf();
    mount();
    await card();
    expect(screen.queryByTestId("guests-card-sessions")).toBeNull();
    expect(screen.queryByTestId("guests-sessions-tier")).toBeNull();
  });

  it("a key with the right while the tier lists no project says so in the quiet tone, not the warning one", async () => {
    overviewBody = overviewOf({ sessions: { enabled: false, projects: [] }, grants: [grant({ sessions: true })] });
    mount();
    const line = await screen.findByTestId("guests-card-sessions");
    expect(line.textContent).toBe("Allowed to follow sessions, but no project is listed.");
    expect(line.className).toContain("kb-guests__quiet");
    expect(line.className).not.toContain("kb-guests__warn");
  });

  it("the tier header names the projects only while the tier is on", async () => {
    overviewBody = overviewOf({ sessions: withTier });
    const first = mount();
    expect((await screen.findByTestId("guests-sessions-tier")).textContent).toBe(
      "Keys may be given your sessions in progress in: alpha, beta.",
    );
    first.unmount();
    overviewBody = overviewOf({ sessions: { enabled: false, projects: [] } });
    mount();
    await screen.findByTestId("guests-tier");
    expect(screen.queryByTestId("guests-sessions-tier")).toBeNull();
  });

  it("the setup hint sits under the issue command only while the tier is on", async () => {
    overviewBody = overviewOf({ grants: [], sessions: withTier });
    const first = mount();
    expect((await screen.findByTestId("guests-sessions-hint")).textContent).toBe(
      "Add --sessions to let the key follow your sessions in progress.",
    );
    expect(screen.getByText("kb guest issue --label <name> --kb docs,private")).toBeTruthy();
    first.unmount();
    overviewBody = overviewOf({ grants: [], sessions: { enabled: false, projects: [] } });
    mount();
    await screen.findByText("No keys yet");
    expect(screen.queryByTestId("guests-sessions-hint")).toBeNull();
  });

  it("the feed offers both verbs, shows a session row as project and 8 characters linking to the session, and folds one session's reads", async () => {
    logHandler = () =>
      accessPage([
        accessRow(9, { verb: "session", kb: undefined, doc: "0123456789abcdef", rel: "alpha" }),
        accessRow(8, { verb: "session", kb: undefined, doc: "0123456789abcdef", rel: "alpha" }),
        accessRow(7, { verb: "sessions", kb: undefined }),
      ]);
    mount();
    const rows = await screen.findAllByTestId("guests-call");
    expect(rows).toHaveLength(2);
    expect(rows[0].getAttribute("data-count")).toBe("2");
    expect(rows[0].textContent).toContain("session 2 times alpha 01234567");
    expect(rows[0].textContent).not.toContain("89abcdef");
    const link = within(rows[0]).getByTestId("guests-session-link");
    expect(link.getAttribute("href")).toBe("/sessions/0123456789abcdef");
    const opts = Array.from(screen.getByTestId("guests-filter-verb").querySelectorAll("option")).map((o) => o.textContent);
    expect(opts).toContain("List your sessions");
    expect(opts).toContain("Read a session");
  });
});
