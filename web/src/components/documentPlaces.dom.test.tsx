// @vitest-environment jsdom
// Every list that asks "where" offers corpora of documents only, whatever kind
// of corpus is on screen: a memory, a session and a stored file live elsewhere.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ReactNode } from "react";
import type { RecallHit } from "../api/client";
import { setLastGalleryUrl } from "../lib/lastGalleryUrl";
import { forgetProjectHere, getProjectHere, setProjectHere } from "../lib/projectHere";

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
  links: [] as string[],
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
  fetchMemoryLinks: async () => ({ global: false, linked_kbs: m.links }),
}));

import ListsRoute from "../routes/lists";
import CaptureSheet from "./CaptureSheet";
import MemoryPromoteModal from "./MemoryPromoteModal";
import { MemoryLinksDialog } from "./memory/MemoryDialogs";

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
  m.links = [];
  window.localStorage.clear();
  setLastGalleryUrl("/", null);
  forgetProjectHere();
});
afterEach(cleanup);

const at = (url: string, node: ReactNode) => <MemoryRouter initialEntries={[url]}>{node}</MemoryRouter>;
const linksOf = () => {
  const hit = { kb: "memory-alpha", id: "i", title: "t" } as unknown as RecallHit;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const dialog = <MemoryLinksDialog hit={hit} onChanged={() => {}} onClose={() => {}} />;
  return render(at("/memory", <QueryClientProvider client={client}>{dialog}</QueryClientProvider>));
};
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

const seen = (kb: string, over = {}) => ({ kb, readers: false, guests: false, public_repo: false, ...over });
const atProject = (over = {}) =>
  setProjectHere({ ...getProjectHere(), place: "terminal:t1", onPage: true, project: "garden", label: "garden", corpora: ["papers"], ...over });
const groupsOf = (s: HTMLElement) => Array.from(s.querySelectorAll("optgroup")).map((g) => g.label);

describe("Capture at a project", () => {
  for (const mobile of [false, true]) {
    it(`offers the project's corpus first and says so (${mobile ? "phone" : "computer"})`, () => {
      m.mobile = mobile;
      atProject();
      render(at("/terminals/t1", <CaptureSheet onClose={() => {}} />));
      const select = screen.getByTestId("capture-kb") as HTMLSelectElement;
      expect(groupsOf(select)).toEqual(["This project: garden", "Others"]);
      expect(options(select)).toEqual(["papers", "notes"]);
      expect(select.value).toBe("papers");
      expect(screen.getByTestId("save-in-note").textContent).toBe("Belongs to garden.");
    });
  }

  it("does not start on one that is seen outside, and says it when it is picked", () => {
    atProject({ outside: [seen("papers", { public_repo: true })] });
    render(at("/terminals/t1", <CaptureSheet onClose={() => {}} />));
    const select = screen.getByTestId("capture-kb") as HTMLSelectElement;
    expect(select.value).toBe("notes");
    expect(select.options[0].text).toBe("papers (public)");
    fireEvent.change(select, { target: { value: "papers" } });
    expect(screen.getByTestId("save-in-note").textContent).toBe("Belongs to garden. It is in a public repository.");
  });

  it("does not change where a text goes when the answer comes after it was opened", () => {
    render(at("/terminals/t1", <CaptureSheet onClose={() => {}} />));
    const select = screen.getByTestId("capture-kb") as HTMLSelectElement;
    expect(select.value).toBe("notes");
    act(() => atProject());
    expect(groupsOf(select)).toEqual(["This project: garden", "Others"]);
    expect(select.value).toBe("notes");
  });

  it("starts on the corpus in the address, and away from the project on the one used last", () => {
    atProject();
    const first = render(at("/terminals/t1?kb=notes", <CaptureSheet onClose={() => {}} />));
    expect((screen.getByTestId("capture-kb") as HTMLSelectElement).value).toBe("notes");
    first.unmount();
    atProject({ onPage: false });
    render(at("/", <CaptureSheet onClose={() => {}} />));
    expect((screen.getByTestId("capture-kb") as HTMLSelectElement).value).toBe("notes");
  });
});

describe("a new reading list", () => {
  it("goes to a corpus of documents, the one in the address first", () => {
    render(at("/lists?kb=papers", <ListsRoute />));
    fireEvent.click(screen.getByRole("button", { name: "New list" }));
    const select = screen.getByLabelText("kb for the new list") as HTMLSelectElement;
    expect(options(select)).toEqual(["notes", "papers"]);
    expect(select.value).toBe("papers");
  });

  it("offers the corpora of the project first and marks what is seen outside", () => {
    atProject({ onPage: false, outside: [seen("papers", { guests: true })] });
    render(at("/lists", <ListsRoute />));
    fireEvent.click(screen.getByRole("button", { name: "New list" }));
    const select = screen.getByLabelText("kb for the new list") as HTMLSelectElement;
    expect(groupsOf(select)).toEqual(["This project: garden", "Others"]);
    expect(select.options[0].text).toBe("papers (open outside)");
    expect(select.value).toBe("notes");
  });

  it("asks nothing when only one corpus holds documents", () => {
    m.kbs = ALL.filter((k) => k.name !== "papers");
    render(at("/lists?kb=memory-alpha", <ListsRoute />));
    fireEvent.click(screen.getByRole("button", { name: "New list" }));
    expect(screen.getByLabelText("new list title")).toBeTruthy();
    expect(screen.queryByLabelText("kb for the new list")).toBeNull();
  });
});

describe("a memory", () => {
  it("is not promoted to a place seen outside without a word", async () => {
    atProject({ onPage: false, outside: [seen("notes", { readers: true })] });
    render(
      at("/memory", <MemoryPromoteModal srcKb="memory-alpha" artifactId="i" title="t" onClose={() => {}} onPromoted={() => {}} />),
    );
    const select = screen.getByLabelText("Destination kb") as HTMLSelectElement;
    await waitFor(() => expect(options(select)).toEqual(["papers", "notes"]));
    expect(select.value).toBe("notes");
    expect(select.options[1].text).toBe("notes (2) (open outside)");
    expect(screen.getByTestId("save-in-note").textContent).toBe("Reader links can show it to others.");
  });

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
    linksOf();
    const only = screen.getByLabelText("Only these projects") as HTMLInputElement;
    await waitFor(() => expect(only.disabled).toBe(false));
    fireEvent.click(only);
    const list = screen.getByRole("group", { name: "projects", hidden: true });
    expect(within(list).getAllByRole("checkbox", { hidden: true })).toHaveLength(2);
    expect(within(list).getByText("papers")).toBeTruthy();
  });

  it("can still be unlinked from a corpus that is not offered for new links", async () => {
    m.links = ["uploads"];
    linksOf();
    const linked = (await screen.findByLabelText("uploads")) as HTMLInputElement;
    expect(linked.checked).toBe(true);
    fireEvent.click(linked);
    expect(linked.checked).toBe(false);
  });
});
