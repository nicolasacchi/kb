// @vitest-environment jsdom
// Nothing was found: one sentence that is true, and under it at most one more thing.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ZeroHitRecovery, { WordNowhere, type ZeroHitRecoveryProps } from "./ZeroHitRecovery";

const show = (over: Partial<ZeroHitRecoveryProps> = {}) => {
  const onNear = vi.fn();
  render(<ZeroHitRecovery partial={false} waiting={false} near={null} say={null} onNear={onNear} {...over} />);
  return onNear;
};
const said = () => screen.getByRole("status").textContent;

afterEach(cleanup);

describe("ZeroHitRecovery", () => {
  it("says it plainly, with no button when there is nothing to do", () => {
    show();
    expect(said()).toBe("Nothing with these words.");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("does not speak for what gave no answer", () => {
    show({ partial: true });
    expect(said()).toBe("Nothing with these words in what answered.");
  });

  it("proposes a word, and searches it only when it is pressed", () => {
    const onNear = show({ near: "raspberry" });
    expect(onNear).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Search “raspberry”?" }));
    expect(onNear).toHaveBeenCalledWith("raspberry");
  });

  it("the place of the second thing is there before it comes, and is empty while it is waited for", () => {
    show({ waiting: true, choices: { label: "Take off the choices", onClear: () => {} } });
    const place = document.querySelector(".kb-zero__next");
    expect(place?.childElementCount).toBe(0);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("a word that is there comes before the choices, and so does the word that finds nothing", () => {
    const choices = { label: "Take off the choices", onClear: () => {} };
    show({ near: "raspberry", say: "“rasberry” is the word that finds nothing.", choices });
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Search “raspberry”?"]);
    cleanup();
    show({ say: "“zzyzx” is the word that finds nothing.", choices });
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getByText("“zzyzx” is the word that finds nothing.")).toBeTruthy();
  });

  it("at the end of a short list the word is named and the other one is proposed", () => {
    const onNear = vi.fn();
    render(<WordNowhere say="“rasberry” is the word that finds nothing." near="raspberry tart" onNear={onNear} />);
    expect(screen.getByText(/is the word that finds nothing/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Search “raspberry tart”?" }));
    expect(onNear).toHaveBeenCalledWith("raspberry tart");
    cleanup();
    const { container } = render(<WordNowhere say={null} near={null} onNear={onNear} />);
    expect(container.childElementCount).toBe(0);
  });

  it("with choices in force the one button takes them off", () => {
    const onClear = vi.fn();
    show({ choices: { label: "Take off the choices", onClear } });
    expect(said()).toBe("Nothing with these words and these choices.");
    expect(screen.getAllByRole("button")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Take off the choices" }));
    expect(onClear).toHaveBeenCalledTimes(1);
  });

  it("without words it speaks of the filters", () => {
    show({ browse: true });
    expect(said()).toBe("Nothing here has all these filters.");
  });
});
