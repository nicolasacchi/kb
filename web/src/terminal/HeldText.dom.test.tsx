// @vitest-environment jsdom
// The kept text beside the terminal: what it says, and what its buttons do.

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HeldText, type HeldTextProps } from "./HeldText";

afterEach(cleanup);

function show(over: Partial<HeldTextProps> = {}) {
  const props = { held: { text: "ls <b>", full: false }, phase: "reconnecting", onSend: vi.fn(), onDiscard: vi.fn(), giveFocus: vi.fn(), ...over };
  const view = render(<HeldText {...props} />);
  return { props, again: (next: Partial<HeldTextProps>) => view.rerender(<HeldText {...props} {...next} />) };
}
const send = (): HTMLElement => screen.getByTestId("kb-term-held-send");

describe("HeldText", () => {
  it("shows the text as text; Send works only on a live terminal", () => {
    const { props, again } = show();
    expect(screen.getByTestId("kb-term-held-text").textContent).toBe("ls <b>");
    fireEvent.click(send());
    expect(props.onSend).not.toHaveBeenCalled();
    again({ phase: "live" });
    expect(props.onSend).not.toHaveBeenCalled();
    fireEvent.click(send());
    expect(props.onSend).toHaveBeenCalledTimes(1);
  });

  it("an ended terminal says that it takes nothing, and leaves Discard", () => {
    const { props } = show({ phase: "ended" });
    expect(screen.getAllByRole("status")[0].textContent).toContain("takes no input");
    fireEvent.click(send());
    expect(props.onSend).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("kb-term-held-discard"));
    expect(props.onDiscard).toHaveBeenCalledTimes(1);
  });

  it("says that a piece did not fit", () => {
    show({ held: { text: "a", full: true } });
    expect(screen.getByTestId("kb-term-held-full")).toBeTruthy();
  });

  it("gives the keyboard back only when it was on its button", () => {
    const { props } = show();
    const discard = screen.getByTestId("kb-term-held-discard");
    fireEvent.click(discard);
    expect(props.giveFocus).not.toHaveBeenCalled();
    discard.focus();
    fireEvent.click(discard);
    expect(props.giveFocus).toHaveBeenCalledTimes(1);
  });

  it("nothing kept, nothing shown", () => {
    show({ held: null });
    expect(screen.queryByTestId("kb-term-held")).toBeNull();
  });
});
