// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import TagFilter, { TAG_FILTER_CAP } from "./TagFilter";

const tags = Array.from({ length: TAG_FILTER_CAP + 5 }, (_, i) => ({ name: `tag-${i}`, count: 50 - i, color_seed: i }));
const names = () => [...document.querySelectorAll(".kb-search-rail__tagname")].map((e) => e.textContent);

afterEach(cleanup);

describe("TagFilter", () => {
  it("says how many tags it does not show, and shows them on request", () => {
    render(<TagFilter tags={tags} include={new Set()} exclude={new Set()} onCycle={vi.fn()} />);
    expect(names()).toHaveLength(TAG_FILTER_CAP);
    fireEvent.click(screen.getByRole("button", { name: "5 more" }));
    expect(names()).toHaveLength(tags.length);
    expect(screen.queryByRole("button", { name: /more$/ })).toBeNull();
  });

  it("never hides a tag in use, and says in a word that one is left out", () => {
    render(<TagFilter tags={tags} include={new Set(["tag-18"])} exclude={new Set(["tag-19"])} onCycle={vi.fn()} />);
    expect(names()).toContain("tag-18");
    expect(screen.getByRole("button", { name: /tag-19/ }).textContent).toMatch(/^not/);
    expect(screen.getByRole("button", { name: "3 more" })).toBeTruthy();
  });
});
