// @vitest-environment jsdom
// The /slates list: no topic chips, quiet projects behind one button, and the
// newest five when all are quiet.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import SlatesRoute from "./slates";
import { useSlates } from "../hooks/useSlates";
import type { SlateSummary } from "../api/slateTypes";

vi.mock("../hooks/useSlates", async (o) => ({
  ...(await o<typeof import("../hooks/useSlates")>()),
  useSlates: vi.fn(),
}));
const who = vi.hoisted(() => ({ identity: null as { terminal_admitted: boolean } | null }));
vi.mock("../hooks/useArtifactHost", async (o) => ({
  ...(await o<typeof import("../hooks/useArtifactHost")>()),
  useIdentity: () => who.identity,
}));

const DAY = 86_400;

function row(slug: string, ageDays: number, over: Partial<SlateSummary> = {}): SlateSummary {
  return {
    slug,
    head_seq: 3,
    generation: 1,
    updated_unix: Math.floor(Date.now() / 1000) - ageDays * DAY,
    closed: false,
    topics: ["alpha-topic"],
    counts: {
      now: 1, warn: 0, hand_unack: 0, ask_open: 0, take_live: 0, take_stale: 0,
      take_contested: 0, found: 0, idea: 0, tried: 0,
    },
    ...over,
  };
}

function mount(slates: SlateSummary[]) {
  vi.mocked(useSlates).mockReturnValue({
    slates,
    attention: 0,
    loading: false,
    error: null,
  } as never);
  return render(
    <MemoryRouter>
      <SlatesRoute />
    </MemoryRouter>,
  );
}

const slugs = () =>
  Array.from(document.querySelectorAll(".slates-row__slug")).map((e) => e.textContent);

afterEach(cleanup);

describe("/slates list", () => {
  it("is called Boards, in its heading, in the title of the tab and when there is none yet", () => {
    mount([]);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Boards");
    expect(document.title).toMatch(/^Boards\b/);
    expect(screen.getByText("No boards yet")).toBeTruthy();
    // The command keeps its name.
    expect(document.body.textContent).toContain('kb slate post found "…"');
    expect(document.body.textContent!.replace(/kb slate/g, "")).not.toMatch(/slate/i);
  });

  it("a failed read says boards, without the name of the program's error", () => {
    vi.mocked(useSlates).mockReturnValue({
      slates: [],
      attention: 0,
      loading: false,
      error: "SlateApiError: 502 Bad Gateway",
    } as never);
    render(
      <MemoryRouter>
        <SlatesRoute />
      </MemoryRouter>,
    );
    expect(screen.getByRole("alert").textContent).toContain("Couldn’t load the boards: 502 Bad Gateway");
  });

  it("draws no topic chips", () => {
    mount([row("active", 1)]);
    expect(screen.queryByText("alpha-topic")).toBeNull();
    expect(document.querySelector(".slate-topic")).toBeNull();
  });

  it("keeps quiet projects behind one button that says how many", () => {
    mount([
      row("old-b", 40),
      row("active", 1),
      row("old-a", 30),
      row("asks", 60, { ask_for_you: 1 }),
      row("old-c", 50),
    ]);
    expect(slugs()).toEqual(["asks", "active"]);
    const button = screen.getByRole("button", { name: "Show 3 quiet projects" });
    expect(button.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(button);
    expect(slugs()).toEqual(["asks", "active", "old-a", "old-b", "old-c"]);
    fireEvent.click(screen.getByRole("button", { name: "Hide 3 quiet projects" }));
    expect(slugs()).toEqual(["asks", "active"]);
  });

  it("shows the newest 5 when every project is quiet", () => {
    mount([1, 2, 3, 4, 5, 6].map((n) => row(`q${n}`, 20 + n)));
    expect(slugs()).toEqual(["q1", "q2", "q3", "q4", "q5"]);
    expect(screen.getByRole("button", { name: "Show 1 quiet project" })).toBeTruthy();
  });

  it("has no button when nothing is quiet", () => {
    mount([row("active", 1)]);
    expect(screen.queryByRole("button", { name: /quiet/ })).toBeNull();
  });

  it.each([
    [true, "Terminals", "/terminals"],
    [false, "Worklog", "/sessions"],
  ])("leads back to the page it is reached from (terminals: %s)", (terminals, name, href) => {
    who.identity = null;
    mount([row("active", 1)]);
    expect(screen.queryByTestId("slates-back")).toBeNull();
    cleanup();
    who.identity = { terminal_admitted: terminals };
    mount([row("active", 1)]);
    expect(screen.getByRole("link", { name }).getAttribute("href")).toBe(href);
    // It is no longer a tab of the Worklog.
    expect(screen.queryByRole("navigation", { name: "Worklog" })).toBeNull();
  });
});
