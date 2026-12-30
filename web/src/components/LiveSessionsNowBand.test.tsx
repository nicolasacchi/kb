// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render as rtlRender, screen } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import LiveSessionsNowBand from "./LiveSessionsNowBand";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { NOW_VIEW_KEY } from "../lib/nowViewPref";
import { blockedCount } from "../lib/liveSessionLanes";
import type { LiveStatusRow } from "../api/sessions";

const NOW_SECS = 1_800_000_000;
const NOW_MS = NOW_SECS * 1000;

function row(overrides: Partial<LiveStatusRow> & Pick<LiveStatusRow, "session_id">): LiveStatusRow {
  return {
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: NOW_SECS,
    since_secs: 0,
    resume: `claude -r ${overrides.session_id}`,
    blocked: false,
    ...overrides,
  };
}

// FUWEBOPEN — the row title is a router Link, so every render sits in a router.
function render(ui: ReactElement) {
  return rtlRender(<MemoryRouter>{ui}</MemoryRouter>);
}

// GLANCE3: By folder is the default view; the lane tests below exercise By state, which is today's band.
beforeEach(() => {
  localStorage.setItem(NOW_VIEW_KEY, "state");
});

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("LiveSessionsNowBand — empty state", () => {
  it("renders nothing (no wrapper element) when there are no rows", () => {
    const { container } = render(<LiveSessionsNowBand rows={[]} now={NOW_MS} />);
    expect(container.firstChild).toBeNull();
  });
});

describe("LiveSessionsNowBand — lane rendering", () => {
  it("only renders the lanes that have rows", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "a", state: "working" })]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-lane-progress")).toBeTruthy();
    expect(screen.queryByTestId("now-lane-waiting")).toBeNull();
    expect(screen.queryByTestId("now-lane-finished")).toBeNull();
  });

  it("renders all three lanes with correct counts when every lane is populated", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "a", state: "working" }),
          row({ session_id: "b", state: "waiting" }),
          row({ session_id: "c", state: "finished" }),
        ]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-lane-progress").textContent).toContain("In progress");
    expect(screen.getByTestId("now-lane-waiting").textContent).toContain("Waiting on you");
    expect(screen.getByTestId("now-lane-finished").textContent).toContain("Finished");
    expect(screen.getAllByTestId("now-row")).toHaveLength(3);
  });

  it("orders the waiting lane longest-wait-first", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "recent", state: "waiting", since_unix: NOW_SECS - 60 }),
          row({ session_id: "oldest", state: "waiting", since_unix: NOW_SECS - 40_000 }),
        ]}
        now={NOW_MS}
      />,
    );
    const rows = screen.getAllByTestId("now-row");
    expect(rows[0].getAttribute("data-live-state")).toBe("waiting");
    expect(rows[0].textContent).toContain("11h");
    expect(rows[1].textContent).toContain("1m");
  });

  it("orders the in-progress lane most-recently-active-first", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "old", state: "working", since_unix: NOW_SECS - 600 }),
          row({ session_id: "new", state: "working", since_unix: NOW_SECS - 5 }),
        ]}
        now={NOW_MS}
      />,
    );
    const rows = screen.getAllByTestId("now-row");
    expect(rows[0].textContent).toContain("now");
    expect(rows[1].textContent).toContain("10m");
  });

  it("caps the finished lane and captions the cap", () => {
    const rows = Array.from({ length: 8 }, (_, i) =>
      row({ session_id: `f${i}`, state: "finished", since_unix: NOW_SECS - i }),
    );
    render(<LiveSessionsNowBand rows={rows} now={NOW_MS} />);
    expect(screen.getAllByTestId("now-row")).toHaveLength(5);
    expect(screen.getByTestId("now-lane-finished").textContent).toContain(
      "showing 5 most recent of 8",
    );
  });
});

describe("LiveSessionsNowBand — honesty markers", () => {
  it("does not show a honesty marker on an ordinary observed/hook row", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "a", state: "working", source: "hook", confidence: "observed" })]}
        now={NOW_MS}
      />,
    );
    expect(screen.queryByTestId("now-row-honesty")).toBeNull();
  });

  it("shows the presumed marker for a presumed-confidence row", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "a", state: "working", confidence: "presumed" })]}
        now={NOW_MS}
      />,
    );
    const badge = screen.getByTestId("now-row-honesty");
    expect(badge.textContent).toBe("presumed");
    expect(badge.getAttribute("data-kb-live-honesty")).toBe("presumed");
  });

  it("shows the capture-sourced marker for a capture-sourced row", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({
            session_id: "a",
            state: "waiting",
            source: "capture",
            confidence: "inferred",
          }),
        ]}
        now={NOW_MS}
      />,
    );
    const badge = screen.getByTestId("now-row-honesty");
    expect(badge.textContent).toBe("as of last capture");
    expect(badge.getAttribute("data-kb-live-honesty")).toBe("capture");
  });

  it("a stalled row stays in the in-progress lane with a doubt marker", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "a", state: "stalled" })]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-lane-progress")).toBeTruthy();
    expect(screen.queryByTestId("now-lane-waiting")).toBeNull();
    expect(screen.getByTestId("now-row-stalled")).toBeTruthy();
  });

  it("presumed_ended renders in the finished lane, labelled as an inference", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({
            session_id: "a",
            state: "presumed_ended",
            source: "capture",
            confidence: "presumed",
          }),
        ]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-lane-finished")).toBeTruthy();
    expect(screen.getByTestId("now-row-presumed-ended").textContent).toBe("presumed ended");
  });
});

