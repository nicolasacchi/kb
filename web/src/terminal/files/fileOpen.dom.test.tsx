// @vitest-environment jsdom
// FILESTAB - a file of the tab opens where one stands: which layer, from which door, and never as a part of the page.
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { TEXT_MAX } from "../review/seeApi";
import { FileName, useFileOpen, type OpenFile } from "./fileOpen";
import { fileHref, keptHref } from "./filesApi";
import { media, mountIn, stubDialog } from "./filesTab.testkit";

let bodies: Map<string, () => Response>;
let calls: Array<[string, RequestInit | undefined]>;
const save = vi.fn(async () => undefined);
const inFolder = (name: string, bytes = 10): OpenFile => ({ name, bytes, href: fileHref("t1", "cwd", name), save });

function Row({ file }: { file: OpenFile }) {
  const { open, layer } = useFileOpen(media);
  return (
    <>
      <FileName file={file} open={open} />
      {layer}
    </>
  );
}
/** Draws the name of `file`, presses it and gives the open layer. */
async function openIt(file: OpenFile, body?: string): Promise<HTMLElement> {
  if (body !== undefined) bodies.set(file.href, () => new Response(body));
  mountIn({}, <Row file={file} />);
  const name = screen.getByRole("button");
  name.focus();
  fireEvent.click(name);
  return screen.findByTestId("see-layer");
}

// The layer comes in a chunk of its own; its first load is not what is on trial.
beforeAll(async () => {
  await import("./FileLayer");
}, 60_000);

beforeEach(() => {
  stubDialog();
  bodies = new Map();
  calls = [];
  save.mockClear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (u: string, init?: RequestInit) => {
      calls.push([String(u), init]);
      // As a browser does: what is after "#" is not sent.
      return bodies.get(String(u).split("#")[0])?.() ?? new Response("{}", { status: 404 });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
/** Every read asked for with the header the doors want. */
const allMeant = (): boolean => calls.length > 0 && calls.every(([, i]) => new Headers(i?.headers).get("X-Kb-Intent") === "terminal");

describe("a file opens in the layer", () => {
  it("Markdown is drawn; Escape closes it and the keyboard is on its name again", async () => {
    const layer = await openIt(inFolder("docs/a.md"), "a **strong** word");
    expect(within(layer).getByRole("heading", { name: "docs/a.md" })).toBeTruthy();
    await waitFor(() => expect(layer.querySelector("strong")?.textContent).toBe("strong"));
    expect(allMeant()).toBe(true);
    fireEvent.keyDown(layer, { key: "Escape" });
    expect(screen.queryByTestId("see-layer")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Open docs/a.md" }));
  });

  it("an SVG is an image, not a part of the page", async () => {
    const layer = await openIt(inFolder("d.svg"), '<svg viewBox="0 0 9 9"><script>1</script><circle r="4"/></svg>');
    await waitFor(() => expect(layer.querySelector("img")?.getAttribute("src")).toMatch(/^data:image\/svg\+xml/));
    expect(layer.querySelector('circle[r="4"], script')).toBeNull();
    expect(allMeant()).toBe(true);
  });

  it("source code is its own text, whatever Markdown is in it", async () => {
    const code = "/// # Not a heading\nfn main() {} // **bold**\n";
    const layer = await openIt(inFolder("src/main.rs"), code);
    await waitFor(() => expect(layer.querySelector("pre")?.textContent).toBe(code));
    expect(layer.querySelector("h1, strong")).toBeNull();
    expect(screen.queryByTestId("see-note")).toBeNull();
    expect(allMeant()).toBe(true);
  });

  it("a web page is shown as text and never runs", async () => {
    const html = "<h1>Hi</h1><script>window.ran = 1</script><iframe src='/x'></iframe>";
    const layer = await openIt(inFolder("p.html"), html);
    await waitFor(() => expect(screen.getByTestId("see-body").textContent).toBe(html));
    expect(layer.querySelector("h1, script, iframe")).toBeNull();
    expect(document.querySelector("iframe")).toBeNull();
    expect(screen.getByTestId("see-note").textContent).toContain("shown as text");
    expect(allMeant()).toBe(true);
  });

  it("a kept file is read from the kept door", async () => {
    const file: OpenFile = { name: "k.md", bytes: 10, href: keptHref("t1", "kid 1"), save };
    await openIt(file, "kept words");
    await waitFor(() => expect(screen.getByTestId("see-body").textContent).toContain("kept words"));
    expect(calls.map(([u]) => u)).toEqual(["/api/terms/t1/kept/kid%201"]);
    expect(allMeant()).toBe(true);
  });

  it("one over 512 KiB is not read; it says so and offers the download", async () => {
    await openIt(inFolder("big.log", TEXT_MAX + 1));
    expect(screen.getByText("This file is too long to show here")).toBeTruthy();
    expect(calls).toEqual([]);
    fireEvent.click(screen.getByTestId("see-save"));
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("a name with markup is text, on the row and in the layer", async () => {
    const layer = await openIt(inFolder("<img src=x>.txt"), "x");
    expect(layer.querySelector("h3")?.textContent).toBe("<img src=x>.txt");
    expect(document.querySelector("img")).toBeNull();
    expect(screen.getByText("<img src=x>.txt", { selector: "button" })).toBeTruthy();
  });
});

it("a picture opens in the picture layer, with the intent header", async () => {
  const file = inFolder("p.webp");
  bodies.set(file.href, () => new Response(new Uint8Array(8)));
  mountIn({}, <Row file={file} />);
  fireEvent.click(screen.getByRole("button", { name: "Open p.webp" }));
  expect((await screen.findByAltText("p.webp")).getAttribute("src")).toBe("blob:good");
  expect(allMeant()).toBe(true);
});

it.each([
  ["of the folder, which the agent may have written again, is read anew", false, 2],
  ["that never changes is read once", true, 1],
])("a picture %s", async (_what, fixed, reads) => {
  const file = { ...inFolder("chart.png"), fixed };
  bodies.set(file.href, () => new Response(new Uint8Array(8)));
  mountIn({}, <Row file={file} />);
  for (let i = 0; i < 2; i += 1) {
    fireEvent.click(screen.getByRole("button", { name: "Open chart.png" }));
    await screen.findByAltText("chart.png");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  }
  expect(calls).toHaveLength(reads);
});

it("a PDF downloads: nothing here draws one", () => {
  mountIn({}, <Row file={inFolder("r.pdf")} />);
  fireEvent.click(screen.getByRole("button", { name: "Download r.pdf" }));
  expect(save).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(calls).toEqual([]);
});
