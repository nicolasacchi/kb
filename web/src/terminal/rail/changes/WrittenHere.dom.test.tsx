// @vitest-environment jsdom
// FILES2 - what was written in the folder beside the session's own files. Every name is invented.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { daemonOf, json, media, mountIn, stubDialog, termRow, world, type World } from "../../files/filesTab.testkit";
import { agentRecentKey } from "../../files/useAgentRecent";
import { WrittenHere } from "./WrittenHere";

const entry = (path: string, at = 1000) => ({ name: path.slice(path.lastIndexOf("/") + 1), path, bytes: 5, mtime_unix: at });
const answer = (...entries: unknown[]) => () => json(200, { since_unix: 0, truncated: false, skipped: 0, entries });
const NONE: ReadonlySet<string> = new Set();

let w: World;
beforeEach(() => {
  stubDialog();
  window.localStorage.clear();
  w = world({ recent: answer(entry("a.txt", 3), entry("src/b.ts", 2)) });
  vi.stubGlobal("fetch", vi.fn(daemonOf(w)));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const names = (): (string | null)[] => screen.getAllByTestId("changes-written-row").map((r) => r.querySelector('[data-act="name"]')!.getAttribute("aria-label"));

it("a shell has the whole list, open; a file goes on the prompt from its row", async () => {
  mountIn({ harness: "bash", cwd: "/w" }, <WrittenHere listed={NONE} alone mediaOptions={media} />);
  await screen.findByRole("button", { name: "Open a.txt" });
  expect(names()).toEqual(["Open a.txt", "Open b.ts"]);
  expect(screen.getByRole("button", { name: "Put a.txt on the prompt" })).toBeTruthy();
  expect(screen.getByText("By time only: other programs too.")).toBeTruthy();
});

it("a file that is written while he looks waits behind a line: no row moves", async () => {
  const { qc } = mountIn({ harness: "bash", cwd: "/w" }, <WrittenHere listed={NONE} alone mediaOptions={media} />);
  await screen.findByRole("button", { name: "Open a.txt" });
  w.recent = answer(entry("new.txt", 9), entry("a.txt", 3), entry("src/b.ts", 2));
  await act(() => qc.refetchQueries({ queryKey: agentRecentKey("t1") }));
  const show = await screen.findByRole("button", { name: "1 new. Show" });
  expect(names()).toEqual(["Open a.txt", "Open b.ts"]);
  fireEvent.click(show);
  expect(names()).toEqual(["Open new.txt", "Open a.txt", "Open b.ts"]);
});

it("a runner that is too old, and a terminal that does not run: no fold, and in a shell the line", async () => {
  w.recent = () => json(501, { type: "urn:kb:errors:terminal-runner-too-old", detail: "old" });
  mountIn({ harness: "claude", cwd: "/w" }, <WrittenHere listed={NONE} />);
  await waitFor(() => expect(w.asked.some(([, u]) => u.includes("recent=1"))).toBe(true));
  expect(screen.queryByTestId("changes-written")).toBeNull();
  cleanup();
  mountIn({ harness: "bash", cwd: "/w" }, <WrittenHere listed={NONE} alone fallback={<p>Nothing to ask</p>} />);
  expect(await screen.findByText("Nothing to ask")).toBeTruthy();
  cleanup();
  w.recent = answer(entry("a.txt"));
  w.terms = [termRow("t1", { pane_dead: true })];
  mountIn({ harness: "bash", cwd: "/w" }, <WrittenHere listed={NONE} alone fallback={<p>Nothing to ask</p>} />);
  expect(await screen.findByText("Nothing to ask")).toBeTruthy();
});

it("open, it leaves out what an older turn put into For you, and the fold stays while that is read", async () => {
  const at = (secs: number): string => new Date(secs * 1000).toISOString();
  const said = (id: number, role: string, secs: number, items: unknown[]) => ({ id: `t-${String(id).padStart(12, "0")}`, ordinal: id, role, ts: at(secs), sidechain: false, agent_id: null, items, raw_lines: [id] });
  const write = { item: "ToolCall", name: "Write", kind: "other", headline: "", input_view: { kind: "Small", pretty: "" }, result: { preview: "", is_error: false, raw: "" }, unpaired: false, path_for_link: "/w/old.html" };
  w.recent = answer(entry("old.html", 5), entry("a.txt", 3));
  // Only the whole conversation has the turn that made the page.
  w.other = (u) => (u.includes("turns=all") ? json(200, { turns: [said(1, "human", 1, [{ item: "Prose", text: "make it" }]), said(2, "assistant", 5, [write, { item: "Prose", text: "See old.html." }])] }) : null);
  mountIn({ harness: "claude", sid: "s1", cwd: "/w" }, <WrittenHere listed={NONE} mediaOptions={media} />);
  fireEvent.click(await screen.findByText("Also written here (2)"));
  expect(screen.getByTestId("changes-written")).toBeTruthy();
  expect(await screen.findByText("Also written here (1)")).toBeTruthy();
  expect(names()).toEqual(["Open a.txt"]);
});

it("the fold is closed, says how many, and leaves out what stands above", async () => {
  mountIn({ harness: "claude", cwd: "/w" }, <WrittenHere listed={new Set(["a.txt"])} mediaOptions={media} />);
  const fold = await screen.findByTestId("changes-written");
  expect((fold as HTMLDetailsElement).open).toBe(false);
  fireEvent.click(within(fold).getByText("Also written here (1)"));
  expect(names()).toEqual(["Open b.ts"]);
});
