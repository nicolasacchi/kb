// @vitest-environment jsdom
//
// DISP31 - the consent card: who wants to do what to whom, the full scrubbed text, the time left, and one tap per
// message (Approve, Edit then Approve, Deny). Edit posts the operator's own words; an expired card is disabled; a
// `text-lost` refusal says the text is gone and leaves only Deny and Edit; read-only disables everything; there is
// no "approve all".
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { NeedsYou } from "./NeedsYou";

afterEach(cleanup);

const NOW_MS = 2_000_000 * 1000;

function act(seq: number, over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: 2_000_000 - 60,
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
    expires_at: 2_000_000 + 247,
    ...over,
  };
}

function actions(over: Partial<DispatchActions> = {}): DispatchActions {
  return { busy: () => false, anyBusy: false, error: () => null, run: async () => {}, ...over };
}

function mount(acts: DispatchAct[], over: { canAct?: boolean; actions?: DispatchActions } = {}) {
  const onApprove = vi.fn();
  const onDeny = vi.fn();
  render(
    <NeedsYou
      acts={acts}
      canAct={over.canAct ?? true}
      actions={over.actions ?? actions()}
      onApprove={onApprove}
      onDeny={onDeny}
      now={NOW_MS}
    />,
  );
  return { onApprove, onDeny };
}

