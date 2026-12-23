// @vitest-environment jsdom
//
// GSPA2 - the drops on the Guests board, end to end in jsdom: the real route, hooks, API module and components over a
// stubbed `fetch`. The one thing stubbed besides the network is the confirm host (`useConfirm`): its options are
// captured so a test can read the sentences the operator is asked to agree to. Each test names the property it
// pins; the PR body names the production line whose removal makes it fail.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { ReactNode } from "react";
import type { GuestDrop, GuestDropDetail, GuestOverview } from "../api/guest";
import {
  DROP_CHANGED_TEXT,
  DROPS_DENIED_TEXT,
  LOCKED_GONE_TEXT,
  NOT_ADMITTED_PROMOTE_TEXT,
  NOT_ADMITTED_RESTORE_TEXT,
} from "../lib/guestBoard";

const NOW_S = Math.floor(Date.now() / 1000);
const SHA_B = "b".repeat(64);
const SHA_C = "c".repeat(64);

let identity: unknown = { guest: { enabled: true, admitted: true } };
const m = vi.hoisted(() => ({ confirm: vi.fn() }));
vi.mock("../hooks/useDocumentTitle", () => ({ useDocumentTitle: () => {} }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => NOW_S * 1000 }));
vi.mock("../components/ConfirmProvider", () => ({
  useConfirm: () => (opts: unknown) => m.confirm(opts),
}));

import GuestsRoute from "./guests";

interface Req {
  method: string;
  url: URL;
  headers: Headers;
  body: string | null;
}
const reqs: Req[] = [];
let pendingList: GuestDrop[] = [];
let decidedList: GuestDrop[] = [];
let details: Record<string, GuestDropDetail> = {};
let textIncluded = true;
let promoteReply: () => Response = () => json(200, { kb: "docs", rel: "captures/guest-drop-d-aaaaaaaa.md", id: "x" });
let rejectGate: Promise<void> | null = null;
// GSPA2R: a daemon that follows its own decisions (a reject moves the drop from pending to decided, a restore moves it
// back), pages of the decided feed, and a pending read the daemon refuses.
let follow = false;
let decidedPages: GuestDrop[][] | null = null;
let pendingDenied = false;

const json = (status: number, body: unknown, ct = "application/json") =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": ct } });

function overviewOf(over: Partial<GuestOverview> = {}): GuestOverview {
  return {
    state: "mounted",
    problems: [],
    hostname: "guest.example.com",
    ceiling: ["docs"],
    blocked: [],
    drops: { enabled: true, why_not: null },
    store: { ok: true, why: null },
    paused_all: null,
    ledger_unreadable: null,
    pending_drops: pendingList.length,
    head_seq: { acts: 5, access: 100 },
    log_floor_at: NOW_S - 86400,
    preauth: { failures: 0, throttled: 0, dead_presentations: 0, since: NOW_S - 3600 },
    edge_warning: false,
    budget_built: true,
    grants: [],
    ...over,
  };
}

function drop(id: string, over: Partial<GuestDrop> = {}): GuestDrop {
  return {
    id,
    grant: "abcd1234",
    grant_label: "acme-bot",
    state: "pending",
    created: NOW_S - 3600,
    bytes: 120,
    sha256: SHA_B,
    decided: null,
    promoted: null,
    rejected_via_api: false,
    grant_state: "live",
    title: "Release notes",
    note: "for the docs",
    tags: ["notes"],
    ...over,
  };
}

function detailOf(d: GuestDrop, over: Partial<GuestDropDetail> = {}): GuestDropDetail {
  return {
    ...d,
    body: "# Release notes\n\nHello",
    promote_targets: [
      { kb: "docs", capture_dir: "captures", readable_by: [] },
      { kb: "public", capture_dir: "inbox/guests", readable_by: ["reader"] },
      { kb: "shared", capture_dir: "drops", readable_by: ["reader", "guest"] },
    ],
    text_included: true,
    ...over,
  };
}

const A = "d-aaaaaaaa";
const B = "d-bbbbbbbb";
const C = "d-cccccccc";
const D = "d-dddddddd";

beforeEach(() => {
  reqs.length = 0;
  identity = { guest: { enabled: true, admitted: true } };
  pendingList = [];
  decidedList = [];
  details = {};
  textIncluded = true;
  rejectGate = null;
  follow = false;
  decidedPages = null;
  pendingDenied = false;
  promoteReply = () => json(200, { kb: "docs", rel: "captures/guest-drop-d-aaaaaaaa.md", id: "x" });
  m.confirm.mockReset();
  m.confirm.mockResolvedValue(true);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown, init?: RequestInit) => {
      const url = new URL(String(input), "http://daemon.test");
      const method = init?.method ?? "GET";
      reqs.push({ method, url, headers: new Headers(init?.headers), body: typeof init?.body === "string" ? init.body : null });
      const path = url.pathname;
      if (method === "POST") {
        if (path.endsWith("/promote")) return promoteReply();
        if (path.endsWith("/reject")) {
          if (rejectGate) await rejectGate;
          const id = path.split("/")[4];
          if (follow) {
            const d = pendingList.find((x) => x.id === id);
            pendingList = pendingList.filter((x) => x.id !== id);
            if (d) decidedList = [...decidedList, { ...d, state: "rejected", decided: { at: NOW_S - 10, by: "nik", via: "spa" } }];
          }
          return json(200, { id, state: "rejected", seq: 8 });
        }
        if (path.endsWith("/restore")) {
          const id = path.split("/")[4];
          if (follow) {
            const d = decidedList.find((x) => x.id === id);
            decidedList = decidedList.filter((x) => x.id !== id);
            if (d) pendingList = [...pendingList, { ...d, state: "pending", decided: null }];
          }
          return json(200, { id, state: "pending", seq: 9 });
        }
        return json(200, { changed: true, grant: "*", seq: 7 });
      }
      if (path === "/api/guest") return json(200, overviewOf());
      if (path === "/api/guest/log") {
        return json(200, { kind: "access", rows: [], next_cursor: null, head_seq: 100, log_floor_at: null, text_included: true });
      }
      if (path === "/api/guest/drops") {
        if (pendingDenied && url.searchParams.get("state") === "pending") return new Response(null, { status: 403 });
        if (decidedPages !== null && url.searchParams.get("state") !== "pending") {
          const at = Number((url.searchParams.get("cursor") ?? "p0").slice(1));
          const next = at + 1 < decidedPages.length ? `p${at + 1}` : null;
          return json(200, { drops: decidedPages[at] ?? [], next_cursor: next, head_seq: 3, text_included: true });
        }
        const list = url.searchParams.get("state") === "pending" ? pendingList : decidedList;
        // Newest first, as the daemon sends them.
        const sorted = [...list].sort((a, b) => b.created - a.created);
        return json(200, { drops: sorted, next_cursor: null, head_seq: 3, text_included: textIncluded });
      }
      const one = path.match(/^\/api\/guest\/drops\/(d-[0-9a-f]{8})$/);
      if (one) {
        const d = details[one[1]];
        return d ? json(200, d) : json(404, { type: "urn:kb:errors:guest-drop-not-found", title: "Not Found", detail: "no such drop" }, "application/problem+json");
      }
      return new Response(null, { status: 404 });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.localStorage.clear();
  window.sessionStorage.clear();
});

