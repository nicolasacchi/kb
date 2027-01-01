// @vitest-environment jsdom
//
// BPH-S3 — the ended card: what it says per reason, the typed Resume failure, Resume on the SAME id, Remove.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Icon } from "@kb/ui/icons";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermEnded } from "../../api/generated/TermEnded";
import type { TermRow } from "../../api/terms";

const confirmMock = vi.hoisted(() => vi.fn<(o: { title: string; body: unknown; confirmLabel?: string }) => Promise<boolean>>(async () => true));
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));
vi.mock("../../hooks/useSessionCard", () => ({
  useSessionCard: (sid: string, o?: { enabled?: boolean }) => ({
    card:
      o?.enabled === false || sid === ""
        ? null
        : { summary: { title: "fix the billing bug" }, outcome: { last_assistant_text: "All green." } },
    loading: false,
    error: null,
  }),
}));

import { EndedCard } from "./EndedCard";
import { endedOf, resumeOf } from "./pauseTestKit";

const GB = 1024 ** 3;
const ended = (o: Partial<TermEnded> = {}): TermEnded =>
  endedOf({ idle_secs: 7800, freed_bytes_est: 4.5 * GB, resume: resumeOf({ cwd: "/w/alpha" }), ...o });
const term = (e: TermEnded | undefined): TermRow => ({
  id: "t1",
  harness: "claude",
  cwd: "/w/alpha",
  started_unix: 100,
  resume_sid: null,
  pane_pid: null,
  cols: null,
  rows: null,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: "sid-1",
  ...(e === undefined ? {} : { ended: e }),
});

type Call = { method: string; url: string };
let calls: Call[];
let memory: unknown;
let terms: TermRow[];
let resumeReply: () => Response;
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

