// @vitest-environment jsdom
//
// DISP24 - the control banner: no DOM node when dispatch is off or there is nothing to show, one line of the
// daemon's own text per act addressed to the session (three at most, newest first, then a "+N more" link to the
// filtered board), the hands-off and paused states with the button that undoes them, the operator-route posts,
// the board's read-only wording and a refusal caption. The wire is a stubbed fetch; nothing is optimistic.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { DispatchAct } from "../../api/dispatch";
import { READ_ONLY_TEXT } from "../../lib/dispatchBoard";

const idm = vi.hoisted(() => ({ admitted: true }));
vi.mock("../../hooks/useArtifactHost", () => ({
  useIdentity: () => ({ terminal_admitted: idm.admitted }),
}));
import { ControlBanner } from "./ControlBanner";

const SID = "s-target";

function act(seq: number, over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: 1_700_000_000 + seq,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: `s-${seq}`, harness: "claude", strength: "claimed" },
    to: { session_id: SID, harness: "omp", cwd_basename: "repo" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "operator",
    state: "queued",
    unconfirmed: false,
    text: `claimed claude session s-${seq} sent to omp session ${SID}`,
    ...over,
  };
}

interface Wire {
  probe: number; // status of the probe read
  acts: DispatchAct[];
  policy: { paused: boolean; hands_off: string[] };
  post: { status: number; body: unknown };
  posts: { url: string; body: unknown; intent: string | null }[];
  urls: string[];
}
let wire: Wire;

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

