// @vitest-environment jsdom
//
// Only the open tab of the document's panel is on the page. What has to go on meanwhile goes on: the contents the
// frame sends once, the saving of tags, the drift of the cited code. And what the lists of each tab say while they
// wait, when there is nothing, and when they could not be asked.
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import PreviewInspector from "./PreviewInspector";
import { useInspectorTab } from "../hooks/useInspectorTab";
import { artifactOrigin, deriveArtifactHostSuffix } from "../lib/artifactHost";
import type { DocSummary } from "../api/client";
import { __resetToasts, peekToasts } from "../lib/toast";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const api = vi.hoisted(() => ({
  fetchAtlasEdges: vi.fn(),
  fetchCodeRefs: vi.fn(),
  fetchDoc: vi.fn(),
  fetchKbs: vi.fn(),
  fetchRecall: vi.fn(),
  fetchTags: vi.fn(),
  addMemoryLink: vi.fn(),
  updateArtifactMeta: vi.fn(),
}));
vi.mock("../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/client")>()),
  ...api,
}));
const lens = vi.hoisted(() => ({ fetchDocLens: vi.fn(), fetchDocLensScorecard: vi.fn() }));
vi.mock("../api/doclens", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/doclens")>()),
  ...lens,
}));

const doc = (id: string, more: Partial<DocSummary> = {}): DocSummary => ({
  id,
  title: `Doc ${id}`,
  path: `${id}.html`,
  folder: "",
  source_relative: `${id}.html`,
  ...more,
});
const DOC = doc("abc123def456", { tags: ["alpha", "beta"], kb_category: "design" });
const NO_REFS = { doc_id: DOC.id, never_scanned: false, extracted_at: 1, code_rev: null, ref_count: 0, ungrouped_count: 0, truncated: false, groups: [], refs: [] };
const ONE_REF = {
  ...NO_REFS,
  ref_count: 1,
  refs: [
    {
      ordinal: 0,
      group: null,
      kind: "path_line",
      raw: "src/a.rs:10",
      path_hint: "src/a.rs",
      line_start: 10,
      line_end: null,
      line_spans: null,
      symbol_container: null,
      symbol_member: null,
      context: "",
      context_tokens: [],
      declared: false,
    },
  ],
};
const links = (n: number) =>
  Array.from({ length: n }, (_, i) => ({ src: DOC.id, dst: `d${i}`, kind: "link", weight: 1 }));

type Props = Partial<React.ComponentProps<typeof PreviewInspector>>;
/** The route's part: it owns the document and takes the patches. */
let openDoc: (d: DocSummary) => void;
function Reader(props: Props) {
  const [shown, setShown] = useState(DOC);
  openDoc = setShown;
  return (
    <PreviewInspector
      kb="docs"
      doc={shown}
      onMetaChange={(patch) => setShown((d) => ({ ...d, ...patch }))}
      onComments={() => undefined}
      onVersions={() => undefined}
      onSwitchToInspect={() => undefined}
      {...props}
    />
  );
}
function mount(props: Props = {}, url = "/", page = <Reader {...props} />) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { container } = render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[url]}>
        {page}
      </MemoryRouter>
    </QueryClientProvider>,
  );
  const at = (sel: string) => container.querySelector<HTMLElement>(sel)!;
  return { container, at, tab: (id: string) => fireEvent.click(at(`[data-kb-itab="${id}"]`)) };
}
const EMPTY = "This document has no links yet.";

