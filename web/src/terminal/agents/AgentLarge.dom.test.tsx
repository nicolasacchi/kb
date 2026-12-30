// @vitest-environment jsdom
// AGENTLARGE, AGENTVIEW - one agent in the main area of the terminal page: from the Agents tab and from the address,
// at a glance first and with all its turns on a press, its neighbours, what is under it, the keyboard, and the phone's
// page. The daemon is a fetch stub that serves the route's own golden
// answers; the page around it is a small stand-in with the real address hook.

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useRef, type ReactElement } from "react";
import { MemoryRouter, useLocation, useNavigate, type NavigateFunction } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The artifact host suffix is fixed so no identity read happens.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof ArtifactHost>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

const env = vi.hoisted(() => ({ phone: false }));
vi.mock("../../hooks/useIsMobile", async (orig) => ({ ...(await orig<typeof IsMobile>()), usePhonePanel: () => env.phone }));

import type * as ArtifactHost from "../../hooks/useArtifactHost";
import type * as IsMobile from "../../hooks/useIsMobile";
import { dropFocusIntent, useFocusIntent } from "../focusIntent";
import { AgentsRail } from "../rail/agents/AgentsRail";
import { TermRailContext } from "../rail/context";
import { aboutAtWork } from "./about.testkit";
import { AGENT_GONE, AGENTS_UNREADABLE, AgentLarge } from "./AgentLarge";
import { AgentLargeContext, agentOf, keepAgent, useAgentLarge, useLargeAgent, withAgent, withoutAgent } from "./agentLarge";
import { AgentLargePage } from "./AgentLargePage";
// Loaded here, so a first press does not wait for the module.
import "./AgentTurns";
import { FIXTURE_SID as SID, isTail, stubAgents as stub, wire } from "./agentsFixture.testutil";
import { resetAgentsTab } from "./agentsTab";

const stubAgents: typeof stub = (over) => stub({ about: aboutAtWork(), ...over });
const TERM = "t1";
const RUN = "wf_00000001-aaa";
const at = (agent: string, run = RUN, term = TERM): string => `/terminals/${TERM}?agent=${term}/${run}/${agent}`;
const SECURITY = "a0000000000000001";
const UI = "a0000000000000002";

let go: NavigateFunction;

function Page({ phone, presumed, ended }: { phone: boolean; presumed: boolean; ended: boolean }): ReactElement {
  const l = useLocation();
  go = useNavigate();
  const large = useAgentLarge(ended ? ["t2"] : [TERM, "t2"]);
  const input = useRef<HTMLTextAreaElement>(null);
  useFocusIntent(TERM, true, () => input.current?.focus());
  return (
    <AgentLargeContext.Provider value={large}>
      <TermRailContext.Provider value={{ termId: TERM, harness: "claude", sid: SID, presumed }}>
        <i data-testid="where">{l.pathname + l.search}</i>
        <div data-kb-pane={TERM}>
          <textarea ref={input} data-testid="terminal" className="xterm-helper-textarea" />
          {phone ? <AgentLargePage termId={TERM} /> : <AgentLarge termId={TERM} />}
        </div>
        <Other />
        <AgentsRail />
      </TermRailContext.Provider>
    </AgentLargeContext.Provider>
  );
}
const Other = (): ReactElement => <i data-testid="other">{useLargeAgent("t2")?.agent ?? "none"}</i>;

