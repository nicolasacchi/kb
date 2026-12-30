// @vitest-environment jsdom
// "Save to kb" - the sheet: what it is filled in with, the one request it makes, and what it says afterwards.

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const m = vi.hoisted(() => ({
  createNote: vi.fn(),
  ok: vi.fn(),
  err: vi.fn(),
  card: { card: null as unknown, loading: false },
}));
vi.mock("../../../api/notes", () => ({ createNote: m.createNote }));
vi.mock("../../../lib/toast", () => ({ toast: { ok: m.ok, err: m.err, info: vi.fn() } }));
vi.mock("../../../hooks/useSessionCard", () => ({ useSessionCard: () => m.card }));
vi.mock("../../../hooks/useKbs", () => ({
  useKbs: () => ({
    data: [
      { name: "memory", memory_scope: "global", project_slugs: [] },
      { name: "docs", memory_scope: null, project_slugs: [] },
      { name: "widgets", memory_scope: null, project_slugs: [] },
    ],
    isPending: false,
    isError: false,
  }),
}));

import { forgetProjectHere, setProjectHere } from "../../../lib/projectHere";
import { SaveAnswerSheet } from "./SaveAnswerSheet";
import { forgetSavedForTests } from "./saveNote";

const ANSWER = "## Which cache\n\nThe **second** one.\n";
const onClose = vi.fn();
const outside = vi.fn();

function Where() {
  const at = useLocation();
  return <output data-testid="where">{at.pathname}</output>;
}

function open(o: { text?: string; phone?: boolean } = {}) {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <Where />
        <div onKeyDown={outside} onMouseDown={outside} onClick={outside}>
          <SaveAnswerSheet
            answer={{ text: o.text ?? ANSWER, turnId: "t-00000000000a", ts: "2026-05-01T12:00:00Z" }}
            sid="sid-1"
            phone={o.phone === true}
            onClose={onClose}
          />
        </div>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const field = (id: string) => screen.getByTestId(`save-answer-${id}`) as HTMLInputElement;
const submit = () => fireEvent.submit(screen.getByTestId("save-answer-form"));

beforeEach(() => {
  m.card = { card: { summary: { display_name: "Compare the caches", project_slug: "widgets" } }, loading: false };
  m.createNote.mockResolvedValue({ id: "n1", path: "note-which-cache-1.md", is_notepad: false, redactions: 0 });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
  forgetSavedForTests();
});

describe.each([false, true])("the sheet (phone: %s)", (phone) => {
  it("is filled in, and saves with one request", async () => {
    open({ phone });
    expect(screen.getByRole("dialog", { name: "Save to kb" })).toBeTruthy();
    expect(field("title").value).toBe("Which cache");
    expect(field("corpus").value).toBe("widgets");
    expect([...field("corpus").querySelectorAll("option")].map((e) => e.textContent)).toEqual(["docs", "widgets"]);
    expect(field("tags").value).toBe("");
    expect(screen.queryByTestId("save-answer-again")).toBeNull();

    fireEvent.change(field("tags"), { target: { value: "cache, , design " } });
    submit();
    submit();
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(m.createNote.mock.calls).toEqual([
      [
        "widgets",
        {
          title: "Which cache",
          body_md: `From the session [Compare the caches](/sessions/sid-1#t-00000000000a), 1 May 2026.\n\n${ANSWER}`,
          tags: ["cache", "design"],
          scrub: true,
        },
      ],
    ]);
    expect(m.ok).toHaveBeenCalledTimes(1);
    const [text, action] = m.ok.mock.calls[0];
    expect(text).toBe("Saved to widgets");
    expect(action.label).toBe("Open");
    act(() => action.onClick());
    expect(screen.getByTestId("where").textContent).toBe("/a/widgets/note-which-cache-1.md");
  });
});

describe("the sheet", () => {
  it("remembers the corpus that was chosen, by name only", async () => {
    const first = open();
    fireEvent.change(field("corpus"), { target: { value: "docs" } });
    submit();
    await waitFor(() => expect(m.ok).toHaveBeenCalled());
    first.unmount();
    open({ text: "Another answer." });
    expect(field("corpus").value).toBe("docs");
    expect(Object.values({ ...localStorage })).toEqual(['[["widgets","docs"]]']);
  });

  it("waits for the project before it names a corpus", () => {
    m.card = { card: null, loading: true };
    open();
    expect(field("corpus").value).toBe("");
    expect((screen.getByTestId("save-answer-save") as HTMLButtonElement).disabled).toBe(true);
    submit();
    expect(m.createNote).not.toHaveBeenCalled();
  });

  it("the same answer a second time says so first", async () => {
    const first = open();
    submit();
    await waitFor(() => expect(m.ok).toHaveBeenCalled());
    first.unmount();
    open();
    expect(screen.getByTestId("save-answer-again").textContent).toContain("already");
    expect(screen.getByTestId("save-answer-again").textContent).toContain("widgets");
    expect(screen.getByTestId("save-answer-save").textContent).toBe("Save again");
    expect(m.createNote).toHaveBeenCalledTimes(1);
    submit();
    await waitFor(() => expect(m.createNote).toHaveBeenCalledTimes(2));
  });

  it("stays open to say that secrets were hidden", async () => {
    m.createNote.mockResolvedValue({ id: "n1", path: "note-1.md", is_notepad: false, redactions: 2 });
    open();
    submit();
    const said = await screen.findByTestId("save-answer-hidden");
    expect(said.textContent).toContain("Saved to widgets. 2 passwords or keys were hidden in the note.");
    expect(onClose).not.toHaveBeenCalled();
    expect(m.ok).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("where").textContent).toBe("/a/widgets/note-1.md");
  });

  it("a refused save keeps what was typed, says why, and can be tried again", async () => {
    m.createNote.mockRejectedValueOnce(new Error("disk full"));
    open();
    fireEvent.change(field("title"), { target: { value: "Mine" } });
    submit();
    expect((await screen.findByRole("alert")).textContent).toBe("Could not save the note. disk full");
    expect(onClose).not.toHaveBeenCalled();
    expect(field("title").value).toBe("Mine");
    submit();
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(m.createNote.mock.calls[1][1].title).toBe("Mine");
  });

  it("no key or press in it reaches the reader around it", () => {
    open();
    fireEvent.keyDown(field("title"), { key: "x" });
    fireEvent.keyDown(screen.getByTestId("save-answer-cancel"), { key: "Escape" });
    fireEvent.mouseDown(screen.getByTestId("save-answer-cancel"));
    fireEvent.click(screen.getByTestId("save-answer-cancel"));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(outside).not.toHaveBeenCalled();
  });
});

