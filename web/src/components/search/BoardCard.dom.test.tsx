// @vitest-environment jsdom
// A post that was found: one that stands on its board opens the board at it; one that does not unfolds in the list.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { FoundPost } from "../../api/generated/FoundPost";
import BoardCard from "./BoardCard";
import OpenCard, { thingHref } from "./OpenCard";

const post = (more: object = {}) =>
  ({
    board: "garden",
    seq: 7,
    kind: "ask",
    state: "open",
    archived: false,
    open_at: 7,
    line: "Which paint for the shed?",
    words: ["paint"],
    who: { origin: "human", harness: "spa" },
    at: 1_700_000_000,
    ...more,
  }) as unknown as FoundPost;
const show = (p: FoundPost, onOpen = vi.fn()) => {
  render(
    <MemoryRouter>
      <BoardCard post={p} query="paint" nowMs={1_700_100_000_000} onOpen={onOpen} />
    </MemoryRouter>,
  );
  return onOpen;
};
const facts = () => document.querySelector(".kb-search-card__facts")?.textContent ?? "";

afterEach(cleanup);

describe("BoardCard", () => {
  it("opens its board at the post, and says board, who and what it is", () => {
    show(post());
    expect(screen.getByRole("link").getAttribute("href")).toBe("/slates/garden?post=7");
    expect(facts()).toContain("garden");
    expect(facts()).toContain("you");
    expect(facts()).toContain("question");
    expect(document.querySelector("mark")?.textContent).toBe("paint");
  });

  it("one that its board does not draw unfolds, with all it says and what became of it", () => {
    const onOpen = show(
      post({ open_at: undefined, state: "closed", kind: "tried", failed: "It peeled off.", ended: { seq: 9, line: "Went with oil." } }),
    );
    expect(screen.queryByRole("link")).toBeNull();
    expect(facts()).toContain("closed");
    expect(screen.queryByText(/It peeled off/)).toBeNull();
    fireEvent.click(screen.getByRole("button"));
    expect(document.querySelector(".kb-search-card__whole")?.textContent).toBe("What failed: It peeled off.Closed: Went with oil.");
    expect(onOpen).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button"));
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("shows the place the words are in when it is not the line", () => {
    show(post({ extract: { part: "body", text: "oil paint lasts" } }));
    expect(document.querySelector(".kb-search-card__snippet")?.textContent).toBe("oil paint lasts");
  });
});

describe("OpenCard", () => {
  it("each kind of thing has its page, at the place the link named", () => {
    const thing = (kind: string, more: object = {}) => ({ thing: { kind, ref: "r", id: "x1", title: "T", ...more } }) as Parameters<typeof thingHref>[0];
    expect(thingHref(thing("conversation", { place: "t-000000000001" }))).toBe("/sessions/x1#t-000000000001");
    expect(thingHref(thing("post", { id: "7", board: "garden" }))).toBe("/slates/garden?post=7");
    expect(thingHref({ ...thing("document", { kb: "notes", place: "restore" }), path: "ops/plan.html" })).toBe("/a/notes/ops/plan.html?sec=restore");
    expect(thingHref(thing("terminal"))).toContain("x1");
  });

  it("says that it opens, and what", () => {
    render(
      <MemoryRouter>
        <OpenCard thing={{ thing: { kind: "conversation", ref: "r", id: "x1", title: "The shed", tool: "omp" } }} query="r" nowMs={0} />
      </MemoryRouter>,
    );
    expect(screen.getByRole("link").textContent).toBe("Open: conversation “The shed”");
    expect(facts().toLowerCase()).toContain("omp");
  });
});