function Probe() {
  const l = useLocation();
  return <span data-testid="loc">{`${l.pathname}${l.search}`}</span>;
}

function mount(entry = "/guests") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return {
    qc,
    ...render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[entry]}>
          <Probe />
          <GuestsRoute />
        </MemoryRouter>
      </QueryClientProvider>,
    ),
  };
}

const posts = () => reqs.filter((r) => r.method === "POST");
const detailGets = (id: string) => reqs.filter((r) => r.method === "GET" && r.url.pathname === `/api/guest/drops/${id}`);
const heads = () => screen.getAllByTestId("guests-drop-head");
const ids = () => screen.getAllByTestId("guests-drop").map((li) => li.getAttribute("data-drop-id"));
const refresh = async (qc: QueryClient) => {
  await act(async () => {
    await qc.invalidateQueries({ queryKey: ["guest"] });
  });
};

/** Click the head of a row and wait until its panel has read the drop. */
async function open(id: string) {
  const li = await waitFor(() => {
    const el = document.querySelector(`[data-testid="guests-drop"][data-drop-id="${id}"]`);
    if (!el) throw new Error("row not there");
    return el as HTMLElement;
  });
  fireEvent.click(within(li).getByTestId("guests-drop-head"));
  const panel = await within(li).findByTestId("guests-drop-panel");
  await waitFor(() => expect(within(panel).queryByText("Reading the drop.")).toBeNull());
  return li;
}

function setup(...list: GuestDrop[]) {
  pendingList = list;
  for (const d of list) details[d.id] = detailOf(d);
}

describe("Waiting for you", () => {
  it("is absent when nothing waits, and Decided is collapsed and reads nothing until it is opened", async () => {
    mount();
    await screen.findByTestId("guests-decided-block");
    await waitFor(() => expect(reqs.some((r) => r.url.pathname === "/api/guest/drops")).toBe(true));
    expect(screen.queryByTestId("guests-waiting")).toBeNull();
    expect(reqs.filter((r) => r.url.pathname === "/api/guest/drops" && r.url.searchParams.get("state") !== "pending")).toHaveLength(0);
    expect(screen.queryByTestId("guests-decided-body")).toBeNull();
  });

  it("lists every pending drop, the one that has waited longest first, with the count in the heading", async () => {
    setup(drop(B, { created: NOW_S - 600, title: "second" }), drop(A, { created: NOW_S - 7200, title: "first" }), drop(C, { created: NOW_S - 60, title: "third" }));
    mount();
    await screen.findByRole("heading", { name: "Waiting for you (3)" });
    expect(ids()).toEqual([A, B, C]);
    expect(heads().map((h) => within(h).getByTestId("guests-quote").textContent)).toEqual(["first", "second", "third"]);
    // The row names the key and its id.
    expect(heads()[0].textContent).toContain("acme-bot");
    expect(heads()[0].textContent).toContain("abcd1234");
  });

  it("says when a key was revoked after it filed the drop", async () => {
    setup(drop(A, { grant_state: "revoked" }));
    mount();
    await screen.findByTestId("guests-drop");
    expect(heads()[0].textContent).toContain("This key was revoked after it filed this.");
  });

  it("opens one drop at a time and keeps the open one in the URL as ?drop=<id> (and no text)", async () => {
    setup(drop(A, { title: "SECRET-TITLE-1" }), drop(B, { created: NOW_S - 10, title: "SECRET-TITLE-2" }));
    mount();
    await open(A);
    expect(screen.getByTestId("loc").textContent).toBe(`/guests?drop=${A}`);
    await open(B);
    expect(screen.getAllByTestId("guests-drop-panel")).toHaveLength(1);
    expect(screen.getByTestId("loc").textContent).toBe(`/guests?drop=${B}`);
    expect(screen.getByTestId("loc").textContent).not.toContain("SECRET");
  });

  it("opens the drop a link points at", async () => {
    setup(drop(A), drop(B, { created: NOW_S - 10 }));
    mount(`/guests?drop=${B}`);
    const panel = await screen.findByTestId("guests-drop-panel");
    expect(panel.getAttribute("data-drop-id")).toBe(B);
  });

  it("reads every drop with the guest intent header, and the board's own reads of the overview without it", async () => {
    setup(drop(A));
    mount();
    await open(A);
    const gets = reqs.filter((r) => r.method === "GET" && r.url.pathname.startsWith("/api/guest/drops"));
    expect(gets.length).toBeGreaterThanOrEqual(2);
    for (const g of gets) expect(g.headers.get("x-kb-intent")).toBe("guest");
    for (const o of reqs.filter((r) => r.url.pathname === "/api/guest")) expect(o.headers.get("x-kb-intent")).toBeNull();
  });
});