describe("LiveSessionsNowBand — resume action", () => {
  it("copies the row's own precomputed resume string, harness-correct per row", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    render(
      <LiveSessionsNowBand
        rows={[
          row({
            session_id: "codex-sid",
            harness: "codex",
            state: "waiting",
            resume: "codex resume codex-sid",
          }),
        ]}
        now={NOW_MS}
      />,
    );
    fireEvent.click(screen.getByTestId("now-row-resume-copy"));
    expect(writeText).toHaveBeenCalledWith("codex resume codex-sid");
  });
});

describe("LiveSessionsNowBand — waiting lane scope", () => {
  it("captions what the waiting count covers (all projects, not the list)", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "w1", state: "waiting", holder: "human" })]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-lane-waiting-caption").textContent).toBe(
      "Across all projects, not just this list",
    );
  });
});

describe("LiveSessionsNowBand - OL IDEA1 Needs you lane", () => {
  it("renders the blocked lane FIRST with the tool label and elapsed from blocked_since", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "p", state: "working" }),
          row({ session_id: "w", state: "waiting", holder: "human" }),
          row({
            session_id: "b",
            blocked: true,
            blocked_tool: "Bash",
            detail_reason: "Claude needs your permission to use Bash",
            blocked_since_unix: NOW_SECS - 600,
            since_unix: NOW_SECS,
          }),
        ]}
        now={NOW_MS}
      />,
    );
    const lanes = Array.from(
      screen.getByTestId("sessions-now-band").querySelectorAll("section"),
    ).map((s) => s.getAttribute("data-testid"));
    expect(lanes).toEqual(["now-lane-blocked", "now-lane-progress", "now-lane-waiting"]);
    const lane = screen.getByTestId("now-lane-blocked");
    expect(lane.id).toBe("kb-now-blocked");
    expect(lane.textContent).toContain("Needs you");
    expect(lane.textContent).toContain("Agents waiting on a permission prompt or a question");
    expect(screen.getByTestId("now-row-blocked-reason").textContent).toBe("permission: Bash");
    expect(screen.getByTestId("now-row-blocked-reason").getAttribute("title")).toBe(
      "Claude needs your permission to use Bash",
    );
    // elapsed counts from blocked_since (10m), not from the later heartbeat.
    expect(lane.querySelector(".kb-now__row-time")?.textContent).toBe("10m");
    // the row is not in the in-progress lane.
    expect(screen.getByTestId("now-lane-progress").querySelectorAll("li").length).toBe(1);
  });

  it("shows no stalled? marker on a blocked row and still offers resume", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "b", state: "stalled", blocked: true })]}
        now={NOW_MS}
      />,
    );
    expect(screen.queryByTestId("now-row-stalled")).toBeNull();
    expect(screen.getByTestId("now-row-resume-copy")).toBeTruthy();
    expect(screen.getByTestId("now-row-blocked-reason").textContent).toBe("needs you");
  });
});