beforeEach(() => {
  localStorage.clear();
  __resetToasts();
  window.matchMedia = ((q: string) => ({
    matches: false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
  vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("offline"))));
  api.fetchAtlasEdges.mockResolvedValue([]);
  api.fetchCodeRefs.mockResolvedValue(NO_REFS);
  api.fetchDoc.mockImplementation(async (_kb: string, id: string) => doc(id));
  api.fetchKbs.mockResolvedValue([{ name: "docs", code_url: "https://code.example.test" }]);
  api.fetchRecall.mockResolvedValue({ hits: [] });
  api.fetchTags.mockResolvedValue([]);
  lens.fetchDocLensScorecard.mockResolvedValue({ doc_id: DOC.id, never_scanned: false, pinned_repo: null, repos: [] });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("what goes on while another tab is open", () => {
  it("the contents sent while Links was open are there on About", () => {
    const { container, tab } = mount({ asSheet: true, onMobileClose: () => undefined });
    tab("links");
    act(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          origin: artifactOrigin(DOC.id, "docs", deriveArtifactHostSuffix().suffix),
          data: { kind: "kb:toc", toc: [{ id: "a", text: "Alpha", level: 1 }, { id: "b", text: "Beta", level: 2 }] },
        }),
      );
    });
    tab("all");
    expect([...container.querySelectorAll(".kb-pinsp__toc-row")].map((r) => r.textContent)).toEqual(["Alpha", "Beta"]);
  });

  it("a tag that could not be saved marks About, and About says why", async () => {
    let refuse: (e: Error) => void = () => undefined;
    api.updateArtifactMeta.mockReturnValue(new Promise((_, no) => (refuse = no)));
    const { container, at, tab } = mount();
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    fireEvent.click(at('[aria-label="remove tag alpha"]'));
    tab("links");
    await act(async () => refuse(new Error("the file is read-only")));
    expect(at('[data-kb-itab="all"]').getAttribute("aria-label")).toBe("About, not saved");
    expect(at('[data-kb-itab="all"] .kb-panel__mark').getAttribute("data-tone")).toBe("err");
    tab("all");
    expect(at('[role="alert"]').textContent).toBe("the file is read-only");
    expect([...container.querySelectorAll(".kb-pinsp__tagchip-link")].map((a) => a.textContent)).toEqual(["alpha", "beta"]);
  });

  it("Undo pressed on another tab brings back that tag and leaves a later change alone", async () => {
    api.updateArtifactMeta.mockImplementation(async (_kb: string, _id: string, p: { tags: string[] }) => ({ tags: p.tags, kb_category: "design" }));
    const { at, tab } = mount();
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    fireEvent.click(at('[aria-label="remove tag alpha"]'));
    await waitFor(() => expect(peekToasts()).toHaveLength(1));
    act(() => openDoc({ ...DOC, tags: ["beta", "gamma"] }));
    tab("sessions");
    await act(async () => peekToasts()[0]!.action!.onClick());
    expect(api.updateArtifactMeta.mock.calls.at(-1)).toEqual(["docs", DOC.id, { tags: ["beta", "gamma", "alpha"] }]);
  });

  it("a citation that drifted marks Links while About is open", async () => {
    api.fetchCodeRefs.mockResolvedValue(ONE_REF);
    lens.fetchDocLens.mockResolvedValue({ counts: { drifted: 1, total: 1 }, resolved_unix: 1, refs: [] });
    const { at } = mount({}, "/?repo=app");
    await waitFor(() => expect(at('[data-kb-itab="links"]').getAttribute("aria-label")).toBe("Links, 1 code citation drifted"));
    expect(at('[data-kb-itab="all"]').getAttribute("aria-selected")).toBe("true");
  });

  it("the next document starts with its editor and its lists closed", async () => {
    api.fetchAtlasEdges.mockResolvedValue([...links(12), ...links(12).map((e) => ({ ...e, src: "ffffffffffff" }))]);
    const { container, at, tab } = mount();
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    expect(container.querySelector("input")).not.toBeNull();
    act(() => openDoc(doc("eeeeeeeeeeee")));
    expect(container.querySelector("input")).toBeNull();
    act(() => openDoc(DOC));
    tab("links");
    fireEvent.click(await screen.findByRole("button", { name: "Show 7 more links" }));
    expect(container.querySelectorAll(".kb-pinsp__nbr")).toHaveLength(12);
    act(() => openDoc(doc("ffffffffffff")));
    expect(container.querySelectorAll(".kb-pinsp__nbr")).toHaveLength(5);
  });
});

