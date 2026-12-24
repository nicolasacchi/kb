// @vitest-environment jsdom
//
// Agents write comment and slate bodies. An image on another host must never
// become an <img>: rendering one is a request that carries the reader's address.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";

vi.mock("../hooks/useCodeUrlForKb", () => ({ useCodeUrlForKb: () => null }));

import CommentBody from "./CommentBody";

afterEach(cleanup);

const show = (body: string) =>
  render(<CommentBody body={body} kb="docs" id="0123456789ab" />).container;

describe("CommentBody images", () => {
  it("shows a remote image as a link with its alt text", () => {
    const c = show("![x](https://e.example/x.png)");
    expect(c.querySelector("img")).toBeNull();
    const a = c.querySelector("a")!;
    expect(a.textContent).toBe("x");
    expect(a.getAttribute("href")).toBe("https://e.example/x.png");
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toBe("noreferrer noopener");
  });

  it("shows the URL when there is no alt text", () => {
    const c = show("![](https://e.example/x.png)");
    expect(c.querySelector("img")).toBeNull();
    expect(c.querySelector("a")!.textContent).toBe("https://e.example/x.png");
  });

  it("treats a URL without a scheme as remote", () => {
    const c = show("![x](//e.example/x.png)");
    expect(c.querySelector("img")).toBeNull();
    expect(new URL(c.querySelector("a")!.href).host).toBe("e.example");
  });

  it("shows only the text of a refused scheme", () => {
    const c = show("![x](data:image/png;base64,AAAA)");
    expect(c.querySelector("img")).toBeNull();
    expect(c.querySelector("a")).toBeNull();
    expect(c.textContent).toContain("x");
  });

  it("keeps a linked image as one link", () => {
    const c = show("[![build](https://e.example/badge.svg)](https://ci.example/run)");
    expect(c.querySelector("img")).toBeNull();
    const links = c.querySelectorAll("a");
    expect(links).toHaveLength(1);
    expect(links[0].getAttribute("href")).toBe("https://ci.example/run");
    expect(links[0].textContent).toBe("build");
  });

  it("still loads an attachment image", () => {
    const img = show("![shot](attachment:a_1a2b)").querySelector("img")!;
    expect(img.getAttribute("src")).toBe(
      "/api/kb/docs/review/0123456789ab/attachments/a_1a2b?visibility=all",
    );
    expect(img.getAttribute("alt")).toBe("shot");
  });

  it("still loads a same-origin image, relative or absolute", () => {
    const abs = `${window.location.origin}/pic.png`;
    const c = show(`![one](/pic.png "t") ![two](${abs})`);
    const imgs = [...c.querySelectorAll("img")];
    expect(imgs.map((i) => i.getAttribute("src"))).toEqual(["/pic.png", abs]);
    expect(imgs[0].getAttribute("alt")).toBe("one");
    expect(imgs[0].getAttribute("title")).toBe("t");
    expect(imgs[0].hasAttribute("node")).toBe(false);
    expect(c.querySelector("a")).toBeNull();
  });
});
