// @vitest-environment jsdom
//
// Settings, Ebooks: the tab exists only with a Folio, and a person sees how
// each sent book stands and what to do when something is wrong with it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { EbookKept } from "../../api/generated/EbookKept";
import type { EbooksKept } from "../../api/generated/EbooksKept";

const { err } = vi.hoisted(() => ({ err: vi.fn() }));
vi.mock("../../lib/toast", () => ({ toast: { err, ok: vi.fn(), info: vi.fn() } }));

import Settings from "../../routes/settings";
import ConfirmProvider from "../ConfirmProvider";
import Ebooks from "./Ebooks";

const hoursAgo = (h: number) => Math.floor(Date.now() / 1000) - h * 3600;

const faro = (over: Partial<EbookKept> = {}): EbookKept => ({
  key: "6f1c",
  title: "Il faro di Elmer",
  url: "https://folio.example.com/books/12",
  source_label: "faro/",
  kb: "canon",
  keep: true,
  last_sent: hoursAgo(3),
  problem: null,
  notes: 0,
  ...over,
});

let daemon: EbooksKept;
let refuse: string | null;
const fetchMock = vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
  if (!url.includes("/api/ebooks")) throw new Error("no daemon");
  const method = init?.method ?? "GET";
  if (method === "GET") return Response.json(daemon);
  if (refuse !== null) {
    return Response.json(
      { type: "about:blank", title: "Bad Request", status: 400, detail: refuse },
      { status: 400, headers: { "content-type": "application/problem+json" } },
    );
  }
  const key = url.split("/").pop();
  if (method === "DELETE") {
    daemon = { ...daemon, books: daemon.books.filter((b) => b.key !== key) };
    return new Response(null, { status: 204 });
  }
  const { keep } = JSON.parse(String(init?.body)) as { keep: boolean };
  // The daemon lets go of a problem when the book starts anew.
  daemon = {
    ...daemon,
    books: daemon.books.map((b) => (b.key === key ? { ...b, keep, problem: null } : b)),
  };
  return Response.json(daemon.books.find((b) => b.key === key));
});

function mount(page = <Ebooks />) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  return render(
    <QueryClientProvider client={client}>
      <ConfirmProvider>
        <MemoryRouter>{page}</MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>,
  );
}

const book = (title: string) => screen.findByRole("listitem", { name: title });

beforeEach(() => {
  localStorage.clear();
  window.location.hash = "";
  daemon = { books: [faro()], notes: true, folio: true, lost: null };
  refuse = null;
  vi.stubGlobal("fetch", fetchMock);
  // jsdom has no <dialog>.showModal.
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  fetchMock.mockClear();
  err.mockClear();
});

describe("Settings > Ebooks tab", () => {
  it("is not there without a Folio, even when books were sent once", async () => {
    daemon = { ...daemon, folio: false };
    mount(<Settings />);
    await waitFor(() => expect(fetchMock.mock.calls.some(([u]) => u.endsWith("/api/ebooks"))).toBe(true));
    await Promise.resolve();
    expect(screen.queryByRole("tab", { name: "Ebooks" })).toBeNull();
  });

  it("a link to #ebooks opens it, though the Folio is known only after the first paint", async () => {
    window.location.hash = "#ebooks";
    mount(<Settings />);
    expect(await book("Il faro di Elmer")).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Ebooks" }).getAttribute("aria-selected")).toBe("true");
  });
});

describe("Settings > Ebooks", () => {
  it("shows where a book came from, when it went, its notes and its page in Folio", async () => {
    daemon.books = [faro({ notes: 2 }), faro({ key: "7a", title: "Novità", kb: null, source_label: "New documents", notes: 1 })];
    mount();
    const row = within(await book("Il faro di Elmer"));
    expect(row.getByText("canon · faro/ · last sent 3h ago · 2 notes came back")).toBeTruthy();
    const link = row.getByRole("link", { name: "Open in Folio" });
    expect(link.getAttribute("href")).toBe("https://folio.example.com/books/12");
    expect(
      within(await book("Novità")).getByText("New documents · last sent 3h ago · 1 note came back"),
    ).toBeTruthy();
  });

  it.each<[string, Partial<EbookKept>, string]>([
    [
      "waits for a person",
      { problem: { text: "faro/ebook.toml, line 3: unknown key", since: hoursAgo(1), person: true } },
      "Once that is put right, make the ebook once more; kb also tries when its text changes.",
    ],
    [
      "passes by itself",
      { problem: { text: "Folio does not answer", since: hoursAgo(1), person: false } },
      "Nothing to do: kb tries again by itself.",
    ],
    [
      "ended the keeping",
      { keep: false, problem: { text: "deleted in Folio", since: hoursAgo(1), person: true } },
      "To send it again, make the ebook once more.",
    ],
  ])("a problem that %s says what to do", async (_what, over, todo) => {
    daemon.books = [faro(over)];
    mount();
    const row = await book("Il faro di Elmer");
    expect(row.textContent).toContain(`${over.problem!.text} (1h ago)`);
    expect(row.textContent).toContain(todo);
  });

  it("switches one book and leaves the others; the problem the daemon dropped is gone", async () => {
    daemon.books = [
      faro({ keep: false, problem: { text: "deleted in Folio", since: hoursAgo(1), person: true } }),
      faro({ key: "7a", title: "La nebbia", keep: false }),
    ];
    mount();
    const row = within(await book("Il faro di Elmer"));
    fireEvent.click(row.getByRole("checkbox", { name: "Keep it up to date" }));
    await waitFor(() => expect(row.queryByText(/deleted in Folio/)).toBeNull());
    expect(row.getByRole<HTMLInputElement>("checkbox").checked).toBe(true);
    const other = within(await book("La nebbia"));
    expect(other.getByRole<HTMLInputElement>("checkbox").checked).toBe(false);
  });

  it("a refused switch goes back and says why", async () => {
    refuse = "the file with the sent books is read-only";
    mount();
    const row = within(await book("Il faro di Elmer"));
    const box = row.getByRole<HTMLInputElement>("checkbox");
    fireEvent.click(box);
    await waitFor(() =>
      expect(err).toHaveBeenCalledWith(`keep it up to date failed: ${refuse}`),
    );
    expect(box.checked).toBe(true);
  });

  it("forgets a book only after asking", async () => {
    mount();
    const row = within(await book("Il faro di Elmer"));
    fireEvent.click(row.getByRole("button", { name: "Forget" }));
    fireEvent.click(await screen.findByRole("button", { name: /cancel/i }));
    expect(fetchMock.mock.calls.some(([, i]) => i?.method === "DELETE")).toBe(false);

    fireEvent.click(row.getByRole("button", { name: "Forget" }));
    fireEvent.click(document.querySelector<HTMLButtonElement>(".confirm__go")!);
    await screen.findByText(/No book yet/);
  });

  it("says when the record of the sent books was lost", async () => {
    daemon = { ...daemon, books: [], lost: "ebooks.json could not be read; it was put aside." };
    mount();
    expect((await screen.findByRole("alert")).textContent).toBe(daemon.lost);
  });
});
