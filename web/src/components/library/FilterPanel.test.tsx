// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

// The panel reads through the shared TanStack hooks (DK-LIB-A), so the test mocks the FETCHERS and mounts a real
// QueryClient: what it pins is the rendered panel and which kb each fetch was made for.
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

import FilterPanel from "./FilterPanel";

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
        <FilterPanel />
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const head = (title: string) =>
  Array.from(document.querySelectorAll<HTMLButtonElement>(".kb-disclosure__head")).find(
    (b) => b.querySelector(".kb-disclosure__title")?.textContent === title,
  )!;

/// The way to a section that starts closed.
const openSection = (title: string) => {
  if (head(title).getAttribute("aria-expanded") !== "true") fireEvent.click(head(title));
};
const openMoreFilters = async () => {
  await waitFor(() => expect(head("More filters")).toBeDefined());
  openSection("More filters");
};

describe("the way to the memories of a corpus", () => {
  it("is offered for a corpus of documents, not for one that holds sessions", async () => {
    mount();
    await openMoreFilters();
    await waitFor(() => expect(document.querySelector(".kb-side__memlink")?.getAttribute("href")).toBe("/memory?kb=canon"));
    cleanup();
    localStorage.clear();
    mount("/?kb=sessions");
    await openMoreFilters();
    await waitFor(() => expect(head("Category")).toBeDefined());
    expect(document.querySelector(".kb-side__memlink")).toBeNull();
  });
});

describe("the panel before its lists are here", () => {
  it("keeps their room instead of claiming there are none", async () => {
    api.tags = [];
    mount();
    openSection("Tags");
    expect(document.body.textContent).not.toContain("No tags yet");
    expect(document.querySelectorAll(".kb-loadrows__row").length).toBeGreaterThan(0);
    // Once the daemon said so, it is said.
    await waitFor(() => expect(document.body.textContent).toContain("No tags yet"));
  });
});

describe("the filters", () => {
  it("shows Folder, Read and Date open, Tags and the rest closed", async () => {
    mount();
    await waitFor(() => expect(head("Folder")).toBeDefined());
    const heads = Array.from(document.querySelectorAll(".kb-side > .kb-side__disc")).map((d) => [
      d.querySelector(".kb-disclosure__title")?.textContent,
      d.querySelector(".kb-disclosure__head")?.getAttribute("aria-expanded"),
    ]);
    expect(heads).toEqual([
      ["Folder", "true"],
      ["Tags", "false"],
      ["Read", "true"],
      ["Date", "true"],
      ["More filters", "false"],
    ]);
  });

  it("a tag and a category have the same dot, name and count", async () => {
    mount();
    openSection("Tags");
    await openMoreFilters();
    await waitFor(() => expect(head("Category")).toBeDefined());
    openSection("Category");
    await waitFor(() => expect(document.querySelectorAll(".kb-side__row").length).toBe(3));
    const rows = Array.from(document.querySelectorAll(".kb-side__row"));
    for (const r of rows) {
      expect(Array.from(r.children).map((c) => c.className.split(" ")[0])).toEqual(["kb-side__dot", "kb-side__name", "kb-side__ct"]);
    }
    expect(rows.map((r) => r.querySelector(".kb-side__name")?.textContent)).toEqual(["pm", "note", "report"]);
  });

  it("remembers a section's state across a remount (browser-local, per section)", async () => {
    const first = mount();
    openSection("Tags");
    expect(localStorage.getItem("kb:filter:tags")).toBe("1");
    first.unmount();
    mount();
    expect(head("Tags").getAttribute("aria-expanded")).toBe("true");
    expect(head("More filters").getAttribute("aria-expanded")).toBe("false");
  });

  it("a closed section says how many of its filters are in force; without one it says nothing", async () => {
    mount("/?kb=canon&caps=svg,code&index=1&tags=pm");
    const badge = (t: string) => head(t).querySelector(".kb-disclosure__count")?.textContent;
    expect(badge("More filters")).toBe("3");
    expect(badge("Tags")).toBe("1");
    expect(badge("Date")).toBeUndefined();
  });

  it("caps the tag list at 12 behind an 'N more' button; an active tag past the cap stays visible", async () => {
    api.tags = Array.from({ length: 15 }, (_, i) => ({ name: `t${String(i).padStart(2, "0")}`, count: 15 - i, color_seed: i }));
    mount("/?kb=canon&tags=t14");
    openSection("Tags");
    const names = () => Array.from(document.querySelectorAll(".kb-side__name")).map((n) => n.textContent ?? "").filter((n) => /^t\d\d$/.test(n));
    await waitFor(() => expect(names().length).toBe(13));
    expect(names()).toContain("t14");
    const more = document.querySelector<HTMLButtonElement>(".kb-side__more")!;
    expect(more.textContent).toBe("2 more");
    fireEvent.click(more);
    expect(names().length).toBe(15);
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

  it("the drafts have a link only when there are some, and it is the shared address", async () => {
    api.tags = [{ name: "draft", count: 2, color_seed: 1 }];
    mount();
    await openMoreFilters();
    await waitFor(() => expect(document.querySelector(".kb-side__draftlink")?.textContent).toBe("Drafts (2)"));
    expect(document.querySelector(".kb-side__draftlink")?.getAttribute("href")).toBe("/?kb=canon&tags=draft");
  });

  it("read states are the server's own values, in plain words", async () => {
    const { getByRole, getByTestId } = mount();
    const read = () => new URLSearchParams(getByTestId("where").textContent ?? "").get("read");
    const pick = (name: string) => fireEvent.click(getByRole("button", { name }));
    for (const [name, value] of [
      ["Not opened", "never-opened"],
      ["Reading", "in_progress"],
      ["Changed since you read it", "changed"],
      ["All", null],
    ] as const) {
      pick(name);
      await waitFor(() => expect(read()).toBe(value));
      expect(getByRole("button", { name }).getAttribute("aria-pressed")).toBe("true");
    }
  });
});
