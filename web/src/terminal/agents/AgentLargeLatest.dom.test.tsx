// @vitest-environment jsdom
// AGENTLARGE - the way back to the newest turn. The list is a stand-in whose at-end signal is driven by hand.

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, forwardRef, useImperativeHandle, type ReactElement } from "react";
import { afterEach, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let reportAtEnd: (atEnd: boolean) => void = () => undefined;
const scrollToEnd = vi.fn();
const focus = vi.fn();
vi.mock("../convview/ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(props: { onAtEnd(a: boolean): void }, ref): ReactElement {
    reportAtEnd = props.onAtEnd;
    useImperativeHandle(ref, () => ({ scrollToEnd, focus }));
    return <div data-testid="list" />;
  }),
}));

import { WIDTH_KEY, resetPrefsSnapshotForTests } from "../convview/convViewPrefs";
import AgentTurns from "./AgentTurns";
import { FIXTURE_SID as SID, stubAgents } from "./agentsFixture.testutil";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const mount = (large: boolean) =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AgentTurns termId="t1" sid={SID} run={undefined} agent="a1" name="one" state="finished" phone={false} skin large={large} />
    </QueryClientProvider>,
  );

it("shows while the reader is not at the end, and leaves the keyboard on the list", async () => {
  stubAgents();
  mount(true);
  await screen.findByTestId("list");
  expect(screen.queryByTestId("agent-latest")).toBeNull();
  act(() => reportAtEnd(false));
  fireEvent.click(screen.getByTestId("agent-latest"));
  expect(scrollToEnd).toHaveBeenCalledTimes(1);
  expect(focus).toHaveBeenCalledTimes(1);
  act(() => reportAtEnd(true));
  expect(screen.queryByTestId("agent-latest")).toBeNull();
});

it("the large view has the width chosen for the conversation, the small one its own", async () => {
  localStorage.setItem(WIDTH_KEY, JSON.stringify({ ch: 130, full: false }));
  resetPrefsSnapshotForTests();
  stubAgents();
  const col = (c: HTMLElement): string | undefined => c.querySelector<HTMLElement>(".kb-agents__turns")?.style.getPropertyValue("--kbcv-col");
  const large = mount(true);
  await screen.findByTestId("list");
  expect(col(large.container)).toBe("130ch");
  cleanup();
  const small = mount(false);
  await screen.findByTestId("list");
  expect(col(small.container)).toBe("");
  localStorage.clear();
  resetPrefsSnapshotForTests();
});

it("the small view under a row has none", async () => {
  stubAgents();
  mount(false);
  await screen.findByTestId("list");
  act(() => reportAtEnd(false));
  expect(screen.queryByTestId("agent-latest")).toBeNull();
});
