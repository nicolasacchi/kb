// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import SlateCard, { type SlateCardActions } from "./SlateCard";
import ConfirmProvider from "../ConfirmProvider";
import type { SlateBoardCard, SlateWho } from "../../api/slateTypes";

const agent: SlateWho = {
  origin: "agent",
  harness: "omp",
  session_short: "ab12",
  tag: "omp/ab12",
};

function ask(extra: Partial<SlateBoardCard> = {}): SlateBoardCard {
  return {
    seq: 7,
    id: "x",
    kind: "ask",
    line: "which db?",
    who: agent,
    age_secs: 120,
    tier: "whole",
    marks: 0,
    pinned: false,
    contested: false,
    body: null,
    marks_by: [],
    has_sketch: false,
    ...extra,
  };
}

function mount(card: SlateBoardCard, mobile = false, onAnswer?: () => void) {
  const qc = new QueryClient();
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <SlateCard card={card} mobile={mobile} actions={onAnswer ? { onAnswer } : {}} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

afterEach(cleanup);

describe("SlateCard addressed asks", () => {
  it("emphasizes → you", () => {
    mount(ask({ to: "you" }));
    const chip = screen.getByText("→ you");
    expect(chip.classList.contains("is-you")).toBe(true);
  });

  it("shows a neutral chip for a harness addressee", () => {
    mount(ask({ to: "omp" }));
    const chip = screen.getByText("→ omp");
    expect(chip.classList.contains("is-you")).toBe(false);
  });

  it("shows no addressee chip when absent or any", () => {
    mount(ask());
    expect(document.querySelector(".slate-card__to")).toBeNull();
    cleanup();
    mount(ask({ to: "any" }));
    expect(document.querySelector(".slate-card__to")).toBeNull();
  });

  it("state chip is open at 0 answers", () => {
    mount(ask({ answers: 0 }));
    expect(screen.getByText("open")).toBeTruthy();
    expect(screen.queryByText(/waiting for asker/)).toBeNull();
  });

  it("state chip says answered — waiting for asker above 0 answers, with the last answer", () => {
    mount(
      ask({
        answers: 2,
        last_answer: {
          seq: 9,
          line: "use sqlite",
          who: { origin: "human", harness: "spa", session_short: "", tag: "you" },
          age_secs: 3700,
        },
      }),
    );
    expect(screen.getByText("answered — waiting for asker")).toBeTruthy();
    const la = screen.getByTestId("slate-last-answer");
    expect(la.textContent).toContain("[you]");
    expect(la.textContent).toContain("use sqlite");
    expect(la.textContent).toContain("1h");
  });

  it("renders an agent last answer by its tag", () => {
    mount(
      ask({
        answers: 1,
        last_answer: { seq: 9, line: "pg", who: agent, age_secs: 30 },
      }),
    );
    expect(screen.getByTestId("slate-last-answer").textContent).toContain("omp/ab12");
  });

  it("offers answer on desktop and on mobile (D35), on an ask only", () => {
    mount(ask(), false, () => {});
    expect(document.querySelector('[data-act="answer"]')).toBeTruthy();
    cleanup();
    mount(ask(), true, () => {});
    expect(document.querySelector('[data-act="answer"]')).toBeTruthy();
    cleanup();
    mount(ask({ kind: "hand", to: "omp", answers: undefined }), true, () => {});
    expect(document.querySelector('[data-act="answer"]')).toBeNull();
  });

  it("non-ask cards get no ask chips", () => {
    mount(ask({ kind: "hand", to: "omp", answers: undefined }));
    expect(document.querySelector(".slate-card__askstate")).toBeNull();
  });

  it("a hand with to and last_answer gets no ask chips or answer block", () => {
    mount(
      ask({
        kind: "hand",
        to: "omp",
        answers: 1,
        last_answer: { seq: 9, line: "pg", who: agent, age_secs: 30 },
      }),
    );
    expect(document.querySelector(".slate-card__to")).toBeNull();
    expect(document.querySelector(".slate-card__askstate")).toBeNull();
    expect(screen.queryByTestId("slate-last-answer")).toBeNull();
  });

  it("author_ended shows the asker-ended chip and text", () => {
    mount(ask({ answers: 1, author_ended: true }));
    expect(screen.getByText("answered — asker ended")).toBeTruthy();
    expect(screen.getByText("asker ended")).toBeTruthy();
    expect(screen.queryByText(/waiting for asker/)).toBeNull();
  });

  it("a human asker says waiting for you", () => {
    mount(
      ask({
        answers: 1,
        who: { origin: "human", harness: "spa", session_short: "", tag: "you" },
      }),
    );
    expect(screen.getByText("answered — waiting for you")).toBeTruthy();
    expect(screen.queryByText("asker ended")).toBeNull();
  });

  it("the addressee chip has an accessible name", () => {
    mount(ask({ to: "omp" }));
    expect(screen.getByLabelText("addressed to omp")).toBeTruthy();
  });
});

describe("SlateCard marks and age", () => {
  it("draws the kind and the liveness as icons beside their words, never as emoji", () => {
    mount(ask({ kind: "take", liveness: "stale", pinned: true, contested: true }));
    const head = document.querySelector(".slate-card__head")!;
    expect(head.querySelectorAll(".slate-icon")).toHaveLength(4);
    for (const word of ["TAKE", "pinned", "stale?", "contested"]) {
      expect(head.textContent).toContain(word);
    }
    expect(head.textContent).not.toMatch(/\p{Extended_Pictographic}/u);
  });

  it("an old post is stepped by its ink, never faded as a whole", () => {
    mount(ask({ age_secs: 9 * 86400 }));
    const card = document.getElementById("slate-post-7")!;
    expect(card.dataset.age).toBe("old");
    expect(card.style.opacity).toBe("");
  });
});

function mountWith(card: SlateBoardCard, mobile: boolean, actions: SlateCardActions) {
  const qc = new QueryClient();
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <ConfirmProvider>
          <SlateCard card={card} mobile={mobile} isOperator actions={actions} />
        </ConfirmProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("SlateCard phone actions (PH2-SESB)", () => {
  // jsdom has no <dialog> modal API; the confirm host calls showModal on mount.
  beforeAll(() => {
    const proto = HTMLDialogElement.prototype as unknown as Record<string, unknown>;
    proto.showModal = function (this: HTMLDialogElement) {
      this.setAttribute("open", "");
    };
    proto.close = function (this: HTMLDialogElement) {
      this.removeAttribute("open");
    };
  });
  const acts = () => ({
    onMark: vi.fn(),
    onDrop: vi.fn(),
    onDone: vi.fn(),
    onAnswer: vi.fn(),
    onEdit: vi.fn(),
    onPin: vi.fn(),
    onTake: vi.fn(),
  });

  it("done, answer and mark are icon-only buttons named by aria-label, with no glyph text", () => {
    const a = acts();
    mountWith(ask(), true, a);
    for (const name of ["mark", "done", "answer"]) {
      const b = screen.getByRole("button", { name });
      expect(b.querySelector("svg")).not.toBeNull();
      expect(b.textContent).toBe("");
      expect(b.classList.contains("slate-card__act--cell")).toBe(true);
    }
    fireEvent.click(screen.getByRole("button", { name: "mark" }));
    expect(a.onMark).toHaveBeenCalledTimes(1);
    const foot = document.querySelector(".slate-card__acts")!;
    expect(foot.textContent).toBe("");
    expect(document.querySelector(".slate-card__glyph")).toBeNull();
  });

  it("drop leaves the footer; More opens a sheet; cancelling the confirm posts nothing", async () => {
    const a = acts();
    mountWith(ask(), true, a);
    expect(document.querySelector(".slate-card__acts [data-act='drop']")).toBeNull();
    expect(document.querySelector('[data-act="edit"]')).toBeNull();
    expect(document.querySelector('[data-act="pin"]')).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "more actions" }));
    fireEvent.click(document.querySelector('[data-act="drop"]')!);
    const cancel = await waitFor(() => {
      const el = document.querySelector<HTMLElement>(".confirm__cancel");
      expect(el).not.toBeNull();
      return el!;
    });
    fireEvent.click(cancel);
    await Promise.resolve();
    expect(a.onDrop).not.toHaveBeenCalled();
  });

  it("confirming the drop calls onDrop once, marked confirmed", async () => {
    const a = acts();
    mountWith(ask(), true, a);
    fireEvent.click(screen.getByRole("button", { name: "more actions" }));
    fireEvent.click(document.querySelector('[data-act="drop"]')!);
    const go = await waitFor(() => {
      const el = document.querySelector<HTMLElement>(".confirm__go");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(document.body.textContent).toContain("Drop #7?");
    fireEvent.click(go);
    await waitFor(() => expect(a.onDrop).toHaveBeenCalledTimes(1));
    expect(a.onDrop.mock.calls[0][1]).toEqual({ confirmed: true });
  });

  it("a live agent's coordination post folds its warning into the ONE confirm", async () => {
    const a = acts();
    mountWith(ask({ kind: "take", liveness: "live" }), true, a);
    fireEvent.click(screen.getByRole("button", { name: "more actions" }));
    fireEvent.click(document.querySelector('[data-act="drop"]')!);
    await waitFor(() => expect(document.body.textContent).toContain("Drop anyway?"));
    expect(document.body.textContent).toContain("is live and holds this take");
  });

  it("desktop (DK-SESS-B): primary verb keeps its word, mark/edit/pin/drop are icon-only buttons", () => {
    const a = acts();
    mountWith(ask(), false, a);
    for (const act of ["done", "answer"]) {
      const b = document.querySelector(`[data-act="${act}"]`)!;
      expect(b.textContent).toBe(act);
    }
    for (const [act, name] of [
      ["mark", "mark"],
      ["edit", "edit"],
      ["pin", "pin"],
      ["drop", "drop"],
    ] as const) {
      const b = screen.getByRole("button", { name });
      expect(b.getAttribute("data-act")).toBe(act);
      expect(b.textContent).toBe("");
      expect(b.querySelector("svg")).not.toBeNull();
      expect(b.getAttribute("title")).toBeTruthy();
    }
    const foot = document.querySelector(".slate-card__acts")!;
    expect(foot.textContent).toBe("doneanswer");
    expect(foot.textContent).not.toContain("\u2B55");
    expect(document.querySelector('[data-act="more"]')).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "mark" }));
    fireEvent.click(screen.getByRole("button", { name: "edit" }));
    fireEvent.click(screen.getByRole("button", { name: "drop" }));
    expect(a.onMark).toHaveBeenCalledTimes(1);
    expect(a.onEdit).toHaveBeenCalledTimes(1);
    expect(a.onDrop).toHaveBeenCalledTimes(1);
  });

  it("desktop pin flips its label and aria-pressed; take keeps its word on a hand", () => {
    const a = acts();
    mountWith(ask({ kind: "hand", pinned: true }), false, a);
    const pin = screen.getByRole("button", { name: "unpin" });
    expect(pin.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(pin);
    expect(a.onPin).toHaveBeenCalledWith(expect.anything(), false);
    expect(document.querySelector('[data-act="take"]')!.textContent).toContain("take");
    cleanup();
    mountWith(ask({ kind: "hand" }), false, a);
    expect(screen.getByRole("button", { name: "pin" }).getAttribute("aria-pressed")).toBe("false");
  });
});

describe("SlateCard mentioned hands", () => {
  it("names who mentioned an unaccepted hand, which stays unacknowledged", () => {
    mount(
      ask({
        kind: "hand",
        acknowledged: false,
        mentioned_by: { seq: 9, who: agent, age_secs: 840 },
      }),
    );
    const chip = document.querySelector(".slate-card__mentioned");
    expect(chip?.textContent).toBe("mentioned by omp/ab12, 14m ago");
    expect(screen.getByText("UNACKNOWLEDGED")).toBeTruthy();
  });

  it("shows nothing without a mention", () => {
    mount(ask({ kind: "hand", acknowledged: false }));
    expect(document.querySelector(".slate-card__mentioned")).toBeNull();
  });
});
