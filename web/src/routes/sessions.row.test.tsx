// @vitest-environment jsdom
//
// OL R4 — the worklog row: title + time, closure line, ONE facts line.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { SessionListRow } from "./sessions";
import { useSessions } from "../hooks/useSessions";
import type { SessionEvidenceOut, SessionRow } from "../api/sessions";

// The tree-key test below mounts useSessions, whose SSE subscription must
// be in-memory in tests (same facade mock as queryClient.test.ts).
vi.mock("../api/sse", () => ({
  sse: {
    subscribeEvent: () => () => {},
    onResync: () => () => {},
  },
}));

// PH2-SES-A - the phone row reads the terminal-tier identity (the Continue cell). Stubbed, controllable.
const identity = vi.hoisted(() => ({ value: { terminal_admitted: true } as { terminal_admitted: boolean } | null }));
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return { ...real, useIdentity: () => identity.value };
});

function mk(over: Partial<SessionRow>): SessionRow {
  return {
    id: "s",
    kb: "kb",
    artifact_id: "a",
    session_id: "abcdef0123456789",
    started_at: 1_700_000_000,
    ended_at: 1_700_003_600,
    duration_ms: 3_600_000,
    message_count: 12,
    memory_count: 2,
    commit_count: 0,
    error_count: 0,
    source_relative: "x.html",
    display_name: "",
    folder: "widget",
    harness: "claude",
    files_read_count: 0,
    files_edited_count: 0,
    ...over,
  } as SessionRow;
}

function renderRow(row: SessionRow) {
  return render(
    <MemoryRouter>
      <ul>
        <SessionListRow
          row={row}
          isSelected={false}
          onSelect={() => {}}
          onPrefetch={() => {}}
          onCancelPrefetch={() => {}}
          presenceSet={new Set()}
          now={1_800_000_000_000}
        />
      </ul>
    </MemoryRouter>,
  );
}

afterEach(cleanup);

