// @vitest-environment jsdom
// FILES2 - "For you": its rows, how each is opened, and that nothing moves while he looks. Every name is invented.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
const daemon = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
}));
import type { TermRailContextValue } from "../rail/context";
import { knowledgeKey } from "../rail/knowledge/useKnowledge";
import { FilesRail } from "./FilesRail";
import { useFilesMark } from "./useForYou";
import { daemonOf, doc, json, media, mountIn, NOW, stubDialog, termRow, world, type World } from "./filesTab.testkit";

const iso = (secs: number): string => new Date(secs * 1000).toISOString();
const says = (text: string) => ({ item: "Prose", text });
const write = (path: string) => ({ item: "ToolCall", name: "Write", kind: "other", headline: "", input_view: { kind: "Small", pretty: "" }, result: { preview: "", is_error: false, raw: "" }, unpaired: false, path_for_link: path });
const image = (n: number) => ({ item: "Image", mime: "image/png", sha256: n.toString(16).padStart(64, "0"), inline_bytes: null, width: null, height: null });
const turn = (n: number, role: string, at: number, items: unknown[]) => ({ id: `t-${String(n).padStart(12, "0")}`, ordinal: n, role, ts: iso(at), sidechain: false, agent_id: null, items, raw_lines: [n] });
const recent = (...paths: string[]) =>
  json(200, { since_unix: 0, truncated: false, skipped: 0, entries: paths.map((path) => ({ path, name: path.slice(path.lastIndexOf("/") + 1), bytes: 2048, mtime_unix: NOW - 200 })) });

