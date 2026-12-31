// @vitest-environment jsdom
//
// Review changes, with the page's data hooks mocked and a fake daemon behind `fetch`.
import { useState, type ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const m = vi.hoisted(() => ({ terms: [] as unknown[], live: [] as unknown[] }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: m.terms, isLoading: false, isError: false }) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: m.live, loading: false }) }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));

import { mkLive, mkTerm } from "../hub/switchTestKit";
import { lineFact } from "../phone/lineFact";
import { ChangesView } from "./ChangesView";
import { resetReviewsForTest } from "./reviewStore";

const file = (path: string, over: object = {}): object => ({ path, status: "modified", added: 1, removed: 1, binary: false, stamp: "1", ...over });
const listed = (...files: object[]): object => ({ state: "listed", base_label: "abc1234", files, more: 0, unnamed: 0, truncated: false });
const state = (name: string): object => ({ ...listed(), state: name });
const diff = (path: string, start = 1): string =>
  `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -${start},3 +${start},3 @@\n one\n-two\n+zwei\n three\n`;

const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

let lists: Record<string, () => Response>;
let diffs: Record<string, string>;
let asked: string[];
let posts: { url: string; body: unknown }[];
let paste: () => Response;
let onClose: Mock<() => void>;
let startCopy: string | null;
let copies: unknown;

