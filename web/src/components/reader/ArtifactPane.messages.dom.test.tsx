// @vitest-environment jsdom
//
// What the reader does with a message from its artifact frame. The sender is
// an untrusted document, so a field of the wrong type is ignored, and a message
// that acts for the user needs a real gesture behind it. A real ArtifactPane
// and its message pump; every collaborator that does I/O or heavy chrome is
// stubbed.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const { toggleReading, lookupById, visit, recordReading } = vi.hoisted(() => ({
  toggleReading: vi.fn(),
  lookupById: vi.fn(),
  visit: { scroll_y: 0, place: undefined as unknown, place_moved: false },
  recordReading: vi.fn((..._a: unknown[]) => Promise.resolve(true)),
}));

vi.mock("../../context/LiveTailPortalContext", () => ({
  useLiveTailPortal: () => ({ mobilePortalNode: null }),
}));
vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../../hooks/useKbs", () => ({ useKbs: () => ({ data: [] }) }));
vi.mock("../../hooks/useSessions", () => ({
  useArtifactSessions: () => ({ sessions: [] }),
  useSessionByArtifact: () => ({ data: undefined }),
  useSessionOutline: () => ({ outline: [] }),
  useSessionPresence: () => ({ presenceSet: new Set<string>(), enabled: false }),
}));
vi.mock("../../hooks/useCodeDoors", () => ({ useCodeDoors: () => [] }));
vi.mock("../../hooks/useCodeUrlForKb", () => ({ useCodeUrlForKb: () => null }));
vi.mock("../../hooks/useReadingPane", () => ({
  useReadingKey: () => {},
  useReadingPane: () => ({
    pressed: false,
    state: "idle",
    why: null,
    toggle: toggleReading,
    onFrameLoad: () => {},
  }),
}));
vi.mock("../../api/history", () => ({
  recordOpen: () => Promise.resolve({ visit_id: 1, reading: null, ...visit }),
  recordReading: (...a: unknown[]) => recordReading(...a),
  recordScroll: () => Promise.resolve(),
}));
vi.mock("../../api/artifactLookup", async (orig) => ({
  ...(await orig<typeof import("../../api/artifactLookup")>()),
  fetchDocByIdLadder: lookupById,
}));
vi.mock("../../api/sessions", () => ({ fetchSession: () => Promise.resolve({}) }));
vi.mock("../../api/sse", () => ({
  sse: { subscribeEvent: () => () => {} },
}));
vi.mock("../chrome/ContextBar", () => ({ default: () => null }));
vi.mock("../lists/QueueBar", () => ({ default: () => null }));
vi.mock("../chrome/SinceVisitBanner", () => ({ default: () => null }));
vi.mock("../TocSpy", () => ({ default: () => null }));
vi.mock("../FolioChrome", () => ({
  FolioHeader: ({ section }: { section?: string | null }) => (
    <div data-testid="folio-section">{section}</div>
  ),
  FolioColophon: () => null,
}));
vi.mock("./SessionContextCard", () => ({ default: () => null }));
vi.mock("./LiveTailPanel", () => ({ default: () => null }));
vi.mock("../AnnotatorBridge", () => ({ default: () => null }));
vi.mock("../SelectionActions", () => ({ default: () => null }));
vi.mock("../ErrataSheet", () => ({ default: () => null }));
vi.mock("./AsOfBar", () => ({ default: () => null }));
vi.mock("../PeekCard", () => ({
  default: ({ target }: { target: { sourceRelative?: string } }) => (
    <div data-testid="peek">{target.sourceRelative}</div>
  ),
}));

import ArtifactPane, { type ArtifactPaneProps } from "./ArtifactPane";
import { artifactOrigin } from "../../lib/artifactHost";

const KB = "docs";
const ID = "0123456789ab";
const SUFFIX = ".artifacts.localhost";
const START = "/a/docs/pm/one.html";