let w: World;
beforeAll(async () => {
  await import("./FileLayer");
}, 60_000);
beforeEach(() => {
  stubDialog();
  daemon.identity = { terminal: { files: { kb: "files" } } };
  w = world();
  vi.stubGlobal("fetch", vi.fn(daemonOf(w)));
  // The list is open whatever is in it.
  window.localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: 0, seen: {}, open: { "files t1": "foryou" } }));
});
afterEach(() => {
  cleanup();
  window.localStorage.clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
const show = (ctx: Partial<TermRailContextValue> = {}) => mountIn({ sid: "s1", cwd: "/w", ...ctx }, <FilesRail mediaOptions={media} />);
const rows = (): HTMLElement[] => screen.queryAllByTestId("foryou-row");
const said = (): string[] => rows().map((r) => `${r.querySelector(".kb-rlist__name")!.textContent}: ${r.querySelector(".kb-rlist__sub")!.textContent}`);
const ready = (n: number) => waitFor(() => expect(rows()).toHaveLength(n));

describe.each(["claude", "omp"])("with %s", (harness) => {
  it("the documents of the session in kb: a draft says so; memories and the pages about kept files are not here", async () => {
    w.docs = [
      doc("notes", "handoff/plan one.html"),
      doc("notes", "ideas/a.html", { mtime_unix: NOW - 900 }),
      doc("mem", "facts/c.md"),
      doc("notes", "remembered.md", { kb_salience: 0.5 }),
      doc("files", "u/shot.png.html"),
    ];
    show({ harness });
    await ready(2);
    expect(said()).toEqual(["T handoff/plan one.html: Draft in kb 12m ago", "T ideas/a.html: In kb 15m ago"]);
    fireEvent.click(screen.getByRole("button", { name: "Open T handoff/plan one.html" }));
    const layer = await screen.findByTestId("see-layer");
    // The page itself, on its own address, in the reader's frame; its comments are a press away.
    const frame = within(layer).getByTestId("see-kb") as HTMLIFrameElement;
    expect(frame.src).toContain("notes--notes-handoff");
    expect(frame.getAttribute("sandbox")).not.toBe("");
    expect(within(layer).getByRole("link", { name: "Open in kb" }).getAttribute("href")).toBe("/a/notes/handoff/plan%20one.html");
    expect(within(layer).queryByTestId("see-save")).toBeNull();
  });

  it("a page it wrote and named is here, drawn when it is opened; what it only changed is not", async () => {
    w.turns = [turn(1, "human", NOW - 300, [says("make a report")]), turn(2, "assistant", NOW - 250, [write("/w/out/report.html"), says("The report is out/report.html.")])];
    w.recent = () => recent("out/report.html", "src/a.ts");
    w.other = (u) => (u.includes("/file?") ? new Response("<h1>Report</h1>") : null);
    show({ harness });
    await ready(1);
    expect(said()).toEqual(["report.html: 2.0 KiB 3m ago"]);
    fireEvent.click(screen.getByRole("button", { name: "Open report.html" }));
    const page = await screen.findByTestId("see-page");
    expect(page.getAttribute("sandbox")).toBe("");
    expect(screen.getByRole("button", { name: "Put on the prompt" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Download" })).toBeTruthy();
  });
});

it("omp: many pictures of one turn are one row that opens the first; the arrows go on", async () => {
  w.turns = [turn(1, "human", NOW - 300, [says("draw")]), turn(2, "assistant", NOW - 250, [1, 2, 3, 4, 5].map(image))];
  w.other = (u) => (u.includes("/media/") ? new Response(new Uint8Array(8)) : null);
  show({ harness: "omp" });
  await ready(1);
  expect(said()[0]).toMatch(/^5 pictures: /);
  fireEvent.click(screen.getByRole("button", { name: "Open 5 pictures" }));
  expect((await screen.findByTestId("see-count")).textContent).toBe("1 of 5");
  await waitFor(() => expect(screen.getByTestId("see-body").querySelector("img")).not.toBeNull());
});

it("what arrives while he looks waits behind a line; no row moves until he asks", async () => {
  w.docs = [doc("notes", "one.html")];
  const { qc } = show();
  await ready(1);
  const first = rows()[0];
  w.docs = [doc("notes", "two.html", { mtime_unix: NOW }), ...w.docs];
  await act(() => qc.refetchQueries({ queryKey: knowledgeKey("memories", "s1") }));
  const line = await screen.findByRole("button", { name: "1 new. Show" });
  expect(rows()).toEqual([first]);
  fireEvent.click(line);
  expect(said().map((s) => s.split(":")[0])).toEqual(["T two.html", "T one.html"]);
});

it("a terminal that has ended: its files can be opened after Resume, its documents now", async () => {
  w.terms = [termRow("t1", { pane_dead: true })];
  w.docs = [doc("notes", "one.html")];
  w.turns = [turn(1, "human", NOW - 300, [says("make a report")]), turn(2, "assistant", NOW - 250, [write("/w/report.html"), says("See report.html.")])];
  w.recent = () => recent("report.html");
  const { qc } = show();
  qc.setQueryData(["terms"], w.terms);
  await waitFor(() => expect(said()).toContain("report.html: Can be opened after Resume"));
  expect((screen.getByRole("button", { name: "Open report.html" }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: "Open T one.html" }) as HTMLButtonElement).disabled).toBe(false);
});

it("a list that cannot be read says so, and a session that was not saved yet is empty", async () => {
  w.view = () => json(500, {});
  show();
  expect(await screen.findByText("Could not read the list.")).toBeTruthy();
  w.view = () => json(200, { turns: [] });
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(await screen.findByText("Nothing to see yet. What the agent wants to show you comes here.")).toBeTruthy();
  cleanup();
  w.view = () => json(404, {});
  show();
  expect(await screen.findByText("Nothing to see yet. What the agent wants to show you comes here.")).toBeTruthy();
});

describe("what is read of the conversation", () => {
  const Mark = () => <p data-testid="mark">{useFilesMark()?.text ?? "nothing"}</p>;
  const views = (): string[] => w.asked.map(([, u]) => u).filter((u) => u.includes("/view"));
  /** kb knows the session: from its live state alone, or saved at `ended`. */
  const session = (ended: number | null): void => {
    w.other = (u) => {
      if (u.endsWith("/api/sessions/s1/card")) return json(200, { capture_pending: ended === null, summary: {} });
      if (u.endsWith("/api/sessions/s1")) return ended === null ? json(404, {}) : json(200, { ended_at: ended });
      return null;
    };
  };
  const looked = (at: number): void => window.localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: at * 1000, seen: {}, open: { "files t1": "foryou" } }));

  it("a closed tab reads its end when kb saved something after he looked, and marks what is new", async () => {
    looked(NOW - 1000);
    session(NOW - 250);
    w.turns = [turn(1, "human", NOW - 300, [says("draw")]), turn(2, "assistant", NOW - 250, [image(1)])];
    mountIn({ sid: "s1", cwd: "/w", harness: "omp" }, <Mark />);
    await waitFor(() => expect(screen.getByTestId("mark").textContent).toBe("1 new for you"));
    expect(views()).toEqual([expect.stringContaining("turns=60")]);
  });

  it("a closed tab reads nothing when he has looked since; a new document is marked all the same", async () => {
    looked(NOW - 100);
    session(NOW - 250);
    w.docs = [doc("notes", "one.html", { mtime_unix: NOW - 10 })];
    mountIn({ sid: "s1", cwd: "/w", harness: "omp" }, <Mark />);
    await waitFor(() => expect(screen.getByTestId("mark").textContent).toBe("1 new for you"));
    expect(w.asked.some(([, u]) => u.endsWith("/api/sessions/s1"))).toBe(true);
    expect(views()).toEqual([]);
  });

  it("once he looked at the list of a save, that save is not read for the mark again, whatever its newest file is from", async () => {
    looked(NOW - 1000);
    session(NOW - 10);
    w.turns = [turn(1, "human", NOW - 300, [says("draw")]), turn(2, "assistant", NOW - 250, [image(1)])];
    show({ harness: "omp" });
    await ready(1);
    await waitFor(() => expect(window.localStorage.getItem("kb-term-rail-lists")).toContain("files-foryou-read t1"));
    cleanup();
    w.asked = [];
    w.docs = [doc("notes", "one.html", { mtime_unix: NOW - 5 })];
    mountIn({ sid: "s1", cwd: "/w", harness: "omp" }, <Mark />);
    await waitFor(() => expect(screen.getByTestId("mark").textContent).toBe("1 new for you"));
    await act(() => new Promise((r) => setTimeout(r, 50)));
    expect(w.asked.some(([, u]) => u.endsWith("/api/sessions/s1"))).toBe(true);
    expect(views()).toEqual([]);
  });

  it("a session that was not saved yet has none to ask for, also with the tab open", async () => {
    session(null);
    w.docs = [doc("notes", "one.html")];
    show();
    await ready(1);
    expect(views()).toEqual([]);
  });
});