beforeEach(() => {
  localStorage.clear();
  resetReviewsForTest();
  lineFact.clear("t1");
  m.terms = [mkTerm("t1", { bracket_paste_flag: true })];
  m.live = [];
  lists = { head: () => json(200, listed(file("a.ts"), file("src/b.ts"))), branch: () => json(200, listed(file("a.ts"), file("old.ts"))) };
  diffs = {};
  asked = [];
  posts = [];
  paste = () => json(200, { entered: true });
  onClose = vi.fn<() => void>();
  startCopy = null;
  copies = { state: "not-a-repo", copies: [], more: 0 };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://kb.test");
      if (init?.method === "POST") {
        posts.push({ url: url.pathname, body: JSON.parse(String(init.body)) });
        return url.pathname.endsWith("/paste") ? paste() : json(201, { rev: 1, items: [] });
      }
      asked.push(`${url.pathname}${url.search}`);
      if (url.pathname === "/api/terms/t1/changes") return lists[`${url.searchParams.get("base") ?? "head"}${url.searchParams.has("copy") ? " copy" : ""}`]();
      if (url.pathname === "/api/terms/t1/copies") return json(200, copies);
      if (url.pathname === "/api/terms/t1/diff") {
        const path = url.searchParams.get("path") ?? "";
        return json(200, { state: "diff", diff: diffs[path] ?? diff(path), bytes: 1, truncated: false });
      }
      return json(404, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** The page: the copy that is shown is in its address. */
function Page(): ReactElement {
  const [copy, setCopy] = useState<string | null>(startCopy);
  return <ChangesView termId="t1" copy={copy} onCopy={setCopy} onClose={onClose} />;
}
const tree = (qc: QueryClient) => (
  <QueryClientProvider client={qc}>
    <Page />
  </QueryClientProvider>
);
function mount() {
  const qc = new QueryClient();
  const r = render(tree(qc));
  return { again: () => r.rerender(tree(qc)) };
}
const section = (path: string): HTMLElement => document.querySelector<HTMLElement>(`[data-testid="review-file"][data-path="${path}"]`)!;
const line = (path: string, at: number): HTMLElement => section(path).querySelector<HTMLElement>(`[data-line="${at}"]`)!;
/** The lines of a.ts: 0 the hunk, 1 " one", 2 "-two", 3 "+zwei", 4 " three". */
const ready = async (path = "a.ts"): Promise<void> => void (await waitFor(() => expect(line(path, 3)).toBeTruthy()));
const field = (): HTMLTextAreaElement => screen.getByTestId("review-comment-field") as HTMLTextAreaElement;
const type = (text: string): void => void fireEvent.change(field(), { target: { value: text } });
const press = (key: string): void => void fireEvent.keyDown(document.activeElement!, { key });
function write(path: string, at: number, text: string): void {
  fireEvent.click(line(path, at));
  type(text);
  fireEvent.click(screen.getByTestId("review-comment-save"));
}
const openPanel = (): void => void fireEvent.click(screen.getByTestId("review-comments"));
const said = (): string => screen.getByTestId("review-said").textContent ?? "";

const MESSAGE = "Please look at these points in the changes:\n\n1. a.ts:2\n```\nzwei\n```\nwrong word";

describe("the list", () => {
  it("shows every file with its lines, and reads them against the chosen base", async () => {
    mount();
    await ready("src/b.ts");
    expect(screen.getAllByTestId("review-list-file").map((b) => b.dataset.goto)).toEqual(["a.ts", "src/b.ts"]);
    expect(asked).toContain("/api/terms/t1/diff?path=src%2Fb.ts&base=head");
    fireEvent.click(screen.getByTestId("review-base-branch"));
    await ready("old.ts");
    expect(asked).toContain("/api/terms/t1/diff?path=old.ts&base=branch");
    expect(section("src/b.ts")).toBeNull();
  });

  it.each([
    ["listed", "No changes"],
    ["not-a-repo", "Not a git folder"],
    ["no-git", "git is not installed"],
    ["no-base", "Nothing to compare with"],
    ["on-base", "Nothing committed on this branch yet"],
    ["runner-too-old", "Update kb-term on the host"],
  ])("says what %s means", async (name, title) => {
    lists.head = () => json(200, state(name));
    mount();
    expect(await screen.findByText(title)).toBeTruthy();
  });

  it("says that it failed, and tries again when asked", async () => {
    const good = lists.head;
    lists.head = () => json(503, { title: "down" });
    mount();
    expect(await screen.findByText("Terminal runner unavailable")).toBeTruthy();
    lists.head = good;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await ready();
  });

  it("asks for no text of a binary file and of a folder", async () => {
    lists.head = () => json(200, listed(file("p.png", { binary: true, added: null, removed: null }), file("new/", { status: "untracked", count: 80 })));
    mount();
    await waitFor(() => expect(section("p.png")).toBeTruthy());
    expect(section("p.png").textContent).toContain("A binary file.");
    expect(section("new/").textContent).toContain("A new folder with 80 files");
    expect(asked.filter((u) => u.includes("/diff"))).toEqual([]);
  });

  it("a file that was seen is folded, and is not seen any more once it was written again", async () => {
    mount();
    await ready();
    const tick = (): HTMLInputElement => within(section("a.ts")).getByTestId("review-seen") as HTMLInputElement;
    fireEvent.click(tick());
    expect(tick().checked).toBe(true);
    expect(line("a.ts", 3)).toBeNull();
    lists.head = () => json(200, listed(file("a.ts", { stamp: "2" }), file("src/b.ts")));
    fireEvent.click(screen.getByTestId("review-refresh"));
    await waitFor(() => expect(tick().checked).toBe(false));
    await ready();
  });

  it("offers the new state when the agent wrote meanwhile, and changes nothing before it is asked", async () => {
    const { again } = mount();
    await ready();
    lists.head = () => json(200, listed(file("a.ts"), file("later.ts"), file("src/b.ts")));
    m.live = [mkLive("s-t1", { state: "working" })];
    again();
    await screen.findByTestId("review-newer");
    expect(section("later.ts")).toBeNull();
    fireEvent.click(screen.getByTestId("review-newer-show"));
    await waitFor(() => expect(section("later.ts")).toBeTruthy());
    expect(screen.queryByTestId("review-newer")).toBeNull();
  });
});

describe("comments", () => {
  it("one is written on several lines with Shift and the arrows", async () => {
    mount();
    await ready();
    line("a.ts", 3).focus();
    fireEvent.keyDown(line("a.ts", 3), { key: "ArrowDown", shiftKey: true });
    expect(document.activeElement).toBe(line("a.ts", 4));
    fireEvent.click(line("a.ts", 4));
    type("both are wrong");
    fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true });
    expect(screen.getByTestId("review-comment").textContent).toContain("Lines 2 to 3");
    openPanel();
    expect((screen.getByTestId("review-message") as HTMLTextAreaElement).value).toContain("1. a.ts:2-3\n```\nzwei\nthree\n```\nboth are wrong");
  });

  it("text that was not saved outlives a reload, is marked, and is not in the message", async () => {
    mount();
    await ready();
    fireEvent.click(line("a.ts", 3));
    type("half a tho");
    cleanup();
    resetReviewsForTest();
    mount();
    await ready();
    expect(screen.getByTestId("review-comment-text").textContent).toBe("half a tho");
    expect(screen.getByTestId("review-comment-unsaved")).toBeTruthy();
    openPanel();
    expect(screen.queryByTestId("review-message")).toBeNull();
    expect(screen.getByTestId("review-unsaved")).toBeTruthy();
  });

  it("goes with its line when that moves, and says so when the line is gone", async () => {
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    diffs["a.ts"] = diff("a.ts", 11);
    lists.head = () => json(200, listed(file("a.ts", { stamp: "2" })));
    fireEvent.click(screen.getByTestId("review-refresh"));
    await waitFor(() => expect(screen.getByTestId("review-comment").textContent).toContain("Line 12"));
    diffs["a.ts"] = diff("a.ts", 11).replace("zwei", "deux");
    lists.head = () => json(200, listed(file("a.ts", { stamp: "3" })));
    fireEvent.click(screen.getByTestId("review-refresh"));
    expect((await screen.findByTestId("review-comment-lost")).textContent).toContain("The line has changed");
    expect(screen.getByTestId("review-comment").textContent).toContain("+zwei");
  });

  it("stays in sight when its file leaves the list", async () => {
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    lists.head = () => json(200, listed(file("src/b.ts")));
    fireEvent.click(screen.getByTestId("review-refresh"));
    expect((await screen.findByTestId("review-orphans")).textContent).toContain("wrong word");
  });

  it("a deleted one can be taken back", async () => {
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    fireEvent.click(screen.getByTestId("review-comment-delete"));
    expect(screen.queryByTestId("review-comment")).toBeNull();
    fireEvent.click(screen.getByTestId("review-undo"));
    expect(screen.getByTestId("review-comment-text").textContent).toBe("wrong word");
  });
});

describe("sending", () => {
  it("sends the shown text once, only while the terminal is free, and files the comments under Sent", async () => {
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    expect((screen.getByTestId("review-message") as HTMLTextAreaElement).value).toBe(MESSAGE);
    fireEvent.click(screen.getByTestId("review-send-now"));
    fireEvent.click(screen.getByTestId("review-send-now"));
    await waitFor(() => expect(said()).toBe("Sent."));
    expect(posts).toEqual([{ url: "/api/terms/t1/paste", body: { text: MESSAGE, enter: true, if_free: true } }]);
    expect(screen.queryByTestId("review-comment")).toBeNull();
    fireEvent.click(screen.getByTestId("review-sent-keep"));
    expect(screen.getByTestId("review-comment-text").textContent).toBe("wrong word");
  });

  it("a terminal that asks something takes nothing, and the comments stay", async () => {
    paste = () => json(409, { type: "urn:kb:errors:term-blocked", title: "Conflict", detail: "blocked" });
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    fireEvent.click(screen.getByTestId("review-send-now"));
    await waitFor(() => expect(said()).toContain("Answer that first."));
    expect(screen.getByTestId("review-comment-text").textContent).toBe("wrong word");
    expect(screen.queryByTestId("review-sent")).toBeNull();
  });

  it("without a clear answer the comments are filed, and the text can be looked at", async () => {
    paste = () => json(502, { title: "Bad Gateway" });
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    fireEvent.click(screen.getByTestId("review-send-now"));
    await waitFor(() => expect(screen.getByTestId("review-sent").dataset.how).toBe("unknown"));
  });

  it("an edited message is sent as it reads, and says when the comments moved on", async () => {
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    fireEvent.change(screen.getByTestId("review-message"), { target: { value: "Only this." } });
    write("src/b.ts", 3, "here too");
    expect(screen.getByTestId("review-message-edited").textContent).toContain("your comments changed after that");
    fireEvent.click(screen.getByTestId("review-send-now"));
    await waitFor(() => expect(posts.map((p) => p.body)).toEqual([{ text: "Only this.", enter: true, if_free: true }]));
  });

  it("while the agent works the message can wait for it, and is not typed", async () => {
    m.live = [mkLive("s-t1", { state: "working" })];
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    fireEvent.click(screen.getByTestId("review-send-done"));
    await waitFor(() => expect(screen.getByTestId("review-sent").dataset.how).toBe("waits"));
    expect(posts).toEqual([{ url: "/api/term-prompts/t1", body: { text: MESSAGE, arm: "t1" } }]);
  });

  it("an ended terminal can be read and not be written to, and says why", async () => {
    m.terms = [mkTerm("t1", { pane_dead: true })];
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    expect(screen.getByTestId("review-send-off").textContent).toContain("not running");
    fireEvent.click(screen.getByTestId("review-send-now"));
    fireEvent.click(screen.getByTestId("review-send-done"));
    expect(posts).toEqual([]);
  });
});

describe("keys", () => {
  /** jsdom has no layout: every file is 1000 px high, and scrolling to something puts it at the top. */
  function layout(): void {
    let scrolled = 0;
    const topOf = (el: Element): number => {
      const its = el.closest("[data-path]");
      return its === null ? 0 : [...document.querySelectorAll("[data-path]")].indexOf(its) * 1_000 - scrolled;
    };
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const top = topOf(this);
      return { top, bottom: top + 800, left: 0, right: 0, width: 0, height: 800, x: 0, y: top } as DOMRect;
    });
    Element.prototype.scrollIntoView = function (this: Element): void {
      scrolled += topOf(this);
    };
  }
  const at = (): string | undefined => document.activeElement?.closest<HTMLElement>("[data-path]")?.dataset.path;
  beforeEach(layout);
  afterEach(() => void Reflect.deleteProperty(Element.prototype, "scrollIntoView"));

  it("n and p go by file, j and k by change, c comments, x marks and goes on", async () => {
    mount();
    await ready();
    await ready("src/b.ts");
    press("n");
    expect(at()).toBe("src/b.ts");
    press("p");
    expect(at()).toBe("a.ts");
    press("j");
    expect(document.activeElement).toBe(line("a.ts", 2));
    press("j");
    expect(document.activeElement).toBe(line("src/b.ts", 2));
    press("k");
    expect(document.activeElement).toBe(line("a.ts", 2));
    press("c");
    expect(document.activeElement).toBe(field());
    expect(field().getAttribute("aria-label")).toBe("Comment. Removed line 2 of a.ts");
    // In a field a letter is a letter.
    press("n");
    expect(document.activeElement).toBe(field());
    press("Escape");
    press("x");
    expect(section("a.ts").dataset.seen).toBe("");
    expect(at()).toBe("src/b.ts");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("Escape closes only what is on top and keeps the text", async () => {
    mount();
    await ready();
    openPanel();
    fireEvent.click(line("a.ts", 3));
    type("half a tho");
    press("Escape");
    expect(screen.queryByTestId("review-comment-field")).toBeNull();
    expect(screen.getByTestId("review-comment-text").textContent).toBe("half a tho");
    expect(screen.getByTestId("review-panel")).toBeTruthy();
    press("Escape");
    expect(screen.queryByTestId("review-panel")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    press("Escape");
    press("Escape");
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

it("on a phone the files are in a sheet, and choosing one closes it", async () => {
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: true, media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList);
  mount();
  await ready();
  expect(screen.queryByTestId("review-list")).toBeNull();
  fireEvent.click(screen.getByTestId("review-files"));
  fireEvent.click(screen.getAllByTestId("review-list-file")[1]);
  await waitFor(() => expect(screen.queryByTestId("review-list")).toBeNull());
  await waitFor(() => expect(document.activeElement?.closest<HTMLElement>("[data-path]")?.dataset.path).toBe("src/b.ts"));
});

describe("another copy", () => {
  const COPY = "00000000000000bb";
  const place = { folder: "/w/login-page", name: "login-page", main: false, branch: "fix/login", commits: 0, default_branch: false };
  const row = (id: string, name: string, over: object = {}): object => ({ id, name, folder: `/w/${name}`, main: false, own: false, branch: name, committed_at: null, ...over });
  beforeEach(() => {
    copies = { state: "listed", copies: [row("00000000000000aa", "garden", { main: true, own: true, branch: "main" }), row(COPY, "login-page")], more: 0 };
    lists["head copy"] = () => json(200, { ...listed(file("a.ts")), place });
  });

  it("is offered where nothing changed, and named in the title", async () => {
    lists.head = () => json(200, listed());
    mount();
    expect(await screen.findByText("No changes here")).toBeTruthy();
    expect(screen.getByText(/The work may be in a copy\./)).toBeTruthy();
    fireEvent.click(screen.getByTestId("copy-choice-open"));
    fireEvent.click(screen.getAllByTestId("copy-choice-item")[1]);
    await ready();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Changes in login-page");
    expect(asked).toContain(`/api/terms/t1/changes?base=head&copy=${COPY}`);
    expect(asked).toContain(`/api/terms/t1/diff?path=a.ts&base=head&copy=${COPY}`);
  });

  it("a comment in it names its folder, and is not drawn in the file of the same name elsewhere", async () => {
    startCopy = COPY;
    mount();
    await ready();
    write("a.ts", 3, "wrong word");
    openPanel();
    expect((screen.getByTestId("review-message") as HTMLTextAreaElement).value).toBe(
      "Please look at these points in the changes:\n\nIn the folder /w/login-page:\n\n1. a.ts:2\n```\nzwei\n```\nwrong word",
    );
    cleanup();
    startCopy = null;
    mount();
    await ready();
    expect(within(section("a.ts")).queryByTestId("review-comment")).toBeNull();
    expect(screen.getByTestId("review-orphans").textContent).toContain("Written in login-page:");
  });

  it("committed work is said to be in the other list, not missing", async () => {
    startCopy = COPY;
    lists["head copy"] = () => json(200, { ...listed(), place: { ...place, commits: 3 } });
    mount();
    expect(await screen.findByText("Everything is committed")).toBeTruthy();
    expect(screen.queryByTestId("copy-choice")).toBeNull();
  });

  it("one that cannot be read says so and offers the others", async () => {
    startCopy = COPY;
    lists["head copy"] = () => json(404, { title: "Not Found" });
    mount();
    expect(await screen.findByText("This copy cannot be read now")).toBeTruthy();
    expect(await screen.findByTestId("copy-choice-open")).toBeTruthy();
  });
});