beforeEach(() => {
  idm.admitted = true;
  wire = {
    probe: 200,
    acts: [],
    policy: { paused: false, hands_off: [] },
    post: { status: 200, body: { ids: ["d-90"] } },
    posts: [],
    urls: [],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown, init?: RequestInit) => {
      const url = String(input);
      wire.urls.push(url);
      if (init?.method === "POST") {
        const headers = new Headers(init.headers);
        wire.posts.push({
          url,
          body: init.body ? JSON.parse(String(init.body)) : null,
          intent: headers.get("x-kb-intent"),
        });
        return json(wire.post.status, wire.post.body);
      }
      if (url.startsWith("/api/dispatch/policy")) return json(200, wire.policy);
      if (url.includes("session=")) return json(200, { items: wire.acts, next_cursor: null });
      if (wire.probe !== 200) return new Response(null, { status: wire.probe });
      return json(200, { items: [], next_cursor: null });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(phone = false) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <ControlBanner sid={SID} phone={phone} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const settle = () => new Promise((r) => setTimeout(r, 30));

describe("ControlBanner", () => {
  it("renders no DOM node at all when dispatch is off (the probe is a bodiless 404)", async () => {
    wire.probe = 404;
    wire.acts = [act(1)];
    const { container } = mount();
    await waitFor(() => expect(wire.urls.some((u) => u.startsWith("/api/dispatch?limit=1"))).toBe(true));
    await settle();
    expect(container.firstChild).toBeNull();
    // Off: the banner asked for nothing but the probe.
    expect(wire.urls.filter((u) => u.includes("session=") || u.includes("policy"))).toEqual([]);
  });

  it("renders no node when there is nothing to show and the session is not hands-off", async () => {
    const { container } = mount();
    await waitFor(() => expect(wire.urls.some((u) => u.includes("session="))).toBe(true));
    await settle();
    expect(container.firstChild).toBeNull();
  });

  it("renders no node for a permission request that was answered, however long ago", async () => {
    wire.acts = [act(1, { kind: "answer", state: "delivered", answers: { tool: "Bash", args_sha: "x", args_scrubbed: "ls" } })];
    const { container } = mount();
    await waitFor(() => expect(wire.urls.some((u) => u.includes("session="))).toBe(true));
    await settle();
    expect(container.firstChild).toBeNull();
  });

  it("lists three acts newest first as the daemon's own text, then +N more to the filtered board", async () => {
    wire.acts = [act(1), act(2), act(3), act(4), act(5, { to: { session_id: "s-other", harness: "omp", cwd_basename: "" } })];
    wire.acts.push(act(6, { state: "replied" }));
    mount();
    const lines = await screen.findAllByTestId("control-act");
    expect(lines.map((l) => l.getAttribute("data-act-id"))).toEqual(["d-4", "d-3", "d-2"]);
    expect(within(lines[0]).getByText(act(4).text)).toBeTruthy();
    expect(within(lines[0]).getByTestId("control-act-state").textContent).toBe("queued");
    const more = screen.getByTestId("control-more");
    expect(more.textContent).toBe("+1 more");
    expect(more.getAttribute("href")).toBe(`/dispatch?session=${SID}`);
  });

  it("shows the daemon text as text: markup in it stays literal", async () => {
    wire.acts = [act(1, { text: "<b>bold</b> <img src=x onerror=alert(1)>" })];
    const { container } = mount();
    const line = await screen.findByTestId("control-act");
    expect(line.textContent).toContain("<b>bold</b> <img src=x onerror=alert(1)>");
    expect(container.querySelector("b")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
  });

  it("an idle session with acts offers Hands-off, which posts on:true with the terminal intent header", async () => {
    wire.acts = [act(1)];
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Hands-off" }));
    await waitFor(() => expect(wire.posts).toHaveLength(1));
    expect(wire.posts[0]).toEqual({
      url: "/api/dispatch/hands-off",
      body: { session_id: SID, on: true },
      intent: "terminal",
    });
  });

  it("a hands-off session says so and Allow again posts on:false", async () => {
    wire.policy = { paused: false, hands_off: [SID] };
    mount();
    const line = await screen.findByTestId("control-handsoff");
    expect(line.textContent).toContain("Hands-off: agents cannot send to this session");
    expect(screen.queryByRole("button", { name: "Hands-off" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Allow again" }));
    await waitFor(() => expect(wire.posts).toHaveLength(1));
    expect(wire.posts[0].url).toBe("/api/dispatch/hands-off");
    expect(wire.posts[0].body).toEqual({ session_id: SID, on: false });
  });

  it("a paused daemon says so, alone, and Resume posts the resume route", async () => {
    wire.policy = { paused: true, hands_off: [] };
    mount();
    const line = await screen.findByTestId("control-paused");
    expect(line.textContent).toContain("Dispatch is paused");
    expect(screen.queryByTestId("control-act")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(wire.posts).toHaveLength(1));
    expect(wire.posts[0].url).toBe("/api/dispatch/resume");
  });

  it("is read-only with the board's own wording when the terminal tier is not admitted", async () => {
    idm.admitted = false;
    wire.acts = [act(1)];
    mount();
    const btn = (await screen.findByRole("button", { name: "Hands-off" })) as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    expect(screen.getByTestId("control-readonly").textContent).toBe(READ_ONLY_TEXT);
    fireEvent.click(btn);
    await settle();
    expect(wire.posts).toEqual([]);
  });

  it("captions a refusal and changes nothing itself", async () => {
    wire.acts = [act(1)];
    wire.post = { status: 403, body: { title: "Forbidden", detail: "origin not allowed" } };
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Hands-off" }));
    const alert = await screen.findByTestId("control-error");
    expect(alert.textContent).toBe("Refused by the terminal gate: origin not allowed");
    // No optimistic state: the button is still the idle one.
    expect(screen.getByRole("button", { name: "Hands-off" })).toBeTruthy();
    expect(screen.queryByTestId("control-handsoff")).toBeNull();
  });

  it("marks the phone variant and keeps the act list in flow", async () => {
    wire.acts = [act(1)];
    mount(true);
    const banner = await screen.findByTestId("control-banner");
    expect(banner.className).toContain("kb-ctlbanner--phone");
    for (const b of screen.getAllByRole("button")) expect(b.className).toContain("kb-dispatch__btn");
  });
});