describe("consent card", () => {
  it("names the sender (claimed), the target, the full text and the time left", () => {
    mount([act(1)]);
    const row = screen.getByTestId("dispatch-needs-row");
    expect(within(row).getByTestId("dispatch-sender").textContent).toContain("claimed");
    expect(within(row).getByTestId("dispatch-sender").textContent).toContain("s-1");
    expect(row.textContent).toContain("omp s-target (repo)");
    expect(within(row).getByTestId("dispatch-needs-text").textContent).toBe("full text of 1\nsecond line");
    expect(within(row).getByTestId("dispatch-needs-left").textContent).toBe("expires in 4:07");
    expect(row.textContent).toContain("one tap releases this message only");
  });

  it("shows a pending resume as a kind with its cost line, omitting the size when unknown", () => {
    mount([
      act(1, { kind: "resume", resume_cost: { bytes: 5 * 1024 * 1024, segments: 3 } }),
      act(2, { kind: "resume", resume_cost: { segments: 1 } }),
      act(3),
    ]);
    const rows = screen.getAllByTestId("dispatch-needs-row");
    expect(within(rows[0]).getByText("resume")).toBeTruthy();
    expect(within(rows[0]).getByTestId("dispatch-needs-resume-cost").textContent).toBe(
      "Resumes a finished session: 3 segments, ~5.0 MiB",
    );
    expect(within(rows[1]).getByTestId("dispatch-needs-resume-cost").textContent).toBe(
      "Resumes a finished session: 1 segment",
    );
    expect(within(rows[2]).queryByTestId("dispatch-needs-resume-cost")).toBeNull();
    // A resume's words can be edited before the tap, like a send's.
    expect(within(rows[0]).getByRole("button", { name: "Edit d-1" })).toBeTruthy();
  });

  it("shows the consent note as one paragraph under the cost line, and only when the act carries one", () => {
    mount([
      act(1, {
        kind: "resume",
        resume_cost: { segments: 1 },
        consent_note: "This session was stopped. Approving lifts the stop for it and its sub-sessions.",
      }),
      act(2),
    ]);
    const rows = screen.getAllByTestId("dispatch-needs-row");
    expect(within(rows[0]).getByTestId("dispatch-needs-note").textContent).toBe(
      "This session was stopped. Approving lifts the stop for it and its sub-sessions.",
    );
    expect(within(rows[1]).queryByTestId("dispatch-needs-note")).toBeNull();
  });

  it("offers Approve, Edit and Deny per card and no approve-all", () => {
    mount([act(1), act(2)]);
    expect(screen.getAllByRole("button", { name: /^Approve d-/ })).toHaveLength(2);
    expect(screen.getAllByRole("button", { name: /^Edit d-/ })).toHaveLength(2);
    expect(screen.getAllByRole("button", { name: /^Deny d-/ })).toHaveLength(2);
    expect(screen.queryByRole("button", { name: /all/i })).toBeNull();
  });

  it("Approve sends the id alone (no text); Deny sends the id", () => {
    const { onApprove, onDeny } = mount([act(1)]);
    fireEvent.click(screen.getByRole("button", { name: "Approve d-1" }));
    expect(onApprove).toHaveBeenCalledWith("d-1");
    fireEvent.click(screen.getByRole("button", { name: "Deny d-1" }));
    expect(onDeny).toHaveBeenCalledWith("d-1");
  });

  it("Edit opens a box prefilled with the scrubbed text and Approve edited posts the new words", () => {
    const { onApprove } = mount([act(1)]);
    fireEvent.click(screen.getByRole("button", { name: "Edit d-1" }));
    const box = screen.getByRole("textbox", { name: "Edited text of d-1" }) as HTMLTextAreaElement;
    expect(box.value).toBe("full text of 1\nsecond line");
    // The plain Approve is out of the way while editing: one tap, one meaning.
    expect(screen.queryByRole("button", { name: "Approve d-1" })).toBeNull();
    fireEvent.change(box, { target: { value: "my own words" } });
    fireEvent.click(screen.getByRole("button", { name: "Approve edited d-1" }));
    expect(onApprove).toHaveBeenCalledWith("d-1", "my own words");
    // An empty edit cannot be approved.
    fireEvent.change(box, { target: { value: "   " } });
    expect((screen.getByRole("button", { name: "Approve edited d-1" }) as HTMLButtonElement).disabled).toBe(true);
    // Cancel restores the stored text.
    fireEvent.click(screen.getByRole("button", { name: "Cancel edit of d-1" }));
    expect(screen.getByRole("button", { name: "Approve d-1" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Edit d-1" }));
    expect((screen.getByRole("textbox", { name: "Edited text of d-1" }) as HTMLTextAreaElement).value).toBe(
      "full text of 1\nsecond line",
    );
  });

  it("an expired card says so and disables Approve and Edit (Deny stays to clear it)", () => {
    mount([act(1, { expires_at: 2_000_000 - 1 })]);
    const row = screen.getByTestId("dispatch-needs-row");
    expect(within(row).getByTestId("dispatch-needs-left").textContent).toBe("expired");
    expect((screen.getByRole("button", { name: "Approve d-1" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Edit d-1" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Deny d-1" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("a text-lost refusal explains it, disables plain Approve and keeps Edit and Deny", () => {
    mount([act(1)], {
      actions: actions({ error: (k) => (k === "approve:d-1" ? "text-lost: gone after a restart" : null) }),
    });
    expect(screen.getByTestId("dispatch-needs-lost").textContent).toMatch(/only held in memory/);
    expect((screen.getByRole("button", { name: "Approve d-1" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Edit d-1" }) as HTMLButtonElement).disabled).toBe(false);
    expect((screen.getByRole("button", { name: "Deny d-1" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("a text with a hidden part says so, disables plain Approve and keeps Edit and Deny", () => {
    const note = "kb hid part of this text because it looks like a secret.";
    const { onApprove } = mount([act(1, { text_redacted: true, consent_note: note })]);
    expect(screen.getByTestId("dispatch-needs-note").textContent).toBe(note);
    const plain = screen.getByRole("button", { name: "Approve d-1" }) as HTMLButtonElement;
    expect(plain.disabled).toBe(true);
    fireEvent.click(plain);
    expect(onApprove).not.toHaveBeenCalled();
    expect((screen.getByRole("button", { name: "Deny d-1" }) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Edit d-1" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Edited text of d-1" }), { target: { value: "my words" } });
    fireEvent.click(screen.getByRole("button", { name: "Approve edited d-1" }));
    expect(onApprove).toHaveBeenCalledWith("d-1", "my words");
  });

  it("other refusals show the server's words", () => {
    mount([act(1)], { actions: actions({ error: () => "expired: the operator did not answer" }) });
    expect(screen.getByTestId("dispatch-needs-error").textContent).toContain("expired:");
  });

  it("read-only (terminal tier not admitted) disables every button", () => {
    mount([act(1)], { canAct: false });
    for (const name of ["Approve d-1", "Edit d-1", "Deny d-1"]) {
      expect((screen.getByRole("button", { name }) as HTMLButtonElement).disabled).toBe(true);
    }
  });

  it("a pending start shows the cwd basename, and its text can be edited", () => {
    mount([act(1, { kind: "start", to: { harness: "claude", cwd_basename: "proj" } })]);
    const row = screen.getByTestId("dispatch-needs-row");
    expect(row.textContent).toContain("claude new session (proj)");
    expect(screen.getByRole("button", { name: "Edit d-1" })).toBeTruthy();
  });

  it("a pending start names the full directory when the daemon sent it, and nothing when it did not", () => {
    const to = { harness: "claude", cwd_basename: "proj" };
    mount([act(1, { kind: "start", to, cwd: "/srv/elsewhere/proj" }), act(2, { kind: "start", to })]);
    const rows = screen.getAllByTestId("dispatch-needs-row");
    expect(within(rows[0]).getByTestId("dispatch-needs-cwd").textContent).toBe("Starts in /srv/elsewhere/proj");
    expect(within(rows[1]).queryByTestId("dispatch-needs-cwd")).toBeNull();
  });

  it("DISP33: a pending interrupt shows a distinct STOP warning, is editable, and a send does not show it", () => {
    const { onApprove } = mount([act(1, { kind: "interrupt" }), act(2)]);
    const rows = screen.getAllByTestId("dispatch-needs-row");
    const warn = within(rows[0]).getByTestId("dispatch-needs-interrupt");
    expect(warn.textContent).toMatch(/STOP what the target is doing right now/);
    expect(warn.textContent).toMatch(/current turn/);
    expect(warn.textContent).toMatch(/Anything unsaved in that turn is lost/);
    expect(within(rows[0]).getByText("interrupt")).toBeTruthy();
    expect(within(rows[1]).queryByTestId("dispatch-needs-interrupt")).toBeNull();
    // The Approve button text is unchanged.
    expect(screen.getByRole("button", { name: "Approve d-1" }).textContent).toBe("Approve");
    // Edit posts the operator's words.
    fireEvent.click(screen.getByRole("button", { name: "Edit d-1" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Edited text of d-1" }), { target: { value: "new words" } });
    fireEvent.click(screen.getByRole("button", { name: "Approve edited d-1" }));
    expect(onApprove).toHaveBeenCalledWith("d-1", "new words");
  });

  it("a pending stop names the act it stops, has no text box and no Edit, and can be approved", () => {
    const { onApprove } = mount([act(1, { kind: "stop", body: undefined, parent: "d-0", expires_at: 2_000_000 + 100 })]);
    expect(screen.getByTestId("dispatch-needs-stopof").textContent).toContain("d-0");
    expect(screen.queryByTestId("dispatch-needs-text")).toBeNull();
    expect(screen.queryByRole("button", { name: "Edit d-1" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Approve d-1" }));
    expect(onApprove).toHaveBeenCalledWith("d-1");
  });
});
