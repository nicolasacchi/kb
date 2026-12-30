// @vitest-environment jsdom
//
// DISP42 - the permission card in Needs you: session, tool and the scrubbed argument on screen, "Allow once" and
// "Deny" (with an optional message) calling the compare-and-set route with the card's own tool and argument hash,
// no bare Approve, and an agent's proposal shown as a proposal. An answer that carries a question keeps its card.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { isPermission, isPermProposal } from "../../lib/dispatchBoard";

const { decidePerm } = vi.hoisted(() => ({
  decidePerm: vi.fn(async (..._args: unknown[]) => ({ ids: ["d-20"], state: "queued" })),
}));
vi.mock("../../api/dispatch", async (orig) => {
  const real = await orig<typeof import("../../api/dispatch")>();
  return { ...real, decidePerm };
});

import { NeedsYou } from "./NeedsYou";
import { AskQuestions } from "./AskQuestions";

afterEach(() => {
  cleanup();
  decidePerm.mockClear();
});

function perm(over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq: 9,
    id: "d-9",
    at: 1000,
    kind: "answer",
    actor: { label: "claimed", kind: "session", id: "sess-perm-1", harness: "claude", strength: "claimed" },
    to: { session_id: "sess-perm-1", harness: "claude", cwd_basename: "demo" },
    parent: null,
    depth: 0,
    root: "d-9",
    consent: "operator",
    state: "pending-operator",
    unconfirmed: false,
    text: "",
    expires_at: 1300,
    answers: { tool: "Bash", args_sha: "cafe01", args_scrubbed: "touch /tmp/kbperm-a" },
    ...over,
  };
}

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

const NOW = 1_100_000;
/** The field for a message is behind a button. */
const writeMessage = (): void => void fireEvent.click(screen.getByTestId("dispatch-perm-message-open"));

