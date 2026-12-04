// @vitest-environment jsdom
//
// HUBEND — the "End all live" bulk action, through the real ConfirmProvider
// (the typed-token confirm is part of the contract) with killTerm mocked.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { TermRow } from "../../api/terms";
import { toast } from "../../lib/toast";

const kill = vi.hoisted(() => vi.fn<(id: string) => Promise<unknown>>(async () => ({})));
vi.mock("../../api/terms", async (orig) => {
  const a = await orig<typeof import("../../api/terms")>();
  return { ...a, killTerm: kill };
});

import ConfirmProvider from "../../components/ConfirmProvider";
import { EndAllLive, endAllTargets } from "./EndAllLive";
import { joinHub, type HubRow } from "./termHub";
import { loadPrefs } from "./termPrefs";

const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "omp",
  cwd: "/w/alpha",
  started_unix: 100,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});
const rowsOf = (ts: TermRow[]): HubRow[] => joinHub(ts, [], loadPrefs());

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  kill.mockReset();
  kill.mockResolvedValue({});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function mount(rows: HubRow[], o: { admitted?: boolean; onDone?: () => void; filtered?: boolean } = {}) {
  const onDone = o.onDone ?? vi.fn();
  render(
    <ConfirmProvider>
      <EndAllLive rows={rows} admitted={o.admitted ?? true} onDone={onDone} filtered={o.filtered} />
    </ConfirmProvider>,
  );
  return { onDone };
}
const three = () => rowsOf([term("a"), term("b"), term("c", { harness: "claude" })]);
const typeToken = (v: string) =>
  fireEvent.change(screen.getByLabelText("confirmation token"), { target: { value: v } });
const goBtn = () => document.querySelector<HTMLButtonElement>(".confirm__go")!;

describe("endAllTargets", () => {
  it("excludes ended rows and keeps input order", () => {
    const rows = rowsOf([term("a"), term("d", { pane_dead: true }), term("s", { stale: true }), term("b")]);
    expect(endAllTargets(rows)).toEqual(["a", "b"]);
  });
});

describe("EndAllLive", () => {
  it("names the live count in the confirm; ended rows are not counted", async () => {
    mount(rowsOf([term("a"), term("b"), term("d", { pane_dead: true })]));
    fireEvent.click(screen.getByTestId("hub-end-all"));
    expect(await screen.findByRole("heading", { name: "End 2 terminals", hidden: true })).toBeTruthy();
    expect(goBtn().textContent).toBe("End 2 terminals");
  });

  it("uses the singular for one", async () => {
    mount(rowsOf([term("a")]));
    fireEvent.click(screen.getByTestId("hub-end-all"));
    expect(await screen.findByRole("heading", { name: "End 1 terminal", hidden: true })).toBeTruthy();
  });

  it("requires the END token; cancel kills nothing", async () => {
    mount(three());
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await screen.findByLabelText("confirmation token");
    expect(goBtn().disabled).toBe(true);
    typeToken("end");
    expect(goBtn().disabled).toBe(true);
    typeToken("END");
    expect(goBtn().disabled).toBe(false);
    fireEvent.click(document.querySelector<HTMLButtonElement>(".confirm__cancel")!);
    await waitFor(() => expect(screen.queryByLabelText("confirmation token")).toBeNull());
    expect(kill).not.toHaveBeenCalled();
  });

  it("all ok: kills each target once, one toast.ok, onDone once", async () => {
    const ok = vi.spyOn(toast, "ok");
    const { onDone } = mount(three());
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await screen.findByLabelText("confirmation token");
    typeToken("END");
    fireEvent.click(goBtn());
    await waitFor(() => expect(ok).toHaveBeenCalledWith("Ended 3 of 3"));
    expect(kill.mock.calls.map((c) => c[0])).toEqual(["a", "b", "c"]);
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("partial failure: reports ended and failed counts, names the id, still calls onDone", async () => {
    kill.mockImplementation(async (id) => {
      if (id === "b") throw new Error("runner down");
      return {};
    });
    const err = vi.spyOn(toast, "err");
    const { onDone } = mount(three());
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await screen.findByLabelText("confirmation token");
    typeToken("END");
    fireEvent.click(goBtn());
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    const msg = String(err.mock.calls[0][0]);
    expect(msg).toContain("Ended 2 of 3");
    expect(msg).toContain("1 failed: b");
    expect(kill).toHaveBeenCalledTimes(3);
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("disabled with a caption when nothing is live, no confirm", () => {
    mount(rowsOf([term("d", { pane_dead: true })]));
    const b = screen.getByTestId("hub-end-all") as HTMLButtonElement;
    expect(b.disabled).toBe(true);
    expect(screen.getByTestId("hub-end-all-caption").textContent).toBe("Nothing live in this view.");
    expect(b.getAttribute("aria-describedby")).toBe("hub-end-all-caption");
    fireEvent.click(b);
    expect(screen.queryByRole("dialog", { hidden: true })).toBeNull();
    expect(kill).not.toHaveBeenCalled();
  });

  it("caption says filtered when a filter is active", () => {
    mount([], { filtered: true });
    expect(screen.getByTestId("hub-end-all-caption").textContent).toBe("Nothing live in this filtered view.");
  });

  it("disabled with a caption when the caller is not admitted", () => {
    mount(three(), { admitted: false });
    expect((screen.getByTestId("hub-end-all") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("hub-end-all-caption").textContent).toBe("Terminals are not enabled for this caller.");
    fireEvent.click(screen.getByTestId("hub-end-all"));
    expect(kill).not.toHaveBeenCalled();
  });

  it("a second click while the confirm is open does not start a second run", async () => {
    mount(three());
    const b = screen.getByTestId("hub-end-all") as HTMLButtonElement;
    fireEvent.click(b);
    await screen.findByLabelText("confirmation token");
    expect(b.disabled).toBe(true);
    fireEvent.click(b);
    typeToken("END");
    fireEvent.click(goBtn());
    await waitFor(() => expect(kill).toHaveBeenCalledTimes(3));
    await new Promise((r) => setTimeout(r, 30));
    expect(kill).toHaveBeenCalledTimes(3);
  });
});
