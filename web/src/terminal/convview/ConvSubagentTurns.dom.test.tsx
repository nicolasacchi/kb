// @vitest-environment jsdom
// SUBAGTURNS - a subagent's own turns, read in place under its card: closed and silent by default,
// one request per opened card (by agent on this session for a sidecar, on the child session for a
// session of its own), drawn with the main list's rows, one plain line per state, and strictly a
// reading surface (no Run, no find marks, no read of the main conversation's turns). A sidecar is
// read whole; a row update neither closes an open card nor leaves it on stale turns. The daemon is
// a fetch stub; every name, id and line is invented.

import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactElement } from "react";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The artifact host suffix is fixed so no identity read happens.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof ArtifactHost>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

import type * as ArtifactHost from "../../hooks/useArtifactHost";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { conversationKey } from "../../hooks/useConversation";
import { convTurnsKey, OPEN_TURNS } from "../../hooks/useConvTurns";
import { SIDECAR_TURNS, subagentTurnsKey } from "../../hooks/useSubagentTurns";
import { ConvPhoneContext } from "./ConvIcon";
import { __resetConvMarkdownCache } from "./ConvMarkdown";
import { ConvRunContext, type ConvRunValue } from "./ConvRun";
import { ConvSubagents } from "./ConvSubagents";
import {
  SUBAGENT_SCROLL_TEST_ID,
  SUBAGENT_TURNS_CUT,
  SUBAGENT_TURNS_EMPTY,
  SUBAGENT_TURNS_FAILED,
  SUBAGENT_TURNS_LOADING,
  SUBAGENT_TURNS_NOT_FOUND,
  SUBAGENT_TURNS_TRUNCATED,
  SUBAGENT_TURNS_UNAVAILABLE,
} from "./ConvSubagentTurns";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvFullContext } from "./ConvToolLine";
import { ConvViewList } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { cardDigest, type SidecarReader, type SubagentCard } from "./convSubagents";
import { mkTurn } from "./convTurnsFixture.testutil";
import type { ConvTurnsValue } from "./mergeTurns";
import {
  makeDaemon,
  probes,
  stubDaemon,
  transcriptKey,
  turnReads,
  type FakeDaemon,
  type FakeTranscript,
} from "./subagentTurnsFixture.testutil";
import { ConvProvisionalContext } from "./tailContext";

const PARENT = "parent-1";
const CHILD = "child-1";
const READER: SidecarReader = { kb: "demo", artifactId: "abc123def456" };

const sidecarCard = (index: number, agent: string): SubagentCard => ({
  key: `a:${index}:${agent}`,
  name: agent,
  toolCalls: 1,
  errors: 0,
  tokens: 300,
  files: 0,
  open: { kind: "sidecar" },
});
const BUILDER = sidecarCard(0, "builder");
const AUDITOR = sidecarCard(1, "auditor");
const SCOUT: SubagentCard = {
  key: `s:${CHILD}`,
  name: "scout",
  toolCalls: 4,
  errors: 0,
  tokens: null,
  files: null,
  open: { kind: "session", sessionId: CHILD },
};

const FENCE = "```";
const SHELL_ANSWER = `Run this:\n\n${FENCE}bash\nnpm test\n${FENCE}`;
const prose = (text: string): Item => ({ item: "Prose", text });
const tool = (result: Record<string, unknown>): Item =>
  ({
    item: "ToolCall",
    name: "Read",
    kind: "other",
    headline: "a.ts",
    input_view: { kind: "Small", pretty: "" },
    result,
    unpaired: false,
    path_for_link: null,
  }) as unknown as Item;

/** A sidecar's stored turns: every one is marked as a sidechain, as the daemon serves them. */
const side = (ordinal: number, role: "human" | "assistant", items: Item[], agent = "builder"): Turn =>
  mkTurn(ordinal, { role, items, sidechain: true, agent_id: agent });
const talk = (agent = "builder"): Turn[] => [
  side(0, "human", [prose("find the widget")], agent),
  side(1, "assistant", [prose("The widget is fine.")], agent),
];
/** A session's own turns: not sidechain turns. */
const own = (turns: Turn[]): Turn[] => turns.map((t) => ({ ...t, sidechain: false, agent_id: null }));

