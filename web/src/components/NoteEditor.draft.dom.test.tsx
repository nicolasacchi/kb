// @vitest-environment jsdom
//
// What is typed into a note and not saved survives leaving the page; saving or
// discarding it on purpose is the only way to lose it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import NoteEditor from "./NoteEditor";
import ConfirmProvider from "./ConfirmProvider";
import { installMemStorage } from "../lib/memStorage.testutil";
import { __resetDraftsForTests } from "../lib/drafts";
import type { NoteDetail } from "../api/notes";

const h = vi.hoisted(() => ({ note: null as unknown, save: vi.fn(async () => undefined) }));

vi.mock("../hooks/useNotes", () => ({
  useNote: () => ({
    note: h.note,
    loading: false,
    error: null,
    setDirty: vi.fn(),
    save: h.save,
    toggleTask: vi.fn(),
    appendTask: vi.fn(),
    remove: vi.fn(),
    refresh: vi.fn(),
  }),
}));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("./BacklinksSection", () => ({ default: () => null }));
vi.mock("./NoteMarkdown", () => ({ default: ({ body }: { body: string }) => <div data-testid="body">{body}</div> }));
vi.mock("./LazyMarkdownEditor", () => ({
  default: ({ value, onChange }: { value: string; onChange: (v: string) => void }) => (
    <textarea aria-label="note body" value={value} onChange={(e) => onChange(e.target.value)} />
  ),
}));

const NOTE = {
  id: "n1",
  kb: "docs",
  title: "Shopping",
  body_md: "- [ ] milk",
  folder: "",
  source_relative: "n1.md",
  is_notepad: false,
  tags: [],
  task_done: 0,
  task_total: 1,
  comment_count: 0,
  links: [],
} satisfies NoteDetail;

const mount = (props: { startEditing?: boolean } = {}) =>
  render(
    <ConfirmProvider>
      <NoteEditor kb="docs" id="n1" {...props} />
    </ConfirmProvider>,
  );
const body = () => screen.getByLabelText("note body") as HTMLTextAreaElement;
const type = (value: string) => fireEvent.change(body(), { target: { value } });

beforeEach(() => {
  installMemStorage();
  __resetDraftsForTests();
  h.note = NOTE;
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
    this.open = true;
  };
});
afterEach(cleanup);

describe("NoteEditor: text that was not saved", () => {
  it("comes back in the editor after the page was left, and says what it is", () => {
    const first = mount();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    type("- [ ] milk\n- [ ] bread");
    first.unmount();

    mount();
    expect(body().value).toBe("- [ ] milk\n- [ ] bread");
    expect(screen.getByRole("status").textContent).toContain("never saved");
    expect(screen.getByRole("status").textContent).not.toContain("has changed");
  });

  it("warns when the note itself changed in the meantime", () => {
    const first = mount();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    type("mine");
    first.unmount();

    h.note = { ...NOTE, body_md: "- [x] milk" };
    mount();
    expect(body().value).toBe("mine");
    expect(screen.getByRole("status").textContent).toContain("has changed");
  });

  it("is gone once it is saved", async () => {
    const first = mount();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    type("saved text");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByLabelText("note body")).toBeNull());
    expect(h.save).toHaveBeenCalledWith({ title: "Shopping", body_md: "saved text" });
    first.unmount();

    mount();
    expect(screen.queryByLabelText("note body")).toBeNull();
  });

  it("Cancel asks before it throws text away, and does not ask when nothing was typed", async () => {
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByLabelText("note body")).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    type("half a thought");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(document.querySelector(".confirm__cancel")!);
    await waitFor(() => expect(document.querySelector(".confirm__go")).toBeNull());
    expect(body().value).toBe("half a thought");

    fireEvent.click(document.querySelector<HTMLButtonElement>(".kb-note__actions button:last-child")!);
    fireEvent.click(document.querySelector(".confirm__go")!);
    await waitFor(() => expect(screen.queryByLabelText("note body")).toBeNull());
    expect(screen.getByTestId("body").textContent).toBe("- [ ] milk");
  });

  it("a note just made opens with the keyboard in its title", () => {
    mount({ startEditing: true });
    expect(document.activeElement).toBe(screen.getByLabelText("note title"));
  });
});
