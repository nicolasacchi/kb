// @vitest-environment jsdom
//
// DISP45 - the keys-fallback card: buttons only when the daemon made an offer with a key map, a caption (and no
// buttons) when it says why not, the offer sent back verbatim (the card never computes the hash or the block
// instant), a pending then answered state, and the daemon's refusal text on a stale dialog.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { KeysOffer } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";

const { answerKeys } = vi.hoisted(() => ({
  answerKeys: vi.fn(async (..._args: unknown[]) => ({ state: "sent", decision: "allow" })),
}));
vi.mock("../../api/dispatch", async (orig) => {
  const real = await orig<typeof import("../../api/dispatch")>();
  return { ...real, answerKeys };
});

const { invalidateQueries } = vi.hoisted(() => ({ invalidateQueries: vi.fn(async (..._a: unknown[]) => undefined) }));
vi.mock("@tanstack/react-query", async (orig) => {
  const real = await orig<typeof import("@tanstack/react-query")>();
  return { ...real, useQueryClient: () => ({ invalidateQueries }) };
});

import { KeysCard } from "./KeysCard";
import { NeedsYou } from "./NeedsYou";
import { keysCandidates } from "../../hooks/useKeysOffers";
import type { LiveStatusRow } from "../../api/sessions";

afterEach(() => {
  cleanup();
  answerKeys.mockClear();
  invalidateQueries.mockClear();
});

const OFFER: KeysOffer = {
  session_id: "sess-k-1",
  tool: "Bash",
  args_sha: "9f".repeat(32),
  blocked_since_unix: 1_700_000_321,
  allow_label: "Allow once",
  deny_label: "Deny",
  deny_note: "Esc also interrupts the turn.",
};

function actions(over: Partial<DispatchActions> = {}): DispatchActions {
  return {
    busy: () => false,
    anyBusy: false,
    error: () => null,
    run: async (_k: string, fn: () => Promise<unknown>) => {
      await fn();
    },
    ...over,
  };
}

