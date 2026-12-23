// @vitest-environment jsdom
//
// GSPA2R Q2 - the Preview can never take the page down. A renderer that throws is caught by a boundary around the
// preview alone (the rest of the page stays), and a text over a bound is not given to the renderer at all.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";

const m = vi.hoisted(() => ({ render: vi.fn() }));
vi.mock("react-markdown", () => ({
  default: (props: { children: string }) => m.render(props),
}));

import { PreviewPane } from "./PreviewPane";

beforeEach(() => {
  m.render.mockReset();
  m.render.mockImplementation(() => {
    throw new Error("the renderer fell over");
  });
  // The boundary logs what it caught; the test reads the page, not the console.
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function Page({ source }: { source: string }) {
  const [paused, setPaused] = useState(false);
  return (
    <div>
      <button type="button" onClick={() => setPaused(true)} data-testid="stop">
        {paused ? "Resume all" : "Pause all"}
      </button>
      <PreviewPane source={source} resetKey="a" />
    </div>
  );
}

describe("PreviewPane", () => {
  it("a renderer that throws leaves the sentence, and the page around it keeps working", () => {
    render(<Page source={"# fine\n\ntext"} />);
    expect(screen.getByTestId("guests-preview-failed").textContent).toBe("Preview unavailable for this text. Read the source.");
    expect(m.render).toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("stop"));
    expect(screen.getByTestId("stop").textContent).toBe("Resume all");
  });

  it("a text over 64 KiB is never given to the renderer", () => {
    render(<Page source={"x".repeat(64 * 1024 + 1)} />);
    expect(screen.getByTestId("guests-preview-refused").textContent).toBe("This text is too large to preview. Read the source.");
    expect(m.render).not.toHaveBeenCalled();
    expect(screen.queryByTestId("guests-preview-failed")).toBeNull();
  });

  it("a text over 2,000 lines is never given to the renderer", () => {
    render(<Page source={"a\n".repeat(2001)} />);
    expect(screen.getByTestId("guests-preview-refused")).toBeTruthy();
    expect(m.render).not.toHaveBeenCalled();
  });

  it("a line with more than 200 nesting markers is never given to the renderer", () => {
    render(<Page source={">".repeat(201) + " deep"} />);
    expect(screen.getByTestId("guests-preview-refused")).toBeTruthy();
    expect(m.render).not.toHaveBeenCalled();
  });

  it("a text inside every bound is drawn by the renderer", () => {
    m.render.mockImplementation(() => <p data-testid="drawn">ok</p>);
    render(<Page source={"> one level\n\n- a\n- b\n"} />);
    expect(screen.getByTestId("drawn")).toBeTruthy();
    expect(screen.queryByTestId("guests-preview-refused")).toBeNull();
    expect(screen.queryByTestId("guests-preview-failed")).toBeNull();
  });
});
