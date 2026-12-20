// @vitest-environment jsdom
//
// DISP14 - the board's components: the Needs-you text is on screen before
// Approve, a button disables while its request is in flight and shows the
// server's refusal, claimed is amber and nothing says verified, a thread
// indents, a stop-chain is offered only on a stoppable root, and the toggles
// render disabled (with the page's read-only caption) when the caller cannot act.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { threadRows } from "../../lib/dispatchBoard";
import { NeedsYou } from "./NeedsYou";
import { ActList } from "./ActList";
import { PolicyBar } from "./PolicyBar";
import { SenderChip } from "./SenderChip";

afterEach(cleanup);

function act(seq: number, over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: 1000 + seq,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: `s-${seq}`, harness: "claude", strength: "claimed" },
    to: { session_id: "s-target", harness: "omp", cwd_basename: "repo" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "operator",
    state: "pending-operator",
    unconfirmed: false,
    text: "",
    body: { scrubbed: `full text of ${seq}\nsecond line`, sha256: "0", len: 24 },
    ...over,
  };
}

function actions(over: Partial<DispatchActions> = {}): DispatchActions {
  return {
    busy: () => false,
    anyBusy: false,
    error: () => null,
    run: async () => {},
    ...over,
  };
}

describe("NeedsYou", () => {
  it("shows an answer act's tool, question and args before Approve, and blocks a contentless act", () => {
    const ans = act(7, {
      kind: "answer",
      body: undefined,
      answers: { tool: "Bash", args_sha: "ab", args_scrubbed: "rm -rf build", question: "Allow this command?" },
    });
    const empty = act(8, { kind: "answer", body: undefined });
    render(<NeedsYou acts={[ans, empty]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={2_000_000} />);
    const rows = screen.getAllByTestId("dispatch-needs-row");
    expect(within(rows[0]).getByTestId("dispatch-needs-tool").textContent).toBe("Bash");
    expect(within(rows[0]).getByTestId("dispatch-needs-question").textContent).toBe("Allow this command?");
    expect(within(rows[0]).getByTestId("dispatch-needs-text").textContent).toBe("rm -rf build");
    expect((within(rows[0]).getByRole("button", { name: "Approve d-7" }) as HTMLButtonElement).disabled).toBe(false);
    expect((within(rows[1]).getByRole("button", { name: "Approve d-8" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows the full scrubbed text and both buttons for each pending act", () => {
    const onApprove = vi.fn();
    const onDeny = vi.fn();
    render(<NeedsYou acts={[act(1)]} canAct actions={actions()} onApprove={onApprove} onDeny={onDeny} now={2_000_000} />);
    const row = screen.getByTestId("dispatch-needs-row");
    expect(within(row).getByTestId("dispatch-needs-text").textContent).toBe("full text of 1\nsecond line");
    fireEvent.click(within(row).getByRole("button", { name: "Approve d-1" }));
    expect(onApprove).toHaveBeenCalledWith("d-1");
    fireEvent.click(within(row).getByRole("button", { name: "Deny d-1" }));
    expect(onDeny).toHaveBeenCalledWith("d-1");
  });

  it("says so when nothing waits", () => {
    render(<NeedsYou acts={[]} canAct actions={actions()} onApprove={() => {}} onDeny={() => {}} />);
    expect(screen.getByTestId("dispatch-needs-empty").textContent).toMatch(/Nothing is waiting/);
  });

  it("disables both buttons while the act's request is in flight", () => {
    render(
      <NeedsYou
        acts={[act(1)]}
        canAct
        actions={actions({ busy: (k) => k === "approve:d-1" })}
        onApprove={() => {}}
        onDeny={() => {}}
      />,
    );
    expect((screen.getByRole("button", { name: "Approve d-1" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Deny d-1" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows the server's refusal under the act", () => {
    render(
      <NeedsYou
        acts={[act(1)]}
        canAct
        actions={actions({ error: (k) => (k === "approve:d-1" ? "d-1 is queued, only a pending-operator act can be approved" : null) })}
        onApprove={() => {}}
        onDeny={() => {}}
      />,
    );
    expect(screen.getByTestId("dispatch-needs-error").textContent).toMatch(/only a pending-operator act/);
  });

  it("disables the buttons when the caller cannot use the operator routes", () => {
    render(<NeedsYou acts={[act(1)]} canAct={false} actions={actions()} onApprove={() => {}} onDeny={() => {}} />);
    expect((screen.getByRole("button", { name: "Approve d-1" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("SenderChip", () => {
  it("marks a claimed sender amber-class and never says verified", () => {
    const { container } = render(<SenderChip act={act(1)} />);
    const chip = container.querySelector(".kb-dispatch__chip") as HTMLElement;
    expect(chip.className).toContain("kb-dispatch__chip--claimed");
    expect(chip.textContent).toBe("claimed");
    expect(container.textContent?.toLowerCase()).not.toContain("verified");
    expect(container.textContent).toContain("claude s-1");
  });

  it("labels the operator as operator", () => {
    const op = act(2, { actor: { label: "operator", kind: "operator", id: "operator-1", harness: "", strength: "operator" } });
    const { container } = render(<SenderChip act={op} />);
    expect((container.querySelector(".kb-dispatch__chip") as HTMLElement).className).toContain("kb-dispatch__chip--operator");
  });
});

describe("ActList", () => {
  const chain = [
    act(1, { kind: "start", state: "queued" }),
    act(2, { parent: "d-1", root: "d-1", depth: 1, state: "delivered" }),
    act(3, { parent: "d-2", root: "d-1", depth: 2, state: "queued" }),
  ];

  it("renders one row per act, indented by thread depth, with a state chip", () => {
    render(<ActList rows={threadRows(chain)} acts={chain} canAct actions={actions()} onStopChain={() => {}} />);
    const rows = screen.getAllByTestId("dispatch-act");
    expect(rows.map((r) => r.getAttribute("data-act-id"))).toEqual(["d-1", "d-2", "d-3"]);
    expect(rows.map((r) => r.getAttribute("data-indent"))).toEqual(["0", "1", "2"]);
    expect(rows[2].className).toContain("kb-dispatch__act--indent-2");
    expect(within(rows[1]).getByTestId("dispatch-state").getAttribute("data-state")).toBe("delivered");
  });

  it("captions a held queued act with its hold reason (DRAFTQ)", () => {
    const held = [act(1, { kind: "send", state: "queued", hold_reason: "held:operator-typing" })];
    render(<ActList rows={threadRows(held)} acts={held} canAct actions={actions()} onStopChain={() => {}} />);
    const chip = screen.getByTestId("dispatch-state");
    expect(chip.getAttribute("data-state")).toBe("queued");
    expect(chip.textContent).toContain("(held:operator-typing)");
  });

  it("offers Stop chain on the root only, and only while something is undelivered", () => {
    const onStop = vi.fn();
    render(<ActList rows={threadRows(chain)} acts={chain} canAct actions={actions()} onStopChain={onStop} />);
    const buttons = screen.getAllByRole("button", { name: /Stop chain/ });
    expect(buttons).toHaveLength(1);
    fireEvent.click(buttons[0]);
    expect(onStop).toHaveBeenCalledWith("d-1");
    cleanup();
    const done = chain.map((a) => ({ ...a, state: "delivered" }));
    render(<ActList rows={threadRows(done)} acts={done} canAct actions={actions()} onStopChain={onStop} />);
    expect(screen.queryAllByRole("button", { name: /Stop chain/ })).toHaveLength(0);
  });
});

describe("ActList chain summary (DISP24)", () => {
  const chain = [
    act(1, { kind: "start", state: "delivered" }),
    act(2, { parent: "d-1", root: "d-1", depth: 1, state: "queued" }),
    act(3, { parent: "d-2", root: "d-1", depth: 2, state: "pending-operator" }),
    act(9, { state: "replied" }),
  ];

  it("renders one summary row per chain, ahead of its first act, with the counts", () => {
    render(<ActList rows={threadRows(chain)} acts={chain} canAct actions={actions()} onStopChain={() => {}} />);
    const sums = screen.getAllByTestId("dispatch-chain");
    expect(sums.map((s) => s.getAttribute("data-root")).sort()).toEqual(["d-1", "d-9"]);
    const first = sums.find((s) => s.getAttribute("data-root") === "d-1") as HTMLElement;
    expect(first.textContent).toContain("claude s-1");
    expect(within(first).getByTestId("dispatch-chain-stats").textContent).toBe("2 children · 3 open · depth 2");
    // The summary precedes the root act in the list.
    const list = screen.getByTestId("dispatch-acts");
    const items = [...list.children];
    expect(items.indexOf(first)).toBe(items.indexOf(screen.getAllByTestId("dispatch-act").find((a) => a.getAttribute("data-act-id") === "d-1") as HTMLElement) - 1);
  });

  it("keeps Stop chain in the summary row, named by its root, and only for a chain with an undelivered act", () => {
    const onStop = vi.fn();
    render(<ActList rows={threadRows(chain)} acts={chain} canAct actions={actions()} onStopChain={onStop} />);
    const buttons = screen.getAllByRole("button", { name: /Stop chain/ });
    expect(buttons.map((b) => b.getAttribute("aria-label"))).toEqual(["Stop chain d-1"]);
    expect(buttons[0].textContent).toBe("Stop chain");
    expect(buttons[0].closest("[data-testid='dispatch-chain']")?.getAttribute("data-root")).toBe("d-1");
    fireEvent.click(buttons[0]);
    expect(onStop).toHaveBeenCalledWith("d-1");
  });
});

describe("PolicyBar", () => {
  const toggles = [
    { id: "s-1", harness: "claude", handsOff: true },
    { id: "s-2", harness: "omp", handsOff: false },
  ];

  it("shows the global pause toggle and a hands-off toggle per session, always", () => {
    const onPause = vi.fn();
    const onHandsOff = vi.fn();
    render(
      <PolicyBar policy={{ paused: false, hands_off: ["s-1"] }} toggles={toggles} canAct actions={actions()} onPause={onPause} onHandsOff={onHandsOff} />,
    );
    const pause = screen.getByTestId("dispatch-pause");
    expect(pause.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(pause);
    expect(onPause).toHaveBeenCalledWith(true);
    const on = screen.getByRole("button", { name: "Hands-off s-1" });
    expect(on.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(on);
    expect(onHandsOff).toHaveBeenCalledWith("s-1", false);
    fireEvent.click(screen.getByRole("button", { name: "Hands-off s-2" }));
    expect(onHandsOff).toHaveBeenCalledWith("s-2", true);
  });

  it("reads paused and offers resume", () => {
    const onPause = vi.fn();
    render(<PolicyBar policy={{ paused: true, hands_off: [] }} toggles={[]} canAct actions={actions()} onPause={onPause} onHandsOff={() => {}} />);
    const pause = screen.getByTestId("dispatch-pause");
    expect(pause.getAttribute("aria-pressed")).toBe("true");
    expect(pause.textContent).toMatch(/resume/i);
    fireEvent.click(pause);
    expect(onPause).toHaveBeenCalledWith(false);
  });

  it("disables every toggle when the caller cannot act or the policy has not loaded", () => {
    render(<PolicyBar policy={null} toggles={toggles} canAct actions={actions()} onPause={() => {}} onHandsOff={() => {}} />);
    expect((screen.getByTestId("dispatch-pause") as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    render(<PolicyBar policy={{ paused: false, hands_off: [] }} toggles={toggles} canAct={false} actions={actions()} onPause={() => {}} onHandsOff={() => {}} />);
    expect((screen.getByTestId("dispatch-pause") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Hands-off s-2" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("disables the pause toggle while its request runs", () => {
    render(
      <PolicyBar
        policy={{ paused: false, hands_off: [] }}
        toggles={[]}
        canAct
        actions={actions({ busy: (k) => k === "pause" })}
        onPause={() => {}}
        onHandsOff={() => {}}
      />,
    );
    expect((screen.getByTestId("dispatch-pause") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("the board's touch targets", () => {
  it("every button carries the dispatch button class (its rule is the 44 px token, see dispatchCss.test.ts)", () => {
    render(<PolicyBar policy={{ paused: false, hands_off: [] }} toggles={[{ id: "s", harness: "", handsOff: false }]} canAct actions={actions()} onPause={() => {}} onHandsOff={() => {}} />);
    for (const b of screen.getAllByRole("button")) expect(b.className).toContain("kb-dispatch__btn");
    cleanup();
    render(<NeedsYou acts={[act(1)]} canAct actions={actions()} onApprove={() => {}} onDeny={() => {}} />);
    for (const b of screen.getAllByRole("button")) expect(b.className).toContain("kb-dispatch__btn");
  });
});
