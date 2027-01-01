// @vitest-environment jsdom
// FILESTAB - a file of the tab opens where one stands: which layer, from which door, and never as a part of the page.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { TEXT_MAX } from "../review/seeApi";
import { useFileOpen, type OpenFile } from "./fileOpen";
import { fileHref, keptHref } from "./filesApi";
import { media, mountIn, stubDialog } from "./filesTab.testkit";
import { stillPage } from "./stillPage";

let bodies: Map<string, () => Response>;
let calls: Array<[string, RequestInit | undefined]>;
const save = vi.fn(async () => undefined);
const inFolder = (name: string, bytes = 10): OpenFile => ({ name, bytes, href: fileHref("t1", "cwd", name), save });

function Row({ file, among }: { file: OpenFile; among?: readonly OpenFile[] }) {
  const { open, layer } = useFileOpen(media);
  return (
    <>
      <button type="button" data-file={file.href} aria-label={`Open ${file.name}`} onClick={() => open(file, among)}>
        {file.name}
      </button>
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
  await Promise.all([import("./FileLayer"), import("./sourceColours")]);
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

  it("Markdown and an SVG have their source a press away", async () => {
    const layer = await openIt(inFolder("a.md"), "a **strong** word");
    await waitFor(() => expect(layer.querySelector("strong")).not.toBeNull());
    fireEvent.click(within(layer).getByTestId("see-as-source"));
    expect(layer.querySelector("strong")).toBeNull();
    expect(within(layer).getByTestId("see-body").textContent).toContain("a **strong** word");
    cleanup();
    const drawing = await openIt(inFolder("a.svg"), '<svg xmlns="http://www.w3.org/2000/svg"></svg>');
    expect(await within(drawing).findByTestId("see-as-source")).toBeTruthy();
  });

  it("source code is its own text, whatever Markdown is in it", async () => {
    const code = "/// # Not a heading\nfn main() {} // **bold**\n";
    const layer = await openIt(inFolder("src/main.rs"), code);
    await waitFor(() => expect(screen.getByTestId("see-source").textContent).toBe(code));
    expect(layer.querySelector("h1, strong")).toBeNull();
    expect(allMeant()).toBe(true);
  });

  it("a web page is drawn in a frame that may do nothing; Source is its text", async () => {
    const html = "<h1>Hi</h1><script>window.ran = 1</script><iframe src='/x'></iframe>";
    const layer = await openIt(inFolder("p.html"), html);
    const frame = (await screen.findByTestId("see-page")) as HTMLIFrameElement;
    // Present and empty: every one of its bans is on.
    expect(frame.getAttribute("sandbox")).toBe("");
    expect(frame.getAttribute("src")).toBeNull();
    expect(frame.getAttribute("srcdoc")).toBe(stillPage(html));
    expect(document.querySelectorAll("iframe")).toHaveLength(1);
    expect(layer.querySelector("h1, script")).toBeNull();
    expect(screen.getByTestId("see-note").textContent).toContain("Scripts and links are off");
    fireEvent.click(screen.getByRole("button", { name: "Source" }));
    expect(screen.getByTestId("see-source").textContent).toBe(html);
    expect(document.querySelector("iframe")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Page" }));
    expect(screen.getByTestId("see-page")).toBeTruthy();
    expect(allMeant()).toBe(true);
  });

  it.each(["app.conf", "kb.toml", ".env.example", "app.service", "Dockerfile", "notes.xyz"])("%s is text, whatever its name", async (name) => {
    await openIt(inFolder(name), "one = 1\ntwo = 2\n");
    await waitFor(() => expect(screen.getByTestId("see-source").textContent).toBe("one = 1\ntwo = 2\n"));
    expect(save).not.toHaveBeenCalled();
  });

  it("what is no text says what it is and offers the download", async () => {
    const file = inFolder("a.dat");
    bodies.set(file.href, () => new Response(new Uint8Array([0x50, 0x4b, 3, 4, 0, 0])));
    await openIt(file);
    await screen.findByText("This file is not a text");
    expect(screen.getByTestId("see-body").textContent).toContain("a ZIP archive or an Office document");
    expect(screen.queryByTestId("see-copy")).toBeNull();
    fireEvent.click(screen.getByTestId("see-save"));
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("the runner's refusal stays a refusal", async () => {
    const file = inFolder(".env");
    bodies.set(file.href, () => new Response(JSON.stringify({ detail: "never served" }), { status: 403, headers: { "Content-Type": "application/problem+json" } }));
    await openIt(file);
    await screen.findByText("never served");
  });

  it("a kept file is read from the kept door", async () => {
    const file: OpenFile = { name: "k.md", bytes: 10, href: keptHref("t1", "kid 1"), save };
    await openIt(file, "kept words");
    await waitFor(() => expect(screen.getByTestId("see-body").textContent).toContain("kept words"));
    expect(calls.map(([u]) => u)).toEqual(["/api/terms/t1/kept/kid%201"]);
    expect(allMeant()).toBe(true);
  });

  it("of one over 512 KiB the start is shown, and it says so", async () => {
    const line = `${"x".repeat(99)}\n`;
    await openIt(inFolder("big.log", 700_000), line.repeat(7000));
    await waitFor(() => expect(screen.getByTestId("see-source").textContent).toBe(line.repeat(Math.floor(TEXT_MAX / 100))));
    expect(screen.getByTestId("see-note").textContent).toBe("Only the start is shown. The whole file is 683.6 KiB. Download it to read the rest.");
  }, 20_000);

  it("Copy takes the text, and says so in the layer", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    await openIt(inFolder("a.toml"), "a = 1\r\nb = 2\r\n");
    fireEvent.click(await screen.findByTestId("see-copy"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("a = 1\r\nb = 2\r\n"));
    await waitFor(() => expect(within(screen.getByTestId("see-layer")).getByRole("status").textContent).toBe("Copied"));
  });

  it("Wrap lines is remembered in this browser", async () => {
    localStorage.clear();
    await openIt(inFolder("a.txt"), "words");
    expect((await screen.findByTestId("see-source")).hasAttribute("data-wrap")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Wrap lines" }));
    expect(screen.getByTestId("see-source").hasAttribute("data-wrap")).toBe(false);
    cleanup();
    await openIt(inFolder("b.txt"), "words");
    expect((await screen.findByTestId("see-source")).hasAttribute("data-wrap")).toBe(false);
    localStorage.clear();
  });

  it("a name with markup is text, on the row and in the layer", async () => {
    const layer = await openIt(inFolder("<img src=x>.txt"), "x");
    expect(layer.querySelector("h3")?.textContent).toBe("<img src=x>.txt");
    expect(document.querySelector("img")).toBeNull();
    expect(screen.getByText("<img src=x>.txt", { selector: "button" })).toBeTruthy();
  });
});

it("a picture opens in the same layer, with the intent header", async () => {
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

it("a PDF goes to the browser's viewer in a tab of its own, as a PDF and nothing else", async () => {
  const made: Blob[] = [];
  Object.assign(URL, { createObjectURL: (b: Blob) => (made.push(b), "blob:pdf"), revokeObjectURL: () => undefined });
  const layer = await openIt(inFolder("r.pdf"), "%PDF-1.7 <script>1</script>");
  const link = await screen.findByRole("link", { name: "Open it in a new tab" });
  expect([link.getAttribute("href"), link.getAttribute("target"), link.getAttribute("rel")]).toEqual(["blob:pdf", "_blank", "noopener noreferrer"]);
  expect(made.map((b) => b.type)).toEqual(["application/pdf"]);
  expect(layer.querySelector("iframe, embed, object")).toBeNull();
});

describe("the way to the next file", () => {
  const list = [inFolder("a.md"), { ...inFolder("b.png"), bytes: 8 }, inFolder("c.conf")];
  beforeEach(() => {
    bodies.set(list[0].href, () => new Response("first"));
    bodies.set(list[1].href, () => new Response(new Uint8Array(8)));
    bodies.set(list[2].href, () => new Response("third"));
    mountIn({}, <Row file={list[0]} among={list} />);
    fireEvent.click(screen.getByRole("button", { name: "Open a.md" }));
  });
  const said = (): string | null => screen.getByTestId("see-count").textContent;

  it("goes through the list and stops at its ends", async () => {
    await waitFor(() => expect(screen.getByTestId("see-body").textContent).toBe("first"));
    expect(said()).toBe("1 of 3");
    const [prev, next] = [screen.getByRole("button", { name: "Previous file" }), screen.getByRole("button", { name: "Next file" })];
    expect([prev.getAttribute("aria-disabled"), next.getAttribute("aria-disabled")]).toEqual(["true", null]);
    fireEvent.click(prev);
    expect(said()).toBe("1 of 3");
    fireEvent.click(next);
    expect((await screen.findByAltText("b.png")).getAttribute("src")).toBe("blob:good");
    fireEvent.click(next);
    await waitFor(() => expect(screen.getByTestId("see-body").textContent).toBe("third"));
    expect([said(), next.getAttribute("aria-disabled")]).toEqual(["3 of 3", "true"]);
    fireEvent.click(next);
    expect(said()).toBe("3 of 3");
    expect(screen.getByRole("heading", { name: "c.conf" })).toBeTruthy();
  });

  it("the arrow keys do the same", async () => {
    const layer = await screen.findByTestId("see-layer");
    fireEvent.keyDown(layer, { key: "ArrowRight" });
    expect(said()).toBe("2 of 3");
    fireEvent.keyDown(layer, { key: "ArrowRight", altKey: true });
    expect(said()).toBe("2 of 3");
    fireEvent.keyDown(layer, { key: "ArrowLeft" });
    expect(said()).toBe("1 of 3");
  });
});

it("a button that goes away with its file leaves the keyboard in the layer", async () => {
  const list = [inFolder("a.conf"), inFolder("b.zip")];
  bodies.set(list[0].href, () => new Response("words"));
  bodies.set(list[1].href, () => new Response(new Uint8Array([0x50, 0x4b, 3, 4, 0, 0])));
  mountIn({}, <Row file={list[0]} among={list} />);
  fireEvent.click(screen.getByRole("button", { name: "Open a.conf" }));
  const wrap = await screen.findByTestId("see-wrap");
  wrap.focus();
  fireEvent.keyDown(wrap, { key: "ArrowRight" });
  await screen.findByText("This file is not a text");
  expect(document.activeElement).toBe(screen.getByTestId("see-body"));
});

it("a file that reaches the prompt late does not close the one opened since", async () => {
  let late = (): void => undefined;
  const put: OpenFile["put"] = (done) => {
    late = done;
    return null;
  };
  const list = [{ ...inFolder("a.txt"), put }, inFolder("b.txt")];
  for (const f of list) bodies.set(f.href, () => new Response(f.name));
  mountIn({}, <Row file={list[0]} among={list} />);
  fireEvent.click(screen.getByRole("button", { name: "Open a.txt" }));
  fireEvent.click(await screen.findByTestId("see-next"));
  act(() => late());
  expect(screen.getByRole("heading", { name: "b.txt" })).toBeTruthy();
});

it("a file alone in its list has no arrows; its button for the prompt closes the layer when it is done", async () => {
  const file: OpenFile = {
    ...inFolder("a.txt"),
    put: (done) => (
      <button type="button" onClick={done}>
        Put on the prompt
      </button>
    ),
  };
  await openIt(file, "words");
  expect(screen.queryByTestId("see-next")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Put on the prompt" }));
  expect(screen.queryByTestId("see-layer")).toBeNull();
});