describe("what the operator sees of the text", () => {
  const BODY = "# T\n\n<b>bold</b> **x** [l](https://e.example)\n\u202eevil\tTab";

  it("the source is the body exactly: Markdown and HTML-looking text stay text, a bidi override is made visible", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), { body: BODY });
    mount();
    await open(A);
    const pre = await screen.findByTestId("guests-drop-source");
    expect(pre.textContent).toBe("# T\n\n<b>bold</b> **x** [l](https://e.example)\n\\u{202e}evil\tTab");
    expect(pre.children).toHaveLength(0);
    expect(document.querySelector("[data-testid=guests-drop-panel] b")).toBeNull();
    expect(document.body.textContent).not.toMatch(/[\u202a-\u202e]/u);
  });

  it("the default view is the source, always; Preview is a second segment", async () => {
    setup(drop(A));
    mount();
    await open(A);
    expect(screen.getByTestId("guests-view-source").getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByTestId("guests-preview")).toBeNull();
    fireEvent.click(screen.getByTestId("guests-view-preview"));
    expect(screen.getByTestId("guests-preview")).toBeTruthy();
    expect(screen.queryByTestId("guests-drop-source")).toBeNull();
    fireEvent.click(screen.getByTestId("guests-view-source"));
    expect(screen.getByTestId("guests-drop-source")).toBeTruthy();
  });

  it("the preview has no link, no image and no raw HTML element; a link is its text followed by its address", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), {
      body: "[click](https://evil.example/x) ![pic](https://evil.example/p.png) <b>raw</b> <script>alert(1)</script>\n\n<https://auto.example/y>\n\n## Heading",
    });
    mount();
    await open(A);
    fireEvent.click(await screen.findByTestId("guests-view-preview"));
    const view = screen.getByTestId("guests-preview");
    expect(view.querySelectorAll("a, img, b, script, iframe, h1, h2, input")).toHaveLength(0);
    expect(view.querySelector("[href]")).toBeNull();
    expect(view.querySelector("[src]")).toBeNull();
    const t = view.textContent ?? "";
    expect(t).toContain("click (https://evil.example/x)");
    expect(t).toContain("[image: pic (https://evil.example/p.png)]");
    expect(t).toContain("<b>raw</b>");
    expect(t).toContain("<script>alert(1)</script>");
    expect(t).toContain("(https://auto.example/y)");
    expect(t).toContain("Heading");
  });

  it("shows the note and the tags as quoted plain text", async () => {
    setup(drop(A, { note: "<i>n</i>", tags: ["t1", "<u>t2</u>"] }));
    mount();
    await open(A);
    const note = screen.getByTestId("guests-drop-note");
    expect(within(note).getByTestId("guests-quote").textContent).toBe("<i>n</i>");
    expect(within(note).getByTestId("guests-quote").children).toHaveLength(0);
    expect(within(screen.getByTestId("guests-drop-tags")).getAllByTestId("guests-quote").map((q) => q.textContent)).toEqual(["t1", "<u>t2</u>"]);
  });

  it("says the text is not shown to this browser, and offers no Promote, when the daemon left it out", async () => {
    const d = drop(A);
    delete d.title;
    delete d.note;
    delete d.tags;
    pendingList = [d];
    textIncluded = false;
    details[A] = { ...detailOf(d), text_included: false };
    delete details[A].body;
    mount();
    await screen.findByTestId("guests-drop");
    expect(heads()[0].textContent).toContain("text not shown to this browser");
    await open(A);
    expect(screen.getByTestId("guests-drop-hidden").textContent).toBe("text not shown to this browser");
    expect(screen.queryByTestId("guests-drop-source")).toBeNull();
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    expect((screen.getByTestId("guests-promote") as HTMLButtonElement).disabled).toBe(true);
  });

  it("never puts the title, note, tags or body in an attribute, the document title, the URL or storage", async () => {
    const secret = drop(A, { title: "SECRET-TITLE-xyz", note: "SECRET-NOTE-xyz", tags: ["SECRET-TAG-xyz"] });
    setup(secret);
    details[A] = detailOf(secret, { body: "SECRET-BODY-xyz" });
    mount();
    await open(A);
    expect(document.body.textContent).toContain("SECRET-BODY-xyz");
    fireEvent.click(screen.getByTestId("guests-view-preview"));
    fireEvent.click(screen.getByTestId("guests-reject"));
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    for (const el of Array.from(document.querySelectorAll("*"))) {
      for (const a of Array.from(el.attributes)) {
        expect(`${el.tagName} ${a.name}=${a.value}`).not.toContain("SECRET-");
      }
    }
    expect(document.title).not.toContain("SECRET-");
    expect(screen.getByTestId("loc").textContent).not.toContain("SECRET-");
    expect(JSON.stringify(window.localStorage) + JSON.stringify(window.sessionStorage)).not.toContain("SECRET-");
    for (const r of reqs) expect(r.url.href).not.toContain("SECRET-");
  });
});

