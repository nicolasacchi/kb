// @vitest-environment jsdom
//
// The row "To see" with its tiles, layers and reads. The daemon is a stub; every name is invented.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useNavigate } from "react-router-dom";
import type { FsRecentEntry } from "../../api/generated/FsRecentEntry";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import type { MediaCacheOptions } from "../gfx/media";
import { PICTURE_MAX } from "./seeApi";
import { ToSee, type ToSeeProps } from "./ToSee";

const BEGAN = 1_000_000;
const ENDED = BEGAN + 600;
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const file = (path: string, bytes = 10): FsRecentEntry => ({ path, name: path.slice(path.lastIndexOf("/") + 1), bytes, mtime_unix: BEGAN + 60 });
const turn = (items: Item[]): Turn[] => [mkTurn(1, { role: "assistant", ts: new Date(BEGAN * 1000).toISOString(), items })];
const call = (name: string, path: string) => ({ item: "ToolCall", name, kind: "file", headline: path, input_view: { kind: "Small", pretty: "" }, result: null, unpaired: false, path_for_link: path }) as Item;
const written = (paths: string[]): Turn[] => turn(paths.map((p) => call("Write", p)));
const SHA = "ab".repeat(32);
/** The agent reads a picture from `path`. */
const lookedAt = (path: string): Turn[] => turn([call("Read", path), { item: "Image", mime: "image/png", sha256: SHA, inline_bytes: null, width: null, height: null }]);

const wire = {
  files: [] as FsRecentEntry[] | null,
  docs: [] as unknown[] | null,
  /** By a file's path or a picture's hash. */
  bodies: new Map<string, () => Response>(),
  asked: [] as string[],
  /** Holds the listing of the folder back. */
  gate: Promise.resolve() as Promise<void>,
};
/** Holds the listing back until the returned function is called. */
function holdListing(): () => Promise<void> {
  let go: () => void = () => undefined;
  wire.gate = new Promise((done) => {
    go = done;
  });
  return () => act(async () => go());
}
/** The files asked for, by path. */
const read = (): string[] => wire.asked.filter((u) => u.includes("/file?")).map((u) => new URL(u, "http://kb.test").searchParams.get("path")!);
const listings = (): number => wire.asked.filter((u) => u.includes("/ls?recent=1")).length;

