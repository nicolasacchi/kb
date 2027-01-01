// @vitest-environment jsdom
// FILES2 - the Files tab: which list is open, what is new, and what a drop and a paste do. Every name is invented.
import { act, cleanup, fireEvent, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const focus = vi.hoisted(() => ({ askFocus: vi.fn() }));
vi.mock("../focusIntent", async (orig) => ({ ...(await orig<typeof import("../focusIntent")>()), askFocus: focus.askFocus }));
const daemon = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
}));
import ConfirmProvider from "../../components/ConfirmProvider";
import { toast } from "../../lib/toast";
import { answered, idle, okAnswer } from "../attach/attach.testkit";
import { clearDrafts } from "../drafts";
import type { TermRailContextValue } from "../rail/context";
import { knowledgeKey } from "../rail/knowledge/useKnowledge";
import { fakeDt } from "../upload.testkit";
import { FilesRail } from "./FilesRail";
import { daemonOf, doc, ent, keptFile, media, mountIn, NOW, PRE, stubDialog, termRow, world, type World } from "./filesTab.testkit";
import { noteAttached, resetJustAttached, useJustAttached, wantAttached } from "./justAttachedStore";
import { resetUploads, setUploadTransport } from "./uploadRunner";

let w: World;
let sent: string[];
beforeEach(() => {
  stubDialog();
  focus.askFocus.mockClear();
  daemon.identity = { terminal: { files: { kb: "files" } } };
  w = world({ up: [ent(`${PRE}a.txt`)], docs: [doc("notes", "one.html")] });
  sent = [];
  vi.stubGlobal("fetch", vi.fn(daemonOf(w)));
  setUploadTransport(async (r) => {
    const name = new URL(r.url, "http://x").searchParams.get("name")!;
    sent.push(r.url);
    return okAnswer({ ...answered(name), path: `/run/up/${"c".repeat(12)}-${name}`, name: `${"c".repeat(12)}-${name}` });
  });
});
afterEach(() => {
  cleanup();
  clearDrafts();
  window.localStorage.clear();
  resetUploads();
  resetJustAttached();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const show = (ctx: Partial<TermRailContextValue> = {}) =>
  mountIn(
    { sid: "s1", cwd: "/w", ...ctx },
    <ConfirmProvider>
      <FilesRail mediaOptions={media} />
    </ConfirmProvider>,
  );
const place = (name: RegExp): HTMLElement => screen.getByRole("tab", { name });
const open = (): string | null => screen.getByRole("tab", { selected: true }).getAttribute("data-list");
const drop = (files: File[]) => act(async () => void fireEvent.drop(screen.getByTestId("files-rail"), { dataTransfer: fakeDt({ types: ["Files"], files }) }));
const paste = (at: Element, data: { files?: File[]; text?: string }) => act(async () => void fireEvent.paste(at, { clipboardData: { files: data.files ?? [], getData: () => data.text ?? "" } }));
const file = (name: string): File => new File(["abc"], name);

describe.each(["claude", "omp"])("with %s", (harness) => {
  it("there are two lists; the first time it is For you when it has something", async () => {
    show({ harness });
    expect(await screen.findByRole("button", { name: "Open T one.html" })).toBeTruthy();
    expect(open()).toBe("foryou");
    expect(screen.queryByTestId("sent-list")).toBeNull();
    await waitFor(() => expect(place(/^You sent/).getAttribute("aria-label")).toBe("You sent, 1"));
    fireEvent.click(place(/^You sent/));
    expect(screen.getByRole("button", { name: "Open a.txt" })).toBeTruthy();
    expect(screen.queryByTestId("foryou-list")).toBeNull();
  });

  it("the first time it is You sent when the agent has made nothing; afterwards it is the one he left", async () => {
    w.docs = [];
    const first = show({ harness });
    await waitFor(() => expect(open()).toBe("sent"));
    fireEvent.click(place(/^For you/));
    expect(screen.getByText("Nothing to see yet. What the agent wants to show you comes here.")).toBeTruthy();
    first.unmount();
    show({ harness });
    await screen.findByText("Nothing to see yet. What the agent wants to show you comes here.");
    await idle();
    expect(open()).toBe("foryou");
  });

  it("what comes while You sent is open changes the number, not the list", async () => {
    window.localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: (NOW - 500) * 1000, seen: {}, open: { "files t1": "sent" } }));
    const { qc } = show({ harness });
    await screen.findByTestId("sent-list");
    await waitFor(() => expect(place(/^For you/).getAttribute("aria-label")).toBe("For you"));
    w.docs = [doc("notes", "two.html", { mtime_unix: NOW }), ...w.docs];
    await act(() => qc.refetchQueries({ queryKey: knowledgeKey("memories", "s1") }));
    await waitFor(() => expect(place(/^For you/).getAttribute("aria-label")).toBe("For you, 1 new"));
    expect(open()).toBe("sent");
    fireEvent.click(place(/^For you/));
    const rows = screen.getAllByTestId("foryou-row");
    expect(rows.map((r) => within(r).queryByRole("img", { name: "New" }) !== null)).toEqual([true, false]);
    // Seen now: the number is gone, the dot stays until he leaves the tab.
    await waitFor(() => expect(place(/^For you/).getAttribute("aria-label")).toBe("For you"));
    expect(within(screen.getAllByTestId("foryou-row")[0]).queryByRole("img", { name: "New" })).not.toBeNull();
  });

  it("opening the tab ends the card of the picture that was just attached; one that comes later has a card", () => {
    const { result } = renderHook(() => useJustAttached("t1"));
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 3 }]));
    show({ harness });
    expect(result.current).toBeNull();
    act(() => noteAttached("t1", [{ path: `/up/${PRE}b.png`, bytes: 3 }]));
    expect(result.current?.name).toBe("b.png");
  });
});

