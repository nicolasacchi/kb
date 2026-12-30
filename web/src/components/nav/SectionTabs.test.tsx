// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { ListsTabs } from "./SectionTabs";

vi.mock("../../hooks/useKbs", () => ({ useKbs: () => ({ data: [{ name: "canon" }, { name: "mem" }] }) }));

afterEach(cleanup);

describe("SectionTabs", () => {
  it("Lists row lights Notes on /notes and keeps ?kb= on the Lists link", () => {
    render(
      <MemoryRouter initialEntries={["/notes?kb=mem"]}>
        <ListsTabs />
      </MemoryRouter>,
    );
    expect(screen.getByRole("navigation", { name: "Lists" })).toBeTruthy();
    expect(screen.getByRole("link", { name: "Notes" }).getAttribute("aria-current")).toBe("page");
    expect(screen.getByRole("link", { name: "Lists" }).getAttribute("aria-current")).toBeNull();
    expect(screen.getByRole("link", { name: "Lists" }).getAttribute("href")).toBe("/lists?kb=mem");
  });
});
