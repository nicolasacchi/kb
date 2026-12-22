// @vitest-environment jsdom
// SUBAG - the subagent strip: nothing without cards, one folded head line with the count, and
// while open one card per subagent with its figures, a real new-tab link to its transcript and a
// closed "Show turns" toggle where its turns can be read (the opened turns are pinned in
// ConvSubagentTurns.dom.test.tsx). Every name and id is invented; the artifact host suffix is fixed
// so no identity read happens.

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SUFFIX = ".artifacts.example.test";
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

import { artifactOrigin } from "../../lib/artifactHost";
import { ConvSubagents } from "./ConvSubagents";
import { ConvPhoneContext } from "./ConvIcon";
import type { SidecarReader, SubagentCard } from "./convSubagents";

const READER: SidecarReader = { kb: "demo", artifactId: "abc123def456" };

const SESSION_CARD: SubagentCard = {
  key: "s:child-1",
  name: "scout",
  toolCalls: 4,
  errors: 1,
  tokens: 1500,
  files: 2,
  open: { kind: "session", sessionId: "child-1" },
};
const SIDECAR_CARD: SubagentCard = {
  key: "a:0:builder",
  name: "builder",
  toolCalls: 1,
  errors: 0,
  tokens: 42_000,
  files: 0,
  open: { kind: "sidecar" },
};
const CHILD_ONLY_CARD: SubagentCard = {
  key: "s:child-2",
  name: "auditor",
  toolCalls: 12,
  errors: 3,
  tokens: null,
  files: null,
  open: { kind: "session", sessionId: "child-2" },
};

