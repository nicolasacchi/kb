// @vitest-environment jsdom
//
// "Change model" against a stand-in for the terminal routes: what one press sends, and what is said when it does not go.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { __resetToasts, peekToasts } from "../../lib/toast";
import { StatusChips } from "../StatusChips";
import { ModelSwitchContext } from "./context";
import { ModelDialog } from "./ModelDialog";

let blocked: boolean;
let paste: { status: number; body: unknown };
let sent: { url: string; body: Record<string, unknown> }[];

beforeEach(() => {
  blocked = false;
  paste = { status: 200, body: { entered: true } };
  sent = [];
  localStorage.clear();
  __resetToasts();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      if (init?.method === "POST") {
        sent.push({ url, body: JSON.parse(String(init.body)) as Record<string, unknown> });
        return Response.json(paste.body, { status: paste.status });
      }
      if (url.includes("live")) {
        const status = { model: "claude-opus-5-6", provider: "anthropic" };
        return Response.json({ sessions: [{ session_id: "s-1", harness: "omp", term: "t1", state: "working", since_unix: 1, blocked, status }] });
      }
      return Response.json({ sessions: [{ session_id: "s-2", harness: "omp", model: "gpt-6-luna" }] });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(harness: string, showTerminal?: () => void) {
  const onClose = vi.fn();
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <ModelDialog termId="t1" harness={harness} onClose={onClose} showTerminal={showTerminal} />
    </QueryClientProvider>,
  );
  return onClose;
}

describe("Change model", () => {
  it("sends omp its own command with Enter, and closes", async () => {
    const onClose = mount("omp");
    fireEvent.click(await screen.findByTestId("model-choice-gpt-6-luna"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(sent).toEqual([{ url: "/api/terms/t1/paste", body: { text: "/switch gpt-6-luna", enter: true } }]);
  });

  it("marks the model it runs on now", async () => {
    mount("omp");
    await screen.findByText("Now: anthropic/claude-opus-5-6");
    const marked = Array.from(document.querySelectorAll('[aria-current="true"]')).map((e) => e.textContent);
    expect(marked).toEqual(["anthropic/claude-opus-5-6"]);
  });

  it("says that Claude may ask, with the way to the terminal when that is not on show", async () => {
    const show = vi.fn();
    mount("claude", show);
    fireEvent.click(screen.getByTestId("model-choice-sonnet"));
    await waitFor(() => expect(peekToasts()).toHaveLength(1));
    expect(sent[0].body).toEqual({ text: "/model sonnet", enter: true });
    expect(peekToasts()[0].msg).toContain("may ask in the terminal");
    peekToasts()[0].action?.onClick();
    expect(show).toHaveBeenCalled();
  });

  it("offers a name that was typed once again the next time", async () => {
    mount("omp");
    fireEvent.change(screen.getByTestId("model-other"), { target: { value: " x-ai/grok-6 " } });
    fireEvent.click(screen.getByTestId("model-other-send"));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0].body.text).toBe("/switch x-ai/grok-6");
    cleanup();
    mount("omp");
    expect(screen.getByTestId("model-choice-x-ai/grok-6")).toBeTruthy();
  });

  it("stays open and says so when the Enter did not go", async () => {
    paste.body = { entered: false, enter_error: { status: 409, detail: "The pane is busy" } };
    const onClose = mount("omp");
    fireEvent.click(screen.getByTestId("model-choice-haiku"));
    expect((await screen.findByTestId("model-error")).textContent).toContain("The pane is busy");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("sends nothing while the agent waits for an answer", async () => {
    blocked = true;
    mount("omp");
    await screen.findByText("The agent waits for your answer first.");
    expect((screen.getByTestId("model-choice-opus") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("the model in the title bar", () => {
  const chips = [{ id: "model" as const, label: "opus", title: "Model" }];
  it("is a button where the pane can change it, and plain text where not", () => {
    const open = vi.fn();
    render(
      <ModelSwitchContext.Provider value={open}>
        <StatusChips chips={chips} />
      </ModelSwitchContext.Provider>,
    );
    fireEvent.click(screen.getByTestId("kb-term-model"));
    expect(open).toHaveBeenCalled();
    cleanup();
    render(<StatusChips chips={chips} />);
    expect(screen.queryByTestId("kb-term-model")).toBeNull();
    expect(screen.getByTestId("kb-term-status-chips").textContent).toBe("opus, Model");
  });
});
