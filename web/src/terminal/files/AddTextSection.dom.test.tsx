// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AddTextSection } from "./AddTextSection";
import { FILE_MAX_BYTES, type TransportRequest, type TransportResponse } from "./filesApi";
import { resetUploads, setUploadTransport } from "./uploadRunner";
import { FilesRail } from "./FilesRail";
import { TermRailContext } from "../rail/context";
import { clearDrafts } from "../drafts";

const TID = "t1";
const kb = { status: "stored", reason: null, id: "id1", stub_rel: "files/a.html", created: true, inlined: true };
const ok = (name: string): TransportResponse => ({
  status: 200,
  statusText: "OK",
  text: JSON.stringify({ path: `/run/up/${name}`, name, bytes: 3, kind: "text", sha256: "s", mime: null, kb }),
});
const readBlob = (b: Blob): Promise<string> =>
  new Promise((res, rej) => {
    const r = new FileReader();
    r.onload = () => res(String(r.result));
    r.onerror = () => rej(r.error);
    r.readAsText(b);
  });
const flush = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 40; i += 1) await Promise.resolve();
  });
};
const mount = () =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AddTextSection termId={TID} />
    </QueryClientProvider>,
  );
const type = (el: HTMLElement, value: string): void => {
  fireEvent.change(el, { target: { value } });
};

let fetchMock: ReturnType<typeof vi.fn>;
let reqs: TransportRequest[];
beforeEach(() => {
  reqs = [];
  fetchMock = vi.fn(async () => new Response("{}", { status: 200 }));
  vi.stubGlobal("fetch", fetchMock);
  setUploadTransport(async (req) => (reqs.push(req), ok("x.txt")));
});
afterEach(() => {
  cleanup();
  clearDrafts();
  resetUploads();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
});

describe("AddTextSection", () => {
  it("has named controls and Save is disabled while blank", () => {
    mount();
    expect(screen.getByRole("region", { name: "Add link or text" })).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "Link or text" })).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "File name" })).toBeTruthy();
    expect((screen.getByRole("checkbox", { name: "Make the text searchable in kb" }) as HTMLInputElement).checked).toBe(true);
    const save = screen.getByRole("button", { name: "Save to kb" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    type(screen.getByTestId("addtext-content"), "   \n ");
    expect(save.disabled).toBe(true);
    fireEvent.click(save);
    expect(reqs).toHaveLength(0);
  });

  it("saves a URL as link-<host>.url.txt with index=1 and the URL plus a newline", async () => {
    mount();
    type(screen.getByTestId("addtext-content"), "https://example.com/a?b=1");
    expect((screen.getByTestId("addtext-name") as HTMLInputElement).value).toBe("link-example.com.url.txt");
    await act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
    await flush();
    expect(reqs).toHaveLength(1);
    expect(reqs[0].url).toContain(`/api/terms/${TID}/files?name=link-example.com.url.txt`);
    expect(reqs[0].url).toContain("index=1");
    expect(await readBlob(reqs[0].body)).toBe("https://example.com/a?b=1\n");
    expect(screen.getByTestId("addtext-status").textContent).toBe("Saved");
    expect((screen.getByTestId("addtext-content") as HTMLTextAreaElement).value).toBe("");
    expect(fetchMock.mock.calls.some((c) => String(c[0]).includes("example.com"))).toBe(false);
  });

  it("a note gets the dated default name and unticking index drops index=1", async () => {
    mount();
    type(screen.getByTestId("addtext-content"), "two\nlines");
    expect((screen.getByTestId("addtext-name") as HTMLInputElement).value).toMatch(/^note-\d{4}-\d{2}-\d{2}\.txt$/);
    fireEvent.click(screen.getByTestId("addtext-index"));
    await act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
    await flush();
    expect(reqs[0].url).not.toContain("index=1");
    expect(await readBlob(reqs[0].body)).toBe("two\nlines");
  });

  it("an edited name wins and is not overwritten by later content", async () => {
    mount();
    type(screen.getByTestId("addtext-content"), "hello");
    type(screen.getByTestId("addtext-name"), "mine");
    type(screen.getByTestId("addtext-content"), "https://example.com");
    expect((screen.getByTestId("addtext-name") as HTMLInputElement).value).toBe("mine");
    await act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
    await flush();
    expect(reqs[0].url).toContain("name=mine.txt");
  });

  it("resets the name after Save so the default tracks the next paste", async () => {
    mount();
    type(screen.getByTestId("addtext-content"), "hello");
    type(screen.getByTestId("addtext-name"), "mine");
    await act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
    await flush();
    type(screen.getByTestId("addtext-content"), "https://example.com");
    expect((screen.getByTestId("addtext-name") as HTMLInputElement).value).toBe("link-example.com.url.txt");
  });

  it("over the cap disables Save and sends nothing", () => {
    mount();
    type(screen.getByTestId("addtext-content"), "a".repeat(FILE_MAX_BYTES + 1));
    expect((screen.getByTestId("addtext-save") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByRole("alert").textContent).toContain("32 MiB");
    fireEvent.click(screen.getByTestId("addtext-save"));
    expect(reqs).toHaveLength(0);
  });

  it("never renders the pasted URL as an href", () => {
    const { container } = mount();
    type(screen.getByTestId("addtext-content"), "https://example.com/x");
    expect(container.querySelector("a")).toBeNull();
    expect(container.innerHTML).not.toContain('href="https://example.com');
  });
});

