// @vitest-environment jsdom
// CAPFIX - the Conversation footer names a refused or failed capture. ConvView and its real list are
// mounted; the data hooks are faked. With no note (or an ok one) the footer is today's.

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({ row: null as Record<string, unknown> | null }));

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
  useLiveSessions: () => ({ rows: fake.row ? [fake.row] : [], loading: false }),
}));
vi.mock("../../hooks/useSessionRefs", () => ({
  useSessionFiles: () => ({ data: [] }),
  useSessionCommits: () => ({ data: [] }),
}));

import { ConvView } from "./ConvView";

function mount(phone = false) {
  return render(
    <ConvView
      sid="sid-1"
      presumed={false}
      harness="claude"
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

const row = (capture?: Record<string, unknown>, extra: Record<string, unknown> = {}) => ({
  session_id: "sid-1",
  holder: "human",
  state: "waiting",
  blocked: false,
  since_unix: 1_000,
  ...(capture ? { status: { capture } } : {}),
  ...extra,
});

afterEach(() => {
  cleanup();
  fake.row = null;
});

describe("the capture-failure footer", () => {
  it("names an over-cap refusal and the age of the last capture, in text and title", () => {
    fake.row = row({ state: "refused", reason: "over_cap", bytes: 60_000_000 });
    const { getByTestId } = mount(true);
    const f = getByTestId("convview-footer");
    expect(f.getAttribute("data-state")).toBe("capture-refused");
    const text = f.querySelector(".kb-convview__foottext")?.textContent ?? "";
    expect(text).toMatch(/^Capture refused: transcript over the cap and could not be segmented\. Last capture .+ ago$/);
    expect(f.getAttribute("title")).toBe(text);
  });

  it("names a failed capture on the desktop footer, without the live-capture hint", () => {
    fake.row = row({ state: "failed", reason: "timeout" }, { holder: "agent", state: "working" });
    const { getByTestId } = mount();
    const f = getByTestId("convview-footer");
    expect(f.getAttribute("data-state")).toBe("capture-refused");
    expect(f.textContent).toMatch(/^Capture failed\. Last capture .+ ago$/);
    expect(f.querySelector(".kb-convview__hintcap")).toBeNull();
  });

  it("an ok note leaves today's footer byte for byte", () => {
    fake.row = row({ state: "ok" });
    const { getByTestId } = mount();
    const f = getByTestId("convview-footer");
    expect(f.getAttribute("data-state")).not.toBe("capture-refused");
    expect(f.textContent).toMatch(/^As of last capture, .+ ago/);
  });

  it("a blocked session still says it is waiting for you", () => {
    fake.row = row({ state: "refused", reason: "over_cap" }, { blocked: true });
    const { getByTestId } = mount();
    expect(getByTestId("convview-footer").textContent).toBe("Claude is waiting for you in the terminal");
  });
});
