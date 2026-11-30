// @vitest-environment jsdom
// PHONEMIN follow-up (REVFIX2): the Knowledge tab's "Paste reference" tells the shell (`onPasted`)
// on a SUCCESSFUL paste only, so the phone sheet collapses; a decline, a refusal and an
// unavailable confirm host never do.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactElement } from "react";

const h = vi.hoisted(() => ({ sendText: vi.fn(), toastErr: vi.fn(), toastOk: vi.fn(), toastInfo: vi.fn(), confirmHost: true }));
vi.mock("../../../lib/toast", () => ({ toast: { err: h.toastErr, ok: h.toastOk, info: h.toastInfo } }));
vi.mock("../../../components/ConfirmProvider", () => ({
  useConfirmOptional: () => (h.confirmHost ? vi.fn(async () => true) : null),
}));
vi.mock("../../phone/driveApi", async (orig) => {
  const real = await orig<typeof import("../../phone/driveApi")>();
  return { ...real, sendText: h.sendText };
});

import { DriveError } from "../../phone/driveApi";
import { TermRailContext } from "../context";
import { MemoryRow } from "./MemoryRow";

const row = { kb: "mem", id: "m1", title: "a memory", source_relative: "m/m1.html" };

function withPasted(onPasted: (() => void) | undefined): ReactElement {
  return (
    <TermRailContext.Provider value={{ termId: "t1", harness: "omp", ...(onPasted ? { onPasted } : {}) }}>
      <ul>
        <MemoryRow row={row} />
      </ul>
    </TermRailContext.Provider>
  );
}

beforeEach(() => {
  h.confirmHost = true;
  h.sendText.mockResolvedValue({ kind: "sent" });
});
afterEach(() => {
  cleanup();
  for (const m of [h.sendText, h.toastErr, h.toastOk, h.toastInfo]) m.mockReset();
});

describe("MemoryRow Paste reference calls onPasted", () => {
  it("once after a successful paste", async () => {
    const onPasted = vi.fn();
    render(withPasted(onPasted));
    fireEvent.click(screen.getByTestId("kn-paste"));
    await waitFor(() => expect(onPasted).toHaveBeenCalledTimes(1));
    expect(h.toastOk).toHaveBeenCalledWith("Pasted without Enter");
  });

  it("works without a provider callback (desktop)", async () => {
    render(withPasted(undefined));
    fireEvent.click(screen.getByTestId("kn-paste"));
    await waitFor(() => expect(h.toastOk).toHaveBeenCalled());
  });

  it("never when the guard declines", async () => {
    h.sendText.mockResolvedValue({ kind: "declined" });
    const onPasted = vi.fn();
    render(withPasted(onPasted));
    fireEvent.click(screen.getByTestId("kn-paste"));
    await waitFor(() => expect(h.sendText).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByTestId("kn-paste").hasAttribute("disabled")).toBe(false));
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("never when the confirm host is unavailable", async () => {
    h.confirmHost = false;
    h.sendText.mockResolvedValue({ kind: "declined" });
    const onPasted = vi.fn();
    render(withPasted(onPasted));
    fireEvent.click(screen.getByTestId("kn-paste"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalled());
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("never when the paste is refused", async () => {
    h.sendText.mockRejectedValue(new DriveError(409, null, "pane busy"));
    const onPasted = vi.fn();
    render(withPasted(onPasted));
    fireEvent.click(screen.getByTestId("kn-paste"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("pane busy"));
    expect(onPasted).not.toHaveBeenCalled();
  });
});
