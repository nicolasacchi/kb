// @vitest-environment jsdom
// FILEDELETE - the bin of a file that was sent into a terminal. Every name is invented.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const daemon = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
}));
import { setFileDelete } from "../../api/terms";
import ConfirmProvider from "../../components/ConfirmProvider";
import { toast } from "../../lib/toast";
import { FilesRail } from "./FilesRail";
import { json, media, mountIn, stubDialog, termRow } from "./filesTab.testkit";
import { recentFor, resetRecent } from "./recentStore";
import { noteAttached, resetJustAttached, useJustAttached } from "./justAttachedStore";
import { resetUploads, setUploadTransport } from "./uploadRunner";

const NOW = Math.floor(Date.now() / 1000);
const PRE = "0123456789ab-";
const OTHER = "ba9876543210-";
const ent = (name: string, ago: number) => ({ name, kind: "file", bytes: 3, mtime_unix: NOW - ago, hidden: false });

/** What the terminal's upload folder holds. */
let folder: ReturnType<typeof ent>[];
let calls: Array<[string, string]>;
let answer: (stored: string) => Response;

const deletes = (): string[] => calls.filter(([m]) => m === "DELETE").map(([, u]) => u);
const lists = (what: string): number => calls.filter(([, u]) => u.includes(what)).length;
const bin = (name: string): HTMLButtonElement => screen.getByRole("button", { name: `Delete ${name}` });
const names = (): Array<string | null> => screen.queryAllByTestId("sent-row").map((r) => r.querySelector(".kb-rlist__name")!.textContent);
const asked = (): HTMLElement => document.querySelector<HTMLElement>("dialog.confirm, dialog[open]")!;
const press = async (label: string): Promise<void> => {
  await act(async () => fireEvent.click(within(asked()).getByRole("button", { name: label })));
};

function Card() {
  return <output data-testid="card">{useJustAttached("t1")?.name ?? "none"}</output>;
}
const show = (harness = "claude") =>
  mountIn(
    { harness },
    <ConfirmProvider>
      <FilesRail mediaOptions={media} />
      <Card />
    </ConfirmProvider>,
  );

