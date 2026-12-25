// @vitest-environment jsdom
//
// The ebook dialog: what the book will hold, the file, and the way to Folio.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { EbookPlan } from "../api/generated/EbookPlan";
import type { EbookSent } from "../api/generated/EbookSent";
import { installMemStorage } from "../lib/memStorage.testutil";

const { err } = vi.hoisted(() => ({ err: vi.fn() }));
vi.mock("../lib/toast", () => ({ toast: { err, ok: vi.fn(), info: vi.fn() } }));

import EbookModal from "./EbookModal";

const plan: EbookPlan = {
  identifier: "urn:uuid:6f1c1f0e-0000-5000-8000-000000000001",
  title: "Il faro di Elmer",
  author: "Serena Bianchi",
  language: "it",
  description: null,
  series: null,
  number: null,
  category: null,
  cover: "drawn",
  file_name: "Il faro di Elmer - Serena Bianchi.epub",
  words: 84120,
  chapters: [
    { title: "Prologo", part: null, path: "faro/00.md", words: 900 },
    { title: "La lampada", part: "Parte I", path: "faro/01.md", words: 41000 },
    { title: "Egon arriva", part: "Parte I", path: "faro/02.md", words: 2100 },
    { title: "La nebbia", part: "Parte II", path: "faro/03.md", words: 40120 },
  ],
  manifest: null,
  manifest_path: "faro/ebook.toml",
  notes: ["Left out: the sub-folder faro/bozze.", "The picture mappa.png is missing."],
};

const sentAs = (over: Partial<EbookSent> = {}): EbookSent => ({
  status: "created",
  title: "Il faro di Elmer",
  url: "https://folio.example.com/books/abc",
  kindle: null,
  ...over,
});

const json = (body: unknown) =>
  new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
const refusal = (status: number, title: string, detail: string) =>
  new Response(JSON.stringify({ type: "about:blank", title, status, detail }), {
    status,
    headers: { "content-type": "application/problem+json" },
  });

type Answer = () => Response | Promise<Response>;
const answers: { plan: Answer; send: Answer } = {
  plan: () => json({ plan, folio: true }),
  send: () => json(sentAs()),
};
const fetchMock = vi.fn(async (url: string, _init?: RequestInit): Promise<Response> => {
  if (url.includes("/ebook/plan?")) return answers.plan();
  if (url.includes("/ebook/manifest?")) return new Response('title = "Il faro di Elmer"\n');
  if (url.endsWith("/ebook/send")) return answers.send();
  throw new Error(`unexpected request: ${url}`);
});

function mount(target = "faro/", onClose = vi.fn()) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const c = render(
    <QueryClientProvider client={client}>
      <EbookModal kb="canon" target={target} onClose={onClose} />
    </QueryClientProvider>,
  );
  return { ...c, onClose };
}

const dialog = () => document.querySelector("dialog")!;
const escape = () => fireEvent(dialog(), new Event("cancel", { cancelable: true }));
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });

/// The href of the anchor a download clicks.
function watchDownloads(): string[] {
  const hrefs: string[] = [];
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    hrefs.push(this.getAttribute("href") ?? "");
  });
  return hrefs;
}

function sentBody(): unknown {
  const call = fetchMock.mock.calls.find(([url]) => url.endsWith("/ebook/send"))!;
  expect(call[1]?.method).toBe("POST");
  return JSON.parse(String(call[1]?.body));
}

beforeEach(() => {
  installMemStorage();
  vi.stubGlobal("fetch", fetchMock);
  answers.plan = () => json({ plan, folio: true });
  answers.send = () => json(sentAs());
  // jsdom has no <dialog>.showModal.
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  fetchMock.mockClear();
  err.mockClear();
});

