// ELSEWHERE — a project's own board is linked only when it is certain which one that is.
import { describe, expect, it } from "vitest";
import type { SlateSummary } from "../../api/slateTypes";
import { boardOf, questionsText } from "./boards";
import type { HubRow } from "./termHub";

const slate = (slug: string, closed = false) => ({ slug, closed }) as SlateSummary;
const row = (project?: string) => ({ term: { project } }) as unknown as HubRow;
const group = (project: string, live: HubRow[], ended: HubRow[] = []) => ({ project, live, ended });

describe("boardOf", () => {
  it("is the open board with the name the daemon has for the project", () => {
    expect(boardOf(group("alpha", [row("alpha")]), [slate("beta"), slate("alpha")])?.slug).toBe("alpha");
    expect(boardOf(group("alpha", [], [row("alpha")]), [slate("alpha")])?.slug).toBe("alpha");
  });

  it("has the name of the folder where the project is called otherwise", () => {
    const named = { term: { project: "shop", project_slug: "my-app" } } as unknown as HubRow;
    expect(boardOf(group("shop", [named]), [slate("shop"), slate("my-app")])?.slug).toBe("my-app");
  });

  it("is none for a project without one, or with a closed one", () => {
    expect(boardOf(group("alpha", [row("alpha")]), [slate("beta")])).toBeNull();
    expect(boardOf(group("alpha", [row("alpha")]), [slate("alpha", true)])).toBeNull();
  });

  it("is none when only a folder has that name", () => {
    expect(boardOf(group("alpha", [row()]), [slate("alpha")])).toBeNull();
  });
});

it("questionsText", () => {
  expect(questionsText(1)).toBe("1 question for you");
  expect(questionsText(2)).toBe("2 questions for you");
});
