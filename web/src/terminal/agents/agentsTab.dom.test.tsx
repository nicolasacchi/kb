// @vitest-environment jsdom
// AGENTVIEW - the memory of the Agents tab: one place per terminal and session.

import { act, cleanup, render, renderHook, screen } from "@testing-library/react";
import type { ReactElement } from "react";
import { afterEach, expect, it } from "vitest";
import { openInTab, resetAgentsTab, setFold, useAgentsTab } from "./agentsTab";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  cleanup();
  resetAgentsTab();
});

const agent = { key: "k", run: undefined, agent: "a1" };
const placeOf = (sid: string): string | undefined => {
  const h = renderHook(() => useAgentsTab("t1", sid));
  const key = h.result.current.agent?.key;
  h.unmount();
  return key;
};

function Reads({ sid }: { sid: string }): ReactElement {
  return <i data-testid={`reads-${sid}`}>{useAgentsTab("t1", sid).agent?.key ?? "none"}</i>;
}

it("two parts of the page that name different sessions for a moment both draw, and neither takes the place away", () => {
  openInTab("t1", "s1", agent);
  // The large view has no session while the binding is read again; the tab beside it still has the old one.
  render(
    <>
      <Reads sid="s1" />
      <Reads sid="" />
    </>,
  );
  expect(screen.getByTestId("reads-s1").textContent).toBe("k");
  expect(screen.getByTestId("reads-").textContent).toBe("none");
  act(() => setFold("t1", "s1", "x", true));
  expect(screen.getByTestId("reads-s1").textContent).toBe("k");
});

it("another session starts anew, and what was open before it is dropped once it is used; another terminal keeps its own", () => {
  openInTab("t1", "s1", agent);
  openInTab("t10", "s1", agent);
  expect(placeOf("s2")).toBeUndefined();
  setFold("t1", "s2", "x", true);
  expect(placeOf("s1")).toBeUndefined();
  expect(renderHook(() => useAgentsTab("t10", "s1")).result.current.agent?.key).toBe("k");
});