describe("Promote", () => {
  it("preselects no corpus: the picker starts empty and Promote is off until the operator picks one", async () => {
    setup(drop(A));
    mount();
    await open(A);
    const select = screen.getByTestId("guests-promote-target") as HTMLSelectElement;
    expect(select.value).toBe("");
    expect((screen.getByTestId("guests-promote") as HTMLButtonElement).disabled).toBe(true);
    expect(Array.from(select.options).map((o) => o.textContent)).toEqual(["Choose a corpus", "docs", "public", "shared"]);
    fireEvent.change(select, { target: { value: "docs" } });
    expect((screen.getByTestId("guests-promote") as HTMLButtonElement).disabled).toBe(false);
  });

  it("names the folder, and warns about the audience exactly when readable_by is not empty", async () => {
    setup(drop(A));
    mount();
    await open(A);
    const pick = (kb: string) => fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: kb } });
    pick("docs");
    expect(screen.getByTestId("guests-promote-folder").textContent).toBe("It will be written to the folder captures of docs.");
    expect(screen.queryByTestId("guests-promote-audience")).toBeNull();
    pick("public");
    expect(screen.getByTestId("guests-promote-folder").textContent).toContain("inbox/guests");
    expect(screen.getByTestId("guests-promote-audience").textContent).toBe(
      "This corpus is also open to reader links: whoever holds one will be able to read this text.",
    );
    pick("shared");
    expect(screen.getByTestId("guests-promote-audience").textContent).toBe(
      "This corpus is also open to reader links and to guest keys: whoever holds one will be able to read this text.",
    );
    pick("docs");
    expect(screen.queryByTestId("guests-promote-audience")).toBeNull();
  });

  it("asks through the confirm host, naming title, corpus, folder, audience and what happens next", async () => {
    setup(drop(A, { title: "Release notes" }));
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "public" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(m.confirm).toHaveBeenCalledTimes(1));
    const opts = m.confirm.mock.calls[0][0] as { title: string; body: ReactNode };
    expect(opts.title).not.toContain("Release notes");
    const shown = render(<div>{opts.body}</div>);
    const text = shown.container.textContent ?? "";
    expect(text).toContain("Release notes");
    expect(text).toContain("public");
    expect(text).toContain("inbox/guests");
    expect(shown.getByTestId("guests-confirm-audience").textContent).toBe(
      "This corpus is also open to reader links: whoever holds one will be able to read this text.",
    );
    expect(text).toContain("From then on it is ordinary text of this corpus: your agents will read it.");
    shown.unmount();
  });

  it("the confirm of a corpus nobody else can read carries no audience line", async () => {
    setup(drop(A));
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(m.confirm).toHaveBeenCalledTimes(1));
    const opts = m.confirm.mock.calls[0][0] as { body: ReactNode };
    const shown = render(<div>{opts.body}</div>);
    expect(shown.queryByTestId("guests-confirm-audience")).toBeNull();
    expect(shown.container.textContent).toContain("captures");
    shown.unmount();
  });

  it("sends the sha256 of the body that is on screen, the chosen corpus and the operator's tags, and shows a link to the new document", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A, { sha256: SHA_B }));
    promoteReply = () => json(200, { kb: "public", rel: "inbox/guests/guest-drop-d-aaaaaaaa.md", id: "abc123" });
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "public" } });
    fireEvent.change(screen.getByTestId("guests-promote-tags"), { target: { value: " x, y ,, " } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url.pathname).toBe(`/api/guest/drops/${A}/promote`);
    expect(JSON.parse(posts()[0].body ?? "null")).toEqual({ kb: "public", sha256: SHA_B, tags: ["x", "y"] });
    expect(posts()[0].headers.get("x-kb-intent")).toBe("guest");
    expect(posts()[0].headers.has("origin")).toBe(false);
    const done = await screen.findByTestId("guests-drop-done");
    const link = within(done).getByRole("link");
    expect(link.getAttribute("href")).toBe("/a/public/inbox/guests/guest-drop-d-aaaaaaaa.md");
    expect(screen.queryByTestId("guests-drop-panel")).toBeNull();
    expect(screen.getByTestId("loc").textContent).toBe("/guests");
    expect(screen.getByRole("heading", { name: "Waiting for you (0)" })).toBeTruthy();
  });

  it("sends nothing when the operator declines the confirm", async () => {
    setup(drop(A));
    m.confirm.mockResolvedValue(false);
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(m.confirm).toHaveBeenCalledTimes(1));
    await act(async () => {
      await Promise.resolve();
    });
    expect(posts()).toHaveLength(0);
    expect(screen.queryByTestId("guests-drop-done")).toBeNull();
  });

  it("a 412 decides nothing: it says the drop changed, reads it again, shows the new text, and does not retry", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A, { sha256: SHA_B }), { body: "first text" });
    promoteReply = () => {
      // The stored text changes just before the answer.
      details[A] = detailOf(drop(A, { sha256: SHA_C }), { body: "second text" });
      return json(412, { type: "urn:kb:errors:drop-body-changed", title: "Precondition Failed", detail: "the text changed" }, "application/problem+json");
    };
    mount();
    await open(A);
    expect((await screen.findByTestId("guests-drop-source")).textContent).toBe("first text");
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(JSON.parse(posts()[0].body ?? "null").sha256).toBe(SHA_B);
    expect((await screen.findByTestId("guests-drop-error")).textContent).toBe(DROP_CHANGED_TEXT);
    await waitFor(() => expect(screen.getByTestId("guests-drop-source").textContent).toBe("second text"));
    expect(detailGets(A).length).toBeGreaterThanOrEqual(2);
    expect(screen.queryByTestId("guests-drop-done")).toBeNull();
    // Nothing is retried; the next Promote, by the operator, carries the NEW hash.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(posts()).toHaveLength(1);
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(posts()).toHaveLength(2));
    expect(JSON.parse(posts()[1].body ?? "null").sha256).toBe(SHA_C);
  });

  it("shows the daemon's own sentence when a promote is refused", async () => {
    setup(drop(A));
    promoteReply = () =>
      json(409, { type: "urn:kb:errors:guest-promote-partial", title: "Conflict", detail: "an earlier promote left docs/captures/x.md" }, "application/problem+json");
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    expect((await screen.findByTestId("guests-drop-error")).textContent).toBe("an earlier promote left docs/captures/x.md");
    expect(screen.queryByTestId("guests-drop-done")).toBeNull();
  });

  it("two taps on Promote ask once: the button is off while the confirm is open", async () => {
    setup(drop(A));
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    m.confirm.mockImplementation(async () => {
      await gate;
      return true;
    });
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    fireEvent.click(screen.getByTestId("guests-promote"));
    expect(m.confirm).toHaveBeenCalledTimes(1);
    await act(async () => {
      release();
      await Promise.resolve();
    });
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(m.confirm).toHaveBeenCalledTimes(1);
  });
});

