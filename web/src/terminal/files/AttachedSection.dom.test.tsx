// @vitest-environment jsdom
// FILESTAB - "Attached to this terminal": read from the terminal's own folder, the same for every program.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "../../lib/toast";
import { idle, until } from "../attach/attach.testkit";
import { ATTACHED_PICTURE_MAX } from "./picturePreview";
import { AttachedSection } from "./AttachedSection";
import { resetJustAttached, wantAttached } from "./justAttachedStore";
import { json, media, mountIn } from "./filesTab.testkit";

const NOW = Math.floor(Date.now() / 1000);
const PRE = "0123456789ab-";
const ent = (name: string, over: Record<string, unknown> = {}) => ({ name, kind: "file", bytes: 2048, mtime_unix: NOW - 60, hidden: false, ...over });

let entries: unknown[];
let truncated: boolean;
let listing: () => Response;
let calls: Array<[string, RequestInit | undefined]>;

const show = (harness = "claude") => mountIn({ harness }, <AttachedSection termId="t1" mediaOptions={media} />);
const rows = (): HTMLElement[] => screen.getAllByTestId("attached-row");
const names = (): Array<string | null> => rows().map((r) => r.querySelector('[data-act="name"]')!.textContent);
const pastes = (): string[] => calls.filter(([u]) => u.endsWith("/paste")).map(([, i]) => (JSON.parse(i!.body as string) as { text: string }).text);

