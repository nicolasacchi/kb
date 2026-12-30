// @vitest-environment jsdom
// Every list that asks "where" offers corpora of documents only, whatever kind
// of corpus is on screen: a memory, a session and a stored file live elsewhere.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { ReactNode } from "react";
import type { RecallHit } from "../api/client";
import { setLastGalleryUrl } from "../lib/lastGalleryUrl";

const m = vi.hoisted(() => ({
  mobile: false,
  loaded: true,
  kbs: [
    { name: "memory-alpha", kind: "memory", memory_scope: "project", doc_count: 1 },
    { name: "notes", kind: "documents", memory_scope: null, doc_count: 2 },
    { name: "papers", kind: "documents", memory_scope: null, doc_count: 3 },
    { name: "sessions", kind: "sessions", memory_scope: null, doc_count: 4 },
    { name: "uploads", kind: "files", memory_scope: null, doc_count: 5 },
  ] as { name: string; kind: string; memory_scope: string | null; doc_count: number }[],
  create: vi.fn(async () => undefined),
}));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: m.loaded ? m.kbs : undefined }) }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => m.mobile }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: false }) }));
vi.mock("../hooks/useLists", () => ({
  useLists: () => ({
    lists: [],
    pinned: [],
    active: [],
    archived: [],
    loading: false,
    error: null,
    create: m.create,
    setPinned: m.create,
    setArchived: m.create,
    remove: m.create,
    refresh: () => {},
  }),
}));
vi.mock("../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/client")>()),
  fetchKbs: async () => m.kbs,
}));

import ListsRoute from "../routes/lists";
import CaptureSheet from "./CaptureSheet";
import MemoryLinkChips from "./MemoryLinkChips";
import MemoryPromoteModal from "./MemoryPromoteModal";

const ALL = m.kbs;
beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
});
beforeEach(() => {
  m.mobile = false;
  m.loaded = true;
  m.kbs = ALL;
  window.localStorage.clear();
  setLastGalleryUrl("/", null);
});
afterEach(cleanup);

const at = (url: string, node: ReactNode) => <MemoryRouter initialEntries={[url]}>{node}</MemoryRouter>;
const options = (s: HTMLSelectElement) => Array.from(s.options).map((o) => o.value);
const MEMORY = "/a/memory-alpha/x.html";

describe("Capture", () => {
  for (const mobile of [false, true]) {
    it(`offers documents only and starts on the last one used (${mobile ? "phone" : "computer"})`, () => {
      m.mobile = mobile;
      setLastGalleryUrl("/?kb=papers", "papers");
      render(at(MEMORY, <CaptureSheet onClose={() => {}} />));
      const select = screen.getByTestId("capture-kb") as HTMLSelectElement;
      expect(options(select)).toEqual(["notes", "papers"]);
      expect(select.value).toBe("papers");
      fireEvent.change(select, { target: { value: "notes" } });
      expect(select.value).toBe("notes");
    });
  }

  it("does not keep the memory on screen when it opened before the list arrived", () => {
    m.loaded = false;
    const view = render(at(MEMORY, <CaptureSheet onClose={() => {}} />));
    m.loaded = true;
    view.rerender(at(MEMORY, <CaptureSheet onClose={() => {}} />));
    expect((screen.getByTestId("capture-kb") as HTMLSelectElement).value).toBe("notes");
  });

  it("offers what there is when no corpus holds documents", () => {
    m.kbs = ALL.filter((k) => k.kind === "memory");
    render(at("/", <CaptureSheet onClose={() => {}} />));
    expect((screen.getByTestId("capture-kb") as HTMLSelectElement).value).toBe("memory-alpha");
  });
});

describe("a new reading list", () => {
  it("goes to a corpus of documents, the one in the address first", () => {
    render(at("/lists?kb=papers", <ListsRoute />));
    const select = screen.getByLabelText("kb for the new list") as HTMLSelectElement;
    expect(options(select)).toEqual(["notes", "papers"]);
    expect(select.value).toBe("papers");
  });

  it("asks nothing when only one corpus holds documents", () => {
    m.kbs = ALL.filter((k) => k.name !== "papers");
    render(at("/lists?kb=memory-alpha", <ListsRoute />));
    expect(screen.queryByLabelText("kb for the new list")).toBeNull();
  });
});

describe("a memory", () => {
  it("is promoted to a corpus of documents", async () => {
    render(
      at("/memory", <MemoryPromoteModal srcKb="memory-alpha" artifactId="i" title="t" onClose={() => {}} onPromoted={() => {}} />),
    );
    const select = screen.getByLabelText("Destination kb") as HTMLSelectElement;
    await waitFor(() => expect(options(select)).toEqual(["notes", "papers"]));
    expect(select.value).toBe("notes");
  });

  it("cannot be promoted when there is none, and the list says so", async () => {
    m.kbs = ALL.filter((k) => k.kind === "memory");
    render(
      at("/memory", <MemoryPromoteModal srcKb="memory-alpha" artifactId="i" title="t" onClose={() => {}} onPromoted={() => {}} />),
    );
    expect(await screen.findByText("No document corpus configured.")).toBeTruthy();
    expect((screen.getByRole("button", { name: /promote/ }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("is linked to corpora of documents", async () => {
    const hit = { kb: "memory-alpha", id: "i", title: "t", linked_kbs: [], global: false } as unknown as RecallHit;
    render(at("/memory", <MemoryLinkChips hit={hit} />));
    fireEvent.click(screen.getByTitle("edit kb links"));
    const row = await screen.findByText("notes");
    const list = row.closest(".kb-mem__links-list") as HTMLElement;
    expect(within(list).getAllByRole("checkbox")).toHaveLength(2);
    expect(within(list).getByText("papers")).toBeTruthy();
  });

  it("can still be unlinked from a corpus that is not offered for new links", async () => {
    const hit = { kb: "memory-alpha", id: "i", title: "t", linked_kbs: ["uploads"], global: false } as unknown as RecallHit;
    render(at("/memory", <MemoryLinkChips hit={hit} />));
    fireEvent.click(screen.getByTitle("edit kb links"));
    await screen.findByText("notes");
    const linked = screen.getByRole("checkbox", { name: "uploads" }) as HTMLInputElement;
    expect(linked.checked).toBe(true);
    fireEvent.click(linked);
    expect(linked.checked).toBe(false);
  });
});