describe("SessionListRow (worklog)", () => {
  it("renders title, outcome line and one facts line", () => {
    renderRow(mk({ display_name: "Build the widget", outcome: "shipped it" }));
    expect(screen.getByText("Build the widget").className).not.toContain("row-name--prompt");
    expect(screen.getByText(/shipped it/)).toBeTruthy();
    const facts = document.querySelectorAll(".kb-ses__row-stats");
    expect(facts.length).toBe(1);
    expect(facts[0].textContent).toBe("widget · claude · 1h · 2 memories");
  });

  it("truncates a first-prompt title at 80 chars, regular weight, and does not repeat it as line 2", () => {
    const prompt = "p".repeat(200);
    renderRow(mk({ first_user_prompt: prompt }));
    const name = document.querySelector(".kb-ses__row-name") as HTMLElement;
    expect(name.className).toContain("kb-ses__row-name--prompt");
    expect(name.textContent!.length).toBe(80);
    expect(document.querySelector(".kb-ses__row-preview")).toBeNull();
  });

  // OL IDEA3 — the evidence verdict, in words, after the facts.
  const evidence = (over: Partial<SessionEvidenceOut>): SessionEvidenceOut => ({
    verdict: "verified",
    phrase: "cargo test passed after the last edit",
    deciding: {
      label: "cargo test",
      cmd: "cargo test -p widget",
      runners: ["cargo-test"],
      outcome: "pass",
      text: "passed",
    },
    checks_total: 1,
    checks_after_edit: 1,
    edits_ignored: 0,
    uncommitted: false,
    ...over,
  });

  it("appends the verdict phrase to the facts line, its title the deciding command", () => {
    renderRow(mk({ display_name: "Build the widget", evidence: evidence({}) }));
    const facts = document.querySelectorAll(".kb-ses__row-stats");
    expect(facts.length).toBe(1);
    expect(facts[0].textContent).toBe(
      "widget · claude · 1h · 2 memories · cargo test passed after the last edit",
    );
    const span = screen.getByTestId("session-row-evidence");
    expect(span.getAttribute("data-verdict")).toBe("verified");
    expect(span.getAttribute("title")).toBe("$ cargo test -p widget");
    // A shape stands before the words; no verdict-coloured class on the row.
    expect(span.className).toBe("");
    expect(document.querySelector(".kb-ses__row-verdict svg")).not.toBeNull();
  });

  it("says first what tells it apart, and does not repeat that folder in the facts", () => {
    render(
      <MemoryRouter>
        <ul>
          <SessionListRow
            row={mk({ display_name: "You are a builder for a larger piece of work" })}
            isSelected={false}
            hint="widget"
            onSelect={() => {}}
            onPrefetch={() => {}}
            onCancelPrefetch={() => {}}
            presenceSet={new Set()}
            now={1_800_000_000_000}
          />
        </ul>
      </MemoryRouter>,
    );
    const line = document.querySelector(".kb-ses__row-line1") as HTMLElement;
    expect(line.firstElementChild).toBe(screen.getByTestId("session-row-hint"));
    expect(screen.getByTestId("session-row-hint").textContent).toBe("widget");
    expect(document.querySelector(".kb-ses__row-stats")!.textContent).toBe("claude · 1h · 2 memories");
  });

  it("prints the last answer as plain words, not as Markdown source", () => {
    renderRow(mk({ display_name: "Build the widget", outcome: "## Summary\n- **Shipped** `a_b.rs`" }));
    expect(document.querySelector(".kb-ses__row-preview")!.textContent).toBe("» Summary: Shipped a_b.rs");
  });

  it("spells every row verdict and nothing for the quiet ones", () => {
    for (const verdict of ["failing", "unconfirmed", "stale", "unchecked"] as const) {
      cleanup();
      renderRow(mk({ evidence: evidence({ verdict, phrase: `phrase for ${verdict}` }) }));
      expect(screen.getByTestId("session-row-evidence").textContent).toBe(`phrase for ${verdict}`);
    }
    for (const ev of [
      evidence({ verdict: "no_edits", phrase: undefined, deciding: undefined }),
      evidence({ verdict: "not_extracted", phrase: undefined, deciding: undefined }),
      undefined,
    ]) {
      cleanup();
      renderRow(mk({ evidence: ev }));
      expect(screen.queryByTestId("session-row-evidence")).toBeNull();
      expect(document.querySelector(".kb-ses__row-stats")!.textContent).toBe(
        "widget · claude · 1h · 2 memories",
      );
    }
  });

  it("shows the phrase alone when the facts line is empty", () => {
    renderRow(
      mk({
        folder: undefined,
        harness: "",
        duration_ms: 0,
        memory_count: 0,
        evidence: evidence({ verdict: "unchecked", phrase: "edited, no checks ran", deciding: undefined }),
      }),
    );
    const stats = document.querySelector(".kb-ses__row-stats")!;
    expect(stats.textContent).toBe("edited, no checks ran");
    expect(screen.getByTestId("session-row-evidence").getAttribute("title")).toBeNull();
  });
  // A4 — collapsed tree readout: child count > 0 links to the session
  // page's children section; 0 shows nothing.
  it("links +N subagents to the session page children for child_count > 0", () => {
    renderRow(mk({ child_count: 3 }));
    const chip = screen.getByTestId("session-subagents-chip");
    expect(chip.textContent).toBe("+3 subagents");
    expect(chip.getAttribute("href")).toBe(
      "/sessions/abcdef0123456789#sec-children",
    );
  });

  it("no chip for child_count 0", () => {
    renderRow(mk({ child_count: 0 }));
    expect(screen.queryByTestId("session-subagents-chip")).toBeNull();
  });
  it("clicking the +N chip jumps to the session page without selecting the row", () => {
    const onSelect = vi.fn();
    let nav: { pathname: string; search: string; hash: string } | null = null;
    const Probe = () => {
      const loc = useLocation();
      nav = { pathname: loc.pathname, search: loc.search, hash: loc.hash };
      return null;
    };
    render(
      <MemoryRouter initialEntries={["/sessions"]}>
        <Routes>
          <Route
            path="*"
            element={
              <ul>
                <SessionListRow
                  row={mk({ child_count: 3 })}
                  isSelected={false}
                  onSelect={onSelect}
                  onPrefetch={() => {}}
                  onCancelPrefetch={() => {}}
                  presenceSet={new Set()}
                  now={1_800_000_000_000}
                />
              </ul>
            }
          />
        </Routes>
        <Probe />
      </MemoryRouter>,
    );
    fireEvent.click(screen.getByTestId("session-subagents-chip"));
    // The row must not select (`?focus=`); the chip owns the click.
    expect(onSelect).not.toHaveBeenCalled();
    expect(nav).toEqual({
      pathname: "/sessions/abcdef0123456789",
      search: "",
      hash: "#sec-children",
    });
  });
});