describe("EbookModal plan", () => {
  it("shows the cover's words, the facts, the chapters under their parts and the notes", async () => {
    mount();
    expect(screen.getByText("Reading the documents…")).toBeTruthy();
    await screen.findByText("Il faro di Elmer");
    expect(fetchMock.mock.calls[0][0]).toBe("/api/kb/canon/ebook/plan?target=faro%2F");
    expect(screen.getByText("Serena Bianchi")).toBeTruthy();
    expect(screen.getByText("4 chapters · 84,120 words · Italian")).toBeTruthy();

    const box = screen.getByRole("region", { name: "chapters" });
    expect(Array.from(box.querySelectorAll("h3, li > :first-child")).map((n) => n.textContent)).toEqual([
      "Prologo",
      "Parte I",
      "La lampada",
      "Egon arriva",
      "Parte II",
      "La nebbia",
    ]);
    expect(
      Array.from(screen.getByRole("list", { name: "notes" }).children).map((n) => n.textContent),
    ).toEqual(plan.notes);
  });

  it("names the manifest to create, or the one that was read", async () => {
    mount();
    await screen.findByText("faro/ebook.toml");
    expect(dialog().textContent).toContain("To change the title, order or cover, create faro/ebook.toml.");
    cleanup();

    const read = { ...plan, manifest: "faro/00.ebook.toml", manifest_path: "faro/00.ebook.toml" };
    answers.plan = () => json({ plan: read, folio: false });
    mount("faro/00.md");
    await screen.findByText("faro/00.ebook.toml");
    expect(dialog().textContent).toContain("To change the title or cover, edit faro/00.ebook.toml.");
  });

  it("copies a starter manifest", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Copy a starter manifest" }));
    await screen.findByRole("button", { name: "Copied" });
    expect(writeText).toHaveBeenCalledWith('title = "Il faro di Elmer"\n');
  });

  it("says so when the browser refuses the clipboard", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Copy a starter manifest" }));
    await waitFor(() => expect(err).toHaveBeenCalledWith("copy the manifest failed: denied"));
  });

  it("a refusal is text in the dialog, and Check again reads the plan anew", async () => {
    const why = "faro/ebook.toml, line 3: unknown key `titel`";
    answers.plan = () => refusal(400, "Bad Request", why);
    mount();
    expect((await screen.findByRole("alert")).textContent).toBe(why);
    await waitFor(() => expect(err).toHaveBeenCalledWith(`make an ebook failed: ${why}`));
    expect(screen.queryByRole("button", { name: "Download EPUB" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Send to Folio" })).toBeNull();

    answers.plan = () => json({ plan, folio: true });
    fireEvent.click(button("Check again"));
    await screen.findByText("Il faro di Elmer");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("Escape closes it and the focus goes back to where it was", async () => {
    const opener = document.createElement("button");
    document.body.appendChild(opener);
    opener.focus();
    const { onClose } = mount();
    await screen.findByText("Il faro di Elmer");
    button("Cancel").focus();
    escape();
    expect(onClose).toHaveBeenCalledTimes(1);
    cleanup();
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });
});

describe("EbookModal download", () => {
  it.each([
    ["a document", "faro/01 lampada.md", "/api/kb/canon/ebook?target=faro%2F01%20lampada.md"],
    ["a folder", "faro/", "/api/kb/canon/ebook?target=faro%2F"],
  ])("downloads the book of %s and closes", async (_what, target, href) => {
    const hrefs = watchDownloads();
    const { onClose } = mount(target);
    await screen.findByText("Il faro di Elmer");
    fireEvent.click(button("Download EPUB"));
    expect(hrefs).toEqual([href]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("EbookModal send", () => {
  it("offers Folio and the Kindle only when a Folio is configured", async () => {
    answers.plan = () => json({ plan, folio: false });
    mount();
    await screen.findByText("Il faro di Elmer");
    expect(screen.queryByRole("button", { name: "Send to Folio" })).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(button("Download EPUB").disabled).toBe(false);
  });

  it("sends without the Kindle by default and links to the book", async () => {
    const { onClose } = mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));
    const said = await screen.findByRole("status");
    expect(sentBody()).toEqual({ target: "faro/", kindle: false });
    expect(said.textContent).toBe("“Il faro di Elmer” is new in Folio.");
    const link = screen.getByRole("link", { name: "Open in Folio" });
    expect(link.getAttribute("href")).toBe("https://folio.example.com/books/abc");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noopener noreferrer");
    expect(document.activeElement).toBe(button("Close"));
    fireEvent.click(button("Close"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("sends on to the Kindle when asked, and remembers the choice", async () => {
    answers.send = () => json(sentAs({ kindle: { status: "queued", device: "Kindle di Egon" } }));
    mount();
    fireEvent.click(await screen.findByRole("checkbox", { name: "and to my Kindle" }));
    fireEvent.click(button("Send to Folio"));
    const said = await screen.findByRole("status");
    expect(sentBody()).toEqual({ target: "faro/", kindle: true });
    expect(said.textContent).toContain("It is on its way to Kindle di Egon.");
    cleanup();

    mount();
    const box = await screen.findByRole<HTMLInputElement>("checkbox", { name: "and to my Kindle" });
    expect(box.checked).toBe(true);
  });

  it.each<[string, Partial<EbookSent>, string]>([
    ["updated", { status: "updated" }, "“Il faro di Elmer” replaced the earlier version in Folio."],
    [
      "unchanged",
      { status: "unchanged" },
      "Nothing had changed: Folio already has this version of “Il faro di Elmer”.",
    ],
    ["already there", { kindle: { status: "already", device: "Kindle di Egon" } }, "It is already on Kindle di Egon."],
    ["no Kindle", { kindle: { status: "none", device: null } }, "There is no Kindle to send it to."],
    ["a Kindle without a name", { kindle: { status: "queued", device: null } }, "It is on its way to your Kindle."],
  ])("says what happened: %s", async (_what, over, words) => {
    answers.send = () => json(sentAs(over));
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));
    expect((await screen.findByRole("status")).textContent).toContain(words);
  });

  it("cannot be closed or sent twice while it is sending", async () => {
    let finish: (r: Response) => void = () => {};
    answers.send = () => new Promise<Response>((resolve) => (finish = resolve));
    const { onClose } = mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));
    expect(button("Sending…").disabled).toBe(true);
    expect(button("Cancel").disabled).toBe(true);
    expect(button("Download EPUB").disabled).toBe(true);
    escape();
    expect(onClose).not.toHaveBeenCalled();
    await waitFor(() => expect(fetchMock.mock.calls.some(([u]) => u.endsWith("/ebook/send"))).toBe(true));
    finish(json(sentAs()));
    await screen.findByRole("status");
  });

  it("a failed send is text in the dialog and a toast, and can be tried again", async () => {
    answers.send = () => refusal(502, "Bad Gateway", "Folio refused the book: bad token");
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Folio refused the book: bad token");
    expect(err).toHaveBeenCalledWith("send to Folio failed: Folio refused the book: bad token");

    answers.send = () => json(sentAs());
    fireEvent.click(button("Send to Folio"));
    await screen.findByRole("status");
  });
});