describe("OL IDEA4 - the last tool a quiet row started", () => {
  const stalledBash = {
    session_id: "q",
    state: "stalled" as const,
    since_unix: NOW_SECS - 2400,
    last_tool: "Bash",
    last_tool_at: NOW_SECS - 38 * 60,
  };

  it("shows `last: Bash · 38m` beside the stalled? marker, with the honest tooltip", () => {
    render(<LiveSessionsNowBand rows={[row(stalledBash)]} now={NOW_MS} />);
    const chip = screen.getByTestId("now-row-last-tool");
    expect(chip.textContent).toBe("last: Bash · 38m");
    expect(chip.getAttribute("title")).toContain("may have died");
    expect(chip.textContent).not.toMatch(/running/i);
    expect(screen.getByTestId("sessions-now-band").textContent).not.toMatch(/running/i);
    // the `?` doubt marker is still there: the evidence does not replace it.
    expect(screen.getByTestId("now-row-stalled")).toBeTruthy();
  });

  it("shows nothing on a working row that carries no evidence", () => {
    render(<LiveSessionsNowBand rows={[row({ session_id: "w", state: "working" })]} now={NOW_MS} />);
    expect(screen.queryByTestId("now-row-last-tool")).toBeNull();
  });

  it("shows nothing when only one of the two fields is present", () => {
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "h", state: "stalled", last_tool: "Bash" })]}
        now={NOW_MS}
      />,
    );
    expect(screen.queryByTestId("now-row-last-tool")).toBeNull();
  });

  it("shows nothing on a waiting row even if the fields are present", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({
            session_id: "wt",
            state: "waiting",
            holder: "human",
            last_tool: "Bash",
            last_tool_at: NOW_SECS - 600,
          }),
        ]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-lane-waiting")).toBeTruthy();
    expect(screen.queryByTestId("now-row-last-tool")).toBeNull();
  });

  it("shows nothing on a blocked row (the Needs you lane is left as it is)", () => {
    render(
      <LiveSessionsNowBand rows={[row({ ...stalledBash, session_id: "bl", blocked: true })]} now={NOW_MS} />,
    );
    expect(screen.getByTestId("now-lane-blocked")).toBeTruthy();
    expect(screen.queryByTestId("now-row-last-tool")).toBeNull();
  });

  it("shows it on a presumed_ended row in the finished lane", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({
            session_id: "pe",
            state: "presumed_ended",
            holder: "agent",
            since_unix: NOW_SECS - 9 * 3600,
            last_tool: "Bash",
            last_tool_at: NOW_SECS - 9 * 3600,
          }),
        ]}
        now={NOW_MS}
      />,
    );
    const lane = screen.getByTestId("now-lane-finished");
    expect(lane.querySelector("[data-testid=now-row-last-tool]")?.textContent).toBe("last: Bash · 9h");
    expect(screen.getByTestId("now-row-presumed-ended")).toBeTruthy();
  });

  it("does not show it on an ordinary finished row", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({
            session_id: "f",
            state: "finished",
            holder: "none",
            last_tool: "Bash",
            last_tool_at: NOW_SECS - 600,
          }),
        ]}
        now={NOW_MS}
      />,
    );
    expect(screen.queryByTestId("now-row-last-tool")).toBeNull();
  });
});

