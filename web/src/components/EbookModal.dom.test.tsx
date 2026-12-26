// @vitest-environment jsdom
//
// The ebook dialog: what the book will hold, the file, and the way to Folio.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { EbookPlan } from "../api/generated/EbookPlan";
import type { EbookPreview } from "../api/generated/EbookPreview";
import type { EbookSent } from "../api/generated/EbookSent";
import type { EbookSource } from "../lib/ebookSource";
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
    { title: "Prologo", part: null, kb: "canon", page: "capitolo-1.xhtml", path: "faro/00.md", words: 900 },
    { title: "La lampada", part: "Parte I", kb: "canon", page: "capitolo-2.xhtml", path: "faro/01.md", words: 41000 },
    { title: "Egon arriva", part: "Parte I", kb: "canon", page: "capitolo-3.xhtml", path: "faro/02.md", words: 2100 },
    { title: "La nebbia", part: "Parte II", kb: "canon", page: "capitolo-4.xhtml", path: "faro/03.md", words: 40120 },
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
  keep: false,
  notes: [],
  ...over,
});

const previewOf = (over: Partial<EbookPreview> = {}): EbookPreview => ({
  plan,
  folio: true,
  keep: false,
  sent: null,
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
const answers: { plan: Answer; send: Answer; keep: Answer } = {
  plan: () => json(previewOf()),
  send: () => json(sentAs()),
  keep: () => json({}),
};
const fetchMock = vi.fn(async (url: string, _init?: RequestInit): Promise<Response> => {
  if (url.startsWith("/api/ebooks/")) return answers.keep();
  if (url.includes("/ebook/plan?")) return answers.plan();
  if (url.includes("/ebook/manifest?")) return new Response('title = "Il faro di Elmer"\n');
  if (url.endsWith("/ebook/send")) return answers.send();
  throw new Error(`unexpected request: ${url}`);
});

const folder: EbookSource = { kb: "canon", target: "faro/" };

function mount(source: EbookSource = folder, onClose = vi.fn()) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const ui = (of: EbookSource) => (
    <QueryClientProvider client={client}>
      <EbookModal source={of} onClose={onClose} />
    </QueryClientProvider>
  );
  const c = render(ui(source));
  /// What Back does under an open dialog: the route stays, the book changes.
  const goTo = (next: EbookSource) => c.rerender(ui(next));
  return { ...c, client, onClose, goTo };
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
  answers.plan = () => json(previewOf());
  answers.send = () => json(sentAs());
  answers.keep = () => json({});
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
    answers.plan = () => json(previewOf({ plan: read, folio: false }));
    mount({ kb: "canon", target: "faro/00.md" });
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

    answers.plan = () => json(previewOf());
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
    ["a document", { kb: "canon", target: "faro/01 lampada.md" }, "/api/kb/canon/ebook?target=faro%2F01%20lampada.md"],
    ["a folder", folder, "/api/kb/canon/ebook?target=faro%2F"],
    ["a reading list", { kb: "canon", list: "l_1a2b" }, "/api/ebook?list=canon%2Fl_1a2b"],
  ])("downloads the book of %s and closes", async (_what, source, href) => {
    const hrefs = watchDownloads();
    const { onClose } = mount(source);
    await screen.findByText("Il faro di Elmer");
    fireEvent.click(button("Download EPUB"));
    expect(hrefs).toEqual([href]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("EbookModal send", () => {
  it("offers Folio and the Kindle only when a Folio is configured", async () => {
    answers.plan = () => json(previewOf({ folio: false }));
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
    expect(sentBody()).toEqual({ target: "faro/", kindle: false, keep: false });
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
    expect(sentBody()).toEqual({ target: "faro/", kindle: true, keep: false });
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

describe("EbookModal when the book behind it changes", () => {
  const sources: [string, EbookSource][] = [
    ["folder", { kb: "canon", target: "nebbia/" }],
    ["kb", { kb: "libri", target: "faro/" }],
    ["reading list", { kb: "canon", list: "l_1a2b" }],
  ];
  const keepTick = () =>
    screen.findByRole<HTMLInputElement>("checkbox", { name: "Keep it up to date" });

  it.each(sources)("the tick does not go to another %s, nor out with its sending", async (_what, next) => {
    const { goTo } = mount();
    fireEvent.click(await keepTick());
    expect((await keepTick()).checked).toBe(true);

    goTo(next);
    expect((await keepTick()).checked).toBe(false);
    fireEvent.click(button("Send to Folio"));
    await screen.findByRole("status");
    expect(sentBody()).toMatchObject({ keep: false });
  });

  it.each(sources)("what was said of the sent book does not stand over another %s", async (_what, next) => {
    const { goTo } = mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));
    await screen.findByRole("status");

    goTo(next);
    await screen.findByRole("button", { name: "Send to Folio" });
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("a sending that ends after the change says nothing over the other book", async () => {
    let finish: (r: Response) => void = () => {};
    answers.send = () => new Promise<Response>((resolve) => (finish = resolve));
    const { goTo } = mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));

    goTo({ kb: "canon", target: "nebbia/" });
    await screen.findByRole("button", { name: "Send to Folio" });
    finish(json(sentAs()));
    await new Promise((done) => setTimeout(done, 0));
    expect(screen.queryByRole("status")).toBeNull();
    expect(button("Send to Folio").disabled).toBe(false);
  });
});

describe("EbookModal of a reading list", () => {
  it("reads and sends the list, and names no manifest to edit", async () => {
    answers.plan = () =>
      json(previewOf({ plan: { ...plan, title: "Da leggere", manifest_path: null } }));
    mount({ kb: "canon", list: "l_1a2b" });
    await screen.findByText("Da leggere");
    expect(fetchMock.mock.calls[0][0]).toBe("/api/ebook/plan?list=canon%2Fl_1a2b");
    expect(dialog().textContent).toContain("those of the reading list");
    expect(screen.queryByRole("button", { name: "Copy a starter manifest" })).toBeNull();

    fireEvent.click(button("Send to Folio"));
    await screen.findByRole("status");
    const call = fetchMock.mock.calls.find(([url]) => url.endsWith("/ebook/send"))!;
    expect(call[0]).toBe("/api/ebook/send");
    expect(sentBody()).toEqual({ list: ["canon/l_1a2b"], kindle: false, keep: false });
  });
});

describe("EbookModal keep it up to date", () => {
  const NAME = "Keep it up to date";
  const tick = () => screen.getByRole<HTMLInputElement>("checkbox", { name: NAME });
  const patches = () => fetchMock.mock.calls.filter(([, init]) => init?.method === "PATCH");
  const hoursAgo = (h: number) => Math.floor(Date.now() / 1000) - h * 3600;

  it("a book that was never sent: the tick waits for the sending and goes with it", async () => {
    answers.send = () => json(sentAs({ keep: true }));
    mount();
    fireEvent.click(await screen.findByRole("checkbox", { name: NAME }));
    expect(tick().checked).toBe(true);
    expect(dialog().textContent).not.toContain("Last sent");
    expect(patches()).toEqual([]);

    fireEvent.click(button("Send to Folio"));
    expect((await screen.findByRole("status")).textContent).toContain("It keeps itself up to date.");
    expect(sentBody()).toEqual({ target: "faro/", kindle: false, keep: true });
  });

  it("a book that was sent: shows how it stands, and changes it without sending", async () => {
    answers.plan = () => json(previewOf({ keep: true, sent: hoursAgo(3) }));
    let finish: (r: Response) => void = () => {};
    answers.keep = () => new Promise<Response>((resolve) => (finish = resolve));
    mount();
    await screen.findByText("Last sent 3h ago.");
    expect(tick().checked).toBe(true);

    fireEvent.click(tick());
    expect(tick().checked).toBe(false);
    // A sending now would carry a state the daemon has not confirmed.
    expect(button("Send to Folio").disabled).toBe(true);
    finish(json({}));
    await waitFor(() => expect(button("Send to Folio").disabled).toBe(false));
    expect(tick().checked).toBe(false);
    expect(patches().map(([url, init]) => [url, init?.body])).toEqual([
      ["/api/ebooks/6f1c1f0e-0000-5000-8000-000000000001", '{"keep":false}'],
    ]);
    expect(fetchMock.mock.calls.some(([url]) => url.endsWith("/ebook/send"))).toBe(false);
  });

  it("a refused change goes back to how the book stands and says why", async () => {
    answers.plan = () => json(previewOf({ keep: false, sent: hoursAgo(3) }));
    answers.keep = () => refusal(404, "Not Found", "kb does not know this book any more");
    mount();
    fireEvent.click(await screen.findByRole("checkbox", { name: NAME }));
    expect((await screen.findByRole("alert")).textContent).toBe("kb does not know this book any more");
    expect(tick().checked).toBe(false);
  });

  it("its own event during the sending does not read the documents again", async () => {
    let finish: (r: Response) => void = () => {};
    answers.send = () => new Promise<Response>((resolve) => (finish = resolve));
    const { client } = mount();
    fireEvent.click(await screen.findByRole("button", { name: "Send to Folio" }));
    await client.invalidateQueries({ queryKey: ["ebook"] });
    finish(json(sentAs()));
    await screen.findByRole("status");
    expect(fetchMock.mock.calls.filter(([url]) => url.includes("/ebook/plan?"))).toHaveLength(1);
  });
});
