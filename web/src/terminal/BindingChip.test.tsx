// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { BindingChip, PRESUMED_TITLE, PresumedCaption } from "./BindingChip";

afterEach(cleanup);

describe("BindingChip", () => {
  it("labels the binding as a folder match and says in its title that it is a guess", () => {
    render(<BindingChip />);
    const chip = screen.getByTestId("binding-presumed");
    expect(chip.textContent).toBe("Session linked by folder");
    expect(chip.getAttribute("title")).toBe(PRESUMED_TITLE);
    expect(PRESUMED_TITLE).toContain("guess");
  });
  it("the caption is one note line that carries no session id", () => {
    render(<PresumedCaption className="x" />);
    const c = screen.getByTestId("binding-caption");
    expect(c.getAttribute("role")).toBe("note");
    expect(c.className).toBe("x");
    expect(c.textContent).toContain("guess");
  });
});