function mount(path = `/terminals/${TERM}`, o: { phone?: boolean; presumed?: boolean; ended?: boolean } = {}) {
  env.phone = o.phone ?? false;
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals", path]} initialIndex={1}>
        <Page phone={o.phone ?? false} presumed={o.presumed ?? false} ended={o.ended ?? false} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const where = (): string => screen.getByTestId("where").textContent ?? "";
const large = (): HTMLElement => screen.getByTestId("agent-large");
const nameOf = (): string => screen.getByTestId("agent-large-name").textContent ?? "";
const rowOf = (label: string): HTMLElement => {
  const hit = screen.getAllByTestId("agent-row").find((r) => r.querySelector(".kb-agents__label")?.textContent === label);
  if (!hit) throw new Error(`no row ${label}`);
  return hit;
};
const buttonOf = (label: string): HTMLElement => within(rowOf(label)).getByTestId("agent-open");
const openList = (): Promise<HTMLElement> => screen.findByTestId("agents-list");
/** Opens the agent in the tab, and gives its link to the large view. */
const linkOf = async (label: string): Promise<HTMLElement> => {
  await openList();
  fireEvent.click(buttonOf(label));
  return screen.findByTestId("agent-larger");
};
const openLarger = async (label: string): Promise<void> => {
  fireEvent.click(await linkOf(label));
  await waitFor(() => expect(nameOf()).toBe(label));
};
const allTurns = (el: HTMLElement): void => void fireEvent.click(within(el).getByTestId("agent-side-turns"));

afterEach(() => {
  cleanup();
  resetAgentsTab();
  dropFocusIntent();
  vi.unstubAllGlobals();
});

describe("the address", () => {
  it("names the terminal, the run and the agent; anything else opens nothing", () => {
    const direct = { termId: "t1", run: undefined, agent: "Map & more" };
    expect(withAgent("?beside=t2", direct)).toBe("?beside=t2&agent=t1//Map%20%26%20more");
    expect(agentOf(withAgent("?beside=t2", direct))).toEqual(direct);
    expect(agentOf(withAgent("", { termId: "t1", run: RUN, agent: UI }))).toEqual({ termId: "t1", run: RUN, agent: UI });
    // Another part of the page writes the address anew: the slashes are escaped then.
    expect(agentOf(`?${new URLSearchParams({ agent: `t1/${RUN}/${UI}` })}`)).toEqual({ termId: "t1", run: RUN, agent: UI });
    for (const bad of ["", "?agent=", "?agent=t1", "?agent=t1/x", "?agent=t1//", "?agent=T1//a", "?agent=t1/r/a/b"]) expect(agentOf(bad), bad).toBeNull();
    expect(withoutAgent("?beside=t2&agent=t1//a")).toBe("?beside=t2");
  });

  it("goes on in another layout of the page while its terminal is there", () => {
    expect(keepAgent("/terminals/t2?beside=t1", "?beside=t2&agent=t1//a", ["t2", "t1"])).toBe("/terminals/t2?beside=t1&agent=t1//a");
    expect(keepAgent("/terminals/t1", "?beside=t2&agent=t1//a", ["t1"])).toBe("/terminals/t1?agent=t1//a");
    expect(keepAgent("/terminals/t2", "?beside=t2&agent=t1//a", ["t2"])).toBe("/terminals/t2");
  });
});

describe("open large", () => {
  it("shows the agent at a glance over the terminal, which is out of reach; its turns only when they are asked for", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    mount();
    await openLarger("judge-security");
    expect(where()).toBe(at(SECURITY));
    const glance = await within(large()).findByTestId("agent-glance");
    expect(within(glance).getByTestId("agent-state").textContent).toBe("Running for 10 min");
    // The head has the name, and the tab has its list again: one agent is on the page once.
    expect(within(glance).queryByTestId("agent-name")).toBeNull();
    expect(screen.getAllByTestId("agent-glance")).toHaveLength(1);
    expect(d.asked.filter(isTail)).toEqual([]);
    allTurns(large());
    await waitFor(() => expect(within(large()).getByTestId("agent-turns").textContent).toContain("Find who calls bound_tail."));
    expect(screen.getAllByTestId("agent-turns")).toHaveLength(1);
    expect(screen.queryByTestId("agent-glance")).toBeNull();
    expect(screen.getByTestId("terminal").hasAttribute("inert")).toBe(true);
    expect(large().querySelector("textarea, input")).toBeNull();
    expect(new Set(d.asked.filter(isTail).map((u) => u.replace(/&cursor=.*/, "")))).toEqual(new Set([`/api/terms/${TERM}/agents/${SECURITY}/tail?run=${RUN}`]));
    // It is for the pane it was opened from.
    expect(screen.getByTestId("other").textContent).toBe("none");
  });

  it("the side that was chosen stays while the reader goes from one agent to the next", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(SECURITY));
    await within(await screen.findByTestId("agent-large")).findByTestId("agent-glance");
    allTurns(large());
    fireEvent.click(screen.getByTestId("agent-large-next"));
    await waitFor(() => expect(nameOf()).toBe("judge-ui"));
    expect(screen.getByTestId("agent-side-turns").getAttribute("aria-pressed")).toBe("true");
    expect(within(large()).queryByTestId("agent-glance")).toBeNull();
    fireEvent.click(screen.getByTestId("agent-side-glance"));
    expect(within(large()).queryByTestId("agent-glance")).not.toBeNull();
  });

  it("the next agent starts at its top, however far the last one was scrolled", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(SECURITY));
    const box = await within(await screen.findByTestId("agent-large")).findByTestId("agent-glance-scroll");
    fireEvent.click(screen.getByTestId("agent-large-next"));
    await waitFor(() => expect(nameOf()).toBe("judge-ui"));
    // Another box: nothing of the scroll place of the one before.
    expect(within(large()).getByTestId("agent-glance-scroll")).not.toBe(box);
  });

  it("has the keyboard while it is open; Escape closes it and the row has it again", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    (await linkOf("judge-ui")).focus();
    fireEvent.click(screen.getByTestId("agent-larger"));
    await waitFor(() => expect(nameOf()).toBe("judge-ui"));
    expect(document.activeElement).toBe(large());
    fireEvent.keyDown(large(), { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("agent-large")).toBeNull());
    expect(where()).toBe(`/terminals/${TERM}`);
    expect(document.activeElement).toBe(buttonOf("judge-ui"));
    expect(screen.getByTestId("terminal").hasAttribute("inert")).toBe(false);
    // The tab has its list.
    expect(screen.queryByTestId("agent-glance")).toBeNull();
  });

  it("an Escape that something inside it used does not close it", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(UI));
    await waitFor(() => expect(nameOf()).toBe("judge-ui"));
    const inner = screen.getByTestId("agent-large-name");
    inner.addEventListener("keydown", (e) => e.preventDefault());
    fireEvent.keyDown(inner, { key: "Escape" });
    expect(screen.queryByTestId("agent-large")).not.toBeNull();
    expect(where()).toBe(at(UI));
  });

  it("a press on another row switches it, the list says which one, and one Back closes it", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    await openLarger("judge-security");
    expect(buttonOf("judge-security").getAttribute("aria-current")).toBe("true");
    fireEvent.click(buttonOf("explorer"));
    await waitFor(() => expect(nameOf()).toBe("explorer"));
    // The session started this one itself: it has no run, and no neighbours here.
    expect(where()).toBe(at("a0000000000000009", ""));
    expect(screen.queryByTestId("agent-large-next")).toBeNull();
    expect(buttonOf("judge-security").getAttribute("aria-current")).toBe("false");
    expect(buttonOf("explorer").getAttribute("aria-current")).toBe("true");
    act(() => void go(-1));
    await waitFor(() => expect(screen.queryByTestId("agent-large")).toBeNull());
    expect(where()).toBe(`/terminals/${TERM}`);
    act(() => void go(1));
    await waitFor(() => expect(nameOf()).toBe("explorer"));
  });

  it("goes to the previous and the next agent of the same run, in the list's order", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at("a0000000000000006"));
    await waitFor(() => expect(screen.getByTestId("agent-large-place").textContent).toBe("1 of 7"));
    const prev = screen.getByTestId("agent-large-prev");
    const next = screen.getByTestId("agent-large-next");
    expect(prev.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(prev);
    expect(nameOf()).toBe("facts-omp");
    const seen: string[] = [];
    for (let i = 2; i <= 7; i += 1) {
      fireEvent.click(next);
      await waitFor(() => expect(screen.getByTestId("agent-large-place").textContent).toBe(`${i} of 7`));
      seen.push(nameOf());
    }
    expect(seen).toEqual(["facts-claude", "facts-runner", "judge-security", "judge-ui", "judge-wire", "judge-docs"]);
    expect(next.getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByTestId("agent-large-next")).toBe(next);
  });

  it("the link is a real one: with a modifier key the browser has it", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    const link = await linkOf("judge-ui");
    expect(link.getAttribute("href")).toBe(at(UI));
    let left: boolean | null = null;
    // After the page's own handlers; jsdom cannot open a tab.
    const last = (e: Event): void => {
      left = !e.defaultPrevented;
      e.preventDefault();
    };
    document.addEventListener("click", last);
    fireEvent.click(link, { ctrlKey: true });
    document.removeEventListener("click", last);
    expect(left).toBe(true);
    expect(where()).toBe(`/terminals/${TERM}`);
  });
});

