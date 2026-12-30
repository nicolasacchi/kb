// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { loadPrefs } from "../../api/prefs";
import ViewPanel from "./ViewPanel";

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 200 })));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const Where = () => <output data-testid="where">{useLocation().search}</output>;
const onDensity = vi.fn();
const onDone = vi.fn();
const mount = (url: string) =>
  render(
    <MemoryRouter initialEntries={[url]}>
      <ViewPanel density="comfy" onDensity={onDensity} onDone={onDone} />
      <Where />
    </MemoryRouter>,
  );
const param = (k: string) => new URLSearchParams(screen.getByTestId("where").textContent ?? "").get(k);
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

describe("the View panel", () => {
  it("the front page is one of the views, one step further than the three main ones", () => {
    mount("/?kb=canon&tags=x");
    expect(screen.getByRole("button", { name: "List" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByRole("button", { name: "Front page" })).toBeNull();
    press("More views");
    press("Front page");
    expect(param("view")).toBe("press");
    expect(param("tags")).toBe("x");
    expect(onDone).toHaveBeenCalled();
  });

  it("opens the further views when one of them is on, and the List takes the view out of the address", () => {
    mount("/?view=history");
    expect(screen.getByRole("button", { name: "Timeline" }).getAttribute("aria-pressed")).toBe("true");
    // No order where nothing is listed.
    expect(screen.queryByRole("group", { name: "Order" })).toBeNull();
    press("List");
    expect(param("view")).toBeNull();
  });

  it("an order is written as it was in every link so far", () => {
    mount("/?sort=title&dir=desc");
    press("Longest first");
    expect(param("sort")).toBe("words");
    expect(param("dir")).toBeNull();
    press("Newest first");
    expect(param("sort")).toBeNull();
  });

  it("an order can be turned round, and another order starts the right way again", () => {
    mount("/?kb=canon");
    const reverse = () => screen.getByRole<HTMLInputElement>("checkbox", { name: "Reverse order" });
    expect(reverse().checked).toBe(false);
    fireEvent.click(reverse());
    expect(param("dir")).toBe("asc");
    expect(reverse().checked).toBe(true);
    fireEvent.click(reverse());
    expect(param("dir")).toBeNull();
    press("Title");
    fireEvent.click(reverse());
    expect([param("sort"), param("dir")]).toEqual(["title", "desc"]);
    press("Longest first");
    expect(reverse().checked).toBe(false);
  });

  it("Compact rows is the density of the preferences", () => {
    mount("/");
    fireEvent.click(screen.getByRole("checkbox", { name: "Compact rows" }));
    expect(onDensity).toHaveBeenCalledWith("compact");
    expect(loadPrefs().density).toBe("compact");
    fireEvent.click(screen.getByRole("checkbox", { name: "Compact rows" }));
    expect(loadPrefs().density).toBe("comfy");
  });
});
