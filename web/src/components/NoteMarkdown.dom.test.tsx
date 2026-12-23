// @vitest-environment jsdom
//
// A note body can come from an agent: an image on another host is a link, not
// a request. Same-origin images load as before.
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import NoteMarkdown from "./NoteMarkdown";

afterEach(cleanup);

const note = (body: string) => (
  <MemoryRouter>
    <NoteMarkdown body={body} />
  </MemoryRouter>
);

describe("NoteMarkdown images", () => {
  it("shows a remote image as a link with its alt text", () => {
    const { container } = render(note("![x](https://e.example/x.png)"));
    expect(container.querySelector("img")).toBeNull();
    const a = container.querySelector("a")!;
    expect(a.textContent).toBe("x");
    expect(a.getAttribute("href")).toBe("https://e.example/x.png");
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toBe("noreferrer noopener");
  });

  it("keeps a linked remote image as one link", () => {
    const { container } = render(
      note("[![build](https://e.example/badge.svg)](https://ci.example/run)"),
    );
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelectorAll("a")).toHaveLength(1);
    expect(container.querySelector("a")!.textContent).toBe("build");
  });

  it("loads a same-origin image and keeps the element across renders", () => {
    const { container, rerender } = render(note("![pic](/pic.png)"));
    const img = container.querySelector("img")!;
    expect(img.getAttribute("src")).toBe("/pic.png");
    expect(img.getAttribute("alt")).toBe("pic");
    rerender(note("![pic](/pic.png)\n\nmore"));
    expect(container.querySelector("img")).toBe(img);
  });
});