const q = (root: ParentNode, id: string): HTMLElement | null => root.querySelector<HTMLElement>(`[data-testid="${id}"]`);
const all = (root: ParentNode, id: string): HTMLElement[] => Array.from(root.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`));

function open(container: HTMLElement): HTMLElement[] {
  fireEvent.click(q(container, "convview-subagents-head") as HTMLElement);
  return all(container, "convview-subagent");
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("ConvSubagents", () => {
  it("renders nothing for a session without subagents", () => {
    const { container } = render(<ConvSubagents cards={[]} reader={READER} />);
    expect(container.firstChild).toBeNull();
  });

  it("is one folded line with the count by default", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={READER} />);
    const head = q(container, "convview-subagents-head") as HTMLElement;
    expect(q(container, "convview-subagents")).not.toBeNull();
    expect(head.tagName).toBe("BUTTON");
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(head.textContent).toContain("Subagents");
    expect(q(container, "convview-subagents-count")?.textContent).toBe("2");
    expect(q(container, "convview-subagents-list")).toBeNull();
    expect(all(container, "convview-subagent")).toHaveLength(0);
    expect(all(container, "convview-subagent-open")).toHaveLength(0);
  });

  it("a click opens one card per subagent, a second click folds them again", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD, CHILD_ONLY_CARD]} reader={READER} />);
    const head = q(container, "convview-subagents-head") as HTMLElement;
    const cards = open(container);
    expect(head.getAttribute("aria-expanded")).toBe("true");
    expect(head.getAttribute("aria-controls")).toBe(q(container, "convview-subagents-list")?.id);
    expect(cards.map((c) => q(c, "convview-subagent-name")?.textContent)).toEqual(["scout", "builder", "auditor"]);
    fireEvent.click(head);
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(all(container, "convview-subagent")).toHaveLength(0);
  });

  it("a card shows tool calls, errors, compact tokens and files", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD, CHILD_ONLY_CARD]} reader={READER} />);
    const [session, side, childOnly] = open(container);
    expect(q(session, "convview-subagent-tools")?.textContent).toBe("4 tool calls");
    expect(q(session, "convview-subagent-errors")?.textContent).toBe("1 error");
    expect(q(session, "convview-subagent-errors")?.className).toContain("kb-convsub__err");
    expect(q(session, "convview-subagent-tokens")?.textContent).toBe("2k tokens");
    expect(q(session, "convview-subagent-files")?.textContent).toBe("2 files");
    expect(q(side, "convview-subagent-tools")?.textContent).toBe("1 tool call");
    expect(q(side, "convview-subagent-tokens")?.textContent).toBe("42k tokens");
    // A child session row carries no token or file figure: none is invented.
    expect(q(childOnly, "convview-subagent-errors")?.textContent).toBe("3 errors");
    expect(q(childOnly, "convview-subagent-tokens")).toBeNull();
    expect(q(childOnly, "convview-subagent-files")).toBeNull();
  });

  it("zero errors show no error text", () => {
    const { container } = render(<ConvSubagents cards={[SIDECAR_CARD]} reader={READER} />);
    const [side] = open(container);
    expect(q(side, "convview-subagent-errors")).toBeNull();
    expect(side.textContent).not.toMatch(/error/i);
  });

  it("a session card links to that session, in a new tab", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={READER} />);
    const [session] = open(container);
    const link = q(session, "convview-subagent-open") as HTMLElement;
    expect(link.tagName).toBe("A");
    expect(link.textContent).toBe("Open transcript");
    expect(link.getAttribute("aria-label")).toBe("Open transcript of scout");
    expect(link.getAttribute("href")).toBe("/sessions/child-1");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noopener noreferrer");
    expect(session.getAttribute("data-open")).toBe("session");
  });

  it("a sidecar card links to the raw view of this session at the sidecar text, in a new tab", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={READER} />);
    const [, side] = open(container);
    const link = q(side, "convview-subagent-open") as HTMLElement;
    const href = link.getAttribute("href") ?? "";
    expect(href).toBe(`${artifactOrigin("abc123def456", "demo", SUFFIX)}/?raw=1#kb-session-sidecar-text`);
    expect(href).toContain("//demo--abc123def456.artifacts.example.test");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noopener noreferrer");
    expect(side.getAttribute("data-open")).toBe("sidecar");
  });

  it("a sidecar card has no link while this session's capture is not known", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={null} />);
    const [session, side] = open(container);
    expect(q(session, "convview-subagent-open")?.getAttribute("href")).toBe("/sessions/child-1");
    expect(q(side, "convview-subagent-open")).toBeNull();
  });

  it("a session card offers its turns whatever is known of this session; a sidecar card only once this session is", () => {
    const bare = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={READER} />);
    const [session, side] = open(bare.container);
    expect(q(session, "convview-subagent-turns-toggle")?.tagName).toBe("BUTTON");
    expect(q(side, "convview-subagent-turns-toggle")).toBeNull();
    // The sidecar card keeps its link: only the turns need this session's id.
    expect(q(side, "convview-subagent-open")).not.toBeNull();
    bare.unmount();

    const known = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={READER} sessionId="parent-1" />);
    const cards = open(known.container);
    expect(cards.map((c) => q(c, "convview-subagent-turns-toggle")?.textContent)).toEqual(["Show turns", "Show turns"]);
    expect(cards.map((c) => q(c, "convview-subagent-turns-toggle")?.getAttribute("aria-expanded"))).toEqual(["false", "false"]);
    expect(all(known.container, "convview-subagent-turns")).toHaveLength(0);
  });

  it("the toggle names the area it opens, and an opened card is marked for the full row", () => {
    const { container } = render(<ConvSubagents cards={[SESSION_CARD, SIDECAR_CARD]} reader={READER} sessionId="parent-1" />);
    const [, side] = open(container);
    const toggle = q(side, "convview-subagent-turns-toggle") as HTMLElement;
    expect(toggle.hasAttribute("aria-controls")).toBe(false);
    fireEvent.click(toggle);
    const area = q(side, "convview-subagent-turns") as HTMLElement;
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.getAttribute("aria-controls")).toBe(area.id);
    expect(toggle.getAttribute("aria-label")).toBe("Hide turns of builder");
    expect(side.getAttribute("data-turns")).toBe("open");
    expect(q(container, "convview-subagents-list")?.hasAttribute("data-reading")).toBe(true);
    // Each card's area has its own id.
    const [session] = all(container, "convview-subagent");
    fireEvent.click(q(session, "convview-subagent-turns-toggle") as HTMLElement);
    expect(q(session, "convview-subagent-turns")?.id).not.toBe(area.id);
    fireEvent.click(toggle);
    expect(q(side, "convview-subagent-turns")).toBeNull();
    expect(side.hasAttribute("data-turns")).toBe(false);
    expect(q(container, "convview-subagents-list")?.hasAttribute("data-reading")).toBe(true);
    fireEvent.click(q(session, "convview-subagent-turns-toggle") as HTMLElement);
    expect(q(container, "convview-subagents-list")?.hasAttribute("data-reading")).toBe(false);
  });

  it("without a query client an opened card asks nothing", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    const { container } = render(<ConvSubagents cards={[SIDECAR_CARD]} reader={READER} sessionId="parent-1" />);
    const [side] = open(container);
    fireEvent.click(q(side, "convview-subagent-turns-toggle") as HTMLElement);
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    expect(fetchMock).not.toHaveBeenCalled();
    expect(q(side, "convview-subagent-turns")?.textContent).toBe("");
  });

  it("the head and the links are real controls in the phone view too", () => {
    const { container } = render(
      <ConvPhoneContext.Provider value={true}>
        <ConvSubagents cards={[SESSION_CARD]} reader={READER} />
      </ConvPhoneContext.Provider>,
    );
    const [session] = open(container);
    expect(q(container, "convview-subagents-head")?.getAttribute("aria-expanded")).toBe("true");
    expect(q(session, "convview-subagent-open")?.getAttribute("href")).toBe("/sessions/child-1");
    expect(q(session, "convview-subagent-turns-toggle")?.tagName).toBe("BUTTON");
  });
});
