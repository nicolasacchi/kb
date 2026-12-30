// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import NavList, { statusSummary } from "./NavList";
import type { AggregatedStatus } from "../../api/sse";
import type { LiveStatusRow } from "../../api/sessions";
import { makeSnooze } from "../../lib/snooze";
import { __resetSnoozes, addSnooze, removeSnooze } from "../../lib/snoozeStore";
import {
  NAV_ITEMS,
  resolveNavItems,
  type NavItem,
  type ResolvedNavItem,
} from "../../lib/navItems";

const navState = vi.hoisted(() => ({ extra: null as null | (() => ResolvedNavItem[]) }));
vi.mock("../../hooks/useNavState", () => ({
  useNavItems: () =>
    navState.extra
      ? navState.extra()
      : resolveNavItems(NAV_ITEMS, { terminalAdmitted: ph.admitted, blockedTerms: ph.blocked }),
}));

vi.mock("../../hooks/useDocumentKb", () => ({ useNavKb: () => null }));
vi.mock("../../hooks/useInbox", () => ({ useInbox: () => ({ totalOpen: 0 }) }));
vi.mock("../../hooks/useAnchors", () => ({ useAnchors: () => ({ count: 0 }) }));
vi.mock("../../hooks/useSlates", () => ({ useSlatesAttention: () => ph.questions }));

// PH2SHELLA - the phone sheet's new rows read these caches; each is mocked here.
const ph = vi.hoisted(() => ({
  rows: [] as Array<Record<string, unknown>>,
  user: "alice" as string | null,
  desk: 0,
  questions: 0,
  admitted: false,
  blocked: 0,
  phase: "idle",
  cycle: vi.fn(() => "light"),
}));
vi.mock("../../hooks/useArtifactHost", () => ({
  useIdentity: () => (ph.user ? { user: ph.user, terminal_admitted: ph.admitted } : null),
}));
vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows: ph.rows, loading: false }),
}));
vi.mock("../../hooks/useDesk", () => ({
  useDesk: () => ({ items: [], attention: ph.desk, loading: false, error: false }),
}));
vi.mock("../../hooks/useDaemonStatus", () => ({
  useDaemonStatus: () => ({
    phase: ph.phase,
    inFlight: 0,
    openErrors: 0,
    openComments: 0,
    authSuspect: false,
    daemons: [],
  }),
}));
vi.mock("../../api/prefs", () => ({
  loadPrefs: () => ({ theme: "dark" }),
  cycleTheme: () => ph.cycle(),
}));

afterEach(() => {
  cleanup();
  ph.rows = [];
  ph.questions = 0;
  ph.admitted = false;
  ph.blocked = 0;
  vi.clearAllMocks();
});

const labels = () =>
  Array.from(document.querySelectorAll(".kb-navlist__label")).map((e) => e.textContent);

