// @vitest-environment jsdom
//
// TERMUI — one Terminals page row through the real component, on rows joined the
// way the page joins them: an unknown fact renders nothing.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider, replaceEqualDeep } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";

const m = vi.hoisted(() => ({ peek: vi.fn() }));
vi.mock("../ticketStash", () => ({ premintTicket: vi.fn() }));
vi.mock("../peek", () => ({
  usePeekTrigger: (id: string) => {
    m.peek(id);
    return { onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} };
  },
}));
vi.mock("./HubRowActions", () => ({ HubRowActions: () => null }));

import { mkWay, ORIGIN_WORDS } from "../../lib/sessionWays.testutil";
import { shareLiveRows } from "../../hooks/useLiveSessions";
import { __resetLooked, writeMark } from "../looked";
import { HubItem } from "./HubItem";
import { mkLive, mkTerm } from "./switchTestKit";
import { joinHub, type HubPrefs } from "./termHub";

/** What the daemon lists for a terminal whose holder does not answer: every runner fact null. */
function staleWire(id: string): TermRow {
  return JSON.parse(
    `{"id":"${id}","harness":null,"cwd":null,"started_unix":null,"resume_sid":null,"pane_pid":null,"cols":null,"rows":null,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":0,"anchor_pid":null,"stale":true}`,
  ) as TermRow;
}

function mount(term: TermRow, phone = false): HTMLElement {
  const [row] = joinHub([term], [], { labels: {}, pins: new Set() });
  render(
    <MemoryRouter>
      <ul>
        <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} />
      </ul>
    </MemoryRouter>,
  );
  return screen.getByTestId("hub-row");
}

/** The row link's accessible name, as computed from its content (it carries no aria-label). */
function spoken(row: HTMLElement): string {
  let name = "";
  within(row.parentElement as HTMLElement).getByRole("link", {
    name: (n) => {
      name = n;
      return true;
    },
  });
  return name;
}

afterEach(cleanup);

describe("a session nobody saves", () => {
  const save = { state: "missing", since: 999_000_000, copy: false } as const;
  const show = (o: Parameters<typeof mkTerm>[1]): void => {
    const [row] = joinHub([mkTerm("a", o)], [mkLive("s-a", { status: { save } })], { labels: {}, pins: new Set() });
    render(
      <MemoryRouter>
        <ul>
          <HubItem row={row} now={1_000_000_000_000} phone onBusy={() => {}} />
        </ul>
      </MemoryRouter>,
    );
  };
  it("is said on its row while it runs", () => {
    show({});
    expect(screen.getByTestId("hub-unsaved").textContent).toMatch(/^Not saved since /);
    cleanup();
    show({ pane_dead: true });
    expect(screen.queryByTestId("hub-unsaved")).toBeNull();
  });
});


describe("the ways of a conversation", () => {
  const show = (o: Parameters<typeof mkTerm>[1], phone: boolean): HTMLElement => {
    const [row] = joinHub([mkTerm("a", o)], [], { labels: {}, pins: new Set() });
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter>
          <ul>
            <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} />
          </ul>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    return screen.getByTestId("hub-item");
  };
  it.each([false, true])("the first row says how many there are, the other where it came from (phone=%s)", (phone) => {
    const first = show({ way_count: 2 }, phone);
    expect(within(first).getByTestId("ways-count").textContent).toBe("2 ways");
    expect(within(first).queryByTestId("ways-line")).toBeNull();
    cleanup();
    const second = show({ way_count: 2, origin: mkWay() }, phone);
    expect(within(second).queryByTestId("ways-count")).toBeNull();
    const line = within(second).getByTestId("ways-line");
    expect(line.textContent).toBe(ORIGIN_WORDS);
    // A link in a link would open the wrong one.
    expect(line.closest('[data-testid="hub-row"]')).toBeNull();
  });
  it("one with nothing written yet still shows its earlier way", () => {
    const row = show({ session_id: null, origin: mkWay({ kind: "back" }) }, false);
    expect(within(row).getByTestId("ways-line").textContent).toContain("Went back to before message 12");
    expect(within(row).getByTestId("ways-open").getAttribute("href")).toBe("/sessions/s-first");
  });
  it("a terminal without another way has no line", () => {
    const row = show({}, false);
    expect(within(row).queryByTestId("ways-count")).toBeNull();
    expect(within(row).queryByTestId("ways-line")).toBeNull();
  });
});

