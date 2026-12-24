// @vitest-environment jsdom
// What stands around the panes and follows the page: no preview of a terminal that is in sight, and the
// "focus the terminal" of the commands goes to the active pane.

import type { ReactElement } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const request = vi.hoisted(() => vi.fn());
vi.mock("../peek/peekControl", async (orig) => ({ ...(await orig<object>()), requestPeek: request }));
vi.mock("../prefetchPanel", () => ({ prefetchTerminalPanel: () => {} }));

import { focusTerminalPane } from "../commands/palette/sendEntry";
import { usePeekTrigger } from "../peek/usePeekTrigger";
import { publishSplit } from "./splitPage";

function Mark({ id }: { id: string }): ReactElement {
  return <button type="button" aria-label={id} {...usePeekTrigger(id)} />;
}

beforeEach(() => {
  request.mockReset();
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList);
});
afterEach(() => {
  cleanup();
  publishSplit(null);
  vi.unstubAllGlobals();
});

describe("the hover preview", () => {
  it("shows neither of two terminals in sight, and shows the one a narrow window hides", () => {
    render(
      <>
        <Mark id="a" />
        <Mark id="b" />
        <Mark id="c" />
      </>,
    );
    const hover = (): unknown[] => {
      request.mockReset();
      for (const id of ["a", "b", "c"]) fireEvent.pointerEnter(screen.getByLabelText(id), { pointerType: "mouse" });
      return request.mock.calls.map((c) => c[0]);
    };
    expect(hover()).toEqual(["a", "b", "c"]);
    act(() => publishSplit({ pageId: "a", ids: ["a", "b"], active: "a", shown: ["a", "b"], activate: () => {} }));
    expect(hover()).toEqual(["c"]);
    act(() => publishSplit({ pageId: "a", ids: ["a", "b"], active: "a", shown: ["a"], activate: () => {} }));
    expect(hover()).toEqual(["b", "c"]);
  });
});

it("a sent command gives the keyboard to the active pane's terminal, not to the first one on the page", () => {
  const pane = (id: string, active: boolean): ReactElement => (
    <div data-kb-pane={id} {...(active ? { "data-active": "" } : {})}>
      <div data-testid="kb-terminal">
        <textarea className="xterm-helper-textarea" aria-label={`input ${id}`} />
      </div>
    </div>
  );
  render(
    <>
      {pane("a", false)}
      {pane("b", true)}
    </>,
  );
  focusTerminalPane();
  expect(document.activeElement).toBe(screen.getByLabelText("input b"));
});
