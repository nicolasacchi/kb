// @vitest-environment jsdom
// BINDFIX — the shell hands the rail the presumed flag and the terminal's own cwd
// (the project source when nothing is verified). A separate file: the shell's own
// dom test is owned by another unit.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { TermShell } from "./TermShell";
const closeReq = vi.hoisted(() => vi.fn());
vi.mock("@kb/ui/useCloseRequest", () => ({ useCloseRequest: closeReq }));
vi.mock("./rail/registerTabs", () => ({}));
// DISP24: the control banner (a query consumer) has its own tests; here the shell is pinned without a client.
vi.mock("../components/dispatch/ControlBanner", () => ({ ControlBanner: () => null }));
vi.mock("./needs/NeedsYouBanner", () => ({ NeedsYouBanner: () => null }));
import { registerRailTab, resetRailTabs } from "./rail/registry";
import { useTermRail } from "./rail/context";

beforeEach(() => {
  window.localStorage.clear();
  // Wide enough that the rail is shown open.
  vi.stubGlobal("innerWidth", 1920);
  vi.stubGlobal(
    "matchMedia",
    (q: string) =>
      ({ matches: false, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
});
afterEach(() => {
  cleanup();
  resetRailTabs();
  vi.unstubAllGlobals();
});

function Probe() {
  const c = useTermRail();
  return <div data-testid="ctx">{`${c.sid ?? "-"}|${c.presumed === true ? "presumed" : "verified"}|${c.cwd ?? "-"}`}</div>;
}

describe("TermShell binding context", () => {
  it("carries presumed and cwd to the rail", () => {
    registerRailTab({ id: "conversation", label: "Conversation", node: <Probe /> });
    render(
      <TermShell termId="t1" harness="claude" sid="guess" presumed cwd="/w/demo">
        <div />
      </TermShell>,
    );
    expect(screen.getByTestId("ctx").textContent).toBe("guess|presumed|/w/demo");
    cleanup();
    render(
      <TermShell termId="t1" harness="claude" sid="s-1" cwd="/w/demo">
        <div />
      </TermShell>,
    );
    expect(screen.getByTestId("ctx").textContent).toBe("s-1|verified|/w/demo");
  });
});