it("a shell has no switch: the tab is what he sent, and nothing is asked of a session", async () => {
  show({ harness: "bash", sid: undefined });
  expect(await screen.findByRole("button", { name: "Open a.txt" })).toBeTruthy();
  expect(screen.queryByRole("tablist")).toBeNull();
  expect(screen.getByTestId("files-add")).toBeTruthy();
  await idle();
  expect(w.asked.filter(([, u]) => u.includes("/api/sessions/"))).toEqual([]);
});

describe("what opens You sent", () => {
  it("a drop: the file is sent, searchable in kb as he last chose", async () => {
    show();
    await screen.findByTestId("foryou-list");
    await drop([file("d.txt")]);
    await waitFor(() => expect(open()).toBe("sent"));
    expect(await screen.findByRole("button", { name: "Open d.txt" })).toBeTruthy();
    expect(sent[0]).toContain("index=1");
    fireEvent.click(screen.getByTestId("files-add"));
    fireEvent.click(screen.getByLabelText("Searchable in kb"));
    await drop([file("e.txt")]);
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).not.toContain("index=1");
  });

  it("a file pasted on the tab is sent; a text opens the form with it, and nothing is sent", async () => {
    show();
    await screen.findByTestId("foryou-list");
    await paste(place(/^For you/), { text: "https://example.com/a" });
    expect((screen.getByTestId("addtext-content") as HTMLTextAreaElement).value).toBe("https://example.com/a");
    expect(sent).toEqual([]);
    // In a field a paste is the field's.
    await paste(screen.getByTestId("addtext-content"), { files: [file("no.txt")] });
    expect(sent).toEqual([]);
    await paste(place(/^For you/), { files: [file("p.txt")] });
    await waitFor(() => expect(sent).toHaveLength(1));
  });

  it("Show in Files, with the keyboard on the first file", async () => {
    show();
    await screen.findByTestId("foryou-list");
    act(() => wantAttached("t1", "focus"));
    await waitFor(() => expect(document.activeElement?.getAttribute("aria-label")).toBe("Open a.txt"));
    expect(open()).toBe("sent");
  });
});

describe.each([{ pane_dead: true }, { stale: true }])("a terminal that does not run (%j)", (over) => {
  beforeEach(() => {
    w.terms = [termRow("t1", over)];
    w.kept = (u) => {
      expect(u.searchParams.get("term")).toBe("t1");
      return new Response(JSON.stringify({ items: [keptFile("mine")], next_cursor: null, kb: "files", truncated: false }), { status: 200 });
    };
  });

  it("shows the copies kb kept, says why nothing can be added, and asks its runner nothing", async () => {
    const { qc } = show();
    qc.setQueryData(["terms"], w.terms);
    await screen.findByTestId("foryou-list");
    fireEvent.click(place(/^You sent/));
    expect(await screen.findByRole("button", { name: "Open mine.txt" })).toBeTruthy();
    expect(screen.getByTestId("files-not-running").textContent).toBe("This terminal has ended. Resume it to add files.");
    expect(screen.queryByTestId("files-add")).toBeNull();
    const put = screen.getByRole("button", { name: "Put mine.txt on the prompt" }) as HTMLButtonElement;
    expect([put.disabled, put.title]).toEqual([true, "This terminal has ended. Resume it to put files on the prompt."]);
    expect((screen.getByTestId("files-all") as HTMLButtonElement).disabled).toBe(true);
    const err = vi.spyOn(toast, "err");
    await drop([file("d.txt")]);
    expect(err).toHaveBeenCalledWith("This terminal has ended. Resume it to add files.");
    expect(sent).toEqual([]);
  });
});

it("without a place for files in kb there is no From kb and no tick", async () => {
  daemon.identity = { terminal: { files: null } };
  show({ harness: "bash", sid: undefined });
  fireEvent.click(await screen.findByTestId("files-add"));
  expect(within(screen.getByTestId("files-add-menu")).getAllByRole("button").map((b) => b.textContent)).toEqual(["File", "Text or link"]);
  expect(screen.queryByTestId("files-index")).toBeNull();
});

it("the lists read no folder of the project; the line at the foot does", async () => {
  show();
  await screen.findByTestId("foryou-list");
  await idle();
  const folders = (): number => w.asked.filter(([, u]) => u.includes("/ls?root=cwd")).length;
  expect(folders()).toBe(0);
  fireEvent.click(screen.getByRole("button", { name: "All files of the project" }));
  expect(await screen.findByRole("dialog", { name: "All files of the project" })).toBeTruthy();
  await waitFor(() => expect(folders()).toBe(1));
});
