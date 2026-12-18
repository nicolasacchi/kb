// @vitest-environment jsdom
// OMP-LABEL - the Conversation view names the running agent: the Claude chip, the blocked footer
// and the copy-answer tooltip read "omp" for an omp terminal and keep today's "Claude" for claude.
// ConvView and its real list are mounted; the data hooks are faked.

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({ blocked: false }));

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: {
      captureGen: "1000-5",
      windows: [
        {
          turns: [
            { id: "t-aaaaaaaaaaaa", ordinal: 0, role: "human", ts: null, sidechain: false, agent_id: null, raw_lines: [0], items: [{ item: "Prose", text: "run the tests" }] },
            { id: "t-bbbbbbbbbbbb", ordinal: 1, role: "assistant", ts: null, sidechain: false, agent_id: null, raw_lines: [1], items: [{ item: "Prose", text: "all green" }] },
          ],
        },
      ],
    },
    query: { isError: false, isPending: false, refetch: vi.fn() },
    total: 2,
    loadedFrom: 0,
    loadOlder: vi.fn(async () => undefined),
  }),
}));
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({
    rows: fake.blocked ? [{ session_id: "sid-1", holder: "human", state: "waiting", blocked: true, since_unix: 1_700_000_100 }] : [],
    loading: false,
  }),
}));
vi.mock("../../hooks/useSessionRefs", () => ({
  useSessionFiles: () => ({ data: [] }),
  useSessionCommits: () => ({ data: [] }),
}));

import { ConvView } from "./ConvView";

function mount(harness: string, phone = false) {
  return render(
    <ConvView
      sid="sid-1"
      presumed={false}
      harness={harness}
      termId="t1"
      rows={30}
      stripRows={8}
      onStripRows={() => undefined}
      onClose={() => undefined}
      height={400}
      cellPx={17}
      maxStripRows={20}
      onRawScrollback={() => undefined}
      onFocusTerm={() => undefined}
      {...(phone ? { phone: true } : {})}
    />,
  );
}

const COPY = (name: string): string => `Copies ${name}'s written answer for this turn. Tool output is not included.`;

afterEach(() => {
  cleanup();
  fake.blocked = false;
});

describe("omp", () => {
  it("names the agent on the chip, the footer and the copy button, with no Claude anywhere", () => {
    fake.blocked = true;
    const { getByTestId, container } = mount("omp");
    const chip = getByTestId("convview-kind-claude");
    expect(chip.textContent?.startsWith("omp")).toBe(true);
    // DK-TERM-B: the desktop chip is an icon plus a badge; the name rides aria-label and a hidden word.
    expect(chip.getAttribute("aria-label")).toMatch(/^omp, \d+, (shown|folded)$/);
    expect(chip.querySelector(".kb-convview__sr")?.textContent).toBe("omp");
    expect(chip.getAttribute("title")?.startsWith("omp: open")).toBe(true);
    expect(getByTestId("convview-footer").textContent).toBe("omp is waiting for you in the terminal");
    expect(getByTestId("convview-copy-answer").getAttribute("title")).toBe(COPY("omp"));
    expect(container.textContent).not.toMatch(/Claude/);
    for (const el of Array.from(container.querySelectorAll("[title],[aria-label]"))) {
      expect(`${el.getAttribute("title") ?? ""} ${el.getAttribute("aria-label") ?? ""}`).not.toMatch(/Claude/);
    }
  });

  it("the phone chip's aria-label carries the name", () => {
    const { getByTestId } = mount("omp", true);
    expect(getByTestId("convview-kind-claude").getAttribute("aria-label")).toMatch(/^omp, \d+, shown$/);
  });
});

describe("claude (control)", () => {
  it("keeps today's wording", () => {
    fake.blocked = true;
    const { getByTestId } = mount("claude");
    expect(getByTestId("convview-kind-claude").textContent?.startsWith("Claude")).toBe(true);
    expect(getByTestId("convview-kind-claude").getAttribute("aria-label")).toMatch(/^Claude, \d+, (shown|folded)$/);
    expect(getByTestId("convview-footer").textContent).toBe("Claude is waiting for you in the terminal");
    expect(getByTestId("convview-copy-answer").getAttribute("title")).toBe(COPY("Claude"));
  });
});
