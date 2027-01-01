// @vitest-environment jsdom
// FILES2 - "You sent": one row for each file, from the moment it is added. Every name is invented.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const focus = vi.hoisted(() => ({ askFocus: vi.fn() }));
vi.mock("../focusIntent", async (orig) => ({ ...(await orig<typeof import("../focusIntent")>()), askFocus: focus.askFocus }));
import { toast } from "../../lib/toast";
import { answered, okAnswer } from "../attach/attach.testkit";
import { clearDrafts } from "../drafts";
import type { TermRailContextValue } from "../rail/context";
import { fakeDt } from "../upload.testkit";
import { FILE_MAX_BYTES, type TransportRequest, type TransportResponse } from "./filesApi";
import { FilesRail } from "./FilesRail";
import { daemonOf, ent, json, keptFile, media, mountIn, NOW, PRE, stubDialog, termRow, world, type World } from "./filesTab.testkit";
import { resetUploads, setUploadTransport } from "./uploadRunner";

let w: World;
/** Every upload, held until it is answered. */
let up: Array<{ req: TransportRequest; answer: (r: TransportResponse) => void }>;
const shaFor = (name: string): string => [...name].map((c) => c.charCodeAt(0).toString(16)).join("").slice(0, 12).padEnd(12, "0");
const nameOf = (r: TransportRequest): string => new URL(r.url, "http://x").searchParams.get("name")!;
const good = (r: TransportRequest): TransportResponse => {
  const stored = `${shaFor(nameOf(r))}-${nameOf(r)}`;
  return okAnswer({ ...answered(nameOf(r)), path: `/run/up/${stored}`, name: stored });
};
beforeEach(() => {
  stubDialog();
  focus.askFocus.mockClear();
  w = world();
  up = [];
  vi.stubGlobal("fetch", vi.fn(daemonOf(w)));
  setUploadTransport(
    (req) =>
      new Promise((answer, no) => {
        up.push({ req, answer });
        req.signal?.addEventListener("abort", () => no(new DOMException("aborted", "AbortError")));
      }),
  );
});
afterEach(() => {
  cleanup();
  clearDrafts();
  window.localStorage.clear();
  resetUploads();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const show = (ctx: Partial<TermRailContextValue> = {}) => mountIn({ harness: "bash", ...ctx }, <FilesRail mediaOptions={media} />);
const file = (name: string, size = 3): File => new File([new Uint8Array(size)], name);
const pick = async (...files: File[]): Promise<void> => {
  const input = screen.getByTestId("files-input");
  Object.defineProperty(input, "files", { value: files, configurable: true });
  await act(async () => void fireEvent.change(input));
};
const settle = (r: (typeof up)[number], with_: TransportResponse = good(r.req)) => act(async () => r.answer(with_));
const rows = (): HTMLElement[] => screen.queryAllByTestId("sent-row");
const said = (): string[] => rows().map((r) => `${r.querySelector(".kb-rlist__name")!.textContent}: ${r.querySelector(".kb-rlist__sub")!.textContent}`);
const row = (name: string): HTMLElement => rows().find((r) => r.querySelector(".kb-rlist__name")!.textContent === name)!;
const press = (at: HTMLElement, name: string) => act(async () => void fireEvent.click(within(at).getByRole("button", { name })));

describe("a file on its way", () => {
  it("is one row that stays the same one, from waiting to sent; the newest on top, one file at a time", async () => {
    show();
    await pick(file("a.txt"), file("b.txt"));
    expect(up).toHaveLength(1);
    const a = row("a.txt");
    act(() => up[0].req.onProgress?.(1, 4));
    expect(said()[0]).toBe("b.txt: Waiting");
    expect(within(a).getByTestId("files-progress")).toHaveProperty("value", 25);
    w.up = [ent(`${shaFor("a.txt")}-a.txt`)];
    await settle(up[0]);
    await waitFor(() => expect(a.dataset.state).toBe("sent"));
    expect(row("a.txt")).toBe(a);
    await settle(up[1]);
    await waitFor(() => expect(rows().map((r) => r.dataset.state)).toEqual(["sent", "sent"]));
    await waitFor(() => expect(w.pasted).toHaveLength(1));
    // Nothing goes with Enter, and the keyboard is on the prompt.
    expect(w.pasted[0]).not.toMatch(/[\r\n]/);
    expect(focus.askFocus).toHaveBeenCalledWith("t1");
  });

  it("Cancel, Try again and Remove stand on the row", async () => {
    show();
    await pick(file("a.txt"));
    await press(row("a.txt"), "Cancel a.txt");
    await waitFor(() => expect(said()).toEqual(["a.txt: Cancelled"]));
    expect(up[0].req.signal!.aborted).toBe(true);
    await press(row("a.txt"), "Try a.txt again");
    expect(up).toHaveLength(2);
    await settle(up[1], { status: 413, statusText: "", text: JSON.stringify({ type: "urn:kb:errors:terminal-upload-quota", detail: "q" }) });
    await waitFor(() => expect(said()[0]).toMatch(/^a\.txt: Not sent: Upload area is full/));
    await press(row("a.txt"), "Remove a.txt from the list");
    expect(rows()).toEqual([]);
    expect(screen.getByText("Nothing sent yet.")).toBeTruthy();
  });

  it("one that was there before Cancel says so", async () => {
    let land!: (r: TransportResponse) => void;
    setUploadTransport((req) => new Promise((res) => (land = () => res(good(req)))));
    show();
    await pick(file("a.txt"));
    await press(row("a.txt"), "Cancel a.txt");
    await act(async () => land({} as TransportResponse));
    await waitFor(() => expect(said()).toEqual(["a.txt: Sent before you cancelled"]));
    expect(w.pasted).toEqual([]);
  });

  it("an oversize or an empty file is refused with a toast and no request", async () => {
    const err = vi.spyOn(toast, "err");
    show();
    await pick({ name: "big.bin", size: FILE_MAX_BYTES + 1, type: "" } as File, file("empty.txt", 0));
    expect(up).toEqual([]);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/big\.bin: Over the 32 MiB/));
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/empty\.txt: That file is empty/));
    expect(rows()).toEqual([]);
  });
});