describe("NavList (mobile sheet)", () => {
  it("lists the doors, Inbox, Anchors, Saved queries, Icon guide and the status row; lights the active door", () => {
    render(
      <MemoryRouter initialEntries={["/slates"]}>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(labels()).toEqual([
      "Worklog",
      "Library",
      "Search",
      "Memory",
      "Inbox",
      "Anchors",
      "Saved queries",
      "Icon guide",
      "idle",
    ]);
    expect(screen.getByRole("link", { name: "Worklog" }).getAttribute("aria-current")).toBe("page");
    expect(screen.getByRole("link", { name: "Library" }).getAttribute("aria-current")).toBeNull();
  });

  it("says the slates badge in words, and hides it at 0", () => {
    ph.questions = 2;
    const mountNav = () =>
      render(
        <MemoryRouter>
          <NavList onNavigate={() => {}} />
        </MemoryRouter>,
      );
    mountNav();
    expect(screen.getByRole("link", { name: "Worklog, 2 questions for you" })).toBeTruthy();
    expect(screen.getByTestId("navlist-badge-slates").getAttribute("aria-hidden")).toBe("true");
    cleanup();
    ph.questions = 1;
    mountNav();
    expect(screen.getByRole("link", { name: "Worklog, 1 question for you" })).toBeTruthy();
    cleanup();
    ph.questions = 0;
    mountNav();
    expect(screen.queryByTestId("navlist-badge-slates")).toBeNull();
    expect(screen.getByRole("link", { name: "Worklog" })).toBeTruthy();
  });

  it("has no Navigate label and Settings is a header icon, not a row", () => {
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.queryByText("Navigate")).toBeNull();
    expect(document.querySelector(".kb-navlist__sect")).toBeNull();
    const settings = screen.getByRole("link", { name: "Settings" });
    expect(settings.closest(".kb-navlist__head")).not.toBeNull();
    expect(labels()).not.toContain("Settings");
    expect(labels()).not.toContain("Toggle theme");
  });

  it("puts the Waiting row first, with its count, only when someone waits", () => {
    ph.rows = [
      { session_id: "a", state: "waiting", blocked: false },
      { session_id: "b", state: "cold", blocked: false },
    ];
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(labels()[0]).toBe("Waiting on you");
    const row = screen.getByTestId("navlist-waiting");
    expect(row.textContent).toContain("2");
    expect(row.getAttribute("href")).toBe("/sessions#running-elsewhere");
    expect(row.previousElementSibling?.getAttribute("data-testid")).toBe("navlist-identity");
    ph.rows = [
      { session_id: "c", state: "working", blocked: true },
      { session_id: "d", state: "waiting", blocked: false },
    ];
    cleanup();
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.getByTestId("navlist-waiting").getAttribute("href")).toBe("/sessions#running-elsewhere");
    expect(screen.getByTestId("navlist-waiting-sub").textContent).toContain("1 waiting");
    ph.rows = [];
    cleanup();
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.queryByTestId("navlist-waiting")).toBeNull();
  });

  it("shows the identity as a caption, and the Desk row only with a count", () => {
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.getByTestId("navlist-identity").textContent).toBe("Signed in as alice");
    expect(screen.queryByTestId("navlist-desk")).toBeNull();
    ph.desk = 3;
    cleanup();
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.getByTestId("navlist-desk").textContent).toContain("3");
    ph.desk = 0;
  });

  it("the theme icon cycles the theme and does NOT close the sheet", () => {
    const onNavigate = vi.fn();
    render(
      <MemoryRouter>
        <NavList onNavigate={onNavigate} />
      </MemoryRouter>,
    );
    const theme = screen.getByTestId("navlist-theme");
    expect(theme.getAttribute("title")).toContain("theme: dark");
    fireEvent.click(theme);
    expect(ph.cycle).toHaveBeenCalledTimes(1);
    expect(onNavigate).not.toHaveBeenCalled();
    expect(screen.getByTestId("navlist-theme").getAttribute("title")).toContain("theme: light");
  });

  it("Saved queries, Icon guide and the status row open their panel instead of navigating", () => {
    const onOpenPanel = vi.fn();
    const onNavigate = vi.fn();
    render(
      <MemoryRouter>
        <NavList onNavigate={onNavigate} onOpenPanel={onOpenPanel} warnings={["drift"]} />
      </MemoryRouter>,
    );
    fireEvent.click(screen.getByTestId("navlist-saved"));
    fireEvent.click(screen.getByTestId("navlist-guide"));
    const status = screen.getByTestId("navlist-status");
    expect(status.textContent).toContain("1 environment warning");
    fireEvent.click(status);
    expect(onOpenPanel.mock.calls.map((c) => c[0])).toEqual(["saved", "guide", "status"]);
    expect(onNavigate).not.toHaveBeenCalled();
  });

  it("statusSummary: warnings lead, then errors, in flight, comments, fleet, phase", () => {
    const base: AggregatedStatus = { phase: "idle", inFlight: 0, openErrors: 0, openComments: 0, authSuspect: false, daemons: [] };
    expect(statusSummary({ ...base }, [])).toBe("idle");
    expect(statusSummary({ ...base, phase: "degraded" }, [])).toBe("degraded");
    expect(statusSummary({ ...base, openComments: 2 }, [])).toBe("2 open comments");
    expect(statusSummary({ ...base, inFlight: 4, openComments: 2 }, [])).toBe("4 in flight");
    expect(statusSummary({ ...base, openErrors: 1, inFlight: 4 }, [])).toBe("1 open error");
    expect(statusSummary({ ...base, openErrors: 1 }, ["a", "b"])).toBe("2 environment warnings");
  });

  it("shows a door badge at n>0, hides it at 0, and omits a hidden item", () => {
    const G = (() => null) as unknown as NavItem["Glyph"];
    const mk = (id: string, extra: Partial<NavItem>): NavItem => ({
      id: id as NavItem["id"],
      label: id,
      Glyph: G,
      href: () => `/${id}`,
      isActive: () => false,
      ...extra,
    });
    const run = (n: number) => {
      navState.extra = () =>
        resolveNavItems(
          [mk("hubdoor", { badge: n }), mk("ghost", { visible: false, badge: 9 })],
          { terminalAdmitted: true, blockedTerms: 0 },
        );
      cleanup();
      render(
        <MemoryRouter>
          <NavList onNavigate={() => {}} />
        </MemoryRouter>,
      );
    };
    run(3);
    expect(screen.getByTestId("navlist-badge-hubdoor").textContent).toBe("3");
    expect(screen.queryByText("ghost")).toBeNull();
    run(0);
    expect(screen.queryByTestId("navlist-badge-hubdoor")).toBeNull();
    expect(screen.getByText("hubdoor")).toBeTruthy();
    navState.extra = null;
  });
});