describe("the keyboard", () => {
  it("is on Done after a tag was removed, and stays in the field after one was added", async () => {
    let saved: (v: unknown) => void = () => undefined;
    api.updateArtifactMeta.mockImplementation(() => new Promise((r) => (saved = r)));
    const { at } = mount();
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    const cross = at('[aria-label="remove tag alpha"]');
    cross.focus();
    fireEvent.click(cross);
    expect(document.activeElement).toBe(at('[data-kb-act="edit-tags"]'));
    await act(async () => saved({ tags: ["beta"], kb_category: "design" }));

    const field = at('input[aria-label="add tag"]') as HTMLInputElement;
    field.focus();
    fireEvent.change(field, { target: { value: "gamma" } });
    fireEvent.keyDown(field, { key: "Enter" });
    // The save is on its way: nothing can be typed over it, and the field is still the one with the focus.
    expect(field.readOnly).toBe(true);
    expect(field.disabled).toBe(false);
    expect(document.activeElement).toBe(field);
    await act(async () => saved({ tags: ["beta", "gamma"], kb_category: "design" }));
    expect(field.readOnly).toBe(false);
  });

  it("goes to the open tab when a row of what happened opens Versions", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: unknown) => {
      if (!String(url).includes("/versions")) throw new Error("offline");
      const v = { ref: "r1", label: "First", short: "r1", source: "snapshot", ts_unix: 1_800_000_000 };
      return new Response(JSON.stringify({ mode: "snapshot", versions: [v] }), { status: 200, headers: { "Content-Type": "application/json" } });
    }));
    function Route() {
      const [open, setOpen] = useState(false);
      return <Reader panelMode={open ? "versions" : "inspect"} onVersions={() => setOpen(true)} panelSlot={<p>the versions</p>} />;
    }
    const { container, at, tab } = mount({}, "/", <Route />);
    tab("sessions");
    fireEvent.click(at('[data-testid="rail-story"] summary'));
    await waitFor(() => expect(container.querySelector('[data-kb-act="story-versions"]')).not.toBeNull());
    fireEvent.click(at('[data-kb-act="story-versions"]'));
    expect(screen.getByText("the versions")).toBeTruthy();
    expect(document.activeElement).toBe(at('[data-kb-act="dock-versions"]'));
  });

  it("goes to the first row when the way back to the file's folder is taken", () => {
    function Route() {
      const [cwd, setCwd] = useState("elsewhere");
      const file = { id: DOC.id, sourceRelative: DOC.source_relative, title: DOC.title, filename: "a.html", subPath: "a.html", folder: "", isCurrent: true, mtime: null, indexed: null };
      return <Reader folderCwd={cwd} onFolderCwd={setCwd} descendants={cwd === "" ? [file] : []} />;
    }
    const { at, tab } = mount({}, "/", <Route />);
    tab("folder");
    fireEvent.click(screen.getByRole("button", { name: "Back to this file's folder" }));
    expect(document.activeElement).toBe(at(".kb-pinsp__folder-row"));
  });
});

