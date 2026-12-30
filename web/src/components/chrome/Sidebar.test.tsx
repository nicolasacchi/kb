// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

// The Sidebar reads through the shared TanStack hooks (DK-LIB-A), so the test mocks the FETCHERS and mounts a real
// QueryClient: what it pins is the rendered rail and which kb each fetch was made for.
const api = vi.hoisted(() => ({
  tags: [] as { name: string; count: number; color_seed: number }[],
  tagCalls: [] as string[],
  folderCalls: [] as string[],
  facetCalls: [] as string[],
}));
vi.mock("../../api/client", () => ({
  isAbortError: () => false,
  fetchKbs: async () => [
    { name: "canon", doc_count: 3, memory_scope: false },
    { name: "other", doc_count: 1, memory_scope: false },
    { name: "sessions", doc_count: 1, memory_scope: null, kind: "sessions" },
  ],
  fetchTags: async (kb: string) => {
    api.tagCalls.push(kb);
    return api.tags;
  },
  fetchFolders: async (kb: string) => {
    api.folderCalls.push(kb);
    return { folders: [{ path: "pm", count: 2, children: [{ path: "pm/sub", count: 1, children: [] }] }] };
  },
  fetchFacets: async (kb: string) => {
    api.facetCalls.push(kb);
    return {
      categories: [
        { value: "note", count: 5 },
        { value: "report", count: 4 },
      ],
    };
  },
}));

import Sidebar from "./Sidebar";

beforeEach(() => {
  localStorage.clear();
  api.tags = [{ name: "pm", count: 5, color_seed: 10 }];
  api.tagCalls.length = 0;
  api.folderCalls.length = 0;
  api.facetCalls.length = 0;
});
afterEach(cleanup);

function Where() {
  const loc = useLocation();
  return <output data-testid="where">{loc.search}</output>;
}

function mount(url = "/?kb=canon") {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[url]}>
        <Sidebar />
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const head = (title: string) =>
  Array.from(document.querySelectorAll<HTMLButtonElement>(".kb-disclosure__head")).find(
    (b) => b.querySelector(".kb-disclosure__title")?.textContent === title,
  )!;

describe("Sidebar's way to the memories of a corpus", () => {
  it("is offered for a corpus of documents, not for one that holds sessions", async () => {
    mount();
    await waitFor(() => expect(document.querySelector(".kb-side__memlink")?.getAttribute("href")).toBe("/memory?kb=canon"));
    cleanup();
    mount("/?kb=sessions");
    await waitFor(() => expect(document.querySelector(".kb-side__foot")?.textContent).toContain("1 artifacts"));
    expect(document.querySelector(".kb-side__memlink")).toBeNull();
  });
});

describe("Sidebar before its lists are here", () => {
  it("keeps their room instead of claiming there are none", async () => {
    api.tags = [];
    mount();
    expect(document.body.textContent).not.toContain("no tags yet");
    expect(document.querySelectorAll(".kb-loadrows__row").length).toBeGreaterThan(0);
    // Once the daemon said so, it is said.
    await waitFor(() => expect(document.body.textContent).toContain("no tags yet"));
  });
});

describe("Sidebar facet rows", () => {
  it("category rows have the same dot / name / count structure as tag rows, with the full value as the name", async () => {
    mount();
    await waitFor(() => {
      expect(document.querySelectorAll(".kb-side__row").length).toBe(3);
    });
    const rows = Array.from(document.querySelectorAll(".kb-side__row"));
    const shape = (r: Element) => Array.from(r.children).map((c) => c.className.split(" ")[0]);
    const tagRow = rows[0];
    const catRows = rows.slice(1);
    expect(shape(tagRow)).toEqual(["kb-side__dot", "kb-side__name", "kb-side__ct"]);
    for (const r of catRows) expect(shape(r)).toEqual(shape(tagRow));
    expect(catRows.map((r) => r.querySelector(".kb-side__name")?.textContent)).toEqual(["note", "report"]);
  });
});

