// @vitest-environment jsdom
//
// Terminals is the first door: until `/api/identity` has answered, the menu is drawn as it was the last time, so the
// other doors do not move under the finger.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
import { useNavState } from "./useNavState";

const h = vi.hoisted(() => ({ identity: null as null | { terminal_admitted: boolean } }));
vi.mock("./useArtifactHost", () => ({ useIdentity: () => h.identity }));

afterEach(() => {
  cleanup();
  localStorage.clear();
  h.identity = null;
});

describe("the Terminals door before the identity has answered", () => {
  it("is not there in a browser that never had it", () => {
    expect(renderHook(() => useNavState()).result.current.terminalAdmitted).toBe(false);
  });

  it("is there when it was the last time, and leaves when the answer says no", () => {
    h.identity = { terminal_admitted: true };
    renderHook(() => useNavState()).unmount();
    h.identity = null;
    const hook = renderHook(() => useNavState());
    expect(hook.result.current.terminalAdmitted).toBe(true);
    h.identity = { terminal_admitted: false };
    hook.rerender();
    expect(hook.result.current.terminalAdmitted).toBe(false);
    hook.unmount();
    h.identity = null;
    expect(renderHook(() => useNavState()).result.current.terminalAdmitted).toBe(false);
  });
});
