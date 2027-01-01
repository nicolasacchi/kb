// @vitest-environment jsdom
// FILES2 - "All files of the project": the large layer, its small menu, the other folders and Keep. Names are invented.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import ConfirmProvider from "../../components/ConfirmProvider";
import { toast } from "../../lib/toast";
import { clearDrafts } from "../drafts";
import type { TermRailContextValue } from "../rail/context";
import { daemonOf, ent, json, listing, media, mountIn, stubDialog, world, type World } from "./filesTab.testkit";
import { ProjectFiles } from "./ProjectFiles";

const LABELS = [
  { index: 0, label: "reports" },
  { index: 1, label: "Data Files" },
];
const problem = (status: number, type: string, detail: string) => json(status, { type, detail, title: detail });

let w: World;
const onClose = vi.fn();
beforeAll(async () => {
  await import("./FileLayer");
}, 60_000);
beforeEach(() => {
  stubDialog();
  onClose.mockClear();
  w = world({ folder: () => json(200, listing([ent("a.txt")])) });
  vi.stubGlobal("fetch", vi.fn(daemonOf(w)));
});
afterEach(() => {
  cleanup();
  clearDrafts();
  window.localStorage.clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const show = (ctx: Partial<TermRailContextValue> = {}) =>
  mountIn(
    { cwd: "/w", ...ctx },
    <ConfirmProvider>
      <ProjectFiles onClose={onClose} mediaOptions={media} />
    </ConfirmProvider>,
  );
const names = (): string[] => screen.queryAllByTestId("files-entry").map((r) => r.querySelector(".kb-rlist__name")!.textContent!);
const reads = (): string[] => w.asked.map(([, u]) => u).filter((u) => u.includes("/ls?root"));
const menu = (): void => void fireEvent.click(screen.getByTestId("files-more"));

describe("the project's folder", () => {
  it("lists in the server's order, hides dotfiles until asked, goes into a folder and back", async () => {
    w.folder = (_, path) => json(200, listing(path === "src" ? [ent("deep.ts")] : [ent("src", { kind: "dir" }), ent("z.txt"), ent(".hid", { hidden: true }), ent("a.txt")]));
    show();
    await waitFor(() => expect(names()).toEqual(["src/", "z.txt", "a.txt"]));
    menu();
    fireEvent.click(screen.getByLabelText("Show hidden files"));
    expect(names()).toEqual(["src/", "z.txt", ".hid", "a.txt"]);
    fireEvent.click(screen.getByRole("button", { name: "Open src/" }));
    await waitFor(() => expect(names()).toEqual(["deep.ts"]));
    expect(reads().at(-1)).toBe("/api/terms/t1/ls?root=cwd&path=src");
    fireEvent.click(screen.getByRole("button", { name: "Up one level" }));
    await waitFor(() => expect(names()).toHaveLength(4));
  });

  it("is where it was left", async () => {
    w.folder = (_, path) => json(200, listing(path === "src" ? [ent("deep.ts")] : [ent("src", { kind: "dir" })]));
    const first = show();
    fireEvent.click(await screen.findByRole("button", { name: "Open src/" }));
    await screen.findByText("deep.ts");
    first.unmount();
    show();
    expect(await screen.findByText("deep.ts")).toBeTruthy();
  });

  it("on a computer the file stands beside the list; on a phone it lies over it and goes with its own Close", async () => {
    w.other = (u) => (u.includes("/file?") ? new Response("some words") : null);
    show();
    expect(await screen.findByText("Choose a file to read it here.")).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: "Open a.txt" }));
    const beside = await screen.findByTestId("see-layer");
    expect(beside.tagName).toBe("SECTION");
    expect(within(beside).queryByTestId("see-close")).toBeNull();
    expect(screen.getByRole("button", { name: "Open a.txt" }).getAttribute("aria-current")).toBe("true");
    expect(await within(beside).findByText("some words")).toBeTruthy();
    fireEvent.keyDown(within(beside).getByTestId("see-body"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    cleanup();
    show({ onPasted: () => undefined });
    fireEvent.click(await screen.findByRole("button", { name: "Open a.txt" }));
    const over = await screen.findByTestId("see-layer");
    expect(over.tagName).toBe("DIALOG");
    fireEvent.click(within(over).getByTestId("see-close"));
    expect(screen.queryByTestId("see-layer")).toBeNull();
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Open a.txt" }));
  });

  it("puts a path on the prompt, quoted and with no Enter, and is out of the way then", async () => {
    w.folder = () => json(200, listing([ent("it's $(here) x.txt")]));
    show();
    await act(async () => void fireEvent.click(await screen.findByRole("button", { name: /^Put it's/ })));
    await waitFor(() => expect(w.pasted).toHaveLength(1));
    expect(w.pasted[0]).toContain(`'/w/it'\\''s $(here) x.txt'`);
    expect(w.pasted[0]).not.toMatch(/[\r\n]/);
    expect(onClose).toHaveBeenCalled();
  });

  it("a path with a line break is not pasted", async () => {
    const err = vi.spyOn(toast, "err");
    w.folder = () => json(200, listing([ent("a\nb.txt")]));
    show();
    await act(async () => void fireEvent.click(await screen.findByRole("button", { name: /^Put a/ })));
    await waitFor(() => expect(err).toHaveBeenCalled());
    expect(w.pasted).toEqual([]);
  });

  it("says when it is not whole; Refresh asks once more, and nothing asks by itself", async () => {
    show();
    await screen.findByText("a.txt");
    expect(screen.queryByTestId("files-truncated")).toBeNull();
    w.folder = () => json(200, listing([ent("a.txt")], { truncated: true, skipped: 2 }));
    fireEvent.click(screen.getByTestId("files-refresh"));
    expect((await screen.findByTestId("files-skipped")).textContent).toContain("2 items left out");
    expect(screen.getByTestId("files-truncated")).toBeTruthy();
    expect(reads()).toHaveLength(2);
  });

  it.each([
    [403, "urn:kb:errors:terminal-outside-root", "Outside the allowed folder"],
    [422, "urn:kb:errors:terminal-not-a-file", "Not a regular file or folder"],
    [503, "urn:kb:errors:terminal-runner", "The terminal's runner is not reachable"],
    [500, "about:blank", "Could not read the folder"],
  ])("an answer of %i has its own words", async (status, type, words) => {
    w.folder = () => problem(status, type, "why");
    show();
    expect(await screen.findByText(words)).toBeTruthy();
    w.folder = () => json(200, listing([]));
    fireEvent.click(document.querySelector('[data-kb-action="retry"]')!);
    expect(await screen.findByText("This folder is empty")).toBeTruthy();
  });

  it("a name is text", async () => {
    w.folder = () => json(200, listing([ent("<img src=x>\u202e.txt")]));
    show();
    await waitFor(() => expect(names()).toEqual(["<img src=x>\\u{202e}.txt"]));
    expect(document.querySelector("img")).toBeNull();
  });
});

describe("the other folders", () => {
  beforeEach(() => {
    w.folder = (root) => json(200, listing([ent(root === "browse:1" ? "sheet.csv" : "a.txt")], { root, dir: "", browse_roots: LABELS }));
  });
  const go = async (n: number): Promise<void> => {
    await screen.findByTestId("files-entry");
    menu();
    fireEvent.click(await screen.findByTestId(`files-root-browse-${n}`));
  };

  it("without any the menu has the hidden files alone", async () => {
    w.folder = () => json(200, listing([ent("a.txt")]));
    show();
    await screen.findByText("a.txt");
    menu();
    expect(screen.queryByRole("group", { name: "Location" })).toBeNull();
  });

  it("are asked for by their number and named by their label; nothing of them goes on the prompt or is kept", async () => {
    w.other = (u) => (u.includes("/file?") ? new Response("1,2") : null);
    show();
    await go(1);
    await screen.findByText("sheet.csv");
    expect(reads().at(-1)).toBe("/api/terms/t1/ls?root=browse:1&path=");
    expect(within(screen.getByTestId("files-crumbs")).getByText("Data Files")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /on the prompt$/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open sheet.csv" }));
    const see = await screen.findByTestId("see-layer");
    expect(within(see).getByTestId("see-save")).toBeTruthy();
    expect(within(see).queryByText("Keep in kb")).toBeNull();
    expect(within(see).queryByText("Put on the prompt")).toBeNull();
    // The way back.
    fireEvent.click(screen.getByTestId("files-root-cwd"));
    expect(await screen.findByText("a.txt")).toBeTruthy();
  });

  it.each([
    [403, "urn:kb:errors:terminal-denied", "Not shown: keys, .env files and git objects are never served"],
    [404, "urn:kb:errors:terminal-unknown-root", "That folder is no longer configured"],
    [501, "urn:kb:errors:terminal-runner-too-old", "The terminal runner is too old for other folders"],
  ])("a refusal of %i says why", async (status, type, words) => {
    const ok = w.folder;
    w.folder = (root, path) => (root === "browse:0" ? problem(status, type, "d") : ok(root, path));
    show();
    await go(0);
    expect(await screen.findByText(words)).toBeTruthy();
    const home = document.querySelector('[data-kb-action="cwd"]');
    if (home === null) return;
    fireEvent.click(home);
    expect(await screen.findByText("a.txt")).toBeTruthy();
  });
});

describe("Keep in kb", () => {
  const kept = { status: "stored", reason: null, id: "k1", stub_rel: "u/k1.html", created: true, inlined: false };
  let bodies: unknown[];
  let answer: () => Response;
  beforeEach(() => {
    bodies = [];
    answer = () => json(200, { name: "a.txt", bytes: 12, sha256: "s", kb: kept });
    w.other = (u, init) => {
      if (u.includes("/file?")) return new Response("some words");
      if (init?.method !== "POST" || !u.endsWith("/keep")) return null;
      bodies.push(JSON.parse(String(init.body)));
      return answer();
    };
  });
  const ask = async (): Promise<HTMLElement> => {
    show();
    fireEvent.click(await screen.findByRole("button", { name: "Open a.txt" }));
    fireEvent.click(within(await screen.findByTestId("see-layer")).getByRole("button", { name: "Keep in kb" }));
    return [...document.querySelectorAll<HTMLElement>("dialog")].find((d) => d.textContent!.includes("Keep a.txt in kb?"))!;
  };
  const yes = (d: HTMLElement) => act(async () => void fireEvent.click(within(d).getByRole("button", { name: "Keep in kb" })));

  it("asks once, does not make the text searchable unless he says so, and remembers it", async () => {
    const d = await ask();
    const tick = within(d).getByTestId("files-keep-index") as HTMLInputElement;
    expect(tick.checked).toBe(false);
    fireEvent.click(tick);
    await yes(d);
    await waitFor(() => expect(bodies).toEqual([{ path: "a.txt", root: "cwd", index: true }]));
    cleanup();
    expect((within(await ask()).getByTestId("files-keep-index") as HTMLInputElement).checked).toBe(true);
  });

  it("a No keeps nothing", async () => {
    const d = await ask();
    await act(async () => void fireEvent.click(within(d).getByRole("button", { name: "Cancel" })));
    expect(bodies).toEqual([]);
  });

  it("what kb could not keep is said", async () => {
    const err = vi.spyOn(toast, "err");
    answer = () => json(200, { name: "a.txt", bytes: 12, sha256: "s", kb: { ...kept, status: "skipped", reason: "quota", stub_rel: null } });
    await yes(await ask());
    await waitFor(() => expect(err).toHaveBeenCalledWith("a.txt: Only in this terminal: kb has no room for more files"));
  });
});