describe("LiveSessionsNowBand — AH7 resuming lane", () => {
  const waitingRow = (id: string, background?: LiveStatusRow["background"]) =>
    row({ session_id: id, state: "waiting", holder: "human", background });

  it("renders now-lane-resuming with its count and the background caption", () => {
    render(
      <LiveSessionsNowBand
        rows={[waitingRow("a", { agent: 2, shell: 0, other: 0 }), waitingRow("b")]}
        now={NOW_MS}
      />,
    );
    const lane = screen.getByTestId("now-lane-resuming");
    expect(lane.textContent).toContain("Resuming on their own");
    expect(lane.querySelector(".kb-now__lane-count")?.textContent).toBe("1");
    expect(lane.querySelector('[data-testid="now-row-background"]')?.textContent).toBe(
      "2 agents running · resumes on its own",
    );
    // The plain waiting row stays in the waiting lane, uncaptioned.
    const waiting = screen.getByTestId("now-lane-waiting");
    expect(waiting.querySelector('[data-testid="now-row-background"]')).toBeNull();
  });

  it("a band whose only row is resuming still renders", () => {
    render(
      <LiveSessionsNowBand
        rows={[waitingRow("a", { agent: 1, shell: 0, other: 0 })]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("sessions-now-band")).toBeTruthy();
    expect(screen.queryByTestId("now-lane-waiting")).toBeNull();
  });

  it("a shell-only waiting row shows the caption inside the waiting lane", () => {
    render(
      <LiveSessionsNowBand
        rows={[waitingRow("a", { agent: 0, shell: 1, other: 0 })]}
        now={NOW_MS}
      />,
    );
    const lane = screen.getByTestId("now-lane-waiting");
    expect(lane.querySelector('[data-testid="now-row-background"]')?.textContent).toBe(
      "1 background shell",
    );
    expect(screen.queryByTestId("now-lane-resuming")).toBeNull();
  });

  it("is unchanged (no resuming section, no caption) when no row has background", () => {
    render(<LiveSessionsNowBand rows={[waitingRow("a")]} now={NOW_MS} />);
    expect(screen.queryByTestId("now-lane-resuming")).toBeNull();
    expect(screen.queryByTestId("now-row-background")).toBeNull();
  });
});

// FUWEBOPEN — a live session is reachable before its first capture lands.
describe("LiveSessionsNowBand — links to the session page", () => {
  function Landing() {
    const loc = useLocation();
    return (
      <div data-testid="landing">
        {loc.pathname}|{loc.hash}|{(loc.state as { from?: string } | null)?.from ?? ""}
      </div>
    );
  }

  function renderRouted(rows: LiveStatusRow[], terminalAdmitted?: boolean) {
    return rtlRender(
      <MemoryRouter initialEntries={["/sessions?x=1"]}>
        <Routes>
          <Route
            path="/sessions"
            element={
              <LiveSessionsNowBand rows={rows} now={NOW_MS} terminalAdmitted={terminalAdmitted} />
            }
          />
          <Route path="/sessions/:sid" element={<Landing />} />
        </Routes>
      </MemoryRouter>,
    );
  }

  it("every row title links to /sessions/<sid> carrying state.from", () => {
    renderRouted([row({ session_id: "s1", project: "demo" })]);
    const link = screen.getByTestId("now-row-open");
    expect(link.textContent).toBe("demo");
    expect(link.getAttribute("href")).toBe("/sessions/s1");
    fireEvent.click(link);
    expect(screen.getByTestId("landing").textContent).toBe("/sessions/s1||/sessions?x=1");
  });

  it("copy-resume stays the row's single action button", () => {
    renderRouted([row({ session_id: "a", term: "abc123" })], true);
    // GLANCE3: the view toggle sits above the band's lanes, outside `sessions-now-band`.
    expect(screen.getByTestId("sessions-now-band").querySelectorAll("button")).toHaveLength(1);
    expect(screen.getByTestId("now-row-resume-copy")).toBeTruthy();
  });

  it("shows Open terminal only when the row carries term AND the tier is admitted", () => {
    const withTerm = row({ session_id: "t1", term: "abc123" });
    const without = row({ session_id: "t2" });
    renderRouted([withTerm, without], true);
    const links = screen.getAllByTestId("now-row-open-terminal");
    expect(links).toHaveLength(1);
    expect(links[0].getAttribute("href")).toBe("/sessions/t1#sec-terminal");
    cleanup();
    renderRouted([withTerm, without], false);
    expect(screen.queryByTestId("now-row-open-terminal")).toBeNull();
    cleanup();
    renderRouted([withTerm, without]);
    expect(screen.queryByTestId("now-row-open-terminal")).toBeNull();
  });

  it("Open terminal navigates to the page's #sec-terminal and mounts no panel here", () => {
    renderRouted([row({ session_id: "t1", term: "abc123" })], true);
    expect(screen.queryByTestId("kb-terminal-slot")).toBeNull();
    fireEvent.click(screen.getByTestId("now-row-open-terminal"));
    expect(screen.getByTestId("landing").textContent).toBe("/sessions/t1|#sec-terminal|/sessions?x=1");
  });
});

// PH2-SES-A - the phone Now band: collapsible 44 px lane headers, icon actions; desktop markup is unchanged.
function phoneMedia() {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: true,
    media: q,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
  }));
}

describe("LiveSessionsNowBand - phone lanes", () => {
  afterEach(() => vi.unstubAllGlobals());
  const rows = () => [
    row({ session_id: "b", state: "working", blocked: true }),
    row({ session_id: "p", state: "working" }),
    row({ session_id: "w", state: "waiting" }),
    row({ session_id: "f", state: "finished" }),
  ];

  it("each lane header is a button; the blocked lane starts open, the others closed, bodies stay mounted", () => {
    phoneMedia();
    render(<LiveSessionsNowBand rows={rows()} now={NOW_MS} />);
    for (const k of ["blocked", "progress", "waiting", "finished"]) {
      const t = screen.getByTestId(`now-lane-${k}-toggle`);
      expect(t.tagName).toBe("BUTTON");
      expect(t.closest("h3")).not.toBeNull();
      expect(t.getAttribute("aria-expanded")).toBe(k === "blocked" ? "true" : "false");
    }
    const blocked = screen.getByTestId("now-lane-blocked").querySelector(".kb-now__lane-body") as HTMLElement;
    const progress = screen.getByTestId("now-lane-progress").querySelector(".kb-now__lane-body") as HTMLElement;
    expect(blocked.hidden).toBe(false);
    expect(progress.hidden).toBe(true);
    // Still mounted: the row is in the DOM while its lane is closed.
    expect(progress.querySelectorAll('[data-testid="now-row"]').length).toBe(1);
  });

  it("a header toggles its lane", () => {
    phoneMedia();
    render(<LiveSessionsNowBand rows={rows()} now={NOW_MS} />);
    const t = screen.getByTestId("now-lane-progress-toggle");
    fireEvent.click(t);
    expect(t.getAttribute("aria-expanded")).toBe("true");
    expect((screen.getByTestId("now-lane-progress").querySelector(".kb-now__lane-body") as HTMLElement).hidden).toBe(false);
    fireEvent.click(t);
    expect(t.getAttribute("aria-expanded")).toBe("false");
  });

  it("the header carries the mark and the count, the row actions are named icon buttons", () => {
    phoneMedia();
    render(
      <LiveSessionsNowBand
        rows={[row({ session_id: "t", term: "abc123", state: "working", blocked: true })]}
        now={NOW_MS}
        terminalAdmitted
      />,
    );
    const head = screen.getByTestId("now-lane-blocked-toggle");
    expect(head.querySelector('[role="img"]')).not.toBeNull();
    expect(head.textContent).toContain("1");
    const copy = screen.getByTestId("now-row-resume-copy");
    expect(copy.getAttribute("aria-label")).toBe("copy resume command");
    expect((copy.textContent ?? "").trim()).toBe("");
    const term = screen.getByTestId("now-row-open-terminal");
    expect(term.getAttribute("aria-label")).toBe("Open terminal");
    expect((term.textContent ?? "").trim()).toBe("");
    expect(term.getAttribute("href")).toBe("/sessions/t#sec-terminal");
  });
});

