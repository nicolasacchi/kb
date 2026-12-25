// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import CommentsPending from "./CommentsPending";

afterEach(cleanup);

describe("CommentsPending", () => {
  it("a failed load says so and can be tried again, instead of loading for ever", () => {
    const onRetry = vi.fn();
    render(<CommentsPending error="ApiError: 503" onRetry={onRetry} />);
    expect(screen.getByRole("alert").textContent).toContain("Couldn't load the comments");
    expect(screen.queryByRole("status")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("keeps the panel's name while it loads", () => {
    render(<CommentsPending error={null} onRetry={vi.fn()} />);
    expect(screen.getByRole("complementary", { name: "comments" })).toBeTruthy();
    expect(screen.getByRole("status")).toBeTruthy();
  });
});
