// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { AddTextSection } from "./files/AddTextSection";
import { holdsWork } from "./heldWork";

afterEach(cleanup);

describe("holdsWork", () => {
  it.each<[string, boolean]>([
    ["<input>", false],
    ["<textarea></textarea>", false],
    ['<input value="a query">', true],
    ['<input type="search" value="a query">', true],
    ["<div><textarea>a draft</textarea></div>", true],
    ['<input value="note.txt" data-suggested>', false],
    ['<input type="checkbox" value="on" checked><input type="radio" value="a"><input type="hidden" value="x"><button>Send</button>', false],
  ])("%s: %s", (html, want) => {
    const el = document.createElement("div");
    el.innerHTML = html;
    expect(holdsWork(el)).toBe(want);
  });

  it("an empty text field with the focus counts, a focused button does not", () => {
    render(
      <div data-testid="side">
        <input data-testid="field" />
        <button>Send</button>
      </div>,
    );
    act(() => screen.getByTestId("field").focus());
    expect(holdsWork(screen.getByTestId("side"))).toBe(true);
    act(() => screen.getByRole("button").focus());
    expect(holdsWork(screen.getByTestId("side"))).toBe(false);
    expect(holdsWork(null)).toBe(false);
  });

  it("the Files tab's suggested file name is no work until it is edited", () => {
    const { container } = render(
      <QueryClientProvider client={new QueryClient()}>
        <AddTextSection termId="t1" />
      </QueryClientProvider>,
    );
    const name = screen.getByTestId("addtext-name") as HTMLInputElement;
    expect(name.value).not.toBe("");
    expect(holdsWork(container)).toBe(false);
    fireEvent.change(name, { target: { value: "mine.txt" } });
    expect(holdsWork(container)).toBe(true);
  });
});