beforeEach(() => {
  calls = [];
  memory = null;
  terms = [];
  resumeReply = () => json(200, {});
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      calls.push({ method, url });
      if (url.endsWith("/resume") && method === "POST") return resumeReply();
      if (url.endsWith("/api/terms")) return json(200, { terms });
      if (url.endsWith("/api/terms/memory")) return memory === null ? json(404, {}) : json(200, memory);
      if (url.endsWith("/kill") && method === "POST") return json(200, {});
      return json(404, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(t: TermRow, onRemoved: () => void = () => {}, sessionId: string | null = "sid-1") {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <EndedCard term={t} name="billing" sessionId={sessionId} onRemoved={onRemoved} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("what the card says", () => {
  it("a policy pause: title, reason with idle and freed, the session's own words", () => {
    mount(term(ended()));
    expect(screen.getByRole("heading").textContent).toBe("Paused to free memory");
    expect(screen.getByTestId("pause-card-reason").textContent).toBe(
      "It was idle for 2 h 10 min and the machine was running low on memory, so kb stopped it to make room for other sessions. Freed about 4.5 GB.",
    );
    expect(screen.getByTestId("pause-card-first").textContent).toBe('Your last message: "fix the billing bug"');
    expect(screen.getByTestId("pause-card-last").textContent).toBe('Last line: "All green."');
    expect(screen.getByTestId("pause-card-resume").textContent).toContain("Resume");
    expect(screen.getByTestId("pause-card-conversation").getAttribute("href")).toBe("/sessions/sid-1");
  });
  it("a manual pause says you did it", () => {
    mount(term(ended({ reason: "paused_manual", by: "operator" })));
    expect(screen.getByTestId("pause-card-reason").textContent).toBe("You paused it. Freed about 4.5 GB.");
  });
  it("an out-of-memory kill is a warning with its own title", () => {
    mount(term(ended({ reason: "oom_kill", by: "host", memory: { peak_bytes: 6.1 * GB, anon_bytes: 0, swap_bytes: 0 } })));
    expect(screen.getByRole("heading").textContent).toBe("Stopped by the out-of-memory killer");
    expect(screen.getByTestId("pause-card").getAttribute("data-kind")).toBe("killed");
    expect(screen.getByTestId("pause-card-reason").textContent).toBe("The host ran out of memory and chose this session. It was using 6.1 GB.");
  });
  it("caveats appear only when the fact says so", () => {
    mount(term(ended({ dirty_cwd: true, forced: true })));
    expect(screen.getByTestId("pause-card-dirty").textContent).toBe("It left uncommitted changes in /w/alpha.");
    expect(screen.getByTestId("pause-card-forced").textContent).toBe("It did not exit cleanly; the last turn may be incomplete.");
  });
  it("one polite status region announces the state", () => {
    mount(term(ended()));
    const s = screen.getAllByRole("status");
    expect(s).toHaveLength(1);
    expect(s[0].getAttribute("aria-live")).toBe("polite");
    expect(s[0].textContent).toBe("Paused to free memory, resume available");
  });
  it("a plain exit is named neutrally and Resume follows the wire", () => {
    mount(term(ended({ reason: "exited", exit_status: 0, resume: resumeOf({ available: false, unavailable: "no_sid", cwd: "/w/alpha", resume_sid: null }) })));
    expect(screen.getByRole("heading").textContent).toBe("Session ended");
    expect(screen.queryByTestId("pause-card-resume")).toBeNull();
    expect(screen.getByTestId("pause-card-hint").textContent).toBe("Could not resume: kb does not know which session ran in it");
    expect(screen.getByTestId("pause-card-fresh")).toBeTruthy();
  });
});

describe("the card's icon and way out", () => {
  const icon = () => screen.getByTestId("pause-card").querySelector(".kb-pausecard__icon")!.innerHTML;
  /** The glyph as the DOM writes it (static markup closes its shapes differently). */
  const glyph = (node: ReactElement): string => {
    const box = document.createElement("div");
    box.innerHTML = renderToStaticMarkup(node);
    return box.innerHTML;
  };
  const later = () => screen.getByTestId("pause-card-later").textContent;

  it("a plain exit is neutral and, with no Resume, goes back to the terminals", () => {
    mount(term(ended({ reason: "exited", exit_status: 3 })));
    expect(icon()).toBe(glyph(<Icon.Stop />));
    expect(later()).toBe("Back to terminals");
    expect(screen.getByTestId("pause-card-reason").textContent).toBe("It exited with code 3.");
  });

  it("a signal keeps the warning, and Resume later where Resume is offered", () => {
    mount(term(ended({ reason: "signal", by: "unknown" })));
    expect(icon()).toBe(glyph(<Icon.Warn />));
    expect(later()).toBe("Resume later");
  });
});

describe("ended with a resumable session", () => {
  it("a signal reads Ended, never the out-of-memory words, and still offers Resume", () => {
    mount(term(ended({ reason: "signal", by: "unknown" })));
    expect(screen.getByRole("heading").textContent).toBe("Session ended");
    expect(screen.getByTestId("pause-card-resume")).toBeTruthy();
    expect(screen.getByTestId("pause-card-announce").textContent).toBe("Session ended, resume available");
    expect(screen.queryByText(/out-of-memory/)).toBeNull();
  });
  it("one the restart of the machine took says so and offers Resume", () => {
    mount(term(ended({ reason: "host_restart", by: "host", at_unix: Math.floor(new Date(2025, 0, 2, 9, 5).getTime() / 1000) })));
    expect(screen.getByRole("heading").textContent).toBe("Closed by a restart or a log out");
    expect(screen.getByTestId("pause-card-reason").textContent).toBe(
      "It was open when the machine restarted or you logged out (Jan 2, 09:05). The conversation is all there. A server or a build that ran inside it does not come back.",
    );
    expect(screen.getByTestId("pause-card-resume")).toBeTruthy();
    expect(screen.getByTestId("pause-card-announce").textContent).toBe("Closed by a restart or a log out, resume available");
  });
  it("a plain exit never offers Resume even when the wire says it could", () => {
    mount(term(ended({ reason: "exited", exit_status: 0 })));
    expect(screen.queryByTestId("pause-card-resume")).toBeNull();
  });
  it("a holder that is not answering offers neither Resume nor Remove", () => {
    mount({ ...term(ended()), unresponsive: true });
    expect(screen.queryByTestId("pause-card-resume")).toBeNull();
    expect(screen.queryByTestId("pause-card-remove")).toBeNull();
  });
});

describe("tight memory", () => {
  it("renames Resume and says why", async () => {
    memory = {
      mode: "on", state: "tight", brake: false, nothing_idle: false, psi_full_avg10: 0, swap_pct: 0,
      mem_available_bytes: 1, mem_total_bytes: 2, sessions: 1, candidates: [], last_acts: [], would_pause_7d: 0,
    };
    mount(term(ended()));
    await waitFor(() => expect(screen.getByTestId("pause-card-resume").textContent).toContain("Resume anyway"));
    expect(screen.getByTestId("pause-card-tight").textContent).toBe("Memory is tight. Another idle session may pause to make room.");
  });
});

describe("Resume", () => {
  it("posts to the same id", async () => {
    mount(term(ended()));
    fireEvent.click(screen.getByTestId("pause-card-resume"));
    await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.url.endsWith("/api/terms/t1/resume"))).toBe(true));
  });
  it("a refusal names its typed reason and keeps the card", async () => {
    resumeReply = () => json(409, { type: "urn:kb:errors:resume-cwd-missing", detail: "gone" });
    mount(term(ended()));
    fireEvent.click(screen.getByTestId("pause-card-resume"));
    const f = await screen.findByTestId("pause-card-failure");
    expect(f.getAttribute("data-kind")).toBe("cwd_missing");
    expect(f.textContent).toContain("its folder no longer exists");
    expect(screen.queryByTestId("pause-card-fresh")).toBeNull();
    // The launcher asks for another folder.
    expect(screen.getByTestId("pause-card-goes-on").getAttribute("href")).toBe("/terminals?launch=1&resume=sid-1");
  });
});

describe("a terminal in a named group", () => {
  it("says the group, and a new session is started in it", async () => {
    const e = ended({ reason: "exited", exit_status: 0, resume: resumeOf({ available: false, unavailable: "no_sid", cwd: "/w/alpha", resume_sid: null }) });
    mount({ ...term(e), group: "g1", group_name: "Corpora" });
    expect(screen.getByTestId("pause-card-group").textContent).toBe("Group: Corpora");
    fireEvent.click(screen.getByTestId("pause-card-fresh"));
    await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.url === "/api/terms")).toBe(true));
    const sent = vi.mocked(fetch).mock.calls.find(([url, init]) => String(url) === "/api/terms" && init?.method === "POST");
    expect(JSON.parse(String(sent?.[1]?.body))).toMatchObject({ cwd: "/w/alpha", group: "g1" });
  });
});

