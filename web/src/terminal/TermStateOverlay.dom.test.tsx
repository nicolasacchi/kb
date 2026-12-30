// @vitest-environment jsdom
//
// The signed-out card: its two buttons do different things.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TermStateOverlay } from "./TermStateOverlay";

afterEach(cleanup);

describe("TermStateOverlay signed out", () => {
  it("Reload loads the page again, Reconnect tries the stream again", () => {
    const onReload = vi.fn();
    const onReconnect = vi.fn();
    render(
      <TermStateOverlay
        phase="expired"
        caption="signed out, reload"
        exitCode={null}
        blockedReason={null}
        firstConnect={false}
        onReconnect={onReconnect}
        onReload={onReload}
        compact
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect([onReload.mock.calls.length, onReconnect.mock.calls.length]).toEqual([1, 0]);
    fireEvent.click(screen.getByRole("button", { name: "Reconnect" }));
    expect([onReload.mock.calls.length, onReconnect.mock.calls.length]).toEqual([1, 1]);
  });
});
