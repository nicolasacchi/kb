// @vitest-environment jsdom
// Which project a page is of, what the corpus menu gets for it, and that the last one stays on the way out.
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useNavigate } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const m = vi.hoisted(() => ({
  asked: [] as string[],
  fail: false,
  slug: "garden" as string | undefined,
  terms: [] as { id: string; project?: string; cwd: string }[],
}));
vi.mock("../../hooks/useKbs", () => ({
  useKbs: () => ({
    data: [
      { name: "plans", kind: "documents" },
      { name: "research", kind: "documents" },
      { name: "memory-garden", kind: "memory" },
    ],
  }),
}));
vi.mock("../../hooks/useSessionCard", () => ({ useSessionCard: () => ({ card: { summary: { project_slug: m.slug } } }) }));
vi.mock("../../terminal/useTerms", () => ({ useTerms: () => ({ terms: m.terms }) }));
vi.mock("../../api/projectCorpora", () => ({
  fetchProjectCorpora: async (project: string) => {
    m.asked.push(project);
    if (m.fail) throw new Error("404");
    const known = project === "garden";
    return {
      ...(known ? { label: "The garden" } : {}),
      corpora: known ? ["memory-garden", "plans", "research"].map((kb) => ({ kb, why: "folder" })) : [],
      outside: [{ kb: "plans", readers: true, guests: false, public_repo: false }],
    };
  },
}));

import { forgetProjectHere, getProjectHere } from "../../lib/projectHere";
import ProjectHereKeeper from "./ProjectHereKeeper";

let go: (to: string) => void = () => {};
function Go() {
  go = useNavigate();
  return <output data-testid="page" />;
}
function mount(at: string) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[at]}>
        <ProjectHereKeeper />
        <Go />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  expect(screen.getByTestId("page")).toBeTruthy();
}
const corpora = () => getProjectHere().corpora;

beforeEach(() => {
  forgetProjectHere();
  m.asked = [];
  m.fail = false;
  m.slug = "garden";
  m.terms = [
    { id: "t1", project: "garden", cwd: "/copies/fix" },
    { id: "t2", cwd: "/w/garden/" },
  ];
});
afterEach(cleanup);

describe("ProjectHereKeeper", () => {
  for (const at of ["/terminals/t1", "/terminals/t2", "/sessions/s-1", "/slates/garden"]) {
    it(`${at} is of the project, with its corpora of documents only`, async () => {
      mount(at);
      await waitFor(() => expect(corpora()).toEqual(["plans", "research"]));
      expect(m.asked).toEqual(["garden"]);
      expect(getProjectHere()).toMatchObject({ onPage: true, label: "The garden" });
    });
  }

  it("the way to the Library keeps the project, and another one replaces it at once", async () => {
    mount("/terminals/t1");
    await waitFor(() => expect(corpora()).toHaveLength(2));
    act(() => go("/?kb=plans"));
    expect(getProjectHere()).toMatchObject({ place: "terminal:t1", onPage: false, corpora: ["plans", "research"] });
    act(() => go("/slates/kitchen"));
    expect(getProjectHere()).toMatchObject({ place: "board:kitchen", label: "", corpora: [] });
    // Who sees what is the same for every project: it is not lost meanwhile.
    expect(getProjectHere().outside.map((o) => o.kb)).toEqual(["plans"]);
  });

  it("a conversation of no known project offers nothing of the one before", async () => {
    mount("/terminals/t1");
    await waitFor(() => expect(corpora()).toHaveLength(2));
    m.slug = undefined;
    act(() => go("/sessions/s-2"));
    await waitFor(() => expect(getProjectHere().place).toBe("session:s-2"));
    expect(corpora()).toEqual([]);
  });

  it("a daemon that does not know the question leaves everything as it was", async () => {
    m.fail = true;
    mount("/slates/garden");
    await waitFor(() => expect(m.asked).toEqual(["garden"]));
    expect(getProjectHere()).toMatchObject({ label: "", corpora: [], outside: [] });
  });
});