describe("many at once", () => {
  it("forty files, three of them refused: how far they are, then one button for the three", async () => {
    let again = false;
    setUploadTransport(async (req) => {
      await new Promise((r) => setTimeout(r, 1));
      return /^(7|8|9)\.txt$/.test(nameOf(req)) && !again ? { status: 503, statusText: "", text: "{}" } : good(req);
    });
    show();
    await pick(...Array.from({ length: 40 }, (_, i) => file(`${i}.txt`)));
    const line = screen.getByTestId("files-batch");
    await waitFor(() => expect(within(line).getByRole("status").textContent).toBe("3 not sent"));
    expect(rows()).toHaveLength(8);
    fireEvent.click(screen.getByRole("button", { name: "Show 32 more" }));
    expect(rows()).toHaveLength(40);
    const names = (): (string | null)[] => rows().map((r) => r.querySelector(".kb-rlist__name")!.textContent);
    const before = names();
    again = true;
    await act(async () => void fireEvent.click(within(line).getByRole("button", { name: "Try all again" })));
    await waitFor(() => expect(rows().filter((r) => r.dataset.state === "sent")).toHaveLength(40));
    expect(within(line).getByRole("status").textContent).toBe("40 sent");
    // No row has moved.
    expect(names()).toEqual(before);
  });

  it("Cancel all stops the one that runs and those that wait", async () => {
    show();
    await pick(file("a.txt"), file("b.txt"), file("c.txt"));
    const line = screen.getByTestId("files-batch");
    expect(within(line).getByRole("status").textContent).toBe("Sending 1 of 3");
    await act(async () => void fireEvent.click(within(line).getByRole("button", { name: "Cancel all" })));
    await waitFor(() => expect(rows().map((r) => r.dataset.state)).toEqual(["cancelled", "cancelled", "cancelled"]));
    expect(up).toHaveLength(1);
  });

  it("over ten files there is a field to find one", async () => {
    w.up = Array.from({ length: 11 }, (_, i) => ent(`${String(i).padStart(12, "0")}-n${i}.txt`, { mtime_unix: 1000 - i }));
    show();
    await waitFor(() => expect(rows()).toHaveLength(8));
    fireEvent.change(screen.getByRole("searchbox", { name: "Find by name" }), { target: { value: "N10" } });
    expect(rows().map((r) => r.querySelector(".kb-rlist__name")!.textContent)).toEqual(["n10.txt"]);
  });
});