const mediaOptions: MediaCacheOptions = {
  createObjectURL: (b) => (b.size === 1 ? "blob:bad" : "blob:good"),
  revokeObjectURL: () => undefined,
  decode: (u) => (u === "blob:bad" ? Promise.reject(new Error("no picture")) : Promise.resolve()),
  sleep: () => Promise.resolve(),
};
const LOOK = {};
let back: () => void = () => undefined;
function Doc() {
  const navigate = useNavigate();
  back = () => void navigate(-1);
  return <p>the document</p>;
}
function show(paths: string[], over: Partial<ToSeeProps> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const turns = written(paths);
  const tree = (o: Partial<ToSeeProps>) => (
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <Routes>
          <Route
            path="/"
            element={
              <article data-review-card="t1">
                <input aria-label="Reply" />
                <ToSee termId="t1" sid="s1" harness="omp" cwd="/w" finished={ENDED} name="ALPHA" phone={false} look={LOOK} load turns={turns} mediaOptions={mediaOptions} {...over} {...o} />
              </article>
            }
          />
          <Route path="/a/*" element={<Doc />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>
  );
  const r = render(tree({}));
  return {
    again: (o: Partial<ToSeeProps>) => r.rerender(tree(o)),
    /** The lists were read, whatever they said. */
    settled: () => waitFor(() => expect(qc.getQueryCache().findAll({ queryKey: ["term", "to-see"] }).map((q) => q.state.status)).toEqual(["success"])),
  };
}

beforeEach(() => {
  sessionStorage.clear();
  Object.assign(wire, { files: [], docs: [], bodies: new Map(), asked: [], gate: Promise.resolve() });
  HTMLDialogElement.prototype.showModal = function showModal(this: HTMLDialogElement) {
    this.setAttribute("open", "");
  };
  HTMLDialogElement.prototype.close = function close(this: HTMLDialogElement) {
    this.removeAttribute("open");
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      wire.asked.push(url);
      if (url.includes("/ls?recent=1")) await wire.gate;
      if (url.includes("/ls?recent=1")) return wire.files === null ? json({ type: "urn:kb:errors:terminal-runner-too-old" }, 501) : json({ since_unix: 0, entries: wire.files, truncated: false, skipped: 0 });
      if (url.endsWith("/memories")) return wire.docs === null ? json({}, 500) : json({ memories: wire.docs });
      if (url.endsWith("/api/kbs")) return json([{ name: "notes", memory_scope: null }, { name: "memory", memory_scope: "global" }]);
      const key = new URL(url, "http://kb.test").searchParams.get("path") ?? url.slice(url.lastIndexOf("/") + 1);
      return wire.bodies.get(key)?.() ?? json({}, 404);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the row", () => {
  it("is not there when there is nothing, nor when nothing could be read", async () => {
    // One is there, but it is not of this turn.
    wire.files = [file("nobody-named-it.png")];
    await show([]).settled();
    expect(screen.queryByTestId("review-tosee")).toBeNull();
    cleanup();
    Object.assign(wire, { files: null, docs: null, asked: [] });
    await show([]).settled();
    expect(screen.queryByTestId("review-tosee")).toBeNull();
  });

  it("reads nothing before it may, once for an end of a turn, and again for the next one", async () => {
    wire.files = [file("a.md")];
    const { again } = show(["/w/a.md"], { load: false });
    await act(async () => undefined);
    expect(wire.asked).toEqual([]);
    again({ load: true });
    expect(await screen.findByRole("group", { name: "To see from ALPHA" })).toBeTruthy();
    again({ load: true, name: "BETA" });
    expect(listings()).toBe(1);
    again({ load: true, finished: ENDED + 10 });
    await waitFor(() => expect(listings()).toBe(2));
  });

  it("shows six of seven; the rest opens in place and the keyboard is on the first of it", async () => {
    const paths = Array.from({ length: 7 }, (_, i) => `n${i}.md`);
    wire.files = paths.map((p) => file(p));
    show(paths);
    const more = await screen.findByTestId("see-more");
    expect(more.textContent).toBe("and 1 more");
    expect(screen.getAllByTestId("see-file")).toHaveLength(6);
    fireEvent.click(more);
    expect(screen.queryByTestId("see-more")).toBeNull();
    const all = screen.getAllByTestId("see-file");
    expect(all).toHaveLength(7);
    expect(document.activeElement).toBe(all[6]);
  });

  it("keeps the end of a long name, says all of it to who asks, and draws no hidden character", async () => {
    const long = `${"very-".repeat(20)}long-result.md`;
    wire.files = [file(long), file("evil\u202egnp.md")];
    show([long, "evil\u202egnp.md"]);
    const tile = await screen.findByRole("button", { name: `Open document ${long}` });
    expect(tile.querySelector(".kb-tosee__end")?.textContent).toBe("ng-result.md");
    expect(tile.querySelector(".kb-tosee__name")?.textContent).toBe(long);
    expect(screen.getByRole("button", { name: "Open document evil\\u{202e}gnp.md" })).toBeTruthy();
  });
});

describe("its place", () => {
  it("is there with the answer when the turn itself tells of something, before the lists are", async () => {
    const release = holdListing();
    wire.files = [file("a.md")];
    show(["/w/a.md"]);
    const place = screen.getByTestId("review-tosee-place");
    expect(place.querySelectorAll(".kb-tosee__item--wide")).toHaveLength(1);
    // Nobody is told of it: there is nothing in it yet.
    expect(place.getAttribute("aria-hidden")).toBe("true");
    await release();
    expect(await screen.findByTestId("see-file")).toBeTruthy();
    expect(screen.queryByTestId("review-tosee-place")).toBeNull();
  });

  it("goes when the file is gone after all, but not from under who writes", async () => {
    let release = holdListing();
    let shown = show(["/w/tmp.md"]);
    await release();
    await shown.settled();
    await waitFor(() => expect(screen.queryByTestId("review-tosee-place")).toBeNull());
    cleanup();
    release = holdListing();
    shown = show(["/w/tmp.md"]);
    screen.getByLabelText("Reply").focus();
    await release();
    await shown.settled();
    expect(screen.getByTestId("review-tosee-place")).toBeTruthy();
    expect(screen.queryByTestId("review-tosee")).toBeNull();
  });

  it("what only the listing knows comes late: not while the keyboard is in the card, and then on the next visit", async () => {
    const turns = turn([{ item: "Prose", text: "I made late.png" }]);
    wire.files = [file("late.png")];
    let release = holdListing();
    const { settled, again } = show([], { turns });
    expect(screen.queryByTestId("review-tosee-place")).toBeNull();
    screen.getByLabelText("Reply").focus();
    await release();
    await settled();
    again({ name: "BETA" });
    expect(screen.queryByTestId("review-tosee")).toBeNull();
    // Nor when he looks up from writing.
    screen.getByLabelText("Reply").blur();
    again({ name: "GAMMA" });
    expect(screen.queryByTestId("review-tosee")).toBeNull();
    cleanup();
    release = holdListing();
    show([], { turns });
    await release();
    expect(await screen.findByTestId("review-tosee")).toBeTruthy();
  });
});

describe("a picture the agent looked at", () => {
  it("is drawn from kb's own store, and says in its caption and its name that it was looked at", async () => {
    wire.bodies.set(SHA, () => new Response(new Uint8Array(8)));
    show([], { turns: lookedAt("/tmp/shot.png") });
    const tile = await screen.findByRole("button", { name: "Open picture /tmp/shot.png, looked at" });
    await waitFor(() => expect(tile.querySelector("img")?.getAttribute("src")).toBe("blob:good"));
    expect(tile.textContent).toContain("looked at");
    expect(wire.asked.some((u) => u.endsWith(`/api/terms/media/${SHA}`))).toBe(true);
    expect(read()).toEqual([]);
  });

  it("a large one is not drawn in the row", async () => {
    const body = new Response(new Uint8Array(8), { headers: { "Content-Length": String(PICTURE_MAX + 1) } });
    const whole = vi.spyOn(body, "blob");
    wire.bodies.set(SHA, () => body);
    show([], { turns: lookedAt("/tmp/shot.png") });
    const tile = await screen.findByTestId("see-picture");
    await waitFor(() => expect(tile.textContent).toContain("No preview"));
    expect(whole).not.toHaveBeenCalled();
  });

  it("is not offered where the pictures of a conversation are not kept: Claude's cannot be read", async () => {
    await show([], { harness: "claude", turns: lookedAt("/tmp/shot.png") }).settled();
    expect(screen.queryByTestId("review-tosee")).toBeNull();
    expect(screen.queryByTestId("review-tosee-place")).toBeNull();
  });
});

describe("pictures", () => {
  it("a small one is drawn; a broken one keeps its tile and its name", async () => {
    wire.files = [file("good.png"), file("bad.png")];
    wire.bodies.set("good.png", () => new Response(new Uint8Array(8)));
    wire.bodies.set("bad.png", () => new Response(new Uint8Array(1)));
    show(["good.png", "bad.png"]);
    const good = await screen.findByRole("button", { name: "Open picture good.png" });
    await waitFor(() => expect(good.querySelector("img")?.getAttribute("src")).toBe("blob:good"));
    const bad = screen.getByRole("button", { name: "Open picture bad.png" });
    await waitFor(() => expect(bad.textContent).toContain("No preview"));
    expect(bad.textContent).toContain("bad.png");
    expect(bad.querySelector("img")).toBeNull();
  });

  it("a large one is loaded only when it is opened, in the picture viewer, and the keyboard comes back", async () => {
    wire.files = [file("huge.png", PICTURE_MAX + 1)];
    wire.bodies.set("huge.png", () => new Response(new Uint8Array(8), { headers: { "Content-Length": String(PICTURE_MAX + 1) } }));
    show(["huge.png"]);
    const tile = await screen.findByTestId("see-picture");
    expect(tile.textContent).toContain("Large picture");
    expect(read()).toEqual([]);
    tile.focus();
    fireEvent.click(tile);
    expect((await screen.findByAltText("huge.png")).getAttribute("src")).toBe("blob:good");
    expect(read()).toEqual(["huge.png"]);
    fireEvent.keyDown(screen.getByRole("dialog", { name: "Picture" }), { key: "Escape" });
    expect(document.activeElement).toBe(tile);
  });

  it("one whose size nobody knew is given up when the answer says that it is large", async () => {
    // An old runner lists nothing.
    wire.files = null;
    const body = new Response(new Uint8Array(8), { headers: { "Content-Length": String(PICTURE_MAX + 1) } });
    const whole = vi.spyOn(body, "blob");
    wire.bodies.set("pic.png", () => body);
    show(["/w/pic.png"]);
    const tile = await screen.findByTestId("see-picture");
    await waitFor(() => expect(tile.textContent).toContain("No preview"));
    expect(whole).not.toHaveBeenCalled();
  });
});

describe("pages and documents", () => {
  it("Markdown opens drawn, over the page; Escape closes it and the keyboard is on its tile again", async () => {
    wire.files = [file("a.md")];
    wire.bodies.set("a.md", () => new Response("a **strong** word"));
    show(["a.md"]);
    const tile = await screen.findByTestId("see-file");
    tile.focus();
    fireEvent.click(tile);
    const layer = await screen.findByRole("dialog", { name: "a.md" });
    await waitFor(() => expect(layer.querySelector("strong")?.textContent).toBe("strong"));
    expect(document.activeElement).toBe(screen.getByTestId("see-body"));
    fireEvent.keyDown(layer, { key: "Escape" });
    expect(screen.queryByTestId("see-layer")).toBeNull();
    expect(document.activeElement).toBe(tile);
  });

  it("a page is drawn in a frame that may do nothing, never as a part of this one; Source is its text", async () => {
    const html = "<h1>Hi</h1><script>window.ran = 1</script><iframe src='/x'></iframe>";
    wire.files = [file("out/p.html")];
    wire.bodies.set("out/p.html", () => new Response(html));
    show(["out/p.html"]);
    fireEvent.click(await screen.findByTestId("see-file"));
    const body = screen.getByTestId("see-body");
    expect((await screen.findByTestId("see-page")).getAttribute("sandbox")).toBe("");
    expect(body.querySelector("h1, script")).toBeNull();
    expect(screen.getByTestId("see-note").textContent).toContain("Scripts and links are off");
    fireEvent.click(screen.getByRole("button", { name: "Source" }));
    expect(body.textContent).toBe(html);
    expect(body.querySelector("h1, script, iframe")).toBeNull();
  });

  it("a file that cannot be read says so and can be tried again", async () => {
    wire.files = [file("a.md")];
    show(["a.md"]);
    fireEvent.click(await screen.findByTestId("see-file"));
    const retry = await screen.findByRole("button", { name: "Try again" });
    wire.bodies.set("a.md", () => new Response("now it is there"));
    fireEvent.click(retry);
    await waitFor(() => expect(screen.getByTestId("see-body").textContent).toContain("now it is there"));
  });

  it("a PDF is downloaded: nothing here draws one", async () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);
    // jsdom has neither.
    Object.assign(URL, { createObjectURL: () => "blob:pdf", revokeObjectURL: () => undefined });
    wire.files = [file("r.pdf")];
    wire.bodies.set("r.pdf", () => new Response(new Uint8Array(4)));
    show(["r.pdf"]);
    fireEvent.click(await screen.findByRole("button", { name: "Download r.pdf" }));
    await waitFor(() => expect(click).toHaveBeenCalledTimes(1));
    expect(screen.queryByTestId("see-layer")).toBeNull();
  });
});

describe("documents in kb", () => {
  const hit = (id: string, over: Record<string, unknown> = {}) => ({ id, kb: "notes", title: `Title ${id}`, path: `/kb/${id}.html`, source_relative: `r/${id}.html`, mtime_unix: BEGAN + 60, ...over });

  it("open in the reader, and Back leads to this card; what was remembered is none", async () => {
    const seen: Element[] = [];
    Element.prototype.scrollIntoView = function scrollIntoView(this: Element) {
      seen.push(this);
    };
    wire.docs = [hit("one"), hit("m1", { kb: "memory" }), hit("m2", { kb_salience: 0.5 }), null, { id: 3 }];
    show([]);
    const link = await screen.findByRole("link", { name: "Open Title one in kb" });
    expect(screen.getAllByTestId("see-doc")).toHaveLength(1);
    expect(link.getAttribute("href")).toBe("/a/notes/r/one.html");
    expect(seen).toEqual([]);
    fireEvent.click(link);
    expect(await screen.findByText("the document")).toBeTruthy();
    act(() => back());
    await screen.findByRole("link", { name: "Open Title one in kb" });
    expect(seen).toEqual([document.querySelector('[data-review-card="t1"]')]);
  });
});
