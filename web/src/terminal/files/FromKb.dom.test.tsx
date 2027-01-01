// @vitest-environment jsdom
// FILES2 - "Add from kb": the files kept before, from any session. Every name is invented.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
const focus = vi.hoisted(() => ({ askFocus: vi.fn() }));
vi.mock("../focusIntent", async (orig) => ({ ...(await orig<typeof import("../focusIntent")>()), askFocus: focus.askFocus }));
import { toast } from "../../lib/toast";
import { answered, okAnswer } from "../attach/attach.testkit";
import { FromKb } from "./FromKb";
import { daemonOf, json, keptFile, media, mountIn, stubDialog, world, type World } from "./filesTab.testkit";
import { setUploadTransport } from "./uploadRunner";

let w: World;
let sent: string[];
const onDone = vi.fn();
const page = (items: unknown[], next: string | null = null) => json(200, { items, next_cursor: next, kb: "files", truncated: false });
beforeAll(async () => {
  await import("./FileLayer");
}, 60_000);
beforeEach(() => {
  stubDialog();
  onDone.mockClear();
  sent = [];
  w = world({
    kept: (u) => (u.searchParams.get("cursor") === null ? page([keptFile("mine"), keptFile("other", { term_id: "gone", session_id: "s9" })], "c2") : page([keptFile("late", { term_id: "share" })])),
    other: (u) => (u.includes("/kept/") ? new Response("words") : null),
  });
  vi.stubGlobal("fetch", vi.fn(daemonOf(w)));
  setUploadTransport(async (r) => {
    sent.push(r.url);
    return okAnswer({ ...answered("mine.txt"), path: "/run/up/0123456789ab-mine.txt" });
  });
});
afterEach(() => {
  cleanup();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
const show = () => mountIn({ cwd: "/w" }, <FromKb onClose={() => undefined} onDone={onDone} mediaOptions={media} />);
const names = (): string[] => screen.queryAllByTestId("kept-row").map((r) => r.querySelector(".kb-rlist__name")!.textContent!);

it("lists every session's files, says where each is from, and goes on for more", async () => {
  show();
  await waitFor(() => expect(names()).toEqual(["mine.txt", "other.txt"]));
  const subs = screen.getAllByTestId("kept-row").map((r) => r.querySelector(".kb-rlist__sub")!.textContent);
  expect(subs[0]).toMatch(/This terminal$/);
  await waitFor(() => expect(screen.getAllByTestId("kept-row")[1].querySelector(".kb-rlist__sub")!.textContent).toMatch(/An ended terminal$/));
  fireEvent.click(screen.getByTestId("kept-more"));
  await waitFor(() => expect(names()).toEqual(["mine.txt", "other.txt", "late.txt"]));
  fireEvent.change(screen.getByRole("searchbox", { name: "Find by name" }), { target: { value: "LATE" } });
  expect(names()).toEqual(["late.txt"]);
});

it("a press reads it; Add sends it into the terminal and writes it on the prompt, with no Enter", async () => {
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Open mine.txt" }));
  const see = await screen.findByTestId("see-layer");
  expect(await within(see).findByText("words")).toBeTruthy();
  fireEvent.click(within(see).getByTestId("see-more"));
  expect(within(see).getByRole("link", { name: "Page in kb" }).getAttribute("href")).toBe("/a/files/u/mine.html");
  await act(async () => void fireEvent.click(within(see).getByRole("button", { name: "Add" })));
  await waitFor(() => expect(onDone).toHaveBeenCalled());
  // kb has it already: it is not kept a second time as a searchable one.
  expect(sent).toHaveLength(1);
  expect(sent[0]).not.toContain("index=1");
  expect(w.pasted).toEqual(["@/run/up/0123456789ab-mine.txt "]);
});

it("a file that cannot be sent says so and the list stays", async () => {
  const err = vi.spyOn(toast, "err");
  setUploadTransport(async () => ({ status: 503, statusText: "", text: "{}" }));
  show();
  await act(async () => void fireEvent.click(await screen.findByRole("button", { name: "Add mine.txt" })));
  await waitFor(() => expect(err).toHaveBeenCalledWith(expect.stringMatching(/^mine\.txt: /)));
  expect(onDone).not.toHaveBeenCalled();
});
