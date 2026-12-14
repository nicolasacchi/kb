// @vitest-environment jsdom
//
// DISP41 - the questions a session is waiting on: who asked, one button per option, the operator's tap answers
// (free, no consent card), several questions need one pick each, read-only disables every button, an answered or
// expired question leaves the list, an agent's answer is never shown here.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { AskQuestions, openQuestions } from "./AskQuestions";

afterEach(cleanup);

const NOW_MS = 2_000_000 * 1000;

function question(seq: number, over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: 2_000_000 - 5,
    kind: "ask",
    actor: { label: "claimed", kind: "session", id: "sess-1", harness: "claude", strength: "claimed" },
    to: { session_id: "sess-1", harness: "claude", cwd_basename: "" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "free",
    state: "queued",
    unconfirmed: false,
    text: "",
    answers: { tool: "AskUserQuestion", args_sha: "0", args_scrubbed: "[]", question: "Pick a color?" },
    question: { questions: [{ header: "Color", question: "Pick a color?", options: ["Red", "Green", "Blue"] }] },
    ...over,
  };
}

function actions(over: Partial<DispatchActions> = {}): DispatchActions {
  return { busy: () => false, anyBusy: false, error: () => null, run: async () => {}, ...over };
}

function mount(acts: DispatchAct[], over: { canAct?: boolean; actions?: DispatchActions } = {}) {
  const onAnswer = vi.fn();
  render(<AskQuestions acts={acts} canAct={over.canAct ?? true} actions={over.actions ?? actions()} onAnswer={onAnswer} now={NOW_MS} />);
  return { onAnswer };
}

describe("AskQuestions", () => {
  it("shows who asked, the question and one button per option", () => {
    mount([question(4)]);
    const card = screen.getByTestId("dispatch-question");
    expect(within(card).getByTestId("dispatch-sender").textContent).toContain("claude sess-1");
    expect(within(card).getByTestId("dispatch-question-text").textContent).toBe("Pick a color?");
    expect(within(card).getAllByRole("button").map((b) => b.textContent)).toEqual(["Red", "Green", "Blue"]);
  });

  it("one tap on a single question answers with that exact label", () => {
    const { onAnswer } = mount([question(4)]);
    fireEvent.click(screen.getByRole("button", { name: "Answer d-4: Green" }));
    expect(onAnswer).toHaveBeenCalledTimes(1);
    expect(onAnswer).toHaveBeenCalledWith("d-4", ["Green"]);
  });

  it("several questions need one pick each, then Send answers posts them in order", () => {
    const two = question(5, {
      question: {
        questions: [
          { header: "A", question: "Color?", options: ["Red", "Green"] },
          { header: "B", question: "Go?", options: ["Yes", "No"] },
        ],
      },
    });
    const { onAnswer } = mount([two]);
    const send = screen.getByRole("button", { name: "Send answers to d-5" }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Answer d-5: Green" }));
    expect(send.disabled).toBe(true);
    expect(onAnswer).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Answer d-5: No" }));
    expect(send.disabled).toBe(false);
    fireEvent.click(send);
    expect(onAnswer).toHaveBeenCalledWith("d-5", ["Green", "No"]);
  });

  it("read-only (terminal tier not admitted) disables every button", () => {
    mount([question(4)], { canAct: false });
    for (const b of screen.getAllByRole("button")) expect((b as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows the daemon's refusal caption (a stale-block tap)", () => {
    mount([question(4)], { actions: actions({ error: (k) => (k === "answer:d-4" ? "d-4 is no longer waiting for an answer" : null) }) });
    expect(screen.getByTestId("dispatch-question-error").textContent).toContain("no longer waiting");
  });

  it("lists only queued question rows: answered, expired, side questions and agent answers never appear", () => {
    const acts = [
      question(1),
      question(2, { state: "delivered" }),
      question(3, { state: "expired" }),
      question(4, { question: undefined }),
      question(5, { kind: "answer", state: "pending-operator" }),
      question(6, { kind: "send" }),
    ];
    expect(openQuestions(acts).map((a) => a.id)).toEqual(["d-1"]);
    mount(acts);
    expect(screen.getAllByTestId("dispatch-question")).toHaveLength(1);
  });

  it("renders nothing when no question is waiting", () => {
    mount([question(2, { state: "expired" })]);
    expect(screen.queryByTestId("dispatch-questions")).toBeNull();
  });
});