describe("a file that is there", () => {
  it("is read from the terminal after a reload; the whole left part opens it, with the ways to the next one", async () => {
    await import("./FileLayer");
    w.up = [ent(`${PRE}a.txt`), ent(`${"b".repeat(12)}-b.txt`, { mtime_unix: 1 })];
    w.other = (u) => (u.includes("/file?") ? new Response("words") : null);
    show();
    const open = await screen.findByRole("button", { name: "Open a.txt" });
    fireEvent.click(open);
    const layer = await screen.findByTestId("see-layer");
    expect(within(layer).getByTestId("see-count").textContent).toBe("1 of 2");
    fireEvent.click(within(layer).getByTestId("see-next"));
    fireEvent.click(within(layer).getByTestId("see-close"));
    // The focus is on the row of the file he read last.
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Open b.txt" }));
  });

  it.each([
    ["claude", `@/run/up/${PRE}a.txt `],
    ["bash", `/run/up/${PRE}a.txt `],
  ])("goes on the prompt again from its row, as %s reads it", async (harness, text) => {
    w.up = [ent(`${PRE}a.txt`)];
    show({ harness });
    if (harness === "claude") await waitFor(() => expect(screen.getByRole("tab", { selected: true }).getAttribute("data-list")).toBe("sent"));
    await act(async () => void fireEvent.click(await screen.findByRole("button", { name: "Put a.txt on the prompt" })));
    await waitFor(() => expect(w.pasted).toEqual([text]));
  });

  it("a name is text", async () => {
    w.up = [ent(`${PRE}<b>x</b>\u202e.txt`)];
    const { container } = show();
    await waitFor(() => expect(rows()).toHaveLength(1));
    expect(container.querySelector("b")).toBeNull();
    expect(rows()[0].textContent).toContain("<b>x</b>\\u{202e}.txt");
  });

  it("a list that cannot be read says so and is asked again", async () => {
    let away = true;
    w.other = (u) => (away && u.includes("/ls?root=up") ? json(503, { detail: "away" }) : null);
    show();
    expect(await screen.findByText("Could not read the list.")).toBeTruthy();
    away = false;
    w.up = [ent(`${PRE}a.txt`)];
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(rows()).toHaveLength(1));
  });
});

it("a file added from kb is the newest row, above what was sent from this page before", async () => {
  w.kept = () => json(200, { items: [keptFile("old")], next_cursor: null, kb: "files", truncated: false });
  w.other = (u) => (u.includes("/kept/") ? new Response("words") : null);
  show();
  await pick(file("a.txt"));
  await settle(up[0]);
  await waitFor(() => expect(row("a.txt").dataset.state).toBe("sent"));
  fireEvent.click(screen.getByTestId("files-add"));
  fireEvent.click(screen.getByRole("button", { name: "From kb" }));
  await act(async () => void fireEvent.click(await screen.findByRole("button", { name: "Add old.txt" })));
  await waitFor(() => expect(up).toHaveLength(2));
  w.up = [ent(`${shaFor("old.txt")}-old.txt`, { mtime_unix: NOW }), ent(`${shaFor("a.txt")}-a.txt`)];
  await settle(up[1]);
  await waitFor(() => expect(rows().map((r) => r.querySelector(".kb-rlist__name")!.textContent)).toEqual(["old.txt", "a.txt"]));
});

