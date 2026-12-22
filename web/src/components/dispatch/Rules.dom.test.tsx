// @vitest-environment jsdom
//
// DISP43 - the standing-rules editor: the list shows scope, tool, field, match, effect and the time LEFT with a
// Revoke button; the create form never offers more than 24 hours; "Always allow this for..." on a permission card
// PRE-FILLS the form with the exact command and posts nothing until the explicit "Create rule" click; the button is
// disabled (with the reason) for a cut or redacted argument; everything is disabled when the caller cannot act.
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { DispatchApiError, type DispatchAct, type DispatchRule } from "../../api/dispatch";
import { useDispatchActions, type DispatchActions } from "../../hooks/useDispatchActions";
import { permFlags, ruleBody, ruleDecisionText, ruleFormFromPerm, ruleLeftText, type RuleForm } from "../../lib/dispatchBoard";

const { createRule } = vi.hoisted(() => ({
  createRule: vi.fn(async (..._args: unknown[]) => ({ id: "d-30", expires_at: 9_999_999_999 })),
}));
vi.mock("../../api/dispatch", async (orig) => {
  const real = await orig<typeof import("../../api/dispatch")>();
  return { ...real, createRule };
});

import { NeedsYou } from "./NeedsYou";
import { ActList } from "./ActList";
import { Rules } from "./Rules";

afterEach(() => {
  cleanup();
  createRule.mockClear();
  vi.unstubAllGlobals();
});

const NOW = 1_100_000_000; // ms
const NOW_S = Math.floor(NOW / 1000);

