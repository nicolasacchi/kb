// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { AnswerPoints } from "./AnswerPoints";

afterEach(cleanup);

const ANSWER = "Ho tre proposte per la pagina:\n\n- **A.** Regole\n- **B.** Modello\n- **C.** Bottoni\n\nDimmi quali.";
const press = (testid: string) => fireEvent.click(screen.getByTestId(testid));

describe("the points under an answer", () => {
  it("writes for the chosen ones, in the order of the answer, and starts afresh", () => {
    const write = vi.fn();
    render(<AnswerPoints answer={ANSWER} onWrite={write} />);
    press("answer-point-C");
    press("answer-point-A");
    expect(screen.getByTestId("answer-point-A").getAttribute("aria-pressed")).toBe("true");
    press("answer-points-write");
    expect(write).toHaveBeenLastCalledWith("Procedi con i punti A e C, in parallelo.");
    expect(screen.getByTestId("answer-point-A").getAttribute("aria-pressed")).toBe("false");
  });

  it("writes for all of them when none is chosen, one after the other when asked", () => {
    const write = vi.fn();
    render(<AnswerPoints answer={ANSWER} onWrite={write} />);
    press("answer-points-write");
    expect(write).toHaveBeenLastCalledWith("Procedi con tutti i punti, in parallelo.");
    press("answer-points-parallel");
    press("answer-points-write");
    expect(write).toHaveBeenLastCalledWith("Procedi con tutti i punti.");
  });

  it("keeps the chosen ones, whole, for later; there is no button where the project is not known", () => {
    const keep = vi.fn();
    render(<AnswerPoints answer={ANSWER} onWrite={() => {}} onKeep={keep} />);
    press("answer-point-B");
    press("answer-points-keep");
    expect(keep).toHaveBeenLastCalledWith([{ label: "B", text: "Modello", full: "Modello" }]);
    press("answer-points-keep");
    expect((keep.mock.lastCall?.[0] as unknown[]).length).toBe(3);
    cleanup();
    render(<AnswerPoints answer={ANSWER} onWrite={() => {}} />);
    expect(screen.queryByTestId("answer-points-keep")).toBeNull();
  });

  it("is not there under an answer without points", () => {
    const { container } = render(<AnswerPoints answer="Done." onWrite={() => {}} />);
    expect(container.innerHTML).toBe("");
  });
});