it("a terminal that ends while he looks: what he sent is read from kb, or cannot be opened", async () => {
  const { qc } = show();
  await pick(file("a.txt"), file("b.txt"));
  await settle(up[0]);
  await settle(up[1]);
  await waitFor(() => expect(rows().map((r) => r.dataset.state)).toEqual(["sent", "sent"]));
  // kb kept the first alone.
  w.kept = () => json(200, { items: [keptFile("k", { name: "a.txt", sha256: shaFor("a.txt").padEnd(64, "0") })], next_cursor: null, kb: "files", truncated: false });
  w.terms = [termRow("t1", { pane_dead: true })];
  await act(async () => void qc.setQueryData(["terms"], w.terms));
  const open = (name: string): HTMLButtonElement => screen.getByRole("button", { name: `Open ${name}` }) as HTMLButtonElement;
  await waitFor(() => expect(open("a.txt").dataset.file).toContain("/kept/k"));
  expect(open("a.txt").disabled).toBe(false);
  expect(open("b.txt").disabled).toBe(true);
  expect(rows()).toHaveLength(2);
});

it("the phone's sheet goes once the file is on the prompt; nothing asks for the keyboard", async () => {
  const onPasted = vi.fn();
  show({ onPasted });
  await pick(file("a.txt"));
  await settle(up[0]);
  await waitFor(() => expect(onPasted).toHaveBeenCalled());
  expect(focus.askFocus).not.toHaveBeenCalled();
});

it("a write that failed leaves the file with its row, and the row says it", async () => {
  w.other = (u) => (u.endsWith("/paste") ? json(503, { detail: "no" }) : null);
  show();
  await pick(file("a.txt"));
  await settle(up[0]);
  await waitFor(() => expect(said()).toEqual(["a.txt: Not on the prompt yet"]));
  w.other = () => null;
  await press(row("a.txt"), "Put a.txt on the prompt");
  await waitFor(() => expect(said()[0]).not.toContain("Not on the prompt"));
});

it("a folder dropped on the tab is named; nothing is sent for it", async () => {
  const err = vi.spyOn(toast, "err");
  show();
  await act(async () => void fireEvent.drop(screen.getByTestId("files-rail"), { dataTransfer: fakeDt({ types: ["Files"], folders: ["stuff"] }) }));
  expect(err).toHaveBeenCalledWith("stuff is a folder. Choose its files, or send a zip.");
  expect(up).toEqual([]);
});

describe("Add", () => {
  it("opens in its place with the keyboard on its first line; Escape closes it and comes back", async () => {
    show();
    const add = screen.getByTestId("files-add");
    expect(screen.getByText("Goes on the prompt. You press Enter.")).toBeTruthy();
    fireEvent.click(add);
    expect(document.activeElement?.textContent).toBe("File");
    expect(within(screen.getByTestId("files-add-menu")).getAllByRole("button").map((b) => b.textContent)).toEqual(["File", "Text or link", "From kb"]);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByTestId("files-add-menu")).toBeNull();
    expect(document.activeElement).toBe(add);
  });

  it("an unfinished text stays, with a line that opens it", async () => {
    show();
    fireEvent.click(screen.getByTestId("files-add"));
    fireEvent.click(screen.getByRole("button", { name: "Text or link" }));
    fireEvent.change(screen.getByTestId("addtext-content"), { target: { value: "half a tho" } });
    fireEvent.keyDown(screen.getByTestId("addtext-content"), { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "Unfinished text" }));
    expect((screen.getByTestId("addtext-content") as HTMLTextAreaElement).value).toBe("half a tho");
  });
});