describe("the place in the list", () => {
  const shell = (): TermRow =>
    term(ended({ reason: "exited", exit_status: 0, resume: resumeOf({ available: false, unavailable: "no_sid", cwd: "/w/alpha", resume_sid: null }) }));
  const sent = (): Record<string, unknown> | null => {
    const call = vi.mocked(fetch).mock.calls.find(([url, init]) => String(url) === "/api/terms" && init?.method === "POST");
    return call === undefined ? null : (JSON.parse(String(call[1]?.body)) as Record<string, unknown>);
  };

  it.each<[string, boolean | undefined, string | undefined]>([
    ["a daemon that keeps the order is told whose place the new one takes", false, "t1"],
    ["an older one is not: it would refuse the body", undefined, undefined],
  ])("%s", async (_, order_fixed, place) => {
    mount({ ...shell(), order_fixed });
    fireEvent.click(screen.getByTestId("pause-card-fresh"));
    await waitFor(() => expect(sent()).not.toBeNull());
    expect(sent()?.place_of).toBe(place);
  });
});

describe("when Resume is not offered", () => {
  const gone = resumeOf({ available: false, unavailable: "no_sid", harness: "", cwd: null, resume_sid: null });
  const goesOn = () => screen.queryByTestId("pause-card-goes-on");

  it("the session goes on in a new terminal", () => {
    mount(term(ended({ reason: "exited", exit_status: 0 })));
    expect(goesOn()!.textContent).toBe("Continue in a new terminal");
    expect(goesOn()!.getAttribute("href")).toBe("/terminals?launch=1&resume=sid-1");
    cleanup();
    mount(term(ended()));
    expect(goesOn(), "Resume is the way").toBeNull();
  });

  it("a session kb does not know can be chosen, unless a shell ran there", () => {
    const unknown = (harness: string) => ({ ...term(ended({ reason: "oom_kill", by: "host", resume: gone })), harness, session_id: null });
    mount(unknown(""), undefined, null);
    expect(goesOn()!.textContent).toBe("Choose its session");
    expect(goesOn()!.getAttribute("href")).toBe("/terminals?launch=1&past=1");
    cleanup();
    mount(unknown("shell"), undefined, null);
    expect(goesOn()).toBeNull();
  });

  it("leads to the terminal its session was opened in since", async () => {
    terms = [{ ...term(undefined), id: "t2" }];
    mount(term(ended({ resume: resumeOf({ available: false, unavailable: "already_open", cwd: "/w/alpha" }) })));
    await waitFor(() => expect(goesOn()!.getAttribute("href")).toBe("/terminals/t2"));
    expect(goesOn()!.textContent).toBe("Open its terminal");
  });

  it("starts no second copy of a session that runs outside kb, before and after a refused Resume", async () => {
    mount(term(ended({ resume: resumeOf({ available: false, unavailable: "already_open", cwd: "/w/alpha" }) })));
    expect(goesOn()).toBeNull();
    expect(screen.getByTestId("pause-card-hint").textContent).toContain("its session runs somewhere else already");
    cleanup();
    const detail = "It still runs outside kb. End it there first.";
    resumeReply = () => json(409, { type: "urn:kb:errors:resume-unavailable", reason: "already_open", detail });
    mount(term(ended()));
    fireEvent.click(screen.getByTestId("pause-card-resume"));
    expect((await screen.findByTestId("pause-card-failure")).textContent).toContain(detail);
    expect(goesOn()).toBeNull();
  });
});

describe("Remove", () => {
  it("asks with the paused copy, then kills and leaves", async () => {
    const onRemoved = vi.fn();
    mount(term(ended()), onRemoved);
    fireEvent.click(screen.getByTestId("pause-card-remove"));
    await waitFor(() => expect(onRemoved).toHaveBeenCalled());
    expect(confirmMock.mock.calls[0][0].title).toBe("Remove paused session");
    expect(confirmMock.mock.calls[0][0].body).toBe("This clears the entry. The conversation stays in Sessions and can still be resumed from there.");
    expect(calls.some((c) => c.method === "POST" && c.url.endsWith("/kill"))).toBe(true);
  });
  it("a declined confirm kills nothing", async () => {
    confirmMock.mockResolvedValue(false);
    const onRemoved = vi.fn();
    mount(term(ended()), onRemoved);
    fireEvent.click(screen.getByTestId("pause-card-remove"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    expect(onRemoved).not.toHaveBeenCalled();
    expect(calls.some((c) => c.url.endsWith("/kill"))).toBe(false);
  });
});