describe("a promote that did not finish", () => {
  it("warns, presets and locks the corpus, and turns Reject off with the same words", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), { unfinished_promote: { kb: "public", rel: "inbox/guests/guest-drop-d-aaaaaaaa.md" } });
    mount();
    await open(A);
    const words =
      "An earlier promote wrote this text to public/inbox/guests/guest-drop-d-aaaaaaaa.md and did not finish. Promote it there to finish, or delete that file.";
    expect(screen.getByTestId("guests-unfinished").textContent).toBe(words);
    const select = screen.getByTestId("guests-promote-target") as HTMLSelectElement;
    expect(select.value).toBe("public");
    expect(select.disabled).toBe(true);
    expect((screen.getByTestId("guests-reject") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("guests-reject-locked").textContent).toBe(words);
    expect((screen.getByTestId("guests-promote") as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("Reject", () => {
  it("opens a one-line reason captioned that the agent can read it, asks for no confirm, and sends the reason", async () => {
    setup(drop(A));
    mount();
    await open(A);
    expect(screen.queryByTestId("guests-reject-form")).toBeNull();
    fireEvent.click(screen.getByTestId("guests-reject"));
    expect(screen.getByTestId("guests-reject-caption").textContent).toBe("The agent can read this reason.");
    fireEvent.change(screen.getByTestId("guests-reject-reason"), { target: { value: "not for this corpus" } });
    fireEvent.click(screen.getByTestId("guests-reject-send"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(m.confirm).not.toHaveBeenCalled();
    expect(posts()[0].url.pathname).toBe(`/api/guest/drops/${A}/reject`);
    expect(JSON.parse(posts()[0].body ?? "null")).toEqual({ reason: "not for this corpus" });
    expect(posts()[0].headers.get("x-kb-intent")).toBe("guest");
    expect((await screen.findByTestId("guests-drop-done")).textContent).toContain("Rejected");
  });

  it("two quick clicks on Reject send one request", async () => {
    setup(drop(A));
    let release: () => void = () => {};
    rejectGate = new Promise<void>((r) => {
      release = r;
    });
    mount();
    await open(A);
    fireEvent.click(screen.getByTestId("guests-reject"));
    const send = screen.getByTestId("guests-reject-send");
    // All three taps land inside ONE act: React has not re-rendered, so the button is not yet disabled and only the
    // action slot's in-flight guard (`inFlight` in `useGuestActions.run`) can keep the second and third away.
    await act(async () => {
      fireEvent.click(send);
      fireEvent.click(send);
      fireEvent.click(send);
    });
    await waitFor(() => expect(posts()).toHaveLength(1));
    await act(async () => {
      release();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(posts()).toHaveLength(1);
  });

  it("narrows: it works for a session that is not admitted, while Promote does not", async () => {
    identity = { guest: { enabled: true, admitted: false } };
    setup(drop(A));
    mount();
    await open(A);
    const promote = screen.getByTestId("guests-promote") as HTMLButtonElement;
    expect(promote.disabled).toBe(true);
    expect(screen.getByTestId("guests-promote-caption").textContent).toBe(NOT_ADMITTED_PROMOTE_TEXT);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    expect(promote.disabled).toBe(true);
    fireEvent.click(promote);
    expect(m.confirm).not.toHaveBeenCalled();
    const reject = screen.getByTestId("guests-reject") as HTMLButtonElement;
    expect(reject.disabled).toBe(false);
    fireEvent.click(reject);
    fireEvent.click(screen.getByTestId("guests-reject-send"));
    await waitFor(() => expect(posts()).toHaveLength(1));
  });

  it("an admitted session has no caption on Promote", async () => {
    setup(drop(A));
    mount();
    await open(A);
    expect(screen.queryByTestId("guests-promote-caption")).toBeNull();
  });
});

describe("a refresh never moves what the operator is reading or aiming at", () => {
  it("keeps the order of the rows when the list changes: a gone drop stays as a line, a new one goes last", async () => {
    setup(drop(A, { created: NOW_S - 300, title: "one" }), drop(B, { created: NOW_S - 200, title: "two" }), drop(C, { created: NOW_S - 100, title: "three" }));
    const { qc } = mount();
    await screen.findByRole("heading", { name: "Waiting for you (3)" });
    expect(ids()).toEqual([A, B, C]);
    // A is decided elsewhere; D is older than all of them; B and C trade places by date.
    pendingList = [drop(C, { created: NOW_S - 500, title: "three" }), drop(B, { created: NOW_S - 50, title: "two" }), drop(D, { created: NOW_S - 900, title: "four" })];
    await refresh(qc);
    await waitFor(() => expect(document.querySelector('[data-drop-id="' + D + '"]')).not.toBeNull());
    const rows = Array.from(document.querySelectorAll("[data-drop-id]")).filter((el) => el.closest("[data-testid=guests-droplist]") !== null && el.parentElement?.tagName === "UL");
    expect(rows.map((li) => li.getAttribute("data-drop-id"))).toEqual([A, B, C, D]);
    expect(rows[0].getAttribute("data-testid")).toBe("guests-drop-gone");
    expect(rows.slice(1).map((li) => li.getAttribute("data-testid"))).toEqual(["guests-drop", "guests-drop", "guests-drop"]);
  });

  it("a click on the open drop's Reject still reaches THAT drop after the list changed under it", async () => {
    setup(drop(A, { created: NOW_S - 300, title: "one" }), drop(B, { created: NOW_S - 200, title: "two" }));
    const { qc } = mount();
    await open(B);
    pendingList = [drop(B, { created: NOW_S - 200, title: "two" }), drop(D, { created: NOW_S - 900, title: "four" })];
    details[D] = detailOf(drop(D));
    await refresh(qc);
    await waitFor(() => expect(ids()).toContain(D));
    const panel = screen.getByTestId("guests-drop-panel");
    expect(panel.getAttribute("data-drop-id")).toBe(B);
    fireEvent.click(within(panel).getByTestId("guests-reject"));
    fireEvent.click(within(panel).getByTestId("guests-reject-send"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url.pathname).toBe(`/api/guest/drops/${B}/reject`);
  });

  it("the open body does not change when the daemon reports another text: it says the drop changed, and Promote still carries the hash on screen", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A, { sha256: SHA_B }), { body: "first text" });
    const { qc } = mount();
    await open(A);
    expect((await screen.findByTestId("guests-drop-source")).textContent).toBe("first text");
    expect(screen.queryByTestId("guests-drop-changed")).toBeNull();
    details[A] = detailOf(drop(A, { sha256: SHA_C }), { body: "second text" });
    await refresh(qc);
    expect((await screen.findByTestId("guests-drop-changed")).textContent).toContain("This drop changed");
    expect(screen.getByTestId("guests-drop-source").textContent).toBe("first text");
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(JSON.parse(posts()[0].body ?? "null").sha256).toBe(SHA_B);
  });

  it("Reload shows the new text", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A, { sha256: SHA_B }), { body: "first text" });
    const { qc } = mount();
    await open(A);
    await screen.findByTestId("guests-drop-source");
    details[A] = detailOf(drop(A, { sha256: SHA_C }), { body: "second text" });
    await refresh(qc);
    fireEvent.click(await screen.findByTestId("guests-drop-reload"));
    await waitFor(() => expect(screen.getByTestId("guests-drop-source").textContent).toBe("second text"));
    expect(screen.queryByTestId("guests-drop-changed")).toBeNull();
  });
});

describe("Decided", () => {
  const DAY = 86400;
  function decided(): GuestDrop[] {
    return [
      drop(A, {
        state: "promoted",
        created: NOW_S - 5000,
        decided: { at: NOW_S - 4000, by: "nik", via: "spa" },
        promoted: { kb: "docs", rel: "captures/guest-drop-d-aaaaaaaa.md", id: "z" },
        title: "promoted one",
      }),
      drop(B, { state: "rejected", created: NOW_S - 4000, decided: { at: NOW_S - 3000, by: "nik", via: "spa", reason: "off topic <b>" }, title: "rejected here" }),
      drop(C, { state: "rejected", created: NOW_S - 3000, decided: { at: NOW_S - 2000, by: "ops", via: "api" }, rejected_via_api: true, title: "rejected by script" }),
      drop(D, { state: "withdrawn", created: NOW_S - 2000, decided: { at: NOW_S - 1000, by: "abcd1234", via: "guest" }, title: "withdrawn one" }),
      drop("d-eeeeeeee", { state: "rejected", created: NOW_S - 60 * DAY, decided: { at: NOW_S - 40 * DAY, by: "nik", via: "spa" }, title: "old one" }),
    ];
  }
  const openDecided = async () => {
    const r = mount();
    fireEvent.click(await screen.findByTestId("guests-decided-toggle"));
    await screen.findAllByTestId("guests-decided");
    return r;
  };
  const rowOf = (id: string) => document.querySelector(`[data-testid="guests-decided"][data-drop-id="${id}"]`) as HTMLElement;

  it("shows each kind of decision as the brief says", async () => {
    decidedList = decided();
    await openDecided();
    expect(screen.getByTestId("guests-decided-toggle").getAttribute("aria-expanded")).toBe("true");
    const promoted = rowOf(A);
    expect(promoted.textContent).toContain("Promoted");
    expect(within(promoted).getByRole("link").getAttribute("href")).toBe("/a/docs/captures/guest-drop-d-aaaaaaaa.md");
    const rejected = rowOf(B);
    expect(rejected.textContent).toContain("Rejected");
    expect(rejected.textContent).toContain("by nik");
    expect(within(within(rejected).getByTestId("guests-decided-reason")).getByTestId("guests-quote").textContent).toBe("off topic <b>");
    expect(rejected.textContent).not.toContain("from a script");
    expect(rowOf(C).textContent).toContain("from a script, not from this page");
    expect(rowOf(D).textContent).toContain("Withdrawn by the agent");
    expect(within(rowOf(D)).queryByTestId("guests-restore")).toBeNull();
  });

  it("offers Restore only while the text still exists (30 days), and says why not after that", async () => {
    decidedList = decided();
    await openDecided();
    expect(within(rowOf(B)).getByTestId("guests-restore")).toBeTruthy();
    expect(within(rowOf("d-eeeeeeee")).queryByTestId("guests-restore")).toBeNull();
    expect(within(rowOf("d-eeeeeeee")).getByTestId("guests-restore-gone").textContent).toContain("deleted 30 days after the decision");
  });

  it("Restore sends the intent header, then the row says the drop is waiting again", async () => {
    decidedList = decided();
    await openDecided();
    fireEvent.click(within(rowOf(B)).getByTestId("guests-restore"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url.pathname).toBe(`/api/guest/drops/${B}/restore`);
    expect(posts()[0].headers.get("x-kb-intent")).toBe("guest");
    expect((await screen.findByTestId("guests-decided-restored")).textContent).toBe("This drop is waiting for you again.");
  });

  it("disables Restore with its caption when the session is not admitted", async () => {
    identity = { guest: { enabled: true, admitted: false } };
    decidedList = decided();
    await openDecided();
    const row = rowOf(B);
    expect((within(row).getByTestId("guests-restore") as HTMLButtonElement).disabled).toBe(true);
    expect(within(row).getByTestId("guests-restore-caption").textContent).toBe(NOT_ADMITTED_RESTORE_TEXT);
    fireEvent.click(within(row).getByTestId("guests-restore"));
    expect(posts()).toHaveLength(0);
  });

  it("does not add newer decisions under the pointer: it counts them and shows them when asked", async () => {
    decidedList = decided().slice(1, 3);
    const { qc } = await openDecided();
    const order = () => screen.getAllByTestId("guests-decided").map((li) => li.getAttribute("data-drop-id"));
    expect(order()).toEqual([C, B]);
    decidedList = [
      ...decidedList,
      drop("d-ffffffff", { state: "rejected", created: NOW_S - 10, decided: { at: NOW_S - 5, by: "nik", via: "spa" }, title: "brand new" }),
    ];
    await refresh(qc);
    expect((await screen.findByTestId("guests-decided-newer")).textContent).toBe("1 newer decided");
    expect(order()).toEqual([C, B]);
    fireEvent.click(screen.getByTestId("guests-decided-newer"));
    await waitFor(() => expect(order()).toEqual(["d-ffffffff", C, B]));
    expect(screen.queryByTestId("guests-decided-newer")).toBeNull();
  });
});

describe("review round: what a row says follows the daemon (Q1)", () => {
  const decidedRow = (id: string) => document.querySelector(`[data-testid="guests-decided"][data-drop-id="${id}"]`) as HTMLElement | null;
  const rejectOpen = async (id: string) => {
    await open(id);
    fireEvent.click(screen.getByTestId("guests-reject"));
    fireEvent.click(screen.getByTestId("guests-reject-send"));
  };

  it("reject, restore: the row is a normal row again in its place, openable and counted; reject again: Decided says rejected", async () => {
    follow = true;
    setup(drop(A, { title: "first" }), drop(B, { created: NOW_S - 10, title: "second" }));
    const { qc } = mount();
    await screen.findByRole("heading", { name: "Waiting for you (2)" });
    await rejectOpen(A);
    await screen.findByTestId("guests-drop-done");
    await refresh(qc);
    await screen.findByRole("heading", { name: "Waiting for you (1)" });
    expect(screen.getByTestId("guests-drop-done").textContent).toContain("Rejected");

    fireEvent.click(screen.getByTestId("guests-decided-toggle"));
    await waitFor(() => expect(decidedRow(A)).not.toBeNull());
    fireEvent.click(within(decidedRow(A) as HTMLElement).getByTestId("guests-restore"));
    await waitFor(() => expect(posts().filter((r) => r.url.pathname.endsWith("/restore"))).toHaveLength(1));
    await refresh(qc);

    // The daemon holds A as pending again: the outcome line is gone, A is where it was (first), counted, and opens.
    await screen.findByRole("heading", { name: "Waiting for you (2)" });
    expect(screen.queryByTestId("guests-drop-done")).toBeNull();
    expect(ids()).toEqual([A, B]);
    await open(A);
    expect(screen.getByTestId("guests-drop-panel").getAttribute("data-drop-id")).toBe(A);
    await waitFor(() => expect(screen.getByTestId("guests-decided-restored").textContent).toBe("This drop is waiting for you again."));

    // Decided again: the Waiting line says rejected, and Decided no longer says "waiting for you again".
    fireEvent.click(screen.getByTestId("guests-reject"));
    fireEvent.click(screen.getByTestId("guests-reject-send"));
    await screen.findByTestId("guests-drop-done");
    await refresh(qc);
    await waitFor(() => expect(screen.queryByTestId("guests-decided-restored")).toBeNull());
    expect((decidedRow(A) as HTMLElement).getAttribute("data-state")).toBe("rejected");
    expect(screen.getByTestId("guests-drop-done").textContent).toContain("Rejected");
    await screen.findByRole("heading", { name: "Waiting for you (1)" });
  });

  it("an outcome line stands while the daemon's list has not caught up with the decision", async () => {
    // `follow` is off: the list keeps holding the drop after the reject, as a list that is still being re-read does.
    setup(drop(A));
    const { qc } = mount();
    await rejectOpen(A);
    await screen.findByTestId("guests-drop-done");
    await refresh(qc);
    expect(screen.getByTestId("guests-drop-done").textContent).toContain("Rejected");
    expect(screen.getByRole("heading", { name: "Waiting for you (0)" })).toBeTruthy();
  });
});

describe("review round: an unfinished promote whose corpus is gone (Q3), and one that appears (Q7)", () => {
  it("says that corpus can no longer take drops, and keeps Promote off", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), { unfinished_promote: { kb: "retired", rel: "captures/guest-drop-d-aaaaaaaa.md" } });
    mount();
    await open(A);
    expect(screen.getByTestId("guests-unfinished-gone").textContent).toBe(LOCKED_GONE_TEXT);
    expect((screen.getByTestId("guests-promote") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId("guests-reject") as HTMLButtonElement).disabled).toBe(true);
  });

  it("says nothing of the kind when the locked corpus is one the daemon still offers", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), { unfinished_promote: { kb: "docs", rel: "captures/x.md" } });
    mount();
    await open(A);
    expect(screen.queryByTestId("guests-unfinished-gone")).toBeNull();
  });

  it("an unfinished promote that appears while the panel is open counts as a change, and the open copy stays", async () => {
    setup(drop(A));
    const { qc } = mount();
    await open(A);
    expect(screen.queryByTestId("guests-drop-changed")).toBeNull();
    expect(screen.queryByTestId("guests-unfinished")).toBeNull();
    details[A] = detailOf(drop(A), { unfinished_promote: { kb: "docs", rel: "captures/x.md" } });
    await refresh(qc);
    expect((await screen.findByTestId("guests-drop-changed")).textContent).toContain("This drop changed");
    expect(screen.queryByTestId("guests-unfinished")).toBeNull();
    fireEvent.click(screen.getByTestId("guests-drop-reload"));
    await screen.findByTestId("guests-unfinished");
    expect(screen.queryByTestId("guests-drop-changed")).toBeNull();
  });
});

