// @vitest-environment jsdom
//
// The rules of new sessions in the launcher and in Settings, against an in-memory stand-in for `/api/term-rules`.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { TermRules } from "../../api/generated/TermRules";
import type { TermRulesWrite } from "../../api/generated/TermRulesWrite";
import { LaunchDialog } from "../hub/LaunchDialog";
import { seedStarts } from "../starts/startsTestKit";
import { TOO_OLD } from "./LaunchRules";
import RulesSection from "./RulesSection";
import { CHANGED_ELSEWHERE } from "./RuleText";
import { projectOf, rulesFor } from "./rules";

let store: TermRules;
let launched: Record<string, unknown>[];
let puts: TermRulesWrite[];
/** The main folder the host names for `/tmp/login`. */
const MAIN = "/srv/My_App";

const json = (status: number, body: unknown): Response => Response.json(body, { status });

beforeEach(() => {
  store = { rev: 3, everywhere: "Answer in Italian.", projects: [{ project: "demo", text: "Tests in CI only." }], runner_takes: true };
  launched = [];
  puts = [];
  localStorage.clear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      if (url === "/api/terms" && method === "POST") {
        launched.push(JSON.parse(String(init?.body)) as Record<string, unknown>);
        return json(201, { id: "new00001" });
      }
      if (url === "/api/term-rules?cwd=%2Ftmp%2Flogin") return json(200, { ...store, main: MAIN });
      if (url.startsWith("/api/term-rules?")) return json(200, store);
      if (url !== "/api/term-rules") return json(200, { terms: [], sessions: [], items: [], rev: 0 });
      if (method === "GET") return json(200, store);
      if (new Headers(init?.headers).get("If-Match") !== `"${store.rev}"`) {
        return json(412, { type: "urn:kb:errors:rules-stale", title: "Precondition Failed", detail: "changed", rev: store.rev });
      }
      const write = JSON.parse(String(init?.body)) as TermRulesWrite;
      puts.push(write);
      const text = write.text.trim();
      const others = store.projects.filter((p) => p.project !== write.project);
      store =
        write.project === null
          ? { ...store, rev: store.rev + 1, everywhere: text }
          : { ...store, rev: store.rev + 1, projects: text === "" ? others : [...others, { project: write.project, text }] };
      return json(200, store);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const mount = (node: React.ReactElement) => {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  seedStarts(qc);
  render(<QueryClientProvider client={qc}>{node}</QueryClientProvider>);
};

async function reviewLaunch(cwd: string, harness = "claude"): Promise<void> {
  mount(<LaunchDialog open admitted onClose={() => {}} onLaunched={() => {}} />);
  fireEvent.click(screen.getByTestId(`launch-harness-${harness}`));
  fireEvent.change(screen.getByTestId("launch-cwd"), { target: { value: cwd } });
  fireEvent.click(screen.getByTestId("launch-review"));
  await screen.findByTestId("launch-confirm");
}
const field = (testid: string): HTMLTextAreaElement =>
  within(screen.getByTestId(testid)).getByRole("textbox", { hidden: true }) as HTMLTextAreaElement;

describe("which rules a session gets", () => {
  it("takes the nearest folder that has some", () => {
    expect(rulesFor(store, "/srv/demo/web")).toEqual(["everywhere", "demo"]);
    expect(rulesFor(store, "/srv/other")).toEqual(["everywhere"]);
    expect(projectOf(store, "/srv/other/")).toBe("other");
    expect(projectOf(store, "/")).toBeNull();
  });

  it("asks the main folder of a copy where the copy's own path has none", () => {
    const rules: TermRules = { ...store, projects: [...store.projects, { project: "My_App", text: "Use the tokens." }] };
    expect(rulesFor(rules, "/tmp/login/web", MAIN)).toEqual(["everywhere", "My_App"]);
    expect(rulesFor(rules, "/srv/demo/.copies/login", MAIN)).toEqual(["everywhere", "demo"]);
    // New ones go to the project, not to the copy.
    expect(projectOf(store, "/tmp/login", MAIN)).toBe("My_App");
    expect(rulesFor(store, "/tmp/login", MAIN)).toEqual(["everywhere"]);
  });
});

describe("the launcher", () => {
  it("names the rules, and leaves them out when the box is off", async () => {
    await reviewLaunch("/srv/demo");
    const box = await screen.findByTestId("launch-rules-on");
    expect(box.closest("label")?.textContent).toBe("Start with my rules (everywhere, demo)");
    fireEvent.click(box);
    fireEvent.click(screen.getByTestId("launch-confirm"));
    await waitFor(() => expect(launched).toEqual([{ harness: "claude", cwd: "/srv/demo", rules: false }]));
  });

  it("names those of the project a copy belongs to", async () => {
    store.projects.push({ project: "My_App", text: "Use the tokens." });
    await reviewLaunch("/tmp/login");
    const box = await screen.findByTestId("launch-rules-on");
    expect(box.closest("label")?.textContent).toBe("Start with my rules (everywhere, My_App)");
    expect(field("rules-My_App").value).toBe("Use the tokens.");
  });

  it("says nothing of them in a launch that goes with them", async () => {
    await reviewLaunch("/srv/demo");
    await screen.findByTestId("launch-rules-on");
    fireEvent.click(screen.getByTestId("launch-confirm"));
    await waitFor(() => expect(launched).toEqual([{ harness: "claude", cwd: "/srv/demo" }]));
  });

  it("shows none for a tool that takes none", async () => {
    await reviewLaunch("/srv/demo", "codex");
    expect(screen.queryByTestId("launch-rules")).toBeNull();
  });

  it("says when the terminal service is too old for them", async () => {
    store.runner_takes = false;
    await reviewLaunch("/srv/demo");
    expect((await screen.findByTestId("launch-rules-old")).textContent).toBe(TOO_OLD);
  });

  it("saves the first rules of the folder it starts in", async () => {
    await reviewLaunch("/srv/other");
    await screen.findByTestId("launch-rules");
    fireEvent.change(field("rules-other"), { target: { value: "Use the staging host." } });
    fireEvent.click(screen.getByTestId("rules-other-save"));
    await waitFor(() => expect(puts).toEqual([{ project: "other", text: "Use the staging host." }]));
    await waitFor(() =>
      expect(screen.getByTestId("launch-rules-on").closest("label")?.textContent).toContain("(everywhere, other)"),
    );
  });
});

describe("Settings", () => {
  it("keeps what was typed when the rules changed elsewhere, and saves it on the next press", async () => {
    mount(<RulesSection />);
    await screen.findByTestId("rules-everywhere");
    store = { ...store, rev: 9, everywhere: "Written on the phone." };
    fireEvent.change(field("rules-everywhere"), { target: { value: "Written here." } });
    fireEvent.click(screen.getByTestId("rules-everywhere-save"));
    await screen.findByText(CHANGED_ELSEWHERE);
    expect(field("rules-everywhere").value).toBe("Written here.");
    expect(puts).toEqual([]);
    fireEvent.click(screen.getByTestId("rules-everywhere-save"));
    await waitFor(() => expect(puts).toEqual([{ project: null, text: "Written here." }]));
  });

  it("adds a project by its folder and takes one's rules away with an empty text", async () => {
    mount(<RulesSection />);
    await screen.findByTestId("rules-demo");
    fireEvent.change(screen.getByTestId("settings-rules-project"), { target: { value: "site" } });
    fireEvent.click(screen.getByTestId("settings-rules-add"));
    expect(field("rules-site").value).toBe("");
    fireEvent.change(field("rules-demo"), { target: { value: " " } });
    fireEvent.click(screen.getByTestId("rules-demo-save"));
    await waitFor(() => expect(screen.queryByTestId("rules-demo")).toBeNull());
    expect(puts).toEqual([{ project: "demo", text: " " }]);
  });
});