const q = (root: ParentNode, id: string): HTMLElement | null => root.querySelector<HTMLElement>(`[data-testid="${id}"]`);
const all = (root: ParentNode, id: string): HTMLElement[] => Array.from(root.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`));
const cardOf = (root: ParentNode, name: string): HTMLElement => {
  const hit = all(root, "convview-subagent").find((c) => q(c, "convview-subagent-name")?.textContent === name);
  if (!hit) throw new Error(`no card named ${name}`);
  return hit;
};
const toggleOf = (root: ParentNode, name: string): HTMLButtonElement => q(cardOf(root, name), "convview-subagent-turns-toggle") as HTMLButtonElement;
const areaOf = (root: ParentNode, name: string): HTMLElement | null => q(cardOf(root, name), "convview-subagent-turns");
const turnsIn = (root: ParentNode, name: string): HTMLElement[] => {
  const area = areaOf(root, name);
  return area ? all(area, "convview-turn") : [];
};
const tick = (): Promise<void> => new Promise<void>((resolve) => setTimeout(resolve, 20));

interface Around {
  run?: ConvRunValue | null;
  hl?: ConvHighlight;
  provisional?: string | null;
  full?: (ordinal: number) => Promise<void>;
  phone?: boolean;
  /** The main conversation's list, mounted beside the strip under the same contexts. */
  main?: Turn[];
}

function mainList(turns: Turn[]): ReactElement {
  const g = groupTurns(turns);
  return (
    <div data-testid="main">
      <ConvViewList
        blocks={g.blocks}
        hiddenSubagent={0}
        visibleCount={turns.length}
        total={turns.length}
        canLoadOlder={false}
        loadingOlder={false}
        onLoadOlder={() => undefined}
        states={DEFAULT_KIND_STATES}
        linkCtx={EMPTY_CTX}
        presumed={false}
        place={null}
        onPlace={() => undefined}
        onAtEnd={() => undefined}
      />
    </div>
  );
}

/** The strip as the Conversation view mounts it, opened, under whatever the view provides around it. */
function mount(cards: SubagentCard[], o: Around = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const tree = (now: SubagentCard[]): ReactElement => (
    <QueryClientProvider client={qc}>
      <ConvPhoneContext.Provider value={o.phone ?? false}>
        <ConvRunContext.Provider value={o.run ?? null}>
          <ConvHighlightContext.Provider value={o.hl ?? NO_HIGHLIGHT}>
            <ConvFullContext.Provider value={o.full ?? null}>
              <ConvProvisionalContext.Provider value={o.provisional ?? null}>
                <div className="kb-convview">
                  <ConvSubagents cards={now} reader={READER} sessionId={PARENT} />
                  {o.main ? mainList(o.main) : null}
                </div>
              </ConvProvisionalContext.Provider>
            </ConvFullContext.Provider>
          </ConvHighlightContext.Provider>
        </ConvRunContext.Provider>
      </ConvPhoneContext.Provider>
    </QueryClientProvider>
  );
  const r = render(tree(cards));
  fireEvent.click(q(r.container, "convview-subagents-head") as HTMLElement);
  /** The rows were read again: the strip gets new cards. */
  const update = (next: SubagentCard[]): void => r.rerender(tree(next));
  return { ...r, qc, update };
}

function daemon(transcripts: Record<string, FakeTranscript>, gens: Record<string, string> = {}): FakeDaemon {
  const d = makeDaemon(transcripts, gens);
  stubDaemon(d);
  return d;
}

beforeEach(() => {
  __resetConvMarkdownCache();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the Show turns toggle", () => {
  it("is closed by default: a real button on every card, nothing drawn and nothing asked", async () => {
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() }, [transcriptKey(CHILD)]: { turns: own(talk()) } });
    const { container } = mount([SCOUT, BUILDER]);
    for (const name of ["scout", "builder"]) {
      const t = toggleOf(container, name);
      expect(t.tagName).toBe("BUTTON");
      expect(t.getAttribute("type")).toBe("button");
      expect(t.getAttribute("aria-expanded")).toBe("false");
      expect(t.hasAttribute("aria-controls")).toBe(false);
      expect(t.textContent).toBe("Show turns");
      expect(t.getAttribute("aria-label")).toBe(`Show turns of ${name}`);
      expect(areaOf(container, name)).toBeNull();
      expect(cardOf(container, name).hasAttribute("data-turns")).toBe(false);
      // The link that opens the transcript in another tab stays.
      expect(q(cardOf(container, name), "convview-subagent-open")?.getAttribute("target")).toBe("_blank");
    }
    expect(q(container, "convview-subagents-list")?.hasAttribute("data-reading")).toBe(false);
    await tick();
    expect(d.calls).toEqual([]);
  });

  it("opening a sidecar card asks once, for that agent on this session", async () => {
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() }, [transcriptKey(CHILD)]: { turns: own(talk()) } });
    const { container } = mount([SCOUT, BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    expect(d.calls).toHaveLength(1);
    const [u] = turnReads(d);
    expect(u.pathname).toBe(`/api/sessions/${PARENT}/view`);
    expect(u.searchParams.get("agent")).toBe("builder");
    expect(u.searchParams.get("fields")).toBe("turns,lean");
    expect(u.searchParams.get("turns")).toBe(SIDECAR_TURNS);

    const t = toggleOf(container, "builder");
    const area = areaOf(container, "builder") as HTMLElement;
    expect(t.getAttribute("aria-expanded")).toBe("true");
    expect(t.getAttribute("aria-controls")).toBe(area.id);
    expect(area.id).not.toBe("");
    expect(t.textContent).toBe("Hide turns");
    expect(t.getAttribute("aria-label")).toBe("Hide turns of builder");
    expect(area.getAttribute("aria-label")).toBe("Turns of builder");
    expect(cardOf(container, "builder").getAttribute("data-turns")).toBe("open");
    expect(q(container, "convview-subagents-list")?.hasAttribute("data-reading")).toBe(true);
    expect(q(cardOf(container, "builder"), "convview-subagent-open")).not.toBeNull();
    // The other card was not touched.
    expect(toggleOf(container, "scout").getAttribute("aria-expanded")).toBe("false");
    expect(areaOf(container, "scout")).toBeNull();
  });

  it("opening a session card asks that session for its own turns, with no agent", async () => {
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() }, [transcriptKey(CHILD)]: { turns: own(talk()) } });
    const { container } = mount([SCOUT, BUILDER]);
    fireEvent.click(toggleOf(container, "scout"));
    await waitFor(() => expect(turnsIn(container, "scout")).toHaveLength(2));
    expect(d.calls).toHaveLength(1);
    const [u] = turnReads(d);
    expect(u.pathname).toBe(`/api/sessions/${CHILD}/view`);
    expect(u.searchParams.has("agent")).toBe(false);
    expect(u.searchParams.get("fields")).toBe("turns,lean");
  });

  it("closing and reopening reads the cache: no second request", async () => {
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    fireEvent.click(toggleOf(container, "builder"));
    expect(areaOf(container, "builder")).toBeNull();
    expect(toggleOf(container, "builder").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggleOf(container, "builder"));
    // Drawn at once from the held answer.
    expect(turnsIn(container, "builder")).toHaveLength(2);

    // Folding the whole strip closes the card; opening both again still asks nothing.
    const head = q(container, "convview-subagents-head") as HTMLElement;
    fireEvent.click(head);
    fireEvent.click(head);
    expect(toggleOf(container, "builder").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggleOf(container, "builder"));
    expect(turnsIn(container, "builder")).toHaveLength(2);
    await tick();
    expect(d.calls).toHaveLength(1);
  });

  it("holds the turns under the conversation key of the session that has them, so its capture refetches them", async () => {
    const d = daemon(
      { [transcriptKey(PARENT, "builder")]: { turns: talk() }, [transcriptKey(CHILD)]: { turns: own(talk()) } },
      { [PARENT]: "g1", [CHILD]: "c1" },
    );
    const { container, qc } = mount([SCOUT, BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    fireEvent.click(toggleOf(container, "scout"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    await waitFor(() => expect(turnsIn(container, "scout")).toHaveLength(2));
    const sidecarKey = subagentTurnsKey(PARENT, "builder", cardDigest(BUILDER));
    const sessionKey = subagentTurnsKey(CHILD, null);
    expect(sidecarKey.slice(0, 3)).toEqual([...conversationKey(PARENT)]);
    expect(sessionKey.slice(0, 3)).toEqual([...conversationKey(CHILD)]);
    expect(qc.getQueryData(sidecarKey)).toMatchObject({ found: true, total: 2 });
    expect(qc.getQueryData(sessionKey)).toMatchObject({ found: true, total: 2 });
    expect(turnReads(d)).toHaveLength(2);

    // What the event bridge does when the parent session is captured again.
    await act(async () => {
      await qc.invalidateQueries({ queryKey: conversationKey(PARENT) });
    });
    await waitFor(() => expect(turnReads(d)).toHaveLength(3));
    expect(turnReads(d)[2].searchParams.get("agent")).toBe("builder");
    expect(probes(d).map((u) => u.pathname)).toEqual([`/api/sessions/${PARENT}/view`]);
  });
});

describe("the turns", () => {
  it("are drawn by the main list's own rows", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    const area = areaOf(container, "builder") as HTMLElement;
    // The scroller is the list's own element under another test id: the view's `convview-scroll` is
    // how Find and the phone's touch rule pick the MAIN list.
    expect(all(area, SUBAGENT_SCROLL_TEST_ID)).toHaveLength(1);
    expect(q(area, SUBAGENT_SCROLL_TEST_ID)?.className).toBe("kb-convview__scroll");
    expect(all(area, "convview-scroll")).toHaveLength(0);
    expect(all(area, "convview-block")).toHaveLength(1);
    expect(all(area, "convview-item").map((n) => n.getAttribute("data-kb-kind"))).toEqual(["mine", "claude"]);
    const [mine, answer] = all(area, "convview-item");
    expect(mine.textContent).toContain("find the widget");
    expect(answer.textContent).toContain("The widget is fine.");
    expect(q(area, "convmd")).not.toBeNull();
    expect(q(area, "convview-copy-prompt")).not.toBeNull();
    expect(q(area, "convview-copy-answer")).not.toBeNull();
    // Every turn of a sidecar is the subagent's own: none is counted as hidden.
    expect(q(area, "convview-caption")?.textContent).toBe("Showing the last 2 of 2 turns");
    expect(q(area, "convview-load-earlier")).toBeNull();
  });

  it("a session's own nested subagent turns stay hidden and counted, as in the main list", async () => {
    const turns = [...own(talk()), mkTurn(2, { role: "assistant", sidechain: true, agent_id: "nested" })];
    daemon({ [transcriptKey(CHILD)]: { turns } });
    const { container } = mount([SCOUT]);
    fireEvent.click(toggleOf(container, "scout"));
    await waitFor(() => expect(turnsIn(container, "scout")).toHaveLength(2));
    expect(q(areaOf(container, "scout") as HTMLElement, "convview-caption")?.textContent).toBe(
      "Showing the last 2 of 3 turns · 1 subagent turn not shown",
    );
  });

  it("a long sidecar is drawn whole from its one read: no Load earlier, so no prepend to lose the place on", async () => {
    const turns = Array.from({ length: 60 }, (_, i) => side(i, i === 0 ? "human" : "assistant", [prose(`line ${i}`)]));
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(60));
    const area = areaOf(container, "builder") as HTMLElement;
    expect(q(area, "convview-caption")?.textContent).toBe("Showing the last 60 of 60 turns");
    expect(q(area, "convview-load-earlier")).toBeNull();
    // One prompt and its answers: ONE block from the first paint, which nothing is ever added above.
    expect(all(area, "convview-block")).toHaveLength(1);
    expect(all(area, "convview-block")[0].getAttribute("data-block")).toBe(turns[0].id);
    await tick();
    expect(d.calls).toHaveLength(1);
  });

  it("a long subagent that is a session of its own opens on its last window and loads earlier turns on request", async () => {
    const turns = Array.from({ length: 30 }, (_, i) => mkTurn(i, { role: i === 0 ? "human" : "assistant", items: [prose(`line ${i}`)] }));
    const d = daemon({ [transcriptKey(CHILD)]: { turns } });
    const { container } = mount([SCOUT]);
    fireEvent.click(toggleOf(container, "scout"));
    await waitFor(() => expect(turnsIn(container, "scout")).toHaveLength(OPEN_TURNS));
    const area = areaOf(container, "scout") as HTMLElement;
    expect(q(area, "convview-caption")?.textContent).toBe(`Showing the last ${OPEN_TURNS} of 30 turns`);
    fireEvent.click(q(area, "convview-load-earlier") as HTMLElement);
    await waitFor(() => expect(turnsIn(container, "scout")).toHaveLength(30));
    expect(turnReads(d)).toHaveLength(2);
    expect(turnReads(d)[1].pathname).toBe(`/api/sessions/${CHILD}/view`);
    expect(turnReads(d)[1].searchParams.get("turns")).toBe(`0..${30 - OPEN_TURNS - 1}`);
    expect(turnReads(d)[1].searchParams.has("agent")).toBe(false);
    expect(q(area, "convview-load-earlier")).toBeNull();
  });

  it("a folded tool call opens in place, like a row of the main list", async () => {
    const turns = [side(0, "human", [prose("read it")]), side(1, "assistant", [tool({ preview: "ok", is_error: false, raw: "" }), prose("done")])];
    daemon({ [transcriptKey(PARENT, "builder")]: { turns } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    const area = areaOf(container, "builder") as HTMLElement;
    expect(q(area, "convview-toolline")).toBeNull();
    fireEvent.click(q(area, "convview-fold") as HTMLElement);
    expect(q(area, "convview-toolline")?.textContent).toContain("Read");
  });

  it("are drawn in the phone view too, behind a real button", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() } });
    const { container } = mount([BUILDER], { phone: true });
    const t = toggleOf(container, "builder");
    expect(t.tagName).toBe("BUTTON");
    fireEvent.click(t);
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
  });
});

describe("a reading surface only", () => {
  const ready: ConvRunValue = { state: "ready", run: async () => ({ ok: true }) };

  it("a shell block in a subagent's answer offers no Run, where the main list under the same view does", async () => {
    const answer = [side(0, "human", [prose("how do I test")]), side(1, "assistant", [prose(SHELL_ANSWER)])];
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: answer } });
    const { container } = mount([BUILDER], { run: ready, main: own(answer) });
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    const area = areaOf(container, "builder") as HTMLElement;
    const main = q(container, "main") as HTMLElement;
    // The same answer, the same code panel: only the main list's has the control.
    expect(q(main, "convmd-codebox")).not.toBeNull();
    expect(q(main, "convmd-run")).not.toBeNull();
    expect(q(area, "convmd-codebox")).not.toBeNull();
    expect(q(area, "convmd-copy")).not.toBeNull();
    expect(q(area, "convmd-run")).toBeNull();
    expect(q(area, "convmd-run-status")).toBeNull();
    expect(q(area, "convmd-codebox")?.hasAttribute("data-run")).toBe(false);
  });

  it("the view's find marks nothing in a subagent's turns", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() } });
    const { container } = mount([BUILDER], { hl: { query: "widget", activeKey: null }, main: own(talk()) });
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    expect((q(container, "main") as HTMLElement).querySelectorAll("mark").length).toBeGreaterThan(0);
    expect((areaOf(container, "builder") as HTMLElement).querySelectorAll("mark")).toHaveLength(0);
  });

  it("no turn of a subagent wears the main view's in-progress mark", async () => {
    const turns = talk();
    daemon({ [transcriptKey(PARENT, "builder")]: { turns } });
    const { container } = mount([BUILDER], { provisional: turns[1].id, main: own(turns) });
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    expect(q(q(container, "main") as HTMLElement, "convview-provisional")).not.toBeNull();
    expect(q(areaOf(container, "builder") as HTMLElement, "convview-provisional")).toBeNull();
  });

  it("Show full result reads the subagent's own turn, never through the main view's loader", async () => {
    const stub = tool({ preview: "p", is_error: false, raw: "", raw_truncated: true, raw_bytes: 9 });
    const whole = tool({ preview: "p", is_error: false, raw: "nine byte" });
    const prompt = side(0, "human", [prose("read it")]);
    const d = daemon({
      [transcriptKey(PARENT, "builder")]: {
        turns: [prompt, side(1, "assistant", [stub, prose("done")])],
        full: [prompt, side(1, "assistant", [whole, prose("done")])],
      },
    });
    const mainLoader = vi.fn(async () => undefined);
    const { container } = mount([BUILDER], { full: mainLoader });
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    const area = areaOf(container, "builder") as HTMLElement;
    fireEvent.click(q(area, "convview-fold") as HTMLElement);
    fireEvent.click(q(area, "convview-show-full") as HTMLElement);
    await waitFor(() => expect(q(area, "convview-raw")?.textContent).toBe("nine byte"));
    expect(mainLoader).not.toHaveBeenCalled();
    expect(turnReads(d)).toHaveLength(2);
    const asked = turnReads(d)[1].searchParams;
    expect(asked.get("fields")).toBe("turns");
    expect(asked.get("turns")).toBe("1..1");
    expect(asked.get("agent")).toBe("builder");
  });
});

describe("a rows update", () => {
  it("a row served before an open card moves its key, and the card stays open on the same turns", async () => {
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() }, [transcriptKey(PARENT, "auditor")]: { turns: talk("auditor") } });
    const { container, update } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    const area = areaOf(container, "builder");
    const scroller = q(area as HTMLElement, SUBAGENT_SCROLL_TEST_ID);

    // A new subagent sorts first: builder's row index, and with it its card key, moves from 0 to 1.
    const moved: SubagentCard = { ...BUILDER, key: "a:1:builder" };
    update([sidecarCard(0, "auditor"), moved]);
    expect(all(container, "convview-subagent").map((c) => q(c, "convview-subagent-name")?.textContent)).toEqual(["auditor", "builder"]);
    expect(toggleOf(container, "builder").getAttribute("aria-expanded")).toBe("true");
    expect(toggleOf(container, "builder").getAttribute("aria-controls")).toBe(areaOf(container, "builder")?.id);
    expect(turnsIn(container, "builder")).toHaveLength(2);
    // The same elements: the list was not mounted again, so its folds and its place are kept.
    expect(areaOf(container, "builder")).toBe(area);
    expect(q(areaOf(container, "builder") as HTMLElement, SUBAGENT_SCROLL_TEST_ID)).toBe(scroller);
    // The new card is closed, and nothing was read again.
    expect(toggleOf(container, "auditor").getAttribute("aria-expanded")).toBe("false");
    expect(areaOf(container, "auditor")).toBeNull();
    await tick();
    expect(d.calls).toHaveLength(1);
  });

  it("new figures on an open sidecar card read its turns again, though the capture generation did not move", async () => {
    const transcript: FakeTranscript = { turns: talk() };
    const d = daemon({ [transcriptKey(PARENT, "builder")]: transcript }, { [PARENT]: "g1" });
    const { container, qc, update } = mount([BUILDER]);
    // The main turn list is open and names the capture, so the first read stores it without a probe.
    qc.setQueryData<ConvTurnsValue>(convTurnsKey(PARENT), { total: 0, captureGen: "g1", windows: [] });
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    expect(d.calls).toHaveLength(1);

    // Neither the generation nor the figures moved: what the bridge does on any session.state costs
    // one probe and no turns read.
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation"] });
    });
    await waitFor(() => expect(probes(d)).toHaveLength(1));
    await tick();
    expect(turnReads(d)).toHaveLength(1);

    // The sidecar was stored anew under the same generation; only the row's figures say so.
    transcript.turns = [...transcript.turns, side(2, "assistant", [prose("One more thing.")])];
    update([{ ...BUILDER, toolCalls: BUILDER.toolCalls + 2, tokens: 450 }]);
    // The turns already drawn stay up while the new ones load.
    expect(turnsIn(container, "builder")).toHaveLength(2);
    expect(q(areaOf(container, "builder") as HTMLElement, "convview-subagent-turns-loading")).toBeNull();
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(3));
    expect(turnReads(d)).toHaveLength(2);
    expect(turnReads(d)[1].searchParams.get("agent")).toBe("builder");
    expect(probes(d)).toHaveLength(1);
    expect(toggleOf(container, "builder").getAttribute("aria-expanded")).toBe("true");
  });

  it("new figures on a session card change nothing: its own session's capture decides", async () => {
    const d = daemon({ [transcriptKey(CHILD)]: { turns: own(talk()) } });
    const { container, update } = mount([SCOUT]);
    fireEvent.click(toggleOf(container, "scout"));
    await waitFor(() => expect(turnsIn(container, "scout")).toHaveLength(2));
    update([{ ...SCOUT, toolCalls: 9, errors: 2 }]);
    await tick();
    expect(turnsIn(container, "scout")).toHaveLength(2);
    expect(d.calls).toHaveLength(1);
  });
});

describe("the states, one plain line each", () => {
  const line = (root: ParentNode, name: string, kind: string): string | null | undefined =>
    q(areaOf(root, name) as HTMLElement, `convview-subagent-turns-${kind}`)?.textContent;

  it("says it is loading until the answer is in", async () => {
    const d = daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk() } });
    let release: () => void = () => undefined;
    d.hold = new Promise<void>((resolve) => {
      release = resolve;
    });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    expect(line(container, "builder", "loading")).toBe(SUBAGENT_TURNS_LOADING);
    expect(turnsIn(container, "builder")).toHaveLength(0);
    await act(async () => release());
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    expect(line(container, "builder", "loading")).toBeUndefined();
  });

  it("a capture without the subagent's transcript says so", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: [], available: false } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(line(container, "builder", "unavailable")).toBe(SUBAGENT_TURNS_UNAVAILABLE));
    expect(SUBAGENT_TURNS_UNAVAILABLE).toBe("This subagent's transcript is not in the capture.");
    expect(q(areaOf(container, "builder") as HTMLElement, SUBAGENT_SCROLL_TEST_ID)).toBeNull();
    expect(line(container, "builder", "empty")).toBeUndefined();
  });

  it("a transcript cut by the capture cap carries one note above its turns", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: talk(), truncated: true } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(turnsIn(container, "builder")).toHaveLength(2));
    const area = areaOf(container, "builder") as HTMLElement;
    const note = all(area, "convview-subagent-turns-truncated");
    expect(note).toHaveLength(1);
    expect(note[0].textContent).toBe(SUBAGENT_TURNS_TRUNCATED);
    expect(note[0].compareDocumentPosition(q(area, SUBAGENT_SCROLL_TEST_ID) as HTMLElement) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("a transcript the capture cut entirely says so in one line, never that the subagent has no turns", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: [], truncated: true } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(line(container, "builder", "cut")).toBe(SUBAGENT_TURNS_CUT));
    expect(SUBAGENT_TURNS_CUT).toBe("This subagent's transcript was cut entirely when it was captured.");
    const area = areaOf(container, "builder") as HTMLElement;
    expect(area.textContent).toBe(SUBAGENT_TURNS_CUT);
    expect(line(container, "builder", "empty")).toBeUndefined();
    expect(line(container, "builder", "truncated")).toBeUndefined();
    expect(q(area, SUBAGENT_SCROLL_TEST_ID)).toBeNull();
    // The link to the stored text stays.
    expect(q(cardOf(container, "builder"), "convview-subagent-open")?.getAttribute("href")).toContain("#kb-session-sidecar-text");
  });

  it("an unknown subagent (404) is one error line", async () => {
    daemon({});
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(line(container, "builder", "error")).toBe(SUBAGENT_TURNS_NOT_FOUND));
    expect(q(areaOf(container, "builder") as HTMLElement, SUBAGENT_SCROLL_TEST_ID)).toBeNull();
  });

  it("a subagent with no turns says so", async () => {
    daemon({ [transcriptKey(PARENT, "builder")]: { turns: [] } });
    const { container } = mount([BUILDER]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(line(container, "builder", "empty")).toBe(SUBAGENT_TURNS_EMPTY));
    expect(q(areaOf(container, "builder") as HTMLElement, SUBAGENT_SCROLL_TEST_ID)).toBeNull();
  });

  it("a failed read is one error line in that card, and the other cards keep working", async () => {
    daemon({
      [transcriptKey(PARENT, "builder")]: { turns: [], status: 500 },
      [transcriptKey(PARENT, "auditor")]: { turns: talk("auditor") },
    });
    const { container } = mount([BUILDER, AUDITOR]);
    fireEvent.click(toggleOf(container, "builder"));
    await waitFor(() => expect(line(container, "builder", "error")).toBe(SUBAGENT_TURNS_FAILED));
    expect(all(areaOf(container, "builder") as HTMLElement, "convview-subagent-turns-error")).toHaveLength(1);

    fireEvent.click(toggleOf(container, "auditor"));
    await waitFor(() => expect(turnsIn(container, "auditor")).toHaveLength(2));
    // The failed card still closes, its link is still there, and the strip still folds.
    fireEvent.click(toggleOf(container, "builder"));
    expect(areaOf(container, "builder")).toBeNull();
    expect(q(cardOf(container, "builder"), "convview-subagent-open")).not.toBeNull();
    expect(turnsIn(container, "auditor")).toHaveLength(2);
    fireEvent.click(q(container, "convview-subagents-head") as HTMLElement);
    expect(q(container, "convview-subagents-list")).toBeNull();
  });
});