beforeEach(() => {
  entries = [];
  truncated = false;
  calls = [];
  listing = () => json(200, { root: "up", dir: "/run/up", entries, truncated, skipped: 0 });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (u: string, init?: RequestInit) => {
      calls.push([String(u), init]);
      if (String(u).includes("/ls?")) return listing();
      if (String(u).includes("/file?")) return new Response(new Uint8Array(8), { status: 200 });
      return json(200, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  resetJustAttached();
  Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe.each(["claude", "omp"])("with %s", (harness) => {
  it("a pasted screenshot is listed by its short name and opens in the picture layer", async () => {
    entries = [ent(`${PRE}Screenshot.png`)];
    show(harness);
    await waitFor(() => expect(names()).toEqual(["Screenshot.png"]));
    expect(rows()[0].textContent).toContain("2.0 KiB");
    expect(rows()[0].textContent).toContain("1m ago");
    await waitFor(() => expect(rows()[0].querySelector("img")?.getAttribute("src")).toBe("blob:good"));
    const file = calls.find(([u]) => u.includes("/file?"))!;
    expect(file[0]).toBe(`/api/terms/t1/file?root=up&path=${PRE}Screenshot.png`);
    expect(new Headers(file[1]?.headers).get("X-Kb-Intent")).toBe("terminal");
    fireEvent.click(screen.getByRole("button", { name: "Open Screenshot.png" }));
    const layer = await screen.findByRole("dialog", { name: "Picture" });
    expect((await within(layer).findByAltText("Screenshot.png")).getAttribute("src")).toBe("blob:good");
    fireEvent.keyDown(layer, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("Put on the prompt writes a bare path for a picture and @path for a text", async () => {
    entries = [ent(`${PRE}p.png`, { mtime_unix: NOW }), ent(`${PRE}n.md`)];
    show(harness);
    await waitFor(() => expect(names()).toEqual(["p.png", "n.md"]));
    fireEvent.click(within(rows()[0]).getByText("Put on the prompt"));
    await until(() => expect(pastes()).toEqual([`/run/up/${PRE}p.png `]));
    await idle();
    fireEvent.click(within(rows()[1]).getByText("Put on the prompt"));
    await until(() => expect(pastes()).toEqual([`/run/up/${PRE}p.png `, `@/run/up/${PRE}n.md `]));
  });
});

describe("the pictures", () => {
  const preview = (r: HTMLElement): HTMLElement | null => r.querySelector(".kb-filesrail__preview");
  const thumb = (r: HTMLElement): HTMLElement | null => r.querySelector(".kb-filesrail__thumb");
  const pic = (name: string, ago: number, over: Record<string, unknown> = {}) => ent(`${PRE}${name}`, { mtime_unix: NOW - ago, ...over });

  it.each(["claude", "omp"])("with %s the two newest are shown whole, the others of the first rows small, and no more is loaded", async (harness) => {
    entries = [pic("a.png", 1), pic("n.txt", 2), pic("b.png", 3), pic("c.png", 4), pic("d.png", 5), pic("e.png", 6)];
    show(harness);
    await waitFor(() => expect(rows().filter((r) => r.querySelector("img"))).toHaveLength(4));
    expect(rows().map((r) => (preview(r) ? "whole" : thumb(r) ? "small" : "none"))).toEqual(["whole", "none", "whole", "small", "small"]);
    fireEvent.click(screen.getByRole("button", { name: "Show 1 more attached files" }));
    await idle();
    expect(rows()[5].querySelector("img")).toBeNull();
    expect(calls.filter(([u]) => u.includes("/file?"))).toHaveLength(4);
  });

  it("a picture is asked for only when its row is near the visible part of the panel", async () => {
    const ios: Array<{ el: Element | null; near: () => void; off: boolean }> = [];
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        readonly at: (typeof ios)[number];
        constructor(cb: IntersectionObserverCallback) {
          this.at = { el: null, off: false, near: () => act(() => cb([{ isIntersecting: true } as IntersectionObserverEntry], this as unknown as IntersectionObserver)) };
          ios.push(this.at);
        }
        observe(el: Element): void {
          this.at.el = el;
        }
        unobserve(): void {}
        disconnect(): void {
          this.at.off = true;
        }
        takeRecords(): IntersectionObserverEntry[] {
          return [];
        }
      },
    );
    entries = [pic("a.png", 1), pic("b.png", 2)];
    const reads = () => calls.filter(([u]) => u.includes("/file?")).map(([u]) => u);
    show();
    await waitFor(() => expect(rows()).toHaveLength(2));
    await idle();
    expect(reads()).toEqual([]);
    // The box has its place all the same.
    expect(preview(rows()[1])).not.toBeNull();
    ios.find((o) => o.el === rows()[1] && !o.off)!.near();
    await waitFor(() => expect(rows()[1].querySelector("img")).not.toBeNull());
    expect(reads()).toEqual([`/api/terms/t1/file?root=up&path=${PRE}b.png`]);
    expect(ios.find((o) => o.el === rows()[1])!.off).toBe(true);
  });

  it("Show in Files by keyboard has a place for the focus when the list cannot be read", async () => {
    listing = () => json(500, { detail: "no" });
    act(() => wantAttached("t1", "focus"));
    show();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Retry" })));
  });

  it("the box is there before the picture; a press on it opens the picture large", async () => {
    let give: ((r: Response) => void) | null = null;
    entries = [pic("a.png", 1)];
    vi.stubGlobal("fetch", (u: string) => (u.includes("/ls?") ? Promise.resolve(listing()) : new Promise<Response>((r) => (give = r))));
    show();
    await waitFor(() => rows());
    await waitFor(() => expect(give).not.toBeNull());
    const box = preview(rows()[0])!;
    expect(box.textContent).toBe("");
    expect(box.querySelector("img")).toBeNull();
    await act(async () => give!(new Response(new Uint8Array(8))));
    const large = await screen.findByRole("button", { name: "Large view of a.png" });
    expect(large.className).toBe(box.className);
    fireEvent.click(large);
    const layer = await screen.findByRole("dialog", { name: "Picture" });
    expect((await within(layer).findByAltText("a.png")).getAttribute("src")).toBe("blob:good");
  });

  it("one that cannot be drawn, and one that is too large to load by itself, say so in a line", async () => {
    entries = [pic("bad.png", 1), pic("big.png", 2, { bytes: ATTACHED_PICTURE_MAX + 1 })];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (u: string) => {
        calls.push([u, undefined]);
        return u.includes("/ls?") ? listing() : json(404, {});
      }),
    );
    show();
    await waitFor(() => expect(preview(rows()[0])!.textContent).toBe("This picture cannot be shown here."));
    expect(preview(rows()[1])).toBeNull();
    expect(rows()[1].textContent).toContain("This picture is too large for a preview.");
    expect(calls.filter(([u]) => u.includes("big.png"))).toEqual([]);
    // It is there all the same.
    expect(screen.getByRole("button", { name: "Open big.png" })).toBeTruthy();
  });

  it.each([
    ["look", false],
    ["focus", true],
  ] as const)("Show in Files (%s) brings the list into view once it is there", async (how, takes) => {
    const seen: Element[] = [];
    Element.prototype.scrollIntoView = function scrollIntoView(this: Element) {
      seen.push(this);
    };
    entries = [pic("n.txt", 1)];
    act(() => wantAttached("t1", how));
    show();
    expect(seen).toEqual([]);
    await waitFor(() => expect(seen).toEqual([screen.getByTestId("files-attached")]));
    expect(document.activeElement === screen.getByRole("button", { name: "Open n.txt" })).toBe(takes);
    await idle();
    expect(seen).toHaveLength(1);
  });
});

describe("the list", () => {
  it("a shell gets the plain path", async () => {
    entries = [ent(`${PRE}n.md`)];
    show("bash");
    await waitFor(() => rows());
    fireEvent.click(screen.getByText("Put on the prompt"));
    await until(() => expect(pastes()).toEqual([`/run/up/${PRE}n.md `]));
  });

  it("newest first; files that are not finished and folders are left out; no Keep button, each is kept already", async () => {
    entries = [
      ent(`${PRE}old.txt`, { mtime_unix: NOW - 900 }),
      ent(`.${PRE}part.txt`, { hidden: true }),
      ent(".tmp-1"),
      ent("sub", { kind: "dir" }),
      ent(`${PRE}new.txt`, { mtime_unix: NOW - 5 }),
    ];
    show();
    await waitFor(() => expect(names()).toEqual(["new.txt", "old.txt"]));
    expect(screen.queryByText(/^Keep/)).toBeNull();
  });

  it("before the first file there is no folder: that is no failure", async () => {
    listing = () => json(404, { type: "urn:kb:errors:terminal-not-found", detail: "no such file or directory" });
    show();
    await screen.findByText("Nothing attached yet.");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("another failure says so and can be tried again", async () => {
    listing = () => json(503, { detail: "runner away" });
    show();
    const retry = await screen.findByRole("button", { name: "Retry" });
    expect(screen.getByText("runner away")).toBeTruthy();
    entries = [ent(`${PRE}a.txt`)];
    listing = () => json(200, { root: "up", dir: "/run/up", entries, truncated: false, skipped: 0 });
    fireEvent.click(retry);
    await waitFor(() => expect(names()).toEqual(["a.txt"]));
  });

  it("five rows, then the rest; a list that is cut off says so", async () => {
    entries = Array.from({ length: 7 }, (_, i) => ent(`${PRE}f${i}.txt`, { mtime_unix: NOW - i }));
    truncated = true;
    show();
    await waitFor(() => expect(names()).toHaveLength(5));
    expect(screen.getByText(/The list is cut off/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show 2 more attached files" }));
    expect(names()).toEqual(["f0.txt", "f1.txt", "f2.txt", "f3.txt", "f4.txt", "f5.txt", "f6.txt"]);
  });

  it("a name is text; a PDF is downloaded, and a failure of that is said", async () => {
    entries = [ent(`${PRE}<b>x<b>\u202e.pdf`)];
    const err = vi.spyOn(toast, "err");
    const { container } = show();
    await waitFor(() => expect(names()).toEqual(["<b>x<b>\\u{202e}.pdf"]));
    expect(container.querySelector("b")).toBeNull();
    vi.stubGlobal("fetch", vi.fn(async () => json(404, { detail: "gone" })));
    fireEvent.click(screen.getByRole("button", { name: /^Download/ }));
    await waitFor(() => expect(err).toHaveBeenCalledWith("<b>x<b>\\u{202e}.pdf: gone"));
  });
});