describe("LiveSessionsNowBand - desktop lanes keep a plain heading", () => {
  it("renders a plain heading (mark, name, count), no toggle, no body wrapper", () => {
    render(<LiveSessionsNowBand rows={[row({ session_id: "p", state: "working" })]} now={NOW_MS} />);
    const h = screen.getByTestId("now-lane-progress").querySelector("h3")!;
    // DK-SESS-A deliberately gave the desktop head a mark and a named label span; it is still a bare h3.
    expect(h.className).toBe("kb-now__lane-title");
    expect(h.querySelector('[role="img"][data-state="working"]')).not.toBeNull();
    expect(h.querySelector(".kb-now__lane-label")!.textContent).toBe("In progress");
    expect(h.querySelector(".kb-now__lane-count")!.textContent).toBe("1");
    expect(h.textContent).toBe("In progress1");
    expect(document.querySelector(".kb-now__lane-toggle")).toBeNull();
    expect(document.querySelector(".kb-now__lane-body")).toBeNull();
  });
});

// DK-SESS-A - the desktop lane head: a mark (a shape, never colour alone), the name, the count, and the caption
// behind an info button that describes itself by it. The caption words stay in the DOM.
describe("LiveSessionsNowBand - desktop lane heads", () => {
  it("each lane head carries a StateMark or an AttentionMark", () => {
    render(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "a", state: "working" }),
          row({ session_id: "b", state: "waiting", holder: "human" }),
          row({ session_id: "c", state: "finished" }),
        ]}
        now={NOW_MS}
      />,
    );
    const progress = screen.getByTestId("now-lane-progress").querySelector(".kb-now__lane-head")!;
    expect(progress.querySelector('.kb-statemark[data-state="working"]')).not.toBeNull();
    const waiting = screen.getByTestId("now-lane-waiting").querySelector(".kb-now__lane-head")!;
    expect(waiting.querySelector(".kb-statemark--idle")).not.toBeNull();
    const finished = screen.getByTestId("now-lane-finished").querySelector(".kb-now__lane-head")!;
    expect(finished.querySelector(".kb-attmark")).not.toBeNull();
  });

  it("keeps the caption in the DOM behind an info button that points at it", () => {
    render(<LiveSessionsNowBand rows={[row({ session_id: "b", state: "waiting", holder: "human" })]} now={NOW_MS} />);
    const caption = screen.getByTestId("now-lane-waiting-caption");
    expect(caption.textContent).toBe("Across all projects, not just this list");
    const info = screen.getByTestId("now-lane-waiting").querySelector(".kb-now__lane-head .kb-info__btn") as HTMLElement;
    expect(info).not.toBeNull();
    expect(info.getAttribute("aria-label")).toBe("About Waiting on you");
    expect(info.getAttribute("aria-describedby")).toBe(caption.id);
    expect(caption.id).not.toBe("");
    expect(caption.getAttribute("role")).toBe("tooltip");
  });

  it("captions the finished cap through the same info button", () => {
    const rows = Array.from({ length: 8 }, (_, i) =>
      row({ session_id: `f${i}`, state: "finished", since_unix: NOW_SECS - i }),
    );
    render(<LiveSessionsNowBand rows={rows} now={NOW_MS} />);
    expect(screen.getByTestId("now-lane-finished-caption").textContent).toContain("showing 5 most recent of 8");
    expect(screen.getByTestId("now-lane-finished").querySelector(".kb-info__btn")).not.toBeNull();
  });

  it("keeps the caption out of the heading's accessible name and dismisses it on Esc", () => {
    render(<LiveSessionsNowBand rows={[row({ session_id: "b", state: "waiting", holder: "human" })]} now={NOW_MS} />);
    const h3 = screen.getByTestId("now-lane-waiting").querySelector("h3")!;
    expect(h3.textContent).not.toContain("Across all projects");
    expect(h3.querySelector(".kb-info")).toBeNull();
    const info = screen.getByTestId("now-lane-waiting").querySelector(".kb-info") as HTMLElement;
    expect(info.getAttribute("data-dismissed")).toBeNull();
    fireEvent.keyDown(info.querySelector("button")!, { key: "Escape" });
    expect(info.getAttribute("data-dismissed")).toBe("true");
    fireEvent.mouseLeave(info);
    expect(info.getAttribute("data-dismissed")).toBeNull();
  });
});