// A4 (test 12) — flat and collapsed are distinct useSessions cache entries:
// the bare pre-A4 key is untouched for collapsed, while flat appends the
// seventh "flat" slot. The fetch URL is the wire proxy (`tree=flat` sent
// only when flat).
describe("useSessions tree key (A4)", () => {
  it("tree=flat gets a different query key than collapsed", async () => {
    const urls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: unknown) => {
        urls.push(String(url));
        return { ok: true, json: async () => ({ sessions: [] }) } as Response;
      }),
    );
    const qc = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={qc}>{children}</QueryClientProvider>
    );
    const collapsed = renderHook(
      () =>
        useSessions(undefined, undefined, true, undefined, undefined, undefined, undefined),
      { wrapper },
    );
    await waitFor(() => expect(collapsed.result.current.loading).toBe(false));
    const flat = renderHook(
      () => useSessions(undefined, undefined, true, undefined, undefined, undefined, "flat"),
      { wrapper },
    );
    await waitFor(() => expect(flat.result.current.loading).toBe(false));
    const keyStrings = qc
      .getQueryCache()
      .getAll()
      .map((q) => JSON.stringify(q.queryKey));
    expect(keyStrings).toContain('["sessions","list"]');
    expect(keyStrings).toContain('["sessions","list","","","","","","flat"]');
    expect(urls.some((u) => u.includes("tree=flat"))).toBe(true);
    expect(urls.filter((u) => !u.includes("tree=flat")).length).toBeGreaterThan(0);
    vi.unstubAllGlobals();
  });
});

// PH2-SES-A - the phone row: StateMark, sibling cells (nothing nested in the select button), 44 px icon cells.
function phone() {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: true,
    media: q,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
  }));
}

describe("SessionListRow (phone)", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    identity.value = { terminal_admitted: true };
  });

  it("draws the presence as a StateMark that keeps the chip testid, the status and a name", () => {
    phone();
    renderRow(mk({ cwd: "/srv/w" }));
    const chip = screen.getByTestId("session-presence-chip");
    expect(chip.getAttribute("data-presence-status")).toBe("idle");
    const mark = chip.querySelector('[role="img"]') as HTMLElement;
    expect(mark.getAttribute("aria-label")).toBe("ended");
    expect(mark.getAttribute("data-state")).toBe("ended");
    // No unicode dot.
    expect(chip.textContent).toBe("");
  });

  it("a live row is `working`, a recently captured one `idle`", () => {
    phone();
    const live = new Set(["abcdef0123456789"]);
    render(
      <MemoryRouter>
        <ul>
          <SessionListRow
            row={mk({})}
            isSelected={false}
            onSelect={() => {}}
            onPrefetch={() => {}}
            onCancelPrefetch={() => {}}
            presenceSet={live}
            now={1_800_000_000_000}
          />
        </ul>
      </MemoryRouter>,
    );
    // The word is written beside the shape, so the shape itself has no name.
    const chip = screen.getByTestId("session-presence-chip");
    expect(chip.querySelector('[data-state="working"]')).not.toBeNull();
    expect(chip.textContent).toBe("live");
    const follow = screen.getByTestId("session-live-badge-link");
    expect(follow.getAttribute("aria-label")).toBe("follow live session");
    expect(follow.closest("button")).toBeNull();
    cleanup();
    renderRow(mk({ ended_at: 1_800_000_000 - 60 }));
    expect(screen.getByTestId("session-presence-chip").getAttribute("data-presence-status")).toBe("active");
  });

  it("the subagents chip is a SIBLING cell of the select button, with a count and a name", () => {
    phone();
    renderRow(mk({ child_count: 3 }));
    const chip = screen.getByTestId("session-subagents-chip");
    expect(chip.closest("button")).toBeNull();
    expect(chip.getAttribute("aria-label")).toBe("3 subagents");
    expect(chip.getAttribute("href")).toBe("/sessions/abcdef0123456789#sec-children");
    expect(chip.parentElement).toBe(screen.getByTestId("session-row"));
    expect(chip.querySelector("svg")).not.toBeNull();
  });

  it("Continue in terminal is an icon cell with a name and no visible text; it does not select", () => {
    phone();
    const onSelect = vi.fn();
    render(
      <MemoryRouter>
        <ul>
          <SessionListRow
            row={mk({ cwd: "/srv/w" })}
            isSelected={false}
            onSelect={onSelect}
            onPrefetch={() => {}}
            onCancelPrefetch={() => {}}
            presenceSet={new Set()}
            now={1_800_000_000_000}
          />
        </ul>
      </MemoryRouter>,
    );
    const cell = screen.getByTestId("continue-in-terminal");
    expect(cell.getAttribute("aria-label")).toBe("Continue in terminal");
    expect((cell.textContent ?? "").trim()).toBe("");
    expect(cell.getAttribute("href")).toContain("resume=abcdef0123456789");
    expect(cell.closest("button")).toBeNull();
    fireEvent.click(cell);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("no Continue cell for an unadmitted caller", () => {
    phone();
    identity.value = { terminal_admitted: false };
    renderRow(mk({ cwd: "/srv/w" }));
    expect(screen.queryByTestId("continue-in-terminal")).toBeNull();
  });

  it("line 2 is one facts line, evidence included, and the row has no preview line", () => {
    phone();
    renderRow(mk({ display_name: "Build the widget", outcome: "shipped it" }));
    expect(document.querySelectorAll(".kb-ses__row-stats").length).toBe(1);
    expect(document.querySelector(".kb-ses__row-preview")).toBeNull();
  });
});

