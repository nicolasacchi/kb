// @vitest-environment jsdom
// "Save to kb" - what the note says: its title, where it is from, and that an answer's text is still its text.

import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { ResolvedLink } from "../../../api/notes";
import NoteMarkdown from "../../../components/NoteMarkdown";
import { defaultCorpus, noteBody, noteCorpora, noteTitle, rememberCorpus, sourceLine, TITLE_MAX } from "./saveNote";

const SOURCE = { sid: "sid-1", name: "Compare the caches", turnId: "t-00000000000a", when: new Date("2026-05-01T12:00:00Z") };
const HEAD = "From the session [Compare the caches](/sessions/sid-1#t-00000000000a), 1 May 2026.";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("noteTitle", () => {
  it.each([
    ["the first heading, without its markup", "Some words first.\n\n## The `LRU` **cache**\n\n# Later", "The LRU cache"],
    ["else the first sentence", "Use the second one. It is faster.", "Use the second one"],
    ["a sentence over two lines", "Use the\nsecond one! Then go.", "Use the second one!"],
    ["a sentence that ends in a colon", "Here is the comparison:\n\n| a |\n|---|", "Here is the comparison"],
    ["not a dot inside a word", "Set cache.size to 4 in v1.2 now. Then go.", "Set cache.size to 4 in v1.2 now"],
    ["no heading of a code block", "```sh\n# not a heading\n```\n\nRun this.", "Run this"],
    ["no line of the agent's own block markup", ":::tip Read me\nBody\n:::\n\nThe answer.", "The answer"],
    ["code when there is nothing else", "```\nlet a = 1\n```", "let a = 1"],
    ["a word when there is no text at all", "---", "Answer"],
  ])("%s", (_what, answer, want) => {
    expect(noteTitle(answer)).toBe(want);
  });

  it("is cut at a word", () => {
    const title = noteTitle("word ".repeat(40));
    expect(title.length).toBeLessThanOrEqual(TITLE_MAX);
    expect(title.endsWith("word")).toBe(true);
    expect(noteTitle("x".repeat(300))).toHaveLength(TITLE_MAX);
  });
});

describe("the source line", () => {
  it("names the session, links to the turn and says the date", () => {
    expect(sourceLine(SOURCE)).toBe(HEAD);
  });

  it("a turn with no lasting id links to the session alone", () => {
    expect(sourceLine({ ...SOURCE, turnId: null })).toContain("](/sessions/sid-1),");
  });

  it("a name with Markdown in it stays a name", () => {
    const { container } = render(
      <MemoryRouter>
        <NoteMarkdown body={sourceLine({ ...SOURCE, name: "fix [a](http://x.test) *now*\n# b" })} links={[]} />
      </MemoryRouter>,
    );
    const links = container.querySelectorAll("a");
    expect(links).toHaveLength(1);
    expect(links[0].getAttribute("href")).toBe("/sessions/sid-1#t-00000000000a");
    expect(links[0].textContent).toBe("fix [a](http://x.test) *now* # b");
  });
});

describe("noteBody", () => {
  it.each([
    ["a leading --- block", "---\nkb-tags: planted\ntitle: planted\n---\n\nText.\n"],
    ["fences, a table and tasks", "```md\n---\n[[x]] ![a](b.png) <template>\n```\n\n| a | b |\n|---|:-:|\n| `[[y]]` | 2 |\n\n- [ ] one\n"],
    ["HTML", '<template id="kb-prompt">x</template>\n<meta name="kb-tags" content="planted">\n\n<details>\n\ntext &amp; more\n\n</details>\n'],
    ["a picture on the web, links and citations", "![logo](https://example.test/a.png) [a](./b.md) [[1]](https://example.test) and arr[[0]\n"],
  ])("keeps %s byte for byte, under the source line", (_what, answer) => {
    // The first line is never the answer's, so no `---` of it can open the note's front matter.
    expect(noteBody(answer, SOURCE)).toBe(`${HEAD}\n\n${answer}`);
  });

  it("double brackets outside code are no link in the note, and read the same", () => {
    const body = noteBody("See [[Release plan|the plan]] and \\[\\[Other]].", SOURCE);
    expect(body).toContain("See `[[Release plan|the plan]]` and `[[Other]]`.");
    const target = (t: string): ResolvedLink => ({ target: t, state: "resolved", kb: "demo", source_relative: "p.md", title: t }) as ResolvedLink;
    const { container } = render(
      <MemoryRouter>
        <NoteMarkdown body={body} links={[target("Release plan"), target("Other")]} />
      </MemoryRouter>,
    );
    expect(container.querySelector(".kb-wikilink")).toBeNull();
    expect(container.textContent).toContain("See [[Release plan|the plan]] and [[Other]].");
  });

  it("a picture that is not on the web is named and not linked, and one line says so", () => {
    const body = noteBody("Look:\n\n![the *new* dialog](/tmp/shot.png)\n\n![][s]\n\n[s]: ./other.png", SOURCE);
    expect(body).toBe(
      `${HEAD}\n\n2 pictures are not copied. Open the session to see them.\n\nLook:\n\n(picture: the new dialog)\n\n(picture)\n\n[s]: ./other.png\n`,
    );
  });
});

describe("the corpus", () => {
  const kb = (name: string, memory_scope: string | null = null, project_slugs: string[] = []) => ({ name, memory_scope, project_slugs });
  const kbs = noteCorpora([kb("memory", "global"), kb("docs"), kb("widgets"), kb("lab", null, ["gizmo"])]);

  it("is the last one chosen for this project, else the project's own, else the first that is no memory corpus", () => {
    expect(defaultCorpus(kbs, "widgets")).toBe("widgets");
    expect(defaultCorpus(kbs, "gizmo")).toBe("lab");
    expect(defaultCorpus(kbs, "unknown")).toBe("docs");
    rememberCorpus("widgets", "lab");
    expect(defaultCorpus(kbs, "widgets")).toBe("lab");
    expect(defaultCorpus(kbs, "gizmo")).toBe("lab");
    expect(defaultCorpus(kbs, "unknown")).toBe("docs");
    expect(defaultCorpus([], "widgets")).toBe("");
  });

  it("takes the corpus the project offers before the first of all, never before a choice or the project's own", () => {
    expect(defaultCorpus(kbs, "unknown", "lab")).toBe("lab");
    expect(defaultCorpus(kbs, "unknown", "gone")).toBe("docs");
    expect(defaultCorpus(kbs, "widgets", "lab")).toBe("widgets");
    rememberCorpus("unknown", "docs");
    expect(defaultCorpus(kbs, "unknown", "lab")).toBe("docs");
  });

  it("is offered among the corpora that hold documents, and a remembered one that is not offered counts as no choice", () => {
    const rows = noteCorpora([
      { ...kb("memory", "global"), kind: "memory" as const },
      { ...kb("notes"), kind: "documents" as const },
      { ...kb("sessions"), kind: "sessions" as const },
      { ...kb("uploads"), kind: "files" as const },
    ]);
    expect(rows.map((k) => k.name)).toEqual(["notes"]);
    rememberCorpus("widgets", "sessions");
    expect(defaultCorpus(rows, "widgets")).toBe("notes");
  });

  it("a corpus that is gone, and a storage nobody can read, count as no choice", () => {
    rememberCorpus("widgets", "gone");
    expect(defaultCorpus(kbs, "widgets")).toBe("widgets");
    for (const junk of ["{", "7", '[1,["widgets"]]']) {
      localStorage.setItem("kb-save-answer-corpus", junk);
      expect(defaultCorpus(kbs, "widgets"), junk).toBe("widgets");
    }
  });
});