describe("the permission card", () => {
  it("shows session, tool and the scrubbed argument, and offers Allow once and Deny but no bare Approve", () => {
    render(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    const row = screen.getByTestId("dispatch-needs-row");
    expect(within(row).getByTestId("dispatch-perm-session").textContent).toBe("sess-perm-1");
    expect(within(row).getByTestId("dispatch-perm-tool").textContent).toBe("Bash");
    expect(within(row).getByTestId("dispatch-perm-args").textContent).toBe("touch /tmp/kbperm-a");
    expect(within(row).getByTestId("dispatch-perm-allow").textContent).toBe("Allow once");
    expect(within(row).getByTestId("dispatch-perm-deny").textContent).toBe("Deny");
    expect(within(row).queryByRole("button", { name: /^Approve/ })).toBeNull();
  });

  it("says in one sentence what the agent wants, shows the whole command and marks what is hard to undo", () => {
    const a = perm({ shown_text: "cargo test && rm -rf /srv/demo/build", cwd: "/srv/demo", asked_by: "judge" });
    render(<NeedsYou acts={[a]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.getByTestId("perm-says").textContent).toBe('The helper "judge" of Claude wants to run a command, in the project folder demo.');
    expect(screen.getByTestId("dispatch-perm-args").textContent).toBe("cargo test && rm -rf /srv/demo/build");
    expect(screen.getByTestId("perm-folder").textContent).toBe("Folder: /srv/demo");
    expect(screen.getAllByTestId("perm-act").map((e) => e.dataset.act)).toEqual(["delete"]);
  });

  it("Allow once sends the card's tool and argument hash", () => {
    render(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-allow"));
    expect(decidePerm).toHaveBeenCalledWith("d-9", "allow", "Bash", "cafe01", undefined);
  });

  it("Deny carries the optional message, trimmed, and none when empty", () => {
    render(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "Bash", "cafe01", undefined);
    expect(screen.queryByTestId("dispatch-perm-message")).toBeNull();
    writeMessage();
    fireEvent.change(screen.getByTestId("dispatch-perm-message"), { target: { value: "  PINEAPPLE  " } });
    fireEvent.click(screen.getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "Bash", "cafe01", "PINEAPPLE");
  });

  it("disables the buttons while in flight, when expired, and for a caller who cannot act", () => {
    const { rerender } = render(
      <NeedsYou acts={[perm()]} canAct actions={actions({ busy: () => true })} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />,
    );
    expect((screen.getByTestId("dispatch-perm-allow") as HTMLButtonElement).disabled).toBe(true);
    rerender(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={1_400_000} />);
    expect((screen.getByTestId("dispatch-perm-deny") as HTMLButtonElement).disabled).toBe(true);
    rerender(<NeedsYou acts={[perm()]} canAct={false} actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect((screen.getByTestId("dispatch-perm-allow") as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows a refusal (a stale block) under the card", () => {
    render(
      <NeedsYou
        acts={[perm()]}
        canAct
        actions={actions({ error: (k) => (k === "perm:d-9" ? "d-9 is no longer the request you saw" : null) })}
        onApprove={vi.fn()}
        onDeny={vi.fn()}
        now={NOW}
      />,
    );
    expect(screen.getByTestId("dispatch-needs-error").textContent).toContain("no longer the request you saw");
  });

  it("an agent's proposal is shown as a proposal naming the agent, and decides on its own id", () => {
    const p = perm({
      seq: 12,
      id: "d-12",
      parent: "d-9",
      actor: { label: "claimed", kind: "session", id: "agent-boss", harness: "claude", strength: "claimed" },
      body: { scrubbed: "allow", sha256: "0", len: 5 },
    });
    render(<NeedsYou acts={[p]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.getByTestId("dispatch-perm-proposal").textContent).toContain("agent-boss proposes you allow d-9");
    fireEvent.click(screen.getByTestId("dispatch-perm-allow"));
    expect(decidePerm).toHaveBeenCalledWith("d-12", "allow", "Bash", "cafe01", undefined);
  });

  it("an answer with a question keeps the generic card", () => {
    const q = perm({ answers: { tool: "AskUserQuestion", args_sha: "ab", args_scrubbed: "pick one", question: "Which?" } });
    expect(isPermission(q)).toBe(false);
    render(<NeedsYou acts={[q]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.queryByTestId("dispatch-perm-allow")).toBeNull();
    expect(screen.getByRole("button", { name: "Approve d-9" })).toBeTruthy();
  });

  it("a question card, a permission card, a proposal card and a question answer sit side by side, each with its own controls", () => {
    const p = perm({ seq: 10, id: "d-10", answers: { tool: "Bash", args_sha: "aa", args_scrubbed: "ls" } });
    const prop = perm({
      seq: 12,
      id: "d-12",
      parent: "d-10",
      actor: { label: "claimed", kind: "session", id: "agent-boss", harness: "claude", strength: "claimed" },
      body: { scrubbed: "deny", sha256: "0", len: 4 },
    });
    const qAnswer = perm({
      seq: 13,
      id: "d-13",
      parent: "d-11",
      answers: { tool: "AskUserQuestion", args_sha: "ab", args_scrubbed: "[]", question: "Which?" },
    });
    const ask: DispatchAct = {
      ...perm({ seq: 11, id: "d-11", kind: "ask", consent: "free", state: "queued", answers: undefined }),
      question: { questions: [{ header: "Color", question: "Which?", options: ["Red", "Green"] }] },
    };
    render(
      <>
        <AskQuestions acts={[ask]} canAct actions={actions()} onAnswer={vi.fn()} now={NOW} />
        <NeedsYou acts={[p, prop, qAnswer]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />
      </>,
    );
    // The question: option buttons, nothing of a permission card.
    const q = screen.getByTestId("dispatch-question");
    expect(within(q).getByRole("button", { name: "Answer d-11: Red" })).toBeTruthy();
    expect(within(q).queryByTestId("dispatch-perm-allow")).toBeNull();
    const rows = screen.getAllByTestId("dispatch-needs-row");
    expect(rows).toHaveLength(3);
    const byId = (id: string) => rows.find((r) => r.getAttribute("data-act-id") === id)!;
    // The permission card and its proposal: Allow once / Deny, never Approve.
    for (const id of ["d-10", "d-12"]) {
      expect(within(byId(id)).getByTestId("dispatch-perm-allow")).toBeTruthy();
      expect(within(byId(id)).queryByRole("button", { name: /^Approve/ })).toBeNull();
    }
    expect(within(byId("d-10")).queryByTestId("dispatch-perm-proposal")).toBeNull();
    expect(within(byId("d-12")).getByTestId("dispatch-perm-proposal")).toBeTruthy();
    // The agent's answer to a question: the generic Approve card.
    expect(within(byId("d-13")).queryByTestId("dispatch-perm-allow")).toBeNull();
    expect(within(byId("d-13")).getByRole("button", { name: "Approve d-13" })).toBeTruthy();
  });

  it("an omp card shows the harness and the note, keeps both buttons, and sends the message with Deny alone", () => {
    const omp = perm({
      to: { session_id: "sess-perm-1", harness: "omp", cwd_basename: "demo" },
      answers: { tool: "bash", args_sha: "beef02", args_scrubbed: "echo hi" },
    });
    render(<NeedsYou acts={[omp]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.getByTestId("dispatch-perm-harness").textContent).toBe("omp");
    expect(screen.getByTestId("dispatch-perm-omp-note").textContent).toContain("omp's own prompt");
    fireEvent.click(screen.getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "bash", "beef02", undefined);
    // The same field, in the same words, as on a Claude card.
    writeMessage();
    expect(screen.getByLabelText("Message to the model for d-9")).toBe(screen.getByTestId("dispatch-perm-message"));
    expect(screen.getByText("Message to the model (optional, with Deny)")).toBeTruthy();
    fireEvent.change(screen.getByTestId("dispatch-perm-message"), { target: { value: " use the other one " } });
    fireEvent.click(screen.getByTestId("dispatch-perm-allow"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "allow", "bash", "beef02", undefined);
    fireEvent.click(screen.getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "bash", "beef02", "use the other one");
  });

  it("an omp plan review reads Approve plan and Keep planning, shows the title, and its feedback rides the deny", () => {
    const plan = perm({
      to: { session_id: "sess-perm-1", harness: "omp", cwd_basename: "demo" },
      answers: { tool: "plan_review", args_sha: "f00d03", args_scrubbed: "Refactor the loader" },
    });
    render(
      <NeedsYou acts={[plan]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} onAlwaysAllow={vi.fn()} now={NOW} />,
    );
    const row = screen.getByTestId("dispatch-needs-row");
    // A standing rule for a plan review means nothing: the control is not drawn at all, not even disabled.
    expect(within(row).queryByTestId("dispatch-perm-always")).toBeNull();
    expect(within(row).queryByTestId("dispatch-perm-always-why")).toBeNull();
    expect(within(row).queryByRole("button", { name: /^Always allow/ })).toBeNull();
    expect(within(row).getByTestId("dispatch-perm-tool").textContent).toBe("plan_review");
    expect(within(row).getByTestId("dispatch-perm-args").textContent).toBe("Refactor the loader");
    expect(within(row).getByTestId("dispatch-perm-allow").textContent).toBe("Approve plan");
    expect(within(row).getByTestId("dispatch-perm-deny").textContent).toBe("Keep planning");
    expect(within(row).getByRole("button", { name: "Approve plan d-9" })).toBeTruthy();
    expect(within(row).getByRole("button", { name: "Keep planning d-9" })).toBeTruthy();
    expect(within(row).queryByRole("button", { name: /^(Allow once|Deny) / })).toBeNull();
    expect(within(row).getByTestId("dispatch-perm-hint").textContent).toMatch(/plan title/);
    expect(within(row).getByTestId("dispatch-perm-hint").textContent).not.toMatch(/Allow once/);
    // The wire is the same compare-and-set route with the card's own tool and hash.
    fireEvent.click(within(row).getByTestId("dispatch-perm-allow"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "allow", "plan_review", "f00d03", undefined);
    fireEvent.click(within(row).getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "plan_review", "f00d03", undefined);
    writeMessage();
    fireEvent.change(within(row).getByTestId("dispatch-perm-message"), { target: { value: "  split step two  " } });
    fireEvent.click(within(row).getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "plan_review", "f00d03", "split step two");
  });

  it("a tool named plan_review on another harness keeps the ordinary approval card", () => {
    const other = perm({ answers: { tool: "plan_review", args_sha: "f00d04", args_scrubbed: "Refactor the loader" } });
    render(
      <NeedsYou acts={[other]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} onAlwaysAllow={vi.fn()} now={NOW} />,
    );
    const row = screen.getByTestId("dispatch-needs-row");
    expect(within(row).getByTestId("dispatch-perm-allow").textContent).toBe("Allow once");
    expect(within(row).getByTestId("dispatch-perm-deny").textContent).toBe("Deny");
    expect(within(row).getByRole("button", { name: "Allow once d-9" })).toBeTruthy();
    expect(within(row).getByRole("button", { name: "Deny d-9" })).toBeTruthy();
    expect(within(row).queryByRole("button", { name: /^(Approve plan|Keep planning) / })).toBeNull();
    expect(within(row).getByTestId("dispatch-perm-hint").textContent).toMatch(/Allow once covers this one call only/);
    // The Always allow control is drawn as for any other tool (disabled here: no rule covers this tool).
    expect(within(row).getByTestId("dispatch-perm-always")).toBeTruthy();
    writeMessage();
    fireEvent.change(within(row).getByTestId("dispatch-perm-message"), { target: { value: "no" } });
    fireEvent.click(within(row).getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenLastCalledWith("d-9", "deny", "plan_review", "f00d04", "no");
  });

  it("a tool approval keeps Allow once, Deny and the Always allow control on both harnesses, labels included", () => {
    const omp = perm({
      to: { session_id: "sess-perm-1", harness: "omp", cwd_basename: "demo" },
      answers: { tool: "bash", args_sha: "beef02", args_scrubbed: "echo hi" },
    });
    for (const act of [perm(), omp]) {
      render(
        <NeedsYou acts={[act]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} onAlwaysAllow={vi.fn()} now={NOW} />,
      );
      expect(screen.getByTestId("dispatch-perm-always").textContent).toBe("Always allow this for...");
      // Claude: enabled with a pre-filled rule. omp: drawn disabled, with its reason under it.
      const ompCard = act.to?.harness === "omp";
      expect((screen.getByTestId("dispatch-perm-always") as HTMLButtonElement).disabled).toBe(ompCard);
      expect(screen.queryByTestId("dispatch-perm-always-why") !== null).toBe(ompCard);
      expect(screen.getByTestId("dispatch-perm-allow").textContent).toBe("Allow once");
      expect(screen.getByTestId("dispatch-perm-deny").textContent).toBe("Deny");
      expect(screen.getByRole("button", { name: "Allow once d-9" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Deny d-9" })).toBeTruthy();
      expect(screen.getByTestId("dispatch-perm-hint").textContent).toMatch(/Allow once covers this one call only/);
      cleanup();
    }
  });

  it("a Claude card has no harness row and no omp note", () => {
    render(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.queryByTestId("dispatch-perm-harness")).toBeNull();
    expect(screen.queryByTestId("dispatch-perm-omp-note")).toBeNull();
    expect(screen.getByTestId("dispatch-perm-message-open")).toBeTruthy();
  });

  it("classifies permission rows and proposals", () => {
    expect(isPermission(perm())).toBe(true);
    expect(isPermProposal(perm())).toBe(false);
    expect(isPermProposal(perm({ parent: "d-1" }))).toBe(true);
    expect(isPermission({ kind: "send", answers: undefined })).toBe(false);
  });
});

describe("the permission card of a call outside the sandbox (DISPFIX3)", () => {
  it("shows the daemon's note plainly, and no note on an ordinary call", () => {
    const note = "This call asks to run OUTSIDE the sandbox; standing allow rules do not cover it.";
    const off = perm({
      consent_note: note,
      answers: { tool: "Bash", args_sha: "cafe02", args_scrubbed: "ls [sandbox off]" },
    });
    const { rerender } = render(
      <NeedsYou acts={[off]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />,
    );
    const row = screen.getByTestId("dispatch-needs-row");
    expect(within(row).getByTestId("dispatch-needs-note").textContent).toBe(note);
    expect(within(row).getByTestId("dispatch-perm-args").textContent).toBe("ls [sandbox off]");
    rerender(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.queryByTestId("dispatch-needs-note")).toBeNull();
  });
});

describe("the permission card of a call kb cannot show whole", () => {
  it("says why, disables Allow once and keeps Deny when the scrub hid a part", () => {
    const note = "kb hid part of this call because it looks like a secret.";
    const hidden = perm({
      text_redacted: true,
      consent_note: note,
      answers: { tool: "Bash", args_sha: "cafe03", args_scrubbed: "echo [redacted:private-key]" },
    });
    render(<NeedsYou acts={[hidden]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.getByTestId("dispatch-needs-note").textContent).toBe(note);
    const allow = screen.getByTestId("dispatch-perm-allow") as HTMLButtonElement;
    expect(allow.disabled).toBe(true);
    fireEvent.click(allow);
    expect(decidePerm).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("dispatch-perm-deny"));
    expect(decidePerm).toHaveBeenCalledWith("d-9", "deny", "Bash", "cafe03", undefined);
  });

  it("an unclear target can still be allowed once, and no rule is drafted from it", () => {
    const two = perm({
      target_unclear: true,
      consent_note: "The target of this call is not fully known.",
      answers: { tool: "Write", args_sha: "cafe04", args_scrubbed: "file_path=/proj/ok\npath=/srv/x" },
    });
    render(
      <NeedsYou
        acts={[two]}
        canAct
        actions={actions()}
        onApprove={vi.fn()}
        onDeny={vi.fn()}
        onAlwaysAllow={vi.fn()}
        now={NOW}
      />,
    );
    expect(screen.getByTestId("dispatch-needs-note").textContent).toContain("not fully known");
    expect((screen.getByTestId("dispatch-perm-allow") as HTMLButtonElement).disabled).toBe(false);
    expect((screen.getByTestId("dispatch-perm-always") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("dispatch-perm-always-why").textContent).toContain("not fully known");
  });
});

describe("the Always allow button's reason and the rule hint (DISPRULEUI)", () => {
  const props = { canAct: true, actions: actions(), onApprove: vi.fn(), onDeny: vi.fn(), now: NOW };

  it("a disabled button is tied to the reason directly under it; an enabled one has no describedby", () => {
    const cut = perm({ answers: { tool: "Bash", args_sha: "a", args_scrubbed: "echo xxxx...[truncated]" } });
    const { unmount } = render(<NeedsYou {...props} acts={[cut]} onAlwaysAllow={vi.fn()} />);
    const btn = screen.getByTestId("dispatch-perm-always") as HTMLButtonElement;
    const why = screen.getByTestId("dispatch-perm-always-why");
    expect(btn.disabled).toBe(true);
    expect(why.id).toBe("perm-always-why-d-9");
    expect(btn.getAttribute("aria-describedby")).toBe(why.id);
    expect(btn.nextElementSibling).toBe(why);
    unmount();
    render(<NeedsYou {...props} acts={[perm()]} onAlwaysAllow={vi.fn()} />);
    const ok = screen.getByTestId("dispatch-perm-always");
    expect(ok.hasAttribute("aria-describedby")).toBe(false);
    expect(screen.queryByTestId("dispatch-perm-always-why")).toBeNull();
  });

  it("a caller who cannot act gets the read-only reason, wired the same way", () => {
    render(<NeedsYou {...props} canAct={false} acts={[perm()]} onAlwaysAllow={vi.fn()} />);
    const btn = screen.getByTestId("dispatch-perm-always");
    const why = screen.getByTestId("dispatch-perm-always-why");
    expect(why.textContent).toBe("Read-only: the terminal tier is not admitted for you.");
    expect(btn.getAttribute("aria-describedby")).toBe(why.id);
    expect(btn.nextElementSibling).toBe(why);
  });

  it("the tap hands the board the card's act id with the form", () => {
    const onAlways = vi.fn();
    render(<NeedsYou {...props} acts={[perm()]} onAlwaysAllow={onAlways} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    expect(onAlways).toHaveBeenCalledTimes(1);
    expect(onAlways.mock.calls[0][1]).toBe("d-9");
  });

  it("ruleMadeFor shows the future-requests hint on that card only", () => {
    render(
      <NeedsYou {...props} acts={[perm(), perm({ id: "d-10", root: "d-10" })]} onAlwaysAllow={vi.fn()} ruleMadeFor="d-9" />,
    );
    const rows = screen.getAllByTestId("dispatch-needs-row");
    const hint = within(rows[0]).getByTestId("dispatch-perm-rule-made");
    expect(hint.textContent).toMatch(/future matching requests/);
    expect(hint.textContent).toMatch(/still needs Allow once or Deny/);
    expect(within(rows[1]).queryByTestId("dispatch-perm-rule-made")).toBeNull();
  });
});
