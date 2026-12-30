// @vitest-environment jsdom
// PHONEMIN: a SUCCESSFUL paste from inside a rail tab tells the shell (`onPasted`), once; a decline,
// a refusal, an empty line and a failed read never do. Two sites: the Conversation resend and the
// Files path paste.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactElement } from "react";

const h = vi.hoisted(() => ({
  sendText: vi.fn(),
  pastePath: vi.fn(),
  toastErr: vi.fn(),
  toastOk: vi.fn(),
  toastInfo: vi.fn(),
}));
vi.mock("../../../lib/toast", () => ({ toast: { err: h.toastErr, ok: h.toastOk, info: h.toastInfo } }));
vi.mock("../../../components/ConfirmProvider", () => ({ useConfirmOptional: () => vi.fn(async () => true) }));
vi.mock("../../../hooks/useIsMobile", () => ({ usePhonePanel: () => true }));
vi.mock("../../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [{ session_id: "sid-1", blocked: false }], loading: false }) }));
vi.mock("../../useTerms", () => ({ useTerms: () => ({ terms: [{ id: "t1", pane_dead: false }], isLoading: false, isError: false }) }));
vi.mock("../../commands/palette/CommandList", () => ({ refocusTermInput: vi.fn() }));
vi.mock("../../commands/palette/sendEntry", () => ({ focusTerminalPane: vi.fn() }));
vi.mock("../../prompts/usePrompts", () => ({ usePromptActions: () => ({ add: vi.fn() }) }));
vi.mock("../../phone/driveApi", async (orig) => {
  const real = await orig<typeof import("../../phone/driveApi")>();
  return { ...real, sendText: h.sendText };
});
vi.mock("../../files/filesApi", async (orig) => {
  const real = await orig<typeof import("../../files/filesApi")>();
  return { ...real, pastePath: h.pastePath };
});

import type { ConvRow } from "../../../api/generated/ConvRow";
import { answered } from "../../attach/attach.testkit";
import { DriveError } from "../../phone/driveApi";
import { LIVE_SESSIONS_KEY } from "../../../lib/liveSessionsKey";
import { PasteButton } from "../../files/railShared";
import { TermRailContext } from "../context";
import { ResendActions } from "./ResendActions";
import { useResend } from "./useResend";

const row: ConvRow = {
  n: 3, id: "t-cccccccccccc", ts: null, prompt: "short prompt", answer: "an answer",
  asks: [], commits: [], files_touched: 0, errors: 0, subagents: { n: 0, errors: 0 },
};

function Resend(): ReactElement {
  const resend = useResend({ termId: "t1", harness: "omp", sid: "sid-1", projectSlug: "demo" });
  return <ResendActions row={row} resend={resend} />;
}

function withPasted(ui: ReactElement, onPasted: (() => void) | undefined): ReactElement {
  return <TermRailContext.Provider value={{ termId: "t1", harness: "omp", sid: "sid-1", ...(onPasted ? { onPasted } : {}) }}>{ui}</TermRailContext.Provider>;
}

beforeEach(() => {
  h.sendText.mockResolvedValue({ kind: "sent" });
  h.pastePath.mockResolvedValue(undefined);
  vi.stubGlobal("fetch", vi.fn(async () => ({ ok: false, status: 500, json: async () => ({}) })));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  for (const m of [h.sendText, h.pastePath, h.toastErr, h.toastOk, h.toastInfo]) m.mockReset();
});

describe("Conversation resend calls onPasted", () => {
  it("once after a successful excerpt paste", async () => {
    const onPasted = vi.fn();
    render(withPasted(<Resend />, onPasted));
    // PHUICONV: Paste excerpt sits behind More on the phone panel.
    fireEvent.click(screen.getByTestId("conv-more"));
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onPasted).toHaveBeenCalledTimes(1));
  });

  it("never when the guard declines", async () => {
    h.sendText.mockResolvedValue({ kind: "declined" });
    const onPasted = vi.fn();
    render(withPasted(<Resend />, onPasted));
    // PHUICONV: Paste excerpt sits behind More on the phone panel.
    fireEvent.click(screen.getByTestId("conv-more"));
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.sendText).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByTestId("conv-paste-prompt").hasAttribute("disabled")).toBe(false));
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("never when the paste is refused", async () => {
    h.sendText.mockRejectedValue(new DriveError(409, null, "pane busy"));
    const onPasted = vi.fn();
    render(withPasted(<Resend />, onPasted));
    // PHUICONV: Paste excerpt sits behind More on the phone panel.
    fireEvent.click(screen.getByTestId("conv-more"));
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("pane busy"));
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("never for an empty line (nothing to paste)", async () => {
    const onPasted = vi.fn();
    const empty: ConvRow = { ...row, answer: "   " };
    function EmptyResend(): ReactElement {
      const resend = useResend({ termId: "t1", harness: "omp", sid: "sid-1", projectSlug: "demo" });
      return <ResendActions row={empty} resend={resend} />;
    }
    render(withPasted(<EmptyResend />, onPasted));
    // PHUICONV: Paste excerpt sits behind More on the phone panel.
    fireEvent.click(screen.getByTestId("conv-more"));
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.toastInfo).toHaveBeenCalledWith("Nothing to send"));
    expect(h.sendText).not.toHaveBeenCalled();
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("never when the full-prompt read fails", async () => {
    const onPasted = vi.fn();
    render(withPasted(<Resend />, onPasted));
    fireEvent.click(screen.getByTestId("conv-paste-prompt"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalled());
    expect(h.sendText).not.toHaveBeenCalled();
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("works without a callback (desktop context)", async () => {
    render(withPasted(<Resend />, undefined));
    // PHUICONV: Paste excerpt sits behind More on the phone panel.
    fireEvent.click(screen.getByTestId("conv-more"));
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
    expect(h.toastErr).not.toHaveBeenCalled();
  });
});

describe("Files PasteButton calls onPasted", () => {
  it("once after the path pasted", async () => {
    const onPasted = vi.fn();
    render(withPasted(<PasteButton termId="t1" text="/work/out.txt" />, onPasted));
    fireEvent.click(screen.getByText("Put on the prompt"));
    await waitFor(() => expect(onPasted).toHaveBeenCalledTimes(1));
    expect(h.pastePath).toHaveBeenCalledWith("t1", "/work/out.txt");
  });

  it("an uploaded file is written in the agent's form, and then the shell hears of it", async () => {
    const onPasted = vi.fn();
    render(withPasted(<PasteButton termId="t1" text="/up/n.txt" answer={answered("n.txt")} />, onPasted));
    fireEvent.click(screen.getByText("Put on the prompt"));
    await waitFor(() => expect(onPasted).toHaveBeenCalledTimes(1));
    expect(h.pastePath).not.toHaveBeenCalled();
    expect(h.sendText.mock.calls[0].slice(1)).toEqual(["@/up/n.txt ", { enter: false, toPrompt: true }]);
    expect(h.toastOk).toHaveBeenCalledWith("n.txt is on the prompt. Type your message, then send.");
  });

  it("an uploaded file that could not be written leaves the sheet open", async () => {
    h.sendText.mockRejectedValue(new DriveError(409, null, "session is waiting"));
    const onPasted = vi.fn();
    render(withPasted(<PasteButton termId="t1" text="/up/n.txt" answer={answered("n.txt")} />, onPasted));
    fireEvent.click(screen.getByText("Put on the prompt"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith(expect.stringMatching(/session is waiting/), expect.objectContaining({ label: "Try again" })));
    expect(onPasted).not.toHaveBeenCalled();
  });

  it.each(["claude", "omp"])("an uploaded file is not written into a question of %s, and the sheet stays", async (harness) => {
    const qc = new QueryClient();
    qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "sid-1", term: "t1", blocked: true }]);
    const onPasted = vi.fn();
    render(
      <QueryClientProvider client={qc}>
        <TermRailContext.Provider value={{ termId: "t1", harness, sid: "sid-1", onPasted }}>
          <PasteButton termId="t1" text="/up/n.txt" answer={answered("n.txt")} />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByText("Put on the prompt"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("Uploaded. The agent waits for your answer.", expect.objectContaining({ label: "Try again" })));
    expect(h.sendText).not.toHaveBeenCalled();
    expect(onPasted).not.toHaveBeenCalled();
  });

  it("never when the server refuses the paste", async () => {
    h.pastePath.mockRejectedValue(new DriveError(409, null, "session is waiting"));
    const onPasted = vi.fn();
    render(withPasted(<PasteButton termId="t1" text="/work/out.txt" />, onPasted));
    fireEvent.click(screen.getByText("Put on the prompt"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("session is waiting"));
    expect(onPasted).not.toHaveBeenCalled();
  });
});
