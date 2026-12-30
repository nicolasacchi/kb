// @vitest-environment jsdom
//
// The details of a chosen atlas dot: titled parts in plain words, one main
// button, similar documents in the server's order, and an honest line for each
// way the answer can be missing.
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import AtlasInspector from "./AtlasInspector";
import type { DocSummary } from "../api/client";

const KEY = "kb:inspector-collapsed.atlas";

const DOC: DocSummary = {
  id: "a",
  title: "Doc a",
  path: "a.html",
  folder: "plans",
  source_relative: "plans/a.html",
  word_count: 40,
  backlinks: 2,
  svg_count: 2,
  table_count: 1,
  tags: ["design"],
  summary: "What it says.",
  mtime_unix: 1,
};

// Deliberately not sorted by cosine: the panel must keep the server's order.
const NEIGHBORS = [
  { id: "n1", title: "Second best", source_relative: "1.html", cosine: 0.2 },
  { id: "n2", title: "Best", source_relative: "2.html", cosine: 0.9 },
  { id: "n3", title: "Middle", source_relative: "3.html", cosine: 0.5 },
];

let similar: () => Promise<Response>;
let asked = 0;
let phone = false;
const json = (status: number, body: unknown) =>
  Promise.resolve(new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }));

beforeEach(() => {
  localStorage.clear();
  phone = false;
  asked = 0;
  similar = () => json(200, { neighbors: NEIGHBORS });
  window.matchMedia = ((q: string) => ({
    matches: phone,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
  })) as never;
  vi.stubGlobal(
    "fetch",
    vi.fn((url: unknown) => {
      if (String(url).includes("/atlas/similar/")) {
        asked += 1;
        return similar();
      }
      return json(200, { anchors: [] });
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(doc: DocSummary | null = DOC, extra: Partial<Parameters<typeof AtlasInspector>[0]> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onSelectNeighbor = vi.fn();
  const onClear = vi.fn();
  const view = render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <AtlasInspector
          kb="canon"
          doc={doc}
          onClear={onClear}
          atlasPoints={[]}
          onSelectNeighbor={onSelectNeighbor}
          {...extra}
        />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { ...view, onSelectNeighbor, onClear };
}

const cards = () => screen.getByTestId("atlas-similar").querySelectorAll("button");

describe("the atlas details", () => {
  it("has titled parts in plain words and a closed Details", async () => {
    mount(DOC, {
      fieldRow: { distance: 0.12345, rank: 3, total: 9 },
      touchedBySessions: [{ sessionId: "s1", color: "var(--blue)", preview: "Write the plan" }],
    });
    await screen.findByTestId("atlas-similar");
    for (const name of ["Tags", "Similar documents", "Your place on the map", "Sessions"]) {
      expect(screen.getByRole("heading", { level: 3, name })).toBeTruthy();
    }
    const rank = screen.getByText(/#3 of 9/);
    expect(rank.getAttribute("title")).toContain("0.123");
    expect(rank.textContent).not.toContain("0.123");
    expect(screen.queryByText(/Words:/)).toBeNull();
    fireEvent.click(screen.getByText("Details"));
    expect(screen.getByText("Words: 40")).toBeTruthy();
    expect(screen.getByText("Links here: 2")).toBeTruthy();
    expect(screen.getByText("Inside: 2 drawings, 1 table")).toBeTruthy();
  });

  it("has one main button, and it opens the document", () => {
    const { container } = mount();
    const main = container.querySelectorAll(".kb-panel__btn--main");
    expect(main.length).toBe(1);
    expect(main[0].textContent).toBe("Open");
    expect(main[0].classList.contains("kb-atlas-insp__btn--primary")).toBe(true);
  });

  it("keeps the server's order, puts the number in the tooltip and selects on a press", async () => {
    const { onSelectNeighbor } = mount();
    await screen.findByTestId("atlas-similar");
    expect([...cards()].map((b) => b.textContent)).toEqual(["Second best", "Best", "Middle"]);
    expect(cards()[0].getAttribute("title")).toBe("Second best, similarity 0.200");
    fireEvent.click(cards()[1]);
    expect(onSelectNeighbor).toHaveBeenCalledWith("n2");
  });

  it("shows placeholder rows while it asks", () => {
    similar = () => new Promise<Response>(() => {});
    const { container } = mount();
    expect(container.querySelector(".kb-loadrows")).not.toBeNull();
  });

  it.each([
    ["an empty list", () => json(200, { neighbors: [] })],
    ["a 404", () => json(404, { title: "not found" })],
  ])("says they are not ready for %s", async (_name, answer) => {
    similar = answer;
    mount();
    expect(await screen.findByText("Similar documents are not ready for this kb yet.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("says a failure and asks again on Try again", async () => {
    similar = () => json(500, { title: "boom" });
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    await waitFor(() => expect(asked).toBe(2));
  });

  it("shrinks and expands, keeps the choice and moves the keyboard", async () => {
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Shrink panel" }));
    expect(localStorage.getItem(KEY)).toBe("true");
    const expand = screen.getByRole("button", { name: "Expand panel" });
    await waitFor(() => expect(document.activeElement).toBe(expand));
    expect(screen.queryByText("Similar documents")).toBeNull();
    fireEvent.click(expand);
    expect(localStorage.getItem(KEY)).toBe("false");
    await waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shrink panel" })),
    );
  });

  it("with nothing chosen says what to do, and can still shrink", () => {
    mount(null);
    expect(screen.getByText("Click a dot to see its document.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Shrink panel" })).toBeTruthy();
  });

  it("puts the keyboard on Shrink after Clear selection", async () => {
    function Host() {
      const [doc, setDoc] = useState<DocSummary | null>(DOC);
      return (
        <AtlasInspector
          kb="canon"
          doc={doc}
          onClear={() => setDoc(null)}
          atlasPoints={[]}
          onSelectNeighbor={() => undefined}
        />
      );
    }
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter>
          <Host />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const clear = screen.getByRole("button", { name: "Clear selection" });
    clear.focus();
    fireEvent.click(clear);
    await waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Shrink panel" })),
    );
  });

  it("claims nothing about a document of which only the title is known", () => {
    mount({ id: "a", title: "Doc a", path: "a.html", folder: "", source_relative: "a.html" });
    expect(screen.queryByText("Details")).toBeNull();
    expect(screen.queryByText(/text only/)).toBeNull();
  });

  it("on a phone is a sheet for a chosen document and nothing otherwise", () => {
    phone = true;
    localStorage.setItem(KEY, "true");
    const none = mount(null);
    expect(none.container.innerHTML).toBe("");
    cleanup();
    const { onClear } = mount();
    expect(screen.getByRole("dialog", { name: "Chosen document" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Shrink panel" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Clear selection" }));
    expect(onClear).toHaveBeenCalled();
  });
});