describe("HubItem", () => {
  it("a terminal with no known harness has no harness chip and no empty piece in its name", () => {
    const row = mount(staleWire("nv1"));
    expect(within(row).queryByTestId("hub-harness")).toBeNull();
    expect(row.querySelector(".kb-hub__harness")).toBeNull();
    // Named by its content: the id, the state, the headline, and nothing between them for the unknown harness.
    expect(row.hasAttribute("aria-label")).toBe(false);
    expect(spoken(row)).toMatch(/^nv1\s*ended\s*Nothing else is known about this terminal$/);
    expect(within(row).getByTestId("hub-headline").textContent).toBe("Nothing else is known about this terminal");
    // No start time is known either: the facts line has nothing to say about it.
    expect(row.querySelector('[data-fact="started"]')).toBeNull();
  });

  it("says the folder of a working copy, and nothing where the project says it", () => {
    const folder = (row: HTMLElement): string | undefined => row.querySelector('[data-fact="folder"]')?.textContent ?? undefined;
    expect(folder(mount(mkTerm("a", { cwd: "/t/tell", project: "kb" })))).toBe("tell");
    cleanup();
    expect(folder(mount(mkTerm("a", { cwd: "/w/My_App", project: "my-app" })))).toBeUndefined();
    cleanup();
    expect(folder(mount(mkTerm("a", { cwd: "/t/tell" })))).toBeUndefined();
  });

  it("says a copy by its name, once, on a phone too, and nothing on a row in the main folder", () => {
    const at = (cwd: string, place: TermRow["place"], phone: boolean): (string | null)[] => {
      cleanup();
      const row = mount(mkTerm("a", { cwd, project: "shop", project_slug: "my-app", place }), phone);
      return [...row.querySelectorAll('[data-fact="copy"], [data-fact="folder"]')].map((e) => e.textContent);
    };
    const copy = { main: "/w/My_App", root: "/t/login-page", copy: "login-page", branch: "fix/login" };
    const main = { main: "/w/My_App", root: "/w/My_App", branch: "main" };
    for (const phone of [false, true]) {
      expect(at("/t/login-page/web", copy, phone)).toEqual(["copy: login-page"]);
      expect(at("/w/My_App", main, phone)).toEqual([]);
    }
  });

  it("names its project under a named group's heading, and its group elsewhere, on a phone too", () => {
    const where = (o: Parameters<typeof mkTerm>[1], inGroup: boolean, phone: boolean): string | undefined => {
      cleanup();
      const [row] = joinHub([mkTerm("a", { cwd: "/w/alpha", ...o })], [], { labels: {}, pins: new Set() });
      render(
        <QueryClientProvider client={new QueryClient()}>
          <MemoryRouter>
            <ul>
              <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} inGroup={inGroup} />
            </ul>
          </MemoryRouter>
        </QueryClientProvider>,
      );
      return screen.queryByTestId("hub-where")?.textContent ?? undefined;
    };
    const g = { group: "g1", group_name: "Corpora", group_by: "you" as const };
    for (const phone of [false, true]) {
      expect(where(g, true, phone)).toBe("alpha");
      expect(where({ ...g, group_alone: true }, false, phone)).toBe("Corpora");
      expect(where({}, false, phone)).toBeUndefined();
    }
  });

  it("the phone card leaves the chip out the same way", () => {
    const row = mount(staleWire("nv1"), true);
    expect(within(row).queryByTestId("hub-harness")).toBeNull();
    expect(spoken(row)).toMatch(/^nv1\s*ended\s*Nothing else is known about this terminal$/);
  });

  it("a terminal whose harness is known keeps its chip and its place in the name", () => {
    const row = mount(mkTerm("a", { harness: "codex", cwd: "/w/alpha", stale: true }));
    expect(within(row).getByTestId("hub-harness").textContent).toBe("codex");
    expect(spoken(row)).toMatch(/^alpha, codex, \d\d:\d\d\s*codex\s*ended\s*Not answering/);
  });

  it("says how many messages wait for it", () => {
    expect(within(mount(mkTerm("a", { when_done: 2 }))).getByTestId("hub-when-done").textContent).toBe("2 messages to send");
    cleanup();
    expect(within(mount(mkTerm("a"))).queryByTestId("hub-when-done")).toBeNull();
  });

  describe("what its agent told", () => {
    const TOLD_S = 999_999_700;
    const show = (phone: boolean, text: string, o: Parameters<typeof mkTerm>[1] = {}): void => {
      window.localStorage.clear();
      __resetLooked();
      const live = mkLive("s-a", { state: "working", told: { text, at_unix: TOLD_S } });
      const [row] = joinHub([mkTerm("a", { state: "working", ...o })], [live], { labels: {}, pins: new Set() });
      render(
        <MemoryRouter>
          <ul>
            <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} />
          </ul>
        </MemoryRouter>,
      );
    };
    const told = (): string | null => screen.queryByTestId("told")?.textContent ?? null;

    it.each([false, true])("stands on its row until somebody looks at the terminal (phone: %s)", (phone) => {
      show(phone, "It is live");
      expect(told()).toBe("Told you 5m ago: It is live");
      expect(spoken(screen.getByTestId("hub-row"))).toContain("Told you 5m ago: It is live");
      act(() => writeMark("s-a", { at: (TOLD_S - 1) * 1000, turn: null }));
      expect(told()).toBe("Told you 5m ago: It is live");
      act(() => writeMark("s-a", { at: TOLD_S * 1000, turn: null }));
      expect(told()).toBeNull();
    });

    it("is a text whatever it says: no link, no markup, one line", () => {
      show(false, "see https://example.com/x\n<img src=x onerror=alert(1)> [y](z)");
      const line = screen.getByTestId("told");
      expect(line.textContent).toBe("Told you 5m ago: see https://example.com/x <img src=x onerror=alert(1)> [y](z)");
      expect(line.querySelector("a, img")).toBeNull();
    });

    it("goes with the terminal", () => {
      show(false, "It is live", { pane_dead: true });
      expect(told()).toBeNull();
    });
  });

  describe("a turn that ended since the operator looked", () => {
    const NOW_S = 1_000_000_000;
    const idle = (phone: boolean): HTMLElement => {
      const live = mkLive("s-a", { state: "waiting", since_unix: NOW_S - 720 });
      const [row] = joinHub([mkTerm("a", { state: "waiting" })], [live], { labels: {}, pins: new Set() });
      render(
        <MemoryRouter>
          <ul>
            <HubItem row={row} now={NOW_S * 1000} phone={phone} onBusy={() => {}} />
          </ul>
        </MemoryRouter>,
      );
      return screen.getByTestId("hub-row");
    };
    const news = (): string | null => screen.queryByTestId("hub-since")?.textContent ?? null;

    it.each([false, true])("says when, in its name too, and nothing it does not know (phone: %s)", (phone) => {
      window.localStorage.clear();
      __resetLooked();
      const row = idle(phone);
      expect(news()).toBeNull();
      act(() => writeMark("s-a", { at: (NOW_S - 800) * 1000, turn: null }));
      expect(news()).toBe("finished 12m ago, not looked at since");
      expect(spoken(row)).toContain("finished 12m ago, not looked at since");
      act(() => writeMark("s-a", { at: (NOW_S - 700) * 1000, turn: null }));
      expect(news()).toBeNull();
    });
  });

  describe("a terminal that asks", () => {
    const asking = (over: Partial<LiveStatusRow> = {}) =>
      joinHub(
        [mkTerm("a")],
        [mkLive("s-a", { term: "a", blocked: true, blocked_since_unix: 100, request: { kind: "permission", tool: "Bash", summary: "cargo test" }, ...over })],
        { labels: { a: "Build" }, pins: new Set() },
      )[0];
    function Where() {
      return <output data-testid="where">{useLocation().pathname}</output>;
    }
    const page = (row: ReturnType<typeof asking>, phone: boolean) => (
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <ul>
            <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} />
          </ul>
          <Where />
        </MemoryRouter>
      </QueryClientProvider>
    );
    afterEach(() => vi.unstubAllGlobals());

    it.each([false, true])("is answered under its row, which still opens it and an answer does not (phone: %s)", async (phone) => {
      const posts: string[] = [];
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string, init?: RequestInit) => {
          if (init?.method === "POST") posts.push(url);
          if (url.startsWith("/api/dispatch")) return new Response(null, { status: 404 });
          const prompt = { lines: [" \u276f 1. Yes", "   2. No"], token: "ab12" };
          return new Response(JSON.stringify({ text: prompt.lines.join("\n"), truncated: false, prompt }), { status: 200 });
        }),
      );
      render(page(asking(), phone));
      const one = await screen.findByRole("button", { name: "Allow once, Build" });
      const link = screen.getByTestId("hub-row");
      expect(link.contains(one)).toBe(false);
      expect(screen.getByTestId("hub-item").contains(one)).toBe(true);
      expect(screen.getByTestId("hub-item").className).toContain("kb-hub__item--asks");
      await waitFor(() => expect(one.getAttribute("aria-disabled")).toBe("false"));
      // Pressed again and again: it counts once the answers have stood still, and only once.
      await waitFor(
        () => {
          fireEvent.click(one);
          expect(posts).toEqual(["/api/terms/a/keys"]);
        },
        { timeout: 5_000 },
      );
      expect(screen.getByTestId("where").textContent).toBe("/terminals");
      fireEvent.click(link);
      expect(screen.getByTestId("where").textContent).toBe("/terminals/a");
    });

    it("one that asks nothing has the same row as before: the link and its actions", () => {
      render(page(asking({ blocked: false }), false));
      const item = screen.getByTestId("hub-item");
      expect(item.className).toBe("kb-hub__item");
      expect([...item.children]).toEqual([screen.getByTestId("hub-row")]);
    });
  });

  describe("three rows over a changing list", () => {
    const onBusy = (): void => {};
    const NO_PREFS: HubPrefs = { labels: {}, pins: new Set() };
    const terms = ["a", "b", "c"].map((id) => mkTerm(id, { state: "working" }));
    const answer = (tools: Record<string, string>): LiveStatusRow[] =>
      ["a", "b", "c"].map((id) =>
        mkLive(`s-${id}`, { state: "working", title: `Task ${id}`, last_tool: tools[id], status: { context_pct: 40 } }),
      );
    const tree = (t: TermRow[], live: LiveStatusRow[], prefs: HubPrefs = NO_PREFS) => (
      <MemoryRouter>
        <ul>
          {joinHub(t, live, prefs).map((row) => (
            <HubItem key={row.term.id} row={row} now={1_000_000_000_000} phone={false} onBusy={onBusy} />
          ))}
        </ul>
      </MemoryRouter>
    );
    /** The rows rendered since the last call: a row render asks for its peek trigger once. */
    const rendered = (): string[] => {
      const ids = m.peek.mock.calls.map(([id]) => id as string);
      m.peek.mockClear();
      return ids;
    };
    const headline = (id: string): string | null =>
      within(document.querySelector<HTMLElement>(`[data-testid="hub-item"][data-term="${id}"]`)!).getByTestId("hub-headline")
        .textContent;

    it("a poll that changes one terminal renders its row only; a poll that changes none renders no row", () => {
      m.peek.mockClear();
      const first = answer({ a: "Bash", b: "Bash", c: "Bash" });
      const { rerender } = render(tree(terms, first));
      expect(rendered()).toEqual(["a", "b", "c"]);

      // Each answer is new JSON, shared with the previous one the way the two queries share it.
      const sameTerms = replaceEqualDeep(terms, structuredClone(terms));
      const second = shareLiveRows(first, answer({ a: "Bash", b: "Read", c: "Bash" }).map((r) => ({ ...r, since_secs: 20 })));
      rerender(tree(sameTerms, second));
      expect(rendered()).toEqual(["b"]);
      expect(headline("b")).toBe("Last tool started: Read");

      rerender(tree(sameTerms, shareLiveRows(second, structuredClone(second))));
      expect(rendered()).toEqual([]);
    });

    it("a rename or a pin, which no poll carries, renders the row it belongs to", () => {
      m.peek.mockClear();
      const live = answer({ a: "Bash", b: "Bash", c: "Bash" });
      const { rerender } = render(tree(terms, live));
      rendered();
      rerender(tree(terms, live, { labels: { c: "Renamed" }, pins: new Set() }));
      expect(rendered()).toEqual(["c"]);
      expect(screen.getByRole("link", { name: /^Renamed/ })).toBeTruthy();
      rerender(tree(terms, live, { labels: { c: "Renamed" }, pins: new Set(["a"]) }));
      expect(rendered()).toEqual(["a"]);
      expect(document.querySelector('[data-term="a"] .kb-hub__pinmark')).not.toBeNull();
    });
  });
});