describe("the reading keys", () => {
  it("scroll the glance from the head of the view", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(SECURITY));
    const box = await within(await screen.findByTestId("agent-large")).findByTestId("agent-glance-scroll");
    // jsdom has no layout.
    Object.defineProperty(box, "clientHeight", { configurable: true, value: 100 });
    Object.defineProperty(box, "scrollTop", { configurable: true, writable: true, value: 0 });
    fireEvent.keyDown(large(), { key: "PageDown" });
    expect(box.scrollTop).toBe(90);
    fireEvent.keyDown(large(), { key: "ArrowUp" });
    expect(box.scrollTop).toBe(50);
  });

  it("scroll the turns from wherever the keyboard is in the view; in the list the browser does it", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(SECURITY));
    await within(await screen.findByTestId("agent-large")).findByTestId("agent-glance");
    allTurns(large());
    const list = await within(large()).findByTestId("agent-turns-scroll");
    expect(document.activeElement).toBe(large());
    // jsdom has no layout.
    Object.defineProperty(list, "clientHeight", { configurable: true, value: 100 });
    Object.defineProperty(list, "scrollTop", { configurable: true, writable: true, value: 1000 });
    const press = (el: HTMLElement, key: string, shiftKey = false): boolean => !fireEvent.keyDown(el, { key, shiftKey });
    expect(press(large(), "PageUp")).toBe(true);
    expect(list.scrollTop).toBe(910);
    expect(press(screen.getByTestId("agent-large-close"), "ArrowDown")).toBe(true);
    expect(list.scrollTop).toBe(950);
    expect(press(large(), " ", true)).toBe(true);
    expect(list.scrollTop).toBe(860);
    // Space on a button presses it, and a key in the list itself is the browser's.
    expect(press(screen.getByTestId("agent-large-close"), " ")).toBe(false);
    expect(press(list, "PageUp")).toBe(false);
    expect(list.scrollTop).toBe(860);
    // The terminal's own scroll chords, as in the Conversation view.
    expect(press(list, "Home", true)).toBe(true);
    expect(list.scrollTop).toBe(0);
  });
});