// GLANCE3 - the By folder / By state toggle and the folder view.
function renderWithQuery(ui: ReactElement) {
  // Conversation reads (blocked rows without a beat request) never reach the network: seeded as "none".
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  qc.setQueryData(["sessions", "conversation", "b"], { kind: "none" });
  return rtlRender(
    <QueryClientProvider client={qc}>
      <MemoryRouter>{ui}</MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("LiveSessionsNowBand - By folder (GLANCE3)", () => {
  const fleet = () => [
    row({ session_id: "w", state: "working", project: "beta", cwd: "/work/beta" }),
    row({ session_id: "b", state: "working", blocked: true, blocked_since_unix: NOW_SECS - 60, project: "alpha", cwd: "/work/alpha", detail_reason: "needs ok" }),
    row({ session_id: "i", state: "waiting", holder: "human", project: "beta", cwd: "/work/beta" }),
  ];

  it("is the default view: groups by folder, blocked group first", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    const groups = screen.getAllByTestId("nowf-group");
    expect(groups.map((g) => g.getAttribute("data-folder"))).toEqual(["alpha", "beta"]);
    expect(screen.queryByTestId("now-lane-blocked")).toBeNull();
    expect(screen.getByTestId("sessions-now-band")).toBeTruthy();
  });

  it("toggling to By state restores today's lanes, and the choice is remembered", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    fireEvent.click(screen.getByRole("button", { name: "By state" }));
    expect(screen.getByTestId("now-lane-blocked")).toBeTruthy();
    expect(screen.getByTestId("now-lane-progress")).toBeTruthy();
    expect(screen.queryAllByTestId("nowf-group")).toHaveLength(0);
    expect(localStorage.getItem(NOW_VIEW_KEY)).toBe("state");
    cleanup();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    expect(screen.getByTestId("now-lane-blocked")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "By folder" }));
    expect(screen.getAllByTestId("nowf-group")).toHaveLength(2);
    expect(localStorage.getItem(NOW_VIEW_KEY)).toBeNull();
  });

  it("carries id=kb-now-blocked in both views (the Header chip's deep link)", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    const el = document.getElementById("kb-now-blocked");
    expect(el).not.toBeNull();
    expect(el?.getAttribute("data-testid")).toBe("nowf-row");
    expect(document.getElementById("kb-now-waiting")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "By state" }));
    expect(document.getElementById("kb-now-blocked")?.getAttribute("data-testid")).toBe("now-lane-blocked");
  });

  it("the summary counts equal the Header chip's blockedCount and the lanes", () => {
    localStorage.clear();
    const rows = fleet();
    renderWithQuery(<LiveSessionsNowBand rows={rows} now={NOW_MS} />);
    expect(blockedCount(rows)).toBe(1);
    expect(screen.getByTestId("now-summary-needyou").textContent).toBe("1 needs you");
    expect(screen.getByTestId("now-summary-working").textContent).toBe("1 working");
    expect(screen.getByTestId("now-summary-idle").textContent).toBe("1 idle");
  });

  it("the need-you count is a button that scrolls to the first blocked row", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    const scroll = vi.fn();
    (Element.prototype as unknown as { scrollIntoView: unknown }).scrollIntoView = scroll;
    fireEvent.click(screen.getByTestId("now-summary-needyou"));
    expect(scroll).toHaveBeenCalledTimes(1);
    expect(scroll.mock.instances[0]).toBe(document.getElementById("kb-now-blocked"));
  });

  it("with nothing blocked, need-you is a plain count, not a button", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={[row({ session_id: "w", project: "p", cwd: "/p" })]} now={NOW_MS} />);
    expect(screen.getByTestId("now-summary-needyou").tagName).toBe("SPAN");
  });

  it("no rows: both views render nothing (a quiet fleet adds no chrome to the page)", () => {
    localStorage.clear();
    const folder = renderWithQuery(<LiveSessionsNowBand rows={[]} now={NOW_MS} />);
    expect(folder.container.textContent).toBe("");
    expect(document.querySelector("[data-kb-viewbar]")).toBeNull();
    cleanup();
    localStorage.setItem(NOW_VIEW_KEY, "state");
    const { container } = renderWithQuery(<LiveSessionsNowBand rows={[]} now={NOW_MS} />);
    expect(container.textContent).toBe("");
  });

  it("a failed fetch keeps the last rows and shows a notice, in both views", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} fetchError />);
    expect(screen.getByTestId("now-fetch-error")).toBeTruthy();
    expect(screen.getAllByTestId("nowf-group")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "By state" }));
    expect(screen.getByTestId("now-fetch-error")).toBeTruthy();
    expect(screen.getByTestId("now-lane-blocked")).toBeTruthy();
  });

  it("says same-named folders are merged when the reader has no full cwd", () => {
    localStorage.clear();
    renderWithQuery(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "x", project: "kb", cwd: "kb" }),
          row({ session_id: "y", project: "kb", cwd: "kb" }),
        ]}
        now={NOW_MS}
      />,
    );
    expect(screen.getByTestId("now-folder-caption")).toBeTruthy();
  });

  it("finished rows past the per-folder cap sit behind a show-more disclosure", () => {
    localStorage.clear();
    const rows = Array.from({ length: 5 }, (_, i) =>
      row({ session_id: `f${i}`, state: "finished", project: "p", cwd: "/w/p", since_unix: NOW_SECS - i }),
    );
    renderWithQuery(<LiveSessionsNowBand rows={rows} now={NOW_MS} />);
    expect(screen.getAllByTestId("nowf-row")).toHaveLength(3);
    fireEvent.click(screen.getByTestId("nowf-show-more"));
    expect(screen.getAllByTestId("nowf-row")).toHaveLength(5);
  });
  it("adds no second view bar or meta line to the sessions page (they are pinned to one each)", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    expect(document.querySelector("[data-kb-viewbar]")).toBeNull();
    expect(document.querySelector(".kb-ses__metaline")).toBeNull();
  });
});