const PROPS = {
  kb: KB,
  relPath: "pm/one.html",
  sec: null,
  turn: null,
  focused: true,
  isPrimary: true,
  doc: {
    title: "One",
    folder: "pm",
    source_relative: "pm/one.html",
  },
  id: ID,
  error: null,
  hostSuffix: SUFFIX,
  removed: false,
  reloadNonce: 0,
  summary: null,
  immersive: false,
  onSetImmersive: () => {},
  folio: true,
  onToggleFolio: () => {},
  inspectorOpen: false,
  onToggleInspector: () => {},
  reviewActive: false,
  reviewFile: null,
  bridgeRef: { current: null },
  annotateMode: false,
  commentCount: 0,
  errataMode: false,
  activeCommentId: null,
  onCommentJump: () => {},
  onCommentHover: () => {},
  onComposeAnchor: () => {},
  onFocusComment: () => {},
  onExitAnnotate: () => {},
  selection: null,
  onSelectionChange: () => {},
  onComposeSelection: () => {},
} as unknown as ArtifactPaneProps;

function Where() {
  const l = useLocation();
  return <output data-testid="at">{l.pathname + l.search}</output>;
}

function mount(over: Partial<ArtifactPaneProps> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[START]}>
        <Where />
        <ArtifactPane {...PROPS} {...over} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

function post(data: unknown) {
  act(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data,
        origin: artifactOrigin(ID, KB, SUFFIX),
      }),
    );
  });
}

const at = () => screen.getByTestId("at").textContent;

/// `null` stands for a browser without the API.
function setActivation(isActive: boolean | null) {
  Object.defineProperty(navigator, "userActivation", {
    configurable: true,
    value: isActive === null ? undefined : { isActive, hasBeenActive: true },
  });
}

const openTwo = { kind: "open-artifact", kb: KB, id: "ba9876543210", path: "pm/two.html" };
const linkTwo = () => ({
  kind: "kb:link-open",
  href: `${window.location.origin}/a/docs/pm/two.html`,
});

const bad: [string, Record<string, unknown>][] = [
  ["open-artifact with an object kb", { ...openTwo, kb: { a: 1 } }],
  ["open-artifact with an object path", { ...openTwo, path: { a: 1 } }],
  ["open-artifact with an object sec", { ...openTwo, sec: { a: 1 } }],
  ["kb:link-open with an object href", { kind: "kb:link-open", href: { a: 1 } }],
  ["pm:page with an object label", { kind: "pm:page", label: { a: 1 }, src: "/two.html" }],
  ["pm:page with an object src", { kind: "pm:page", label: "two.html", src: { a: 1 } }],
];

const onError = vi.fn();
beforeEach(() => {
  vi.spyOn(console, "warn").mockImplementation(() => {});
  setActivation(true);
  window.addEventListener("error", onError);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  window.removeEventListener("error", onError);
  Reflect.deleteProperty(navigator, "userActivation");
});

describe("ArtifactPane ignores fields of the wrong type", () => {
  it.each(bad)("%s", (_name, msg) => {
    const { container } = mount();
    post(msg);
    expect(at()).toBe(START);
    expect(container.querySelector(".pages")).toBeNull();
    expect(container.querySelector("iframe")).not.toBeNull();
    expect(onError).not.toHaveBeenCalled();
  });

  it("a table of contents with a bad item keeps the last good one", () => {
    mount();
    post({ kind: "kb:toc", toc: [{ id: "a", text: "Alpha", level: 1 }] });
    post({ kind: "kb:section", id: "a" });
    expect(screen.getByTestId("folio-section").textContent).toBe("Alpha");
    post({ kind: "kb:toc", toc: [{ id: "a", text: { a: 1 }, level: 1 }] });
    post({ kind: "kb:toc", toc: [null] });
    expect(screen.getByTestId("folio-section").textContent).toBe("Alpha");
    expect(onError).not.toHaveBeenCalled();
  });

  it("a well-formed pm:page still lists the page and moves ?p=, without a gesture", () => {
    setActivation(false);
    const { container } = mount();
    post({ kind: "pm:page", label: "two.html", src: "/two.html" });
    expect(container.querySelector(".pages")!.textContent).toBe("two.html");
    expect(at()).toBe(`${START}?p=two.html`);
  });

  it("a path with dot segments cannot leave /a/", () => {
    mount();
    post({ ...openTwo, path: "../../settings" });
    post({ ...openTwo, kb: "..", path: "settings" });
    expect(at()).toBe(START);
  });
});

