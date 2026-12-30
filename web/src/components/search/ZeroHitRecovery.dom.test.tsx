// @vitest-environment jsdom
// Nothing was found: one sentence that is true, and at most one button.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ZeroHitRecovery, { type ZeroHitRecoveryProps } from "./ZeroHitRecovery";

const show = (over: Partial<ZeroHitRecoveryProps> = {}) => {
  const onNear = vi.fn();
  render(<ZeroHitRecovery partial={false} near={null} onNear={onNear} {...over} />);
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

  it("with choices in force the one button takes them off, before any other proposal", () => {
    const onClear = vi.fn();
    show({ near: "raspberry", choices: { label: "Take off the choices", onClear } });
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