describe("while it is saved", () => {
  const content = () => screen.getByTestId("addtext-content") as HTMLTextAreaElement;
  const status = () => screen.queryByTestId("addtext-status")?.textContent ?? null;
  const press = () => act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
  /** Holds the answer back; the returned function gives it. */
  const held = (answer: TransportResponse) => {
    let go!: () => void;
    setUploadTransport((req) => (reqs.push(req), new Promise((res) => (go = () => res(answer)))));
    return async () => {
      await act(async () => go());
      await flush();
    };
  };

  it("says Saving, and Saved only once the answer is there; it cannot be sent twice meanwhile", async () => {
    const release = held(ok("x.txt"));
    mount();
    type(content(), "some words");
    await press();
    expect(status()).toBe("Saving");
    expect(content().value).toBe("some words");
    // The same form, come back to the page before the answer.
    cleanup();
    mount();
    expect((screen.getByTestId("addtext-save") as HTMLButtonElement).disabled).toBe(true);
    expect(reqs).toHaveLength(1);
    await release();
    expect(content().value).toBe("");
    type(content(), "more words");
    expect((screen.getByTestId("addtext-save") as HTMLButtonElement).disabled).toBe(false);
  });

  it("says Saved after the answer", async () => {
    const release = held(ok("x.txt"));
    mount();
    type(content(), "some words");
    await press();
    await release();
    await waitFor(() => expect(status()).toBe("Saved"));
    expect(screen.getByTestId("addtext-status").getAttribute("role")).toBe("status");
  });

  it("a failure keeps the text and its name, and says so", async () => {
    const release = held({ status: 503, statusText: "x", text: "{}" });
    mount();
    type(content(), "some words");
    type(screen.getByTestId("addtext-name"), "mine.txt");
    await press();
    await release();
    expect(status()).toBe("Not saved");
    expect(content().value).toBe("some words");
    expect((screen.getByTestId("addtext-name") as HTMLInputElement).value).toBe("mine.txt");
    expect((screen.getByTestId("addtext-save") as HTMLButtonElement).disabled).toBe(false);
  });

  it("what is typed meanwhile is not erased", async () => {
    const release = held(ok("x.txt"));
    mount();
    type(content(), "some words");
    await press();
    type(content(), "some words and more");
    await release();
    expect(content().value).toBe("some words and more");
  });
});

describe("in the Files rail", () => {
  it("is a fold that opens on a press, and by itself where a text waits; the saved file has its upload row", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ root: "cwd", dir: "/w", entries: [], truncated: false, skipped: 0 }), { status: 200, headers: { "Content-Type": "application/json" } })));
    const rail = () =>
      render(
        <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
          <TermRailContext.Provider value={{ termId: TID, harness: "claude" }}>
            <FilesRail />
          </TermRailContext.Provider>
        </QueryClientProvider>,
      );
    rail();
    expect(screen.queryByTestId("files-addtext")).toBeNull();
    fireEvent.click(screen.getByText("Add link or text"));
    type(screen.getByTestId("addtext-content"), "https://example.com");
    cleanup();
    rail();
    expect((screen.getByTestId("addtext-content") as HTMLTextAreaElement).value).toBe("https://example.com");
    await act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
    await flush();
    expect(screen.getByTestId("files-upload-list").textContent).toBe("link-example.com.url.txtuploaded");
  });
});

describe("unsaved text and name (drafts.ts)", () => {
  const name = () => screen.getByTestId("addtext-name") as HTMLInputElement;
  const content = () => screen.getByTestId("addtext-content") as HTMLTextAreaElement;

  it("wait while the tab is off the page; without a typed name the suggestion stands", () => {
    mount();
    type(content(), "a few words");
    type(name(), "mine.txt");
    cleanup();
    mount();
    expect([content().value, name().value]).toEqual(["a few words", "mine.txt"]);
    // Emptied to be typed anew it stays empty; back on the page it is the suggestion again.
    type(name(), "");
    expect(name().value).toBe("");
    cleanup();
    mount();
    expect(name().value).toMatch(/^note-.*\.txt$/);
  });

  it("are gone once saved", async () => {
    mount();
    type(content(), "a few words");
    type(name(), "mine.txt");
    await act(async () => fireEvent.click(screen.getByTestId("addtext-save")));
    cleanup();
    mount();
    expect(content().value).toBe("");
    expect(name().value).not.toBe("mine.txt");
  });
});