describe("review round: Decided looks past pending rows (Q4), and a denied read says so (Q5)", () => {
  const pendingRow = (n: number) => drop(`d-0000000${n}`, { title: `pending ${n}` });
  const decidedOne = drop(C, { state: "rejected", decided: { at: NOW_S - 100, by: "nik", via: "spa" }, title: "found it" });
  const decidedReads = () => reqs.filter((r) => r.url.pathname === "/api/guest/drops" && r.url.searchParams.get("state") !== "pending");

  it("loads the next page by itself while the pages so far hold no decided drop", async () => {
    decidedPages = [[pendingRow(1)], [pendingRow(2)], [decidedOne]];
    mount();
    fireEvent.click(await screen.findByTestId("guests-decided-toggle"));
    await screen.findByTestId("guests-decided");
    expect(screen.getByTestId("guests-decided").getAttribute("data-drop-id")).toBe(C);
    expect(decidedReads()).toHaveLength(3);
    expect(screen.queryByTestId("guests-decided-empty")).toBeNull();
  });

  it("stops after five pages of its own and says how far it looked, with the way to go on", async () => {
    decidedPages = [1, 2, 3, 4, 5, 6, 7, 8].map((n) => [pendingRow(n)]);
    mount();
    fireEvent.click(await screen.findByTestId("guests-decided-toggle"));
    const empty = await screen.findByTestId("guests-decided-empty");
    expect(empty.textContent).toBe("Nothing decided in the newest 6; load older.");
    expect(decidedReads()).toHaveLength(6);
    fireEvent.click(screen.getByTestId("guests-decided-older"));
    await waitFor(() => expect(decidedReads()).toHaveLength(7));
  });

  it("says plainly that nothing has been decided when there is no other page", async () => {
    decidedPages = [[pendingRow(1)]];
    mount();
    fireEvent.click(await screen.findByTestId("guests-decided-toggle"));
    expect((await screen.findByTestId("guests-decided-empty")).textContent).toBe("Nothing has been decided yet.");
  });

  it("a pending read the daemon refuses says so where the block would be, and does not hide the board", async () => {
    pendingDenied = true;
    mount();
    expect((await screen.findByTestId("guests-waiting-denied")).textContent).toBe(DROPS_DENIED_TEXT);
    expect(screen.getByTestId("guests-board")).toBeTruthy();
  });
});

