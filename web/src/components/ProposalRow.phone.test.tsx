// @vitest-environment jsdom
//
// PH2-TRIAGE-B — Approve/Reject carry a Check and an X on a phone (the CSS
// makes them 44 px); the desktop markup is the plain word.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ProposalItem } from "../api/client";

const m = vi.hoisted(() => ({ mobile: true }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => m.mobile }));

import ProposalRow from "./ProposalRow";
import ConfirmProvider from "./ConfirmProvider";

const item: ProposalItem = {
  kb: "mem",
  id: "p_abc123def456",
  schema: "kb-proposal/1",
  created_at: 1_700_000_000,
  title: "A candidate",
  body: "body",
  category: "memory-user",
  tags: [],
  global: true,
  linked_kbs: [],
  source: "agent",
};

const mount = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <ConfirmProvider>
          <ProposalRow item={item} onApprove={vi.fn()} onReject={vi.fn()} />
        </ConfirmProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );

afterEach(() => {
  cleanup();
  m.mobile = true;
});

describe("ProposalRow phone", () => {
  it("renders an icon plus the word on each action, names and data-kb-act kept", () => {
    const { container } = mount();
    const ok = container.querySelector<HTMLElement>('[data-kb-act="proposal-approve"]')!;
    const no = container.querySelector<HTMLElement>('[data-kb-act="proposal-reject"]')!;
    expect(ok.querySelector("svg")).not.toBeNull();
    expect(no.querySelector("svg")).not.toBeNull();
    expect(ok.textContent).toBe("Approve");
    expect(no.textContent).toBe("Reject");
  });
  it("desktop is the bare word with no icon", () => {
    m.mobile = false;
    const { container } = mount();
    const ok = container.querySelector<HTMLElement>('[data-kb-act="proposal-approve"]')!;
    expect(ok.querySelector("svg")).toBeNull();
    expect(ok.innerHTML).toBe("Approve");
  });
});
