// @vitest-environment jsdom
// QUOTE - over a terminal: a selection in it, a copy its program made, and Alt+Q.
import { act, createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetToasts } from "../../lib/toast";
import { byId, click, maybeById, mount, press, rigFetch, type FetchRig, type Mounted } from "../phone/driveTestkit";
import { tellQuotePlace } from "./quotePlace";
import { COPY_OFFER_MS, TermQuote, type ProgramCopy, type QuoteTerm } from "./TermQuote";

const T = "abcd1234";

function fakeTerm() {
  let picked = "";
  let told: () => void = () => undefined;
  const pick = (text: string): void => {
    picked = text;
    told();
  };
  return {
    cols: 80,
    rows: 24,
    buffer: { active: { viewportY: 0 } },
    hasSelection: () => picked !== "",
    getSelection: () => picked,
    getSelectionPosition: () => (picked === "" ? undefined : { start: { x: 0, y: 1 }, end: { x: 5, y: 1 } }),
    clearSelection: vi.fn(() => pick("")),
    onSelectionChange: (cb: () => void) => {
      told = cb;
      return { dispose: () => void (told = () => undefined) };
    },
    pick,
  };
}

let m: Mounted | null = null;
let rig: FetchRig;
let end: () => void;
const focus = vi.fn();

function Host({ term, harness, copied = null, off = false, reader = false }: { term: QuoteTerm; harness: string; copied?: ProgramCopy | null; off?: boolean; reader?: boolean }) {
  return (
    <div data-testid="kb-terminal">
      <div ref={pane} data-testid="pane">
        <textarea data-testid="typed" />
        <TermQuote term={term} termId={T} harness={harness} copied={copied} pane={pane} off={off} reader={reader} />
      </div>
    </div>
  );
}
let pane = createRef<HTMLDivElement>();

/** Every answer that is due: reading one takes a few turns of the event loop. */
async function rest(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 10; i += 1) await new Promise((r) => setTimeout(r, 0));
  });
}

beforeEach(() => {
  pane = createRef<HTMLDivElement>();
  rig = rigFetch();
  focus.mockClear();
  end = tellQuotePlace(T, { rowHasText: () => false, brackets: () => true, focus });
});
afterEach(() => {
  m?.unmount();
  m = null;
  end();
  __resetToasts();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const altQ = (init: KeyboardEventInit = {}): KeyboardEvent => {
  const e = new KeyboardEvent("keydown", { code: "KeyQ", key: "q", altKey: true, bubbles: true, cancelable: true, ...init });
  act(() => void byId(m!.host, "typed").dispatchEvent(e));
  return e;
};
const texts = (): unknown[] => rig.calls.map((c) => c.json?.text);

describe.each(["claude", "omp"])("over a terminal with %s", (harness) => {
  it("a selection offers Quote; a press writes it, clears it and gives the keyboard back", async () => {
    const term = fakeTerm();
    m = mount(<Host term={term} harness={harness} />);
    expect(maybeById(m.host, "kb-quote")).toBeNull();
    act(() => term.pick("use the cache"));
    expect(term.clearSelection).not.toHaveBeenCalled();
    // The press leaves the keyboard where it is.
    expect(press(byId(m.host, "kb-quote"), "mousedown").defaultPrevented).toBe(true);
    click(byId(m.host, "kb-quote"));
    await rest();
    expect(texts()).toEqual(['"use the cache" ']);
    expect(term.clearSelection).toHaveBeenCalledOnce();
    expect(focus).toHaveBeenCalledOnce();
    expect(maybeById(m.host, "kb-quote")).toBeNull();
  });

  it("Alt+Q does the same, and is the program's while nothing is selected", async () => {
    const term = fakeTerm();
    m = mount(<Host term={term} harness={harness} />);
    expect(altQ().defaultPrevented).toBe(false);
    act(() => term.pick("one"));
    expect(altQ({ shiftKey: true }).defaultPrevented).toBe(false);
    expect(altQ().defaultPrevented).toBe(true);
    await rest();
    expect(texts()).toEqual(['"one" ']);
    expect(altQ().defaultPrevented).toBe(false);
  });

  it("what the program copied by itself is offered too, until a key is typed", async () => {
    const term = fakeTerm();
    m = mount(<Host term={term} harness={harness} copied={{ text: "from the program" }} />);
    click(byId(m.host, "kb-quote"));
    await rest();
    expect(texts()).toEqual(['"from the program" ']);
    act(() => m!.root.render(<Host term={term} harness={harness} copied={{ text: "again" }} />));
    expect(maybeById(m.host, "kb-quote")).not.toBeNull();
    act(() => void byId(m!.host, "typed").dispatchEvent(new KeyboardEvent("keydown", { key: "x", bubbles: true })));
    expect(maybeById(m.host, "kb-quote")).toBeNull();
  });
});

it("a copy is offered for a while only", () => {
  vi.useFakeTimers();
  m = mount(<Host term={fakeTerm()} harness="omp" copied={{ text: "x" }} />);
  expect(maybeById(m.host, "kb-quote")).not.toBeNull();
  act(() => void vi.advanceTimersByTime(COPY_OFFER_MS));
  expect(maybeById(m.host, "kb-quote")).toBeNull();
});

it("a copy is not offered again by a view that is mounted anew", () => {
  const copied = { text: "x" };
  m = mount(<Host term={fakeTerm()} harness="omp" copied={copied} />);
  expect(maybeById(m.host, "kb-quote")).not.toBeNull();
  m.unmount();
  m = mount(<Host term={fakeTerm()} harness="omp" copied={copied} />);
  expect(maybeById(m.host, "kb-quote")).toBeNull();
});

it("the button goes when the Conversation view opens over the selection, and is back when it closes", () => {
  const term = fakeTerm();
  m = mount(<Host term={term} harness="claude" />);
  act(() => term.pick("one"));
  act(() => m!.root.render(<Host term={term} harness="claude" reader />));
  expect(maybeById(m.host, "kb-quote")).toBeNull();
  expect(altQ().defaultPrevented).toBe(false);
  act(() => m!.root.render(<Host term={term} harness="claude" />));
  expect(maybeById(m.host, "kb-quote")).not.toBeNull();
});

const LINE = "word ".repeat(14) + "word";
it.each([
  ["claude", `${LINE}\nnext`, `> ${LINE}\n> next\n\n`],
  ["omp", `${LINE}\n next`, `"${LINE} next" `],
])("lines of a copy by %s that reach the edge are joined only where the program leaves them broken", async (harness, text, want) => {
  m = mount(<Host term={fakeTerm()} harness={harness} copied={{ text }} />);
  click(byId(m.host, "kb-quote"));
  await rest();
  expect(texts()).toEqual([want]);
});

it("Find marks its hits with a selection: nothing is offered then", () => {
  const term = fakeTerm();
  m = mount(<Host term={term} harness="claude" off />);
  act(() => term.pick("hit"));
  expect(maybeById(m.host, "kb-quote")).toBeNull();
});