// SNOOZE - the Waiting row follows the operator's snoozes.
describe("NavList Waiting row and snooze", () => {
  it("a snoozed waiting session leaves the row and the count; waking brings it back", () => {
    localStorage.clear();
    __resetSnoozes();
    const a = { session_id: "a", state: "waiting", blocked: false } as unknown as LiveStatusRow;
    ph.rows = [a, { session_id: "b", state: "cold", blocked: false }];
    render(
      <MemoryRouter>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.getByTestId("navlist-waiting").textContent).toContain("2");
    act(() => addSnooze(makeSnooze(a, "1h", Date.now())));
    expect(screen.getByTestId("navlist-waiting").textContent).toContain("1");
    expect(screen.getByTestId("navlist-waiting").textContent).not.toContain("2");
    act(() => removeSnooze("a"));
    expect(screen.getByTestId("navlist-waiting").textContent).toContain("2");
    __resetSnoozes();
  });
});

// ELSEWHERE - with terminals, what waits stands on the Terminals row: one row, two numbers, each said in words.
describe("NavList for a caller with terminals", () => {
  const show = () =>
    render(
      <MemoryRouter initialEntries={["/slates"]}>
        <NavList onNavigate={() => {}} />
      </MemoryRouter>,
    );

  it("has no Waiting row", () => {
    ph.admitted = true;
    ph.rows = [{ session_id: "c", state: "working", blocked: true }];
    show();
    expect(screen.queryByTestId("navlist-waiting")).toBeNull();
  });

  it("the boards' number is beside the blocked one on Terminals, never on Worklog", () => {
    ph.admitted = true;
    ph.blocked = 3;
    ph.questions = 2;
    show();
    const row = screen.getByRole("link", { name: "Terminals, 3 need attention, 2 questions for you" });
    expect(row.contains(screen.getByTestId("navlist-badge-terminals"))).toBe(true);
    expect(row.contains(screen.getByTestId("navlist-badge-slates"))).toBe(true);
    expect(screen.getByTestId("navlist-badge-terminals").textContent).toBe("3");
    expect(screen.getByRole("link", { name: "Worklog" })).toBeTruthy();
    // The boards are reached from there, so that row is the lit one on them.
    expect(row.getAttribute("aria-current")).toBe("page");
  });

  it("without terminals the number is on Worklog only", () => {
    ph.questions = 2;
    show();
    expect(screen.getAllByTestId("navlist-badge-slates")).toHaveLength(1);
    expect(screen.getByRole("link", { name: "Worklog, 2 questions for you" }).getAttribute("aria-current")).toBe("page");
  });
});
