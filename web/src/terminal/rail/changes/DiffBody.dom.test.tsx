// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

import { DiffBody } from "./DiffBody";
import { parseFileDiff } from "./diffApi";

let answer: { status: number; body: unknown } = { status: 200, body: {} };
const res = (status: number, body: unknown) => ({
  ok: status < 400,
  status,
  statusText: "",
  headers: { get: () => "application/json" },
  json: async () => body,
});

function mount(termId = "t1") {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => res(answer.status, answer.body)),
  );
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <DiffBody termId={termId} path="src/a.ts" id="d1" />
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const state = (s: string, extra: Record<string, unknown> = {}) => ({ state: s, bytes: 0, truncated: false, ...extra });

describe("DiffBody states", () => {
  it("shows loading first", () => {
    answer = { status: 200, body: state("clean") };
    mount();
    expect(screen.getByText("Loading diff")).toBeTruthy();
    expect(screen.getByTestId("changes-diff").getAttribute("data-state")).toBe("loading");
  });

  const CASES: [string, Record<string, unknown>, string][] = [
    ["clean", {}, "No changes"],
    ["untracked", {}, "Untracked, no diff"],
    ["binary", {}, "Binary file"],
    ["too-large", { bytes: 262145, truncated: true }, "Diff too large to show"],
    ["not-a-repo", {}, "Not a git repository"],
    ["no-git", {}, "git is not installed"],
    ["path-not-found", {}, "File not found"],
    ["no-base", {}, "Nothing to compare with"],
    ["runner-too-old", {}, "Update the host runner"],
  ];
  for (const [st, extra, title] of CASES) {
    it(`renders the ${st} card`, async () => {
      answer = { status: 200, body: state(st, extra) };
      mount();
      expect(await screen.findByText(title)).toBeTruthy();
      expect(screen.getByTestId("changes-diff").getAttribute("data-state")).toBe(st);
      expect(screen.queryByTestId("changes-diff-lines")).toBeNull();
    });
  }

  it("too-large shows the size it saw", async () => {
    answer = { status: 200, body: state("too-large", { bytes: 262145, truncated: true }) };
    mount();
    expect(await screen.findByText(/256 KiB or more/)).toBeTruthy();
  });

  it("runner-too-old tells the operator what to do", async () => {
    answer = { status: 200, body: state("runner-too-old") };
    mount();
    expect(await screen.findByText(/Update the host runner \(kb-term\)/)).toBeTruthy();
  });

  it("renders a diff as classed text lines with derived counts", async () => {
    answer = { status: 200, body: state("diff", { diff: "@@ -1 +1 @@\n-a\n+b\n", bytes: 17 }) };
    const { container } = mount();
    const lines = await screen.findByTestId("changes-diff-lines");
    const classes = Array.from(lines.children).map((c) => c.className);
    expect(classes).toEqual([
      "kb-chgdiff__line kb-chgdiff__line--hunk",
      "kb-chgdiff__line kb-chgdiff__line--del",
      "kb-chgdiff__line kb-chgdiff__line--add",
    ]);
    expect(screen.getByTestId("changes-diff-stats").textContent).toBe("+1 -1");
    expect(container.querySelector('[role="region"]')?.getAttribute("tabindex")).toBe("0");
  });

  it("a hostile diff line is a text node, never markup", async () => {
    answer = {
      status: 200,
      body: state("diff", { diff: "@@ -1 +1 @@\n+<img src=x onerror=alert(1)><script>x()</script>\n", bytes: 60 }),
    };
    const { container } = mount();
    await screen.findByTestId("changes-diff-lines");
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("script")).toBeNull();
    expect(screen.getByTestId("changes-diff-lines").textContent).toContain("<img src=x onerror=alert(1)>");
  });

  it("refused, runner down and generic errors each get a card with Retry", async () => {
    for (const [status, title] of [
      [403, "Outside the working directory"],
      [422, "Not a regular file"],
      [503, "Terminal runner unavailable"],
      [500, "Could not load the diff"],
    ] as const) {
      answer = { status, body: { detail: "d" } };
      const { unmount } = mount();
      expect(await screen.findByText(title)).toBeTruthy();
      expect(screen.getByText("Retry")).toBeTruthy();
      unmount();
    }
  });

  it("no terminal id: a card, no request, Refresh disabled", () => {
    answer = { status: 200, body: state("clean") };
    mount("");
    expect(screen.getByText("No terminal")).toBeTruthy();
    expect((screen.getByTestId("changes-diff-refresh") as HTMLButtonElement).disabled).toBe(true);
    expect((globalThis.fetch as unknown as ReturnType<typeof vi.fn>).mock.calls).toHaveLength(0);
  });

  it("a failed Refresh keeps the old diff and says so", async () => {
    answer = { status: 200, body: state("diff", { diff: "@@ -1 +1 @@\n-a\n+b\n", bytes: 17 }) };
    mount();
    await screen.findByTestId("changes-diff-lines");
    expect(screen.queryByTestId("changes-diff-stale")).toBeNull();
    answer = { status: 500, body: { detail: "boom" } };
    fireEvent.click(screen.getByTestId("changes-diff-refresh"));
    expect(await screen.findByTestId("changes-diff-stale")).toBeTruthy();
    expect(screen.getByTestId("changes-diff-lines")).toBeTruthy();
  });

  it("Refresh is enabled once loaded", async () => {
    answer = { status: 200, body: state("clean") };
    mount();
    await waitFor(() => expect((screen.getByTestId("changes-diff-refresh") as HTMLButtonElement).disabled).toBe(false));
  });
});

describe("parseFileDiff", () => {
  it("accepts every known state and rejects an unknown one", () => {
    expect(parseFileDiff({ state: "clean", bytes: 0, truncated: false }).state).toBe("clean");
    expect(parseFileDiff({ state: "diff", diff: "x", bytes: 1, truncated: false }).diff).toBe("x");
    expect(() => parseFileDiff({ state: "weird" })).toThrow();
    expect(() => parseFileDiff(null)).toThrow();
  });
});
