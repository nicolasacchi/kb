// @vitest-environment jsdom
// FILESTAB - "Shown by this session": which documents are listed, and that they open in kb.
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const daemon = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
}));
import type { TermRailContextValue } from "../rail/context";
import { json, mountIn } from "./filesTab.testkit";
import { ShownSection } from "./ShownSection";

const NOW = Math.floor(Date.now() / 1000);
const doc = (kb: string, rel: string, over: Record<string, unknown> = {}) => ({ id: `${kb}-${rel}`, kb, title: `T ${rel}`, path: `/srv/${kb}/${rel}`, source_relative: rel, mtime_unix: NOW - 720, ...over });

let docs: unknown[];
let answer: () => Response;
let kbs: () => Response;
let asked: string[];

const show = (ctx: Partial<TermRailContextValue> = {}) => mountIn({ sid: "s1", ...ctx }, <ShownSection />);
const names = (): Array<string | null> => screen.getAllByTestId("shown-row").map((r) => r.querySelector("a")!.textContent);

beforeEach(() => {
  daemon.identity = { terminal: { files: { kb: "files" } } };
  docs = [];
  asked = [];
  answer = () => json(200, { memories: docs });
  kbs = () => json(200, [{ name: "notes", memory_scope: null }, { name: "mem", memory_scope: "global" }, { name: "files", memory_scope: null }]);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (u: string) => {
      asked.push(String(u));
      return String(u).endsWith("/api/kbs") ? kbs() : answer();
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe.each(["claude", "omp"])("what is listed (%s)", (harness) => {
  it("a draft says so and opens its page in kb, from a memory kb too; memories and kept files are left out", async () => {
    docs = [
      doc("notes", "handoff/plan one.html"),
      doc("notes", "ideas/a.html"),
      doc("mem", "handoff/b.md"),
      doc("mem", "facts/c.md"),
      doc("notes", "remembered.md", { kb_salience: 0.5 }),
      doc("files", "u/shot.png.html"),
    ];
    show({ harness });
    await waitFor(() => screen.getAllByTestId("shown-row"));
    expect(names()).toEqual(["T handoff/plan one.html", "T ideas/a.html", "T handoff/b.md"]);
    const rows = screen.getAllByTestId("shown-row");
    expect(rows.map((r) => r.querySelector(".kb-filesrail__meta")!.textContent)).toEqual(["notes · draft 12m ago", "notes 12m ago", "mem · draft 12m ago"]);
    const link = rows[0].querySelector("a")!;
    expect(link.getAttribute("href")).toBe("/a/notes/handoff/plan%20one.html");
    expect(link.target).toBe("_blank");
    expect(link.rel).toContain("noopener");
    expect(asked[0]).toBe("/api/sessions/s1/memories");
  });
});

describe("the states", () => {
  it("five rows, then the rest on a button, and the keyboard goes to the first of them", async () => {
    docs = Array.from({ length: 8 }, (_, i) => doc("notes", `${i}.html`));
    show();
    await waitFor(() => screen.getAllByTestId("shown-row"));
    expect(names()).toHaveLength(5);
    fireEvent.click(screen.getByRole("button", { name: "Show 3 more documents" }));
    expect(names()).toHaveLength(8);
    expect(document.activeElement).toBe(screen.getAllByTestId("shown-row")[5].querySelector("a"));
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("without a session it says so and asks nothing", async () => {
    show({ sid: undefined });
    expect(screen.getByText("No session linked yet")).toBeTruthy();
    await Promise.resolve();
    expect(asked).toEqual([]);
  });

  it("a session that is only guessed is named as one", async () => {
    docs = [doc("notes", "a.html")];
    show({ presumed: true });
    await waitFor(() => screen.getByTestId("shown-row"));
    expect(screen.getByTestId("binding-caption")).toBeTruthy();
  });

  it("nothing yet, also when all there is are memories or the session is not captured", async () => {
    docs = [doc("mem", "facts/c.md")];
    show();
    await screen.findByText("Nothing yet. The agent can show you a page or a note with kb desk.");
    cleanup();
    answer = () => json(404, {});
    show();
    await screen.findByText("Nothing yet. The agent can show you a page or a note with kb desk.");
  });

  it("a failure says so and can be tried again; so does one of the list of kbs", async () => {
    docs = [doc("mem", "facts/c.md"), doc("notes", "a.html")];
    answer = () => json(500, {});
    show();
    const retry = await screen.findByRole("button", { name: "Retry" });
    answer = () => json(200, { memories: docs });
    kbs = () => json(500, {});
    fireEvent.click(retry);
    await waitFor(() => expect(asked.some((u) => u.endsWith("/api/kbs"))).toBe(true));
    // A memory is never shown as a document because its kb could not be asked for.
    const again = await screen.findByRole("button", { name: "Retry" });
    expect(screen.queryByTestId("shown-row")).toBeNull();
    kbs = () => json(200, [{ name: "mem", memory_scope: "global" }]);
    fireEvent.click(again);
    await waitFor(() => expect(names()).toEqual(["T a.html"]));
  });

  it("a title is text", async () => {
    docs = [doc("notes", "a.html", { title: "<img src=x>\u202e" })];
    const { container } = show();
    await waitFor(() => expect(names()).toEqual(["<img src=x>\\u{202e}"]));
    expect(container.querySelector("img")).toBeNull();
  });
});