describe("an answer of a project whose corpora kb knows", () => {
  const seen = (kb: string) => ({ kb, readers: false, guests: false, public_repo: true });
  const know = (place: string, outside = [] as ReturnType<typeof seen>[]) =>
    setProjectHere({ place, onPage: true, project: "tools", label: "tools", corpora: ["widgets"], outside });
  beforeEach(() => {
    m.card = { card: { summary: { display_name: "Compare the caches", project_slug: "tools" } }, loading: false };
  });
  afterEach(() => act(forgetProjectHere));

  it("starts on the project's corpus, listed first, and says why", () => {
    know("session:sid-1");
    open();
    expect(field("corpus").value).toBe("widgets");
    expect(field("corpus").querySelector("optgroup")?.label).toBe("This project: tools");
    expect(screen.getByTestId("save-in-note").textContent).toBe("Belongs to tools.");
  });

  it("stays where it started when the answer comes after it was opened", () => {
    open();
    expect(field("corpus").value).toBe("docs");
    act(() => know("terminal:t1"));
    expect(field("corpus").querySelector("optgroup")?.label).toBe("This project: tools");
    expect(field("corpus").value).toBe("docs");
  });

  it("does not start on a public one", () => {
    know("terminal:t1", [seen("widgets")]);
    open();
    expect(field("corpus").value).toBe("docs");
    fireEvent.change(field("corpus"), { target: { value: "widgets" } });
    expect(screen.getByTestId("save-in-note").textContent).toBe("Belongs to tools. It is in a public repository.");
  });

  it("is not offered the corpora of another project on the page", () => {
    m.card = { card: { summary: { display_name: "x", project_slug: "other" } }, loading: false };
    know("terminal:t1");
    open();
    expect(field("corpus").value).toBe("docs");
    expect(field("corpus").querySelector("optgroup")).toBeNull();
  });
});