describe("what the small view has", () => {
  const other = {
    [`/api/sessions/${SID}/card`]: { kb: "demo", children: { items: [{ session_id: "s-child", display_name: SECURITY, tool_calls: 3, error_count: 0 }] } },
    [`/api/sessions/${SID}/files`]: { files: [{ path: "/w/notes/callers.html", in_corpus: true, kb: "demo", source_relative: "notes/callers.html" }] },
  };
  const tail = (): Record<string, unknown> => {
    const t = wire("tail");
    (t.turns as { items: { text?: string }[] }[])[1].items[0].text = "See notes/callers.html first.";
    return t;
  };

  it.each([
    [false, "agent-large"],
    [true, "agent-page"],
  ])("the links of its text and its captured transcript, also after a reload (phone: %s)", async (phone, view) => {
    stubAgents({ list: wire("workflow-open"), tail: tail(), other });
    mount(at(SECURITY), { phone });
    const el = await screen.findByTestId(view);
    await within(el).findByTestId("agent-glance");
    allTurns(el);
    await waitFor(() => expect(within(el).getByTestId("agent-transcript").getAttribute("href")).toBe("/sessions/s-child"));
    await waitFor(() => expect(el.querySelector('a[href="/a/demo/notes/callers.html"]')).not.toBeNull());
  });
});

describe("a terminal that has ended", () => {
  it("has no view and no link to one: a row opens in the tab, whatever the address says", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(UI), { ended: true });
    expect(screen.queryByTestId("agent-large")).toBeNull();
    await openList();
    fireEvent.click(buttonOf("judge-security"));
    await screen.findByTestId("agent-glance");
    expect(screen.queryByTestId("agent-larger")).toBeNull();
    expect(where()).toBe(at(UI));
  });
});

