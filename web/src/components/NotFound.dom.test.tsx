// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import NotFound from "./NotFound";

afterEach(cleanup);
const mount = (at: string) =>
  render(
    <MemoryRouter initialEntries={[at]}>
      <NotFound />
    </MemoryRouter>,
  );

describe("NotFound", () => {
  it("names the address and leads on: to the Library, and to a search for its last word", () => {
    mount("/notes/2026/harvest-plan.html");
    expect(screen.getByRole("heading", { level: 1, name: "There is no page here" })).toBeTruthy();
    expect(document.body.textContent).toContain("/notes/2026/harvest-plan.html");
    expect(screen.getByRole("link", { name: "Go to the Library" }).getAttribute("href")).toBe("/");
    expect(screen.getByRole("link", { name: /harvest plan/ }).getAttribute("href")).toBe("/search?q=harvest%20plan");
  });

  it("does not trip over a broken escape in the address", () => {
    mount("/bad%E0%A4%A");
    expect(screen.getByRole("link", { name: "Go to the Library" })).toBeTruthy();
  });
});