describe("ArtifactPane opens another artifact only after a gesture", () => {
  const messages: [string, () => Record<string, unknown>][] = [
    ["open-artifact", () => openTwo],
    ["kb:link-open", linkTwo],
  ];

  it.each(messages)("%s is ignored when nobody has just acted", (_name, msg) => {
    setActivation(false);
    mount();
    post(msg());
    expect(at()).toBe(START);
  });

  it.each(messages)("%s is honoured after a click", (_name, msg) => {
    mount();
    post(msg());
    expect(at()).toBe("/a/docs/pm/two.html");
  });

  it.each(messages)("%s is honoured in a browser without the API", (_name, msg) => {
    setActivation(null);
    mount();
    post(msg());
    expect(at()).toBe("/a/docs/pm/two.html");
  });

  it("open-artifact keeps its section", () => {
    mount();
    post({ ...openTwo, sec: "why%20now" });
    expect(at()).toBe("/a/docs/pm/two.html?sec=why%20now");
  });

  it("a clicked link still opens when the next page loads after the gesture has expired", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    mount();
    // The runtime reports the scroll position in the click handler itself.
    post({ kind: "kb:scroll", y: 40, max: 900 });
    setActivation(false);
    vi.setSystemTime(Date.now() + 8_000);
    post(openTwo);
    expect(at()).toBe("/a/docs/pm/two.html");
    // One click opens one document.
    post({ ...openTwo, path: "pm/three.html" });
    expect(at()).toBe("/a/docs/pm/two.html");
  });

  it("a scroll report without a gesture, or one too old, does not open anything", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    setActivation(false);
    mount();
    post({ kind: "kb:scroll", y: 40, max: 900 });
    post(openTwo);
    expect(at()).toBe(START);
    setActivation(true);
    post({ kind: "kb:scroll", y: 50, max: 900 });
    setActivation(false);
    vi.setSystemTime(Date.now() + 10_001);
    post(openTwo);
    expect(at()).toBe(START);
  });

  it("a forwarded key needs a gesture too", () => {
    mount();
    const keys: string[] = [];
    const onKey = (e: KeyboardEvent) => keys.push(e.key);
    window.addEventListener("keydown", onKey);
    try {
      setActivation(false);
      post({ kind: "kb:key", key: "]" });
      post({ kind: "kb:key", key: "r" });
      expect(keys).toEqual([]);
      expect(toggleReading).not.toHaveBeenCalled();
      setActivation(true);
      post({ kind: "kb:key", key: "]" });
      post({ kind: "kb:key", key: "r" });
      expect(keys).toEqual(["]"]);
      expect(toggleReading).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("keydown", onKey);
    }
  });
});