describe("LiveSessionsNowBand - By folder on a phone (GLANCE3)", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("folders are collapsible 44 px heads: the blocked folder starts open, the rest closed but mounted", () => {
    localStorage.clear();
    phoneMedia();
    renderWithQuery(
      <LiveSessionsNowBand
        rows={[
          row({ session_id: "b", state: "working", blocked: true, project: "alpha", cwd: "/w/alpha" }),
          row({ session_id: "w", state: "working", project: "beta", cwd: "/w/beta" }),
        ]}
        now={NOW_MS}
      />,
    );
    const toggles = screen.getAllByTestId("nowf-group-toggle");
    expect(toggles.map((t) => t.getAttribute("aria-expanded"))).toEqual(["true", "false"]);
    const bodies = toggles.map((t) => document.getElementById(t.getAttribute("aria-controls") as string));
    expect(bodies.map((b) => b?.hasAttribute("hidden"))).toEqual([false, true]);
    fireEvent.click(toggles[1]);
    expect(toggles[1].getAttribute("aria-expanded")).toBe("true");
    expect(bodies[1]?.hasAttribute("hidden")).toBe(false);
  });

  it("a deep link hash opens the collapsed folder that owns the anchor", () => {
    localStorage.clear();
    phoneMedia();
    window.location.hash = "#kb-now-waiting";
    renderWithQuery(
      <LiveSessionsNowBand
        rows={[row({ session_id: "w", state: "waiting", holder: "human", project: "beta", cwd: "/w/beta" })]}
        now={NOW_MS}
      />,
    );
    const toggle = screen.getByTestId("nowf-group-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const anchor = document.getElementById("kb-now-waiting");
    expect(anchor).not.toBeNull();
    expect(anchor?.closest("[hidden]")).toBeNull();
    window.location.hash = "";
  });
});