describe("Links", () => {
  it("comes to the front when the top bar's Code chip asks for it over the comments", () => {
    const onSwitchToInspect = vi.fn();
    let chip: (t: "links") => void = () => undefined;
    function Chip() {
      chip = useInspectorTab("detail").setTab;
      return null;
    }
    mount({}, "/", <><Chip /><Reader panelMode="comments" panelSlot={<p>comments</p>} onSwitchToInspect={onSwitchToInspect} /></>);
    // A choice made in another browser tab is not this one's.
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "kb:inspector-tab.detail" })));
    expect(onSwitchToInspect).not.toHaveBeenCalled();
    act(() => chip("links"));
    expect(onSwitchToInspect).toHaveBeenCalled();
  });

  it("says how many memories are related", async () => {
    const hit = (id: string) => ({ id, kb: "memory", title: `M ${id}`, source_relative: `${id}.md`, summary: null, linked_kbs: [], global: true, salience: 0.5, score: 0.1 });
    api.fetchRecall.mockResolvedValue({ hits: ["a", "b", "c"].map(hit) });
    const { tab } = mount();
    tab("links");
    await screen.findByText("M a");
    const title = screen.getByRole("heading", { name: "Related memories" });
    expect(title.parentElement!.querySelector(".kb-panel__meta")!.textContent).toBe("3");
  });

  it("reaches all of 12 links, and asks for no title of a row that is not shown", async () => {
    api.fetchAtlasEdges.mockResolvedValue(links(12));
    const { container, tab } = mount();
    tab("links");
    const more = await screen.findByRole("button", { name: "Show 7 more links" });
    expect(api.fetchDoc).toHaveBeenCalledTimes(5);
    fireEvent.click(more);
    await waitFor(() => expect(container.querySelectorAll(".kb-pinsp__nbr a")).toHaveLength(12));
  });

  it("asks for 20 titles at a time", async () => {
    api.fetchAtlasEdges.mockResolvedValue(links(200));
    const { tab } = mount();
    tab("links");
    fireEvent.click(await screen.findByRole("button", { name: "Show 20 more links" }));
    await waitFor(() => expect(api.fetchDoc).toHaveBeenCalledTimes(25));
  });

  it("says there are none only once that is known", async () => {
    let answer: (v: unknown) => void = () => undefined;
    api.fetchAtlasEdges.mockReturnValue(new Promise((r) => (answer = r)));
    const { tab } = mount();
    tab("links");
    await waitFor(() => expect(api.fetchCodeRefs).toHaveBeenCalled());
    expect(screen.queryByText(EMPTY)).toBeNull();
    await act(async () => answer([]));
    expect(await screen.findByText(EMPTY)).toBeTruthy();
  });

  it("does not say so after a failure, and asks again", async () => {
    api.fetchAtlasEdges.mockRejectedValueOnce(new Error("down"));
    const { at, tab } = mount();
    tab("links");
    expect(await screen.findByText("The links could not be loaded.")).toBeTruthy();
    expect(screen.queryByText(EMPTY)).toBeNull();
    fireEvent.click(at('.kb-pinsp__body [role="alert"] button'));
    expect(await screen.findByText(EMPTY)).toBeTruthy();
  });

  it("says when a memory could not be pinned", async () => {
    api.fetchRecall.mockResolvedValue({
      hits: [{ id: "m1", kb: "memory", title: "A memory", source_relative: "m1.md", summary: null, linked_kbs: [], global: true, salience: 0.5, score: 0.1 }],
    });
    api.addMemoryLink.mockRejectedValue(new Error("refused"));
    const { tab } = mount();
    tab("links");
    fireEvent.click(await screen.findByRole("button", { name: "Pin to docs" }));
    await waitFor(() => expect(peekToasts().map((t) => t.msg).join()).toContain("could not pin the memory: refused"));
  });
});

describe("Folder and Sessions", () => {
  it("say what to do for the second document, and when no session is known", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: unknown) => {
      if (!String(url).endsWith("/sessions")) throw new Error("offline");
      return new Response(JSON.stringify({ sessions: [] }), { status: 200, headers: { "Content-Type": "application/json" } });
    }));
    const { at, tab } = mount();
    tab("folder");
    expect(at(".kb-pinsp__body").textContent).toBe("Click the left document to browse its folder.");
    tab("sessions");
    expect(await screen.findByText("No session is known for this document.")).toBeTruthy();
  });

  it("of a session's record tell a wait, a failure and an unknown session from one that did nothing", async () => {
    const RECORD = doc("5e5510000000", { kb_category: "memory-session" });
    let refuse: (e: Error) => void = () => undefined;
    let ask = () => new Promise<Response>((_, no) => (refuse = no));
    vi.stubGlobal("fetch", vi.fn(async (url: unknown) => {
      if (!String(url).includes("/by-artifact/")) throw new Error("offline");
      return ask();
    }));
    const { container, tab } = mount({ doc: RECORD });
    tab("folder");
    expect(container.querySelector(".kb-loadrows")).not.toBeNull();
    expect(container.textContent).not.toContain("No commit");
    await act(async () => refuse(new Error("offline")));
    expect(await screen.findByText("The session could not be loaded.")).toBeTruthy();
    expect(container.textContent).not.toContain("No commit");
    tab("sessions");
    expect(screen.getByText("The session could not be loaded.")).toBeTruthy();

    ask = async () => new Response(JSON.stringify({ newest: false }), { status: 200, headers: { "Content-Type": "application/json" } });
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Nothing is known of this session yet.")).toBeTruthy();
  });

  it("have no main button, nor has Links", () => {
    const { container, tab } = mount({ folderCwd: "", onFolderCwd: () => undefined, descendants: [] });
    for (const id of ["links", "folder", "sessions"]) {
      tab(id);
      expect(container.querySelectorAll(".kb-panel__btn--main"), id).toHaveLength(0);
    }
  });
});
