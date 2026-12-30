// @vitest-environment jsdom
// FILESTAB - "Attached to this terminal": read from the terminal's own folder, the same for every program.
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "../../lib/toast";
import { idle, until } from "../attach/attach.testkit";
import { AttachedSection } from "./AttachedSection";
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