function rule(over: Partial<DispatchRule> = {}): DispatchRule {
  return {
    id: "d-12",
    scope: { kind: "session", value: "sess-perm-1" },
    tool: "Bash",
    arg_field: "command",
    match: "exact",
    effect: "allow",
    pattern: "touch /tmp/kbperm-a",
    note: "",
    created_at: NOW_S - 600,
    created_by: "operator",
    expires_at: NOW_S + 3_000,
    remaining_secs: 3_000,
    state: "active",
    use_count: 2,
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

function perm(over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq: 9,
    id: "d-9",
    at: NOW_S - 10,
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
    expires_at: NOW_S + 290,
    answers: { tool: "Bash", args_sha: "cafe01", args_scrubbed: "touch /tmp/kbperm-a" },
    ...over,
  };
}

/** The board's own wiring: the card hands over a draft, the editor shows it. */
function Board({
  acts,
  canAct = true,
  onDone,
}: {
  acts: DispatchAct[];
  canAct?: boolean;
  onDone?: (created: boolean) => void;
}) {
  const [draft, setDraft] = useState<RuleForm | null>(null);
  const [from, setFrom] = useState<string | null>(null);
  const [made, setMade] = useState<string | undefined>(undefined);
  const a = actions();
  return (
    <>
      <NeedsYou
        acts={acts}
        canAct={canAct}
        actions={a}
        onApprove={vi.fn()}
        onDeny={vi.fn()}
        onAlwaysAllow={(f, id) => {
          setFrom(id);
          setMade(undefined);
          setDraft(f);
        }}
        ruleMadeFor={made}
        now={NOW}
      />
      <Rules
        rules={[]}
        canAct={canAct}
        actions={a}
        draft={draft}
        onDraftDone={(created) => {
          if (created && from) setMade(from);
          setDraft(null);
          onDone?.(created);
        }}
        onRevoke={vi.fn()}
        now={NOW}
      />
    </>
  );
}

describe("the rules list", () => {
  it("shows scope, tool, field, match, effect, time left and uses, and Revoke calls back with the rule", () => {
    const onRevoke = vi.fn();
    const r = rule({ note: "the suite" });
    render(
      <Rules rules={[r]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={onRevoke} now={NOW} />,
    );
    const row = screen.getByTestId("dispatch-rule-row");
    expect(row.getAttribute("data-rule-id")).toBe("d-12");
    expect(within(row).getByTestId("dispatch-rule-effect").textContent).toBe("allow");
    expect(within(row).getByTestId("dispatch-rule-tool").textContent).toBe("Bash command");
    expect(within(row).getByTestId("dispatch-rule-match").textContent).toBe("exact");
    expect(within(row).getByTestId("dispatch-rule-pattern").textContent).toBe("touch /tmp/kbperm-a");
    expect(within(row).getByTestId("dispatch-rule-scope").textContent).toBe("session sess-perm-1");
    expect(within(row).getByTestId("dispatch-rule-left").textContent).toBe("50 min left");
    expect(within(row).getByTestId("dispatch-rule-uses").textContent).toBe("used 2");
    expect(within(row).getByTestId("dispatch-rule-note").textContent).toBe("the suite");
    fireEvent.click(within(row).getByRole("button", { name: "Revoke rule d-12" }));
    expect(onRevoke).toHaveBeenCalledWith(r);
  });

  it("offers no Revoke on an ended rule and says so when there are none", () => {
    const { rerender } = render(
      <Rules
        rules={[rule({ state: "revoked" }), rule({ id: "d-13", state: "expired" })]}
        canAct
        actions={actions()}
        draft={null}
        onDraftDone={() => {}}
        onRevoke={() => {}}
        now={NOW}
      />,
    );
    expect(screen.queryByTestId("dispatch-rule-revoke")).toBeNull();
    expect(screen.getAllByTestId("dispatch-rule-left").map((e) => e.textContent)).toEqual(["revoked", "expired"]);
    rerender(<Rules rules={[]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} />);
    expect(screen.getByTestId("dispatch-rules-empty").textContent).toBe("No standing rules.");
  });

  it("disables Revoke and New rule when the caller cannot act", () => {
    render(
      <Rules rules={[rule()]} canAct={false} actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW} />,
    );
    expect((screen.getByTestId("dispatch-rule-revoke") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId("dispatch-rule-new") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("the create form", () => {
  function open(onDone = vi.fn()) {
    render(<Rules rules={[]} canAct actions={actions()} draft={null} onDraftDone={onDone} onRevoke={() => {}} now={NOW} />);
    fireEvent.click(screen.getByTestId("dispatch-rule-new"));
  }
  const type = (id: string, value: string) =>
    fireEvent.change(screen.getByTestId(id), { target: { value } });

  it("never offers or sends more than 24 hours", () => {
    open();
    const hours = screen.getByTestId("dispatch-rule-hours") as HTMLInputElement;
    expect(hours.max).toBe("24");
    expect(hours.min).toBe("1");
    type("dispatch-rule-scope-value", "sess-1");
    type("dispatch-rule-pattern-input", "npm test");
    const create = screen.getByTestId("dispatch-rule-create") as HTMLButtonElement;
    expect(create.disabled).toBe(false);
    type("dispatch-rule-hours", "25");
    expect(create.disabled).toBe(true);
    expect(screen.getByTestId("dispatch-rule-why").textContent).toBe("A rule lives at most 24 hours.");
    type("dispatch-rule-hours", "");
    expect(create.disabled).toBe(true);
    type("dispatch-rule-hours", "24");
    expect(create.disabled).toBe(false);
    expect(ruleBody({ ...EMPTY(), scopeValue: "s", pattern: "x", hours: "24" })).toMatchObject({
      ok: true,
      body: { expires_in_secs: 86_400 },
    });
    expect(ruleBody({ ...EMPTY(), scopeValue: "s", pattern: "x", hours: "24.5" }).ok).toBe(false);
  });

  it("offers exact and prefix only (no glob) and the field follows the tool", () => {
    open();
    const m = screen.getByTestId("dispatch-rule-match-select") as HTMLSelectElement;
    expect(Array.from(m.options).map((o) => o.value)).toEqual(["exact", "prefix"]);
    expect(screen.getByTestId("dispatch-rule-field").textContent).toBe("Matches the command");
    fireEvent.change(screen.getByTestId("dispatch-rule-tool-select"), { target: { value: "Write" } });
    expect(screen.getByTestId("dispatch-rule-field").textContent).toBe("Matches the file path");
  });

  it("posts the typed rule only on the Create click, then closes", async () => {
    const onDone = vi.fn();
    open(onDone);
    type("dispatch-rule-scope-value", "sess-1");
    type("dispatch-rule-pattern-input", "npm test");
    fireEvent.change(screen.getByTestId("dispatch-rule-match-select"), { target: { value: "prefix" } });
    fireEvent.change(screen.getByTestId("dispatch-rule-effect-select"), { target: { value: "deny" } });
    type("dispatch-rule-hours", "2");
    type("dispatch-rule-note-input", "no tests now");
    expect(createRule).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("dispatch-rule-create"));
    await waitFor(() => expect(createRule).toHaveBeenCalledTimes(1));
    expect(createRule).toHaveBeenCalledWith({
      scope: { kind: "session", value: "sess-1" },
      tool: "Bash",
      arg_field: "command",
      match: "prefix",
      effect: "deny",
      pattern: "npm test",
      expires_in_secs: 7_200,
      note: "no tests now",
    });
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(screen.queryByTestId("dispatch-rule-form")).toBeNull();
  });

  it("shows the server's refusal and keeps the form open", async () => {
    render(
      <Rules
        rules={[]}
        canAct
        actions={actions({ error: (k) => (k === "rule:create" ? "rule-secret: refused" : null) })}
        draft={null}
        onDraftDone={() => {}}
        onRevoke={() => {}}
        now={NOW}
      />,
    );
    fireEvent.click(screen.getByTestId("dispatch-rule-new"));
    expect(screen.getByTestId("dispatch-rule-error").textContent).toBe("rule-secret: refused");
  });
});

function EMPTY(): RuleForm {
  return {
    scopeKind: "session",
    scopeValue: "",
    tool: "Bash",
    match: "exact",
    effect: "allow",
    pattern: "",
    hours: "1",
    note: "",
  };
}

describe("Always allow this for...", () => {
  it("pre-fills the exact command for this session and posts nothing until the explicit confirm", async () => {
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    render(<Board acts={[perm()]} />);
    const row = screen.getByTestId("dispatch-needs-row");
    const always = within(row).getByTestId("dispatch-perm-always") as HTMLButtonElement;
    expect(always.textContent).toBe("Always allow this for...");
    expect(always.disabled).toBe(false);
    expect(screen.queryByTestId("dispatch-rule-form")).toBeNull();
    fireEvent.click(always);
    // The form is open and pre-filled; nothing was sent.
    expect((screen.getByTestId("dispatch-rule-scope-value") as HTMLInputElement).value).toBe("sess-perm-1");
    expect((screen.getByTestId("dispatch-rule-scope-kind") as HTMLSelectElement).value).toBe("session");
    expect((screen.getByTestId("dispatch-rule-tool-select") as HTMLSelectElement).value).toBe("Bash");
    expect((screen.getByTestId("dispatch-rule-match-select") as HTMLSelectElement).value).toBe("exact");
    expect((screen.getByTestId("dispatch-rule-effect-select") as HTMLSelectElement).value).toBe("allow");
    expect((screen.getByTestId("dispatch-rule-pattern-input") as HTMLInputElement).value).toBe("touch /tmp/kbperm-a");
    expect((screen.getByTestId("dispatch-rule-hours") as HTMLInputElement).value).toBe("1");
    expect(createRule).not.toHaveBeenCalled();
    expect(fetchSpy).not.toHaveBeenCalled();
    // The explicit confirm is the only thing that posts.
    fireEvent.click(screen.getByTestId("dispatch-rule-create"));
    await waitFor(() => expect(createRule).toHaveBeenCalledTimes(1));
    expect(createRule).toHaveBeenCalledWith({
      scope: { kind: "session", value: "sess-perm-1" },
      tool: "Bash",
      arg_field: "command",
      match: "exact",
      effect: "allow",
      pattern: "touch /tmp/kbperm-a",
      expires_in_secs: 3_600,
    });
  });

  it("cancelling the pre-filled form posts nothing", () => {
    render(<Board acts={[perm()]} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    fireEvent.click(screen.getByTestId("dispatch-rule-cancel"));
    expect(screen.queryByTestId("dispatch-rule-form")).toBeNull();
    expect(createRule).not.toHaveBeenCalled();
  });

  it("is disabled, with the reason, for a cut, redacted, argument-less or unlisted request", () => {
    const cases: Array<[Partial<DispatchAct>, RegExp]> = [
      [{ answers: { tool: "Bash", args_sha: "a", args_scrubbed: "echo xxxx...[truncated]" } }, /cut/],
      [{ answers: { tool: "Bash", args_sha: "a", args_scrubbed: "echo [redacted:github-token]" } }, /redacted/],
      [{ answers: { tool: "Bash", args_sha: "a", args_scrubbed: "(no arguments)" } }, /no argument/],
      [{ answers: { tool: "mcp__x__go", args_sha: "a", args_scrubbed: "q=hello" } }, /Bash and file tools/],
    ];
    for (const [over, why] of cases) {
      const { unmount } = render(<Board acts={[perm(over)]} />);
      const always = screen.getByTestId("dispatch-perm-always") as HTMLButtonElement;
      expect(always.disabled).toBe(true);
      expect(screen.getByTestId("dispatch-perm-always-why").textContent).toMatch(why);
      fireEvent.click(always);
      expect(screen.queryByTestId("dispatch-rule-form")).toBeNull();
      unmount();
    }
  });

  it("is disabled, with the reason, for an omp request (its arguments may not have reached kb whole)", () => {
    render(
      <Board
        acts={[
          perm({
            to: { session_id: "sess-omp-1", harness: "omp", cwd_basename: "demo" },
            answers: { tool: "Bash", args_sha: "a", args_scrubbed: "touch /tmp/kbperm-a" },
          }),
        ]}
      />,
    );
    const always = screen.getByTestId("dispatch-perm-always") as HTMLButtonElement;
    expect(always.disabled).toBe(true);
    expect(screen.getByTestId("dispatch-perm-always-why").textContent).toMatch(/omp requests may arrive/);
    fireEvent.click(always);
    expect(screen.queryByTestId("dispatch-rule-form")).toBeNull();
  });

  it("is disabled when the caller cannot act and absent on an agent's proposal", () => {
    const { unmount } = render(<Board acts={[perm()]} canAct={false} />);
    expect((screen.getByTestId("dispatch-perm-always") as HTMLButtonElement).disabled).toBe(true);
    unmount();
    render(<Board acts={[perm({ parent: "d-3", body: { scrubbed: "allow", sha256: "0", len: 5 } })]} />);
    expect(screen.queryByTestId("dispatch-perm-always")).toBeNull();
  });

  it("is not offered at all where no rules editor exists (no handler)", () => {
    render(<NeedsYou acts={[perm()]} canAct actions={actions()} onApprove={vi.fn()} onDeny={vi.fn()} now={NOW} />);
    expect(screen.queryByTestId("dispatch-perm-always")).toBeNull();
  });
});

describe("the audit trail and the pure helpers", () => {
  it("an act a rule decided reads 'allowed by rule d-N' on the board", () => {
    const decided = perm({ state: "delivered", decided_by_rule: { rule_id: "d-12", decision: "allow" } });
    expect(ruleDecisionText(decided)).toBe("allowed by rule d-12");
    expect(ruleDecisionText({ decided_by_rule: { rule_id: "d-13", decision: "deny" } })).toBe("denied by rule d-13");
    expect(ruleDecisionText(perm())).toBeNull();
    render(<ActList rows={[{ act: decided, indent: 0 }]} acts={[decided]} canAct actions={actions()} onStopChain={() => {}} now={NOW} />);
    expect(screen.getByTestId("dispatch-rule-by").textContent).toBe("allowed by rule d-12");
  });

  it("a rule at or past its expiry reads expired with no Revoke and is not counted, with no refetch (DISPCLEAN)", () => {
    const stale = rule({ id: "d-20", expires_at: NOW_S - 1, remaining_secs: 5, state: "active" });
    const live = rule({ id: "d-21" });
    const view = render(
      <Rules rules={[stale, live]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW} />,
    );
    const rows = screen.getAllByTestId("dispatch-rule-row");
    expect(rows[0].getAttribute("data-state")).toBe("expired");
    expect(within(rows[0]).getByTestId("dispatch-rule-left").textContent).toBe("expired");
    expect(within(rows[0]).queryByTestId("dispatch-rule-revoke")).toBeNull();
    expect(within(rows[1]).getByTestId("dispatch-rule-revoke")).toBeTruthy();
    expect(view.container.querySelector(".kb-dispatch__count")?.textContent).toBe("1");
    // The clock ticks past the live rule's expiry: same props, no refetch.
    view.rerender(
      <Rules rules={[stale, live]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW + 3_000_000} />,
    );
    expect(screen.queryAllByTestId("dispatch-rule-revoke")).toHaveLength(0);
    expect(view.container.querySelector(".kb-dispatch__count")?.textContent).toBe("0");
  });

  it("the editor says a deny rule is a convenience, not a guard", () => {
    render(<Rules rules={[]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW} />);
    expect(screen.getByTestId("dispatch-rules").textContent).toContain("a deny rule is a convenience, not a guard");
  });

  it("the time left is spoken in hours, minutes and seconds", () => {
    expect(ruleLeftText(0)).toBe("expired");
    expect(ruleLeftText(45)).toBe("45 s");
    expect(ruleLeftText(3_000)).toBe("50 min");
    expect(ruleLeftText(3_600)).toBe("1 h");
    expect(ruleLeftText(5_400)).toBe("1 h 30 min");
  });

  it("the pre-fill refuses an act with no session", () => {
    expect(ruleFormFromPerm({ kind: "answer", answers: perm().answers, to: undefined }).ok).toBe(false);
  });

  it("the pre-fill drops the background flag word and refuses a sandbox-off call (DISPFIX3)", () => {
    const withArgs = (args_scrubbed: string) => ({
      kind: "answer" as const,
      answers: { tool: "Bash", args_sha: "x", args_scrubbed },
      to: perm().to,
    });
    const bg = ruleFormFromPerm(withArgs("npm test [background]"));
    expect(bg.ok && bg.form.pattern).toBe("npm test");
    const off = ruleFormFromPerm(withArgs("npm test [sandbox off]"));
    expect(off.ok).toBe(false);
    expect(ruleFormFromPerm(withArgs("npm test [sandbox off] [background]")).ok).toBe(false);
  });

  it("the pre-fill refuses an argument with a spelled-out invisible character", () => {
    const withArgs = (args_scrubbed: string) => ({
      kind: "answer" as const,
      answers: { tool: "Bash", args_sha: "x", args_scrubbed },
      to: perm().to,
    });
    const hidden = ruleFormFromPerm(withArgs("npm test \\u{202E}x"));
    expect(!hidden.ok && hidden.why).toContain("invisible character");
    expect(ruleFormFromPerm(withArgs("echo ${x}")).ok).toBe(true);
  });

  it("the sandbox flag is read by position: the words mid-command do not refuse (DISPCLEAN)", () => {
    const withArgs = (args_scrubbed: string) => ({
      kind: "answer" as const,
      answers: { tool: "Bash", args_sha: "x", args_scrubbed },
      to: perm().to,
    });
    const mid = ruleFormFromPerm(withArgs("echo [sandbox off] hi"));
    expect(mid.ok && mid.form.pattern).toBe("echo [sandbox off] hi");
    expect(permFlags("echo [sandbox off] hi")).toEqual({ sandboxOff: false, background: false });
    expect(permFlags("npm test [sandbox off]")).toEqual({ sandboxOff: true, background: false });
    expect(permFlags("npm test [sandbox off] [background]")).toEqual({ sandboxOff: true, background: true });
    expect(permFlags("npm test [background]")).toEqual({ sandboxOff: false, background: true });
  });
});

describe("a draft moves the user to the form (DISPRULEUI)", () => {
  function stubScroll(reduced: boolean) {
    const spy = vi.fn();
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, writable: true, value: spy });
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: reduced && q.includes("reduce"), media: q }));
    return spy;
  }
  afterEach(() => {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    delete (Element.prototype as any).scrollIntoView;
  });

  it("scrolls the form into view, focuses the scope select and shows the status note; a second tap does it again", () => {
    const spy = stubScroll(false);
    render(<Board acts={[perm()]} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    const form = screen.getByTestId("dispatch-rule-form");
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy.mock.instances[0]).toBe(form);
    expect(spy).toHaveBeenCalledWith({ block: "start", behavior: "smooth" });
    expect(document.activeElement).toBe(screen.getByTestId("dispatch-rule-scope-kind"));
    const note = screen.getByTestId("dispatch-rule-draft-note");
    expect(note.getAttribute("role")).toBe("status");
    expect(note.textContent).toMatch(/Review it, then Create rule/);
    // Same card, same unchanged draft: a fresh object each tap, so it moves the user again.
    (document.activeElement as HTMLElement).blur();
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    expect(spy).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(screen.getByTestId("dispatch-rule-scope-kind"));
  });

  it("does not animate under prefers-reduced-motion", () => {
    const spy = stubScroll(true);
    render(<Board acts={[perm()]} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    expect(spy).toHaveBeenCalledWith({ block: "start", behavior: "auto" });
  });

  it("a hand-opened New rule form scrolls nothing and has no draft note", () => {
    const spy = stubScroll(false);
    render(<Rules rules={[]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW} />);
    fireEvent.click(screen.getByTestId("dispatch-rule-new"));
    expect(spy).not.toHaveBeenCalled();
    expect(screen.queryByTestId("dispatch-rule-draft-note")).toBeNull();
  });

  it("Cancel hides the note and reports created=false; Create reports created=true and the card says the rule is for future requests", async () => {
    stubScroll(false);
    const onDone = vi.fn();
    render(<Board acts={[perm()]} onDone={onDone} />);
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    fireEvent.click(screen.getByTestId("dispatch-rule-cancel"));
    expect(onDone).toHaveBeenLastCalledWith(false);
    expect(screen.queryByTestId("dispatch-rule-draft-note")).toBeNull();
    expect(screen.queryByTestId("dispatch-perm-rule-made")).toBeNull();
    fireEvent.click(screen.getByTestId("dispatch-perm-always"));
    fireEvent.click(screen.getByTestId("dispatch-rule-create"));
    await waitFor(() => expect(onDone).toHaveBeenLastCalledWith(true));
    const hint = await screen.findByTestId("dispatch-perm-rule-made");
    expect(hint.textContent).toMatch(/future/);
    expect(hint.textContent).toMatch(/still needs Allow once or Deny/);
    expect((screen.getByTestId("dispatch-perm-allow") as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("DISPINT: a double tap on Create rule", () => {
  const type = (id: string, value: string) => fireEvent.change(screen.getByTestId(id), { target: { value } });
  function Real() {
    const a = useDispatchActions();
    return <Rules rules={[]} canAct actions={a} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW} />;
  }
  function fill() {
    fireEvent.click(screen.getByTestId("dispatch-rule-new"));
    type("dispatch-rule-scope-value", "sess-1");
    type("dispatch-rule-pattern-input", "npm test");
  }

  it("two synchronous clicks post one rule even when the actions layer does not dedupe", async () => {
    render(<Rules rules={[]} canAct actions={actions()} draft={null} onDraftDone={() => {}} onRevoke={() => {}} now={NOW} />);
    fill();
    const create = screen.getByTestId("dispatch-rule-create");
    fireEvent.click(create);
    fireEvent.click(create);
    await waitFor(() => expect(createRule).toHaveBeenCalledTimes(1));
    expect(createRule).toHaveBeenCalledTimes(1);
  });

  it("a 409 duplicate shows its message in the form and re-enables Create rule", async () => {
    createRule.mockRejectedValueOnce(
      new DispatchApiError(409, "rule-duplicate", "an identical rule is already active: d-5"),
    );
    render(<Real />);
    fill();
    const create = screen.getByTestId("dispatch-rule-create") as HTMLButtonElement;
    fireEvent.click(create);
    await waitFor(() =>
      expect(screen.getByTestId("dispatch-rule-error").textContent).toBe("an identical rule is already active: d-5"),
    );
    await waitFor(() => expect(create.disabled).toBe(false));
    expect(screen.getByTestId("dispatch-rule-form")).toBeTruthy();
  });
});