describe("review round: server text and the Preview (Q7)", () => {
  it("shows the daemon's sentence with control and bidi characters made visible", async () => {
    setup(drop(A));
    promoteReply = () =>
      json(409, { type: "urn:kb:errors:guest-promote-partial", title: "Conflict", detail: "left docs/x\u202e.md\u0007" }, "application/problem+json");
    mount();
    await open(A);
    fireEvent.change(screen.getByTestId("guests-promote-target"), { target: { value: "docs" } });
    fireEvent.click(screen.getByTestId("guests-promote"));
    const err = await screen.findByTestId("guests-drop-error");
    expect(err.textContent).toBe("left docs/x\\u{202e}.md\\u{7}");
  });

  it("the preview of a CRLF body has no visible carriage returns, while the source still shows them", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), { body: "line one\r\n\r\nline two\r\n" });
    mount();
    await open(A);
    expect(screen.getByTestId("guests-drop-source").textContent).toContain("\\u{d}");
    fireEvent.click(screen.getByTestId("guests-view-preview"));
    const view = screen.getByTestId("guests-preview");
    expect(view.textContent).toContain("line one");
    expect(view.textContent).not.toContain("\\u{d}");
  });

  it("no element of the preview carries a property that came from the text (a footnote label, a fence's info word)", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), {
      body: "Text[^zz-guest-label] and a table:\n\n| a | b |\n|:-:|--:|\n| 1 | 2 |\n\n[^zz-guest-label]: the note\n\n```QQ-info-word\ncode\n```\n",
    });
    mount();
    await open(A);
    fireEvent.click(screen.getByTestId("guests-view-preview"));
    const view = screen.getByTestId("guests-preview");
    const all = Array.from(view.querySelectorAll("*"));
    // The footnote and the fenced block really were rendered as elements, or the test would prove nothing.
    expect(all.some((el) => el.tagName === "LI")).toBe(true);
    expect(all.some((el) => el.tagName === "CODE")).toBe(true);
    // Only what the page writes itself may be an attribute: its own test ids and class names, and the table
    // alignment, which is one of three words chosen by the parser, never text.
    const offending: string[] = [];
    for (const el of all) {
      for (const a of Array.from(el.attributes)) {
        const own =
          a.name === "data-testid" ||
          (a.name === "class" && a.value.startsWith("kb-guests__")) ||
          (a.name === "align" && /^(left|right|center)$/.test(a.value)) ||
          (a.name === "style" && /^text-align: ?(left|right|center);?$/.test(a.value));
        if (!own) offending.push(`${el.tagName} ${a.name}=${a.value}`);
      }
    }
    expect(offending).toEqual([]);
  });

  it("a body over the bound is not previewed: it says so and the source stays", async () => {
    setup(drop(A));
    details[A] = detailOf(drop(A), { body: "a\n".repeat(2001) });
    mount();
    await open(A);
    fireEvent.click(screen.getByTestId("guests-view-preview"));
    expect(screen.getByTestId("guests-preview-refused").textContent).toBe("This text is too large to preview. Read the source.");
    expect(screen.queryByTestId("guests-preview")).toBeNull();
    fireEvent.click(screen.getByTestId("guests-view-source"));
    expect(screen.getByTestId("guests-drop-source").textContent).toBe("a\n".repeat(2001));
    expect(screen.getByTestId("guests-board")).toBeTruthy();
  });
});

describe("tier off", () => {
  it("makes no drops request and renders nothing of this unit when the overview says the tier is off", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: unknown) => {
        reqs.push({ method: "GET", url: new URL(String(input), "http://daemon.test"), headers: new Headers(), body: null });
        return new Response(null, { status: 404 });
      }),
    );
    mount();
    await screen.findByText("The guest tier is off");
    expect(screen.queryByTestId("guests-waiting")).toBeNull();
    expect(screen.queryByTestId("guests-decided-block")).toBeNull();
    expect(reqs.filter((r) => r.url.pathname.startsWith("/api/guest/drops"))).toHaveLength(0);
  });
});
