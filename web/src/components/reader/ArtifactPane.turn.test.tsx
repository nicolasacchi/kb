// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

// TURNEND - the wiring, not a copy of it: a real ArtifactPane, its message
// pump and its iframe, with every collaborator that does I/O or heavy chrome
// stubbed. The question under test is only "does the `?turn=` jump get
// re-posted into an iframe that was REMOUNTED (reloadNonce bump, the
// artifact.indexed path), and only once per instance".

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
    toggle: () => {},
    onFrameLoad: () => {},
  }),
}));
vi.mock("../../api/history", () => ({
  recordOpen: () =>
    Promise.resolve({ visit_id: 1, scroll_y: 0, reading: null }),
  recordReading: () => Promise.resolve(),
  recordScroll: () => Promise.resolve(),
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
  FolioHeader: () => null,
  FolioColophon: () => null,
}));
vi.mock("./SessionContextCard", () => ({ default: () => null }));
vi.mock("./LiveTailPanel", () => ({ default: () => null }));
vi.mock("../AnnotatorBridge", () => ({ default: () => null }));
vi.mock("../SelectionActions", () => ({ default: () => null }));
vi.mock("../ErrataSheet", () => ({ default: () => null }));
vi.mock("./AsOfBar", () => ({ default: () => null }));
vi.mock("../PeekCard", () => ({ default: () => null }));

import ArtifactPane, { type ArtifactPaneProps } from "./ArtifactPane";
import { artifactOrigin } from "../../lib/artifactHost";

const KB = "mem";
const ID = "0123456789ab";
const SUFFIX = ".artifacts.localhost";

function props(over: Partial<ArtifactPaneProps>): ArtifactPaneProps {
  return {
    kb: KB,
    relPath: "session.html",
    sec: null,
    turn: "end",
    focused: true,
    isPrimary: true,
    doc: {
      title: "Session",
      folder: "",
      source_relative: "session.html",
      kb_category: "memory-session",
    },
    id: ID,
    error: null,
    hostSuffix: SUFFIX,
    removed: false,
    reloadNonce: 0,
    summary: null,
    immersive: false,
    onSetImmersive: () => {},
    folio: false,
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
    ...over,
  } as unknown as ArtifactPaneProps;
}

const qc = new QueryClient();
function tree(p: ArtifactPaneProps) {
  return (
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/a/mem/session.html"]}>
        <ArtifactPane {...p} />
      </MemoryRouter>
    </QueryClientProvider>
  );
}

// Spy on the CURRENT iframe's window; returns the recorded jump posts.
function spyFrame(container: HTMLElement) {
  const iframe = container.querySelector("iframe") as HTMLIFrameElement;
  const win = iframe.contentWindow as Window;
  const spy = vi.spyOn(win, "postMessage").mockImplementation(() => {});
  return {
    iframe,
    jumps: () =>
      spy.mock.calls.filter(
        (c) => (c[0] as { kind?: string }).kind === "kb:scroll-to-id",
      ),
  };
}

function probe() {
  act(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data: { kind: "kb-probe", check: "runtime", ok: true },
        origin: artifactOrigin(ID, KB, SUFFIX),
      }),
    );
  });
}

beforeEach(() => {
  vi.spyOn(console, "warn").mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("ArtifactPane ?turn= deep link (TURNEND)", () => {
  it("jumps once per iframe instance and again after a reloadNonce remount", () => {
    const { container, rerender } = render(tree(props({ reloadNonce: 0 })));
    const first = spyFrame(container);
    probe();
    probe(); // the probe fires once per `check`; the same instance jumps once
    expect(first.jumps()).toHaveLength(1);
    expect(first.jumps()[0][0]).toMatchObject({
      kind: "kb:scroll-to-id",
      id: "ses-outcome",
    });
    expect(first.jumps()[0][1]).toBe(artifactOrigin(ID, KB, SUFFIX));

    // artifact.indexed: the iframe is replaced (new key) and starts at 0.
    rerender(tree(props({ reloadNonce: 1 })));
    const second = spyFrame(container);
    expect(second.iframe).not.toBe(first.iframe);
    probe();
    probe();
    expect(second.jumps()).toHaveLength(1);
    expect(second.jumps()[0][0]).toMatchObject({ id: "ses-outcome" });
  });

  it("after a scroll beacon a remount resumes instead of jumping back to the turn", () => {
    const { container, rerender } = render(tree(props({ reloadNonce: 0 })));
    const first = spyFrame(container);
    probe();
    expect(first.jumps()).toHaveLength(1);
    // The runtime's debounced beacon (the jump's own, or the reader's later scroll).
    act(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { kind: "kb:scroll", y: 900, max: 1200 },
          origin: artifactOrigin(ID, KB, SUFFIX),
        }),
      );
    });
    rerender(tree(props({ reloadNonce: 1 })));
    const second = spyFrame(container);
    expect(second.iframe).not.toBe(first.iframe);
    probe();
    probe();
    expect(second.jumps()).toHaveLength(0);
  });

  it("never jumps without ?turn=, remount or not", () => {
    const { container, rerender } = render(
      tree(props({ turn: null, reloadNonce: 0 })),
    );
    const first = spyFrame(container);
    probe();
    rerender(tree(props({ turn: null, reloadNonce: 1 })));
    const second = spyFrame(container);
    probe();
    expect(first.jumps()).toHaveLength(0);
    expect(second.jumps()).toHaveLength(0);
  });
});

describe("ArtifactPane goes to a section it is asked for again", () => {
  it("jumps twice to the same section, and not on any other render", () => {
    const at = (secAgain: number) => tree(props({ turn: null, sec: "two", secAgain }));
    const { container, rerender } = render(at(0));
    const f = spyFrame(container);
    rerender(at(1));
    expect(f.jumps().map((c) => c[0])).toEqual([{ kind: "kb:scroll-to-id", id: "two", flash: true }]);
    rerender(at(1));
    expect(f.jumps()).toHaveLength(1);
    rerender(at(2));
    expect(f.jumps()).toHaveLength(2);
  });
});