beforeEach(() => {
  stubDialog();
  daemon.identity = null;
  folder = [ent(`${PRE}a.txt`, 1), ent(`${OTHER}b.txt`, 2)];
  calls = [];
  answer = (stored) => {
    folder = folder.filter((e) => e.name !== stored);
    return json(200, { name: stored, kb: "removed" });
  };
  setFileDelete(true);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (u: string, init?: RequestInit) => {
      const url = String(u);
      calls.push([init?.method ?? "GET", url]);
      if (init?.method === "DELETE") {
        expect(new Headers(init.headers).get("X-Kb-Intent")).toBe("terminal");
        return answer(decodeURIComponent(url.split("/").at(-1)!));
      }
      if (url.includes("/ls?root=up")) return json(200, { root: "up", dir: "/run/up", entries: folder, truncated: false, skipped: 0 });
      if (url.includes("/ls?recent=1")) return json(200, { since_unix: 0, entries: [], truncated: false, skipped: 0 });
      if (url.endsWith("/api/terms")) return json(200, { terms: [termRow("t1")], file_delete: true });
      if (url.endsWith("/api/kbs")) return json(200, []);
      if (url.includes("/files/kept")) return json(200, { items: [], next_cursor: null, kb: "files" });
      return json(200, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  setFileDelete(false);
  resetUploads();
  resetRecent();
  resetJustAttached();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe.each([
  ["claude", "What Claude has read stays in its conversation."],
  ["omp", "What omp has read stays in its conversation."],
  ["bash", null],
])("with %s", (harness, read) => {
  it("the bin asks in plain words, deletes that one file, and the row leaves", async () => {
    const ok = vi.spyOn(toast, "ok");
    show(harness);
    await waitFor(() => expect(names()).toEqual(["a.txt", "b.txt"]));
    fireEvent.click(bin("a.txt"));
    const text = asked().textContent!;
    expect(text).toContain("Delete a.txt?");
    expect(text).toContain("It is removed from this terminal and from kb.");
    expect(text).toContain("The copy in kb stays when something there needs it, or when another terminal has the same file.");
    if (read === null) expect(text).not.toContain("has read");
    else expect(text).toContain(read);
    expect(deletes()).toEqual([]);
    await press("Delete");
    await waitFor(() => expect(names()).toEqual(["b.txt"]));
    expect(deletes()).toEqual([`/api/terms/t1/files/${PRE}a.txt`]);
    expect(ok).toHaveBeenCalledWith("Deleted a.txt.");
    // Nothing was written into the terminal.
    expect(calls.filter(([m]) => m === "POST")).toEqual([]);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Open b.txt" }));
  });
});

describe("the bin", () => {
  it("Keep it deletes nothing", async () => {
    show();
    await waitFor(() => expect(names()).toHaveLength(2));
    fireEvent.click(bin("a.txt"));
    await press("Keep it");
    expect(deletes()).toEqual([]);
    expect(names()).toEqual(["a.txt", "b.txt"]);
  });

  it("is not there with an older terminal service, nor on a file that was not sent here", async () => {
    folder = [ent(`${PRE}a.txt`, 1), ent("made-here.txt", 2), ent(`${"ab".repeat(32)}.png`, 3)];
    show();
    await waitFor(() => expect(names()).toHaveLength(3));
    expect(screen.getAllByRole("button", { name: /^Delete / })).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Delete made-here.txt" })).toBeNull();
    act(() => setFileDelete(false));
    expect(screen.queryByRole("button", { name: /^Delete / })).toBeNull();
  });

  it("does not speak of a copy where kb keeps no files", async () => {
    daemon.identity = { terminal: { files: null } };
    show();
    await waitFor(() => expect(names()).toHaveLength(2));
    fireEvent.click(bin("a.txt"));
    expect(asked().textContent).toContain("It is removed from this terminal.");
    expect(asked().textContent).not.toContain("kb");
  });

  it.each([
    ["needed", "info", "Deleted a.txt. Its copy in kb stays: something needs it."],
    ["failed", "err", "Deleted a.txt here, but not its copy in kb. You find it under Add, From kb."],
    ["none", "ok", "Deleted a.txt."],
  ] as const)("says what became of the copy: %s", async (kb, how, words) => {
    const said = { ok: vi.spyOn(toast, "ok"), info: vi.spyOn(toast, "info"), err: vi.spyOn(toast, "err") };
    answer = (stored) => json(200, { name: stored, kb });
    show();
    await waitFor(() => expect(names()).toHaveLength(2));
    fireEvent.click(bin("a.txt"));
    await press("Delete");
    await waitFor(() => expect(said[how]).toHaveBeenCalledWith(words));
  });

  it("a refusal is said and the list is read again", async () => {
    const err = vi.spyOn(toast, "err");
    show();
    await waitFor(() => expect(names()).toHaveLength(2));
    const before = lists("/ls?root=up");
    answer = () => json(404, { type: "urn:kb:errors:terminal-not-found", detail: "no session" });
    fireEvent.click(bin("a.txt"));
    await press("Delete");
    await waitFor(() => expect(err).toHaveBeenCalledWith("a.txt was not deleted: it is not there any more, or this terminal does not run."));
    await waitFor(() => expect(lists("/ls?root=up")).toBe(before + 1));
    answer = () => json(503, { detail: "runner away" });
    fireEvent.click(bin("b.txt"));
    await press("Delete");
    await waitFor(() => expect(err).toHaveBeenCalledWith("b.txt: runner away"));
    expect(names()).toEqual(["a.txt", "b.txt"]);
  });

  it("the card of a picture that was just attached goes with it, another one stays", async () => {
    folder = [ent(`${PRE}p.png`, 1), ent(`${OTHER}q.png`, 2)];
    show();
    await waitFor(() => expect(names()).toHaveLength(2));
    // Opening the tab ends a card: this picture came afterwards.
    act(() => noteAttached("t1", [{ path: `/run/up/${OTHER}q.png`, bytes: 3 }]));
    fireEvent.click(bin("p.png"));
    await press("Delete");
    await waitFor(() => expect(names()).toEqual(["q.png"]));
    expect(screen.getByTestId("card").textContent).toBe("q.png");
    fireEvent.click(bin("q.png"));
    await press("Delete");
    await waitFor(() => expect(screen.getByTestId("card").textContent).toBe("none"));
  });
});

it("the last one: the keyboard goes to Add", async () => {
  folder = [ent(`${PRE}a.txt`, 1)];
  show();
  await waitFor(() => expect(names()).toHaveLength(1));
  fireEvent.click(bin("a.txt"));
  await press("Delete");
  await waitFor(() => expect(names()).toEqual([]));
  expect(document.activeElement).toBe(screen.getByTestId("files-add"));
});

it("from the open file: the layer goes, and the keyboard is on the next row", async () => {
  await import("./FileLayer");
  show();
  await waitFor(() => expect(names()).toHaveLength(2));
  fireEvent.click(screen.getByRole("button", { name: "Open a.txt" }));
  const layer = await screen.findByTestId("see-layer");
  fireEvent.click(within(layer).getByRole("button", { name: "Delete" }));
  const ask = [...document.querySelectorAll<HTMLElement>("dialog")].find((d) => d.textContent!.includes("Delete a.txt?"))!;
  await act(async () => void fireEvent.click(within(ask).getAllByRole("button", { name: "Delete" }).at(-1)!));
  await waitFor(() => expect(names()).toEqual(["b.txt"]));
  expect(screen.queryByTestId("see-layer")).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Open b.txt" }));
});

it.each(["claude", "omp", "bash"])("with %s a file that was just added has the bin on its row, and the row leaves", async (harness) => {
  const stored = `${"c".repeat(12)}-new.txt`;
  setUploadTransport(async () => {
    folder = [ent(stored, 0), ...folder];
    const kb = { status: "stored", reason: null, id: "id1", stub_rel: "x.html", created: true, inlined: false };
    return { status: 200, statusText: "OK", text: JSON.stringify({ path: `/run/up/${stored}`, name: stored, bytes: 3, kind: "text", sha256: "s", mime: null, kb }) };
  });
  show(harness);
  await waitFor(() => expect(names()).toHaveLength(2));
  const input = screen.getByTestId("files-input") as HTMLInputElement;
  Object.defineProperty(input, "files", { value: [new File(["abc"], "new.txt")], configurable: true });
  await act(async () => fireEvent.change(input));
  await waitFor(() => expect(names()).toEqual(["new.txt", "a.txt", "b.txt"]));
  await waitFor(() => expect(bin("new.txt")).toBeTruthy());
  expect(recentFor("t1")).toHaveLength(1);
  fireEvent.click(bin("new.txt"));
  await press("Delete");
  await waitFor(() => expect(names()).toEqual(["a.txt", "b.txt"]));
  expect(recentFor("t1")).toEqual([]);
  expect(deletes()).toEqual([`/api/terms/t1/files/${stored}`]);
});