describe("SessionListRow (desktop keeps its controls)", () => {
  it("keeps the nested chip and the plain Continue link", () => {
    renderRow(mk({ child_count: 3, cwd: "/srv/w" }));
    const row = screen.getByTestId("session-row");
    expect(row.className).not.toContain("kb-ses__row--phone");
    expect(screen.getByTestId("session-subagents-chip").closest("button")).not.toBeNull();
    expect(screen.getByTestId("continue-in-terminal").textContent).toBe("Continue in terminal");
  });
});

// DK-SESS-A - the desktop row: the presence is a StateMark, Follow is a named icon link kept in the DOM, Continue
// stays, and the subagents chip does not select the row.
describe("SessionListRow (desktop)", () => {
  afterEach(() => {
    identity.value = { terminal_admitted: true };
  });

  it("draws the presence as a StateMark inside the chip, keeping the testid and the status", () => {
    renderRow(mk({ cwd: "/srv/w" }));
    const chip = screen.getByTestId("session-presence-chip");
    expect(chip.getAttribute("data-presence-status")).toBe("idle");
    const mark = chip.querySelector('[role="img"]') as HTMLElement;
    expect(mark.getAttribute("aria-label")).toBe("ended");
    // No unicode dot.
    expect(chip.textContent).toBe("");
  });

  it("a live row is `working`; Follow is a named icon link in the DOM that does not select the row", () => {
    const onSelect = vi.fn();
    const live = new Set(["abcdef0123456789"]);
    render(
      <MemoryRouter>
        <ul>
          <SessionListRow
            row={mk({})}
            isSelected={false}
            onSelect={onSelect}
            onPrefetch={() => {}}
            onCancelPrefetch={() => {}}
            presenceSet={live}
            now={1_800_000_000_000}
          />
        </ul>
      </MemoryRouter>,
    );
    const chip = screen.getByTestId("session-presence-chip");
    expect(chip.querySelector('[data-state="working"]')).not.toBeNull();
    expect(chip.textContent).toBe("live");
    const follow = screen.getByTestId("session-live-badge-link");
    expect(follow.getAttribute("aria-label")).toBe("follow live session");
    expect(follow.classList.contains("kb-ses__row-follow")).toBe(true);
    expect(follow.querySelector("svg")).not.toBeNull();
    fireEvent.click(follow);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("a recently captured row is `idle`", () => {
    renderRow(mk({ ended_at: 1_800_000_000 - 60 }));
    const chip = screen.getByTestId("session-presence-chip");
    expect(chip.querySelector('[data-state="idle"]')).not.toBeNull();
    expect(chip.textContent).toBe("active");
    expect(screen.queryByTestId("session-live-badge-link")).toBeNull();
  });

  it("keeps Continue in the DOM and a subagents click does not select", () => {
    const onSelect = vi.fn();
    render(
      <MemoryRouter>
        <ul>
          <SessionListRow
            row={mk({ child_count: 2, cwd: "/srv/w" })}
            isSelected={false}
            onSelect={onSelect}
            onPrefetch={() => {}}
            onCancelPrefetch={() => {}}
            presenceSet={new Set()}
            now={1_800_000_000_000}
          />
        </ul>
      </MemoryRouter>,
    );
    fireEvent.click(screen.getByTestId("session-subagents-chip"));
    expect(onSelect).not.toHaveBeenCalled();
    expect(screen.getByTestId("session-row").querySelector(".kb-ses__row-continue")).not.toBeNull();
  });
});