describe("Sidebar sections (DK-LIB-A)", () => {
  it("Tags and Folders open, the other sections closed, each with a count badge where it has one", async () => {
    mount();
    await waitFor(() => expect(head("Category")).toBeDefined());
    const open = (t: string) => head(t).getAttribute("aria-expanded");
    expect(["Tags", "Folders"].map(open)).toEqual(["true", "true"]);
    expect(["Category", "Capabilities", "Index", "Date", "Reading", "Memory"].map(open)).toEqual([
      "false",
      "false",
      "false",
      "false",
      "false",
      "false",
    ]);
    await waitFor(() => expect(head("Tags").querySelector(".kb-disclosure__count")?.textContent).toBe("1"));
    // Folders counts every node (a parent and its child), Category its buckets
    await waitFor(() => expect(head("Folders").querySelector(".kb-disclosure__count")?.textContent).toBe("2"));
    expect(head("Category").querySelector(".kb-disclosure__count")?.textContent).toBe("2");
  });

  it("remembers a section's state across a remount (browser-local, per section)", async () => {
    const first = mount();
    await waitFor(() => expect(head("Capabilities")).toBeDefined());
    fireEvent.click(head("Capabilities"));
    expect(head("Capabilities").getAttribute("aria-expanded")).toBe("true");
    expect(localStorage.getItem("kb:rail:capabilities")).toBe("1");
    first.unmount();
    mount();
    await waitFor(() => expect(head("Capabilities")).toBeDefined());
    expect(head("Capabilities").getAttribute("aria-expanded")).toBe("true");
    expect(head("Date").getAttribute("aria-expanded")).toBe("false");
  });

  it("a closed section badges its active filter so it is never invisible", async () => {
    mount("/?kb=canon&caps=svg,code&since=7d");
    await waitFor(() => expect(head("Capabilities")).toBeDefined());
    expect(head("Capabilities").querySelector(".kb-disclosure__count")?.textContent).toBe("2");
    expect(head("Date").querySelector(".kb-disclosure__count")?.textContent).toBe("1");
  });

  it("caps the tag list at 12 behind an 'N more' button; an active tag past the cap stays visible", async () => {
    api.tags = Array.from({ length: 15 }, (_, i) => ({ name: `t${String(i).padStart(2, "0")}`, count: 15 - i, color_seed: i }));
    mount("/?kb=canon&tags=t14");
    const tagRows = () =>
      Array.from(document.querySelectorAll(".kb-side__row")).filter((r) => /^t\d\d$/.test(r.querySelector(".kb-side__name")?.textContent ?? ""));
    await waitFor(() => expect(tagRows().length).toBe(13));
    expect(tagRows().map((r) => r.querySelector(".kb-side__name")?.textContent)).toContain("t14");
    const more = document.querySelector<HTMLButtonElement>(".kb-side__more")!;
    expect(more.textContent).toBe("2 more");
    fireEvent.click(more);
    expect(tagRows().length).toBe(15);
    expect(document.querySelector(".kb-side__more")).toBeNull();
  });

  it("makes every fetch for the ACTIVE kb through the shared hooks (?kb= wins over the first kb)", async () => {
    mount("/?kb=other");
    await waitFor(() => expect(api.facetCalls).toEqual(["other"]));
    expect(api.tagCalls).toEqual(["other"]);
    expect(api.folderCalls).toEqual(["other"]);
  });

  it("with no ?kb= the active kb is the first one, as everywhere else", async () => {
    mount("/");
    await waitFor(() => expect(api.tagCalls).toEqual(["canon"]));
  });

  it("keeps no fetch plumbing of its own: no local fetchers, AbortControllers or setState copies of server data", () => {
    const src = (
      import.meta.glob("/src/components/chrome/Sidebar.tsx", { query: "?raw", import: "default", eager: true }) as Record<string, string>
    )["/src/components/chrome/Sidebar.tsx"]!;
    expect(src.length).toBeGreaterThan(0);
    for (const banned of ["fetchKbs", "fetchTags", "fetchFolders", "fetchFacets", "AbortController", "useEffect", "setKbs", "setTags", "setFolders", "setCategories"]) {
      expect(src, banned).not.toContain(banned);
    }
    for (const hook of ["useKbs", "useTags", "useFolders", "useFacets", "useActiveKb"]) expect(src).toContain(hook);
  });
});

// OL IDEA2 — the Library's "changed since visit" Reading chip.
describe("Sidebar Reading filter: changed since visit", () => {
  it("the chip sets read=changed, is pressed when active, and explains agent reads don't count", async () => {
    const { getByText, getByTestId } = mount();
    const chip = getByText("changed since visit") as HTMLButtonElement;
    expect(chip.getAttribute("aria-pressed")).toBe("false");
    expect(chip.title).toContain("agent reads don't count");
    fireEvent.click(chip);
    await waitFor(() => {
      expect(new URLSearchParams(getByTestId("where").textContent ?? "").get("read")).toBe("changed");
    });
    expect((getByText("changed since visit") as HTMLButtonElement).getAttribute("aria-pressed")).toBe("true");
  });
});
