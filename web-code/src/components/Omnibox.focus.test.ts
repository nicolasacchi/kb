// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as React from "react";
import { createRoot, type Root } from "react-dom/client";
import { act } from "react-dom/test-utils";
import { MemoryRouter } from "react-router";

// The same object at every render, as the real hooks give: an effect reads the sections.
const answers = vi.hoisted(() => ({
  search: { sections: [], queryEcho: "", loading: false, error: null, response: null },
  docs: { active: false, loading: false, response: null },
}));
vi.mock("../hooks/useOmniSearch", () => ({ useOmniSearch: () => answers.search }));
vi.mock("../hooks/useKbDocs", () => ({ useKbDocs: () => answers.docs }));
vi.mock("../hooks/useReviews", () => ({ useReviewFiles: () => ({ data: undefined }) }));
vi.mock("../hooks/useValidatedCurrentReview", () => ({
  useValidatedCurrentReview: () => ({ current: null, reviewId: undefined }),
}));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../nav/ramp", () => ({ useRamp: () => () => undefined, rungForMouse: () => "here" }));
vi.mock("../commands/CommandRoot", () => ({
  useCommands: () => ({ scope: "global", ctx: {}, preset: "default", run: () => true }),
}));
vi.mock("./ConfirmProvider", () => ({ useConfirm: () => async () => true }));

import Omnibox from "./Omnibox";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
function render(open: boolean, onClose: () => void) {
  act(() =>
    root.render(React.createElement(MemoryRouter, null, open ? React.createElement(Omnibox, { onClose }) : null)),
  );
}

describe("Omnibox focus", () => {
  let opener: HTMLButtonElement;
  beforeEach(() => {
    opener = document.createElement("button");
    const host = document.createElement("div");
    document.body.append(opener, host);
    root = createRoot(host);
    opener.focus();
  });
  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = "";
  });

  it("Escape gives the focus back to what had it, so its keys work again", () => {
    const close = (): void => render(false, close);
    render(true, close);
    const input = document.querySelector("input")!;
    expect(document.activeElement).toBe(input);
    act(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(document.querySelector("input")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("a box that goes away with a navigation leaves the focus to the new page", () => {
    render(true, () => undefined);
    render(false, () => undefined);
    expect(document.activeElement).not.toBe(opener);
  });
});
