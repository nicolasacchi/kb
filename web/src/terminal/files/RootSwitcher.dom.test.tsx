// @vitest-environment jsdom
// BROWSEROOT — the Files tab's Location switcher and the extra-root states.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermRailContext } from "../rail/context";
import { FilesRail } from "./FilesRail";
import { filesKey } from "./useFilesListing";
import { resetRecent } from "./recentStore";
import { resetUploads } from "./uploadRunner";
import { clearDrafts } from "../drafts";

const TID = "t1";
const LABELS = [
  { index: 0, label: "reports" },
  { index: 1, label: "Data Files" },
];
const ent = (name: string, kind = "file") => ({ name, kind, bytes: 12, mtime_unix: 1_700_000_000, hidden: false });
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const problem = (status: number, type: string, detail: string) => json(status, { type, detail, title: detail });
const listing = (root: string, entries: unknown[], labels: unknown[] | null) => ({
  root,
  dir: "",
  entries,
  truncated: false,
  skipped: 0,
  ...(labels ? { browse_roots: labels } : {}),
});

let fetchMock: ReturnType<typeof vi.fn>;
let routes: (root: string, path: string) => Response;

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const r = render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: TID, harness: "claude" }}>
        <FilesRail />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
  // Open already where the test mounts a second time.
  const fold = screen.getByTestId("files-fold-browse");
  if (!fold.hasAttribute("open")) fireEvent.click(fold.querySelector("summary")!);
  return { ...r, qc };
}

const lsUrls = (): string[] => fetchMock.mock.calls.map((c) => String(c[0])).filter((u) => u.includes("/ls?") && !u.includes("recent=1"));

beforeEach(() => {
  routes = (root) => json(200, listing(root, [ent("a.txt")], null));
  fetchMock = vi.fn(async (u: string) => {
    if (!u.includes("/ls?")) return json(200, {});
    const q = new URL(u, "http://x").searchParams;
    // Nothing is attached: the listing on trial is the one of Browse folders.
    if (q.get("root") === "up") return problem(404, "urn:kb:errors:terminal-not-found", "no such file or directory");
    return routes(q.get("root") ?? "cwd", q.get("path") ?? "");
  });
  vi.stubGlobal("fetch", fetchMock);
});
afterEach(() => {
  cleanup();
  clearDrafts();
  globalThis.localStorage.clear();
  resetUploads();
  resetRecent();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Location switcher", () => {
  it("with no extra roots it is the project folder and what is attached", async () => {
    mount();
    await waitFor(() => screen.getByText("a.txt"));
    await waitFor(() => expect((screen.getByTestId("files-refresh") as HTMLButtonElement).disabled).toBe(false));
    const group = screen.getByRole("group", { name: "Location" });
    expect(group.className).toBe("kb-filesrail__tools");
    expect(group.getAttribute("data-testid")).toBeNull();
    expect(group.innerHTML).toBe(
      '<button type="button" class="kb-filesrail__btn" data-testid="files-root-cwd" aria-pressed="true">Project folder</button>' +
        '<button type="button" class="kb-filesrail__btn" data-testid="files-root-up" aria-pressed="false">Attached here</button>' +
        '<button type="button" class="kb-filesrail__btn kb-filesrail__btn--quiet" data-testid="files-refresh">Refresh</button>',
    );
  });

  it("appears when the listing carries root labels, one button per root", async () => {
    routes = (root) => json(200, listing(root, [ent("a.txt")], LABELS));
    mount();
    const group = await screen.findByRole("group", { name: "Location" });
    await waitFor(() => screen.getByTestId("files-root-browse-0"));
    expect(within(group).getAllByRole("button").map((b) => b.textContent)).toEqual(["Project folder", "Attached here", "reports", "Data Files", "Refresh"]);
    expect(screen.getByTestId("files-root-cwd").getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("files-root-browse-0").getAttribute("aria-pressed")).toBe("false");
  });

  it("switching asks for root=browse:<n>, changes the query key and the breadcrumb root label", async () => {
    routes = (root) =>
      json(200, listing(root, root === "browse:1" ? [ent("sheet.csv")] : [ent("a.txt")], LABELS));
    const { qc } = mount();
    await screen.findByTestId("files-root-browse-0");
    fireEvent.click(screen.getByTestId("files-root-browse-1"));
    await waitFor(() => screen.getByText("sheet.csv"));
    expect(lsUrls()).toContain("/api/terms/t1/ls?root=browse:1&path=");
    expect(qc.getQueryData(filesKey(TID, "browse:1", ""))).toBeDefined();
    expect(within(screen.getByTestId("files-crumbs")).getByText("Data Files")).toBeTruthy();
    expect(screen.getByTestId("files-root-browse-1").getAttribute("aria-pressed")).toBe("true");
    // The switcher stays while another root is shown.
    expect(screen.getByRole("group", { name: "Location" })).toBeTruthy();
    fireEvent.click(screen.getByTestId("files-root-cwd"));
    await waitFor(() => screen.getByText("a.txt"));
    expect(within(screen.getByTestId("files-crumbs")).getByText("Project folder")).toBeTruthy();
  });

  it("an extra root is download-only and the DOM never shows an absolute path of a root", async () => {
    routes = (root) => json(200, listing(root, [ent("a.txt")], LABELS));
    const { container } = mount();
    await screen.findByTestId("files-root-browse-0");
    fireEvent.click(screen.getByTestId("files-root-browse-0"));
    await waitFor(() => expect(lsUrls()).toContain("/api/terms/t1/ls?root=browse:0&path="));
    await waitFor(() => screen.getByText("a.txt"));
    const row = screen.getByTestId("files-entry");
    expect(row.querySelector('[data-act="download"]')).not.toBeNull();
    expect(row.querySelector('[data-act="keep"]')).toBeNull();
    expect(row.querySelector('[data-act="paste"]')).toBeNull();
    expect(container.textContent).not.toContain("/srv/");
    // The working tree keeps its Keep and Paste actions.
    fireEvent.click(screen.getByTestId("files-root-cwd"));
    await waitFor(() => expect(screen.getByTestId("files-entry").querySelector('[data-act="keep"]')).not.toBeNull());
    expect(screen.getByTestId("files-entry").querySelector('[data-act="paste"]')).not.toBeNull();
  });
});