describe("LiveSessionsNowBand - By folder needs-you count (GLANCE5)", () => {
  afterEach(() => vi.unstubAllGlobals());
  const fleet = () => [
    row({ session_id: "b", state: "working", blocked: true, project: "alpha", cwd: "/w/alpha" }),
    row({ session_id: "w1", state: "working", project: "beta", cwd: "/w/beta" }),
    row({ session_id: "w2", state: "working", project: "gamma", cwd: "/w/gamma" }),
    row({ session_id: "w3", state: "working", project: "delta", cwd: "/w/delta" }),
  ];

  it("a phone opens only the group that needs you and shows its count next to the size", () => {
    localStorage.clear();
    phoneMedia();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    const toggles = screen.getAllByTestId("nowf-group-toggle");
    expect(toggles.map((t) => t.getAttribute("aria-expanded")).filter((v) => v === "true")).toHaveLength(1);
    const bodies = toggles.map((t) => document.getElementById(t.getAttribute("aria-controls") as string));
    expect(bodies.filter((b) => b?.hasAttribute("hidden"))).toHaveLength(3);
    const needs = screen.getAllByTestId("nowf-group-needyou");
    expect(needs).toHaveLength(1);
    expect(needs[0].textContent).toBe("1 needs you");
    expect(needs[0].closest("button")).toBe(toggles.find((t) => t.getAttribute("aria-expanded") === "true"));
    expect(needs[0].closest("button")?.textContent).toContain("1 needs you");
    const closed = toggles.find((t) => t.getAttribute("aria-expanded") === "false") as HTMLElement;
    const closedBody = document.getElementById(closed.getAttribute("aria-controls") as string);
    expect(closedBody?.hasAttribute("hidden")).toBe(true);
    fireEvent.click(closed);
    expect(closed.getAttribute("aria-expanded")).toBe("true");
    expect(closedBody?.hasAttribute("hidden")).toBe(false);
  });

  it("two blocked sessions need you, in the group head and in the summary; none need you too", () => {
    localStorage.clear();
    phoneMedia();
    const second = row({ session_id: "b2", state: "working", blocked: true, project: "alpha", cwd: "/w/alpha" });
    renderWithQuery(<LiveSessionsNowBand rows={[...fleet(), second]} now={NOW_MS} />);
    expect(screen.getByTestId("nowf-group-needyou").textContent).toBe("2 need you");
    expect(screen.getByTestId("now-summary-needyou").textContent).toBe("2 need you");
    cleanup();
    renderWithQuery(<LiveSessionsNowBand rows={fleet().slice(1)} now={NOW_MS} />);
    expect(screen.getByTestId("now-summary-needyou").textContent).toBe("0 need you");
  });

  it("the desktop band has neither the toggle nor the count", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={fleet()} now={NOW_MS} />);
    expect(screen.queryAllByTestId("nowf-group-needyou")).toHaveLength(0);
    expect(screen.queryAllByTestId("nowf-group-toggle")).toHaveLength(0);
  });
});

describe("LiveSessionsNowBand - density (GLANCE4)", () => {
  const rows = () => [
    row({ session_id: "w", state: "working", project: "beta", cwd: "/work/beta" }),
    row({ session_id: "b", state: "working", blocked: true, blocked_since_unix: NOW_SECS - 60, project: "alpha", cwd: "/work/alpha", detail_reason: "needs ok" }),
  ];

  it("keeps the counts summary inside the sticky top bar", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={rows()} now={NOW_MS} />);
    const top = screen.getByTestId("sessions-now-band").querySelector(".kb-nowf__top")!;
    expect(top.contains(screen.getByTestId("now-summary"))).toBe(true);
    expect(top.contains(screen.getByTestId("now-view-toggle"))).toBe(true);
  });

  it("wraps the groups in one wrapper so the top bar is not a grid item", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={rows()} now={NOW_MS} />);
    const wrap = screen.getByTestId("sessions-now-band").querySelector(".kb-nowf__groups")!;
    expect(wrap.querySelectorAll("[data-testid='nowf-group']")).toHaveLength(2);
    expect(wrap.querySelector(".kb-nowf__top")).toBeNull();
  });

  it("with no live session renders no band wrapper at all (no blank box)", () => {
    localStorage.clear();
    renderWithQuery(<LiveSessionsNowBand rows={[]} now={NOW_MS} />);
    expect(screen.queryByTestId("sessions-now-band")).toBeNull();
  });
});

describe("LiveSessionsNowBand: what each session holds", () => {
  const takes = new Map([["held", { subject: "loader/unit", slug: "orchard", atUnix: NOW_SECS - 60, more: 0 }]]);
  const rows = () => [
    row({ session_id: "held", harness: "omp", project: "orchard" }),
    row({ session_id: "other", project: "orchard" }),
  ];

  it.each(["state", "folder"])("draws the take on its own row only, by %s", (view) => {
    localStorage.setItem(NOW_VIEW_KEY, view);
    rtlRender(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter>
          <LiveSessionsNowBand rows={rows()} now={NOW_MS} takes={takes} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const lines = screen.getAllByTestId("now-row-take");
    expect(lines).toHaveLength(1);
    expect(lines[0].textContent).toBe("Took: loader/unit, 1m ago");
    expect(lines[0].closest("li")?.querySelector('a[href="/sessions/held"]')).not.toBeNull();
  });
});