describe("the keys card", () => {
  it("shows the tool, the summary and both buttons when the daemon made an offer with a key map", () => {
    render(<KeysCard offer={OFFER} name="demo session" summary="touch /tmp/kbkeys-a" canAct actions={actions()} />);
    const card = screen.getByTestId("dispatch-keys-card");
    expect(card.getAttribute("data-session-id")).toBe("sess-k-1");
    expect(screen.getByTestId("dispatch-keys-tool").textContent).toBe("Bash");
    expect(screen.getByTestId("dispatch-keys-summary").textContent).toBe("touch /tmp/kbkeys-a");
    expect(screen.getByTestId("dispatch-keys-allow").textContent).toBe("Allow once");
    expect(screen.getByTestId("dispatch-keys-deny").textContent).toBe("Deny");
    expect(card.textContent).toContain("Esc also interrupts the turn.");
    expect(screen.queryByTestId("dispatch-keys-why")).toBeNull();
  });

  it("is the card of every page: the sentence, with the program and the folder of the row", () => {
    const row = { session_id: "sess-k-1", harness: "claude", cwd: "/w/demo", blocked: true, request: { kind: "permission", tool: "Bash", summary: "git push -f" } } as LiveStatusRow;
    render(<NeedsYou acts={[]} keys={[{ offer: OFFER, name: "demo", summary: "git push -f", row }]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} />);
    expect(screen.getByTestId("perm-says").textContent).toBe("Claude wants to run a command, in the project folder demo.");
    expect(screen.getByTestId("perm-act").dataset.act).toBe("force-push");
    expect(screen.getByTestId("perm-note").textContent).toMatch(/at most the first line/);
  });

  it("says why, disables Allow once and keeps Deny when the scrub hid a part of the summary", async () => {
    const hidden: KeysOffer = { ...OFFER, text_redacted: true, consent_note: "kb hid part of this call." };
    render(<KeysCard offer={hidden} summary="echo [redacted:private-key]" canAct actions={actions()} />);
    expect(screen.getByTestId("dispatch-keys-note").textContent).toBe("kb hid part of this call.");
    expect((screen.getByTestId("dispatch-keys-allow") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("dispatch-keys-deny"));
    await waitFor(() => expect(answerKeys).toHaveBeenCalledWith("deny", hidden));
  });

  it("shows a caption and NO buttons when there is no key map", () => {
    const why: KeysOffer = {
      session_id: "sess-k-2",
      tool: "Edit",
      args_sha: "ab".repeat(32),
      blocked_since_unix: 5,
      why: "no key map for omp 19.4",
    };
    render(<KeysCard offer={why} canAct actions={actions()} />);
    expect(screen.getByTestId("dispatch-keys-why").textContent).toContain("no key map for omp 19.4");
    expect(screen.queryByTestId("dispatch-keys-allow")).toBeNull();
    expect(screen.queryByTestId("dispatch-keys-deny")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("sends the offer verbatim on Allow once and on Deny, and shows the answer", async () => {
    render(<KeysCard offer={OFFER} canAct actions={actions()} />);
    fireEvent.click(screen.getByTestId("dispatch-keys-allow"));
    await waitFor(() => expect(answerKeys).toHaveBeenCalledTimes(1));
    expect(answerKeys).toHaveBeenCalledWith("allow", OFFER);
    // The very object, not a rebuilt one: the card derives nothing.
    expect((answerKeys.mock.calls[0] as unknown[])[1]).toBe(OFFER);
    await waitFor(() => expect(screen.getByTestId("dispatch-keys-state").textContent).toMatch(/answered/i));
    expect((screen.getByTestId("dispatch-keys-allow") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId("dispatch-keys-deny") as HTMLButtonElement).disabled).toBe(true);
  });

  it("Deny sends the deny decision with the same offer", async () => {
    render(<KeysCard offer={OFFER} canAct actions={actions()} />);
    fireEvent.click(screen.getByTestId("dispatch-keys-deny"));
    await waitFor(() => expect(answerKeys).toHaveBeenCalledWith("deny", OFFER));
  });

  it("is pending while the request runs and disables both buttons", () => {
    render(<KeysCard offer={OFFER} canAct actions={actions({ busy: () => true })} />);
    expect(screen.getByTestId("dispatch-keys-state").textContent).toContain("Sending");
    expect((screen.getByTestId("dispatch-keys-allow") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId("dispatch-keys-deny") as HTMLButtonElement).disabled).toBe(true);
  });

  it("re-reads the offer when the daemon refuses a tap", async () => {
    answerKeys.mockRejectedValueOnce(new Error("stale"));
    render(<KeysCard offer={OFFER} canAct actions={actions({ run: async (_k, fn) => void (await fn().catch(() => {})) })} />);
    fireEvent.click(screen.getByTestId("dispatch-keys-allow"));
    await waitFor(() =>
      expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ["dispatch", "keys-offer"] }),
    );
  });

  it("shows the daemon's refusal text and stays tappable", () => {
    render(
      <KeysCard
        offer={OFFER}
        canAct
        actions={actions({ error: () => "the dialog changed since the card was drawn" })}
      />,
    );
    expect(screen.getByTestId("dispatch-keys-error").textContent).toBe("the dialog changed since the card was drawn");
  });

  it("is inert without the terminal tier (read-only board)", () => {
    render(<KeysCard offer={OFFER} canAct={false} actions={actions()} />);
    expect((screen.getByTestId("dispatch-keys-allow") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("dispatch-keys-allow"));
    expect(answerKeys).not.toHaveBeenCalled();
  });
});

describe("Needs you with keys cards", () => {
  const base = { acts: [], canAct: true, actions: actions(), onApprove: vi.fn(), onDeny: vi.fn(), now: 1000 };

  it("the heading counts both kinds of card", () => {
    render(<NeedsYou {...base} keys={[{ offer: OFFER, name: "demo" }]} />);
    expect(screen.getByRole("heading", { level: 2 }).textContent).toBe("Needs you 1");
  });

  it("draws a keys card instead of the empty line, and no card without an offer", () => {
    const { rerender } = render(<NeedsYou {...base} keys={[{ offer: OFFER, name: "demo" }]} />);
    expect(screen.getByTestId("dispatch-keys-card")).toBeTruthy();
    expect(screen.queryByTestId("dispatch-needs-empty")).toBeNull();
    rerender(<NeedsYou {...base} keys={[]} />);
    expect(screen.queryByTestId("dispatch-keys-card")).toBeNull();
    expect(screen.getByTestId("dispatch-needs-empty")).toBeTruthy();
    rerender(<NeedsYou {...base} />);
    expect(screen.getByTestId("dispatch-needs-empty")).toBeTruthy();
  });
});

describe("which live rows may have an offer", () => {
  const row = (over: Partial<LiveStatusRow>): LiveStatusRow =>
    ({
      session_id: "s",
      harness: "claude",
      blocked: true,
      blocked_since_unix: 10,
      term: "t1",
      request: { kind: "permission", tool: "Bash", summary: "ls" },
      ...over,
    }) as LiveStatusRow;

  it("keeps blocked permission rows in a terminal with a block instant, minus sessions that have a hook card", () => {
    const rows = [
      row({ session_id: "ok" }),
      row({ session_id: "unblocked", blocked: false }),
      row({ session_id: "question", request: { kind: "question", question: "?" } }),
      row({ session_id: "no-term", term: undefined }),
      row({ session_id: "no-instant", blocked_since_unix: undefined }),
      row({ session_id: "hooked" }),
    ];
    expect(keysCandidates(rows, new Set(["hooked"])).map((r) => r.session_id)).toEqual(["ok"]);
  });
});