describe("extra-root states", () => {
  const openBrowse = async (): Promise<void> => {
    await screen.findByTestId("files-root-browse-0");
    fireEvent.click(screen.getByTestId("files-root-browse-0"));
  };
  const cwdOk = (root: string) => json(200, listing(root, [ent("a.txt")], LABELS));

  it("denied: says what is never served, with a way back up", async () => {
    routes = cwdOk;
    mount();
    await openBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    routes = (root) => (root === "browse:0" ? problem(403, "urn:kb:errors:terminal-denied", "keys, .env files and git objects are never served") : cwdOk(root));
    fireEvent.click(screen.getByTestId("files-refresh"));
    await waitFor(() => screen.getByText("Not shown: keys, .env files and git objects are never served"));
    expect(document.querySelector('[data-kb-action="up"]')).not.toBeNull();
    // It is its own state, not the generic outside-root card.
    expect(screen.queryByText("Outside the allowed folder")).toBeNull();
  });

  it("unknown root: names the cause and offers the working tree", async () => {
    routes = (root) => (root === "browse:0" ? problem(404, "urn:kb:errors:terminal-unknown-root", "that location is not configured") : cwdOk(root));
    mount();
    await openBrowse();
    await waitFor(() => screen.getByText("That location is no longer configured"));
    fireEvent.click(document.querySelector('[data-kb-action="cwd"]')!);
    await waitFor(() => screen.getByText("a.txt"));
    expect(screen.getByTestId("files-root-cwd").getAttribute("aria-pressed")).toBe("true");
  });

  it("runner too old: says to update kb-termd, retry works, working tree is one click away", async () => {
    let old = true;
    routes = (root) => (root === "browse:0" && old ? problem(501, "urn:kb:errors:terminal-runner-too-old", "update kb-termd") : cwdOk(root));
    mount();
    await openBrowse();
    await waitFor(() => screen.getByText("The terminal runner is too old for extra locations"));
    expect(screen.getByText(/Update kb-termd/)).toBeTruthy();
    expect(document.querySelector('[data-kb-action="cwd"]')).not.toBeNull();
    old = false;
    fireEvent.click(document.querySelector('[data-kb-action="retry"]')!);
    await waitFor(() => screen.getByText("a.txt"));
  });

  it("the existing outside-root and not-found states are unchanged on an extra root", async () => {
    routes = (root) => (root === "browse:0" ? problem(403, "urn:kb:errors:terminal-outside-root", "path escapes the root") : cwdOk(root));
    mount();
    await openBrowse();
    await waitFor(() => screen.getByText("Outside the allowed folder"));
    cleanup();
    // Else it would stand where it was left.
    clearDrafts();
    routes = (root) => (root === "browse:0" ? problem(404, "urn:kb:errors:terminal-not-found", "no such file or directory") : cwdOk(root));
    mount();
    await openBrowse();
    await waitFor(() => screen.getByText("Could not list the directory"));
  });
});