describe("opened by its address", () => {
  it("closing takes the agent out of the address and gives the keyboard to the terminal", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(UI));
    await waitFor(() => expect(nameOf()).toBe("judge-ui"));
    fireEvent.click(screen.getByTestId("agent-large-close"));
    await waitFor(() => expect(screen.queryByTestId("agent-large")).toBeNull());
    expect(where()).toBe(`/terminals/${TERM}`);
    expect(document.activeElement).toBe(screen.getByTestId("terminal"));
  });

  it("the id of an earlier try is the same agent", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at("a0000000000000004"));
    await waitFor(() => expect(nameOf()).toBe("judge-docs"));
  });

  it("an agent of an older run is read with that run", async () => {
    const older = wire("workflow-open");
    const runs = older.runs as Record<string, unknown>[];
    runs[1] = { ...runs[1], agents_omitted: false, agents: [{ id: "b1", label: "old-one", state: "finished", tries: 1, earlier_ids: [], readable: true }] };
    stubAgents({ list: wire("workflow-open"), run: older });
    mount(at("b1", "wf_00000002-bbb"));
    await waitFor(() => expect(nameOf()).toBe("old-one"));
    expect(screen.queryByTestId("agent-large-says")).toBeNull();
  });

  it("an agent that is not in the list says so in one line and offers to close", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    mount(at("a00000000000000ff"));
    await waitFor(() => expect(screen.getByTestId("agent-large-says").textContent).toContain(AGENT_GONE));
    expect(d.asked.filter(isTail)).toEqual([]);
    fireEvent.click(screen.getByTestId("agent-large-says-close"));
    await waitFor(() => expect(screen.queryByTestId("agent-large")).toBeNull());
  });

  it("a daemon without the list, and a guessed session, say so too", async () => {
    stubAgents({ list: null });
    mount(at(UI));
    await waitFor(() => expect(screen.getByTestId("agent-large-says").textContent).toContain(AGENTS_UNREADABLE));
    cleanup();
    const d = stubAgents({ list: wire("workflow-open") });
    mount(at(UI), { presumed: true });
    expect(screen.getByTestId("agent-large-says").textContent).toContain(AGENTS_UNREADABLE);
    expect(d.asked.filter((u) => u.includes("/agents"))).toEqual([]);
  });

  it("an agent of the other terminal, or of none on the page, is not shown here", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(UI, RUN, "t2"));
    expect(screen.queryByTestId("agent-large")).toBeNull();
    expect(screen.getByTestId("other").textContent).toBe(UI);
    cleanup();
    mount(at(UI, RUN, "t9"));
    expect(screen.queryByTestId("agent-large")).toBeNull();
  });
});

describe("the phone", () => {
  it("opens the agent of the tab as a page with the same address; Back finds the tab as it was", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    mount(undefined, { phone: true });
    await openList();
    fireEvent.click(buttonOf("judge-security"));
    fireEvent.click(await screen.findByTestId("agent-larger"));
    const page = await screen.findByTestId("agent-page");
    expect(where()).toBe(at(SECURITY));
    expect(within(page).getByTestId("agent-page-name").textContent).toBe("judge-security");
    expect(within(page).getByTestId("agent-page-place").textContent).toBe("4 of 7");
    await within(page).findByTestId("agent-glance");
    expect(d.asked.filter(isTail)).toEqual([]);
    allTurns(page);
    await waitFor(() => expect(within(page).getByTestId("agent-turns").textContent).toContain("Find who calls bound_tail."));
    act(() => void go(-1));
    await waitFor(() => expect(screen.queryByTestId("agent-page")).toBeNull());
    expect(screen.getByTestId("agent-name").textContent).toBe("judge-security");
  });

  it("the tab under it goes along to the next agent", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(undefined, { phone: true });
    await openList();
    fireEvent.click(buttonOf("judge-security"));
    fireEvent.click(await screen.findByTestId("agent-larger"));
    await screen.findByTestId("agent-page");
    fireEvent.click(screen.getByTestId("agent-page-next"));
    await waitFor(() => expect(screen.getByTestId("agent-page-name").textContent).toBe("judge-ui"));
    fireEvent.click(screen.getByTestId("agent-back"));
    await waitFor(() => expect(screen.queryByTestId("agent-page")).toBeNull());
    expect(screen.getByTestId("agent-name").textContent).toBe("judge-ui");
  });

  it("shows it again after a reload", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount(at(SECURITY), { phone: true });
    const page = await screen.findByTestId("agent-page");
    await within(page).findByTestId("agent-glance");
    fireEvent.click(screen.getByTestId("agent-back"));
    await waitFor(() => expect(screen.queryByTestId("agent-page")).toBeNull());
    expect(where()).toBe(`/terminals/${TERM}`);
  });
});
