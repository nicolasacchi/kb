// @vitest-environment jsdom
//
// KEEPPLANS: the list of documents a session left in its folder, and its
// button: when it is there, what it asks, and what the row says after.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { LeftItem } from "../../api/generated/LeftItem";
import type { SessionCard } from "../../api/sessions";
import { SESSION_CARD_KEY } from "../../hooks/useSessionCard";
import { compactDate } from "../../lib/time";
import { LeftInFolder } from "./LeftInFolder";

const who = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => who.identity,
}));

const SID = "sess-1";
const AT = 1_700_000_000;
const caller = (admitted: boolean, files: unknown = { kb: "files", federated: false }) => ({
  terminal_admitted: admitted,
  terminal: { enabled: admitted, files, exec: false },
});
const plan: LeftItem = { path: "docs/plan.md", at: AT };

let asked: { url: string; init: RequestInit }[] = [];
function door(status: number, body: unknown) {
  asked = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown, init: RequestInit) => {
      asked.push({ url: String(url), init });
      return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
    }),
  );
}

/** The list as the page draws it: from the card in the cache. */
function FromCard() {
  const { data } = useQuery<SessionCard>({
    queryKey: SESSION_CARD_KEY(SID),
    queryFn: () => Promise.reject(new Error("not read here")),
    staleTime: Infinity,
  });
  return <LeftInFolder sid={SID} items={data?.files.left ?? []} total={data?.files.left_total ?? 0} />;
}

function mount(left: LeftItem[], total = left.length) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(SESSION_CARD_KEY(SID), { files: { left, left_total: total } } as unknown as SessionCard);
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <FromCard />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

beforeEach(() => {
  who.identity = caller(true);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("LeftInFolder", () => {
  it("draws nothing for a session that left nothing", () => {
    expect(mount([]).container.textContent).toBe("");
  });

  it("shows three and folds the others behind their number", () => {
    mount(
      ["a.md", "b.md", "c.md", "d.md", "e.md"].map((path) => ({ path })),
      24,
    );
    const fold = document.querySelector("details")!;
    expect(fold.open).toBe(false);
    expect(fold.querySelector("summary")!.textContent).toBe("2 more");
    const outside = screen.getAllByTestId("session-left-row").filter((r) => !fold.contains(r));
    expect(outside.map((r) => r.querySelector("code")!.textContent)).toEqual(["a.md", "b.md", "c.md"]);
    expect(fold.textContent).toContain("showing 5 of 24");
  });

  it("has no button without the terminal tier, and says nothing about it", () => {
    who.identity = caller(false);
    mount([plan]);
    expect(screen.getByText("docs/plan.md")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getByTestId("session-left").textContent).not.toContain("no place");
  });

  it("says so, without a button, when kb has no place for files", () => {
    who.identity = caller(true, null);
    mount([plan]);
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getByTestId("session-left").textContent).toContain("kb has no place for files yet");
  });

  it("keeps a file on a press only, then links to the copy with its date", async () => {
    door(200, { kb: "files", source_relative: "kept/sess-1/plan-ab12.md", at: AT + 86_400 });
    mount([plan]);
    expect(asked).toHaveLength(0);
    press("Keep in kb: docs/plan.md");
    const link = await screen.findByRole("link", { name: "Kept in kb" });
    expect(link.getAttribute("href")).toBe("/a/files/kept/sess-1/plan-ab12.md");
    expect(screen.getByTestId("session-left-row").textContent).toContain(
      `Kept in kb, ${compactDate(AT + 86_400)}. The file in the folder may have changed since.`,
    );
    expect(screen.getByRole("button", { name: "Keep again: docs/plan.md" })).toBeTruthy();
    expect(asked).toHaveLength(1);
    expect(asked[0]!.url).toBe("/api/terms/files/keep");
    expect(asked[0]!.init.method).toBe("POST");
    expect((asked[0]!.init.headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
    expect(JSON.parse(String(asked[0]!.init.body))).toEqual({ session_id: SID, path: "docs/plan.md" });
  });

  it.each([
    [422, "terminal-keep-secret", "Not kept: there seems to be a password or a key in it."],
    [404, "terminal-not-found", "This file is no longer in the folder."],
    [413, "payload-too-large", "Not kept: the file is larger than 8 MB."],
    [501, "terminal-runner-too-old", "The terminal service on this computer is too old for this. Update it first."],
    [403, "something-new", "Not kept: kb may not read this file."],
  ])("says why after a %i %s, and can be asked again", async (status, urn, words) => {
    door(status, { type: `urn:kb:errors:${urn}`, title: "No", detail: "x" });
    mount([plan]);
    press("Keep in kb: docs/plan.md");
    expect((await screen.findByRole("alert")).textContent).toBe(words);
    const again = screen.getByRole("button", { name: "Keep in kb: docs/plan.md" }) as HTMLButtonElement;
    await waitFor(() => expect(again.disabled).toBe(false));
    expect(screen.queryByText("Kept in kb")).toBeNull();
  });
});