describe("ArtifactPane offers a refused open", () => {
  const ask = () => screen.queryByTestId("open-ask");
  const idHref = `${window.location.protocol}//docs--ba9876543210${SUFFIX}/`;

  beforeEach(() => setActivation(false));

  it.each([
    ["open-artifact", () => ({ ...openTwo, sec: "why" }), "/a/docs/pm/two.html?sec=why"],
    ["kb:link-open", linkTwo, "/a/docs/pm/two.html"],
  ] as [string, () => Record<string, unknown>, string][])(
    "%s shows a notice whose button opens the document",
    (_name, msg, target) => {
      mount();
      post(msg());
      expect(at()).toBe(START);
      expect(ask()!.textContent).toContain("This page wants to open pm/two.html.");
      fireEvent.click(screen.getByRole("button", { name: "Open" }));
      expect(at()).toBe(target);
      expect(ask()).toBeNull();
    },
  );

  it("names the other kb, and shows the path as text", () => {
    const { container } = mount();
    post({ ...openTwo, kb: "notes", path: "<i>x</i>.html" });
    expect(ask()!.textContent).toContain("open notes/<i>x</i>.html.");
    expect(container.querySelector("i")).toBeNull();
  });

  it("a newer request replaces the older one", () => {
    mount();
    post(openTwo);
    post({ ...openTwo, path: "pm/three.html" });
    expect(screen.getAllByTestId("open-ask")).toHaveLength(1);
    expect(ask()!.textContent).toContain("pm/three.html");
  });

  it("goes away on Dismiss and on any navigation", () => {
    mount();
    post(openTwo);
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(ask()).toBeNull();
    post(openTwo);
    expect(ask()).not.toBeNull();
    post({ kind: "pm:page", label: "two.html", src: "/two.html" });
    expect(at()).toBe(`${START}?p=two.html`);
    expect(ask()).toBeNull();
  });

  it("shows nothing when the request was honoured", () => {
    setActivation(true);
    mount();
    post(openTwo);
    expect(ask()).toBeNull();
  });

  it.each([
    ...bad,
    ["a path with dot segments", { ...openTwo, path: "../../settings" }],
    ["a link outside kb", { kind: "kb:link-open", href: "https://e.example/" }],
  ] as [string, Record<string, unknown>][])("shows nothing for %s", (_name, msg) => {
    mount();
    post(msg);
    expect(ask()).toBeNull();
    expect(at()).toBe(START);
  });

  it("resolves a link that carries only an id to its path first", async () => {
    lookupById.mockResolvedValue({ kb: KB, doc: { source_relative: "pm/two.html" } });
    mount();
    post({ kind: "kb:link-open", href: idHref });
    expect((await screen.findByTestId("open-ask")).textContent).toContain("pm/two.html");
    expect(at()).toBe(START);
  });

  it("an id lookup that lands late does not replace a newer request", async () => {
    let land: (v: unknown) => void = () => {};
    lookupById.mockReturnValue(new Promise((r) => (land = r)));
    mount();
    post({ kind: "kb:link-open", href: idHref });
    post({ ...openTwo, path: "pm/three.html" });
    await act(async () => {
      land({ kb: KB, doc: { source_relative: "pm/two.html" } });
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(lookupById).toHaveBeenCalledTimes(1);
    expect(ask()!.textContent).toContain("pm/three.html");
  });
});

describe("ArtifactPane continues where the reader stopped", () => {
  const toc = {
    kind: "kb:toc",
    toc: [
      { id: "one", text: "One", level: 2 },
      { id: "two", text: "Two", level: 2 },
      { id: "three", text: "Three", level: 2 },
    ],
  };
  const place = { section_id: "two", pct: 40, max_pct: 60, state: "in_progress" };
  const offer = () => screen.queryByTestId("resumed");

  beforeEach(() => {
    visit.scroll_y = 0;
    visit.place = place;
  });
  afterEach(() => {
    visit.scroll_y = 0;
    visit.place = undefined;
    visit.place_moved = false;
  });

  /// Mounts with the open response landed; `sent` lists what went to the frame.
  async function open(over: Partial<ArtifactPaneProps> = {}) {
    const { container } = mount(over);
    const win = container.querySelector("iframe")!.contentWindow as Window;
    const spy = vi.spyOn(win, "postMessage").mockImplementation(() => {});
    await act(async () => {});
    return {
      sent: () => spy.mock.calls.map((c) => c[0] as unknown as Record<string, unknown>),
    };
  }

  it("jumps to the section, offers the start once the page moved, and goes back there", async () => {
    const f = await open();
    post(toc);
    expect(f.sent()).toEqual([{ kind: "kb:scroll-to-id", id: "two", resume: true }]);
    expect(offer()).toBeNull();
    post({ kind: "kb:resumed", id: "two" });
    expect(offer()!.textContent).toContain("Two");
    fireEvent.click(screen.getByRole("button", { name: "From the start" }));
    expect(f.sent().at(-1)).toEqual({ kind: "kb:scroll-to", y: 0 });
    expect(offer()).toBeNull();
    // The headings come again with the load event; the reader stays put.
    post(toc);
    expect(f.sent()).toHaveLength(2);
  });

  it("works when the open response lands after the headings", async () => {
    const { container } = mount();
    const win = container.querySelector("iframe")!.contentWindow as Window;
    const spy = vi.spyOn(win, "postMessage").mockImplementation(() => {});
    post(toc);
    expect(spy).not.toHaveBeenCalled();
    await act(async () => {});
    expect(spy).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["a section link", {}, { sec: "three" }],
    ["a return along the reading flow", {}, { flowSeedY: 0 }],
    ["a scroll offset to restore", { scroll_y: 300 }, {}],
    ["a section that no longer exists", { place: { ...place, section_id: "gone" } }, {}],
    [
      "a document read to its last section",
      { place: { ...place, section_id: "three", max_pct: 100, state: "read" } },
      {},
    ],
  ] as [string, Partial<typeof visit>, Partial<ArtifactPaneProps>][])(
    "leaves the page alone for %s",
    async (_name, response, over) => {
      Object.assign(visit, response);
      const f = await open(over);
      post(toc);
      expect(f.sent().filter((m) => m.resume)).toEqual([]);
    },
  );

  it("20 % here, 50 % on the e-reader, back here: it opens at 50 %", async () => {
    // First visit: the place is in One, the page is scrolled there.
    visit.place = { ...place, section_id: "one", pct: 20 };
    const qc = new QueryClient();
    const tree = (over: Partial<ArtifactPaneProps>) => (
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[START]}>
          <ArtifactPane {...PROPS} {...over} />
        </MemoryRouter>
      </QueryClientProvider>
    );
    const { container, rerender } = render(tree({}));
    await act(async () => {});
    post(toc);
    post({ kind: "kb:scroll", y: 200, max: 1000 });
    // Another document in the same pane; meanwhile the e-reader reads on.
    rerender(tree({ id: "ba9876543210", relPath: "pm/two.html" }));
    await act(async () => {});
    visit.place = { ...place, section_id: "two", pct: 50 };
    visit.place_moved = true;
    // Back along the link: this tab still remembers offset 200, and the frame
    // announces itself before the daemon has answered.
    rerender(tree({ flowSeedY: 200 }));
    const win = container.querySelector("iframe")!.contentWindow as Window;
    const spy = vi.spyOn(win, "postMessage").mockImplementation(() => {});
    post({ kind: "kb-probe", check: "localStorage", ok: true });
    post(toc);
    await act(async () => {});
    post({ kind: "kb-probe", check: "localStorage", ok: true });
    const jumps = spy.mock.calls
      .map((c) => c[0] as unknown as Record<string, unknown>)
      .filter((m) => String(m.kind).startsWith("kb:scroll-to"));
    expect(jumps).toEqual([{ kind: "kb:scroll-to-id", id: "two", resume: true }]);
  });

  it("without any reading elsewhere, a return keeps its exact offset", async () => {
    const { container } = mount({ flowSeedY: 200 });
    const win = container.querySelector("iframe")!.contentWindow as Window;
    const spy = vi.spyOn(win, "postMessage").mockImplementation(() => {});
    post({ kind: "kb-probe", check: "localStorage", ok: true });
    expect(spy).not.toHaveBeenCalled();
    await act(async () => {});
    post(toc);
    expect(spy.mock.calls.map((c) => c[0])).toEqual([{ kind: "kb:scroll-to", y: 200 }]);
  });

  it("a reader who has scrolled is not pulled back", async () => {
    const f = await open();
    post({ kind: "kb:scroll", y: 40, max: 900 });
    post({ kind: "kb:scroll", y: 0, max: 900 });
    post(toc);
    expect(f.sent()).toEqual([]);
  });
});

describe("ArtifactPane passes on that the end was reached", () => {
  it("only when the frame says exactly so", async () => {
    mount();
    await act(async () => {});
    const beacon = { kind: "kb:reading", sections: [], active_ms: 9, last_section: null };
    for (const reached_end of [undefined, "yes", true]) {
      recordReading.mockClear();
      post({ ...beacon, reached_end });
      await act(async () => {});
      expect(recordReading.mock.calls[0].at(-1)).toBe(reached_end === true);
    }
  });
});

describe("ArtifactPane link peek", () => {
  it("shows the hover card without any gesture", () => {
    vi.useFakeTimers();
    setActivation(false);
    mount();
    post({
      kind: "kb:link-hover",
      href: `${window.location.origin}/a/docs/pm/two.html`,
      rect: { x: 10, y: 20, w: 30, h: 10 },
      text: "next",
    });
    act(() => {
      vi.advanceTimersByTime(400);
    });
    expect(screen.getByTestId("peek").textContent).toBe("pm/two.html");
    expect(at()).toBe(START);
  });
});
